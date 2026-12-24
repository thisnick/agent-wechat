use super::*;
use crate::{
    call_types::*,
    calls::service::{
        BackendAudioRequest, BackendOutcome, BackendRequest, BackendSink, CallBackend,
        CallServiceError, ControlConnection,
    },
    Core, Store,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::Digest;
use std::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::sync::{mpsc, oneshot};
use wechat_protocol::{protobuf as p, wire::SyncCommand, AccountState, DeviceProfile};

type FutureResult<T> = Pin<Box<dyn Future<Output = Result<T, CallServiceError>> + Send>>;
struct Attempt {
    request: IncomingRequest,
    reply: oneshot::Sender<IncomingPreparation>,
}
struct Cancellation {
    identity: CallIdentity,
    reply: oneshot::Sender<Result<IncomingCancellation, CallServiceError>>,
}
struct Backend {
    core: Weak<Core>,
    attempts: mpsc::UnboundedSender<Attempt>,
    prepared: AtomicUsize,
    cancellations: mpsc::UnboundedSender<Cancellation>,
    cancelled: AtomicUsize,
    stopped: AtomicUsize,
    audio: AtomicUsize,
    registration_mode: AtomicUsize,
    direct_video: std::sync::atomic::AtomicBool,
    actors: std::sync::Mutex<Vec<CallIdentity>>,
    last_registration: std::sync::Mutex<Option<IncomingRegistration>>,
}
impl Backend {
    fn install(&self, request: &IncomingRequest) -> bool {
        self.actors.lock().unwrap().push(request.identity.clone());
        request.registration.mark_registered()
    }
}
impl CallBackend for Backend {
    fn authority(&self, account: &str) -> Option<AccountAuthority> {
        Some(
            self.core
                .upgrade()?
                .cached_call_authority(account)?
                .authority()
                .clone(),
        )
    }
    fn capabilities(&self, _: &str) -> CallCapabilities {
        CallCapabilities {
            direct_audio: true,
            direct_video: self.direct_video.load(Ordering::Acquire),
            ..Default::default()
        }
    }
    fn incoming_supported(&self, _: &AccountAuthority, caller: &str) -> bool {
        caller == "synthetic_peer"
    }
    fn prepare_incoming(&self, request: IncomingRequest) -> FutureResult<IncomingPreparation> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        *self.last_registration.lock().unwrap() = Some(request.registration.clone());
        match self.registration_mode.load(Ordering::SeqCst) {
            1 => return Box::pin(async { Ok(IncomingPreparation::Ignored) }),
            2 => return Box::pin(async { Ok(IncomingPreparation::Ended) }),
            3 => {} // A constructed future is deliberately not installation.
            _ => {
                if !self.install(&request) {
                    return Box::pin(async { Ok(IncomingPreparation::Ignored) });
                }
            }
        }
        let (reply, result) = oneshot::channel();
        self.attempts
            .send(Attempt { request, reply })
            .unwrap_or_else(|_| panic!("fixture receiver"));
        Box::pin(async move { Ok(result.await.unwrap_or(IncomingPreparation::Uncertain)) })
    }
    fn cancel_incoming(
        &self,
        identity: CallIdentity,
        _note: Arc<IncomingNotification>,
    ) -> FutureResult<IncomingCancellation> {
        assert!(
            self.actors.lock().unwrap().contains(&identity),
            "cancellation preceded mailbox installation"
        );
        self.cancelled.fetch_add(1, Ordering::SeqCst);
        let (reply, received) = oneshot::channel();
        self.cancellations
            .send(Cancellation { identity, reply })
            .unwrap_or_else(|_| panic!("fixture cancellation receiver"));
        Box::pin(async move {
            received
                .await
                .unwrap_or(Ok(IncomingCancellation::Uncertain))
        })
    }
    fn submit(&self, _: BackendRequest, _: BackendSink) -> FutureResult<BackendOutcome> {
        Box::pin(async { Ok(BackendOutcome::Connected) })
    }
    fn send_audio(&self, request: BackendAudioRequest) -> FutureResult<()> {
        if !request.is_current() {
            return Box::pin(async { Err(CallServiceError(CallErrorCode::Stale)) });
        }
        self.audio.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn stop(&self, _: CallIdentity) -> FutureResult<BackendOutcome> {
        self.stopped.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(BackendOutcome::Uncertain) })
    }
}
struct Fixture {
    _temp: tempfile::TempDir,
    core: Arc<Core>,
    backend: Arc<Backend>,
    attempts: mpsc::UnboundedReceiver<Attempt>,
    cancellations: mpsc::UnboundedReceiver<Cancellation>,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let state = AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: [b"A".as_slice(), &[1u8; 15]].concat(),
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 1,
            own_username: "synthetic_self".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };
        core.save_state("one", &state).unwrap();
        assert!(core.call_authority("one").is_ok());
        let (attempts, receiver) = mpsc::unbounded_channel();
        let (cancellations, cancelled) = mpsc::unbounded_channel();
        let backend = Arc::new(Backend {
            core: Arc::downgrade(&core),
            attempts,
            prepared: AtomicUsize::new(0),
            cancellations,
            cancelled: AtomicUsize::new(0),
            stopped: AtomicUsize::new(0),
            audio: AtomicUsize::new(0),
            registration_mode: AtomicUsize::new(0),
            direct_video: std::sync::atomic::AtomicBool::new(false),
            actors: std::sync::Mutex::new(Vec::new()),
            last_registration: std::sync::Mutex::new(None),
        });
        Core::configure_calls(&core, backend.clone()).unwrap();
        Self {
            _temp: temp,
            core,
            backend,
            attempts: receiver,
            cancellations: cancelled,
        }
    }
    fn live(&self) {
        self.core
            .store
            .put_runtime("one", "history-caught-up", b"1")
            .unwrap();
    }
    fn stage(&self, batch: SyncBatch) -> String {
        let id = format!(
            "{:x}",
            sha2::Sha256::digest(serde_json::to_vec(&batch).unwrap())
        );
        self.core.commit_sync_batch("one", batch).unwrap();
        id
    }
    async fn client(&self, control: bool) -> ControlConnection {
        let mut client = self
            .core
            .call_service("one")
            .unwrap()
            .connect("one", "fixture", control)
            .await
            .unwrap();
        assert!(matches!(
            client.events.recv().await,
            Some(CallEvent::Hello { .. })
        ));
        client
    }
}
fn batch(room: u64, cancel: bool, room_type: u64, callee: &str) -> SyncBatch {
    batch_member(room, cancel, room_type, callee, 0)
}
fn batch_member(room: u64, cancel: bool, room_type: u64, callee: &str, member: u32) -> SyncBatch {
    let now = chrono::Utc::now().timestamp() as u64;
    batch_created(room, cancel, room_type, callee, member, now)
}
fn batch_created(
    room: u64,
    cancel: bool,
    room_type: u64,
    callee: &str,
    member: u32,
    created_at: u64,
) -> SyncBatch {
    let inner = if cancel {
        p::message(&[
            p::uint(1, room),
            p::uint(2, room + 1000),
            p::uint(3, u64::from(member)),
            p::uint(4, 2),
        ])
        .unwrap()
    } else {
        p::message(&[
            p::uint(1, room),
            p::uint(2, room + 1000),
            p::uint(3, u64::from(member)),
            p::uint(4, room_type),
            p::bytes(5, b"caller-open"),
            p::bytes(6, b"callee-open"),
            p::bytes(7, b"synthetic_peer"),
            p::bytes(8, callee.as_bytes()),
            p::bytes(10, b"wechat"),
            p::bytes(11, b"voip-2p"),
            p::uint(12, 7),
        ])
        .unwrap()
    };
    let conference =
        p::message(&[p::uint(1, if cancel { 3 } else { 2 }), p::bytes(2, &inner)]).unwrap();
    let carrier = p::message(&[p::bytes(if cancel { 2 } else { 6 }, &conference)]).unwrap();
    let child = if cancel { "cancel" } else { "invite" };
    let xml = format!(
        "<sysmsg type='ilinkvoip'><voipmt><{child}>{}</{child}></voipmt></sysmsg>",
        STANDARD.encode(carrier)
    );
    // Existing AddMessage field layout; outer sender is an opaque system carrier,
    // while the separate inner caller/recipient are independently validated.
    let payload = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::message(&[p::bytes(1, b"synthetic-system")]).unwrap()),
        p::bytes(3, &p::message(&[p::bytes(1, b"synthetic_self")]).unwrap()),
        p::uint(4, 10002),
        p::bytes(5, &p::message(&[p::bytes(1, xml.as_bytes())]).unwrap()),
        p::uint(6, 0),
        p::uint(7, 0),
        p::bytes(8, &p::buffer(&[])),
        p::uint(9, created_at),
        p::uint(12, room * 2 + u64::from(cancel)),
    ])
    .unwrap();
    SyncBatch {
        code: 0,
        flags: 0,
        cursor: vec![room as u8, u8::from(cancel)],
        commands: vec![SyncCommand { id: 5, payload }],
        continuation: false,
    }
}
async fn ready(
    f: &Fixture,
    client: &mut ControlConnection,
    scope: CallReadyScope,
) -> CallCommandStatus {
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Ready {
                request_id: uuid::Uuid::new_v4().to_string(),
                ready: true,
                format: CallAudioFormat::default(),
                video: None,
                scope: Some(scope),
            },
        )
        .await
        .unwrap();
    loop {
        if let Some(CallEvent::CommandResult { status, .. }) = client.events.recv().await {
            return status;
        }
    }
}
async fn offered(f: &Fixture) -> CallOffer {
    for _ in 0..100 {
        if let Some(offer) = f
            .core
            .call_service("one")
            .unwrap()
            .current("one", "fixture")
            .await
            .unwrap()
            .current_offer
        {
            return offer;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("offer deadline");
}

#[test]
fn invitations_ring_and_go_stale_like_the_official_clients() {
    assert_eq!(ring_limit(false), Duration::from_secs(58));
    assert_eq!(ring_limit(true), Duration::from_secs(45));
    // More than 60 seconds old is stale; up to five seconds ahead is skew.
    assert!(fresh_invitation(1_000, 1_060));
    assert!(!fresh_invitation(1_000, 1_061));
    assert!(fresh_invitation(1_005, 1_000));
    assert!(!fresh_invitation(1_006, 1_000));
}

#[tokio::test]
async fn invite_older_than_sixty_seconds_is_dropped_and_a_younger_one_offered() {
    let f = Fixture::new();
    f.live();
    let _observer = f.client(false).await;
    let service = f.core.call_service("one").unwrap();
    // Ages are read just before staging and kept well clear of the 60-second
    // boundary, so a slow runner cannot move either invitation across it.
    let now = || chrono::Utc::now().timestamp() as u64;
    f.stage(batch_created(43, false, 2, "synthetic_self", 0, now() - 70));
    let snapshot = service.current("one", "fixture").await.unwrap();
    assert!(snapshot.current_pending_offer.is_none());
    // An invitation sent 50 seconds ago is still fresh and is offered.
    f.stage(batch_created(44, false, 2, "synthetic_self", 0, now() - 50));
    let snapshot = service.current("one", "fixture").await.unwrap();
    let pending = snapshot.current_pending_offer.unwrap();
    assert_eq!(pending.phase, CallPendingPhase::WaitingForReady);
}

#[tokio::test]
async fn ring_decision_keeps_an_accepted_answer_ahead_of_the_ring_limit() {
    let mut f = Fixture::new();
    f.live();
    let mut owner = f.client(true).await;
    assert_eq!(
        ready(&f, &mut owner, CallReadyScope::All).await,
        CallCommandStatus::Accepted
    );
    f.stage(batch(46, false, 2, "synthetic_self"));
    let attempt = tokio::time::timeout(Duration::from_secs(1), f.attempts.recv())
        .await
        .unwrap()
        .unwrap();
    let authority = attempt.request.authority.clone();
    let identity = attempt.request.identity.clone();
    attempt.reply.send(IncomingPreparation::Acked).unwrap();
    let offer = offered(&f).await;
    let service = f.core.call_service("one").unwrap();
    assert_eq!(
        service.incoming_ring(&authority, &identity),
        IncomingRing::Ringing
    );
    // The broker accepts the Answer under its lock; the limit then passes
    // before the actor has seen that Answer. The actor must wait for it.
    let answer = CallCommand::Answer {
        request_id: "answer".into(),
        call_id: offer.call_id.clone(),
        expected_revision: offer.revision,
        camera_enabled: None,
        muted: None,
    };
    service.command(&owner.client_id, answer).await.unwrap();
    assert!(service.expire_incoming(&offer.call_id));
    assert_eq!(
        service.incoming_ring(&authority, &identity),
        IncomingRing::Claimed
    );
}

#[tokio::test]
async fn ring_decision_ends_an_unanswered_offer_at_its_ring_limit() {
    let mut f = Fixture::new();
    f.live();
    let mut owner = f.client(true).await;
    ready(&f, &mut owner, CallReadyScope::All).await;
    f.stage(batch(47, false, 2, "synthetic_self"));
    let attempt = tokio::time::timeout(Duration::from_secs(1), f.attempts.recv())
        .await
        .unwrap()
        .unwrap();
    let authority = attempt.request.authority.clone();
    let identity = attempt.request.identity.clone();
    attempt.reply.send(IncomingPreparation::Acked).unwrap();
    let offer = offered(&f).await;
    let service = f.core.call_service("one").unwrap();
    assert!(service.expire_incoming(&offer.call_id));
    // One reading decides: no Answer can be accepted any more either.
    assert_eq!(
        service.incoming_ring(&authority, &identity),
        IncomingRing::Expired
    );
    let answer = CallCommand::Answer {
        request_id: "late".into(),
        call_id: offer.call_id.clone(),
        expected_revision: offer.revision,
        camera_enabled: None,
        muted: None,
    };
    service.command(&owner.client_id, answer).await.unwrap();
    assert_eq!(
        service.incoming_ring(&authority, &identity),
        IncomingRing::Expired
    );
}

#[tokio::test]
async fn fresh_staged_invite_waits_for_ready_and_ack_independently_of_projection() {
    let mut f = Fixture::new();

    let old = f.core.call_authority("one").unwrap();
    let mut state = f.core.account_state("one").unwrap();
    state.session_key = vec![8; 16];
    f.core.save_state("one", &state).unwrap();
    assert!(!old.current());
    let catchup = batch(41, false, 2, "synthetic_self");
    let catchup_id = f.stage(catchup.clone());
    f.live();
    f.stage(catchup);
    assert_eq!(
        f.core
            .store
            .runtime("one", &format!("apply-origin:{catchup_id}"))
            .unwrap()
            .as_deref(),
        Some(b"catchup".as_slice())
    );
    assert!(f
        .core
        .call_service("one")
        .unwrap()
        .current("one", "fixture")
        .await
        .unwrap()
        .current_pending_offer
        .is_none());
    let _observer = f.client(false).await;
    f.stage(batch(39, false, 1, "synthetic_self"));
    f.stage(batch(40, false, 2, "other-self"));
    assert!(f
        .core
        .call_service("one")
        .unwrap()
        .current("one", "fixture")
        .await
        .unwrap()
        .current_pending_offer
        .is_none());
    let raw = batch(42, false, 2, "synthetic_self");
    let id = f.stage(raw.clone());
    let snapshot = f
        .core
        .call_service("one")
        .unwrap()
        .current("one", "fixture")
        .await
        .unwrap();
    let pending = snapshot.current_pending_offer.unwrap();
    assert_eq!(pending.phase, CallPendingPhase::WaitingForReady);
    assert!(snapshot.current_offer.is_none());
    assert!(!snapshot.availability.busy);
    assert_eq!(f.backend.prepared.load(Ordering::SeqCst), 0);
    f.stage(batch_member(42, true, 2, "synthetic_self", 99));
    let lease = f.core.call_authority("one").unwrap();
    let mut wrong_header =
        cancellation_note(&f, batch(42, true, 2, "synthetic_self"), lease.clone());
    wrong_header.header_from = "different-system".into();
    f.core
        .call_service("one")
        .unwrap()
        .ingest_incoming(wrong_header, Duration::from_secs(30));
    let mut wrong_recipient = cancellation_note(&f, batch(42, true, 2, "synthetic_self"), lease);
    wrong_recipient.own_username = "different-self".into();
    f.core
        .call_service("one")
        .unwrap()
        .ingest_incoming(wrong_recipient, Duration::from_secs(30));
    let stale = cancellation_note(&f, batch(42, true, 2, "synthetic_self"), old);
    f.core
        .call_service("one")
        .unwrap()
        .ingest_incoming(stale, Duration::from_secs(30));
    settle().await;
    assert_eq!(f.backend.cancelled.load(Ordering::SeqCst), 0);
    assert_eq!(f.backend.prepared.load(Ordering::SeqCst), 0);
    assert_eq!(
        f.core
            .call_service("one")
            .unwrap()
            .current("one", "fixture")
            .await
            .unwrap()
            .current_pending_offer
            .unwrap()
            .call_id,
        pending.call_id
    );
    let mut client = f.client(true).await;
    let guard = f.core.lock_account("one").await.unwrap();
    assert_eq!(
        ready(
            &f,
            &mut client,
            CallReadyScope::Offer {
                call_id: pending.call_id.clone(),
                expected_revision: pending.revision
            }
        )
        .await,
        CallCommandStatus::Accepted
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(20), f.attempts.recv())
            .await
            .is_err()
    );
    drop(guard);
    let attempt = tokio::time::timeout(Duration::from_secs(1), f.attempts.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(attempt.request.guard.is_current());
    let snapshot = f
        .core
        .call_service("one")
        .unwrap()
        .current("one", "fixture")
        .await
        .unwrap();
    assert!(snapshot.availability.busy);
    assert!(snapshot.current_offer.is_none());
    assert_eq!(
        snapshot.current_pending_offer.unwrap().phase,
        CallPendingPhase::Preparing
    );
    attempt.reply.send(IncomingPreparation::Acked).unwrap();
    let offer = offered(&f).await;
    assert_eq!(offer.call_id, pending.call_id);
    assert_eq!(offer.revision, 3);
    // Projection skips the call controls as handled and finishes their
    // batches; the call layer works from its own copy of each invite.
    assert_eq!(f.core.store.pending_sync_count("one").unwrap(), 0);
    assert_eq!(
        f.core
            .store
            .runtime("one", &format!("apply-origin:{id}"))
            .unwrap()
            .as_deref(),
        Some(b"live".as_slice())
    );
    f.stage(raw);
    assert_eq!(f.backend.prepared.load(Ordering::SeqCst), 1);

    f.core.disconnect("one").unwrap();
    f.stage(batch(44, false, 2, "synthetic_self"));
    assert_eq!(f.backend.prepared.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelled_candidate_scope_cannot_ack_its_replacement_or_outgoing_readiness() {
    let f = Fixture::new();
    f.live();
    let mut client = f.client(true).await;
    f.stage(batch(42, false, 2, "synthetic_self"));
    let first = f
        .core
        .call_service("one")
        .unwrap()
        .current("one", "fixture")
        .await
        .unwrap()
        .current_pending_offer
        .unwrap();
    f.stage(batch(42, true, 2, "synthetic_self"));
    f.stage(batch(43, false, 2, "synthetic_self"));
    assert_eq!(
        ready(
            &f,
            &mut client,
            CallReadyScope::Offer {
                call_id: first.call_id,
                expected_revision: first.revision
            }
        )
        .await,
        CallCommandStatus::Error
    );
    assert_eq!(
        ready(&f, &mut client, CallReadyScope::Outgoing).await,
        CallCommandStatus::Accepted
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(f.backend.prepared.load(Ordering::SeqCst), 0);
    let snapshot = f
        .core
        .call_service("one")
        .unwrap()
        .current("one", "fixture")
        .await
        .unwrap();
    assert!(!snapshot.availability.busy);
    assert_eq!(
        snapshot.current_pending_offer.unwrap().caller_id,
        "synthetic_peer"
    );
}

async fn next_cancellation(f: &mut Fixture) -> Cancellation {
    tokio::time::timeout(Duration::from_secs(1), f.cancellations.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn settle() {
    tokio::time::sleep(Duration::from_millis(20)).await;
}
fn cancellation_note(
    f: &Fixture,
    raw: SyncBatch,
    lease: CallAuthorityLease,
) -> IncomingNotification {
    let message =
        wechat_protocol::wire::decode_add_message(&raw.commands[0].payload, "synthetic_self")
            .unwrap();
    IncomingNotification {
        lease,
        receipt_id: uuid::Uuid::new_v4().to_string(),
        source_created_at: u64::from(message.created_at),
        received_at_unix_ms: chrono::Utc::now().timestamp_millis() as u64,
        own_username: "synthetic_self".into(),
        caller_username: String::new(),
        original_message: Arc::from(raw.commands[0].payload.clone()),
        control: IncomingControl::ILink(Box::new(
            wechat_protocol::calls::system_message::decode_system_control(&message)
                .unwrap()
                .unwrap(),
        )),
        core: Arc::downgrade(&f.core),
        header_from: message.from,
    }
}

#[tokio::test]
async fn cancellation_error_or_timeout_holds_slot_and_late_ignored_prepare_cannot_clear_it() {
    for timeout in [false, true] {
        let mut f = Fixture::new();
        f.live();
        let mut owner = f.client(true).await;
        ready(&f, &mut owner, CallReadyScope::All).await;
        f.stage(batch(42, false, 2, "synthetic_self"));
        let preparation = tokio::time::timeout(Duration::from_secs(1), f.attempts.recv())
            .await
            .unwrap()
            .unwrap();
        let guard = preparation.request.guard.clone();
        let identity = preparation.request.identity.clone();
        let authority = preparation.request.authority.clone();
        f.stage(batch(42, true, 2, "synthetic_self"));
        let classification = next_cancellation(&mut f).await;
        if timeout {
            tokio::time::sleep(Duration::from_millis(5100)).await;
            assert!(classification
                .reply
                .send(Ok(IncomingCancellation::Ended))
                .is_err());
        } else {
            classification
                .reply
                .send(Err(CallServiceError(CallErrorCode::InvalidRequest)))
                .unwrap();
        }
        settle().await;
        assert!(!guard.is_current());
        preparation
            .reply
            .send(IncomingPreparation::Ignored)
            .unwrap();
        settle().await;
        let snapshot = f
            .core
            .call_service("one")
            .unwrap()
            .current("one", "fixture")
            .await
            .unwrap();
        assert!(snapshot.availability.busy);
        assert!(snapshot.current_offer.is_none());
        // A stop request alone is not acknowledgement that the backend has
        // stopped. This fixture deliberately cannot confirm local closure.
        tokio::time::timeout(Duration::from_secs(1), async {
            while f.backend.stopped.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        f.core
            .call_service("one")
            .unwrap()
            .verified_incoming_terminal(&authority, &identity)
            .unwrap();
        let mut terminal_event = false;
        while let Ok(event) = owner.events.try_recv() {
            if let CallEvent::State { call } = event {
                if call.call_id == identity.call_id() && call.state == CallState::Ended {
                    assert!(!call.owned_by_this_client);
                    terminal_event = true;
                }
            }
        }
        assert!(terminal_event, "Unanswered offers need a terminal event");
        assert!(
            !f.core
                .call_service("one")
                .unwrap()
                .current("one", "fixture")
                .await
                .unwrap()
                .availability
                .busy
        );
    }
}

#[tokio::test]
async fn same_staging_turn_cancellation_waits_for_explicit_actor_registration() {
    let mut f = Fixture::new();
    f.live();
    let mut owner = f.client(true).await;
    ready(&f, &mut owner, CallReadyScope::All).await;
    let staging = f.core.lock_account("one").await.unwrap();
    f.stage(batch(42, false, 2, "synthetic_self"));
    f.stage(batch(42, true, 2, "synthetic_self"));
    settle().await;
    assert_eq!(f.backend.prepared.load(Ordering::SeqCst), 0);
    assert_eq!(f.backend.cancelled.load(Ordering::SeqCst), 0);
    drop(staging);
    let preparation = tokio::time::timeout(Duration::from_secs(1), f.attempts.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(preparation.request.registration.is_registered());
    let cancellation = next_cancellation(&mut f).await;
    assert_eq!(cancellation.identity, preparation.request.identity);
    cancellation
        .reply
        .send(Ok(IncomingCancellation::Ended))
        .unwrap();
    settle().await;
    preparation.reply.send(IncomingPreparation::Acked).unwrap();
    settle().await;
    let snapshot = f
        .core
        .call_service("one")
        .unwrap()
        .current("one", "fixture")
        .await
        .unwrap();
    assert!(!snapshot.availability.busy);
    assert!(snapshot.current_offer.is_none());
    assert_eq!(f.backend.stopped.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unregistered_synchronous_preparation_ignores_or_ends_without_false_cancel_uncertainty() {
    for mode in [1, 2] {
        let f = Fixture::new();
        f.live();
        f.backend.registration_mode.store(mode, Ordering::SeqCst);
        let mut owner = f.client(true).await;
        ready(&f, &mut owner, CallReadyScope::All).await;
        let staging = f.core.lock_account("one").await.unwrap();
        f.stage(batch(42, false, 2, "synthetic_self"));
        f.stage(batch(42, true, 2, "synthetic_self"));
        settle().await;
        assert_eq!(f.backend.cancelled.load(Ordering::SeqCst), 0);
        drop(staging);
        settle().await;
        let snapshot = f
            .core
            .call_service("one")
            .unwrap()
            .current("one", "fixture")
            .await
            .unwrap();
        assert!(!snapshot.availability.busy);
        assert!(snapshot.current_offer.is_none());
        assert_eq!(f.backend.prepared.load(Ordering::SeqCst), 1);
        assert_eq!(f.backend.cancelled.load(Ordering::SeqCst), 0);
        assert!(!f
            .backend
            .last_registration
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .mark_registered());
        assert_eq!(f.backend.stopped.load(Ordering::SeqCst), 0);
    }
}

fn legacy_batch(
    room: u32,
    key: u64,
    status: u32,
    invite_type: u32,
    created_at: u64,
    from: &str,
) -> SyncBatch {
    let xml = format!(
        "<voipinvitemsg><roomid>{room}</roomid><key>{key}</key><status>{status}</status><invite_type>{invite_type}</invite_type></voipinvitemsg>"
    );
    let payload = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::message(&[p::bytes(1, from.as_bytes())]).unwrap()),
        p::bytes(3, &p::message(&[p::bytes(1, b"synthetic_self")]).unwrap()),
        p::uint(4, crate::call_records::CALL_RECORD_TYPE as u64),
        p::bytes(5, &p::message(&[p::bytes(1, xml.as_bytes())]).unwrap()),
        p::uint(6, 0),
        p::uint(7, 0),
        p::bytes(8, &p::buffer(&[])),
        p::uint(9, created_at),
        p::uint(12, u64::from(room)),
    ])
    .unwrap();
    SyncBatch {
        code: 0,
        flags: 0,
        cursor: vec![(room & 0xff) as u8, invite_type as u8],
        commands: vec![SyncCommand { id: 5, payload }],
        continuation: false,
    }
}

#[tokio::test]
async fn legacy_voice_invite_stages_pending_offer_while_video_and_stale_are_ignored() {
    let mut f = Fixture::new();
    f.live();
    let mut owner = f.client(true).await;
    ready(&f, &mut owner, CallReadyScope::All).await;
    let now = chrono::Utc::now().timestamp() as u64;

    // Stale (>60s), video (invite_type=0), non-live (status=0), and chatroom are ignored.
    f.stage(legacy_batch(
        10,
        100,
        1,
        1,
        now.saturating_sub(120),
        "synthetic_peer",
    ));
    f.stage(legacy_batch(11, 101, 1, 0, now, "synthetic_peer"));
    f.stage(legacy_batch(12, 102, 0, 1, now, "synthetic_peer"));
    f.stage(legacy_batch(13, 103, 1, 1, now, "group@chatroom"));
    settle().await;
    assert_eq!(f.backend.prepared.load(Ordering::SeqCst), 0);

    // Fresh direct legacy voice invite prepares and offers normally.
    f.stage(legacy_batch(42, 9999, 1, 1, now, "synthetic_peer"));
    let preparation = tokio::time::timeout(Duration::from_secs(1), f.attempts.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        preparation.request.notification.caller_username,
        "synthetic_peer"
    );
    let legacy = preparation
        .request
        .notification
        .control
        .legacy()
        .expect("legacy invite payload");
    assert_eq!(legacy.room_id, 42);
    assert_eq!(legacy.room_key, 9999);
    preparation.reply.send(IncomingPreparation::Acked).unwrap();
    settle().await;
    let snapshot = f
        .core
        .call_service("one")
        .unwrap()
        .current("one", "fixture")
        .await
        .unwrap();
    let offer = snapshot.current_offer.expect("offered legacy call");
    assert_eq!(offer.caller_id, "synthetic_peer");
    assert_eq!(offer.call_type, CallType::Voice);
}
