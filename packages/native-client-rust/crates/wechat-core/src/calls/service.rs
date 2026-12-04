//! Account-bound call service shared by HTTP/WebSocket clients and native actors.
//! The backend owns remote operations and authentication; ownership is reserved
//! before dispatch and stale callbacks cannot affect a later call.
use super::ownership::{
    self, AccountAuthority, CallIdentity, Decision, Operation, Ownership, Phase, Ticket,
};
use super::pcm_envelope::{
    self as frame, video_rotation_degrees, MediaFrame, MediaHeader, MediaStream,
};
use super::sync_clock::{
    MediaSyncClock, MediaSyncConfig, SyncStream, SyncedAudioQueue, MAX_SYNCED_VIDEO_FRAMES,
    VIDEO_TRANSCODE_LEAD,
};
use crate::call_types::*;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
    time::{Duration, Instant},
};
use tokio::sync::{broadcast, mpsc};
use wechat_calls::audio::AudioFormat;
#[path = "service/ingress.rs"]
mod ingress;
#[path = "service/output.rs"]
mod output;

type BackendFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
#[derive(Clone, Copy, Debug)]
pub struct CallServiceError(pub CallErrorCode);
impl CallServiceError {
    pub fn code(&self) -> &'static str {
        match self.0 {
            CallErrorCode::InvalidRequest => "invalid_request",
            CallErrorCode::Busy => "busy",
            CallErrorCode::AlreadyClaimed => "already_claimed",
            CallErrorCode::OfferExpired => "offer_expired",
            CallErrorCode::NotOwner => "not_owner",
            CallErrorCode::Unsupported => "unsupported",
            CallErrorCode::MediaNotReady => "media_not_ready",
            CallErrorCode::OutcomeUnknown => "outcome_unknown",
            CallErrorCode::Capacity => "capacity",
            CallErrorCode::Stale => "stale",
            CallErrorCode::Forbidden => "forbidden",
            CallErrorCode::Closed => "closed",
        }
    }
}
impl std::fmt::Display for CallServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for CallServiceError {}
impl From<ownership::Error> for CallServiceError {
    fn from(e: ownership::Error) -> Self {
        Self(match e {
            ownership::Error::Busy => CallErrorCode::Busy,
            ownership::Error::NotReady => CallErrorCode::MediaNotReady,
            ownership::Error::NotOwner => CallErrorCode::NotOwner,
            ownership::Error::Capacity => CallErrorCode::Capacity,
            ownership::Error::Stale => CallErrorCode::Stale,
            ownership::Error::NotConnected => CallErrorCode::Closed,
            _ => CallErrorCode::InvalidRequest,
        })
    }
}
type Result<T> = std::result::Result<T, CallServiceError>;
fn error(code: CallErrorCode) -> CallServiceError {
    CallServiceError(code)
}

pub struct ControlConnection {
    pub client_id: String,
    pub events: mpsc::Receiver<CallEvent>,
}
pub struct MediaConnection {
    pub id: String,
    pub frames: MediaReceiveQueue,
    pub ready: CallEvent,
}

const MEDIA_RECEIVE_CAPACITY: usize = 16;

#[derive(Clone)]
pub struct ReceivedCallAudio {
    pub bytes: Vec<u8>,
    pub enqueued_at: Instant,
    pub producer_gap: Option<Duration>,
}

#[path = "service/media_queue.rs"]
mod media_queue;
use media_queue::MediaQueue;
pub use media_queue::{MediaDelivery, MediaReceiveQueue};

#[derive(Clone, Copy)]
pub enum BackendOutcome {
    Admitted,
    Connected,
    Ended,
    Uncertain,
}
#[derive(Clone)]
pub struct BackendRequest {
    pub request_id: String,
    pub ticket: Ticket,
    pub peer_id: String,
    pub call_type: CallType,
    pub camera_enabled: bool,
    pub muted: bool,
    pub video_capabilities: Option<CallVideoCapabilities>,
    pub conference_invitees: Option<Vec<String>>,
    pub conference_invitation: Option<CallConferenceInvitation>,
}

pub struct BackendInviteRequest {
    pub identity: CallIdentity,
    pub request_id: String,
    pub contacts: Vec<String>,
}
/// Owned audio admitted for one call generation. The backend must fence delayed
/// submissions against its latest generation and accepted account authority.
pub struct BackendAudioRequest {
    pub identity: CallIdentity,
    pub format: CallAudioFormat,
    pub generation: u32,
    pub sequence: u64,
    pub timestamp_micros: u64,
    pub samples: Vec<i16>,
    lease: Arc<AtomicU32>,
}
impl BackendAudioRequest {
    /// Recheck immediately before packet submission; an async queue must retain
    /// this permit rather than just copying its original generation number.
    pub fn is_current(&self) -> bool {
        self.generation != 0 && self.lease.load(Ordering::Acquire) == self.generation
    }
}
/// Which receive video tracks the owning client watches. Every track, until it says otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoWatch {
    /// Set for tracks without an entry in `exceptions`.
    off: bool,
    /// Track IDs set to the opposite of `off`.
    exceptions: BTreeSet<u32>,
}
impl VideoWatch {
    /// Whether the client watches `track_id`.
    pub fn watches(&self, track_id: u32) -> bool {
        self.off == self.exceptions.contains(&track_id)
    }
    /// Change one track, or every track when `track_id` is `None`.
    pub fn set(&mut self, track_id: Option<u32>, enabled: bool) {
        match track_id {
            Some(id) if enabled == self.off => {
                self.exceptions.insert(id);
            }
            Some(id) => {
                self.exceptions.remove(&id);
            }
            None => {
                self.off = !enabled;
                self.exceptions.clear();
            }
        }
    }
}

/// Owned video frame admitted for one call camera generation.
pub struct BackendVideoRequest {
    pub identity: CallIdentity,
    pub codec: CallVideoCodec,
    pub generation: u32,
    pub flags: u16,
    pub timestamp_micros: u64,
    pub payload: Vec<u8>,
    lease: Arc<AtomicU32>,
}
impl BackendVideoRequest {
    /// Recheck immediately before packet submission.
    pub fn is_current(&self) -> bool {
        self.generation != 0 && self.lease.load(Ordering::Acquire) == self.generation
    }
}
/// Implementations must persist each remote mutation before submission and check
/// current account/logout generations. No backend is implicitly enabled by a socket.
pub trait CallBackend: Send + Sync {
    fn conference_invitations(
        &self,
        _authority: &AccountAuthority,
    ) -> Vec<CallConferenceInvitation> {
        vec![]
    }
    fn set_muted(&self, _identity: CallIdentity, _muted: bool) -> BackendFuture<Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn set_camera(&self, _identity: CallIdentity, _enabled: bool) -> BackendFuture<Result<()>> {
        Box::pin(async { Ok(()) })
    }
    /// Apply which receive video tracks the owning client watches. Each call carries the
    /// whole setting, so the latest one wins.
    fn set_video_watch(
        &self,
        _identity: CallIdentity,
        _watch: VideoWatch,
    ) -> BackendFuture<Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn invite(
        &self,
        _request: BackendInviteRequest,
    ) -> BackendFuture<Result<Vec<CallInvitationResult>>> {
        Box::pin(async { Err(error(CallErrorCode::Unsupported)) })
    }
    fn authority(&self, account: &str) -> Option<AccountAuthority>;
    fn capabilities(&self, account: &str) -> CallCapabilities;
    /// Retain a fresh group invitation or withdraw its pending entry context.
    /// This callback performs no network or profile operation.
    fn observe_conference(
        &self,
        _note: Arc<super::notifications::IncomingNotification>,
        _ttl: Duration,
    ) {
    }
    /// This only admits an actor's supported identity/scope; it performs no I/O.
    fn incoming_supported(&self, _authority: &AccountAuthority, _caller: &str) -> bool {
        false
    }
    /// Called outside the sync staging/account-lock path, once per reservation.
    /// Install the exact actor/mailbox and mark request.registration before the first preparation await so a
    /// concurrent Cancel can be admitted before Auth completes and ACK begins.
    /// Returning Acked also requires that actor to handle Answer/Reject.
    fn prepare_incoming(
        &self,
        _request: super::notifications::IncomingRequest,
    ) -> BackendFuture<Result<super::notifications::IncomingPreparation>> {
        Box::pin(async { Ok(super::notifications::IncomingPreparation::Ignored) })
    }
    /// Classify an owned cancellation against the actor's serialized source
    /// phase. Delivery may run while preparation awaits Auth; it must not wait
    /// on a broker-held account lock or invent a remote refusal/Exit.
    fn cancel_incoming(
        &self,
        _identity: CallIdentity,
        _notification: Arc<super::notifications::IncomingNotification>,
    ) -> BackendFuture<Result<super::notifications::IncomingCancellation>> {
        Box::pin(async { Ok(super::notifications::IncomingCancellation::Uncertain) })
    }
    fn submit(
        &self,
        request: BackendRequest,
        sink: BackendSink,
    ) -> BackendFuture<Result<BackendOutcome>>;
    /// Check identity, accepted account authority and generation again at the
    /// actual packet submission point, including work delayed in an async queue.
    fn send_audio(&self, request: BackendAudioRequest) -> BackendFuture<Result<()>>;
    /// Submit one video frame on the active camera generation.
    fn send_video(&self, _request: BackendVideoRequest) -> BackendFuture<Result<()>> {
        Box::pin(async { Err(error(CallErrorCode::Unsupported)) })
    }
    /// Install a newer send generation and discard older queued/in-flight audio.
    fn clear_audio(&self, _identity: CallIdentity, _generation: u32) -> BackendFuture<Result<()>> {
        Box::pin(async { Ok(()) })
    }
    /// Install a newer video send generation and discard older queued/in-flight video.
    fn clear_video(&self, _identity: CallIdentity, _generation: u32) -> BackendFuture<Result<()>> {
        Box::pin(async { Ok(()) })
    }
    /// Request a fresh keyframe (`IRequest`) from a remote video sender.
    fn request_video_keyframe(
        &self,
        _identity: CallIdentity,
        _track_id: u32,
    ) -> BackendFuture<Result<()>> {
        Box::pin(async { Ok(()) })
    }
    fn stop(&self, identity: CallIdentity) -> BackendFuture<Result<BackendOutcome>>;
    /// Close only the local session ledger after its worker stops. Unknown
    /// remote action outcomes must remain unchanged and must never be retried.
    fn close_local(
        &self,
        _identity: CallIdentity,
        _reason: wechat_store::CallLocalEndReason,
    ) -> BackendFuture<Result<()>> {
        Box::pin(async { Err(error(CallErrorCode::Unsupported)) })
    }
}
#[derive(Clone)]
pub struct BackendSink {
    service: Weak<CallService>,
    ticket: Ticket,
}
impl BackendSink {
    pub async fn invitation_result(
        &self,
        request_id: String,
        results: Vec<CallInvitationResult>,
    ) -> Result<()> {
        let service = self
            .service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?;
        service.invitation_result(&self.ticket.identity(), request_id, results)
    }
    pub async fn receive_tracks(&self, tracks: Vec<CallTrack>) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .replace_receive_tracks(&self.ticket, false, tracks)
    }
    pub async fn receive_video_tracks(&self, tracks: Vec<CallTrack>) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .replace_receive_tracks(&self.ticket, true, tracks)
    }
    pub async fn track_audio(&self, header: MediaHeader, samples: &[i16]) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .received_track_audio(&self.ticket.identity(), header, samples)
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn video_frame(
        &self,
        track_id: u32,
        generation: u32,
        codec: CallVideoCodec,
        flags: u16,
        sequence: u64,
        timestamp_micros: u64,
        payload: &[u8],
    ) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .received_video_frame(
                &self.ticket.identity(),
                track_id,
                generation,
                codec,
                flags,
                sequence,
                timestamp_micros,
                payload,
            )
    }
    pub async fn set_video_wire_codec(&self, codec: CallVideoCodec) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .set_video_wire_codec(&self.ticket, codec)
    }
    pub fn negotiated_video_formats(
        &self,
    ) -> Result<(Option<CallVideoFormat>, Option<CallVideoFormat>)> {
        let service = self
            .service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?;
        let state = service.lock()?;
        let call = state
            .call
            .as_ref()
            .filter(|call| call.identity == self.ticket.identity())
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        Ok((call.video_send_format, call.video_receive_format))
    }
    pub async fn peer_keyframe_requested(&self) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .peer_keyframe_requested(&self.ticket.identity())
    }
    pub async fn participants(&self, participants: Vec<CallParticipant>) -> Result<()> {
        let service = self
            .service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?;
        let mut state = service.lock()?;
        if !service.ticket_current(&state, &self.ticket) {
            return Err(error(CallErrorCode::Stale));
        }
        let call = state
            .call
            .as_mut()
            .filter(|call| call.identity == self.ticket.identity())
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        if participants.len() > 128
            || participants
                .iter()
                .map(|p| &p.participant_id)
                .collect::<BTreeSet<_>>()
                .len()
                != participants.len()
        {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        if call.participants != participants {
            let revision = call
                .revision
                .checked_add(1)
                .ok_or_else(|| error(CallErrorCode::Capacity))?;
            let mut updates = participants
                .iter()
                .filter(|member| !call.participants.contains(member))
                .cloned()
                .collect::<Vec<_>>();
            for previous in &call.participants {
                if !participants
                    .iter()
                    .any(|member| member.participant_id == previous.participant_id)
                {
                    let mut left = previous.clone();
                    left.membership = CallMembership::Left;
                    left.status = None;
                    left.microphone_enabled = None;
                    left.camera_enabled = None;
                    updates.push(left);
                }
            }
            call.participants = participants;
            call.revision = revision;
            let call_id = call.identity.call_id().to_owned();
            let authority = call.authority.clone();
            let clients = state
                .clients
                .iter()
                .filter(|(_, peer)| peer.authority == authority)
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            for participant in updates {
                let event = CallEvent::ParticipantUpdated {
                    call_id: call_id.clone(),
                    revision,
                    participant,
                };
                for client in &clients {
                    if CallService::emit(&mut state, client, event.clone()).is_err() {
                        service.drop_client(&mut state, client);
                    }
                }
            }
            service.broadcast(&mut state);
        }
        Ok(())
    }
    /// Admission for delayed nonterminal work, including initial preparation.
    /// This reads broker state; do not call it inside a UDP submission gate.
    pub fn is_current(&self) -> bool {
        let Some(service) = self.service.upgrade() else {
            return false;
        };
        let Ok(s) = service.lock() else {
            return false;
        };
        service.ticket_current(&s, &self.ticket)
    }
    /// A successful owner end command fences nonterminal work before its
    /// backend task is polled. Match that accepted intent, not generic owner
    /// loss or uncertainty, so the joined actor can complete known cleanup.
    pub(crate) fn has_accepted_end(&self) -> bool {
        let Some(service) = self.service.upgrade() else {
            return false;
        };
        let Ok(s) = service.lock() else {
            return false;
        };
        s.call.as_ref().is_some_and(|call| {
            call.identity == self.ticket.identity()
                && &call.authority == self.ticket.authority()
                && call.state == CallState::Ending
                && !call.revoked
                && !call.cancellation_requested
                && s.ownership.pending_end(&call.authority, &call.identity)
                && service
                    .backend
                    .authority(&call.authority.account_id)
                    .as_ref()
                    == Some(&call.authority)
        })
    }
    /// A pre-media Answer can lose its original controller while Join is in
    /// flight. This identifies that narrow cleanup case; generic uncertainty
    /// or a stale ticket does not grant another remote operation.
    pub(crate) fn lost_incoming_answer_owner(&self) -> bool {
        let Some(service) = self.service.upgrade() else {
            return false;
        };
        let Ok(s) = service.lock() else {
            return false;
        };
        if self.ticket.operation() != Operation::Answer
            || !s.ownership.pending_ticket_matches(&self.ticket)
        {
            return false;
        }
        let Some(call) = s.call.as_ref().filter(|call| {
            call.identity == self.ticket.identity()
                && &call.authority == self.ticket.authority()
                && call.direction == CallDirection::Incoming
                && matches!(
                    call.state,
                    CallState::Connecting | CallState::Uncertain | CallState::Ending
                )
                && !call.revoked
                && !call.cancellation_requested
        }) else {
            return false;
        };
        let Some(owner) = call.owner.as_ref() else {
            return false;
        };
        let disconnected = match s.clients.get(owner) {
            Some(peer) => peer.authority == call.authority && peer.events.is_closed(),
            None => true,
        };
        disconnected
            && service
                .backend
                .authority(&call.authority.account_id)
                .as_ref()
                == Some(&call.authority)
    }
    /// Admission for the current owner's exact accepted terminal action.
    /// Owner-loss cleanup uses its separately verified native context instead.
    pub fn is_terminal_current(&self) -> bool {
        let Some(service) = self.service.upgrade() else {
            return false;
        };
        let Ok(s) = service.lock() else {
            return false;
        };
        if !matches!(
            self.ticket.operation(),
            Operation::Reject | Operation::Cancel | Operation::Hangup
        ) || !s.ownership.pending_ticket_matches(&self.ticket)
        {
            return false;
        }
        let Some(call) = s.call.as_ref().filter(|call| {
            call.identity == self.ticket.identity()
                && &call.authority == self.ticket.authority()
                && call.state == CallState::Ending
                && !call.revoked
                && !call.cancellation_requested
        }) else {
            return false;
        };
        let Some(owner) = call.owner.as_ref().and_then(|owner| s.clients.get(owner)) else {
            return false;
        };
        owner.control
            && !owner.events.is_closed()
            && owner.authority == call.authority
            && service
                .backend
                .authority(&call.authority.account_id)
                .as_ref()
                == Some(&call.authority)
    }
    pub async fn connected(&self) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .connected(&self.ticket)
    }
    /// Publish a verified peer control for this exact call/authority. Delivery
    /// has no effect on audio ownership or the caller's negotiated media context.
    pub async fn peer_microphone(&self, muted: bool) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .peer_control(&self.ticket, CallControl::Microphone { muted })
    }
    /// Publish a verified peer camera control for this exact direct call/authority.
    pub async fn peer_camera(&self, enabled: bool) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .peer_control(&self.ticket, CallControl::Camera { enabled })
    }
    /// Publish a verified peer signaling status code for this exact direct call/authority.
    pub async fn peer_status(&self, code: u32) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .peer_status(&self.ticket, CallParticipantStatus::from_code(code))
    }
    pub async fn uncertain(&self) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .uncertain(&self.ticket)
    }
    /// Publish autonomous teardown before late owner PCM reaches a stopped worker.
    pub async fn ending(&self) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .ending(&self.ticket)
    }
    pub async fn ended(&self) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .terminal(self.ticket.authority(), &self.ticket.identity())
    }
    pub async fn audio(&self, samples: &[i16]) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .received_audio(&self.ticket.identity(), samples)
    }
    pub async fn audio_at(&self, sample_offset: u64, samples: &[i16]) -> Result<()> {
        self.service
            .upgrade()
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .received_audio_at(&self.ticket.identity(), sample_offset, samples)
    }
}
struct Peer {
    conference_invitations: Vec<CallConferenceInvitation>,
    account: String,
    authority: AccountAuthority,
    principal: String,
    control: bool,
    incoming_ready: Option<CallReadyScope>,
    video: Option<CallVideoCapabilities>,
    events: mpsc::Sender<CallEvent>,
}
const MAX_CACHED_VIDEO_GOP_FRAMES: usize = 24;
const MAX_CACHED_VIDEO_GOP_BYTES: usize = 2 * 1024 * 1024;

struct CachedVideoGop {
    generation: u32,
    codec: CallVideoCodec,
    frames: Vec<Vec<u8>>,
    total_bytes: usize,
    contiguous: bool,
}

struct LiveCall {
    identity: CallIdentity,
    authority: AccountAuthority,
    peer: String,
    conference_invitees: Option<Vec<String>>,
    participants: Vec<CallParticipant>,
    call_type: CallType,
    direction: CallDirection,
    owner: Option<String>,
    token: Option<String>,
    state: CallState,
    revision: u32,
    send_generation: u32,
    receive_generation: u32,
    video_send_generation: u32,
    video_receive_generation: u32,
    receive_tracks: BTreeMap<u32, CallTrack>,
    track_generations: BTreeMap<u32, u32>,
    cached_video_gops: BTreeMap<u32, CachedVideoGop>,
    audio_lease: Arc<AtomicU32>,
    video_lease: Arc<AtomicU32>,
    camera_enabled: bool,
    video_watch: VideoWatch,
    video_wire_codec: CallVideoCodec,
    client_video: Option<CallVideoCapabilities>,
    video_send_format: Option<CallVideoFormat>,
    video_receive_format: Option<CallVideoFormat>,
    offer_until: Option<u64>,
    stop_requested: bool,
    revoked: bool,
    sequence: u64,
    sample_clock: u64,
    muted: bool,
    controls: Vec<CallParticipantControl>,
    last_peer_status: Option<CallParticipantStatus>,
    cancellation_requested: bool,
}
struct QueuedSyncedVideo {
    request: BackendVideoRequest,
    lead: Duration,
    epoch: u64,
}

struct MediaSyncState {
    clock: MediaSyncClock,
    audio: SyncedAudioQueue,
    video: VecDeque<QueuedSyncedVideo>,
    /// Set when single-GOP queue overflow or an epoch purge drops non-JPEG
    /// frames; subsequent non-keyframes are dropped across clock epoch changes
    /// until a fresh keyframe, `call.clear_video`, or camera toggle arrives.
    video_drop_until_keyframe: bool,
    video_notify: Arc<tokio::sync::Notify>,
}

struct MediaPeer {
    client: String,
    identity: CallIdentity,
    stream: MediaStream,
    output: wechat_calls::pcm_output::PcmOutput,
    video_started_generation: Option<u32>,
    sync: Option<MediaSyncState>,
    frames: Arc<MediaQueue>,
    last_enqueued_at: Option<Instant>,
}
impl Drop for MediaPeer {
    fn drop(&mut self) {
        if let Some(sync) = &self.sync {
            sync.video_notify.notify_one();
        }
        self.frames.close();
    }
}
#[derive(Default)]
struct State {
    ownership: Ownership,
    clients: BTreeMap<String, Peer>,
    call: Option<LiveCall>,
    media: BTreeMap<String, MediaPeer>,
    receipts: BTreeMap<(String, String), CommandReceipt>,
    fences: Vec<(CallIdentity, u32)>,
    expired_offers: BTreeMap<(String, String), u64>,
    recovered_unknown: BTreeSet<(String, String)>,
    incoming: super::notifications::Registry,
}
struct CommandReceipt {
    fingerprint: [u8; 32],
    identity: Option<CallIdentity>,
    claims_owner: bool,
    expires: u64,
}
#[derive(Default)]
struct Prepared {
    watch: Option<CallIdentity>,
    muted: Option<(CallIdentity, bool)>,
    camera: Option<(CallIdentity, bool, u32)>,
    invite: Option<BackendInviteRequest>,
    submit: Option<BackendRequest>,
    clear: Option<(CallIdentity, u32)>,
    clear_video: Option<(CallIdentity, u32)>,
    wake_incoming: bool,
}
pub struct CallService {
    state: Mutex<State>,
    control_serial: tokio::sync::Mutex<()>,
    backend: Arc<dyn CallBackend>,
    started: Instant,
    maintenance_started: AtomicBool,
    self_weak: OnceLock<Weak<CallService>>,
    shutdown_state: AtomicU8,
    shutdown_done: tokio::sync::Notify,
    incoming_preparations: mpsc::Sender<super::notifications::IncomingRequest>,
    incoming_cancellations: mpsc::Sender<ingress::IncomingCancel>,
    incoming_receiver: Mutex<Option<ingress::IncomingReceivers>>,
}
impl CallService {
    pub(crate) fn observe_conference(
        &self,
        note: Arc<super::notifications::IncomingNotification>,
        ttl: Duration,
    ) {
        self.backend.observe_conference(note, ttl);
        if let Ok(mut state) = self.lock() {
            self.broadcast(&mut state);
        }
    }
    /// Stop admission, then give the existing native actor one opportunity to
    /// finish its known call. This never reconstructs or resends an operation.
    pub async fn shutdown(&self) {
        if self
            .shutdown_state
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            loop {
                let notified = self.shutdown_done.notified();
                if self.shutdown_state.load(Ordering::Acquire) == 2 {
                    return;
                }
                notified.await;
            }
        }
        let active = if let Ok(mut s) = self.lock() {
            let active = s.call.as_mut().map(|call| {
                call.audio_lease.store(0, Ordering::Release);
                call.video_lease.store(0, Ordering::Release);
                call.state = CallState::Ending;
                call.revision = call.revision.saturating_add(1);
                call.stop_requested = true;
                (call.authority.clone(), call.identity.clone())
            });
            s.media.clear();
            self.broadcast(&mut s);
            if let Some(owner) = s.call.as_ref().and_then(|call| call.owner.clone()) {
                self.drop_client(&mut s, &owner);
            }
            active
        } else {
            None
        };
        if let Some((authority, identity)) = active {
            let confirmed = matches!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(30),
                    self.backend.stop(identity.clone())
                )
                .await,
                Ok(Ok(BackendOutcome::Ended))
            );
            if confirmed
                || self
                    .backend
                    .close_local(
                        identity.clone(),
                        wechat_store::CallLocalEndReason::ServerShutdown,
                    )
                    .await
                    .is_ok()
            {
                let _ = self.terminal(&authority, &identity);
            }
        }
        if let Ok(mut s) = self.lock() {
            let clients: Vec<_> = s.clients.keys().cloned().collect();
            for id in clients {
                self.drop_client(&mut s, &id);
            }
        }
        self.shutdown_state.store(2, Ordering::Release);
        self.shutdown_done.notify_waiters();
    }
    pub fn new(backend: Arc<dyn CallBackend>) -> Self {
        let (incoming_preparations, preparations) = mpsc::channel(1);
        let (incoming_cancellations, cancellations) = mpsc::channel(8);
        Self {
            state: Mutex::new(State::default()),
            control_serial: tokio::sync::Mutex::new(()),
            backend,
            started: Instant::now(),
            maintenance_started: AtomicBool::new(false),
            self_weak: OnceLock::new(),
            shutdown_state: AtomicU8::new(0),
            shutdown_done: tokio::sync::Notify::new(),
            incoming_preparations,
            incoming_cancellations,
            incoming_receiver: Mutex::new(Some(ingress::IncomingReceivers {
                preparations,
                cancellations,
            })),
        }
    }
    /// Install an unresolved operational journal record before serving clients.
    /// No owner, direction, room context or terminal result is fabricated. The
    /// account barrier remains until a separately verified recovery resolves it.
    pub fn recover_unknown(&self, account_id: &str, public_call_id: &str) -> Result<()> {
        if [account_id, public_call_id].into_iter().any(|value| {
            value.is_empty() || value.len() > 200 || value.chars().any(char::is_control)
        }) {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        let mut s = self.lock()?;
        if s.call.is_some() {
            return Err(error(CallErrorCode::Busy));
        }
        let key = (account_id.to_owned(), public_call_id.to_owned());
        if s.recovered_unknown.contains(&key) {
            return Ok(());
        }
        if s.recovered_unknown.len() >= 256 {
            return Err(error(CallErrorCode::Capacity));
        }
        s.recovered_unknown.insert(key);
        self.broadcast(&mut s);
        Ok(())
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        self.state.lock().map_err(|_| error(CallErrorCode::Closed))
    }
    fn now(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
    fn start_maintenance(self: &Arc<Self>) {
        let _ = self.self_weak.set(Arc::downgrade(self));
        if self.maintenance_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                let Some(service) = weak.upgrade() else {
                    break;
                };
                service.maintenance().await;
                service.wake_incoming();
                let active = service
                    .lock()
                    .map(|s| {
                        let active = !s.clients.is_empty() || s.call.is_some();
                        if !active {
                            service.maintenance_started.store(false, Ordering::Release);
                        }
                        active
                    })
                    .unwrap_or(false);
                if !active {
                    break;
                }
                // Do not retain a strong service reference across the next sleep.
                drop(service);
            }
        });
    }
    fn drop_client(&self, s: &mut State, id: &str) {
        if s.clients.remove(id).is_none() {
            return;
        }
        s.ownership.disconnect(id, self.now());
        s.media.retain(|_, m| m.client != id);
        if let Some(c) = s.call.as_mut().filter(|c| c.owner.as_deref() == Some(id)) {
            c.audio_lease.store(0, Ordering::Release);
            c.video_lease.store(0, Ordering::Release);
            if let Some(generation) = c.send_generation.checked_add(1) {
                c.send_generation = generation;
                s.fences.push((c.identity.clone(), generation));
            }
        }
    }
    async fn maintenance(&self) {
        let (jobs, fences) = match self.lock() {
            Ok(mut s) => {
                let now = self.now();
                s.receipts.retain(|_, receipt| now < receipt.expires);
                s.expired_offers.retain(|_, expires| now < *expires);
                let mut changed = false;
                changed |= self.prune_incoming(&mut s);
                let closed: Vec<_> = s
                    .clients
                    .iter()
                    .filter(|(_, p)| p.events.is_closed())
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in closed {
                    self.drop_client(&mut s, &id);
                    changed = true;
                }
                let stale: Vec<_> = s
                    .clients
                    .iter()
                    .filter(|(_, p)| {
                        self.backend.authority(&p.account).as_ref() != Some(&p.authority)
                            && p.authority.generation != "unavailable"
                    })
                    .map(|(id, p)| (id.clone(), p.authority.clone()))
                    .collect();
                for (id, authority) in stale {
                    if let Some(peer) = s.clients.get(&id) {
                        let _ = peer.events.try_send(CallEvent::Error {
                            code: CallErrorCode::Stale,
                        });
                    }
                    s.ownership.invalidate(&authority);
                    self.drop_client(&mut s, &id);
                    changed = true;
                }
                let expired_offer = s.call.as_ref().is_some_and(|c| {
                    c.owner.is_none() && c.offer_until.is_some_and(|until| now >= until)
                });
                let expired_owner = s.ownership.expire(now).map(|(_, identity)| identity);
                if expired_offer {
                    if let Some(c) = &s.call {
                        c.audio_lease.store(0, Ordering::Release);
                        c.video_lease.store(0, Ordering::Release);
                        let key = (
                            c.authority.account_id.clone(),
                            c.identity.call_id().to_owned(),
                        );
                        if s.expired_offers.len() >= 256 {
                            if let Some(old) = s
                                .expired_offers
                                .iter()
                                .min_by_key(|(_, expires)| **expires)
                                .map(|(key, _)| key.clone())
                            {
                                s.expired_offers.remove(&old);
                            }
                        }
                        s.expired_offers.insert(key, now.saturating_add(300_000));
                    }
                    s.call = None;
                    s.media.clear();
                    changed = true;
                }
                let mut jobs = Vec::new();
                let mut stop_media = false;
                if let Some(c) = s.call.as_mut() {
                    let stale = self.backend.authority(&c.authority.account_id).as_ref()
                        != Some(&c.authority);
                    if (stale && !c.revoked) || expired_owner.as_ref() == Some(&c.identity) {
                        c.revoked |= stale;
                        c.audio_lease.store(0, Ordering::Release);
                        c.video_lease.store(0, Ordering::Release);
                        c.state = CallState::Uncertain;
                        c.revision = c.revision.saturating_add(1);
                        stop_media = true;
                        changed = true;
                    }
                    if c.state == CallState::Uncertain && !c.stop_requested {
                        c.stop_requested = true;
                        let reason = if expired_owner.as_ref() == Some(&c.identity) {
                            wechat_store::CallLocalEndReason::ControllerDisconnected
                        } else {
                            wechat_store::CallLocalEndReason::BackendStopped
                        };
                        jobs.push((c.authority.clone(), c.identity.clone(), reason));
                    }
                }
                if stop_media {
                    s.media.clear();
                }
                if changed {
                    self.broadcast(&mut s);
                }
                let fences = std::mem::take(&mut s.fences);
                (jobs, fences)
            }
            Err(_) => return,
        };
        for (identity, generation) in fences {
            if !matches!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    self.backend.clear_audio(identity.clone(), generation)
                )
                .await,
                Ok(Ok(()))
            ) {
                self.mark_uncertain(&identity);
            }
        }
        for (authority, identity, reason) in jobs {
            if let Some(service) = self.self_weak.get().and_then(Weak::upgrade) {
                tokio::spawn(async move {
                    service.finish_stop(authority, identity, reason).await;
                });
            } else {
                self.retry_stop(&identity);
            }
        }
    }
    fn retry_stop(&self, identity: &CallIdentity) {
        if let Ok(mut s) = self.lock() {
            if let Some(c) = s.call.as_mut().filter(|c| &c.identity == identity) {
                c.stop_requested = false;
            }
        }
    }
    async fn finish_stop(
        &self,
        authority: AccountAuthority,
        identity: CallIdentity,
        reason: wechat_store::CallLocalEndReason,
    ) {
        // Waiting for an in-flight host reply must not block WebSocket close,
        // observer reads or the actor that will deliver that same reply.
        match tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.backend.stop(identity.clone()),
        )
        .await
        {
            Ok(Ok(BackendOutcome::Ended)) => {
                let _ = self.terminal(&authority, &identity);
            }
            Ok(_) => {
                if self
                    .backend
                    .close_local(identity.clone(), reason)
                    .await
                    .is_ok()
                {
                    let _ = self.terminal(&authority, &identity);
                } else {
                    self.retry_stop(&identity);
                }
            }
            Err(_) => {
                // This waits again for the same stopping worker. It never
                // prepares or retries a remote operation.
                self.retry_stop(&identity);
            }
        }
    }
    fn mark_uncertain(&self, identity: &CallIdentity) {
        if let Ok(mut s) = self.lock() {
            let authority = match s.call.as_ref().filter(|c| &c.identity == identity) {
                Some(c) => c.authority.clone(),
                None => return,
            };
            let _ = s.ownership.uncertain(&authority, identity);
            if let Some(c) = s.call.as_mut() {
                c.state = CallState::Uncertain;
                c.revision = c.revision.saturating_add(1);
                c.audio_lease.store(0, Ordering::Release);
                c.video_lease.store(0, Ordering::Release);
            }
            s.media.clear();
            self.broadcast(&mut s);
        }
    }
    fn uncertain(&self, ticket: &Ticket) -> Result<()> {
        {
            let s = self.lock()?;
            if !s.call.as_ref().is_some_and(|c| {
                c.identity == ticket.identity() && &c.authority == ticket.authority()
            }) {
                return Err(error(CallErrorCode::Stale));
            }
        }
        self.mark_uncertain(&ticket.identity());
        Ok(())
    }
    fn authority(&self, account: &str) -> AccountAuthority {
        self.backend
            .authority(account)
            .unwrap_or_else(|| AccountAuthority {
                account_id: account.into(),
                generation: "unavailable".into(),
            })
    }
    fn format() -> CallAudioFormat {
        CallAudioFormat::default()
    }
    fn media_format() -> AudioFormat {
        AudioFormat::new(16000, 1, 20).expect("fixed supported format")
    }
    fn to_codec(codec: CallVideoCodec) -> wechat_calls::video_codec::VideoCodec {
        match codec {
            CallVideoCodec::H265 => wechat_calls::video_codec::VideoCodec::H265,
            CallVideoCodec::H264 => wechat_calls::video_codec::VideoCodec::H264,
            CallVideoCodec::Jpeg => wechat_calls::video_codec::VideoCodec::Jpeg,
        }
    }
    fn from_codec(codec: wechat_calls::video_codec::VideoCodec) -> CallVideoCodec {
        match codec {
            wechat_calls::video_codec::VideoCodec::H265 => CallVideoCodec::H265,
            wechat_calls::video_codec::VideoCodec::H264 => CallVideoCodec::H264,
            wechat_calls::video_codec::VideoCodec::Jpeg => CallVideoCodec::Jpeg,
        }
    }
    fn host_video_capabilities(capabilities: CallCapabilities) -> Option<CallVideoCapabilities> {
        if !capabilities.direct_video && !capabilities.conference_video {
            return None;
        }
        let host = wechat_calls::video_codec::probe_video_capabilities();
        Some(CallVideoCapabilities {
            send_codecs: host
                .supported_send_codecs()
                .into_iter()
                .map(Self::from_codec)
                .collect(),
            receive_codecs: host
                .supported_receive_codecs()
                .into_iter()
                .map(Self::from_codec)
                .collect(),
            max_width: Some(640),
            max_height: Some(480),
            max_fps: Some(15),
        })
    }
    fn validate_video_capabilities(video: &CallVideoCapabilities) -> Result<()> {
        if video.send_codecs.len() > 8 || video.receive_codecs.len() > 8 {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        for list in [&video.send_codecs, &video.receive_codecs] {
            for (index, codec) in list.iter().enumerate() {
                if list[..index].contains(codec) {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
            }
        }
        if video.max_width.is_some_and(|w| !(64..=1920).contains(&w))
            || video.max_height.is_some_and(|h| !(64..=1080).contains(&h))
            || video.max_fps.is_some_and(|fps| !(1..=60).contains(&fps))
        {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        Ok(())
    }
    fn negotiate_video_format(
        wire: CallVideoCodec,
        client_video: Option<&CallVideoCapabilities>,
        is_send: bool,
    ) -> Option<CallVideoFormat> {
        let video = client_video?;
        let codecs = if is_send {
            &video.send_codecs
        } else {
            &video.receive_codecs
        };
        if codecs.is_empty() {
            return None;
        }
        let host = wechat_calls::video_codec::probe_video_capabilities();
        let wanted: Vec<_> = codecs.iter().copied().map(Self::to_codec).collect();
        let (selected, passthrough) = wechat_calls::video_codec::negotiate_video_codec(
            Self::to_codec(wire),
            &wanted,
            &host,
            is_send,
        )?;
        let codec = Self::from_codec(selected);
        let max_width = video.max_width.unwrap_or(640).clamp(64, 640);
        let max_height = video.max_height.unwrap_or(480).clamp(64, 480);
        let max_fps = video.max_fps.unwrap_or(15).clamp(1, 15);
        Some(CallVideoFormat {
            codec,
            mode: if passthrough {
                CallVideoMode::Passthrough
            } else {
                CallVideoMode::Transcoded
            },
            max_width,
            max_height,
            max_fps,
            bitrate_kbps: (!passthrough && codec != CallVideoCodec::Jpeg).then_some(500),
        })
    }
    fn snapshot(&self, s: &State, account: &str, client: Option<&str>) -> CallSnapshot {
        self.snapshot_inner(s, account, client, true)
    }
    fn snapshot_inner(
        &self,
        s: &State,
        account: &str,
        client: Option<&str>,
        include_video_caps: bool,
    ) -> CallSnapshot {
        let capabilities = self.backend.capabilities(account);
        let mut snap = CallSnapshot {
            conference_invitations: self
                .backend
                .conference_invitations(&self.authority(account)),
            capabilities,
            availability: CallsAvailability {
                busy: s.call.is_some() || !s.recovered_unknown.is_empty(),
                owned_by_this_client: false,
            },
            current_pending_offer: self.pending_incoming(s, account),
            video_capabilities: include_video_caps
                .then(|| Self::host_video_capabilities(capabilities))
                .flatten(),
            ..CallSnapshot::default()
        };
        if let Some(call) = s
            .call
            .as_ref()
            .filter(|c| c.authority.account_id == account)
        {
            let owner = client.is_some_and(|id| call.owner.as_deref() == Some(id));
            snap.availability.owned_by_this_client = owner;
            if call.direction == CallDirection::Incoming
                && call.state == CallState::Offered
                && call.owner.is_none()
            {
                snap.current_offer = Some(Self::offer_view(call));
            }
            if call.owner.is_some()
                || (call.direction == CallDirection::Incoming
                    && call.owner.is_none()
                    && call.state == CallState::Ended)
            {
                snap.current_call = Some(Self::call_view(call, owner));
            }
        }
        snap
    }
    fn offer_view(c: &LiveCall) -> CallOffer {
        CallOffer {
            call_id: c.identity.call_id().into(),
            revision: c.revision,
            kind: CallKind::Direct,
            call_type: c.call_type,
            caller_id: c.peer.clone(),
        }
    }
    fn call_view(c: &LiveCall, owned: bool) -> CallView {
        CallView {
            call_id: c.identity.call_id().into(),
            revision: c.revision,
            kind: if c.peer.ends_with("@chatroom") {
                CallKind::Conference
            } else {
                CallKind::Direct
            },
            call_type: c.call_type,
            direction: c.direction,
            state: c.state,
            owned_by_this_client: owned,
            group_id: c.peer.ends_with("@chatroom").then(|| c.peer.clone()),
            participants: c.participants.clone(),
            controls: c.controls.clone(),
        }
    }
    pub async fn current(&self, account: &str, _principal: &str) -> Result<CallSnapshot> {
        self.maintenance().await;
        let s = self.lock()?;
        Ok(self.snapshot(&s, account, None))
    }
    pub async fn connect(
        self: &Arc<Self>,
        account: &str,
        principal: &str,
        can_control: bool,
    ) -> Result<ControlConnection> {
        self.connect_with_protocol(account, principal, can_control, CALL_PROTOCOL_VERSION)
            .await
    }
    /// Open a control connection announcing the negotiated call protocol version.
    pub async fn connect_with_protocol(
        self: &Arc<Self>,
        account: &str,
        principal: &str,
        can_control: bool,
        protocol_version: u32,
    ) -> Result<ControlConnection> {
        if self.shutdown_state.load(Ordering::Acquire) != 0 {
            return Err(error(CallErrorCode::Closed));
        }
        self.maintenance().await;
        let authority = self.authority(account);
        let client_id = uuid::Uuid::new_v4().to_string();
        let (tx, events) = mpsc::channel(32);
        let mut s = self.lock()?;
        s.ownership
            .connect(&client_id, authority.clone(), principal)?;
        let snap = self.snapshot(&s, account, Some(&client_id));
        let conference_invitations = snap.conference_invitations.clone();
        tx.try_send(CallEvent::Hello {
            conference_invitations: snap.conference_invitations,
            protocol_version,
            client_id: client_id.clone(),
            capabilities: snap.capabilities,
            availability: snap.availability,
            current_offer: snap.current_offer,
            current_pending_offer: snap.current_pending_offer,
            current_call: snap.current_call,
            audio_format: snap.audio_format,
            video_capabilities: snap.video_capabilities,
        })
        .map_err(|_| error(CallErrorCode::Closed))?;
        if !s.recovered_unknown.is_empty() {
            tx.try_send(CallEvent::Error {
                code: CallErrorCode::OutcomeUnknown,
            })
            .map_err(|_| error(CallErrorCode::Closed))?;
        }
        s.clients.insert(
            client_id.clone(),
            Peer {
                conference_invitations,
                account: account.into(),
                authority,
                principal: principal.into(),
                control: can_control,
                incoming_ready: None,
                video: None,
                events: tx,
            },
        );
        self.start_maintenance();
        Ok(ControlConnection { client_id, events })
    }
    fn emit(s: &mut State, client: &str, event: CallEvent) -> Result<()> {
        s.clients
            .get(client)
            .ok_or_else(|| error(CallErrorCode::Closed))?
            .events
            .try_send(event)
            .map_err(|_| error(CallErrorCode::Capacity))
    }
    fn broadcast(&self, s: &mut State) {
        let mut failed = Vec::new();
        let mut invitations = Vec::new();
        for (id, peer) in &s.clients {
            let snap = self.snapshot_inner(s, &peer.account, Some(id), false);
            let mut events = vec![CallEvent::Availability {
                availability: snap.availability,
            }];
            if peer.conference_invitations != snap.conference_invitations {
                events.push(CallEvent::ConferenceInvitations {
                    invitations: snap.conference_invitations.clone(),
                });
                invitations.push((id.clone(), snap.conference_invitations));
            }
            if let Some(offer) = snap.current_offer {
                events.push(CallEvent::Offered { offer });
            }
            events.push(CallEvent::Pending {
                offer: snap.current_pending_offer,
            });
            if let Some(call) = snap.current_call {
                events.push(CallEvent::State { call });
            }
            if events.into_iter().any(|e| peer.events.try_send(e).is_err()) {
                failed.push(id.clone());
            }
        }
        for (id, invitations) in invitations {
            if let Some(peer) = s.clients.get_mut(&id) {
                peer.conference_invitations = invitations;
            }
        }
        for id in failed {
            self.drop_client(s, &id);
        }
    }
    /// Trusted account actors only; incoming offers never auto-answer.
    pub async fn offer(
        self: &Arc<Self>,
        authority: AccountAuthority,
        call_id: String,
        caller: String,
        ttl: std::time::Duration,
    ) -> Result<CallIdentity> {
        self.offer_with_type(authority, call_id, caller, CallType::Voice, ttl)
            .await
    }

    /// Trusted account actors only; incoming voice or video offers never auto-answer.
    pub async fn offer_with_type(
        self: &Arc<Self>,
        authority: AccountAuthority,
        call_id: String,
        caller: String,
        call_type: CallType,
        ttl: std::time::Duration,
    ) -> Result<CallIdentity> {
        if self.shutdown_state.load(Ordering::Acquire) != 0 {
            return Err(error(CallErrorCode::Closed));
        }
        self.maintenance().await;
        if self.backend.authority(&authority.account_id).as_ref() != Some(&authority) {
            return Err(error(CallErrorCode::Stale));
        }
        let mut s = self.lock()?;
        if !s.recovered_unknown.is_empty() {
            return Err(error(CallErrorCode::Busy));
        }
        let now = self.now();
        let identity = s.ownership.offer(
            authority.clone(),
            &call_id,
            now.saturating_add(
                ttl.as_millis()
                    .try_into()
                    .map_err(|_| error(CallErrorCode::Capacity))?,
            ),
            now,
        )?;
        s.expired_offers
            .remove(&(authority.account_id.clone(), call_id.clone()));
        s.call = Some(LiveCall {
            identity: identity.clone(),
            authority,
            peer: caller,
            conference_invitees: None,
            call_type,
            direction: CallDirection::Incoming,
            owner: None,
            token: None,
            state: CallState::Offered,
            participants: vec![],
            controls: vec![],
            last_peer_status: None,
            revision: 1,
            send_generation: 1,
            receive_generation: 1,
            video_send_generation: 1,
            video_receive_generation: 1,
            receive_tracks: BTreeMap::new(),
            track_generations: BTreeMap::new(),
            cached_video_gops: BTreeMap::new(),
            audio_lease: Arc::new(AtomicU32::new(1)),
            video_lease: Arc::new(AtomicU32::new(1)),
            camera_enabled: false,
            video_watch: VideoWatch::default(),
            video_wire_codec: CallVideoCodec::H265,
            client_video: None,
            video_send_format: None,
            video_receive_format: None,
            offer_until: Some(
                now.saturating_add(
                    ttl.as_millis()
                        .try_into()
                        .map_err(|_| error(CallErrorCode::Capacity))?,
                ),
            ),
            stop_requested: false,
            revoked: false,
            sequence: 0,
            sample_clock: 0,
            muted: false,
            cancellation_requested: false,
        });
        self.broadcast(&mut s);
        self.start_maintenance();
        Ok(identity)
    }
    fn valid_peer(&self, s: &State, id: &str) -> Result<()> {
        let p = s
            .clients
            .get(id)
            .ok_or_else(|| error(CallErrorCode::Closed))?;
        if p.events.is_closed() {
            return Err(error(CallErrorCode::Closed));
        }
        if self.authority(&p.account) != p.authority {
            return Err(error(CallErrorCode::Stale));
        }
        Ok(())
    }
    fn owner(s: &State, client: &str, call_id: &str) -> Result<()> {
        let c = s.call.as_ref().ok_or_else(|| error(CallErrorCode::Stale))?;
        if c.identity.call_id() != call_id || c.owner.as_deref() != Some(client) {
            return Err(error(CallErrorCode::NotOwner));
        }
        Ok(())
    }
    // Presentation revisions also include roster/microphone changes. Translate
    // under the same lock into the broker's separate command revision.
    fn action_revision(
        s: &State,
        client: &str,
        call_id: &str,
        expected: u32,
        exact: bool,
    ) -> Result<u64> {
        let call = s
            .call
            .as_ref()
            .filter(|call| call.identity.call_id() == call_id)
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        if expected == 0 || expected > call.revision || (exact && expected != call.revision) {
            return Err(error(CallErrorCode::Stale));
        }
        s.ownership
            .snapshot(client)?
            .current
            .filter(|view| view.call_id == call_id)
            .map(|view| view.revision)
            .ok_or_else(|| error(CallErrorCode::Stale))
    }

    /// Keep an acknowledged actor available for its already accepted Reject.
    /// This permits waiting for delivery, never another poll or mutation.
    pub(crate) fn pending_incoming_reject(
        &self,
        authority: &AccountAuthority,
        identity: &CallIdentity,
    ) -> bool {
        let Ok(s) = self.lock() else {
            return false;
        };
        let Some(call) = s.call.as_ref().filter(|call| {
            &call.identity == identity
                && &call.authority == authority
                && call.direction == CallDirection::Incoming
                && call.state == CallState::Ending
                && !call.revoked
                && !call.cancellation_requested
        }) else {
            return false;
        };
        s.ownership.pending_terminal_operation(authority, identity) == Some(Operation::Reject)
            && call
                .owner
                .as_ref()
                .and_then(|owner| s.clients.get(owner))
                .is_some_and(|owner| {
                    owner.control && !owner.events.is_closed() && &owner.authority == authority
                })
            && self.backend.authority(&authority.account_id).as_ref() == Some(authority)
    }
    fn ticket_current(&self, s: &State, ticket: &Ticket) -> bool {
        let Some(call) = s.call.as_ref().filter(|call| {
            call.identity == ticket.identity()
                && &call.authority == ticket.authority()
                && !call.revoked
                && !call.cancellation_requested
                && matches!(
                    call.state,
                    CallState::Dialing
                        | CallState::Ringing
                        | CallState::Connecting
                        | CallState::Connected
                )
        }) else {
            return false;
        };
        let Some(owner) = call.owner.as_ref().and_then(|owner| s.clients.get(owner)) else {
            return false;
        };
        owner.control
            && !owner.events.is_closed()
            && owner.authority == call.authority
            && self.backend.authority(&call.authority.account_id).as_ref() == Some(&call.authority)
    }
    fn cancel_pending_start(
        &self,
        s: &mut State,
        client: &str,
        id: &str,
        revision: u32,
        operation: Operation,
    ) -> Result<bool> {
        let Some(call) = s.call.as_ref().filter(|call| call.identity.call_id() == id) else {
            return Ok(false);
        };
        let pending = s.ownership.pending_start(&call.authority, &call.identity);
        if !matches!(
            (operation, pending),
            (Operation::Cancel, Some(Operation::Dial))
                | (Operation::Hangup, Some(Operation::Answer))
        ) {
            return Ok(false);
        }
        Self::owner(s, client, id)?;
        let call = s.call.as_mut().expect("pending start");
        if call.revision != revision {
            return Err(error(CallErrorCode::Stale));
        }
        if !call.cancellation_requested {
            call.cancellation_requested = true;
            call.state = CallState::Ending;
            call.revision = call
                .revision
                .checked_add(1)
                .ok_or_else(|| error(CallErrorCode::Capacity))?;
            call.audio_lease.store(0, Ordering::Release);
            call.video_lease.store(0, Ordering::Release);
        }
        // Keep the original pending ticket and its possible remote result.
        // The actor must prove no mutation or perform accepted-context cleanup.
        Ok(true)
    }
    fn interrupt_audio(
        &self,
        s: &mut State,
        client: &str,
        call_id: &str,
    ) -> Result<(CallIdentity, u32)> {
        let call = s.call.as_mut().expect("owner call");
        let generation = call
            .send_generation
            .checked_add(1)
            .ok_or_else(|| error(CallErrorCode::Capacity))?;
        call.send_generation = generation;
        call.audio_lease.store(generation, Ordering::Release);
        let identity = call.identity.clone();
        for media in s
            .media
            .values_mut()
            .filter(|media| media.identity == identity)
        {
            media
                .stream
                .advance_generation(generation)
                .map_err(|_| error(CallErrorCode::Stale))?;
            if let Some(sync) = media.sync.as_mut() {
                sync.audio.clear(generation);
                sync.clock.on_audio_cleared();
                sync.video_notify.notify_one();
            }
        }
        let event = CallEvent::TrackUpdated {
            call_id: call_id.into(),
            track: CallTrack::Audio {
                id: AUDIO_SEND_TRACK_ID,
                generation,
                direction: CallTrackDirection::Send,
                format: Self::format(),
                participant_id: None,
            },
        };
        if Self::emit(s, client, event).is_err() {
            self.drop_client(s, client);
        }
        Ok((identity, generation))
    }
    fn interrupt_video(
        &self,
        s: &mut State,
        client: &str,
        call_id: &str,
        enabled: bool,
    ) -> Result<(CallIdentity, u32)> {
        let call = s.call.as_mut().expect("owner call");
        let generation = call
            .video_send_generation
            .checked_add(1)
            .ok_or_else(|| error(CallErrorCode::Capacity))?;
        call.video_send_generation = generation;
        call.video_lease.store(generation, Ordering::Release);
        call.camera_enabled = enabled;
        let identity = call.identity.clone();
        let format = call.video_send_format;
        for media in s
            .media
            .values_mut()
            .filter(|media| media.identity == identity)
        {
            media.video_started_generation = None;
            if let Some(sync) = media.sync.as_mut() {
                sync.video.clear();
                sync.video_drop_until_keyframe = false;
                sync.clock.on_video_cleared();
                sync.video_notify.notify_one();
            }
        }
        if let Some(format) = format {
            let event = CallEvent::TrackUpdated {
                call_id: call_id.into(),
                track: CallTrack::Video {
                    id: VIDEO_SEND_TRACK_ID,
                    generation,
                    direction: CallTrackDirection::Send,
                    format,
                    participant_id: None,
                    active: enabled,
                },
            };
            for media in s.media.values().filter(|media| media.identity == identity) {
                let _ = media.frames.control(event.clone());
            }
            if Self::emit(s, client, event).is_err() {
                self.drop_client(s, client);
            }
        }
        Ok((identity, generation))
    }
    #[expect(clippy::too_many_lines)]
    pub async fn command(self: &Arc<Self>, client: &str, command: CallCommand) -> Result<()> {
        if self.shutdown_state.load(Ordering::Acquire) != 0 {
            return Err(error(CallErrorCode::Closed));
        }
        let request_id = command.request_id().to_owned();
        if request_id.is_empty()
            || request_id.len() > 200
            || request_id.chars().any(char::is_control)
        {
            return Err(error(CallErrorCode::InvalidRequest));
        }
        self.maintenance().await;
        let result = self.prepare(client, command);
        let dispatch = match result {
            Ok(value) => value,
            Err(e) => {
                let mut s = self.lock()?;
                Self::emit(
                    &mut s,
                    client,
                    CallEvent::CommandResult {
                        request_id,
                        status: CallCommandStatus::Error,
                        call_id: None,
                        owner_token: None,
                        code: Some(e.0),
                    },
                )?;
                return Ok(());
            }
        };
        if dispatch.wake_incoming {
            self.wake_incoming();
        }
        if let Some(request) = dispatch.submit {
            let service = self.clone();
            let backend = self.backend.clone();
            let sink = BackendSink {
                service: Arc::downgrade(self),
                ticket: request.ticket.clone(),
            };
            tokio::spawn(async move {
                let ticket = request.ticket.clone();
                let outcome = backend
                    .submit(request, sink)
                    .await
                    .unwrap_or(BackendOutcome::Uncertain);
                let _ = service.outcome(&ticket, outcome);
            });
        }
        if let Some(request) = dispatch.invite {
            let service = self.clone();
            let backend = self.backend.clone();
            tokio::spawn(async move {
                let identity = request.identity.clone();
                let request_id = request.request_id.clone();
                let contacts = request.contacts.clone();
                match backend.invite(request).await {
                    Ok(results) => {
                        let _ = service.invitation_result(&identity, request_id, results);
                    }
                    Err(error) => {
                        let unknown = matches!(error.0, CallErrorCode::OutcomeUnknown);
                        let results = contacts
                            .into_iter()
                            .map(|contact_id| CallInvitationResult {
                                contact_id,
                                status: if unknown {
                                    CallInvitationStatus::Uncertain
                                } else {
                                    CallInvitationStatus::Rejected
                                },
                                service_code: None,
                                verification_required: false,
                            })
                            .collect();
                        let _ = service.invitation_result(&identity, request_id, results);
                        if unknown {
                            service.mark_uncertain(&identity);
                        }
                    }
                }
            });
        }
        if let Some((identity, generation)) = dispatch.clear {
            if !matches!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    self.backend.clear_audio(identity.clone(), generation)
                )
                .await,
                Ok(Ok(()))
            ) {
                self.mark_uncertain(&identity);
                return Err(error(CallErrorCode::OutcomeUnknown));
            }
        }
        if let Some((identity, generation)) = dispatch.clear_video {
            if !matches!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    self.backend.clear_video(identity.clone(), generation)
                )
                .await,
                Ok(Ok(()))
            ) {
                self.mark_uncertain(&identity);
                return Err(error(CallErrorCode::OutcomeUnknown));
            }
        }
        if let Some((identity, _muted)) = dispatch.muted {
            let service = self.clone();
            let backend = self.backend.clone();
            tokio::spawn(async move {
                let _serial = service.control_serial.lock().await;
                let latest = service.lock().ok().and_then(|s| {
                    s.call
                        .as_ref()
                        .filter(|call| call.identity == identity)
                        .map(|call| call.muted)
                });
                let Some(muted) = latest else { return };
                if let Err(failure) = backend.set_muted(identity.clone(), muted).await {
                    if matches!(failure.0, CallErrorCode::OutcomeUnknown) {
                        service.mark_uncertain(&identity);
                    }
                }
            });
        }
        if let Some((identity, _enabled, generation)) = dispatch.camera {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                self.backend.clear_video(identity.clone(), generation),
            )
            .await;
            let service = self.clone();
            let backend = self.backend.clone();
            tokio::spawn(async move {
                let _serial = service.control_serial.lock().await;
                let latest = service.lock().ok().and_then(|s| {
                    s.call
                        .as_ref()
                        .filter(|call| call.identity == identity)
                        .map(|call| call.camera_enabled)
                });
                let Some(enabled) = latest else { return };
                if let Err(failure) = backend.set_camera(identity.clone(), enabled).await {
                    if matches!(failure.0, CallErrorCode::OutcomeUnknown) {
                        service.mark_uncertain(&identity);
                    }
                }
            });
        }
        if let Some(identity) = dispatch.watch {
            let service = self.clone();
            let backend = self.backend.clone();
            tokio::spawn(async move {
                let _serial = service.control_serial.lock().await;
                let latest = service.lock().ok().and_then(|s| {
                    s.call
                        .as_ref()
                        .filter(|call| call.identity == identity)
                        .map(|call| call.video_watch.clone())
                });
                let Some(watch) = latest else { return };
                // Watching changes no call state, so a failure leaves the call as it was.
                let _ = backend.set_video_watch(identity, watch).await;
            });
        }
        Ok(())
    }
    #[expect(clippy::too_many_lines)]
    fn prepare(&self, client: &str, command: CallCommand) -> Result<Prepared> {
        let request_id = command.request_id().to_owned();
        let mut s = self.lock()?;
        self.valid_peer(&s, client)?;
        if !s.clients.get(client).is_some_and(|p| p.control) {
            return Err(error(CallErrorCode::Forbidden));
        }
        use sha2::{Digest, Sha256};
        let fingerprint: [u8; 32] = Sha256::digest(
            serde_json::to_vec(&command).map_err(|_| error(CallErrorCode::InvalidRequest))?,
        )
        .into();
        let key = (client.to_owned(), request_id.clone());
        let now = self.now();
        s.receipts.retain(|_, r| now < r.expires);
        if let Some(prior) = s.receipts.get(&key) {
            if prior.fingerprint != fingerprint {
                return Err(error(CallErrorCode::InvalidRequest));
            }
            let owner_token = if prior.claims_owner {
                s.call
                    .as_ref()
                    .filter(|c| {
                        Some(&c.identity) == prior.identity.as_ref()
                            && c.owner.as_deref() == Some(client)
                            && !c.revoked
                    })
                    .and_then(|c| c.token.clone())
            } else {
                None
            };
            let event = CallEvent::CommandResult {
                request_id,
                status: CallCommandStatus::Replayed,
                call_id: prior
                    .identity
                    .as_ref()
                    .map(|identity| identity.call_id().to_owned()),
                owner_token,
                code: None,
            };
            if Self::emit(&mut s, client, event).is_err() {
                self.drop_client(&mut s, client);
            }
            return Ok(Prepared::default());
        }
        if s.receipts.len() >= 256 {
            return Err(error(CallErrorCode::Capacity));
        }
        let mut conference_invitation = None;
        let (command, joining) = match command {
            CallCommand::Join {
                request_id,
                invitation_id,
                invitation_revision,
                camera_enabled,
                muted,
            } => {
                let peer = &s.clients[client];
                let invitation = self
                    .backend
                    .conference_invitations(&peer.authority)
                    .into_iter()
                    .find(|entry| {
                        entry.invitation_id == invitation_id
                            && entry.revision == invitation_revision
                    })
                    .ok_or_else(|| error(CallErrorCode::OfferExpired))?;
                let group_id = invitation.group_id.clone();
                let call_type = if camera_enabled == Some(true)
                    || (peer.video.is_some()
                        && self.backend.capabilities(&peer.account).conference_video)
                {
                    CallType::Video
                } else {
                    CallType::Voice
                };
                conference_invitation = Some(invitation);
                (
                    CallCommand::Dial {
                        request_id,
                        target: CallTarget::Conference {
                            group_id,
                            invitees: vec![],
                        },
                        call_type,
                        camera_enabled: Some(camera_enabled.unwrap_or(false)),
                        muted,
                    },
                    true,
                )
            }
            other => (other, false),
        };
        let claims_owner = matches!(
            command,
            CallCommand::Dial { .. } | CallCommand::Answer { .. }
        );
        if !s.recovered_unknown.is_empty()
            && matches!(
                command,
                CallCommand::Dial { .. } | CallCommand::Answer { .. }
            )
        {
            return Err(error(CallErrorCode::Busy));
        }
        let mut prepared = Prepared::default();
        let mut result_identity = None;
        let decision = match command {
            CallCommand::Invite {
                call_id,
                contact_ids,
                ..
            } => {
                Self::owner(&s, client, &call_id)?;
                let call = s.call.as_ref().expect("owner call");
                if !call.peer.ends_with("@chatroom")
                    || call.state != CallState::Connected
                    || !self
                        .backend
                        .capabilities(&call.authority.account_id)
                        .conference_invite
                {
                    return Err(error(CallErrorCode::Unsupported));
                }
                if contact_ids.is_empty()
                    || contact_ids.len() > 100
                    || contact_ids.iter().any(|id| {
                        id.is_empty()
                            || id.len() > 128
                            || id.ends_with("@chatroom")
                            || id.chars().any(char::is_control)
                    })
                {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
                result_identity = Some(call.identity.clone());
                prepared.invite = Some(BackendInviteRequest {
                    identity: call.identity.clone(),
                    request_id: request_id.clone(),
                    contacts: contact_ids,
                });
                None
            }
            CallCommand::Join { .. } => return Err(error(CallErrorCode::InvalidRequest)),
            CallCommand::Ready {
                ready,
                format,
                scope,
                video,
                ..
            } => {
                if format != Self::format() {
                    return Err(error(CallErrorCode::Unsupported));
                }
                if let Some(video) = video.as_ref() {
                    Self::validate_video_capabilities(video)?;
                }
                if ready {
                    self.validate_ready_scope(&s, client, scope.as_ref())?;
                }
                s.ownership.ready(client, ready)?;
                let peer = s.clients.get_mut(client).expect("valid peer");
                peer.incoming_ready = ready.then(|| scope.unwrap_or(CallReadyScope::All));
                peer.video = ready.then_some(video).flatten();
                prepared.wake_incoming = ready;
                None
            }
            CallCommand::Dial {
                target,
                call_type,
                camera_enabled,
                muted,
                ..
            } => {
                let p = &s.clients[client];
                let capabilities = self.backend.capabilities(&p.account);
                let client_video = p.video.clone();
                let supported = if joining {
                    capabilities.conference_join
                        && (call_type == CallType::Voice || capabilities.conference_video)
                } else {
                    match (&target, call_type) {
                        (CallTarget::Direct { .. }, CallType::Voice) => capabilities.direct_audio,
                        (CallTarget::Direct { .. }, CallType::Video) => capabilities.direct_video,
                        (CallTarget::Conference { .. }, CallType::Voice) => {
                            capabilities.conference_create
                        }
                        (CallTarget::Conference { .. }, CallType::Video) => {
                            capabilities.conference_create && capabilities.conference_video
                        }
                    }
                };
                if !supported {
                    return Err(error(CallErrorCode::Unsupported));
                }
                let mut conference_invitees = None;
                let contact_id = match target {
                    CallTarget::Direct { contact_id }
                        if !joining && !contact_id.ends_with("@chatroom") =>
                    {
                        contact_id
                    }
                    CallTarget::Conference { group_id, invitees }
                        if joining && invitees.is_empty() && group_id.ends_with("@chatroom") =>
                    {
                        group_id
                    }
                    CallTarget::Conference { group_id, invitees }
                        if !joining
                            && group_id.ends_with("@chatroom")
                            && !invitees.is_empty()
                            && invitees.len() <= 100
                            && invitees.iter().all(|id| {
                                !id.is_empty()
                                    && id.len() <= 128
                                    && !id.ends_with("@chatroom")
                                    && !id.chars().any(char::is_control)
                            }) =>
                    {
                        conference_invitees = Some(invitees);
                        group_id
                    }
                    _ => return Err(error(CallErrorCode::Unsupported)),
                };
                if contact_id.is_empty()
                    || contact_id.len() > 200
                    || contact_id.chars().any(char::is_control)
                {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
                // Reuse the original generated ID for an idempotent retry.
                let id = s
                    .call
                    .as_ref()
                    .filter(|c| c.owner.as_deref() == Some(client))
                    .map(|c| c.identity.call_id().to_owned())
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                let d = s
                    .ownership
                    .dial(client, &request_id, &id, &contact_id, self.now())?;
                if let Decision::Submit(ticket) = &d {
                    let video_wire_codec = CallVideoCodec::H265;
                    let (video_send_format, video_receive_format) = if call_type == CallType::Video
                    {
                        (
                            Self::negotiate_video_format(
                                video_wire_codec,
                                client_video.as_ref(),
                                true,
                            ),
                            Self::negotiate_video_format(
                                video_wire_codec,
                                client_video.as_ref(),
                                false,
                            ),
                        )
                    } else {
                        (None, None)
                    };
                    let initial_camera = match call_type {
                        CallType::Voice => false,
                        CallType::Video => {
                            camera_enabled.unwrap_or_else(|| video_send_format.is_some())
                                && video_send_format.is_some()
                        }
                    };
                    s.call = Some(LiveCall {
                        identity: ticket.identity(),
                        authority: ticket.authority().clone(),
                        peer: contact_id,
                        conference_invitees,
                        call_type,
                        direction: CallDirection::Outgoing,
                        owner: Some(client.into()),
                        token: Some(format!(
                            "{}{}",
                            uuid::Uuid::new_v4().simple(),
                            uuid::Uuid::new_v4().simple()
                        )),
                        state: CallState::Dialing,
                        participants: vec![],
                        controls: vec![],
                        last_peer_status: None,
                        revision: 1,
                        send_generation: 1,
                        receive_generation: 1,
                        video_send_generation: 1,
                        video_receive_generation: 1,
                        receive_tracks: BTreeMap::new(),
                        track_generations: BTreeMap::new(),
                        cached_video_gops: BTreeMap::new(),
                        audio_lease: Arc::new(AtomicU32::new(1)),
                        video_lease: Arc::new(AtomicU32::new(1)),
                        camera_enabled: initial_camera,
                        video_watch: VideoWatch::default(),
                        video_wire_codec,
                        client_video: client_video.clone(),
                        video_send_format,
                        video_receive_format,
                        offer_until: None,
                        stop_requested: false,
                        revoked: false,
                        sequence: 0,
                        sample_clock: 0,
                        muted: muted.unwrap_or(false),
                        cancellation_requested: false,
                    });
                }
                Some(d)
            }
            CallCommand::Answer {
                call_id,
                expected_revision,
                camera_enabled,
                muted,
                ..
            } => {
                self.require_incoming_offer(&s, &call_id)?;
                if s.expired_offers
                    .contains_key(&(s.clients[client].account.clone(), call_id.clone()))
                {
                    return Err(error(CallErrorCode::OfferExpired));
                }
                if s.call.as_ref().is_some_and(|c| {
                    c.identity.call_id() == call_id
                        && c.authority == s.clients[client].authority
                        && c.owner.as_deref().is_some_and(|owner| owner != client)
                }) {
                    return Err(error(CallErrorCode::AlreadyClaimed));
                }
                if s.call.as_ref().is_some_and(|c| {
                    c.identity.call_id() == call_id && c.call_type == CallType::Video
                }) && !self
                    .backend
                    .capabilities(&s.clients[client].account)
                    .direct_video
                {
                    return Err(error(CallErrorCode::Unsupported));
                }
                let revision =
                    Self::action_revision(&s, client, &call_id, expected_revision, true)?;
                let d = s.ownership.act(
                    client,
                    &request_id,
                    &call_id,
                    revision,
                    Operation::Answer,
                    self.now(),
                )?;
                if matches!(d, Decision::Submit(_)) {
                    let client_video = s.clients[client].video.clone();
                    if let Some(call) = s.call.as_mut().filter(|c| c.identity.call_id() == call_id)
                    {
                        call.muted = muted.unwrap_or(false);
                        if call.call_type == CallType::Video {
                            call.client_video = client_video.clone();
                            call.video_send_format = Self::negotiate_video_format(
                                call.video_wire_codec,
                                client_video.as_ref(),
                                true,
                            );
                            call.video_receive_format = Self::negotiate_video_format(
                                call.video_wire_codec,
                                client_video.as_ref(),
                                false,
                            );
                            call.camera_enabled = camera_enabled
                                .unwrap_or_else(|| call.video_send_format.is_some())
                                && call.video_send_format.is_some();
                        }
                    }
                }
                Some(d)
            }
            CallCommand::Reject {
                call_id,
                expected_revision,
                ..
            } => {
                self.require_incoming_offer(&s, &call_id)?;
                let revision =
                    Self::action_revision(&s, client, &call_id, expected_revision, true)?;
                Some(s.ownership.act(
                    client,
                    &request_id,
                    &call_id,
                    revision,
                    Operation::Reject,
                    self.now(),
                )?)
            }
            CallCommand::Cancel {
                call_id,
                expected_revision,
                ..
            } => {
                if self.cancel_pending_start(
                    &mut s,
                    client,
                    &call_id,
                    expected_revision,
                    Operation::Cancel,
                )? {
                    result_identity = s.call.as_ref().map(|call| call.identity.clone());
                    None
                } else {
                    let revision =
                        Self::action_revision(&s, client, &call_id, expected_revision, true)?;
                    Some(s.ownership.act(
                        client,
                        &request_id,
                        &call_id,
                        revision,
                        Operation::Cancel,
                        self.now(),
                    )?)
                }
            }
            CallCommand::Hangup {
                call_id,
                expected_revision,
                ..
            } => {
                Self::owner(&s, client, &call_id)?;
                let revision =
                    Self::action_revision(&s, client, &call_id, expected_revision, false)?;
                let current_revision = s.call.as_ref().expect("owner call").revision;
                if s.call
                    .as_ref()
                    .is_some_and(|call| call.state == CallState::Ending && !call.revoked)
                {
                    result_identity = s.call.as_ref().map(|call| call.identity.clone());
                    None
                } else if self.cancel_pending_start(
                    &mut s,
                    client,
                    &call_id,
                    current_revision,
                    Operation::Hangup,
                )? {
                    result_identity = s.call.as_ref().map(|call| call.identity.clone());
                    None
                } else {
                    Some(s.ownership.act(
                        client,
                        &request_id,
                        &call_id,
                        revision,
                        Operation::Hangup,
                        self.now(),
                    )?)
                }
            }
            CallCommand::Mute { call_id, muted, .. } => {
                Self::owner(&s, client, &call_id)?;
                if s.call.as_ref().expect("owner call").muted != muted {
                    let (identity, generation) = self.interrupt_audio(&mut s, client, &call_id)?;
                    s.call.as_mut().expect("owner call").muted = muted;
                    prepared.clear = Some((identity.clone(), generation));
                    prepared.muted = Some((identity.clone(), muted));
                    result_identity = Some(identity);
                }
                None
            }
            CallCommand::ClearAudio { call_id, .. } => {
                Self::owner(&s, client, &call_id)?;
                let (identity, generation) = self.interrupt_audio(&mut s, client, &call_id)?;
                prepared.clear = Some((identity.clone(), generation));
                result_identity = Some(identity);
                None
            }
            CallCommand::ClearVideo { call_id, .. } => {
                Self::owner(&s, client, &call_id)?;
                let (state, has_video, enabled) = {
                    let call = s.call.as_ref().expect("owner call");
                    (
                        call.state,
                        call.video_send_format.is_some(),
                        call.camera_enabled,
                    )
                };
                if state != CallState::Connected {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
                if !has_video {
                    return Err(error(CallErrorCode::Unsupported));
                }
                let (identity, generation) =
                    self.interrupt_video(&mut s, client, &call_id, enabled)?;
                if enabled {
                    let kf_event = CallEvent::VideoKeyframeRequested {
                        call_id: call_id.clone(),
                        track_id: VIDEO_SEND_TRACK_ID,
                        generation,
                    };
                    for media in s.media.values().filter(|media| media.identity == identity) {
                        let _ = media.frames.control(kf_event.clone());
                    }
                }
                prepared.clear_video = Some((identity.clone(), generation));
                result_identity = Some(identity);
                None
            }
            CallCommand::Camera {
                call_id, enabled, ..
            } => {
                Self::owner(&s, client, &call_id)?;
                let call = s.call.as_ref().expect("owner call");
                if call.state != CallState::Connected {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
                let capabilities = self.backend.capabilities(&call.authority.account_id);
                let is_conference = call.peer.ends_with("@chatroom");
                let video_allowed = call.call_type == CallType::Video
                    && if is_conference {
                        capabilities.conference_video
                    } else {
                        capabilities.direct_video
                    };
                if !video_allowed || (enabled && call.video_send_format.is_none()) {
                    return Err(error(CallErrorCode::Unsupported));
                }
                if call.camera_enabled != enabled {
                    let (identity, generation) =
                        self.interrupt_video(&mut s, client, &call_id, enabled)?;
                    prepared.camera = Some((identity.clone(), enabled, generation));
                    result_identity = Some(identity);
                }
                None
            }
            CallCommand::Watch {
                call_id,
                enabled,
                track_id,
                ..
            } => {
                Self::owner(&s, client, &call_id)?;
                let call = s.call.as_mut().expect("owner call");
                if call.state != CallState::Connected {
                    return Err(error(CallErrorCode::InvalidRequest));
                }
                if call.video_receive_format.is_none() {
                    return Err(error(CallErrorCode::Unsupported));
                }
                if let Some(id) = track_id {
                    if id < VIDEO_RECEIVE_TRACK_BASE {
                        return Err(error(CallErrorCode::InvalidRequest));
                    }
                    if !call
                        .receive_tracks
                        .get(&id)
                        .is_some_and(CallTrack::is_video)
                    {
                        return Err(error(CallErrorCode::Stale));
                    }
                }
                call.video_watch.set(track_id, enabled);
                // Frames kept for a media socket that attaches later must not outlive the
                // watching.
                let watch = &call.video_watch;
                call.cached_video_gops.retain(|&id, _| watch.watches(id));
                let identity = call.identity.clone();
                prepared.watch = Some(identity.clone());
                result_identity = Some(identity);
                None
            }
        };
        let mut status = CallCommandStatus::Accepted;
        if let Some(d) = decision {
            let ticket = match d {
                Decision::Submit(t) => {
                    let video_capabilities = s.clients[client].video.clone();
                    let c = s.call.as_mut().ok_or_else(|| error(CallErrorCode::Stale))?;
                    c.owner = Some(client.into());
                    if c.token.is_none() {
                        c.token = Some(format!(
                            "{}{}",
                            uuid::Uuid::new_v4().simple(),
                            uuid::Uuid::new_v4().simple()
                        ));
                    }
                    let next_state = match t.operation() {
                        Operation::Dial => CallState::Dialing,
                        Operation::Answer => CallState::Connecting,
                        _ => CallState::Ending,
                    };
                    if c.state != next_state {
                        c.revision = c
                            .revision
                            .checked_add(1)
                            .ok_or_else(|| error(CallErrorCode::Capacity))?;
                    }
                    c.state = next_state;
                    if matches!(
                        t.operation(),
                        Operation::Cancel | Operation::Reject | Operation::Hangup
                    ) {
                        c.audio_lease.store(0, Ordering::Release);
                        c.video_lease.store(0, Ordering::Release);
                    }
                    c.offer_until = None;
                    prepared.submit = Some(BackendRequest {
                        request_id: request_id.clone(),
                        ticket: t.clone(),
                        peer_id: c.peer.clone(),
                        call_type: c.call_type,
                        camera_enabled: c.camera_enabled,
                        muted: c.muted,
                        video_capabilities,
                        conference_invitees: c.conference_invitees.clone(),
                        conference_invitation: conference_invitation.clone(),
                    });
                    t
                }
                Decision::Replay(t) => {
                    status = CallCommandStatus::Replayed;
                    t
                }
            };
            result_identity = Some(ticket.identity());
        }
        if result_identity.is_none() {
            result_identity = s
                .call
                .as_ref()
                .filter(|c| c.owner.as_deref() == Some(client))
                .map(|c| c.identity.clone());
        }
        let call_id = result_identity
            .as_ref()
            .map(|identity| identity.call_id().to_owned());
        let owner_token = if claims_owner {
            s.call
                .as_ref()
                .filter(|c| {
                    Some(&c.identity) == result_identity.as_ref()
                        && c.owner.as_deref() == Some(client)
                })
                .and_then(|c| c.token.clone())
        } else {
            None
        };
        s.receipts.insert(
            key,
            CommandReceipt {
                fingerprint,
                identity: result_identity.clone(),
                claims_owner,
                expires: now.saturating_add(300_000),
            },
        );
        let event = CallEvent::CommandResult {
            request_id,
            status,
            call_id,
            owner_token,
            code: None,
        };
        if Self::emit(&mut s, client, event).is_err() {
            self.drop_client(&mut s, client);
        }
        self.broadcast(&mut s);
        Ok(prepared)
    }

    fn outcome(&self, ticket: &Ticket, outcome: BackendOutcome) -> Result<()> {
        let mut s = self.lock()?;
        let outcome =
            if !matches!(outcome, BackendOutcome::Ended) && !self.ticket_current(&s, ticket) {
                BackendOutcome::Uncertain
            } else {
                outcome
            };
        let phase = match outcome {
            BackendOutcome::Admitted => Some(if ticket.operation() == Operation::Dial {
                Phase::Dialing
            } else {
                Phase::Answering
            }),
            BackendOutcome::Connected => Some(Phase::Connected),
            BackendOutcome::Ended => None,
            BackendOutcome::Uncertain => Some(Phase::Uncertain),
        };
        if self
            .backend
            .authority(&ticket.authority().account_id)
            .as_ref()
            != Some(ticket.authority())
        {
            return Err(error(CallErrorCode::Stale));
        }
        s.ownership.result(ticket, phase)?;
        let mut changed = false;
        if let Some(c) = s.call.as_mut().filter(|c| c.identity == ticket.identity()) {
            // Media readiness (`connected()`) can legitimately race ahead of the
            // actor's `Admitted` callback for the same ticket; never regress
            // `Connected` back to `Ringing`/`Connecting`.
            if matches!(outcome, BackendOutcome::Admitted) && c.state == CallState::Connected {
                return Ok(());
            }
            if matches!(outcome, BackendOutcome::Connected) && !c.peer.ends_with("@chatroom") {
                c.receive_tracks.insert(
                    AUDIO_RECEIVE_TRACK_BASE,
                    CallTrack::Audio {
                        id: AUDIO_RECEIVE_TRACK_BASE,
                        generation: c.receive_generation,
                        direction: CallTrackDirection::Receive,
                        format: Self::format(),
                        participant_id: None,
                    },
                );
                if c.call_type == CallType::Video {
                    if let Some(format) = c.video_receive_format {
                        c.receive_tracks.insert(
                            VIDEO_RECEIVE_TRACK_BASE,
                            CallTrack::Video {
                                id: VIDEO_RECEIVE_TRACK_BASE,
                                generation: c.video_receive_generation,
                                direction: CallTrackDirection::Receive,
                                format,
                                participant_id: None,
                                active: true,
                            },
                        );
                    }
                }
            }
            if matches!(outcome, BackendOutcome::Ended | BackendOutcome::Uncertain) {
                c.audio_lease.store(0, Ordering::Release);
                c.video_lease.store(0, Ordering::Release);
            }
            c.state = match outcome {
                BackendOutcome::Admitted => {
                    if ticket.operation() == Operation::Dial && !c.peer.ends_with("@chatroom") {
                        CallState::Ringing
                    } else {
                        CallState::Connecting
                    }
                }
                BackendOutcome::Connected => CallState::Connected,
                BackendOutcome::Ended => CallState::Ended,
                BackendOutcome::Uncertain => CallState::Uncertain,
            };
            c.revision = c
                .revision
                .checked_add(1)
                .ok_or_else(|| error(CallErrorCode::Capacity))?;
            changed = true;
        }
        if changed || matches!(outcome, BackendOutcome::Ended) {
            self.broadcast(&mut s);
        }
        if matches!(outcome, BackendOutcome::Ended) {
            s.call = None;
            s.media.clear();
            self.broadcast(&mut s);
        }
        Ok(())
    }
    fn peer_control(&self, ticket: &Ticket, control: CallControl) -> Result<()> {
        let mut s = self.lock()?;
        if !self.ticket_current(&s, ticket) {
            return Err(error(CallErrorCode::Stale));
        }
        let call = s.call.as_mut().expect("current call");
        let update = CallParticipantControl {
            participant_id: call.peer.clone(),
            control: control.clone(),
        };
        if call.controls.contains(&update) {
            return Ok(());
        }
        // Replace any previous control of the same discriminant while preserving
        // other controls (for example microphone and camera state independently).
        call.controls.retain(|existing| {
            std::mem::discriminant(&existing.control) != std::mem::discriminant(&update.control)
        });
        call.controls.push(update);
        let event = CallEvent::Control {
            call_id: call.identity.call_id().into(),
            participant_id: call.peer.clone(),
            control,
        };
        let authority = call.authority.clone();
        let failed: Vec<_> = s
            .clients
            .iter()
            .filter(|(_, peer)| peer.authority == authority)
            .filter_map(|(id, peer)| {
                peer.events
                    .try_send(event.clone())
                    .err()
                    .map(|_| id.clone())
            })
            .collect();
        for id in failed {
            self.drop_client(&mut s, &id);
        }
        Ok(())
    }
    fn peer_status(&self, ticket: &Ticket, status: CallParticipantStatus) -> Result<()> {
        let mut s = self.lock()?;
        if !self.ticket_current(&s, ticket) {
            return Err(error(CallErrorCode::Stale));
        }
        let call = s.call.as_mut().expect("current call");
        if call.peer.ends_with("@chatroom") || call.last_peer_status == Some(status) {
            return Ok(());
        }
        call.last_peer_status = Some(status);
        let event = CallEvent::PeerStatus {
            call_id: call.identity.call_id().into(),
            participant_id: call.peer.clone(),
            status,
        };
        let authority = call.authority.clone();
        let failed: Vec<_> = s
            .clients
            .iter()
            .filter(|(_, peer)| peer.authority == authority)
            .filter_map(|(id, peer)| {
                peer.events
                    .try_send(event.clone())
                    .err()
                    .map(|_| id.clone())
            })
            .collect();
        for id in failed {
            self.drop_client(&mut s, &id);
        }
        Ok(())
    }
    fn connected(&self, ticket: &Ticket) -> Result<()> {
        let mut s = self.lock()?;
        if !self.ticket_current(&s, ticket) {
            return Err(error(CallErrorCode::Stale));
        }
        if self
            .backend
            .authority(&ticket.authority().account_id)
            .as_ref()
            != Some(ticket.authority())
        {
            return Err(error(CallErrorCode::Stale));
        }
        s.ownership.connected(ticket)?;
        let c = s
            .call
            .as_mut()
            .filter(|c| c.identity == ticket.identity())
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        c.state = CallState::Connected;
        if !c.peer.ends_with("@chatroom") {
            c.receive_tracks.insert(
                AUDIO_RECEIVE_TRACK_BASE,
                CallTrack::Audio {
                    id: AUDIO_RECEIVE_TRACK_BASE,
                    generation: c.receive_generation,
                    direction: CallTrackDirection::Receive,
                    format: Self::format(),
                    participant_id: None,
                },
            );
            if c.call_type == CallType::Video {
                if let Some(format) = c.video_receive_format {
                    c.receive_tracks.insert(
                        VIDEO_RECEIVE_TRACK_BASE,
                        CallTrack::Video {
                            id: VIDEO_RECEIVE_TRACK_BASE,
                            generation: c.video_receive_generation,
                            direction: CallTrackDirection::Receive,
                            format,
                            participant_id: None,
                            active: true,
                        },
                    );
                }
            }
        }

        c.revision = c
            .revision
            .checked_add(1)
            .ok_or_else(|| error(CallErrorCode::Capacity))?;
        self.broadcast(&mut s);
        Ok(())
    }
    fn ending(&self, ticket: &Ticket) -> Result<()> {
        let mut s = self.lock()?;
        if self
            .backend
            .authority(&ticket.authority().account_id)
            .as_ref()
            != Some(ticket.authority())
        {
            return Err(error(CallErrorCode::Stale));
        }
        let c = s
            .call
            .as_mut()
            .filter(|c| {
                c.identity == ticket.identity()
                    && &c.authority == ticket.authority()
                    && !c.revoked
                    && !matches!(c.state, CallState::Uncertain | CallState::Ended)
            })
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        if c.state != CallState::Ending {
            c.state = CallState::Ending;
            c.revision = c.revision.saturating_add(1);
            c.audio_lease.store(0, Ordering::Release);
            c.video_lease.store(0, Ordering::Release);
            // Keep transports until confirmed termination. Late PCM is consumed
            // without dispatch, just as for an owner-requested Hangup.
            self.broadcast(&mut s);
        }
        Ok(())
    }
    fn terminal(&self, authority: &AccountAuthority, identity: &CallIdentity) -> Result<()> {
        let mut s = self.lock()?;
        self.terminal_locked(&mut s, authority, identity)
    }
    fn terminal_locked(
        &self,
        s: &mut State,
        authority: &AccountAuthority,
        identity: &CallIdentity,
    ) -> Result<()> {
        s.ownership.terminal(authority, identity)?;
        if let Some(c) = s.call.as_ref().filter(|c| &c.identity == identity) {
            c.audio_lease.store(0, Ordering::Release);
            c.video_lease.store(0, Ordering::Release);
        }
        if let Some(c) = s.call.as_mut().filter(|c| &c.identity == identity) {
            c.state = CallState::Ended;
            c.revision = c.revision.saturating_add(1);
        }
        self.broadcast(s);
        s.call = None;
        s.incoming.entries.remove(identity.call_id());
        s.media.clear();
        self.broadcast(s);
        Ok(())
    }
    pub async fn disconnect(self: &Arc<Self>, client: &str) {
        if let Ok(mut s) = self.lock() {
            self.drop_client(&mut s, client);
        }
        self.maintenance().await;
        self.start_maintenance();
    }
    /// Recheck before forwarding queued control data to a socket.
    pub async fn validate_control(&self, client: &str) -> Result<()> {
        self.maintenance().await;
        let s = self.lock()?;
        self.valid_peer(&s, client)
    }
    fn media_transport<'a>(&self, state: &'a State, id: &str) -> Result<&'a LiveCall> {
        let media = state
            .media
            .get(id)
            .ok_or_else(|| error(CallErrorCode::Closed))?;
        self.valid_peer(state, &media.client)?;
        let peer = &state.clients[&media.client];
        let call = state
            .call
            .as_ref()
            .filter(|call| {
                call.identity == media.identity
                    && call.authority == peer.authority
                    && matches!(call.state, CallState::Connected | CallState::Ending)
                    && !call.revoked
                    && call.owner.as_deref() == Some(&media.client)
            })
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        let lease = call.audio_lease.load(Ordering::Acquire);
        if (call.state == CallState::Connected && lease != call.send_generation)
            || (call.state == CallState::Ending && lease != 0)
        {
            return Err(error(CallErrorCode::Stale));
        }
        Ok(call)
    }
    /// Keep an authenticated attachment until terminal state, even after audio
    /// has stopped. Transport liveness does not authorize frame delivery.
    pub async fn validate_media(&self, id: &str) -> Result<()> {
        self.maintenance().await;
        let s = self.lock()?;
        self.media_transport(&s, id)?;
        Ok(())
    }
    /// The API adapter uses this to discard queued PCM when clear_audio fences
    /// its stream. It never grants a new owner or advances the generation.
    pub async fn media_generation(&self, id: &str) -> Result<u32> {
        let s = self.lock()?;
        Ok(self.media_transport(&s, id)?.send_generation)
    }
    /// Recheck before forwarding queued RX. Frames left in the API receiver
    /// after Ending are discarded while the control owner awaits confirmation.
    pub async fn media_delivery_allowed(&self, id: &str) -> Result<bool> {
        self.maintenance().await;
        let s = self.lock()?;
        Ok(self.media_transport(&s, id)?.state == CallState::Connected)
    }
    pub async fn attach_media(
        &self,
        account: &str,
        principal: &str,
        call_id: &str,
        client: &str,
        owner_token: &str,
    ) -> Result<MediaConnection> {
        self.attach_media_with_options(
            account,
            principal,
            call_id,
            client,
            owner_token,
            CALL_PROTOCOL_VERSION,
            None,
        )
        .await
    }
    /// Attach a media socket with a negotiated call protocol version and optional
    /// cross-stream A/V sync configuration.
    #[allow(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines)]
    pub async fn attach_media_with_options(
        &self,
        account: &str,
        principal: &str,
        call_id: &str,
        client: &str,
        owner_token: &str,
        protocol_version: u32,
        sync_config: Option<MediaSyncConfig>,
    ) -> Result<MediaConnection> {
        self.maintenance().await;
        let (
            id,
            identity,
            frames,
            send_tracks,
            receive_tracks,
            missing_keyframe_tracks,
            video_notify,
        ) = {
            let mut s = self.lock()?;
            // A media socket cannot reuse control identity from another account.
            let peer = s
                .clients
                .get(client)
                .ok_or_else(|| error(CallErrorCode::Forbidden))?;
            if peer.account != account || peer.principal != principal {
                return Err(error(CallErrorCode::Forbidden));
            }
            self.valid_peer(&s, client)?;
            Self::owner(&s, client, call_id)?;
            let c = s.call.as_ref().expect("owner call");
            if c.state != CallState::Connected {
                return Err(error(CallErrorCode::MediaNotReady));
            }
            if owner_token.len() != 64
                || !c
                    .token
                    .as_ref()
                    .is_some_and(|t| openssl::memcmp::eq(t.as_bytes(), owner_token.as_bytes()))
            {
                return Err(error(CallErrorCode::NotOwner));
            }
            if !s.media.is_empty() {
                return Err(error(CallErrorCode::Busy));
            }
            let c = s.call.as_mut().expect("owner call");
            let identity = c.identity.clone();
            let generation = c.send_generation;
            let mut send_tracks = vec![CallTrack::Audio {
                id: AUDIO_SEND_TRACK_ID,
                generation,
                direction: CallTrackDirection::Send,
                format: Self::format(),
                participant_id: None,
            }];
            if let Some(format) = c.video_send_format {
                send_tracks.push(CallTrack::Video {
                    id: VIDEO_SEND_TRACK_ID,
                    generation: c.video_send_generation,
                    direction: CallTrackDirection::Send,
                    format,
                    participant_id: None,
                    active: c.camera_enabled,
                });
            }
            let receive_tracks = c.receive_tracks.values().cloned().collect::<Vec<_>>();
            let cached_video_gops = std::mem::take(&mut c.cached_video_gops);
            let frames = MediaQueue::new(&receive_tracks)?;
            let enqueued_at = Instant::now();
            let mut missing_keyframe_tracks = Vec::new();
            for track in &receive_tracks {
                if let CallTrack::Video {
                    id: track_id,
                    generation: track_generation,
                    format,
                    ..
                } = track
                {
                    if let Some(gop) = cached_video_gops.get(track_id) {
                        if gop.generation == *track_generation
                            && gop.codec == format.codec
                            && gop.contiguous
                            && !gop.frames.is_empty()
                        {
                            for cached in &gop.frames {
                                let _ = frames.video(
                                    *track_id,
                                    *track_generation,
                                    ReceivedCallAudio {
                                        bytes: cached.clone(),
                                        enqueued_at,
                                        producer_gap: None,
                                    },
                                );
                            }
                        } else if format.codec != CallVideoCodec::Jpeg {
                            missing_keyframe_tracks.push(*track_id);
                        }
                    }
                }
            }
            let id = uuid::Uuid::new_v4().to_string();
            let (sync, video_notify) = match sync_config {
                Some(config) => {
                    let notify = Arc::new(tokio::sync::Notify::new());
                    let fmt = Self::format();
                    (
                        Some(MediaSyncState {
                            clock: MediaSyncClock::new(config),
                            audio: SyncedAudioQueue::new(fmt.sample_rate, fmt.frame_ms),
                            video: VecDeque::new(),
                            video_drop_until_keyframe: false,
                            video_notify: notify.clone(),
                        }),
                        Some(notify),
                    )
                }
                None => (None, None),
            };
            s.media.insert(
                id.clone(),
                MediaPeer {
                    client: client.into(),
                    identity: identity.clone(),
                    stream: MediaStream::new(AUDIO_SEND_TRACK_ID, generation)
                        .map_err(|_| error(CallErrorCode::InvalidRequest))?,
                    output: wechat_calls::pcm_output::PcmOutput::new(
                        Self::media_format(),
                        Self::format().sample_rate as usize * 8,
                    )
                    .map_err(|_| error(CallErrorCode::InvalidRequest))?,
                    video_started_generation: None,
                    sync,
                    frames: frames.clone(),
                    last_enqueued_at: None,
                },
            );
            (
                id,
                identity,
                frames,
                send_tracks,
                receive_tracks,
                missing_keyframe_tracks,
                video_notify,
            )
        };
        self.start_output(id.clone());
        if let Some(notify) = video_notify {
            self.start_video_output(id.clone(), notify);
        }
        for track_id in missing_keyframe_tracks {
            let _ = self
                .backend
                .request_video_keyframe(identity.clone(), track_id)
                .await;
        }
        Ok(MediaConnection {
            id,
            frames: MediaReceiveQueue(frames),
            ready: CallEvent::MediaReady {
                protocol_version,
                send_tracks,
                receive_tracks,
            },
        })
    }
    pub async fn media_frame(&self, id: &str, bytes: &[u8]) -> Result<()> {
        self.maintenance().await;
        let request = {
            let mut s = self.lock()?;
            let c = self.media_transport(&s, id)?;
            let identity = c.identity.clone();
            let lease = c.audio_lease.clone();
            let muted = c.muted;
            let ending = c.state == CallState::Ending;
            let current_generation = c.send_generation;
            let m = s.media.get_mut(id).expect("media");
            if m.identity != identity {
                return Err(error(CallErrorCode::Stale));
            }
            let frame = MediaFrame::decode(bytes, Self::media_format())
                .map_err(|_| error(CallErrorCode::InvalidRequest))?;
            if frame.header.track_id == 1 && frame.header.generation < current_generation {
                // A previous generation may already be in flight on this other
                // socket when clear_audio fences it. Drop it without revoking
                // the still-current owner or advancing the new stream guard.
                return Ok(());
            }
            m.stream
                .admit(&frame)
                .map_err(|_| error(CallErrorCode::Stale))?;
            if ending {
                // This valid PCM may have been written on the other socket
                // before the owner received Ending. It has no audio effect.
                return Ok(());
            }
            BackendAudioRequest {
                identity,
                format: Self::format(),
                generation: frame.header.generation,
                sequence: frame.header.sequence,
                timestamp_micros: frame.header.timestamp_micros,
                lease,
                samples: if muted {
                    vec![0; Self::media_format().samples_per_frame()]
                } else {
                    frame.samples().collect()
                },
            }
        };
        let generation = request.generation;
        let identity = request.identity.clone();
        let result = self.backend.send_audio(request).await;
        if result.is_err() {
            let s = self.lock()?;
            if let Ok(call) = self.media_transport(&s, id) {
                if call.identity == identity
                    && (call.state == CallState::Ending
                        || (matches!(result, Err(CallServiceError(CallErrorCode::Stale)))
                            && call.send_generation > generation))
                {
                    return Ok(());
                }
            }
        }
        result
    }
    pub async fn detach_media(&self, id: &str) {
        if let Ok(mut s) = self.lock() {
            if let Some(client) = s.media.get(id).map(|m| m.client.clone()) {
                self.drop_client(&mut s, &client);
            }
        }
        self.maintenance().await;
    }
    fn received_audio(&self, identity: &CallIdentity, samples: &[i16]) -> Result<()> {
        self.received_audio_at(identity, 0, samples)
    }
    fn received_audio_at(
        &self,
        identity: &CallIdentity,
        sample_offset: u64,
        samples: &[i16],
    ) -> Result<()> {
        let mut s = self.lock()?;
        let call = s
            .call
            .as_mut()
            .filter(|call| &call.identity == identity)
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        let step = (samples.len() as u64).max(1);
        let aligned = if sample_offset.is_multiple_of(step) {
            sample_offset
        } else {
            sample_offset
                .checked_add(step - (sample_offset % step))
                .ok_or_else(|| error(CallErrorCode::Capacity))?
        };
        let offset = aligned.max(call.sample_clock);
        let header = MediaHeader {
            track_id: 2,
            generation: call.receive_generation,
            sequence: call.sequence,
            timestamp_micros: offset
                .checked_mul(1_000_000)
                .ok_or_else(|| error(CallErrorCode::Capacity))?
                / 16000,
        };
        call.sequence = call
            .sequence
            .checked_add(1)
            .ok_or_else(|| error(CallErrorCode::Capacity))?;
        call.sample_clock = offset
            .checked_add(samples.len() as u64)
            .ok_or_else(|| error(CallErrorCode::Capacity))?;
        self.received_track_audio_locked(&mut s, identity, header, samples)
    }

    fn set_video_wire_codec(&self, ticket: &Ticket, codec: CallVideoCodec) -> Result<()> {
        let mut state = self.lock()?;
        if !self.ticket_current(&state, ticket) {
            return Err(error(CallErrorCode::Stale));
        }
        let call = state
            .call
            .as_mut()
            .filter(|call| call.identity == ticket.identity())
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        let client_video = call.client_video.clone();
        if call.video_wire_codec != codec {
            call.video_wire_codec = codec;
            if call.call_type == CallType::Video {
                call.video_send_format =
                    Self::negotiate_video_format(codec, client_video.as_ref(), true);
                call.video_receive_format =
                    Self::negotiate_video_format(codec, client_video.as_ref(), false);
            }
        }
        Ok(())
    }

    fn peer_keyframe_requested(&self, identity: &CallIdentity) -> Result<()> {
        let state = self.lock()?;
        let call = state
            .call
            .as_ref()
            .filter(|call| {
                &call.identity == identity && call.state == CallState::Connected && !call.revoked
            })
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        if call.video_send_format.is_none() || !call.camera_enabled {
            return Ok(());
        }
        let event = CallEvent::VideoKeyframeRequested {
            call_id: identity.call_id().to_owned(),
            track_id: VIDEO_SEND_TRACK_ID,
            generation: call.video_send_generation,
        };
        for media in state
            .media
            .values()
            .filter(|media| &media.identity == identity)
        {
            let _ = media.frames.control(event.clone());
        }
        Ok(())
    }

    fn replace_receive_tracks(
        &self,
        ticket: &Ticket,
        is_video: bool,
        tracks: Vec<CallTrack>,
    ) -> Result<()> {
        if tracks.len() > 128 {
            return Err(error(CallErrorCode::Capacity));
        }
        let mut next = BTreeMap::new();
        for track in tracks {
            let valid = if is_video {
                matches!(
                    &track,
                    CallTrack::Video {
                        id,
                        generation,
                        direction: CallTrackDirection::Receive,
                        ..
                    } if *id >= VIDEO_RECEIVE_TRACK_BASE && *generation > 0
                )
            } else {
                matches!(
                    &track,
                    CallTrack::Audio {
                        id,
                        generation,
                        direction: CallTrackDirection::Receive,
                        format,
                        ..
                    } if *id >= AUDIO_RECEIVE_TRACK_BASE
                        && *id < VIDEO_SEND_TRACK_ID
                        && *generation > 0
                        && *format == Self::format()
                )
            };
            if !valid || next.insert(track.id(), track).is_some() {
                return Err(error(CallErrorCode::InvalidRequest));
            }
        }
        let mut state = self.lock()?;
        if !self.ticket_current(&state, ticket) {
            return Err(error(CallErrorCode::Stale));
        }
        let call = state
            .call
            .as_mut()
            .filter(|call| call.identity == ticket.identity())
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        for (id, track) in &next {
            if call.receive_tracks.get(id) != Some(track)
                && call
                    .track_generations
                    .get(id)
                    .is_some_and(|old| track.generation() <= *old)
            {
                return Err(error(CallErrorCode::Stale));
            }
        }
        if call.track_generations.len()
            + next
                .keys()
                .filter(|id| !call.track_generations.contains_key(id))
                .count()
            > 1024
        {
            return Err(error(CallErrorCode::Capacity));
        }
        let mut events = Vec::new();
        let existing_keys: Vec<u32> = call
            .receive_tracks
            .iter()
            .filter(|(_, track)| track.is_video() == is_video)
            .map(|(id, _)| *id)
            .collect();
        for id in &existing_keys {
            let old = &call.receive_tracks[id];
            if let Some(new) = next.get(id) {
                if new != old && new.generation() <= old.generation() {
                    return Err(error(CallErrorCode::Stale));
                }
            }
            if next.get(id) != Some(old) {
                events.push(CallEvent::TrackRemoved {
                    call_id: call.identity.call_id().to_owned(),
                    track_id: *id,
                    generation: old.generation(),
                    reason: "source_unavailable".into(),
                });
            }
        }
        for (id, track) in &next {
            if call.receive_tracks.get(id) != Some(track) {
                events.push(CallEvent::TrackAdded {
                    call_id: call.identity.call_id().to_owned(),
                    track: track.clone(),
                });
            }
        }
        for id in existing_keys {
            if let Some(old) = call.receive_tracks.remove(&id) {
                if next.get(&id) != Some(&old) {
                    call.cached_video_gops.remove(&id);
                }
                call.track_generations.insert(old.id(), old.generation());
            }
        }
        for (id, track) in next {
            call.track_generations
                .insert(track.id(), track.generation());
            call.receive_tracks.insert(id, track);
        }
        let identity = call.identity.clone();
        let authority = call.authority.clone();
        let mut failed = BTreeSet::new();
        for event in events {
            for media in state
                .media
                .values()
                .filter(|media| media.identity == identity)
            {
                if media.frames.control(event.clone()).is_err() {
                    failed.insert(media.client.clone());
                }
            }
            let clients = state
                .clients
                .iter()
                .filter(|(_, peer)| peer.authority == authority)
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            for client in clients {
                if Self::emit(&mut state, &client, event.clone()).is_err() {
                    failed.insert(client);
                }
            }
        }
        for client in failed {
            self.drop_client(&mut state, &client);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn received_video_frame(
        &self,
        identity: &CallIdentity,
        track_id: u32,
        generation: u32,
        codec: CallVideoCodec,
        flags: u16,
        sequence: u64,
        timestamp_micros: u64,
        payload: &[u8],
    ) -> Result<()> {
        let mut s = self.lock()?;
        let allowed = s.call.as_ref().is_some_and(|c| {
            &c.identity == identity
                && c.state == CallState::Connected
                && !c.revoked
                && self.backend.authority(&c.authority.account_id).as_ref() == Some(&c.authority)
                && c.owner.as_ref().is_some_and(|owner| {
                    s.clients
                        .get(owner)
                        .is_some_and(|peer| !peer.events.is_closed())
                })
        });
        if !allowed {
            return Err(error(CallErrorCode::Stale));
        }
        let media_unattached = s.media.is_empty();
        let c = s
            .call
            .as_mut()
            .filter(|c| &c.identity == identity && c.state == CallState::Connected)
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        let Some(track) = c.receive_tracks.get(&track_id) else {
            return Err(error(CallErrorCode::Stale));
        };
        if !track.is_video()
            || track.generation() != generation
            || track.video_format().map(|f| f.codec) != Some(codec)
        {
            return Err(error(CallErrorCode::Stale));
        }
        let kind = frame::MediaPayloadKind::from_video_codec(codec);
        let bytes = frame::encode_video(
            kind,
            flags,
            MediaHeader {
                track_id,
                generation,
                sequence,
                timestamp_micros,
            },
            payload,
        )
        .map_err(|_| error(CallErrorCode::InvalidRequest))?;
        // Frames on their way when watching went off are still delivered: an encoder behind them
        // continues after they left it. They aren't kept for a socket that attaches later.
        if media_unattached && c.video_watch.watches(track_id) {
            let is_keyframe = (flags & frame::FLAG_KEYFRAME) != 0;
            let has_codec_config = (flags & frame::FLAG_CODEC_CONFIG) != 0;
            if codec == CallVideoCodec::Jpeg {
                if bytes.len() <= MAX_CACHED_VIDEO_GOP_BYTES {
                    c.cached_video_gops.insert(
                        track_id,
                        CachedVideoGop {
                            generation,
                            codec,
                            total_bytes: bytes.len(),
                            frames: vec![bytes.clone()],
                            contiguous: true,
                        },
                    );
                } else {
                    c.cached_video_gops.remove(&track_id);
                }
            } else if is_keyframe && has_codec_config {
                if bytes.len() <= MAX_CACHED_VIDEO_GOP_BYTES {
                    c.cached_video_gops.insert(
                        track_id,
                        CachedVideoGop {
                            generation,
                            codec,
                            total_bytes: bytes.len(),
                            frames: vec![bytes.clone()],
                            contiguous: true,
                        },
                    );
                } else {
                    c.cached_video_gops.insert(
                        track_id,
                        CachedVideoGop {
                            generation,
                            codec,
                            total_bytes: 0,
                            frames: Vec::new(),
                            contiguous: false,
                        },
                    );
                }
            } else {
                match c.cached_video_gops.get_mut(&track_id) {
                    Some(entry)
                        if entry.generation == generation
                            && entry.codec == codec
                            && entry.contiguous =>
                    {
                        if entry.frames.len() < MAX_CACHED_VIDEO_GOP_FRAMES
                            && entry.total_bytes.saturating_add(bytes.len())
                                <= MAX_CACHED_VIDEO_GOP_BYTES
                        {
                            entry.total_bytes += bytes.len();
                            entry.frames.push(bytes.clone());
                        } else {
                            entry.frames.clear();
                            entry.total_bytes = 0;
                            entry.contiguous = false;
                        }
                    }
                    _ => {
                        c.cached_video_gops.insert(
                            track_id,
                            CachedVideoGop {
                                generation,
                                codec,
                                total_bytes: 0,
                                frames: Vec::new(),
                                contiguous: false,
                            },
                        );
                    }
                }
            }
        }
        let enqueued_at = Instant::now();
        for m in s.media.values_mut().filter(|m| &m.identity == identity) {
            let _ = m.frames.video(
                track_id,
                generation,
                ReceivedCallAudio {
                    bytes: bytes.clone(),
                    enqueued_at,
                    producer_gap: None,
                },
            );
        }
        Ok(())
    }

    fn invitation_result(
        &self,
        identity: &CallIdentity,
        request_id: String,
        results: Vec<CallInvitationResult>,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let call = state
            .call
            .as_ref()
            .filter(|call| &call.identity == identity && !call.revoked)
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        let owner = call
            .owner
            .clone()
            .ok_or_else(|| error(CallErrorCode::NotOwner))?;
        if self.backend.authority(&call.authority.account_id).as_ref() != Some(&call.authority) {
            return Err(error(CallErrorCode::Stale));
        }
        Self::emit(
            &mut state,
            &owner,
            CallEvent::InvitationResult {
                call_id: identity.call_id().to_owned(),
                request_id,
                results,
            },
        )
    }

    fn received_track_audio(
        &self,
        identity: &CallIdentity,
        header: MediaHeader,
        samples: &[i16],
    ) -> Result<()> {
        let mut state = self.lock()?;
        self.received_track_audio_locked(&mut state, identity, header, samples)
    }

    fn received_track_audio_locked(
        &self,
        s: &mut State,
        identity: &CallIdentity,
        header: MediaHeader,
        samples: &[i16],
    ) -> Result<()> {
        let allowed = s.call.as_ref().is_some_and(|c| {
            &c.identity == identity
                && c.state == CallState::Connected
                && !c.revoked
                && self.backend.authority(&c.authority.account_id).as_ref() == Some(&c.authority)
                && c.owner.as_ref().is_some_and(|owner| {
                    s.clients
                        .get(owner)
                        .is_some_and(|peer| !peer.events.is_closed())
                })
        });
        if !allowed {
            return Err(error(CallErrorCode::Stale));
        }
        let c = s
            .call
            .as_mut()
            .filter(|c| &c.identity == identity && c.state == CallState::Connected)
            .ok_or_else(|| error(CallErrorCode::Stale))?;
        if c.receive_tracks
            .get(&header.track_id)
            .is_none_or(|track| track.is_video() || track.generation() != header.generation)
        {
            return Err(error(CallErrorCode::Stale));
        }
        let bytes = frame::encode_pcm(header, Self::media_format(), samples)
            .map_err(|_| error(CallErrorCode::InvalidRequest))?;
        let enqueued_at = Instant::now();
        let mut failed = Vec::new();
        for (id, m) in s.media.iter_mut().filter(|(_, m)| &m.identity == identity) {
            let producer_gap = m
                .last_enqueued_at
                .replace(enqueued_at)
                .map(|previous| enqueued_at.duration_since(previous));
            if m.frames
                .audio(
                    header.track_id,
                    header.generation,
                    ReceivedCallAudio {
                        bytes: bytes.clone(),
                        enqueued_at,
                        producer_gap,
                    },
                )
                .is_err()
            {
                failed.push(id.clone());
            }
        }
        for id in failed {
            if let Some(client) = s.media.get(&id).map(|m| m.client.clone()) {
                self.drop_client(s, &client);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "service/tests.rs"]
mod tests;
