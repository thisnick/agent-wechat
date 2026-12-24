//! Selected Live96 envelope and ordinary95 Opus-primary framing. Encoding these
//! bytes does not establish negotiated capabilities, room ownership or permission
//! to send. Media transmission requires a separately admitted generation/scope.

mod error;
mod window;
pub use error::LiveMediaError;

use crate::calls::video_packet::VIDEO_ARQ_RESPONSE_PREFIX;
use crate::crypto::{
    chacha20_xor, constant_time_eq, hmac_sha256_slices, poly1305_mac, sha256_array,
};
use anyhow::{bail, ensure, Result};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

/// Live98 extension byte marking a `0x06` video ARQ NACK.
const LIVE98_EXT_ARQ_NACK: u8 = 2;
/// Live98 extension byte marking a `0x67` video ARQ retransmission.
const LIVE98_EXT_ARQ_RETRANSMIT: u8 = 4;
/// Accepted ARQ retransmissions remembered for duplicate suppression.
const MAX_ARQ_RETRANSMIT_HISTORY: usize = 512;

/// Replay-ledger routing for an authenticated inbound Live packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RxLedger {
    /// Normal packet admitted only to `self.rx`.
    MainOnly,
    /// Main-ledger packet whose authenticated `(nonce_kind, payload[0])` could be
    /// relabelled into the Live98 ARQ path, so its digest is also mirrored to `rx_arq`
    /// to survive `VIDEO_WINDOW` eviction.
    MainAndArq,
    /// Live98 ARQ packet using the sender's separate ARQ counter (`rx_arq` only).
    Arq,
}

const HEADER: usize = 19;
const HEADER_LIVE98: usize = 21;
const MIN_CIPHERTEXT: usize = 19;
const MAX_CIPHERTEXT: usize = 1500;
const MAX_CONF: usize = 1024;
const WINDOW: u32 = 64;
const VIDEO_WINDOW: u32 = 256;
const MAX_NONCE_VARIANTS: usize = 8;
// Leave 60,000 sequences for fail-closed sessions (~20 minutes at 50 audio packets/sec).
const MAX_LEGACY_AUDIO_START: u16 = u16::MAX - 59_999;
/// Peer-used `0x50` sequence numbers skipped before an RUDP send is abandoned.
const MAX_RUDP_SEQUENCE_SKIP: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaEpoch {
    pub account_generation: u64,
    pub logout_epoch: u64,
    pub call_generation: u64,
    pub key_generation: u64,
}
impl MediaEpoch {
    fn validate(self) -> Result<()> {
        ensure!(
            self.account_generation != 0 && self.call_generation != 0 && self.key_generation != 0,
            "Inactive media generation"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaContext {
    pub room_id: u64,
    pub own_member: u16,
    pub peer_member: u16,
    pub connection_id: u16,
}

/// Validate the cleartext `Live96`/`Live98` header shape and return the declared
/// header length (`packet[1]`), matching official `UnpackLiveCloud` variable-header
/// slicing (`>= 19` for `0x96`, `>= 21` for `0x98`, with `19..=1500` ciphertext bytes).
fn live_header_len(packet: &[u8]) -> Result<usize> {
    ensure!(packet.len() >= 2, "Unsupported Live media packet shape");
    let min_header = match packet[0] {
        0x96 => HEADER,
        0x98 => HEADER_LIVE98,
        _ => bail!("Unsupported Live media packet shape"),
    };
    let header_len = usize::from(packet[1]);
    let valid = header_len >= min_header
        && packet
            .len()
            .checked_sub(header_len)
            .is_some_and(|cipher_len| (MIN_CIPHERTEXT..=MAX_CIPHERTEXT).contains(&cipher_len));
    ensure!(valid, "Unsupported Live media packet shape");
    Ok(header_len)
}

/// An untrusted routing hint for selecting a roster-bound receiver from either a
/// `Live96` (`0x96`, `>= 19`-byte header) or `Live98` (`0x98`, `>= 21`-byte header)
/// datagram. Returns `(magic, member_id)`. Authentication and protected-member
/// checks remain required.
pub fn unverified_live_member(packet: &[u8]) -> Result<(u8, u16)> {
    let _ = live_header_len(packet)?;
    Ok((packet[0], u16::from_le_bytes(packet[10..12].try_into()?)))
}

/// The owner must establish a fresh media generation before authorizing sends.
/// The legacy relay scope trades cross-direction audio nonce uniqueness for
/// interoperability with peers that share media key material. It also permits
/// authenticated receive nonce reuse and 16-bit modular receive windows on
/// `Live96` (`0x96`) streams, with bounded active-window ciphertext replay
/// filtering. Outbound 16-bit sequence wrapping remains disabled by default
/// unless enabled via [`Live96::set_allow_legacy_wrap`].
pub enum TransmitScope {
    VerifiedGeneration {
        key_generation: u64,
    },
    LegacyRelayAudio {
        key_generation: u64,
    },
    IsolatedCompatibilityTest {
        intent_id: [u8; 32],
        deadline_ms: u64,
        allow_known_audio_overlap: bool,
    },
}

/// Authenticated current-generation payload. Clear headers are not fully in AAD;
/// protected member equality and external source/room/roster checks remain needed.
/// Contents have no Debug/Serialize implementation.
pub struct OpenedPayload {
    pub packed_kind: u8,
    pub sequence: u16,
    sequence32: u32,
    extension_byte: u8,
    magic: u8,
    payload: Zeroizing<Vec<u8>>,
    epoch: MediaEpoch,
    context: MediaContext,
}
impl OpenedPayload {
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// Full 32-bit packet sequence (`u16` zero-extended for `Live96`, native 32-bit for `Live98`).
    pub fn sequence32(&self) -> u32 {
        self.sequence32
    }

    /// Header extension/data flag byte (`packet[17]` on `Live96`, `packet[19]` on `Live98`).
    pub fn extension_byte(&self) -> u8 {
        self.extension_byte
    }

    /// Wire envelope magic (`0x96` for `Live96`, `0x98` for `Live98`).
    pub fn magic(&self) -> u8 {
        self.magic
    }
}

/// One key/base/generation owner. No Clone, reset or implicit rekey is provided.
/// The 64-sequence audio / 256-sequence video RX window is a local policy; strict
/// modes reject rollover without a new generation, while legacy receive modes use
/// a 16-bit modular `Live96` window and optional outbound wrap via
/// [`Live96::set_allow_legacy_wrap`]. Socket-source validation must happen before `open`.
pub struct Live96 {
    key: Zeroizing<[u8; 32]>,
    base: Zeroizing<u64>,
    context: MediaContext,
    epoch: MediaEpoch,
    tx_scope: Option<TransmitScope>,
    receive_only: bool,
    prefer_live98_tx: bool,
    allow_legacy_wrap: bool,
    tx_wrapped_mask: u8,
    tx_full_cycle_mask: u8,
    rx_wrapped_mask: u8,
    first_tx_audio: u16,
    first_tx_video: u16,
    first_tx_control: u16,
    first_tx_rudp: u16,
    next_audio: u32,
    next_video: u32,
    next_qos: u32,
    next_control: u32,
    next_rudp: u32,
    clear_sequence: u32,
    rx_highest: BTreeMap<u8, u32>,
    rx_resync: BTreeMap<u8, window::ModularResync>,
    rx_seen: BTreeMap<u8, Box<[u64; 1024]>>,
    rx_high_seen: BTreeMap<u8, std::collections::BTreeSet<u32>>,
    rx_high_overflow: BTreeMap<u8, bool>,
    rx: BTreeMap<[u8; 8], Vec<[u8; 32]>>,
    /// Recently accepted Live98 ARQ packets (whose sequence is the sender's separate ARQ
    /// counter, skipping the video ledger) and mirrored main-ledger `0x06`/`0x67` packets,
    /// keyed as `(nonce_kind, ext_seq32, ciphertext digest)`.
    rx_arq: std::collections::VecDeque<(u8, u32, [u8; 32])>,
    legacy_receive_nonce_reuse: bool,
    receive_nonce_reuses: BTreeMap<u8, u64>,
    audio_overlaps: u64,
    closed: bool,
}
impl Live96 {
    pub fn new(
        key: [u8; 32],
        nonce_base: u64,
        context: MediaContext,
        epoch: MediaEpoch,
    ) -> Result<Self> {
        Self::create(key, nonce_base, context, epoch, false)
    }

    /// Receive-only room inspection can include relayed self-member packets.
    /// The caller still checks socket source and roster membership before any
    /// audio delivery. This instance can never acquire transmit permission.
    pub fn new_receive_only(
        key: [u8; 32],
        nonce_base: u64,
        context: MediaContext,
        epoch: MediaEpoch,
    ) -> Result<Self> {
        Self::create(key, nonce_base, context, epoch, true)
    }

    /// Legacy relay reception tolerates authenticated nonce reuse without
    /// resetting counters or granting transmit permission. Exact ciphertext
    /// replays are filtered within the active receive window; excess variants
    /// for one nonce are dropped rather than closing the receiver.
    ///
    /// For `Live96` (`0x96`) packets, the receive window tracks the 16-bit
    /// sequence modulo 65,536 with a bounded single-packet forward jump (3,000
    /// packets) and, for media families (`0x10`, `0x20`, `0x40`), two-tier
    /// consecutive-packet forward resync (3 packets up to 16,384; 64 packets
    /// for larger forward gaps up to 32,767, with rollback to the prior high on
    /// a fresh packet) so long calls whose peer wraps or suffers a long dropout
    /// continue to open without letting isolated or backward replays shift the
    /// window. As a tradeoff, ciphertexts from an earlier wrap cycle — or a
    /// consecutive multi-packet replay burst meeting the resync threshold — are
    /// no longer distinguished from future wrapped sequences once evicted from
    /// the active window.
    pub fn new_legacy_receive_only(
        key: [u8; 32],
        nonce_base: u64,
        context: MediaContext,
        epoch: MediaEpoch,
    ) -> Result<Self> {
        let mut channel = Self::create(key, nonce_base, context, epoch, true)?;
        channel.legacy_receive_nonce_reuse = true;
        Ok(channel)
    }

    /// Receive-only channel bound specifically to relay QoS member `0xffff` for
    /// inbound `0x30` S2P directives.
    pub fn new_relay_qos(
        key: [u8; 32],
        nonce_base: u64,
        room_id: u64,
        own_member: u16,
        connection_id: u16,
        epoch: MediaEpoch,
    ) -> Result<Self> {
        Self::new_legacy_receive_only(
            key,
            nonce_base,
            MediaContext {
                room_id,
                own_member,
                peer_member: 0xffff,
                connection_id,
            },
            epoch,
        )
    }

    /// Opt into `Live98` (`0x98`, 21-byte header, 32-bit sequence) for outbound media packets.
    pub fn set_prefer_live98_tx(&mut self, enabled: bool) {
        self.prefer_live98_tx = enabled;
    }

    /// Allow outbound `Live96` (`0x96`) sequence counters under
    /// [`TransmitScope::LegacyRelayAudio`] to wrap modulo 65,536 instead of
    /// failing closed at `u16::MAX`.
    ///
    /// Defaults to `false`. Enabling this trades per-call nonce uniqueness past
    /// 65,536 packets per stream family (and counts rather than closing on
    /// inbound peer packets whose counter climbs into our `0x30`/`0x50`/`0x70`
    /// start offset, while keeping outbound send-side skips strict before a
    /// wrap) for continuity in calls longer than ~20 minutes without an in-call
    /// rekey mechanism. It has no effect on [`TransmitScope::VerifiedGeneration`]
    /// or [`TransmitScope::IsolatedCompatibilityTest`], which always fail closed.
    pub fn set_allow_legacy_wrap(&mut self, enabled: bool) {
        self.allow_legacy_wrap = enabled;
    }

    fn create(
        key: [u8; 32],
        nonce_base: u64,
        context: MediaContext,
        epoch: MediaEpoch,
        receive_only: bool,
    ) -> Result<Self> {
        epoch.validate()?;
        ensure!(
            context.room_id != 0
                && nonce_base != 0
                && (receive_only || context.own_member != context.peer_member),
            "Invalid media room/member context"
        );
        Ok(Self {
            key: Zeroizing::new(key),
            base: Zeroizing::new(nonce_base),
            context,
            epoch,
            tx_scope: None,
            receive_only,
            prefer_live98_tx: false,
            allow_legacy_wrap: false,
            tx_wrapped_mask: 0,
            tx_full_cycle_mask: 0,
            rx_wrapped_mask: 0,
            first_tx_audio: 0,
            first_tx_video: 0,
            first_tx_control: 0,
            first_tx_rudp: 0,
            next_audio: 0,
            next_video: 0,
            next_qos: 0,
            next_control: 0,
            next_rudp: 0,
            clear_sequence: 0,
            rx_highest: BTreeMap::new(),
            rx_resync: BTreeMap::new(),
            rx_seen: BTreeMap::new(),
            rx_high_seen: BTreeMap::new(),
            rx_high_overflow: BTreeMap::new(),
            rx: BTreeMap::new(),
            rx_arq: std::collections::VecDeque::new(),
            legacy_receive_nonce_reuse: false,
            receive_nonce_reuses: BTreeMap::new(),
            audio_overlaps: 0,
            closed: false,
        })
    }
    fn check(&mut self, current: MediaEpoch) -> Result<()> {
        if self.closed || self.epoch != current {
            self.close();
            bail!(LiveMediaError::GenerationClosed);
        }
        Ok(())
    }
    pub fn authorize_transmit(&mut self, current: MediaEpoch, scope: TransmitScope) -> Result<()> {
        self.check(current)?;
        ensure!(!self.receive_only, "Receive-only media cannot transmit");
        ensure!(
            self.tx_scope.is_none(),
            "Media transmit scope already installed"
        );
        match &scope {
            TransmitScope::VerifiedGeneration { key_generation }
            | TransmitScope::LegacyRelayAudio { key_generation } => ensure!(
                *key_generation == current.key_generation,
                "Media key generation mismatch"
            ),
            TransmitScope::IsolatedCompatibilityTest {
                intent_id,
                deadline_ms,
                ..
            } => ensure!(
                *intent_id != [0; 32] && *deadline_ms != 0,
                "Missing isolated media test scope"
            ),
        };
        if matches!(scope, TransmitScope::LegacyRelayAudio { .. }) {
            self.first_tx_audio = self.legacy_start(b"agent-wechat/live96/audio-start/v1")?;
            self.next_audio = u32::from(self.first_tx_audio);
            self.first_tx_video = self.legacy_start(b"agent-wechat/live96/video-start/v1")?;
            self.next_video = u32::from(self.first_tx_video);
            self.first_tx_control =
                self.legacy_reserved_start(b"agent-wechat/live96/control-start/v1")?;
            self.next_control = u32::from(self.first_tx_control);
            self.first_tx_rudp =
                self.legacy_reserved_start(b"agent-wechat/live96/rudp-start/v1")?;
            self.next_rudp = u32::from(self.first_tx_rudp);
            self.legacy_receive_nonce_reuse = true;
        }
        self.tx_scope = Some(scope);
        Ok(())
    }
    fn legacy_start(&self, domain: &[u8]) -> Result<u16> {
        let room = self.context.room_id.to_le_bytes();
        let base = self.base.to_le_bytes();
        let member = self.context.own_member.to_le_bytes();
        let digest = hmac_sha256_slices(&self.key[..], &[domain, &room, &base, &member])?;
        let prefix = u32::from_le_bytes(digest[..4].try_into()?);
        Ok((prefix % u32::from(MAX_LEGACY_AUDIO_START) + 1) as u16)
    }
    /// Derive a sender start sequence for a low-rate kind (`0x70` control, `0x50` RUDP).
    fn legacy_reserved_start(&self, domain: &[u8]) -> Result<u16> {
        let room = self.context.room_id.to_le_bytes();
        let base = self.base.to_le_bytes();
        let member = self.context.own_member.to_le_bytes();
        let digest = hmac_sha256_slices(&self.key[..], &[domain, &room, &base, &member])?;
        let prefix = u32::from_le_bytes(digest[..4].try_into()?);
        // Reserve 0..1024 for peers that start these kinds at 0 while keeping
        // >31,000 sequences available below u16::MAX.
        Ok((1024 + (prefix % 32_768)) as u16)
    }
    fn tx_check(&mut self, current: MediaEpoch, now_ms: u64) -> Result<()> {
        self.check(current)?;
        match &self.tx_scope {
            None => bail!("Media transmission is not authorized"),
            Some(
                TransmitScope::VerifiedGeneration { .. } | TransmitScope::LegacyRelayAudio { .. },
            ) => Ok(()),
            Some(TransmitScope::IsolatedCompatibilityTest { deadline_ms, .. }) => {
                if now_ms >= *deadline_ms {
                    self.close();
                    bail!("Isolated media test expired");
                }
                Ok(())
            }
        }
    }
    fn nonce32(&self, kind: u8, sequence: u32) -> [u8; 8] {
        self.base
            .wrapping_add(u64::from(kind) << 32)
            .wrapping_add(u64::from(sequence))
            .to_le_bytes()
    }
    fn legacy_wrap_tx_enabled(&self) -> bool {
        self.allow_legacy_wrap
            && matches!(self.tx_scope, Some(TransmitScope::LegacyRelayAudio { .. }))
    }

    /// True once outbound legacy wrap is opted in and either side has wrapped
    /// `nonce_kind`'s 16-bit family. Low-rate control/RUDP streams (`0x50`,
    /// `0x70`) start at a member-bound offset `>= 1024`, keeping pre-wrap
    /// cross-direction guards active in short calls until the family wraps.
    fn family_wrap_relaxation_active(&self, nonce_kind: u8) -> bool {
        self.legacy_wrap_tx_enabled()
            && window::family_wrap_bit(nonce_kind)
                .is_some_and(|bit| ((self.tx_wrapped_mask | self.rx_wrapped_mask) & bit) != 0)
    }

    fn first_tx_for_family(&self, nonce_kind: u8) -> u32 {
        match nonce_kind & 0xf0 {
            0x10 => u32::from(self.first_tx_audio),
            0x20 => u32::from(self.first_tx_video),
            0x30 => 0,
            0x50 => u32::from(self.first_tx_rudp),
            0x70 => u32::from(self.first_tx_control),
            _ => 0,
        }
    }

    fn tx_has_used(&self, nonce_kind: u8, sequence32: u32) -> bool {
        let own_next = match nonce_kind & 0xf0 {
            0x10 => self.next_audio,
            0x20 => self.next_video,
            0x30 => self.next_qos,
            0x50 => self.next_rudp,
            0x70 => self.next_control,
            _ => return false,
        };
        let first_tx = self.first_tx_for_family(nonce_kind);
        let bit = window::family_wrap_bit(nonce_kind);
        let wrapped = bit.is_some_and(|b| (self.tx_wrapped_mask & b) != 0);
        let full_cycle = bit.is_some_and(|b| (self.tx_full_cycle_mask & b) != 0);
        if full_cycle {
            sequence32 <= u32::from(u16::MAX) || sequence32 < own_next
        } else if wrapped {
            sequence32 < own_next || (sequence32 <= u32::from(u16::MAX) && sequence32 >= first_tx)
        } else {
            sequence32 < own_next && sequence32 >= first_tx
        }
    }

    fn diagnostic_overlap(&mut self, kind: u8, inbound_peer: bool) -> Result<()> {
        // Outbound sealing keeps pre-wrap cross-direction guards strict on
        // 0x30/0x50/0x70 until that family wraps. On inbound receive when
        // legacy wrap is opted in, count overlaps if a peer starting at 0
        // climbs into our low-rate start offset (>= 1024) instead of closing
        // the call channel.
        let allowed_family = kind == 0x10
            || (kind & 0xf0) == 0x20
            || self.family_wrap_relaxation_active(kind)
            || (inbound_peer
                && self.legacy_wrap_tx_enabled()
                && window::family_wrap_bit(kind).is_some());
        if allowed_family
            && matches!(
                self.tx_scope,
                Some(
                    TransmitScope::LegacyRelayAudio { .. }
                        | TransmitScope::IsolatedCompatibilityTest {
                            allow_known_audio_overlap: true,
                            ..
                        }
                )
            )
        {
            self.audio_overlaps = self
                .audio_overlaps
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("Media diagnostic count exhausted"))?;
            Ok(())
        } else {
            self.close();
            bail!(LiveMediaError::CrossDirectionNonceReuse)
        }
    }
    pub fn known_audio_overlaps(&self) -> u64 {
        self.audio_overlaps
    }
    pub fn received_nonce_reuses(&self) -> &BTreeMap<u8, u64> {
        &self.receive_nonce_reuses
    }
    pub fn seal_audio(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        conf_payload: &[u8],
    ) -> Result<Vec<u8>> {
        parse_ordinary95(conf_payload)?;
        self.seal_inner(
            current,
            now_ms,
            0x10,
            0,
            self.prefer_live98_tx,
            conf_payload,
        )
    }

    /// Seal one MP/iLink video payload (`packed_kind = 0x20 | stream_id`, `ext_byte = is_data`).
    pub fn seal_video(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        stream_id: u8,
        is_data: bool,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        let kind = 0x20 | (stream_id & 0x0f);
        self.seal_inner(
            current,
            now_ms,
            kind,
            u8::from(is_data),
            self.prefer_live98_tx,
            payload,
        )
    }

    /// Seal one peer-to-peer video RTCP packet (`0x66` `IRequest`).
    /// Wire byte 14 carries `0x60 | stream_id`, while the AEAD nonce uses `kind & 0x2f`
    /// and shares the video sequence counter (`GetSeqIndex` slot 12).
    pub fn seal_video_rtcp(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        stream_id: u8,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        let kind = 0x60 | (stream_id & 0x0f);
        self.seal_inner(current, now_ms, kind, 0, self.prefer_live98_tx, payload)
    }

    /// Seal one peer-to-peer `0x06` video ARQ/NACK packet on `packed_kind = 0x60 | stream_id`.
    /// Uses the active session envelope (`Live96` with `ext_byte = 0`, or `Live98` with
    /// `ext_byte = 2` when `prefer_live98_tx` is enabled) and advances the shared video
    /// sequence counter to preserve nonce uniqueness.
    pub fn seal_video_nack(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        stream_id: u8,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        let kind = 0x60 | (stream_id & 0x0f);
        let ext_byte = if self.prefer_live98_tx { 2 } else { 0 };
        self.seal_inner(
            current,
            now_ms,
            kind,
            ext_byte,
            self.prefer_live98_tx,
            payload,
        )
    }

    /// Seal one MP QoS P2S telemetry packet (`packed_kind = 0x30`).
    pub fn seal_qos_p2s(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        self.seal_inner(current, now_ms, 0x30, 0, self.prefer_live98_tx, payload)
    }

    /// Seal one in-band RUDP packet (`packed_kind = 0x50`, relay command `0xd9`), such as
    /// a feedback acknowledgement. Sequence numbers the peer already used for `0x50` are
    /// skipped so no nonce is reused; returns `Ok(None)`, sending nothing, if a short run
    /// of following sequence numbers is also taken (unless [`Self::set_allow_legacy_wrap`]
    /// is enabled under [`TransmitScope::LegacyRelayAudio`] and the `0x50` family has
    /// wrapped, in which case it falls back to sealing at the current sequence with unit
    /// stride).
    pub fn seal_rudp(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        payload: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        self.check(current)?;
        let wrap_tx = self.legacy_wrap_tx_enabled();
        let start = self.next_rudp;
        let mut candidate = start;
        let mut crossed_wrap = false;
        let mut crossed_full_cycle = false;
        let bit = window::family_wrap_bit(0x50).unwrap_or(0);
        let already_wrapped = (self.tx_wrapped_mask & bit) != 0;
        for _ in 0..MAX_RUDP_SEQUENCE_SKIP {
            if !self.rx_seen_contains(0x50, candidate) {
                self.next_rudp = candidate;
                if crossed_wrap {
                    self.tx_wrapped_mask |= bit;
                }
                if crossed_full_cycle {
                    self.tx_full_cycle_mask |= bit;
                }
                return Ok(Some(self.seal(current, now_ms, 0x50, payload)?));
            }
            if wrap_tx {
                let seq16 = candidate & u32::from(u16::MAX);
                if (already_wrapped || crossed_wrap) && seq16 >= u32::from(self.first_tx_rudp) {
                    crossed_full_cycle = true;
                }
                if seq16 == u32::from(u16::MAX) {
                    crossed_wrap = true;
                }
                candidate = (seq16 + 1) & u32::from(u16::MAX);
            } else {
                candidate = candidate.saturating_add(1);
            }
        }
        if self.family_wrap_relaxation_active(0x50) {
            // Once 0x50 has wrapped, keep consecutive +1 stride when all skip
            // candidates are occupied so the peer's 64-packet reorder window
            // stays intact; `seal` updates wrap masks accurately for `start`.
            self.next_rudp = start;
            return Ok(Some(self.seal(current, now_ms, 0x50, payload)?));
        }
        self.next_rudp = candidate;
        if crossed_wrap {
            self.tx_wrapped_mask |= bit;
        }
        if crossed_full_cycle {
            self.tx_full_cycle_mask |= bit;
        }
        Ok(None)
    }

    fn seal(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        kind: u8,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        self.seal_inner(current, now_ms, kind, 0, false, payload)
    }

    fn seal_inner(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        wire_kind: u8,
        ext_byte: u8,
        use_live98: bool,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        self.tx_check(current, now_ms)?;
        ensure!(
            !payload.is_empty() && payload.len() <= 1482,
            "Invalid media payload extent"
        );
        // Official EncryptLive96/EncryptLive98 masks 0x60..0x6f with 0x2f for the AEAD nonce.
        let nonce_kind = if (wire_kind & 0xf0) == 0x60 {
            wire_kind & 0x2f
        } else {
            wire_kind
        };
        let wrap_tx = self.legacy_wrap_tx_enabled();
        let wrap_live96 = !use_live98 && wrap_tx;
        let max_seq = if use_live98 {
            u32::MAX - 1
        } else {
            u32::from(u16::MAX)
        };
        let next = match wire_kind & 0xf0 {
            0x10 if wire_kind == 0x10 => &mut self.next_audio,
            0x20 | 0x60 => &mut self.next_video,
            0x30 if wire_kind == 0x30 => &mut self.next_qos,
            0x50 if wire_kind == 0x50 => &mut self.next_rudp,
            0x70 if wire_kind == 0x70 => &mut self.next_control,
            _ => bail!("Unsupported media sender family"),
        };
        let sequence = if wrap_live96 {
            let seq = *next & u32::from(u16::MAX);
            *next = (seq + 1) & u32::from(u16::MAX);
            seq
        } else {
            ensure!(
                *next <= max_seq && (wrap_tx || self.clear_sequence < u32::MAX),
                "Media sequence exhausted; verified rekey required"
            );
            let seq = *next;
            *next += 1;
            seq
        };
        let nonce = self.nonce32(nonce_kind, sequence);
        let seen_overlap = if sequence <= u32::from(u16::MAX) {
            self.rx_seen_contains(nonce_kind, sequence)
        } else {
            self.rx_high_overflow
                .get(&nonce_kind)
                .copied()
                .unwrap_or(false)
                || self
                    .rx_high_seen
                    .get(&nonce_kind)
                    .is_some_and(|seen| seen.contains(&sequence))
        };
        if seen_overlap {
            self.diagnostic_overlap(nonce_kind, false)?;
        }
        if wrap_live96 {
            if let Some(bit) = window::family_wrap_bit(nonce_kind) {
                if (self.tx_wrapped_mask & bit) != 0
                    && sequence >= self.first_tx_for_family(nonce_kind)
                {
                    self.tx_full_cycle_mask |= bit;
                }
                if sequence == u32::from(u16::MAX) {
                    self.tx_wrapped_mask |= bit;
                }
            }
        }
        let mut protected = Zeroizing::new(Vec::with_capacity(payload.len() + 2));
        protected.extend(self.context.own_member.to_le_bytes());
        protected.extend(payload);
        let cipher = seal_original(&self.key, nonce, &protected)?;
        let hdr_len = if use_live98 { HEADER_LIVE98 } else { HEADER };
        let mut packet = Vec::with_capacity(hdr_len + cipher.len());
        if use_live98 {
            packet.extend([0x98, HEADER_LIVE98 as u8]);
        } else {
            packet.extend([0x96, HEADER as u8]);
        }
        packet.extend(self.context.room_id.to_le_bytes());
        packet.extend(self.context.own_member.to_le_bytes());
        packet.extend((self.clear_sequence as u16).to_le_bytes());
        packet.push(wire_kind);
        if use_live98 {
            packet.extend(sequence.to_le_bytes());
        } else {
            packet.extend((sequence as u16).to_le_bytes());
        }
        packet.extend([ext_byte, self.context.connection_id as u8]);
        packet.extend(cipher);
        self.clear_sequence = if wrap_tx {
            self.clear_sequence.wrapping_add(1)
        } else {
            self.clear_sequence + 1
        };
        Ok(packet)
    }
    pub fn open(&mut self, current: MediaEpoch, packet: &[u8]) -> Result<Option<OpenedPayload>> {
        self.check(current)?;
        let hdr_len = live_header_len(packet)?;
        let magic = packet[0];
        let member = u16::from_le_bytes(packet[10..12].try_into()?);
        ensure!(
            u64::from_le_bytes(packet[2..10].try_into()?) == self.context.room_id
                && member == self.context.peer_member,
            LiveMediaError::RoomOrMemberMismatch
        );
        let kind = packet[14];
        let (sequence32, ext_byte) = if magic == 0x98 {
            (u32::from_le_bytes(packet[15..19].try_into()?), packet[19])
        } else {
            (
                u32::from(u16::from_le_bytes(packet[15..17].try_into()?)),
                packet[17],
            )
        };
        // Accept all seven Live packet families (`0x10..=0x70`) with any cleartext
        // extension byte, matching official `ParseRelayDataPktChaChaLive`. Only verified
        // `0x67` ARQ retransmissions and `0x06` NACKs bypass the main sequence window.
        let family_ok = match kind & 0xf0 {
            0x10 | 0x30 | 0x50 | 0x70 => kind == (kind & 0xf0),
            0x20 | 0x40 | 0x60 => true,
            _ => false,
        };
        ensure!(family_ok, LiveMediaError::UnsupportedFamilyOrExtension);
        let nonce_kind = if (kind & 0xf0) == 0x60 {
            kind & 0x2f
        } else {
            kind
        };
        let nonce = self.nonce32(nonce_kind, sequence32);
        let clear = open_original(&self.key, nonce, &packet[hdr_len..])?;
        ensure!(
            clear.len() > 2
                && clear.len() <= 1484
                && u16::from_le_bytes(clear[..2].try_into()?) == self.context.peer_member,
            LiveMediaError::ProtectedMemberMismatch
        );
        let digest: [u8; 32] = sha256_array(&packet[hdr_len..]);
        // Verified Live98 `0x67` ARQ retransmissions (ext 4) and `0x06` NACKs (ext 2)
        // carry the sender's separate ARQ counter in bytes 15..18, so they use the
        // retransmission ledger. Any other payload with those unauthenticated extension
        // bytes falls through to the main sequence ledger so relabelling cannot bypass
        // replay protection. Main-ledger `0x67`/`0x06` packets are also mirrored to
        // `rx_arq` on admission so relabelling them after `VIDEO_WINDOW` eviction cannot
        // replay them through the ARQ ledger.
        let arq_retransmit_payload = matches!(nonce_kind & 0xf0, 0x20 | 0x40)
            && clear.get(2) == Some(&VIDEO_ARQ_RESPONSE_PREFIX);
        let arq_nack_payload = (nonce_kind & 0xf0) == 0x20 && clear.get(2) == Some(&0x06);
        let arq_retransmit = magic == 0x98
            && ext_byte == LIVE98_EXT_ARQ_RETRANSMIT
            && matches!(kind & 0xf0, 0x20 | 0x40)
            && arq_retransmit_payload;
        let arq_nack = magic == 0x98
            && ext_byte == LIVE98_EXT_ARQ_NACK
            && matches!(kind & 0xf0, 0x20 | 0x60)
            && arq_nack_payload;
        let ledger = if arq_retransmit || arq_nack {
            RxLedger::Arq
        } else if arq_retransmit_payload || arq_nack_payload {
            RxLedger::MainAndArq
        } else {
            RxLedger::MainOnly
        };
        if !self.admit_rx_packet(magic, nonce, nonce_kind, sequence32, digest, ledger)? {
            return Ok(None);
        }
        // RX connection ID is not assumed equal to the local TX connection ID.
        Ok(Some(OpenedPayload {
            packed_kind: kind,
            sequence: sequence32 as u16,
            sequence32,
            extension_byte: ext_byte,
            magic,
            payload: Zeroizing::new(clear[2..].to_vec()),
            epoch: current,
            context: self.context,
        }))
    }

    fn record_rx_arq(&mut self, nonce_kind: u8, sequence32: u32, digest: [u8; 32]) {
        if self.rx_arq.len() >= MAX_ARQ_RETRANSMIT_HISTORY {
            self.rx_arq.pop_front();
        }
        self.rx_arq.push_back((nonce_kind, sequence32, digest));
    }

    /// Admit an authenticated packet into either the Live98 ARQ ledger or the main
    /// replay ledger. Exact `(nonce, digest)` duplicates are cross-checked across both
    /// ledgers first so mutating unauthenticated header bytes (`kind`, `ext_byte`, or
    /// `magic`) cannot replay an already-accepted packet or trigger a false nonce
    /// conflict across ledgers.
    fn admit_rx_packet(
        &mut self,
        magic: u8,
        nonce: [u8; 8],
        nonce_kind: u8,
        sequence32: u32,
        digest: [u8; 32],
        ledger: RxLedger,
    ) -> Result<bool> {
        if self
            .rx
            .get(&nonce)
            .is_some_and(|previous| previous.contains(&digest))
            || (ledger != RxLedger::MainOnly
                && self
                    .rx_arq
                    .iter()
                    .any(|&(k, s, d)| k == nonce_kind && s == sequence32 && d == digest))
        {
            return Ok(false);
        }
        if ledger == RxLedger::Arq {
            self.record_rx_arq(nonce_kind, sequence32, digest);
            return Ok(true);
        }
        if let Some(previous) = self.rx.get(&nonce) {
            if !self.legacy_receive_nonce_reuse {
                self.close();
                bail!(LiveMediaError::NonceConflict);
            }
            let count = self.receive_nonce_reuses.entry(nonce_kind).or_default();
            *count = count.saturating_add(1);
            if previous.len() >= MAX_NONCE_VARIANTS {
                return Ok(false);
            }
        }
        // A sequence the peer already used before this packet was either skipped by our
        // sender (`seal_rudp`) or caught when we sealed (`seal_inner`), so a later peer
        // packet at that sequence is not a new cross-direction reuse.
        let peer_used_first = self.rx_seen_contains(nonce_kind, sequence32);
        // Retire every authenticated, sender-bound nonce before payload classification.
        // Fixed 65536-bit ledgers preserve known cross-direction overlap checks
        // after ciphertext digests leave the smaller reordering window; sequences
        // above u16::MAX (Live98) are tracked in a bounded high-sequence set that
        // fails closed on overflow in strict modes and slides with the window in
        // legacy receive modes.
        if sequence32 <= u32::from(u16::MAX) {
            let seen = self
                .rx_seen
                .entry(nonce_kind)
                .or_insert_with(|| Box::new([0; 1024]));
            let s = sequence32 as usize;
            seen[s / 64] |= 1u64 << (s % 64);
        } else if !self.legacy_receive_nonce_reuse {
            let high_seen = self.rx_high_seen.entry(nonce_kind).or_default();
            if high_seen.len() < 4096 {
                high_seen.insert(sequence32);
            } else if !high_seen.contains(&sequence32) {
                self.rx_high_overflow.insert(nonce_kind, true);
            }
        }
        let window = if matches!(nonce_kind & 0xf0, 0x20 | 0x40) {
            VIDEO_WINDOW
        } else {
            WINDOW
        };
        let admit = window::admit_rx_window(
            &mut self.rx_highest,
            &mut self.rx_resync,
            &mut self.rx,
            &mut self.rx_high_seen,
            *self.base,
            magic,
            self.legacy_receive_nonce_reuse,
            nonce_kind,
            sequence32,
            window,
        );
        if matches!(admit, window::AdmitOutcome::Admitted { crossed_wrap: true }) {
            if let Some(bit) = window::family_wrap_bit(nonce_kind) {
                self.rx_wrapped_mask |= bit;
            }
        }
        if !peer_used_first && self.tx_has_used(nonce_kind, sequence32) {
            self.diagnostic_overlap(nonce_kind, true)?;
        }
        if matches!(admit, window::AdmitOutcome::Rejected) {
            return Ok(false);
        }
        if sequence32 > u32::from(u16::MAX) && self.legacy_receive_nonce_reuse {
            self.rx_high_seen
                .entry(nonce_kind)
                .or_default()
                .insert(sequence32);
        }
        self.rx.entry(nonce).or_default().push(digest);
        if ledger == RxLedger::MainAndArq {
            self.record_rx_arq(nonce_kind, sequence32, digest);
        }
        Ok(true)
    }
    /// Send the initial `0x70` faking_type1 probe (`[8, 1, 18, 2, 8, 1]`) after
    /// relay check-in completes, matching official clients.
    pub fn seal_probe_init(&mut self, current: MediaEpoch, now_ms: u64) -> Result<Vec<u8>> {
        self.check(current)?;
        self.seal(current, now_ms, 0x70, &[8, 1, 18, 2, 8, 1])
    }

    /// Reply only to the exact selected authenticated faking_type1 probe. A
    /// periodic/control response receives no echo. No general control sender is
    /// inferred, and retries would consume another semantic operation.
    pub fn reply_to_probe(
        &mut self,
        current: MediaEpoch,
        now_ms: u64,
        opened: &OpenedPayload,
    ) -> Result<Option<Vec<u8>>> {
        self.check(current)?;
        ensure!(
            opened.epoch == current && opened.context == self.context,
            "Stale authenticated control payload"
        );
        if opened.packed_kind != 0x70 {
            return Ok(None);
        }
        match opened.payload() {
            [8, 1, 18, 2, 8, 1] => {
                // Avoid consuming an inbound peer nonce before 0x70 wraps: when
                // legacy wrap is enabled, skip past peer-used sequences (like
                // `seal_rudp`) so a peer climbing past `next_control` does not
                // stall probe replies; otherwise omit the reply.
                if !self.family_wrap_relaxation_active(0x70) {
                    if self.legacy_wrap_tx_enabled() {
                        if !self.advance_pre_wrap_control_slot() {
                            return Ok(None);
                        }
                    } else if self.rx_seen_contains(0x70, self.next_control) {
                        return Ok(None);
                    }
                }
                Ok(Some(self.seal(
                    current,
                    now_ms,
                    0x70,
                    &[8, 1, 18, 2, 8, 2],
                )?))
            }
            [8, 1, 18, 2, 8, 0 | 2] => Ok(None),
            // Other authenticated control messages have no implemented reply.
            // Ignore them without inventing a response or stopping audio.
            _ => Ok(None),
        }
    }

    fn advance_pre_wrap_control_slot(&mut self) -> bool {
        let mut candidate = self.next_control;
        let mut crossed_wrap = false;
        let mut crossed_full_cycle = false;
        let bit = window::family_wrap_bit(0x70).unwrap_or(0);
        let already_wrapped = (self.tx_wrapped_mask & bit) != 0;
        for _ in 0..MAX_RUDP_SEQUENCE_SKIP {
            if !self.rx_seen_contains(0x70, candidate) {
                self.next_control = candidate;
                if crossed_wrap {
                    self.tx_wrapped_mask |= bit;
                }
                if crossed_full_cycle {
                    self.tx_full_cycle_mask |= bit;
                }
                return true;
            }
            let seq16 = candidate & u32::from(u16::MAX);
            if (already_wrapped || crossed_wrap) && seq16 >= u32::from(self.first_tx_control) {
                crossed_full_cycle = true;
            }
            if seq16 == u32::from(u16::MAX) {
                crossed_wrap = true;
            }
            candidate = (seq16 + 1) & u32::from(u16::MAX);
        }
        self.next_control = candidate;
        if crossed_wrap {
            self.tx_wrapped_mask |= bit;
        }
        if crossed_full_cycle {
            self.tx_full_cycle_mask |= bit;
        }
        false
    }
    /// True when the peer already used `sequence` for `nonce_kind` (16-bit ledger only).
    fn rx_seen_contains(&self, nonce_kind: u8, sequence: u32) -> bool {
        sequence <= u32::from(u16::MAX)
            && self.rx_seen.get(&nonce_kind).is_some_and(|seen| {
                let s = sequence as usize;
                seen[s / 64] & (1u64 << (s % 64)) != 0
            })
    }
    pub fn close(&mut self) {
        self.key = Zeroizing::new([0; 32]);
        self.base = Zeroizing::new(0);
        self.tx_scope = None;
        self.tx_wrapped_mask = 0;
        self.tx_full_cycle_mask = 0;
        self.rx_wrapped_mask = 0;
        self.closed = true;
        self.rx.clear();
        self.rx_arq.clear();
        self.rx_highest.clear();
        self.rx_resync.clear();
        self.rx_seen.clear();
        self.rx_high_seen.clear();
        self.rx_high_overflow.clear();
    }
}

/// Member metadata accompanying one nested audio payload. The member list does
/// not establish independent PCM tracks or prove that every listed member spoke.
pub struct AggregateAudio<'a> {
    pub members: Vec<(u16, u8)>,
    pub nested_kind: u8,
    pub nested_payload: &'a [u8],
}

/// Header marker for classifying an ordinary audio variant. This does not
/// validate its codec body or grant decoder admission.
pub fn ordinary_audio_marker(payload: &[u8]) -> Option<[u8; 2]> {
    (payload.len() >= 6 && payload[0] == 1).then(|| [payload[4], payload[5]])
}

pub fn parse_aggregate_audio(payload: &[u8]) -> Result<AggregateAudio<'_>> {
    ensure!(
        payload.len() >= 3 && payload.len() <= 1482 && payload[0] == 0x65,
        "Invalid aggregate audio extent"
    );
    let count = usize::from(payload[1]);
    ensure!(count <= 128, "Too many aggregate audio members");
    let end = 2 + 3 * count;
    ensure!(
        end + 1 < payload.len() && matches!(payload[end], 1 | 19),
        "Truncated or unsupported aggregate audio"
    );
    let members = payload[2..end]
        .chunks_exact(3)
        .map(|entry| (u16::from_le_bytes([entry[0], entry[1]]), entry[2]))
        .collect();
    Ok(AggregateAudio {
        members,
        nested_kind: payload[end],
        nested_payload: &payload[end + 1..],
    })
}

/// Configured ordinary95/74 N1 sender for format106.
pub fn ordinary95_single(
    metadata: u8,
    sequence: u16,
    timestamp: u32,
    frame: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        !frame.is_empty() && frame.len() <= 1023 && 15 + frame.len() <= MAX_CONF,
        "Invalid ordinary95 primary extent"
    );
    let mut out = Vec::with_capacity(15 + frame.len());
    out.extend([1, metadata, 0, 0, 0x95, 0x74]);
    out.extend(sequence.to_be_bytes());
    out.extend(timestamp.to_be_bytes());
    out.push(1);
    out.extend((frame.len() as i16).to_le_bytes());
    out.extend(frame);
    Ok(out)
}

/// Configured ordinary95/74 N2 sender. RTP sequence/time identify the LAST
/// primary, independent from cryptographic counters and clear room sequence.
pub fn ordinary95_pair(
    metadata: u8,
    last_sequence: u16,
    last_timestamp: u32,
    first: &[u8],
    second: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        !first.is_empty()
            && !second.is_empty()
            && first.len() <= 1023
            && second.len() <= 1023
            && 17 + first.len() + second.len() <= MAX_CONF,
        "Invalid ordinary95 primary extent"
    );
    let mut out = Vec::with_capacity(17 + first.len() + second.len());
    out.extend([1, metadata, 0, 0, 0x95, 0x74]);
    out.extend(last_sequence.to_be_bytes());
    out.extend(last_timestamp.to_be_bytes());
    out.push(2);
    out.extend((first.len() as i16).to_le_bytes());
    out.extend((second.len() as i16).to_le_bytes());
    out.extend(first);
    out.extend(second);
    Ok(out)
}

/// Encoded Opus primaries, not decoded audio. The caller must establish that the
/// current negotiation selects this codec/layout before decoding.
pub struct OrdinaryAudio<'a> {
    pub metadata: [u8; 4],
    pub last_sequence: u16,
    pub last_timestamp: u32,
    pub primaries: Vec<&'a [u8]>,
}
pub fn parse_ordinary95(payload: &[u8]) -> Result<OrdinaryAudio<'_>> {
    ensure!(
        (16..=MAX_CONF).contains(&payload.len())
            && payload[0] == 1
            && payload[4..6] == [0x95, 0x74],
        "Unsupported ordinary95 audio shape"
    );
    let count = usize::from(payload[12]);
    ensure!(
        (1..=3).contains(&count) && 13 + 2 * count <= payload.len(),
        "Invalid ordinary95 primary count"
    );
    let mut cursor = 13 + 2 * count;
    let mut primaries = Vec::with_capacity(count);
    for n in 0..count {
        let length = i16::from_le_bytes(payload[13 + 2 * n..15 + 2 * n].try_into()?);
        ensure!(
            (1..=1023).contains(&length),
            "Invalid ordinary95 primary length"
        );
        let length = length as usize;
        ensure!(
            length <= payload.len() - cursor,
            "Truncated ordinary95 primary"
        );
        primaries.push(&payload[cursor..cursor + length]);
        cursor += length;
    }
    ensure!(cursor == payload.len(), "Trailing ordinary95 bytes");
    Ok(OrdinaryAudio {
        metadata: payload[..4].try_into()?,
        last_sequence: u16::from_be_bytes(payload[6..8].try_into()?),
        last_timestamp: u32::from_be_bytes(payload[8..12].try_into()?),
        primaries,
    })
}
fn xor(key: &[u8; 32], nonce: [u8; 8], counter: u64, input: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    chacha20_xor(key, nonce, counter, input)
}
fn tag(key: &[u8; 32], nonce: [u8; 8], cipher: &[u8]) -> Result<[u8; 16]> {
    let one = xor(key, nonce, 0, &[0; 32])?;
    let one_key: [u8; 32] = one.as_slice().try_into()?;
    let zero = 0u64.to_le_bytes();
    let length = (cipher.len() as u64).to_le_bytes();
    poly1305_mac(&one_key, &[&zero, cipher, &length])
}
pub(super) fn seal_original(key: &[u8; 32], nonce: [u8; 8], clear: &[u8]) -> Result<Vec<u8>> {
    ensure!(clear.len() <= 1484, "Call cipher input too large");
    let cipher = xor(key, nonce, 1, clear)?;
    let tag = tag(key, nonce, &cipher)?;
    let mut out = Vec::with_capacity(cipher.len() + 16);
    out.extend(&*cipher);
    out.extend(tag);
    Ok(out)
}
pub(super) fn open_original(
    key: &[u8; 32],
    nonce: [u8; 8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        (16..=1500).contains(&sealed.len()),
        "Invalid call ciphertext extent"
    );
    let (cipher, expected) = sealed.split_at(sealed.len() - 16);
    let actual = tag(key, nonce, cipher)?;
    ensure!(
        constant_time_eq(&actual, expected),
        LiveMediaError::AuthenticationFailed
    );
    xor(key, nonce, 1, cipher)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod wrap_tests;
