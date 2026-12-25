//! Persistent authenticated incoming notifications. The outer longlink command
//! is distinct from the encrypted business CGI: heartbeat 238/518, sync 121/138.
use crate::{
    business::AuthenticatedPacket,
    mmtls::{AsyncSession, Longlink},
    transport::{Clock, StreamTransport},
    wire, AccountState,
};
use anyhow::{ensure, Result};
use std::{collections::VecDeque, sync::Arc, time::Duration};

const REPLY_OFFSET: u32 = 1_000_000_000;
const NOOP: u32 = 6;
const NOOP_SEQUENCE: u32 = u32::MAX;
const KEEPALIVE_INTERVAL_MS: u64 = 30_000;
const KEEPALIVE_TIMEOUT_MS: u64 = 15_000;

/// How `rpc` writes its request packet.
#[derive(Clone, Copy)]
enum Framing {
    /// One MMTLS record. A larger packet is refused before anything is written.
    OneRecord,
    /// A sticker piece, which may span consecutive records.
    StickerRecords,
}

/// Push command announcing a Favorites change. The official client syncs
/// tags, then items, then details after every one, so every notice is kept
/// whatever its payload holds. A four-byte payload is read as the notice's
/// selector, big-endian; any other payload gives selector 0.
pub const FAVORITES_NOTIFY_COMMAND: u32 = 192;

/// The `command` reported for a longlink 356 ReliableNotify whose biz
/// bitmask has bit 7 (per-contact typing ticket sync, CGI 17849). It is not a
/// longlink command number. `selector` carries the notify sequence when one
/// fits in 32 bits, or 0 otherwise.
pub const TYPING_TICKET_NOTICE: u32 = 356_007;
/// The `command` reported for a longlink 356 ReliableNotify whose biz
/// bitmask has bit 12 (WeCom contact sync, CGI 15031). It is not a longlink
/// command number. `selector` then carries the notify sequence
/// (`ReliableSyncNotifyData` field 1) for the request's field 3, or 0 when it
/// doesn't fit in 32 bits.
pub const OPENIM_CONTACT_NOTICE: u32 = 356_012;
/// Longlink command carrying a ReliableNotify (`ActionCodeNotify`), and the
/// `command` reported for one whose biz bitmask has bit 11 (the contact
/// drain, CGI 8674).
const RELIABLE_NOTIFY_COMMAND: u32 = 356;
/// ReliableNotify action code whose biz bitmask starts at biz 0. Action 12's
/// starts at biz 64, so it never names either contact stream.
const RELIABLE_NOTIFY_ACTION: u64 = 11;
/// ReliableNotify action that announces work on the `bypsync` streams. Field 1
/// of its data repeats, once per selector.
const BYP_NOTIFY_ACTION: u64 = 2;
/// The `command` reported for an action-2 notice that names the ClawBot
/// selector. It is not a wire command number.
const CLAWBOT_NOTICE: u32 = 356_002;
/// The `command` reported for a ReliableNotify whose biz bitmask has bit 30: a
/// ClawBot contact record changed. It is not a wire command number.
const CLAWBOT_CONTACT_NOTICE: u32 = 356_030;
/// ReliableNotify biz 30, ClawBot contacts, as a bit of the action-11 mask.
const CLAWBOT_CONTACT_RELIABLE_BIZ: u64 = 1 << 30;
/// ReliableNotify biz 7, per-contact typing ticket sync, as a bit of the action-11 mask.
const TYPING_TICKET_RELIABLE_BIZ: u64 = 1 << 7;
/// ReliableNotify biz 11, the contact drain, as a bit of the action-11 mask.
const CONTACT_RELIABLE_BIZ: u64 = 1 << 11;
/// ReliableNotify biz 12, WeCom contact sync, as a bit of the action-11 mask.
const OPENIM_RELIABLE_BIZ: u64 = 1 << 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notification {
    pub command: u32,
    pub selector: u32,
}

impl Notification {
    /// True for a [`FAVORITES_NOTIFY_COMMAND`] notification.
    pub fn is_favorites_notice(&self) -> bool {
        self.command == FAVORITES_NOTIFY_COMMAND
    }
    /// True for a sync notice (command 24) whose selector asks for message
    /// work: bit 1, 2 or 4.
    pub fn requests_message_sync(&self) -> bool {
        self.command == SYNC_NOTIFY_COMMAND && self.selector & 7 != 0
    }
    /// True for a sync notice (command 24) whose selector has the Moments
    /// sync bit, [`SYNC_SELECTOR`](crate::moments::SYNC_SELECTOR).
    pub fn requests_moments_sync(&self) -> bool {
        self.command == SYNC_NOTIFY_COMMAND && self.selector & crate::moments::SYNC_SELECTOR != 0
    }

    /// True for a longlink 356 ReliableNotify whose biz bitmask has bit 11:
    /// run the contact drain (CGI 8674) with scene 3 and this notification's
    /// `selector` as the notify sequence, 0 when the notice carries none or
    /// it doesn't fit in 32 bits.
    pub fn is_contact_notice(&self) -> bool {
        self.command == RELIABLE_NOTIFY_COMMAND
    }

    /// True for a [`TYPING_TICKET_NOTICE`]: refresh typing tickets via CGI
    /// 17849 (`bypinfosynctypingcontactticket`) with scene 3.
    pub fn is_typing_ticket_notice(&self) -> bool {
        self.command == TYPING_TICKET_NOTICE
    }

    /// True for a [`CLAWBOT_NOTICE`]: read the ClawBot stream (CGI 3673).
    pub fn is_clawbot_notice(&self) -> bool {
        self.command == CLAWBOT_NOTICE
    }

    /// True for a [`CLAWBOT_CONTACT_NOTICE`]: read the contact records of the
    /// ClawBot chats again (CGI 15915).
    pub fn is_clawbot_contact_notice(&self) -> bool {
        self.command == CLAWBOT_CONTACT_NOTICE
    }

    /// True for an [`OPENIM_CONTACT_NOTICE`]: run CGI 15031 with scene 3 and
    /// this notification's `selector` as the notify sequence.
    pub fn is_openim_contact_notice(&self) -> bool {
        self.command == OPENIM_CONTACT_NOTICE
    }

    /// True for a push command 24 that asks only for WeCom sync: selector bit
    /// [`crate::openim::OPENIM_SELECTOR`] with no message bits. Linux runs CGI
    /// 810 for exactly this case.
    pub fn is_openim_sync_notice(&self) -> bool {
        self.command == 24
            && self.selector & 7 == 0
            && self.selector & crate::openim::OPENIM_SELECTOR != 0
    }
}

/// The contact streams a longlink 356 (`ActionCodeNotify`) asks for, as Linux
/// 4.1.13.26 reads it (`HandleActionNotify`): action 11's
/// `ReliableNotifyCommBizData` field 1 is a bitmask of biz IDs, and every set
/// bit runs its stream, so a notice can name several. Biz 11 is the contact
/// drain and biz 12 WeCom contact sync. Both send the notify sequence, field 1
/// of the `ReliableSyncNotifyData` in field 2, or 0 when the notice has none.
/// Notify data that doesn't parse runs neither, as Linux logs "notify data
/// invalid" and sends nothing.
fn reliable_notices(packet: &Longlink) -> Result<Vec<Notification>> {
    use crate::protobuf as p;
    ensure!(
        packet.payload.len() <= 128 * 1024,
        "Contact hint exceeds limit"
    );
    let fields = p::decode(&packet.payload)?;
    if p::scalar(&fields, 2)? == BYP_NOTIFY_ACTION {
        let wanted = match p::optional_data(&fields, 3)? {
            Some(raw) => p::decode(raw)?.iter().any(|field| {
                field.number == 1
                    && matches!(field.value, p::Value::Varint(selector) if selector == u64::from(crate::byp_sync::CLAWBOT_SELECTOR))
            }),
            None => false,
        };
        return Ok(wanted
            .then_some(Notification {
                command: CLAWBOT_NOTICE,
                selector: crate::byp_sync::CLAWBOT_SELECTOR,
            })
            .into_iter()
            .collect());
    }
    if p::scalar(&fields, 2)? != RELIABLE_NOTIFY_ACTION {
        return Ok(Vec::new());
    }
    let Some(raw) = p::optional_data(&fields, 3)? else {
        return Ok(Vec::new());
    };
    let notice = p::decode(raw)?;
    let Some(p::Value::Varint(mask)) = p::optional(&notice, 1)? else {
        return Ok(Vec::new());
    };
    let sequence = match p::optional_data(&notice, 2)? {
        Some(data) if !data.is_empty() => match p::optional(&p::decode(data)?, 1)? {
            Some(p::Value::Varint(sequence)) => *sequence,
            _ => 0,
        },
        _ => 0,
    };
    let selector = u32::try_from(sequence).unwrap_or(0);
    let streams = [
        (TYPING_TICKET_RELIABLE_BIZ, TYPING_TICKET_NOTICE),
        (CONTACT_RELIABLE_BIZ, RELIABLE_NOTIFY_COMMAND),
        (OPENIM_RELIABLE_BIZ, OPENIM_CONTACT_NOTICE),
        (CLAWBOT_CONTACT_RELIABLE_BIZ, CLAWBOT_CONTACT_NOTICE),
    ];
    Ok(streams
        .into_iter()
        .filter(|(bit, _)| mask & bit != 0)
        .map(|(_, command)| Notification { command, selector })
        .collect())
}

/// Push command announcing sync work, with a four-byte big-endian selector.
pub const SYNC_NOTIFY_COMMAND: u32 = 24;

/// Unknown commands are retained as transport traffic, not interpreted as sync
/// work. Command 24 has a four-byte big-endian selector, not protobuf data.
/// One longlink 356 can announce both the contact drain and WeCom sync.
fn notifications(packet: &Longlink) -> Result<Vec<Notification>> {
    if packet.sequence == 0 && packet.command == RELIABLE_NOTIFY_COMMAND {
        // A notice this build can't read asks for nothing, as Linux drops a
        // ReliableNotify it can't parse; it must not fail a reply in flight.
        return Ok(reliable_notices(packet).unwrap_or_default());
    }
    Ok(notification(packet)?.into_iter().collect())
}

fn notification(packet: &Longlink) -> Result<Option<Notification>> {
    if packet.sequence != 0 {
        return Ok(None);
    }
    if packet.command == FAVORITES_NOTIFY_COMMAND {
        let selector = <[u8; 4]>::try_from(packet.payload.as_slice()).map_or(0, u32::from_be_bytes);
        return Ok(Some(Notification {
            command: FAVORITES_NOTIFY_COMMAND,
            selector,
        }));
    }
    if packet.command != SYNC_NOTIFY_COMMAND {
        return Ok(None);
    }
    ensure!(packet.payload.len() == 4, "Invalid native push selector");
    let selector = u32::from_be_bytes(packet.payload.as_slice().try_into()?);
    // Message work is selectors 1, 2 and 4, the Moments sync is 0x100 and
    // WeCom sync is 0x200000, as in the official client; other bits announce
    // nothing this build syncs. The caller tells them apart by the selector
    // it is given.
    let work = 7 | crate::moments::SYNC_SELECTOR | crate::openim::OPENIM_SELECTOR;
    Ok((selector & work != 0).then_some(Notification {
        command: SYNC_NOTIFY_COMMAND,
        selector,
    }))
}

#[derive(Default)]
struct Inbox {
    pending: VecDeque<Notification>,
    noop_sent_ms: Option<u64>,
}
impl Inbox {
    fn observe(&mut self, packet: &Longlink) -> Result<()> {
        if packet.command == NOOP + REPLY_OFFSET && packet.sequence == NOOP_SEQUENCE {
            ensure!(packet.payload.is_empty(), "Invalid keepalive reply");
            self.noop_sent_ms = None;
        } else {
            for next in notifications(packet)? {
                // Repeated notifications announce work; they are not message IDs.
                // Coalesce them while a business response is in flight, keeping a
                // push that asks only for WeCom sync apart from message pushes.
                // A contact or WeCom contact notice keeps its newest notify
                // sequence; one without a sequence (0) doesn't replace it.
                match self.pending.iter_mut().find(|prior| {
                    prior.command == next.command
                        && prior.is_openim_sync_notice() == next.is_openim_sync_notice()
                }) {
                    Some(prior)
                        if next.is_contact_notice()
                            || next.is_openim_contact_notice()
                            || next.is_typing_ticket_notice() =>
                    {
                        if next.selector != 0 {
                            prior.selector = next.selector
                        }
                    }
                    Some(prior) => prior.selector |= next.selector,
                    None => self.pending.push_back(next),
                }
            }
        }
        Ok(())
    }
}

fn should_send_keepalive(
    now_ms: u64,
    last_keepalive_ms: u64,
    noop_sent_ms: Option<u64>,
) -> Result<bool> {
    ensure!(
        noop_sent_ms.is_none_or(|sent| now_ms.saturating_sub(sent) < KEEPALIVE_TIMEOUT_MS),
        "Native keepalive timed out"
    );
    Ok(now_ms.saturating_sub(last_keepalive_ms) >= KEEPALIVE_INTERVAL_MS && noop_sent_ms.is_none())
}

fn next_sequence(sequence: &mut u32) -> Result<u32> {
    let current = *sequence;
    *sequence = current
        .checked_add(1)
        .filter(|next| *next != NOOP_SEQUENCE)
        .ok_or_else(|| anyhow::anyhow!("Longlink sequence exhausted"))?;
    Ok(current)
}

pub(crate) struct AsyncConnection {
    session: AsyncSession,
    clock: Arc<dyn Clock>,
    timeout: Duration,
    sequence: u32,
    last_keepalive_ms: u64,
    inbox: Inbox,
}

impl AsyncConnection {
    pub(crate) async fn open(
        state: &AccountState,
        timeout: Duration,
        receive_budget: usize,
        streams: &dyn StreamTransport,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        state.validate()?;
        let session = AsyncSession::connect(
            &state.long_host,
            timeout,
            receive_budget,
            streams,
            clock.clone(),
        )
        .await?;
        let now = clock.monotonic_ms();
        Ok(Self {
            session,
            clock,
            timeout,
            sequence: 1,
            last_keepalive_ms: now,
            inbox: Inbox::default(),
        })
    }

    async fn keepalive(&mut self) -> Result<()> {
        let now = self.clock.monotonic_ms();
        if should_send_keepalive(now, self.last_keepalive_ms, self.inbox.noop_sent_ms)? {
            self.session
                .send_application(NOOP, NOOP_SEQUENCE, &[])
                .await?;
            self.inbox.noop_sent_ms = Some(now);
            self.last_keepalive_ms = now;
        }
        Ok(())
    }

    async fn rpc(
        &mut self,
        state: &mut AccountState,
        cgi: u16,
        command: u32,
        plain: &[u8],
        framing: Framing,
        before_submit: impl FnOnce() -> Result<()>,
    ) -> Result<Vec<u8>> {
        self.keepalive().await?;
        let sequence = next_sequence(&mut self.sequence)?;
        let packet = AuthenticatedPacket::prepare(state, cgi, plain)?;
        before_submit()?;
        match framing {
            Framing::OneRecord => {
                self.session
                    .send_application(command, sequence, &packet.packet)
                    .await?;
            }
            Framing::StickerRecords => {
                self.session
                    .send_sticker_records(command, sequence, &packet.packet)
                    .await?;
            }
        }
        let timeout_ms = u64::try_from(self.timeout.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        let deadline = self.clock.monotonic_ms().saturating_add(timeout_ms);
        for _ in 0..64 {
            let now = self.clock.monotonic_ms();
            ensure!(now < deadline, "Native longlink response timed out");
            let remaining = Duration::from_millis(deadline - now);
            let reply = self
                .session
                .poll_application(remaining)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Native longlink response timed out"))?;
            if reply.sequence != sequence {
                self.inbox.observe(&reply)?;
                continue;
            }
            ensure!(
                reply.command == command + REPLY_OFFSET,
                "Unexpected longlink response command"
            );
            let (plain, cookie) = packet.decode_verified_transport_reply(&reply.payload)?;
            if !cookie.is_empty() {
                state.cookie = cookie;
            }
            return Ok(plain);
        }
        anyhow::bail!("Native longlink response frame limit")
    }

    pub(crate) async fn heartbeat_guarded(
        &mut self,
        state: &mut AccountState,
        cursor: &[u8],
        before_submit: impl FnOnce() -> Result<()>,
    ) -> Result<wire::Heartbeat> {
        let now_secs = self.clock.unix_time_secs()?;
        let request = wire::heartbeat_request_at(state, cursor, now_secs)?;
        wire::decode_heartbeat(
            &self
                .rpc(state, 518, 238, &request, Framing::OneRecord, before_submit)
                .await?,
        )
    }

    pub(crate) async fn sticker_chunk_guarded(
        &mut self,
        state: &mut AccountState,
        chunk: &crate::sticker_send::StickerSendChunk<'_>,
        size: crate::sticker_send::StickerChunkSize,
        quote: Option<crate::media_send::MediaQuote>,
        before_submit: impl FnOnce() -> Result<()>,
    ) -> Result<Vec<u8>> {
        let request = crate::sticker_send::sized_request(state, chunk, size, quote)?;
        self.rpc(
            state,
            175,
            68,
            &request,
            Framing::StickerRecords,
            before_submit,
        )
        .await
    }

    pub(crate) async fn send_one_way_guarded(
        &mut self,
        command: u32,
        payload: &[u8],
        before_submit: impl FnOnce() -> Result<()>,
    ) -> Result<u32> {
        self.keepalive().await?;
        let sequence = next_sequence(&mut self.sequence)?;
        before_submit()?;
        self.session
            .send_application(command, sequence, payload)
            .await?;
        Ok(sequence)
    }

    pub(crate) async fn sync_guarded(
        &mut self,
        state: &mut AccountState,
        cursor: &[u8],
        scene: u32,
        before_submit: impl FnOnce() -> Result<()>,
    ) -> Result<wire::SyncBatch> {
        ensure!([1, 6, 7].contains(&scene), "Unsupported sync scene");
        let sent = if cursor.is_empty() { &[0][..] } else { cursor };
        let request = wire::sync_request(sent, &state.device.device_type, scene)?;
        wire::decode_sync(
            &self
                .rpc(state, 138, 121, &request, Framing::OneRecord, before_submit)
                .await?,
            cursor,
        )
    }

    pub(crate) async fn poll(&mut self, timeout: Duration) -> Result<Option<Notification>> {
        self.keepalive().await?;
        if !self.inbox.pending.is_empty() {
            return Ok(self.inbox.pending.pop_front());
        }
        let timeout_ms = u64::try_from(timeout.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        let deadline = self.clock.monotonic_ms().saturating_add(timeout_ms);
        for _ in 0..64 {
            let now = self.clock.monotonic_ms();
            if now >= deadline {
                return Ok(None);
            }
            let remaining = Duration::from_millis(deadline - now);
            let Some(packet) = self.session.poll_application(remaining).await? else {
                return Ok(None);
            };
            self.inbox.observe(&packet)?;
            if !self.inbox.pending.is_empty() {
                return Ok(self.inbox.pending.pop_front());
            }
        }
        anyhow::bail!("Native notification frame limit")
    }

    pub(crate) async fn close(self) -> Result<()> {
        self.session.close().await
    }

    #[cfg(test)]
    pub(crate) fn from_session_for_test(session: AsyncSession, clock: Arc<dyn Clock>) -> Self {
        let now = clock.monotonic_ms();
        Self {
            session,
            clock,
            timeout: Duration::from_secs(5),
            sequence: 1,
            last_keepalive_ms: now,
            inbox: Inbox::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn push(sequence: u32, selector: &[u8]) -> Longlink {
        Longlink {
            command: 24,
            sequence,
            payload: selector.to_vec(),
        }
    }
    #[test]
    fn selectors_are_strict_big_endian_work_hints() {
        assert_eq!(
            notification(&push(0, &6u32.to_be_bytes())).unwrap(),
            Some(Notification {
                command: 24,
                selector: 6
            })
        );
        assert!(notification(&push(0, &8u32.to_be_bytes()))
            .unwrap()
            .is_none());
        // The Moments sync bit is kept on its own and beside message bits;
        // the caller reads which work the selector asks for.
        for selector in [0x100u32, 0x102, 0x308] {
            assert_eq!(
                notification(&push(0, &selector.to_be_bytes())).unwrap(),
                Some(Notification {
                    command: 24,
                    selector
                })
            );
        }
        assert!(notification(&push(0, &0x200u32.to_be_bytes()))
            .unwrap()
            .is_none());
        let moments = notification(&push(0, &0x100u32.to_be_bytes()))
            .unwrap()
            .unwrap();
        assert!(moments.requests_moments_sync() && !moments.requests_message_sync());
        let both = notification(&push(0, &0x101u32.to_be_bytes()))
            .unwrap()
            .unwrap();
        assert!(both.requests_moments_sync() && both.requests_message_sync());
        let messages = notification(&push(0, &6u32.to_be_bytes()))
            .unwrap()
            .unwrap();
        assert!(!messages.requests_moments_sync() && messages.requests_message_sync());
        assert!(notification(&push(12, &6u32.to_be_bytes()))
            .unwrap()
            .is_none());
        for invalid in [&[][..], &[6][..], &[0, 0, 6][..], &[0; 5][..]] {
            assert!(notification(&push(0, invalid)).is_err());
        }
    }
    /// Hand-built from the official client's layout: command 192 carries the
    /// favsync selector as four big-endian bytes, 1 for items and 4 for tags.
    /// Any other payload is kept as a notice too, and never fails the inbox.
    #[test]
    fn favorites_notices_are_kept_whatever_their_payload_and_coalesce_apart() {
        let favorites = |payload: &[u8]| Longlink {
            command: FAVORITES_NOTIFY_COMMAND,
            sequence: 0,
            payload: payload.to_vec(),
        };
        for selector in [1u32, 4, 2] {
            let notice = notification(&favorites(&selector.to_be_bytes()))
                .unwrap()
                .unwrap();
            assert!(notice.is_favorites_notice());
            assert_eq!(notice.selector, selector);
        }
        for payload in [&[][..], &[0, 0, 0, 0], &[0, 0, 1], &[0, 0, 0, 0, 4]] {
            let notice = notification(&favorites(payload)).unwrap().unwrap();
            assert!(notice.is_favorites_notice());
            assert_eq!(notice.selector, 0);
            let mut inbox = Inbox::default();
            inbox.observe(&favorites(payload)).unwrap();
            assert_eq!(inbox.pending.pop_front(), Some(notice));
        }
        let mut inbox = Inbox::default();
        inbox.observe(&favorites(&[0, 0, 0, 1])).unwrap();
        inbox.observe(&push(0, &2u32.to_be_bytes())).unwrap();
        inbox.observe(&favorites(&[0, 0, 0, 4])).unwrap();
        let both = inbox.pending.pop_front().unwrap();
        assert!(both.is_favorites_notice());
        assert_eq!(both.selector, 5);
        let messages = inbox.pending.pop_front().unwrap();
        assert_eq!((messages.command, messages.selector), (24, 2));
        assert!(!messages.is_favorites_notice());
    }
    #[test]
    fn an_action_2_notice_asks_for_clawbot_sync_only_for_its_selector() {
        let found = notifications(&reliable("10021a020818")).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].is_clawbot_notice() && found[0].selector == 24);
        assert!(!found[0].is_contact_notice() && !found[0].requests_message_sync());
        assert!(notifications(&reliable("10021a020817")).unwrap().is_empty());
        assert!(notifications(&reliable("10031a020818")).unwrap().is_empty());
    }

    #[test]
    fn an_action_11_mask_with_bit_30_asks_for_clawbot_contacts() {
        let found = notifications(&reliable("100b1a06088080808004")).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].is_clawbot_contact_notice() && !found[0].is_contact_notice());
    }

    /// A longlink 356 from hand-written hex.
    fn reliable(payload: &str) -> Longlink {
        Longlink {
            command: 356,
            sequence: 0,
            payload: hex::decode(payload).unwrap(),
        }
    }
    fn contact(selector: u32) -> Notification {
        Notification {
            command: 356,
            selector,
        }
    }

    #[test]
    fn any_action_11_mask_with_bit_11_asks_for_the_contact_drain() {
        // Hand-written from a notice seen live right after a longlink
        // connected: {2: 11, 3: {1: 537921664}}, bits 7, 11, 20 and 29, with
        // no notify data. Bit 7 announces typing-ticket sync and bit 11 runs
        // the contact drain (both with sequence 0); bits 20 and 29 are ignored.
        let found = notifications(&reliable("100b1a06088091c08002")).unwrap();
        assert_eq!(
            found,
            vec![
                Notification {
                    command: TYPING_TICKET_NOTICE,
                    selector: 0,
                },
                contact(0),
            ]
        );
        assert!(found[0].is_typing_ticket_notice() && !found[0].is_contact_notice());
        assert!(found[1].is_contact_notice() && !found[1].is_openim_contact_notice());
        // Mask 2048 with the notify sequence of a live phone remark edit,
        // {2: 11, 3: {1: 2048, 2: {1: 0x4000004}}}.
        assert_eq!(
            notifications(&reliable("100b1a0a08801012050884808020")).unwrap(),
            vec![contact(0x4000004)]
        );
        // An empty notify buffer also sends 0.
        assert_eq!(
            notifications(&reliable("100b1a050880101200")).unwrap(),
            vec![contact(0)]
        );
        // A sequence above 32 bits is reported as 0.
        assert_eq!(
            notifications(&reliable("100b1a0c088010120708808080808020")).unwrap(),
            vec![contact(0)]
        );
        // Notify data that doesn't parse runs nothing, as on Linux.
        assert!(notifications(&reliable("100b1a060880101201ff"))
            .unwrap()
            .is_empty());
        // Action 12's mask starts at biz 64: bits 11 and 12 there are
        // neither contact stream.
        assert!(notifications(&reliable("100c1a0708803012020807"))
            .unwrap()
            .is_empty());
        // A command 356 that isn't a push is never a notice.
        let mut reply = reliable("100b1a06088091c08002");
        reply.sequence = 3;
        assert!(notifications(&reply).unwrap().is_empty());
    }

    #[test]
    fn queued_contact_notices_keep_the_newest_notify_sequence() {
        let mut inbox = Inbox::default();
        inbox.observe(&push(0, &2u32.to_be_bytes())).unwrap();
        // {2: 11, 3: {1: 2048, 2: {1: 0x20004}}}, then the same with 0x4000004.
        inbox
            .observe(&reliable("100b1a09088010120408848008"))
            .unwrap();
        inbox
            .observe(&reliable("100b1a0a08801012050884808020"))
            .unwrap();
        // A later notice without notify data keeps the queued contact sequence
        // and queues the distinct biz-7 typing-ticket notice once.
        inbox.observe(&reliable("100b1a06088091c08002")).unwrap();
        assert_eq!(inbox.pending.len(), 3);
        assert_eq!(inbox.pending[1], contact(0x4000004));
        assert_eq!(
            inbox.pending[2],
            Notification {
                command: TYPING_TICKET_NOTICE,
                selector: 0,
            }
        );
    }
    #[test]
    fn wecom_sync_pushes_are_kept_apart_from_message_pushes() {
        // Command 24 with only selector bit 0x200000 asks for CGI 810.
        let wecom = notification(&push(0, &0x20_0000u32.to_be_bytes()))
            .unwrap()
            .unwrap();
        assert!(wecom.is_openim_sync_notice());
        let both = notification(&push(0, &0x20_0002u32.to_be_bytes()))
            .unwrap()
            .unwrap();
        assert!(!both.is_openim_sync_notice());
        let mut inbox = Inbox::default();
        inbox.observe(&push(0, &2u32.to_be_bytes())).unwrap();
        inbox
            .observe(&push(0, &0x20_0000u32.to_be_bytes()))
            .unwrap();
        inbox.observe(&push(0, &4u32.to_be_bytes())).unwrap();
        assert_eq!(inbox.pending.len(), 2);
        assert_eq!(inbox.pending.pop_front().unwrap().selector, 6);
        assert!(inbox.pending.pop_front().unwrap().is_openim_sync_notice());
    }

    #[test]
    fn a_reliable_notify_for_biz_12_asks_for_wecom_contact_sync() {
        // Hand-written from the Linux 4.1.13.26 `ActionCodeNotify`,
        // `ReliableNotifyCommBizData` and `ReliableSyncNotifyData` schemas in
        // the follow-up static report: {2: 11, 3: {1: 4096, 2: {1: 7}}}.
        let notice = |payload: &str| Longlink {
            command: 356,
            sequence: 0,
            payload: hex::decode(payload).unwrap(),
        };
        let found = notifications(&notice("100b1a0708802012020807")).unwrap();
        assert_eq!(
            found,
            vec![Notification {
                command: OPENIM_CONTACT_NOTICE,
                selector: 7
            }]
        );
        assert!(found[0].is_openim_contact_notice());
        // Biz 11 and 12 together (mask 6144) with notify sequence 0x20004 run
        // both streams with that sequence, the contact drain first as Linux
        // walks the bits upward.
        let both = notifications(&notice("100b1a09088030120408848008")).unwrap();
        assert_eq!(
            both,
            vec![
                contact(0x20004),
                Notification {
                    command: OPENIM_CONTACT_NOTICE,
                    selector: 0x20004
                }
            ]
        );
        // Action 12 masks start at biz 64, so bit 12 there is not WeCom sync.
        assert!(notifications(&notice("100c1a0708802012020807"))
            .unwrap()
            .is_empty());
        let mut inbox = Inbox::default();
        inbox.observe(&notice("100b1a0708802012020807")).unwrap();
        inbox.observe(&notice("100b1a0708802012020809")).unwrap();
        assert_eq!(inbox.pending.len(), 1);
        assert_eq!(inbox.pending[0].selector, 9);
    }

    #[test]
    fn contact_hint_coalesces_separately_from_message_work() {
        use crate::protobuf as p;
        let hint = Longlink {
            command: 356,
            sequence: 0,
            payload: p::message(&[
                p::bytes(1, b"opaque"),
                p::uint(2, 11),
                p::bytes(
                    3,
                    &p::message(&[p::uint(1, 2048), p::bytes(2, &p::uint(1, 0x20004))]).unwrap(),
                ),
            ])
            .unwrap(),
        };
        let mut inbox = Inbox::default();
        inbox.observe(&push(0, &2u32.to_be_bytes())).unwrap();
        inbox.observe(&hint).unwrap();
        inbox.observe(&push(0, &4u32.to_be_bytes())).unwrap();
        inbox.observe(&hint).unwrap();
        assert_eq!(inbox.pending.len(), 2);
        assert_eq!(
            inbox.pending.pop_front().unwrap(),
            Notification {
                command: 24,
                selector: 6
            }
        );
        assert_eq!(
            inbox.pending.pop_front().unwrap(),
            Notification {
                command: 356,
                selector: 0x20004
            }
        );
        let mut malformed = hint;
        malformed.payload = p::message(&[p::uint(2, 11), p::bytes(3, b"invalid")]).unwrap();
        // An unreadable notice asks for nothing rather than failing a reply.
        assert!(notifications(&malformed).unwrap().is_empty());
    }
    #[test]
    fn interleaved_pushes_coalesce_without_confusing_keepalive_or_unknown_commands() {
        let mut inbox = Inbox {
            noop_sent_ms: Some(1_000),
            ..Default::default()
        };
        inbox.observe(&push(0, &2u32.to_be_bytes())).unwrap();
        inbox
            .observe(&Longlink {
                command: REPLY_OFFSET + NOOP,
                sequence: NOOP_SEQUENCE,
                payload: vec![],
            })
            .unwrap();
        inbox
            .observe(&Longlink {
                command: 912,
                sequence: 0,
                payload: vec![1, 2, 3],
            })
            .unwrap();
        inbox.observe(&push(0, &4u32.to_be_bytes())).unwrap();
        assert!(inbox.noop_sent_ms.is_none());
        assert_eq!(inbox.pending.pop_front().unwrap().selector, 6);
        assert!(inbox.pending.is_empty());
        assert!(inbox
            .observe(&Longlink {
                command: REPLY_OFFSET + NOOP,
                sequence: NOOP_SEQUENCE,
                payload: vec![1]
            })
            .is_err());
    }

    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn async_connection_handles_interleaved_notifications_and_keepalive_timeout() {
        use crate::{
            mmtls, protobuf as p,
            transport::{AsyncByteStream, Clock, ReadOutcome, TransportFuture},
        };
        use std::collections::VecDeque;
        use std::sync::{
            atomic::{AtomicBool, AtomicU64, Ordering},
            Mutex,
        };

        struct FakeClock(AtomicU64);
        impl Clock for FakeClock {
            fn monotonic_ms(&self) -> u64 {
                self.0.load(Ordering::Acquire)
            }
            fn unix_time_ms(&self) -> Result<u64> {
                Ok(1_700_000_000_000 + self.monotonic_ms())
            }
        }

        enum Step {
            Bytes(Vec<u8>),
            TimedOut,
        }

        struct MockPushStream {
            reads: VecDeque<Step>,
            writes: Arc<Mutex<Vec<Vec<u8>>>>,
            closed: Arc<AtomicBool>,
        }

        impl AsyncByteStream for MockPushStream {
            fn read<'a>(
                &'a mut self,
                buf: &'a mut [u8],
                _timeout: Duration,
            ) -> TransportFuture<'a, Result<ReadOutcome>> {
                let outcome = match self.reads.pop_front() {
                    Some(Step::Bytes(mut chunk)) => {
                        let take = chunk.len().min(buf.len());
                        buf[..take].copy_from_slice(&chunk[..take]);
                        if take < chunk.len() {
                            chunk.drain(..take);
                            self.reads.push_front(Step::Bytes(chunk));
                        }
                        ReadOutcome::Bytes(take)
                    }
                    Some(Step::TimedOut) | None => ReadOutcome::TimedOut,
                };
                Box::pin(async move { Ok(outcome) })
            }
            fn write_all<'a>(
                &'a mut self,
                buf: &'a [u8],
                _timeout: Duration,
            ) -> TransportFuture<'a, Result<()>> {
                self.writes.lock().unwrap().push(buf.to_vec());
                Box::pin(async { Ok(()) })
            }
            fn close<'a>(&'a mut self) -> TransportFuture<'a, Result<()>> {
                self.closed.store(true, Ordering::Release);
                Box::pin(async { Ok(()) })
            }
        }

        let key = vec![0x11; 16];
        let iv = vec![0x22; 12];
        let mut state = AccountState {
            schema: 1,
            device: crate::DeviceProfile {
                device_id: [b"A".as_slice(), &[1; 15]].concat(),
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 42,
            own_username: "synthetic_push".into(),
            cookie: vec![],
            session_key: vec![0x33; 16],
            request_key: vec![0x44; 24],
            response_key: vec![0x55; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };

        // Build a synthetic heartbeat response business envelope (CGI 518, mode 13 AES-192-GCM).
        let hb_plain =
            p::message(&[p::bytes(1, &p::uint(1, 0)), p::uint(2, 60), p::uint(3, 0)]).unwrap();
        let hb_cipher =
            crate::crypto::envelope_seal(&hb_plain, &state.response_key, b"", [0x77; 12]).unwrap();
        let hb_cookie = b"ck";
        let mut hb_tail = Vec::new();
        for value in [518u64, hb_plain.len() as u64, hb_plain.len() as u64, 0, 0] {
            hb_tail.extend(p::varint(value));
        }
        let header_size = 10 + hb_cookie.len() + hb_tail.len();
        let flags =
            (13u16 << 12) | ((hb_cookie.len() as u16) << 8) | ((header_size as u16) << 2) | 2;
        let mut hb_env = flags.to_le_bytes().to_vec();
        hb_env.extend(0i32.to_be_bytes());
        hb_env.extend(state.uin.to_be_bytes());
        hb_env.extend(hb_cookie);
        hb_env.extend(hb_tail);
        hb_env.extend(hb_cipher);

        let notify_frame = mmtls::pack_longlink(24, 0, &6u32.to_be_bytes()).unwrap();
        let hb_reply_frame = mmtls::pack_longlink(REPLY_OFFSET + 238, 1, &hb_env).unwrap();
        let r1 = mmtls::seal(0x17, &notify_frame, &key, &iv, 5).unwrap();
        let r2 = mmtls::seal(0x17, &hb_reply_frame, &key, &iv, 6).unwrap();

        let clock = Arc::new(FakeClock(AtomicU64::new(1_000)));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let stream = MockPushStream {
            reads: [Step::Bytes(r1), Step::Bytes(r2), Step::TimedOut]
                .into_iter()
                .collect(),
            writes: writes.clone(),
            closed: closed.clone(),
        };
        let session =
            mmtls::tests::async_session_for_test(Box::new(stream), clock.clone(), key, iv);
        let mut conn = AsyncConnection {
            session,
            clock: clock.clone(),
            timeout: Duration::from_secs(5),
            sequence: 1,
            last_keepalive_ms: 1_000,
            inbox: Inbox::default(),
        };

        // Heartbeat sees interleaved command 24 first, queues it, then decodes heartbeat reply + cookie.
        let hb = conn
            .heartbeat_guarded(&mut state, &[], || Ok(()))
            .await
            .unwrap();
        assert_eq!(hb.next_interval, 60);
        assert_eq!(state.cookie, b"ck");

        // Verify outgoing heartbeat protobuf used FakeClock's unix timestamp (1_700_000_001), not SystemTime.
        let sent_record = writes.lock().unwrap()[0].clone();
        let rec = mmtls::Record {
            header: sent_record[..5].try_into().unwrap(),
            body: sent_record[5..].to_vec(),
        };
        let frame_plain = mmtls::open(&rec, &[0x11; 16], &[0x22; 12], 3).unwrap();
        let frame = mmtls::unpack_longlink(&frame_plain).unwrap();
        assert_eq!(frame.command, 238);
        let env = crate::business::split(&frame.payload).unwrap();
        let hb_req_plain =
            crate::crypto::envelope_open(&env.payload, &state.request_key, b"").unwrap();
        let hb_req_fields = p::decode(&hb_req_plain).unwrap();
        assert_eq!(p::scalar(&hb_req_fields, 2).unwrap(), 1_700_000_001);

        // Queued notification is returned immediately on poll().
        let notif = conn.poll(Duration::from_secs(1)).await.unwrap().unwrap();
        assert_eq!(
            notif,
            Notification {
                command: 24,
                selector: 6
            }
        );

        // Advance past keepalive interval (30s): poll sends NOOP and returns None on idle timeout.
        clock.0.store(35_000, Ordering::Release);
        assert!(conn.poll(Duration::from_secs(1)).await.unwrap().is_none());
        assert_eq!(writes.lock().unwrap().len(), 2); // heartbeat + NOOP

        // Advance past NOOP reply timeout (15s): next poll fails closed.
        clock.0.store(55_000, Ordering::Release);
        assert!(conn.poll(Duration::from_secs(1)).await.is_err());

        conn.close().await.unwrap();
        assert!(closed.load(Ordering::Acquire));
    }

    #[test]
    fn reliable_notify_bit_7_yields_typing_ticket_notice() {
        use crate::protobuf as p;
        let biz_data = p::message(&[
            p::uint(1, 1 << 7),
            p::bytes(2, &p::message(&[p::uint(1, 42)]).unwrap()),
        ])
        .unwrap();
        let payload = p::message(&[p::uint(2, 11), p::bytes(3, &biz_data)]).unwrap();
        let packet = Longlink {
            command: RELIABLE_NOTIFY_COMMAND,
            sequence: 0,
            payload,
        };
        let notices = notifications(&packet).unwrap();
        assert_eq!(
            notices,
            vec![Notification {
                command: TYPING_TICKET_NOTICE,
                selector: 42,
            }]
        );
        assert!(notices[0].is_typing_ticket_notice());
    }
}
