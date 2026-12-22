//! Owned, fresh incoming controls. These never discharge profile projection.
use super::{
    authority::CallAuthorityLease,
    ownership::{AccountAuthority, CallIdentity},
};
use crate::{
    call_types::{CallKind, CallPendingOffer, CallPendingPhase, CallType},
    Core,
};
use std::{collections::BTreeMap, sync::Weak, time::Duration};
use std::{sync::Arc, time::Instant};
use tokio::sync::watch;
use wechat_protocol::{
    calls::{
        incoming::NotificationPayload,
        legacy::{decode_legacy_invite, LegacyVoiceInvite},
        system_message::{decode_system_control, DecodedCallControl, NotificationFamily},
    },
    wire::{decode_add_message, AddMessage, SyncBatch},
};

/// Decoded incoming call control payload (iLink/VoipMt or legacy VoIP).
pub enum IncomingControl {
    /// `<sysmsg type="ilinkvoip">` or `<sysmsg type="voipmt">` notification.
    ILink(Box<DecodedCallControl>),
    /// Legacy `AddMsg` type-50 `<voipinvitemsg>` voice invitation.
    Legacy(LegacyVoiceInvite),
    /// Legacy `AddMsg` type-50 cancel (`<voipinvitemsg>` non-invite status or
    /// `<voipmsg type="VoIPBubbleMsg">` with a matching room identifier).
    LegacyCancel { room_id: u32, room_key: Option<u64> },
}

impl IncomingControl {
    /// Return the inner iLink/VoipMt control when present.
    pub fn ilink(&self) -> Option<&DecodedCallControl> {
        match self {
            Self::ILink(control) => Some(control),
            Self::Legacy(_) | Self::LegacyCancel { .. } => None,
        }
    }

    /// Return a mutable reference to the inner iLink/VoipMt control when present.
    #[cfg(test)]
    pub(crate) fn ilink_mut(&mut self) -> Option<&mut DecodedCallControl> {
        match self {
            Self::ILink(control) => Some(control),
            Self::Legacy(_) | Self::LegacyCancel { .. } => None,
        }
    }

    /// Return the inner legacy VoIP invitation when present.
    pub fn legacy(&self) -> Option<&LegacyVoiceInvite> {
        match self {
            Self::Legacy(invite) => Some(invite),
            Self::ILink(_) | Self::LegacyCancel { .. } => None,
        }
    }

    /// Return `(room_id, room_key)` when this control cancels a legacy VoIP invite.
    pub fn legacy_cancel(&self) -> Option<(u32, Option<u64>)> {
        match *self {
            Self::LegacyCancel { room_id, room_key } => Some((room_id, room_key)),
            Self::ILink(_) | Self::Legacy(_) => None,
        }
    }
}

/// One authenticated live-sync control, copied only after encrypted staging.
/// Room/application data stays inside the account actor and is never an API event.
pub struct IncomingNotification {
    pub lease: CallAuthorityLease,
    pub receipt_id: String,
    pub source_created_at: u64,
    pub received_at_unix_ms: u64,
    pub own_username: String,
    pub caller_username: String,
    pub original_message: Arc<[u8]>,
    pub control: IncomingControl,
    pub(crate) core: Weak<Core>,
    pub(crate) header_from: String,
}

/// Recheck before every preparation mutation. Expiry is the offer's ring limit,
/// never proof that a remote operation or room has ended.
#[derive(Clone)]
pub struct IncomingGuard {
    pub(crate) lease: CallAuthorityLease,
    pub(crate) current: Arc<dyn Fn() -> bool + Send + Sync>,
}
impl IncomingGuard {
    pub fn is_current(&self) -> bool {
        self.lease.current() && (self.current)()
    }
}

/// The broker has reserved the daemon-wide slot, but no actionable offer exists
/// yet. Native actors own generic Auth7994, ringing ACK8069 and their receipts.
pub struct IncomingRequest {
    pub identity: CallIdentity,
    pub authority: AccountAuthority,
    pub expires: Instant,
    pub notification: Arc<IncomingNotification>,
    pub guard: IncomingGuard,
    pub registration: IncomingRegistration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegistrationState {
    Pending,
    Registered,
    Closed,
}

/// One request's actor-mailbox installation signal. Registration alone grants
/// no mutation permission: the actor must still check its authority/guard.
#[derive(Clone)]
pub struct IncomingRegistration {
    state: watch::Sender<RegistrationState>,
}
impl IncomingRegistration {
    pub(crate) fn new() -> Self {
        let (state, _) = watch::channel(RegistrationState::Pending);
        Self { state }
    }
    /// Call only after the exact actor/mailbox is installed, before any await,
    /// profile proof or Auth. A retired request cannot be registered again.
    pub fn mark_registered(&self) -> bool {
        let mut registered = false;
        self.state.send_if_modified(|state| match state {
            RegistrationState::Pending => {
                *state = RegistrationState::Registered;
                registered = true;
                true
            }
            RegistrationState::Registered => {
                registered = true;
                false
            }
            RegistrationState::Closed => false,
        });
        registered
    }
    pub(crate) fn is_registered(&self) -> bool {
        *self.state.borrow() == RegistrationState::Registered
    }
    pub(crate) fn close(&self) {
        self.state.send_replace(RegistrationState::Closed);
    }
    pub(crate) fn close_unregistered(&self) {
        self.state.send_if_modified(|state| {
            if *state == RegistrationState::Pending {
                *state = RegistrationState::Closed;
                true
            } else {
                false
            }
        });
    }
    pub(crate) async fn wait_registered(&self) -> bool {
        let mut state = self.state.subscribe();
        loop {
            match *state.borrow_and_update() {
                RegistrationState::Registered => return true,
                RegistrationState::Closed => return false,
                RegistrationState::Pending => {}
            }
            if state.changed().await.is_err() {
                return false;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncomingPreparation {
    /// No ringing ACK was submitted and no uncertain remote mutation remains.
    Ignored,
    /// The exact ringing ACK was verified and the actor can handle Answer/Reject.
    Acked,
    /// A source-verified terminal result for this exact room/attempt, including
    /// a terminal member update contained in the successful ringing ACK.
    Ended,
    /// Submission or cleanup is unresolved; the slot must remain occupied.
    Uncertain,
}

/// Where an acknowledged incoming offer stands, decided under one service lock
/// from one clock reading, so the actor acts on a single consistent answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncomingRing {
    /// Nobody owns it, its ring limit has not passed and a listener is ready.
    Ringing,
    /// As `Ringing`, but no listener is ready right now. Readiness is checked
    /// only between polls, so a brief reconnect does not end the offer.
    Unready,
    /// An owner's accepted Answer or Reject can still reach the actor, so the
    /// ring limit no longer applies.
    Claimed,
    /// Nobody owns it and its ring limit has passed.
    Expired,
    /// It is no longer this actor's to ring: it was cancelled or revoked, or an
    /// owner's action can no longer arrive.
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncomingCancellation {
    /// This notification does not apply to the actor's current source phase.
    Ignored,
    /// The actor verified local terminal state for this exact incoming attempt.
    Ended,
    /// Classification or submission remains unresolved; retain the reservation.
    Uncertain,
}

// These follow the official clients and are not a claim about a remote room's
// lifetime. An expired potentially submitted preparation remains uncertain.
/// An invitation whose server creation time is more than this many seconds old
/// is dropped, as the official clients do.
const STALE_INVITE_SECONDS: u64 = 60;
/// How long an unanswered invitation rings, counted from when it is received:
/// 58 seconds for a direct (`voip-2p`) call and 45 for a conference. When a
/// direct offer's limit passes, its actor sends the AcceptTimeout Exit.
fn ring_limit(conference: bool) -> Duration {
    Duration::from_secs(if conference { 45 } else { 58 })
}
/// How long a received invitation's locator is kept, separately from its ring
/// limit, so that a redelivered copy that is still fresh is recognised: the
/// freshness window, the five seconds of clock skew allowed below, one second
/// for whole-second rounding and some margin.
pub(super) const INVITE_RETENTION: Duration = Duration::from_secs(STALE_INVITE_SECONDS + 10);
/// Whether an invitation created at `source` (server seconds) may still ring at
/// `now`. It allows five seconds of clock skew into the future.
fn fresh_invitation(source: u64, now: u64) -> bool {
    source <= now.saturating_add(5) && now.saturating_sub(source) <= STALE_INVITE_SECONDS
}
pub(super) const MAX_PENDING: usize = 8;
const DEDUP_SECONDS: u64 = 300;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingStage {
    Waiting,
    Preparing,
    Offered,
}
pub(super) struct PendingEntry {
    pub metadata: CallPendingOffer,
    pub note: Arc<IncomingNotification>,
    pub expires: Instant,
    pub stage: PendingStage,
    pub cancelled: bool,
    pub identity: Option<CallIdentity>,
    pub admitted_member: Option<u32>,
    pub member_revision: u64,
    pub registration: Option<IncomingRegistration>,
}
impl Drop for PendingEntry {
    fn drop(&mut self) {
        if let Some(registration) = &self.registration {
            registration.close();
        }
    }
}
impl PendingEntry {
    pub fn matches_cancel(&self, note: &IncomingNotification) -> bool {
        if !self.matches_cancel_source(note) {
            return false;
        }
        if let (Some(invite), Some((room_id, room_key))) =
            (self.note.control.legacy(), note.control.legacy_cancel())
        {
            return invite.room_id == room_id && room_key.is_none_or(|k| k == invite.room_key);
        }
        let (Some(self_ctrl), Some(note_ctrl)) = (self.note.control.ilink(), note.control.ilink())
        else {
            return false;
        };
        let (NotificationPayload::Invite(invite), NotificationPayload::Cancel(cancel)) =
            (&self_ctrl.payload, &note_ctrl.payload)
        else {
            return false;
        };
        self.admitted_member.or(invite.member_id) == cancel.member_id
    }
    pub fn matches_cancel_source(&self, note: &IncomingNotification) -> bool {
        if let (Some(invite), Some((room_id, room_key))) =
            (self.note.control.legacy(), note.control.legacy_cancel())
        {
            return self.note.lease.current()
                && note.lease.current()
                && self.note.lease.authority() == note.lease.authority()
                && invite.room_id == room_id
                && room_key.is_none_or(|k| k == invite.room_key)
                && self.note.header_from == note.header_from
                && self.note.own_username == note.own_username;
        }
        let (Some(self_ctrl), Some(note_ctrl)) = (self.note.control.ilink(), note.control.ilink())
        else {
            return false;
        };
        let (NotificationPayload::Invite(invite), NotificationPayload::Cancel(cancel)) =
            (&self_ctrl.payload, &note_ctrl.payload)
        else {
            return false;
        };
        if cancel.member_id.is_none() {
            return false;
        }
        self.note.lease.current()
            && note.lease.current()
            && self.note.lease.authority() == note.lease.authority()
            && invite.room_id.is_some()
            && invite.room_id == cancel.room_id
            && invite.room_key.is_some()
            && invite.room_key == cancel.room_key
            && self.note.header_from == note.header_from
            && self.note.own_username == note.own_username
            && invite.callee_username.as_deref() == Some(note.own_username.as_str())
    }
    pub fn view(&self, account: &str) -> Option<CallPendingOffer> {
        (self.note.lease.authority().account_id == account
            && !self.cancelled
            && self.stage != PendingStage::Offered
            && Instant::now() < self.expires)
            .then(|| self.metadata.clone())
    }
}
#[derive(Default)]
pub(super) struct Registry {
    pub entries: BTreeMap<String, PendingEntry>,
    pub rooms: BTreeMap<String, Instant>,
    pub receipts: BTreeMap<String, Instant>,
    pub cancellations: BTreeMap<(String, u64, u32, Option<u32>), Instant>,
}
impl Registry {
    pub fn prune_dedup(&mut self) {
        let now = Instant::now();
        self.rooms.retain(|_, expiry| *expiry > now);
        self.receipts.retain(|_, expiry| *expiry > now);
        self.cancellations.retain(|_, expiry| *expiry > now);
    }
    pub fn room(note: &IncomingNotification) -> Option<String> {
        let (prefix, room, key) = match &note.control {
            IncomingControl::ILink(control) => match &control.payload {
                NotificationPayload::Invite(invite) => ("", invite.room_id?, invite.room_key?),
                NotificationPayload::Cancel(cancel) => ("", cancel.room_id?, cancel.room_key?),
            },
            IncomingControl::Legacy(invite) => {
                ("legacy:", u64::from(invite.room_id), invite.room_key)
            }
            IncomingControl::LegacyCancel { .. } => return None,
        };
        Some(format!(
            "{}:{}:{prefix}{room}:{key}",
            note.lease.authority().account_id,
            note.lease.authority().generation
        ))
    }
    pub fn insert(&mut self, note: IncomingNotification, remaining: Duration) -> Option<String> {
        self.prune_dedup();
        let room = Self::room(&note)?;
        let receipt = format!(
            "{}:{}:{}",
            note.lease.authority().account_id,
            note.lease.authority().generation,
            note.receipt_id
        );
        if self.rooms.contains_key(&room)
            || self
                .entries
                .values()
                .any(|entry| Self::room(&entry.note).as_deref() == Some(room.as_str()))
            || self.receipts.contains_key(&receipt)
            || self.entries.len() >= MAX_PENDING
            || self.receipts.len() >= 256
            || self.rooms.len() >= 256
        {
            return None;
        }
        let now = Instant::now();
        self.rooms
            .insert(room, now + Duration::from_secs(DEDUP_SECONDS));
        self.receipts
            .insert(receipt, now + Duration::from_secs(DEDUP_SECONDS));
        let id = uuid::Uuid::new_v4().to_string();
        let call_type = match &note.control {
            IncomingControl::ILink(control) => match &control.payload {
                NotificationPayload::Invite(invite) if invite.room_type == Some(1) => {
                    CallType::Video
                }
                _ => CallType::Voice,
            },
            IncomingControl::Legacy(_) | IncomingControl::LegacyCancel { .. } => CallType::Voice,
        };
        self.entries.insert(
            id.clone(),
            PendingEntry {
                metadata: CallPendingOffer {
                    call_id: id.clone(),
                    revision: 1,
                    kind: CallKind::Direct,
                    call_type,
                    caller_id: note.caller_username.clone(),
                    phase: CallPendingPhase::WaitingForReady,
                },
                note: Arc::new(note),
                expires: now + remaining,
                stage: PendingStage::Waiting,
                cancelled: false,
                identity: None,
                admitted_member: None,
                member_revision: 0,
                registration: None,
            },
        );
        Some(id)
    }
}

/// Inspect only this newly staged live batch. Recovery/catchup never calls this
/// hook, and decoding does not mark a command projected or move its cursor.
pub(crate) fn after_sync_staged(
    core: &Arc<Core>,
    account: &str,
    batch_id: &str,
    batch: &SyncBatch,
    origin: &str,
) {
    if origin != "live" {
        return;
    }
    let Ok(lease) = core.call_authority(account) else {
        return;
    };
    let Ok(state) = core.account_state(account) else {
        return;
    };
    let received = chrono::Utc::now().timestamp_millis();
    let Ok(received) = u64::try_from(received) else {
        return;
    };
    let own = state.own_username.clone();
    // No private credential state crosses into the queue.
    drop(state);
    for (index, command) in batch
        .commands
        .iter()
        .enumerate()
        .filter(|(_, command)| command.id == 5)
    {
        let Ok(message) = decode_add_message(&command.payload, &own) else {
            continue;
        };
        if message.outgoing || message.to != own {
            continue;
        }
        if message.message_type == crate::call_records::CALL_RECORD_TYPE {
            dispatch_legacy_sync_message(
                core,
                &lease,
                batch_id,
                index,
                &own,
                received,
                &command.payload,
                message,
            );
            continue;
        }
        if message.message_type != 10002 {
            continue;
        }
        let source = u64::from(message.created_at);
        if !fresh_invitation(source, received / 1000) {
            if let Some(family) = call_sysmsg_family_hint(&message) {
                core.count_sync(crate::SyncWork::CallNotificationDropped {
                    family,
                    reason: "stale_invitation",
                });
            }
            continue;
        }
        let control = match decode_system_control(&message) {
            Ok(Some(control)) => control,
            Ok(None) => continue,
            Err(_) => {
                if let Some(family) = call_sysmsg_family_hint(&message) {
                    core.count_sync(crate::SyncWork::CallNotificationDropped {
                        family,
                        reason: "decode_failed",
                    });
                }
                continue;
            }
        };
        let family = call_family_name(control.family);
        let conference = is_conference_control(&control, &message.from);
        let remaining = ring_limit(conference);
        if conference {
            let caller = match conference_caller(&control, &own) {
                Ok(caller) => caller,
                Err(reason) => {
                    core.count_sync(crate::SyncWork::CallNotificationDropped { family, reason });
                    continue;
                }
            };
            let note = IncomingNotification {
                lease: lease.clone(),
                receipt_id: format!("{batch_id}:{index}"),
                source_created_at: source,
                received_at_unix_ms: received,
                own_username: own.clone(),
                caller_username: caller,
                original_message: Arc::from(command.payload.clone()),
                control: IncomingControl::ILink(Box::new(control)),
                core: Arc::downgrade(core),
                header_from: message.from,
            };
            if let Ok(service) = core.call_service(&lease.authority().account_id) {
                service.observe_conference(Arc::new(note), remaining);
            } else {
                core.count_sync(crate::SyncWork::CallNotificationDropped {
                    family,
                    reason: "service_unavailable",
                });
            }
            continue;
        }
        let caller = match direct_caller(&control, &message.from, &own) {
            Ok(caller) => caller,
            Err(reason) => {
                core.count_sync(crate::SyncWork::CallNotificationDropped { family, reason });
                continue;
            }
        };
        let note = IncomingNotification {
            lease: lease.clone(),
            receipt_id: format!("{batch_id}:{index}"),
            source_created_at: source,
            received_at_unix_ms: received,
            own_username: own.clone(),
            caller_username: caller,
            original_message: Arc::from(command.payload.clone()),
            control: IncomingControl::ILink(Box::new(control)),
            core: Arc::downgrade(core),
            header_from: message.from,
        };
        if let Ok(service) = core.call_service(&lease.authority().account_id) {
            service.ingest_incoming(note, remaining);
        } else {
            core.count_sync(crate::SyncWork::CallNotificationDropped {
                family,
                reason: "service_unavailable",
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_legacy_sync_message(
    core: &Arc<Core>,
    lease: &CallAuthorityLease,
    batch_id: &str,
    index: usize,
    own: &str,
    received: u64,
    payload: &[u8],
    message: AddMessage,
) {
    let source = u64::from(message.created_at);
    if !fresh_invitation(source, received / 1000)
        || message.from.ends_with("@chatroom")
        || !valid_identity(&message.from)
        || message.from == own
    {
        return;
    }
    let control = match decode_legacy_invite(&message) {
        Ok(Some(legacy)) if legacy.is_live_invite() => {
            if !legacy.is_voice() {
                return;
            }
            IncomingControl::Legacy(legacy)
        }
        Ok(Some(legacy)) => IncomingControl::LegacyCancel {
            room_id: legacy.room_id,
            room_key: Some(legacy.room_key),
        },
        Ok(None) => {
            let Some(crate::call_records::CallRecordXml::Bubble(bubble)) =
                std::str::from_utf8(&message.content)
                    .ok()
                    .and_then(crate::call_records::parse)
            else {
                return;
            };
            let Ok(room_id) = u32::try_from(bubble.room_id) else {
                return;
            };
            if room_id == 0 {
                return;
            }
            IncomingControl::LegacyCancel {
                room_id,
                room_key: None,
            }
        }
        Err(_) => return,
    };
    let note = IncomingNotification {
        lease: lease.clone(),
        receipt_id: format!("{batch_id}:{index}"),
        source_created_at: source,
        received_at_unix_ms: received,
        own_username: own.to_owned(),
        caller_username: message.from.clone(),
        original_message: Arc::from(payload.to_vec()),
        control,
        core: Arc::downgrade(core),
        header_from: message.from,
    };
    if let Ok(service) = core.call_service(&lease.authority().account_id) {
        service.ingest_incoming(note, ring_limit(false));
    } else {
        core.count_sync(crate::SyncWork::CallNotificationDropped {
            family: "legacyvoip",
            reason: "service_unavailable",
        });
    }
}

pub(super) fn call_family_name(family: NotificationFamily) -> &'static str {
    match family {
        NotificationFamily::ILinkVoip => "ilinkvoip",
        NotificationFamily::VoipMt => "voipmt",
        _ => "unknown",
    }
}

fn call_sysmsg_family_hint(message: &AddMessage) -> Option<&'static str> {
    let mut end = message.content.len().min(512);
    while end > 0 && std::str::from_utf8(&message.content[..end]).is_err() {
        end -= 1;
    }
    let head = std::str::from_utf8(&message.content[..end]).ok()?;
    let xml = if message.from.ends_with("@chatroom") && !head.trim_start().starts_with('<') {
        head.split_once(":\n").map(|(_, rest)| rest).unwrap_or(head)
    } else {
        head
    };
    let rest = xml.trim_start().strip_prefix("<sysmsg")?;
    if !rest.starts_with(|character: char| character.is_ascii_whitespace()) {
        return None;
    }
    let open_tag = rest.split('>').next()?;
    if open_tag.contains("type=\"voipmt\"") || open_tag.contains("type='voipmt'") {
        Some("voipmt")
    } else if open_tag.contains("type=\"ilinkvoip\"") || open_tag.contains("type='ilinkvoip'") {
        Some("ilinkvoip")
    } else {
        None
    }
}

fn is_conference_control(control: &DecodedCallControl, from: &str) -> bool {
    control.family == NotificationFamily::VoipMt
        || matches!(
            &control.payload,
            NotificationPayload::Invite(invite)
                if invite.sub_app_id.as_deref() == Some("voip-mt")
                    || invite
                        .wechat_group_id
                        .as_deref()
                        .is_some_and(|group| !group.is_empty())
        )
        || (matches!(control.payload, NotificationPayload::Cancel(_))
            && from.ends_with("@chatroom"))
}

fn conference_caller(
    control: &DecodedCallControl,
    own: &str,
) -> std::result::Result<String, &'static str> {
    match &control.payload {
        NotificationPayload::Invite(invite) => {
            if invite.callee_username.as_deref() != Some(own) {
                return Err("callee_mismatch");
            }
            let resolved = invite
                .caller_username
                .as_deref()
                .filter(|caller| !caller.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| {
                    control
                        .carrier
                        .conference_join_context()
                        .ok()
                        .map(|context| context.caller_username)
                });
            let Some(caller) = resolved.filter(|caller| valid_identity(caller) && caller != own)
            else {
                return Err("invalid_caller");
            };
            if let Some(source_sender) = control.source_sender.as_deref() {
                if !valid_identity(source_sender) || source_sender != caller {
                    return Err("source_sender_mismatch");
                }
            }
            Ok(caller)
        }
        NotificationPayload::Cancel(_) => match control.source_sender.as_deref() {
            Some(source_sender) if valid_identity(source_sender) => Ok(source_sender.to_owned()),
            Some(_) => Err("invalid_caller"),
            None => Ok(String::new()),
        },
    }
}

fn direct_caller(
    control: &DecodedCallControl,
    from: &str,
    own: &str,
) -> std::result::Result<String, &'static str> {
    if from.ends_with("@chatroom") {
        return Err("invalid_direct_invite");
    }
    match &control.payload {
        NotificationPayload::Invite(invite) => {
            if invite.callee_username.as_deref() != Some(own) {
                return Err("callee_mismatch");
            }
            if !matches!(invite.room_type, Some(1 | 2))
                || invite.app_id.as_deref() != Some("wechat")
                || invite.sub_app_id.as_deref() != Some("voip-2p")
                || invite
                    .wechat_group_id
                    .as_deref()
                    .is_some_and(|group| !group.is_empty())
                || invite.room_id.is_none_or(|id| id == 0)
                || invite.room_key.is_none_or(|key| key == 0)
                || invite.member_id.is_none()
                || !invite.caller_openid.as_deref().is_some_and(valid_identity)
                || !invite.callee_openid.as_deref().is_some_and(valid_identity)
            {
                return Err("invalid_direct_invite");
            }
            let Some(caller) = invite
                .caller_username
                .as_deref()
                .filter(|caller| valid_identity(caller) && *caller != own)
            else {
                return Err("invalid_caller");
            };
            Ok(caller.to_owned())
        }
        NotificationPayload::Cancel(_) => Ok(String::new()),
    }
}
fn valid_identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.chars().any(char::is_control)
        && !value.ends_with("@chatroom")
}

#[cfg(test)]
#[path = "notifications/tests.rs"]
mod tests;
