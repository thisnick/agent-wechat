//! Legacy VoIP relay data packet codecs (`0x97`/`0x75` ChaCha20-Poly1305 and
//! legacy `0x76`/`0xd7` RC4-subheader + strided-XOR packets) plus legacy
//! compressed-RTP audio framing (`0x85`/`0x95`/`0x87`/`0x97`, Opus `0x74` and
//! SILK `0x77`/`0x7a`).

use super::audio_packet::{open_original, parse_ordinary95, seal_original};
use crate::crypto::md5_array;
use anyhow::{bail, ensure, Result};
use zeroize::Zeroizing;

/// Wire header magic for legacy ChaCha20-Poly1305 v2 (`encrypt_strategy == 6`).
pub const LEGACY_MAGIC_97: u8 = 0x97;
/// Wire header magic for legacy ChaCha20-Poly1305 v1 (`encrypt_strategy == 5`).
pub const LEGACY_MAGIC_75: u8 = 0x75;
/// Wire header magic for legacy 64-bit room-ID XOR/RC4 packet (`encrypt_strategy < 5`).
pub const LEGACY_MAGIC_D7: u8 = 0xd7;
/// Wire `data_type` byte for legacy voice audio datagrams.
pub const LEGACY_DATA_TYPE_AUDIO: u8 = 0x76;
/// Cleartext header length of a `0x97` packet.
pub const LEGACY_HEADER_97: usize = 17;
/// Cleartext header length of a `0x75` packet.
pub const LEGACY_HEADER_75: usize = 15;

/// RTP payload type for wideband Opus (`16 kHz / 20 ms`, codec `17`).
pub const LEGACY_PT_OPUS_WB: u8 = 0x74;
/// Primary RTP payload type for wideband SILK v3 (`16 kHz / 20 ms`, codec `4`).
pub const LEGACY_PT_SILK_WB: u8 = 0x77;
/// Alternate RTP payload type for wideband SILK v3 (`16 kHz / 20 ms`, codec `4`).
pub const LEGACY_PT_SILK_WB_ALT: u8 = 0x7a;

/// Envelope format selected for outbound legacy relay media datagrams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyEnvelopeKind {
    /// Magic `0x97`, 17-byte big-endian header (`encrypt_strategy == 6`).
    V97,
    /// Magic `0x75`, 15-byte big-endian header (`encrypt_strategy == 5`).
    V75,
    /// Legacy 32-bit/64-bit relay data packet with RC4 subheader and 30/16
    /// strided XOR (`encrypt_strategy == 0` / `< 5`).
    LegacyXor,
}

/// Negotiated legacy voice codec carried inside compressed-RTP audio packets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyAudioCodec {
    /// Wideband Opus (`16 kHz / 20 ms`, payload type `0x74`).
    Opus,
    /// Wideband SILK v3 (`16 kHz / 20 ms`, payload type `0x77` / `0x7a`).
    Silk,
}

/// Parsed legacy voice audio payload carrying one or more codec frames.
#[derive(Debug, PartialEq, Eq)]
pub struct LegacyAudioPacket<'a> {
    /// Audio codec identified by the RTP payload type byte.
    pub codec: LegacyAudioCodec,
    /// Compressed RTP packet marker (`0x85`, `0x95`, `0x87`, `0x97`, `0x88`, `0x98`).
    pub pk_type: u8,
    /// Compressed RTP payload type byte (`0x74`, `0x77`, or `0x7a`).
    pub payload_type: u8,
    /// 16-bit big-endian RTP sequence number.
    pub sequence: u16,
    /// 32-bit big-endian RTP timestamp (`+320` per 20 ms at 16 kHz).
    pub timestamp: u32,
    /// Individual encoded codec frames extracted from the packet body.
    pub frames: Vec<&'a [u8]>,
}

/// Decrypted payload opened from a legacy `0x97`, `0x75`, `0xd7`, or `0x76` relay datagram.
/// Plaintext contents intentionally have no `Debug` representation.
pub struct OpenedLegacyPacket {
    /// Wire envelope magic (`0x97`, `0x75`, `0xd7`, or 32-bit `data_type` such as `0x76`).
    pub magic: u8,
    /// Big-endian room identifier from the packet header.
    pub room_id: u64,
    /// Sender member index (`header_member & 0x7f`).
    pub member_idx: u8,
    /// High flag bit from the member byte (`header_member >> 7`).
    pub member_flag: u8,
    /// Connection identifier (`0` for `0x75`).
    pub conn_id: u8,
    /// Outer clear packet sequence (`sn`).
    pub sn: u16,
    /// Wire `data_type` byte (for example `0x51`, `0x55`, `0x56`, `0x76`, `0x93`, `0xd9`).
    pub data_type: u8,
    /// Per-type sequence counter used in the AEAD nonce (or outer `sn` for `LegacyXor`).
    pub seq: u16,
    payload: Zeroizing<Vec<u8>>,
}

impl OpenedLegacyPacket {
    /// Decrypted plaintext bytes (starting with the 1-byte channel payload type).
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

/// Stateful packet sealer/opener for one legacy VoIP relay connection.
///
/// Always accepts inbound `0x97`, `0x75` (when a 32-byte `EncryptKey` was
/// supplied), `0xd7`, and 32-bit legacy XOR/RC4 datagrams regardless of which
/// outbound [`LegacyEnvelopeKind`] was selected.
pub struct LegacyRelayCipher {
    chacha_key: Option<Zeroizing<[u8; 32]>>,
    legacy_key: Zeroizing<[u8; 16]>,
    nonce_base: Zeroizing<u64>,
    room_id: u64,
    own_member: u8,
    conn_id: u8,
    envelope: LegacyEnvelopeKind,
    next_sn: u16,
    next_seq_by_type: [u32; 256],
}

impl LegacyRelayCipher {
    /// Construct a cipher for a legacy VoIP relay connection using an optional
    /// 32-byte `EncryptKey` from `VoipMultiRelayData` and `nonce_base = room_key`.
    pub fn new(
        key: Option<[u8; 32]>,
        nonce_base: u64,
        room_id: u64,
        own_member: u8,
        conn_id: u8,
        envelope: LegacyEnvelopeKind,
    ) -> Result<Self> {
        ensure!(
            room_id != 0 && nonce_base != 0,
            "Invalid legacy media context"
        );
        if matches!(envelope, LegacyEnvelopeKind::V97 | LegacyEnvelopeKind::V75) {
            ensure!(
                key.is_some(),
                "Missing 32-byte legacy EncryptKey for ChaCha20"
            );
        }
        let legacy_key = derive_legacy_md5_key(room_id, nonce_base);
        Ok(Self {
            chacha_key: key.map(Zeroizing::new),
            legacy_key,
            nonce_base: Zeroizing::new(nonce_base),
            room_id,
            own_member: own_member & 0x7f,
            conn_id,
            envelope,
            next_sn: 1,
            next_seq_by_type: [1; 256],
        })
    }

    /// Seal one legacy plaintext payload with `data_type` into a UDP datagram.
    pub fn seal(&mut self, data_type: u8, plaintext: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            !plaintext.is_empty() && plaintext.len() <= 1484,
            "Invalid legacy media payload extent"
        );
        let sn = self.next_sn;
        self.next_sn = self.next_sn.wrapping_add(1);
        match self.envelope {
            LegacyEnvelopeKind::LegacyXor => self.seal_legacy_xor(data_type, sn, plaintext),
            LegacyEnvelopeKind::V97 | LegacyEnvelopeKind::V75 => {
                let key = self
                    .chacha_key
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("Missing ChaCha20 key"))?;
                let seq = self.next_seq_by_type[usize::from(data_type)];
                ensure!(
                    seq <= u32::from(u16::MAX),
                    "Legacy media sequence exhausted; verified rekey required"
                );
                self.next_seq_by_type[usize::from(data_type)] = seq + 1;
                let seq16 = seq as u16;
                let nonce = tx_nonce(*self.nonce_base, data_type, seq16);
                let cipher = seal_original(key, nonce, plaintext)?;
                let mut out = match self.envelope {
                    LegacyEnvelopeKind::V97 => {
                        let mut packet = Vec::with_capacity(LEGACY_HEADER_97 + cipher.len());
                        packet.extend([LEGACY_MAGIC_97, LEGACY_HEADER_97 as u8]);
                        packet.extend(self.room_id.to_be_bytes());
                        packet.push(self.own_member);
                        packet.push(self.conn_id);
                        packet.extend(sn.to_be_bytes());
                        packet.push(data_type);
                        packet.extend(seq16.to_be_bytes());
                        packet
                    }
                    LegacyEnvelopeKind::V75 => {
                        let mut packet = Vec::with_capacity(LEGACY_HEADER_75 + cipher.len());
                        packet.push(LEGACY_MAGIC_75);
                        packet.extend(sn.to_be_bytes());
                        packet.extend(self.room_id.to_be_bytes());
                        packet.push(self.own_member);
                        packet.push(data_type);
                        packet.extend(seq16.to_be_bytes());
                        packet
                    }
                    LegacyEnvelopeKind::LegacyXor => unreachable!(),
                };
                out.extend(cipher);
                Ok(out)
            }
        }
    }

    fn seal_legacy_xor(&self, data_type: u8, sn: u16, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut enc_body = plaintext.to_vec();
        strided_xor_30_16(&mut enc_body, &self.legacy_key);
        let crc = ieee_crc32(&enc_body);
        let mut sub = [0u8; 6];
        sub[0..4].copy_from_slice(&crc.to_be_bytes());
        sub[4] = self.own_member;
        sub[5] = self.conn_id;
        rc4_xor(&self.legacy_key, &mut sub);
        if self.room_id <= u64::from(u32::MAX) {
            let mut packet = Vec::with_capacity(8 + 6 + enc_body.len());
            packet.push(data_type);
            packet.push(0x02);
            packet.extend(sn.to_be_bytes());
            packet.extend((self.room_id as u32).to_be_bytes());
            packet.extend(sub);
            packet.extend(enc_body);
            Ok(packet)
        } else {
            let mut packet = Vec::with_capacity(13 + 6 + enc_body.len());
            packet.push(LEGACY_MAGIC_D7);
            packet.push(0x02);
            packet.extend(sn.to_be_bytes());
            packet.extend(self.room_id.to_be_bytes());
            packet.push(data_type);
            packet.extend(sub);
            packet.extend(enc_body);
            Ok(packet)
        }
    }

    /// Open an inbound legacy relay datagram (`0x97`, `0x75`, `0xd7`, or 32-bit
    /// legacy XOR/RC4 such as `0x76`, `0x93`, `0xd9`).
    /// Returns `Ok(None)` for packets echoed back with our own member index.
    pub fn open(&self, packet: &[u8]) -> Result<Option<OpenedLegacyPacket>> {
        ensure!(packet.len() >= 2, "Truncated legacy relay packet");
        match packet[0] {
            LEGACY_MAGIC_97 => self.open_97(packet),
            LEGACY_MAGIC_75 => self.open_75(packet),
            LEGACY_MAGIC_D7 => self.open_legacy_xor_64(packet),
            _ if matches!(packet[1], 0x02 | 0x03) => self.open_legacy_xor_32(packet),
            _ => bail!("Unsupported legacy relay packet magic"),
        }
    }

    fn open_97(&self, packet: &[u8]) -> Result<Option<OpenedLegacyPacket>> {
        let key = self
            .chacha_key
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Missing ChaCha20 key for 0x97 packet"))?;
        ensure!(
            packet.len() >= LEGACY_HEADER_97 + 16,
            "Truncated 0x97 packet"
        );
        let hdr_len = usize::from(packet[1]);
        ensure!(
            hdr_len >= LEGACY_HEADER_97 && hdr_len <= packet.len(),
            "Invalid 0x97 header length"
        );
        let room_id = u64::from_be_bytes(packet[2..10].try_into()?);
        ensure!(room_id == self.room_id, "Legacy 0x97 room mismatch");
        let raw_member = packet[10];
        let member_idx = raw_member & 0x7f;
        let member_flag = raw_member >> 7;
        let conn_id = packet[11];
        let sn = u16::from_be_bytes(packet[12..14].try_into()?);
        let data_type = packet[14];
        let seq = u16::from_be_bytes(packet[15..17].try_into()?);
        let nonce = rx_nonce(*self.nonce_base, data_type, seq);
        let clear = open_original(key, nonce, &packet[hdr_len..])?;
        if member_idx == self.own_member {
            return Ok(None);
        }
        Ok(Some(OpenedLegacyPacket {
            magic: LEGACY_MAGIC_97,
            room_id,
            member_idx,
            member_flag,
            conn_id,
            sn,
            data_type,
            seq,
            payload: clear,
        }))
    }

    fn open_75(&self, packet: &[u8]) -> Result<Option<OpenedLegacyPacket>> {
        let key = self
            .chacha_key
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Missing ChaCha20 key for 0x75 packet"))?;
        ensure!(
            packet.len() >= LEGACY_HEADER_75 + 16,
            "Truncated 0x75 packet"
        );
        let sn = u16::from_be_bytes(packet[1..3].try_into()?);
        let room_id = u64::from_be_bytes(packet[3..11].try_into()?);
        ensure!(room_id == self.room_id, "Legacy 0x75 room mismatch");
        let raw_member = packet[11];
        let member_idx = raw_member & 0x7f;
        let member_flag = raw_member >> 7;
        let data_type = packet[12];
        let seq = u16::from_be_bytes(packet[13..15].try_into()?);
        let nonce = rx_nonce(*self.nonce_base, data_type, seq);
        let clear = open_original(key, nonce, &packet[LEGACY_HEADER_75..])?;
        if member_idx == self.own_member {
            return Ok(None);
        }
        Ok(Some(OpenedLegacyPacket {
            magic: LEGACY_MAGIC_75,
            room_id,
            member_idx,
            member_flag,
            conn_id: 0,
            sn,
            data_type,
            seq,
            payload: clear,
        }))
    }

    fn open_legacy_xor_32(&self, packet: &[u8]) -> Result<Option<OpenedLegacyPacket>> {
        let version = packet[1];
        let sub_len = match version {
            0x02 => 6usize,
            0x03 => 10usize,
            _ => bail!("Unsupported legacy XOR packet version"),
        };
        ensure!(
            packet.len() > 8 + sub_len,
            "Truncated 32-bit legacy XOR packet"
        );
        let data_type = packet[0];
        let sn = u16::from_be_bytes(packet[2..4].try_into()?);
        let room_id = u64::from(u32::from_be_bytes(packet[4..8].try_into()?));
        ensure!(
            room_id == (self.room_id & 0xffff_ffff),
            "Legacy 32-bit XOR room mismatch"
        );
        self.open_legacy_xor_body(
            data_type,
            data_type,
            room_id,
            sn,
            &packet[8..8 + sub_len],
            &packet[8 + sub_len..],
        )
    }

    fn open_legacy_xor_64(&self, packet: &[u8]) -> Result<Option<OpenedLegacyPacket>> {
        ensure!(packet.len() >= 14, "Truncated 0xd7 packet");
        let version = packet[1];
        let sub_len = match version {
            0x02 => 6usize,
            0x03 => 10usize,
            _ => bail!("Unsupported 0xd7 packet version"),
        };
        ensure!(packet.len() > 13 + sub_len, "Truncated 0xd7 packet body");
        let sn = u16::from_be_bytes(packet[2..4].try_into()?);
        let room_id = u64::from_be_bytes(packet[4..12].try_into()?);
        ensure!(room_id == self.room_id, "Legacy 0xd7 room mismatch");
        let data_type = packet[12];
        self.open_legacy_xor_body(
            LEGACY_MAGIC_D7,
            data_type,
            room_id,
            sn,
            &packet[13..13 + sub_len],
            &packet[13 + sub_len..],
        )
    }

    fn open_legacy_xor_body(
        &self,
        magic: u8,
        data_type: u8,
        room_id: u64,
        sn: u16,
        enc_sub: &[u8],
        enc_body: &[u8],
    ) -> Result<Option<OpenedLegacyPacket>> {
        let mut sub = enc_sub.to_vec();
        rc4_xor(&self.legacy_key, &mut sub);
        let expected_crc = u32::from_be_bytes(sub[0..4].try_into()?);
        let actual_crc = ieee_crc32(enc_body);
        ensure!(actual_crc == expected_crc, "Legacy XOR packet CRC mismatch");
        let (member_idx, conn_id) = if sub.len() == 6 {
            (sub[4] & 0x7f, sub[5])
        } else {
            let member = u32::from_be_bytes(sub[4..8].try_into()?);
            ((member as u8) & 0x7f, sub[8])
        };
        if member_idx == self.own_member {
            return Ok(None);
        }
        let mut clear = Zeroizing::new(enc_body.to_vec());
        strided_xor_30_16(&mut clear, &self.legacy_key);
        Ok(Some(OpenedLegacyPacket {
            magic,
            room_id,
            member_idx,
            member_flag: 0,
            conn_id,
            sn,
            data_type,
            seq: sn,
            payload: clear,
        }))
    }
}

/// Encode one wideband audio frame into legacy compressed-RTP format (`pkType = 0x85`).
///
/// Format: `[0x01][0x85][pt][seq:2 BE][ts:4 BE][0x01][len:1][frame...]`, where
/// `pt` is `0x74` for wideband Opus (`16 kHz / 20 ms`) or `0x77` for wideband
/// SILK v3 (`16 kHz / 20 ms`).
pub fn pack_legacy_audio(
    codec: LegacyAudioCodec,
    sequence: u16,
    timestamp: u32,
    frame: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        !frame.is_empty() && frame.len() <= usize::from(u8::MAX),
        "Invalid legacy audio frame length"
    );
    let pt = match codec {
        LegacyAudioCodec::Opus => LEGACY_PT_OPUS_WB,
        LegacyAudioCodec::Silk => LEGACY_PT_SILK_WB,
    };
    let mut out = Vec::with_capacity(11 + frame.len());
    out.extend([0x01, 0x85, pt]);
    out.extend(sequence.to_be_bytes());
    out.extend(timestamp.to_be_bytes());
    out.push(1);
    out.push(frame.len() as u8);
    out.extend(frame);
    Ok(out)
}

/// Parse an inbound legacy voice audio plaintext payload (`payload[0] == 0x01`).
///
/// Supports compressed-RTP packets (`0x85`/`0x87`/`0x88`/`0x95`/`0x97`/`0x98`,
/// with or without the 4-byte RsMd subheader) and iLink-style `ordinary95/74`
/// packets (`[0x01][meta:3][0x95][0x74]...`).
pub fn parse_legacy_audio(payload: &[u8]) -> Result<LegacyAudioPacket<'_>> {
    ensure!(
        payload.len() >= 10 && payload[0] == 0x01,
        "Not a legacy audio channel payload"
    );
    if let Ok(ordinary) = parse_ordinary95(payload) {
        return Ok(LegacyAudioPacket {
            codec: LegacyAudioCodec::Opus,
            pk_type: 0x95,
            payload_type: LEGACY_PT_OPUS_WB,
            sequence: ordinary.last_sequence,
            timestamp: ordinary.last_timestamp,
            frames: ordinary.primaries,
        });
    }
    let pk_type = payload[1];
    let payload_type = payload[2];
    let codec = match payload_type {
        LEGACY_PT_OPUS_WB => LegacyAudioCodec::Opus,
        LEGACY_PT_SILK_WB | LEGACY_PT_SILK_WB_ALT => LegacyAudioCodec::Silk,
        _ => bail!("Unsupported legacy audio payload type 0x{payload_type:02x}"),
    };
    let sequence = u16::from_be_bytes([payload[3], payload[4]]);
    let timestamp = u32::from_be_bytes([payload[5], payload[6], payload[7], payload[8]]);
    let body = &payload[9..];
    let frames = match pk_type {
        0x95 => parse_multi_frame_body(body, true)?,
        0x97 | 0x98 => {
            parse_rsmd_body(body, true).or_else(|_| parse_multi_frame_body(body, true))?
        }
        0x87 | 0x88 => parse_rsmd_body(body, false)
            .or_else(|_| parse_multi_frame_body(body, false))
            .unwrap_or_else(|_| vec![body]),
        0x85 => parse_multi_frame_body(body, false).unwrap_or_else(|_| vec![body]),
        _ => bail!("Unsupported legacy audio pkType 0x{pk_type:02x}"),
    };
    ensure!(!frames.is_empty(), "Empty legacy audio frames");
    Ok(LegacyAudioPacket {
        codec,
        pk_type,
        payload_type,
        sequence,
        timestamp,
        frames,
    })
}

fn parse_rsmd_body(body: &[u8], two_byte_lengths: bool) -> Result<Vec<&[u8]>> {
    ensure!(body.len() >= 6, "Truncated RsMd audio body");
    let block_len = usize::from(u16::from_le_bytes([body[2], body[3]]));
    ensure!(
        block_len >= 2 && 4 + block_len <= body.len(),
        "Invalid RsMd audio block length"
    );
    parse_multi_frame_body(&body[4..4 + block_len], two_byte_lengths)
}

fn parse_multi_frame_body(body: &[u8], two_byte_lengths: bool) -> Result<Vec<&[u8]>> {
    ensure!(!body.is_empty(), "Empty legacy multi-frame audio body");
    let count = usize::from(body[0]);
    ensure!((1..=5).contains(&count), "Invalid legacy frame count");
    let width = if two_byte_lengths { 2 } else { 1 };
    let header_end = 1 + count * width;
    ensure!(header_end <= body.len(), "Truncated legacy frame lengths");
    let mut cursor = header_end;
    let mut frames = Vec::with_capacity(count);
    for idx in 0..count {
        let len = if two_byte_lengths {
            let raw = i16::from_le_bytes([body[1 + 2 * idx], body[2 + 2 * idx]]);
            ensure!((0..=1023).contains(&raw), "Invalid legacy frame length");
            raw as usize
        } else {
            usize::from(body[1 + idx])
        };
        ensure!(len <= body.len() - cursor, "Truncated legacy audio frame");
        if len > 0 {
            frames.push(&body[cursor..cursor + len]);
        }
        cursor += len;
    }
    ensure!(cursor == body.len(), "Trailing legacy audio bytes");
    Ok(frames)
}

fn derive_legacy_md5_key(room_id: u64, room_key: u64) -> Zeroizing<[u8; 16]> {
    let mut material = [0u8; 12];
    material[0..4].copy_from_slice(&(room_id as u32).to_le_bytes());
    material[4..12].copy_from_slice(&room_key.to_le_bytes());
    Zeroizing::new(md5_array(&material))
}

fn strided_xor_30_16(data: &mut [u8], key: &[u8; 16]) {
    for chunk in data.chunks_mut(30) {
        let limit = chunk.len().min(16);
        for (byte, &k) in chunk[..limit].iter_mut().zip(key.iter()) {
            *byte ^= k;
        }
    }
}

fn rc4_xor(key: &[u8; 16], data: &mut [u8]) {
    let mut s = [0u8; 256];
    for (i, slot) in s.iter_mut().enumerate() {
        *slot = i as u8;
    }
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i & 15]);
        s.swap(i, usize::from(j));
    }
    let mut i = 0u8;
    j = 0;
    for byte in data.iter_mut() {
        i = i.wrapping_add(1);
        j = j.wrapping_add(s[usize::from(i)]);
        s.swap(usize::from(i), usize::from(j));
        let k = s[usize::from(s[usize::from(i)].wrapping_add(s[usize::from(j)]))];
        *byte ^= k;
    }
}

fn ieee_crc32(body: &[u8]) -> u32 {
    let mut value = u32::MAX;
    for &byte in body {
        value ^= u32::from(byte);
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(value & 1));
        }
    }
    !value
}

fn tx_nonce(base: u64, data_type: u8, seq: u16) -> [u8; 8] {
    base.wrapping_add(u64::from(data_type) << 32)
        .wrapping_add(u64::from(seq))
        .to_le_bytes()
}

/// Legacy relay RX nonce data-type remapping (`0x55`/`0x56` -> `0x51`,
/// `0x51` -> `0x76`, other values unchanged).
fn rx_nonce(base: u64, wire_data_type: u8, seq: u16) -> [u8; 8] {
    let effective = match wire_data_type {
        0x55 | 0x56 => 0x51,
        0x51 => 0x76,
        other => other,
    };
    base.wrapping_add(u64::from(effective) << 32)
        .wrapping_add(u64::from(seq))
        .to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_0x97_0x75_and_legacy_xor_envelopes() {
        let key = [0x42u8; 32];
        let room_key = 0x1122_3344_5566_7788u64;
        let room_id = 0x1122_3344u64;

        for envelope in [
            LegacyEnvelopeKind::V97,
            LegacyEnvelopeKind::V75,
            LegacyEnvelopeKind::LegacyXor,
        ] {
            let mut tx =
                LegacyRelayCipher::new(Some(key), room_key, room_id, 0, 1, envelope).unwrap();
            let rx = LegacyRelayCipher::new(Some(key), room_key, room_id, 1, 1, envelope).unwrap();

            // Multi-chunk (> 30 bytes) payload exercises the 30/16 strided XOR boundary.
            let payload: Vec<u8> = (0u8..48).collect();
            let pkt = tx.seal(LEGACY_DATA_TYPE_AUDIO, &payload).unwrap();
            let opened = rx.open(&pkt).unwrap().expect("peer packet");
            assert_eq!(opened.room_id, room_id);
            assert_eq!(opened.member_idx, 0);
            assert_eq!(opened.data_type, LEGACY_DATA_TYPE_AUDIO);
            assert_eq!(opened.payload(), payload.as_slice());

            // Echoed self packets return None.
            assert!(tx.open(&pkt).unwrap().is_none());

            // Tampered payload fails authentication / CRC check.
            let mut tampered = pkt.clone();
            let last = tampered.len() - 1;
            tampered[last] ^= 1;
            assert!(rx.open(&tampered).is_err());
        }
    }

    #[test]
    fn rx_data_type_remapping_works_for_0x97_and_0x75() {
        let key = [0x42u8; 32];
        let room_key = 0x1122_3344_5566_7788u64;
        let room_id = 0x1122_3344u64;
        for envelope in [LegacyEnvelopeKind::V97, LegacyEnvelopeKind::V75] {
            let mut tx =
                LegacyRelayCipher::new(Some(key), room_key, room_id, 0, 1, envelope).unwrap();
            let rx = LegacyRelayCipher::new(Some(key), room_key, room_id, 1, 1, envelope).unwrap();
            let type_offset = match envelope {
                LegacyEnvelopeKind::V97 => 14,
                LegacyEnvelopeKind::V75 => 12,
                LegacyEnvelopeKind::LegacyXor => unreachable!(),
            };
            let mut remapped = tx.seal(0x51, &[1, 0xde, 0xad]).unwrap();
            remapped[type_offset] = 0x55;
            let opened = rx.open(&remapped).unwrap().expect("remapped packet");
            assert_eq!(opened.data_type, 0x55);
            assert_eq!(opened.payload(), &[1, 0xde, 0xad]);

            let mut remapped76 = tx.seal(0x76, &[1, 0xfe, 0xed]).unwrap();
            remapped76[type_offset] = 0x51;
            let opened = rx.open(&remapped76).unwrap().expect("remapped 0x51 packet");
            assert_eq!(opened.data_type, 0x51);
            assert_eq!(opened.payload(), &[1, 0xfe, 0xed]);
        }
    }

    #[test]
    fn legacy_audio_pack_and_parse_support_silk_and_opus() {
        let silk_pkt =
            pack_legacy_audio(LegacyAudioCodec::Silk, 7, 2240, &[0x44, 0x11, 0x22]).unwrap();
        assert_eq!(&silk_pkt[..3], &[0x01, 0x85, 0x77]);
        let parsed = parse_legacy_audio(&silk_pkt).unwrap();
        assert_eq!(parsed.codec, LegacyAudioCodec::Silk);
        assert_eq!(parsed.sequence, 7);
        assert_eq!(parsed.timestamp, 2240);
        assert_eq!(parsed.frames, vec![&[0x44, 0x11, 0x22][..]]);

        let opus_pkt = pack_legacy_audio(LegacyAudioCodec::Opus, 9, 2880, &[0xf8, 0x01]).unwrap();
        assert_eq!(&opus_pkt[..3], &[0x01, 0x85, 0x74]);
        let parsed = parse_legacy_audio(&opus_pkt).unwrap();
        assert_eq!(parsed.codec, LegacyAudioCodec::Opus);
        assert_eq!(parsed.frames, vec![&[0xf8, 0x01][..]]);

        // 0x87 0x77 RsMd SILK packet layout (4-byte RsMd subheader before [count:1][len:1][frame])
        // independently matching the desktop client wire format.
        let rsmd_87 = [
            0x01, 0x87, 0x77, 0x00, 0x02, 0x00, 0x00, 0x02, 0x80, 0x00, 0x02, 0x05, 0x00, 0x01,
            0x03, 0x68, 0xab, 0xb3,
        ];
        let parsed = parse_legacy_audio(&rsmd_87).unwrap();
        assert_eq!(parsed.codec, LegacyAudioCodec::Silk);
        assert_eq!(parsed.pk_type, 0x87);
        assert_eq!(parsed.sequence, 2);
        assert_eq!(parsed.timestamp, 640);
        assert_eq!(parsed.frames, vec![&[0x68, 0xab, 0xb3][..]]);

        // 0x95 0x74 multi-frame 2-byte length layout.
        let mp_95 = [
            0x01, 0x95, 0x74, 0x00, 0x05, 0x00, 0x00, 0x06, 0x40, 0x01, 0x02, 0x00, 0xf8, 0x02,
        ];
        let parsed = parse_legacy_audio(&mp_95).unwrap();
        assert_eq!(parsed.codec, LegacyAudioCodec::Opus);
        assert_eq!(parsed.frames, vec![&[0xf8, 0x02][..]]);

        // Multi-frame (count = 2) 0x87 0x77 RsMd packet with trailing parity byte.
        let multi_87 = [
            0x01, 0x87, 0x77, 0x00, 0x09, 0x00, 0x00, 0x0b, 0x40, 0x00, 0x09, 0x08, 0x00, 0x02,
            0x02, 0x03, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        ];
        let parsed = parse_legacy_audio(&multi_87).unwrap();
        assert_eq!(parsed.codec, LegacyAudioCodec::Silk);
        assert_eq!(
            parsed.frames,
            vec![&[0xaa, 0xbb][..], &[0xcc, 0xdd, 0xee][..]]
        );
    }

    #[test]
    fn round_trips_64bit_d7_legacy_xor_envelope() {
        let room_id = 0x0001_0000_1122_3344u64;
        let room_key = 0x1122_3344_5566_7788u64;
        let mut tx =
            LegacyRelayCipher::new(None, room_key, room_id, 1, 2, LegacyEnvelopeKind::LegacyXor)
                .unwrap();
        let rx =
            LegacyRelayCipher::new(None, room_key, room_id, 0, 2, LegacyEnvelopeKind::LegacyXor)
                .unwrap();
        let pkt = tx
            .seal(LEGACY_DATA_TYPE_AUDIO, &[1, 0x85, 0x77, 0, 1])
            .unwrap();
        assert_eq!(pkt[0], LEGACY_MAGIC_D7);
        let opened = rx.open(&pkt).unwrap().expect("peer d7 packet");
        assert_eq!(opened.magic, LEGACY_MAGIC_D7);
        assert_eq!(opened.room_id, room_id);
        assert_eq!(opened.member_idx, 1);
        assert_eq!(opened.conn_id, 2);
        assert_eq!(opened.data_type, LEGACY_DATA_TYPE_AUDIO);
        assert_eq!(opened.payload(), &[1, 0x85, 0x77, 0, 1]);
    }

    #[cfg(feature = "voice-silk")]
    #[test]
    fn streaming_silk_and_legacy_audio_framing_round_trip_tone() {
        let mut enc = crate::silk::SilkFrameEncoder::new(24_000).unwrap();
        let mut dec = crate::silk::SilkFrameDecoder::new().unwrap();
        let mut energy = 0.0f64;
        for frame_idx in 0..10u32 {
            let pcm: Vec<i16> = (0..320)
                .map(|i| {
                    let t = (frame_idx * 320 + i) as f64 / 16_000.0;
                    (8_000.0 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as i16
                })
                .collect();
            let encoded = enc.encode_frame(&pcm).unwrap();
            let wire = pack_legacy_audio(
                LegacyAudioCodec::Silk,
                frame_idx as u16,
                frame_idx * 320,
                &encoded,
            )
            .unwrap();
            let parsed = parse_legacy_audio(&wire).unwrap();
            assert_eq!(parsed.codec, LegacyAudioCodec::Silk);
            assert_eq!(parsed.frames.len(), 1);
            let decoded = dec.decode_frame(parsed.frames[0]).unwrap();
            assert_eq!(decoded.len(), 320);
            if frame_idx >= 3 {
                energy += decoded.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
            }
        }
        assert!(energy > 1e8, "expected non-silent decoded SILK tone");
    }

    #[test]
    fn aead_envelopes_refuse_sequence_rollover_and_open_independent_vector() {
        let key = [0x42u8; 32];
        let room_key = 0x1122_3344_5566_7788u64;
        let room_id = 0x1122_3344u64;
        for envelope in [LegacyEnvelopeKind::V97, LegacyEnvelopeKind::V75] {
            let mut tx =
                LegacyRelayCipher::new(Some(key), room_key, room_id, 0, 1, envelope).unwrap();
            tx.next_seq_by_type[usize::from(LEGACY_DATA_TYPE_AUDIO)] = u32::from(u16::MAX);
            assert!(tx.seal(LEGACY_DATA_TYPE_AUDIO, &[1, 2, 3]).is_ok());
            assert!(tx.seal(LEGACY_DATA_TYPE_AUDIO, &[1, 2, 3]).is_err());
        }

        // Independently constructed 32-bit LegacyXor packet (computed outside `seal`
        // for room_id=0x01020304, room_key=0x05060708090a0b0c, member=0, conn_id=0,
        // sn=1, data_type=0x76, plaintext=[0x01, 0x85, 0x77, 0x00, 0x01]).
        let ind_room_id = 0x0102_0304u64;
        let ind_room_key = 0x0506_0708_090a_0b0cu64;
        let md5_key = {
            let mut m = [0u8; 12];
            m[0..4].copy_from_slice(&(ind_room_id as u32).to_le_bytes());
            m[4..12].copy_from_slice(&ind_room_key.to_le_bytes());
            md5_array(&m)
        };
        let plain = [0x01u8, 0x85, 0x77, 0x00, 0x01];
        let mut enc_body = plain;
        for (b, &k) in enc_body.iter_mut().zip(md5_key.iter()) {
            *b ^= k;
        }
        let crc = ieee_crc32(&enc_body);
        let mut sub = [0u8; 6];
        sub[0..4].copy_from_slice(&crc.to_be_bytes());
        rc4_xor(&md5_key, &mut sub);
        let mut raw = vec![0x76u8, 0x02, 0x00, 0x01, 0x01, 0x02, 0x03, 0x04];
        raw.extend_from_slice(&sub);
        raw.extend_from_slice(&enc_body);

        let rx = LegacyRelayCipher::new(
            None,
            ind_room_key,
            ind_room_id,
            1,
            0,
            LegacyEnvelopeKind::LegacyXor,
        )
        .unwrap();
        let opened = rx.open(&raw).unwrap().expect("peer legacy xor");
        assert_eq!(opened.magic, 0x76);
        assert_eq!(opened.member_idx, 0);
        assert_eq!(opened.sn, 1);
        assert_eq!(opened.payload(), &plain);
    }
}
