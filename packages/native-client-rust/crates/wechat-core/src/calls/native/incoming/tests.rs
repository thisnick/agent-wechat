//! Account-free actor fixtures. Host responses follow the selected schemas;
//! Control fixtures keep AV unready. The separate generated-media fixture uses
//! only a synthetic host and a localhost UDP peer, without external transport.
use super::*;
use crate::{call_types::*, calls::service::ControlConnection, Store};
use std::sync::Condvar;
use wechat_protocol::{calls::app_frame::TaskFrame, AuthSnapshot, DeviceProfile};

mod active_hangup;
use active_hangup::check_exit;
mod av_before_roster;
mod media_loopback;
mod muted_join;
mod notifications;
mod replies;
mod ring_timeout;
mod unready_grace;
use replies::*;

const OWN: &str = "synthetic_self";
const PEER: &str = "synthetic_peer";
const ROOM: u64 = 7;
const ROOM_KEY: u64 = 9;
const PEER_MEMBER: u16 = 7;

#[derive(Clone, Copy)]
enum Case {
    Normal,
    OtherDevice,
    HoldAuth,
    HoldJoinedSync,
    ParkIncomingSync,
    ChangedMember,
    LostReject,
    HoldJoin,
    HoldJoinAndPoll,
    HoldReject,
    HoldChangedAck,
    HoldPreAuth,
    HoldJoinReply,
    LostOwnerExit,
    UnsupportedJoinMedia,
    /// Hold the ring-timeout Exit just before handoff.
    HoldTimeoutExit,
}
#[derive(Default)]
struct Gate {
    released: Mutex<bool>,
    changed: Condvar,
    entered: Notify,
}
impl Gate {
    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.changed.notify_all();
    }
    fn wait(&self) -> Result<()> {
        self.entered.notify_one();
        let (released, _) = self
            .changed
            .wait_timeout_while(
                self.released.lock().unwrap(),
                Duration::from_secs(30),
                |released| !*released,
            )
            .unwrap();
        ensure!(*released, "Synthetic Auth gate timed out");
        Ok(())
    }
}
struct Host {
    case: Case,
    video_mode: bool,
    ready_media: Option<ReadyMedia>,
    routes: Mutex<Vec<(CallHostRoute, Option<u32>)>>,
    gate: Gate,
    post_join_gate: Gate,
    sync_held: AtomicBool,
    hold_acked_poll: AtomicBool,
    hold_joined_poll: AtomicBool,
    reject_poll_gate: Gate,
    peer_end: AtomicU32,
    exits: Mutex<Vec<[u64; 3]>>, // member, reason and talk_fail of each Exit
    join_av_statuses: Mutex<Vec<u64>>,
    switch_av_statuses: Mutex<Vec<u64>>,
    live_sync_replies: Mutex<std::collections::VecDeque<Vec<u8>>>,
    live_sync_seen: Notify,
    join_av_override: Mutex<Option<Vec<u8>>>,
}
impl Host {
    fn with_video_mode(case: Case, ready_media: Option<ReadyMedia>, video_mode: bool) -> Arc<Self> {
        Arc::new(Self {
            case,
            video_mode,
            ready_media,
            routes: Mutex::new(vec![]),
            sync_held: AtomicBool::new(false),
            hold_acked_poll: AtomicBool::new(false),
            hold_joined_poll: AtomicBool::new(false),
            reject_poll_gate: Gate::default(),
            peer_end: AtomicU32::new(0),
            exits: Mutex::new(vec![]),
            join_av_statuses: Mutex::new(vec![]),
            switch_av_statuses: Mutex::new(vec![]),
            live_sync_replies: Mutex::new(std::collections::VecDeque::new()),
            live_sync_seen: Notify::new(),
            join_av_override: Mutex::new(None),
            gate: Gate::default(),
            post_join_gate: Gate::default(),
        })
    }
    fn own_member(&self) -> u16 {
        if matches!(self.case, Case::ChangedMember | Case::HoldChangedAck) {
            4
        } else {
            0
        }
    }
    fn seen(&self) -> Vec<(CallHostRoute, Option<u32>)> {
        self.routes.lock().unwrap().clone()
    }
    fn maybe_hold_before_handoff(
        &self,
        route: CallHostRoute,
        command: Option<u32>,
        joined: bool,
    ) -> Result<()> {
        if route == CallHostRoute::LiveSync
            && joined
            && matches!(self.case, Case::HoldJoinedSync | Case::HoldJoinAndPoll)
        {
            let first = !self.sync_held.swap(true, Ordering::AcqRel);
            if first && matches!(self.case, Case::HoldJoinedSync) {
                self.gate.wait()?;
            } else if first || matches!(self.case, Case::HoldJoinedSync) {
                self.post_join_gate.wait()?;
            }
        }
        if route == CallHostRoute::LiveSync
            && self.hold_acked_poll.load(Ordering::Acquire)
            && self
                .routes
                .lock()
                .unwrap()
                .iter()
                .any(|(route, _)| *route == CallHostRoute::LiveSync)
            && !self.sync_held.swap(true, Ordering::AcqRel)
        {
            self.reject_poll_gate.wait()?;
        }
        if route == CallHostRoute::Transfer
            && ((command == Some(3361)
                && matches!(self.case, Case::HoldJoin | Case::HoldJoinAndPoll))
                || (command == Some(3095) && matches!(self.case, Case::HoldReject))
                || (command == Some(3380) && matches!(self.case, Case::HoldTimeoutExit)))
        {
            self.gate.wait()?;
        }
        if route == CallHostRoute::RingingAck && matches!(self.case, Case::HoldChangedAck) {
            self.gate.wait()?;
        }
        if route == CallHostRoute::AppAuth && matches!(self.case, Case::HoldPreAuth) {
            self.gate.wait()?;
        }
        Ok(())
    }
}
impl TestCallIo for Host {
    fn parks_incoming_sync(&self) -> bool {
        matches!(self.case, Case::ParkIncomingSync)
    }
    fn incoming_sync_parked(&self) {
        self.gate.entered.notify_one();
    }

    fn call(
        &self,
        state: &mut AccountState,
        route: CallHostRoute,
        request: &[u8],
        handoff: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Vec<u8>> {
        let common = wechat_protocol::calls::signaling::CommonRequest::decode(request)?;
        ensure!(
            common.base_request.is_some() && common.unknown_fields.is_empty(),
            "Synthetic common shape"
        );
        let body = common.body.context("Synthetic common body")?;
        let fields = p::decode(&body)?;
        let command = if route == CallHostRoute::Transfer {
            Some(u32::try_from(p::scalar(&fields, 2)?)?)
        } else {
            None
        };
        let joined = self
            .routes
            .lock()
            .unwrap()
            .iter()
            .any(|(_, command)| *command == Some(3361));
        self.maybe_hold_before_handoff(route, command, joined)?;
        handoff()?;
        self.routes.lock().unwrap().push((route, command));
        if route == CallHostRoute::LiveSync
            && joined
            && self.hold_joined_poll.swap(false, Ordering::AcqRel)
        {
            self.post_join_gate.wait()?;
        }
        if route == CallHostRoute::Transfer
            && command == Some(3361)
            && matches!(self.case, Case::HoldJoinReply | Case::LostOwnerExit)
        {
            self.gate.wait()?;
        }
        if route == CallHostRoute::Transfer && command == Some(3361) {
            let frame = TaskFrame::decode(p::data(&fields, 5)?, 3361)?;
            let clear = wechat_protocol::calls::app_frame::lz4_decode(&frame.payload, 64 * 1024)?;
            let cloud = p::decode(&clear)?;
            let join = p::decode(p::data(&cloud, 2)?)?;
            self.join_av_statuses
                .lock()
                .unwrap()
                .push(p::scalar(&join, 6)?);
        }
        if route == CallHostRoute::Transfer && command == Some(3197) {
            let frame = TaskFrame::decode(p::data(&fields, 5)?, 3197)?;
            let clear = wechat_protocol::calls::app_frame::lz4_decode(&frame.payload, 64 * 1024)?;
            let cloud = p::decode(&clear)?;
            let switch_av = p::decode(p::data(&cloud, 2)?)?;
            self.switch_av_statuses
                .lock()
                .unwrap()
                .push(p::scalar(&switch_av, 6)?);
        }
        if route == CallHostRoute::Transfer && command == Some(3380) {
            let frame = TaskFrame::decode(p::data(&fields, 5)?, 3380)?;
            let clear = wechat_protocol::calls::app_frame::lz4_decode(&frame.payload, 64 * 1024)?;
            let cloud = p::decode(&clear)?;
            let exit = p::decode(p::data(&cloud, 2)?)?;
            let [member, reason, talk_fail] = [5, 6, 8].map(|n| p::scalar(&exit, n));
            self.exits
                .lock()
                .unwrap()
                .push([member?, reason?, talk_fail?]);
            if matches!(self.case, Case::LostOwnerExit) {
                bail!("Synthetic missing Exit receipt");
            }
        }
        state.cookie = vec![route.command() as u8];
        match route {
            CallHostRoute::AppAuth => {
                if matches!(self.case, Case::HoldAuth) {
                    self.gate.wait()?;
                }
                Ok(auth_reply())
            }
            CallHostRoute::RingingAck => Ok(ack_reply_with_media(
                if self.ready_media.is_some_and(|m| m.ack_preconnect) {
                    3
                } else {
                    self.own_member()
                },
                if matches!(self.case, Case::OtherDevice) {
                    1
                } else {
                    3
                },
                self.ready_media.filter(|m| m.ack_preconnect),
            )),
            CallHostRoute::LiveSync => {
                self.live_sync_seen.notify_waiters();
                if let Some(reply) = self.live_sync_replies.lock().unwrap().pop_front() {
                    Ok(reply)
                } else {
                    match self.peer_end.swap(0, Ordering::AcqRel) {
                        0 => Ok(host_reply(&p::bytes(2, b"cursor"))),
                        status => peer_left_reply(status),
                    }
                }
            }
            CallHostRoute::Transfer => match command {
                Some(3361) => {
                    let av_override = self.join_av_override.lock().unwrap().clone();
                    Ok(join_reply_with_media(
                        3,
                        self.ready_media,
                        self.video_mode,
                        matches!(self.case, Case::UnsupportedJoinMedia),
                        av_override.as_deref(),
                    ))
                }
                Some(3197) => Ok(wrapped_reply(
                    3197,
                    &p::message(&[p::uint(1, ROOM), p::uint(2, ROOM_KEY), p::uint(3, 3)])?,
                )),
                Some(3380) => {
                    let member = self.exits.lock().unwrap().last().map_or(3, |exit| exit[0]);
                    let reply = [p::uint(1, ROOM), p::uint(2, ROOM_KEY), p::uint(3, member)];
                    Ok(wrapped_reply(3380, &p::message(&reply)?))
                }
                Some(3095) if matches!(self.case, Case::LostReject) => {
                    bail!("Synthetic missing Reject receipt")
                }
                Some(3095) => Ok(wrapped_reply(
                    3095,
                    &p::message(&[p::uint(1, ROOM), p::uint(2, ROOM_KEY), p::bytes(3, &[])])?,
                )),
                _ => bail!("Unexpected synthetic transfer"),
            },
            _ => bail!("Unexpected synthetic host route"),
        }
    }
}
struct Fixture {
    _temp: tempfile::TempDir,
    core: Arc<Core>,
    backend: Arc<NativeCallBackend>,
    host: Arc<Host>,
}
impl Fixture {
    fn new(case: Case) -> Self {
        Self::with_media(case, None)
    }
    fn with_media(case: Case, ready_media: Option<ReadyMedia>) -> Self {
        Self::with_options(case, ready_media, false, None, None)
    }
    fn new_video(case: Case) -> Self {
        Self::with_options(case, None, true, None, None)
    }
    fn with_options(
        case: Case,
        ready_media: Option<ReadyMedia>,
        video_mode: bool,
        max_duration: Option<Duration>,
        peer_idle_timeout: Option<Duration>,
    ) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let mut snapshot = AuthSnapshot::default();
        snapshot.response = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 0)]).unwrap();
        let state = AccountState {
            schema: 1,
            device: DeviceProfile::generate("Synthetic Linux".into()).unwrap(),
            uin: 1,
            own_username: OWN.into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: snapshot,
            long_host: "synthetic-unused.weixin.qq.com".into(),
            short_host: "synthetic-unused.weixin.qq.com".into(),
        };
        core.save_state("one", &state).unwrap();
        assert!(core.call_authority("one").is_ok());
        let mut backend = NativeCallBackend::new(Arc::downgrade(&core));
        let inner = Arc::get_mut(&mut backend.inner).unwrap();
        inner.config.max_duration = max_duration.unwrap_or(Duration::from_secs(600));
        // Only the two-frame scenario deliberately stops replying to trigger a timeout.
        if let Some(idle) = peer_idle_timeout {
            inner.config.peer_idle_timeout = idle;
        } else if ready_media.is_some_and(|media| media.frames_per_packet == 2) {
            inner.config.peer_idle_timeout = Duration::from_secs(1);
        }
        let host = Host::with_video_mode(case, ready_media, video_mode);
        Arc::get_mut(&mut backend.inner).unwrap().test_io = Some(host.clone());
        let backend = Arc::new(backend);
        Core::configure_calls(&core, backend.clone()).unwrap();
        store.put_runtime("one", "history-caught-up", b"1").unwrap();
        Self {
            _temp: temp,
            core,
            backend,
            host,
        }
    }
    async fn client(&self) -> ControlConnection {
        let mut client = self
            .core
            .call_service("one")
            .unwrap()
            .connect("one", "fixture", true)
            .await
            .unwrap();
        assert!(matches!(
            client.events.recv().await,
            Some(CallEvent::Hello { .. })
        ));
        self.core
            .call_service("one")
            .unwrap()
            .command(
                &client.client_id,
                CallCommand::Ready {
                    request_id: "ready".into(),
                    ready: true,
                    format: CallAudioFormat::default(),
                    video: None,
                    scope: Some(CallReadyScope::All),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result(&mut client, "ready").await,
            CallCommandStatus::Accepted
        );
        client
    }
    async fn snapshot(&self) -> CallSnapshot {
        self.core
            .call_service("one")
            .unwrap()
            .current("one", "fixture")
            .await
            .unwrap()
    }
    async fn offer(&self) -> CallOffer {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(offer) = self.snapshot().await.current_offer {
                    return offer;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("native offer deadline")
    }
    async fn finished(&self) {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let done = self
                    .backend
                    .inner
                    .active
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|worker| *worker.done.lock().unwrap());
                let snapshot = self.snapshot().await;
                let terminal = match done {
                    Some(BackendOutcome::Ended) => !snapshot.availability.busy,
                    Some(BackendOutcome::Uncertain) => {
                        !snapshot.availability.busy
                            && self
                                .backend
                                .inner
                                .active
                                .lock()
                                .unwrap()
                                .as_ref()
                                .is_some_and(|worker| worker.locally_closed.load(Ordering::Acquire))
                    }
                    _ => false,
                };
                if terminal {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("native worker finish deadline");
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.host.gate.release();
        self.host.post_join_gate.release();
        self.host.reject_poll_gate.release();
        if let Some(worker) = self.backend.inner.active.lock().unwrap().clone() {
            worker.stop.store(true, Ordering::Release);
            let deadline = Instant::now() + Duration::from_secs(10);
            while worker.done.lock().unwrap().is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
async fn result(client: &mut ControlConnection, request: &str) -> CallCommandStatus {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match client.events.recv().await {
                Some(CallEvent::CommandResult {
                    request_id, status, ..
                }) if request_id == request => return status,
                Some(_) => {}
                None => panic!("control closed before native result"),
            }
        }
    })
    .await
    .expect("native command result deadline")
}

async fn owned_state(
    client: &mut ControlConnection,
    expected: CallState,
    revision: u32,
) -> CallView {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match client.events.recv().await {
                Some(CallEvent::State { call })
                    if call.state == expected && call.revision >= revision =>
                {
                    return call
                }
                Some(_) => {}
                None => panic!("control closed before native state"),
            }
        }
    })
    .await
    .expect("native owner state deadline")
}

#[tokio::test]
async fn incoming_call_can_answer_then_exit_without_media() {
    let f = Fixture::new(Case::HoldJoinedSync);
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;
    assert!(f.backend.capabilities("one").direct_audio);
    let initial = f.host.seen();
    assert_eq!(
        initial,
        [
            (CallHostRoute::AppAuth, None),
            (CallHostRoute::RingingAck, None)
        ]
    );
    assert!(!initial
        .iter()
        .any(|(route, _)| *route == CallHostRoute::Transfer));
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "answer".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "answer").await,
        CallCommandStatus::Accepted
    );
    let call = owned_state(&mut client, CallState::Connecting, offer.revision + 2).await;
    // A matching Cancel after Join must not retire or fence this owned call.
    tokio::time::timeout(Duration::from_secs(30), f.host.gate.entered.notified())
        .await
        .unwrap();
    assert_eq!(f.host.seen()[2], (CallHostRoute::Transfer, Some(3361)));
    f.stage(true, 3);
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
            if worker.incoming.as_ref().unwrap().cancellation_pending() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    f.host.gate.release();
    // Cancel fences the first poll; hold the next fresh poll before handoff so
    // Hangup exercises its own admission fence without depending on a sleep.
    tokio::time::timeout(
        Duration::from_secs(30),
        f.host.post_join_gate.entered.notified(),
    )
    .await
    .unwrap();
    assert!(!f
        .host
        .seen()
        .iter()
        .any(|(route, _)| *route == CallHostRoute::LiveSync));
    assert!(!f
        .core
        .store
        .call_action_records("one", &offer.call_id)
        .unwrap()
        .iter()
        .any(|action| action.route == CallHostRoute::LiveSync.command()));
    assert!(f.snapshot().await.availability.busy);
    assert!(f
        .backend
        .inner
        .active
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .done
        .lock()
        .unwrap()
        .is_none());
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "end".into(),
                call_id: call.call_id,
                expected_revision: call.revision,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "end").await,
        CallCommandStatus::Accepted
    );
    f.host.post_join_gate.release();
    f.finished().await;
    assert!(!f.snapshot().await.availability.busy);
    assert!(f.backend.capabilities("one").direct_audio);
    let seen = f.host.seen();
    assert_eq!(
        seen.iter()
            .filter(|(_, command)| *command == Some(3361))
            .count(),
        1
    );
    assert_eq!(
        seen.iter()
            .filter(|(_, command)| *command == Some(3380))
            .count(),
        1
    );
    assert!(!seen
        .iter()
        .any(|(route, _)| matches!(route, CallHostRoute::Invite | CallHostRoute::Cancel)));
    assert!(!f.core.store.has_unresolved_call("one").unwrap());
    let actions = f
        .core
        .store
        .call_action_records("one", &offer.call_id)
        .unwrap();
    assert_eq!(f.host.exits.lock().unwrap()[0][2], 1, "no media exchanged");
    assert!(!seen
        .iter()
        .any(|(route, _)| *route == CallHostRoute::LiveSync));
    assert_eq!(actions.len(), 4);
    assert!(actions.iter().all(|action| action.route != 9262
        && action.outcome == "received"
        && action.encrypted_request.is_some()
        && action.encrypted_reply.is_some()));
}

#[tokio::test]
async fn incoming_answer_interrupts_submitted_poll_and_joins_once() {
    let f = Fixture::new(Case::ParkIncomingSync);
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;
    tokio::time::timeout(
        FIRST_ANSWER_WINDOW + Duration::from_secs(30),
        f.host.gate.entered.notified(),
    )
    .await
    .unwrap();
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "answer".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "answer").await,
        CallCommandStatus::Accepted
    );
    let call = owned_state(&mut client, CallState::Connecting, offer.revision + 2).await;
    let records = f
        .core
        .store
        .call_action_records("one", &offer.call_id)
        .unwrap();
    assert_eq!(records.len(), 3);
    assert!(!records
        .iter()
        .any(|record| record.route == CallHostRoute::LiveSync.command()));
    assert_eq!(records[2].route, CallHostRoute::Transfer.command());
    assert_eq!(records[2].outcome, "received");
    assert_eq!(
        f.host
            .seen()
            .iter()
            .filter(|(_, command)| *command == Some(3361))
            .count(),
        1
    );
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "end".into(),
                call_id: call.call_id,
                expected_revision: call.revision,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "end").await,
        CallCommandStatus::Accepted
    );
    f.finished().await;
    assert!(!f.core.store.has_unresolved_call("one").unwrap());
}

#[tokio::test]
async fn cancellation_queued_during_auth_prevents_ack() {
    let f = Fixture::new(Case::HoldAuth);
    let _client = f.client().await;
    f.stage(false, 0);
    tokio::time::timeout(Duration::from_secs(30), f.host.gate.entered.notified())
        .await
        .unwrap();
    f.stage(true, 0);
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
            if worker.incoming.as_ref().unwrap().cancellation_pending() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    f.host.gate.release();
    f.finished().await;
    assert_eq!(f.host.seen(), [(CallHostRoute::AppAuth, None)]);
    assert!(!f.snapshot().await.availability.busy);
}

#[tokio::test]
async fn ack_other_device_terminal_never_publishes_offer_or_sends_exit() {
    let f = Fixture::new(Case::OtherDevice);
    let _client = f.client().await;
    f.stage(false, 0);
    f.finished().await;
    assert_eq!(
        f.host.seen(),
        [
            (CallHostRoute::AppAuth, None),
            (CallHostRoute::RingingAck, None)
        ]
    );
    assert!(!f.snapshot().await.availability.busy);
    assert!(f.snapshot().await.current_offer.is_none());
}

#[tokio::test]
async fn cancellation_uses_current_ack_member_and_preserves_original_notification() {
    let f = Fixture::new(Case::ChangedMember);
    let _client = f.client().await;
    f.stage(false, 0);
    let _offer = f.offer().await;
    f.stage(true, 0);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(f.snapshot().await.current_offer.is_some());
    f.stage(true, 4);
    f.finished().await;
    assert!(!f.snapshot().await.availability.busy);
    assert!(!f
        .host
        .seen()
        .iter()
        .any(|(route, _)| *route == CallHostRoute::Transfer));
}

#[tokio::test]
async fn explicit_reject_preserves_lost_reply_without_retry_or_a_live_session() {
    for (case, expected) in [
        (Case::Normal, CallCommandStatus::Accepted),
        (Case::LostReject, CallCommandStatus::Accepted),
    ] {
        let f = Fixture::new(case);
        f.host.hold_acked_poll.store(true, Ordering::Release);
        let mut client = f.client().await;
        f.stage(false, 0);
        let offer = f.offer().await;
        tokio::time::timeout(
            FIRST_ANSWER_WINDOW + Duration::from_secs(30),
            f.host.reject_poll_gate.entered.notified(),
        )
        .await
        .unwrap();
        let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
        let polls_before_reject = f
            .host
            .seen()
            .iter()
            .filter(|(route, _)| *route == CallHostRoute::LiveSync)
            .count();
        f.core
            .call_service("one")
            .unwrap()
            .command(
                &client.client_id,
                CallCommand::Reject {
                    request_id: "reject".into(),
                    call_id: offer.call_id.clone(),
                    expected_revision: offer.revision,
                },
            )
            .await
            .unwrap();
        assert_eq!(result(&mut client, "reject").await, expected);
        f.host.reject_poll_gate.release();
        // Starve the queued backend dispatch on this single-thread runtime.
        // The unsent poll must not retire the actor before Reject arrives.
        let deadline = Instant::now() + Duration::from_secs(2);
        while worker.done.lock().unwrap().is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            worker.done.lock().unwrap().is_none(),
            "accepted Reject lost its actor before backend dispatch"
        );
        f.finished().await;
        assert_eq!(
            f.host
                .seen()
                .iter()
                .filter(|(route, _)| *route == CallHostRoute::LiveSync)
                .count(),
            polls_before_reject
        );
        assert!(!f
            .core
            .store
            .call_action_records("one", &offer.call_id)
            .unwrap()
            .iter()
            .any(|record| record.route == CallHostRoute::LiveSync.command()));
        let snapshot = f.snapshot().await;
        assert!(!snapshot.availability.busy);
        if matches!(case, Case::LostReject) {
            owned_state(&mut client, CallState::Uncertain, 0).await;
        }
        assert_eq!(
            f.host
                .seen()
                .iter()
                .filter(|(_, command)| *command == Some(3095))
                .count(),
            1
        );
    }
}

async fn held_owner_action_with_cancel(case: Case, member: u32) {
    let f = Fixture::new(case);
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;
    let rejecting = matches!(case, Case::HoldReject);
    let command = if rejecting {
        CallCommand::Reject {
            request_id: "owner".into(),
            call_id: offer.call_id.clone(),
            expected_revision: offer.revision,
        }
    } else {
        CallCommand::Answer {
            request_id: "owner".into(),
            call_id: offer.call_id.clone(),
            expected_revision: offer.revision,
            camera_enabled: None,
            muted: None,
        }
    };
    f.core
        .call_service("one")
        .unwrap()
        .command(&client.client_id, command)
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "owner").await,
        CallCommandStatus::Accepted
    );
    tokio::time::timeout(Duration::from_secs(30), f.host.gate.entered.notified())
        .await
        .unwrap();
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
    // Exercise a raw control already admitted during member cutover. The
    // broker separately rejects newly unmatched notes once it enters Ending.
    let polls_before_stop = f
        .host
        .seen()
        .iter()
        .filter(|(route, _)| *route == CallHostRoute::LiveSync)
        .count();
    let mut cancelling = f
        .backend
        .cancel_incoming(worker.identity.clone(), f.cancellation(member));
    assert!(cancelling
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        .is_pending());
    assert_eq!(
        worker.incoming.as_ref().unwrap().cancellation_pending(),
        member == 0
    );
    f.host.gate.release();
    let disposition = tokio::time::timeout(Duration::from_secs(30), cancelling)
        .await
        .unwrap()
        .unwrap();
    if member == 0 {
        assert_eq!(disposition, IncomingCancellation::Ended);
    } else {
        assert_eq!(disposition, IncomingCancellation::Ignored);
    }
    if member != 0 && !rejecting {
        let call = owned_state(&mut client, CallState::Connecting, offer.revision + 2).await;
        assert!(f.snapshot().await.availability.busy);
        assert!(worker.done.lock().unwrap().is_none());
        if matches!(case, Case::HoldJoinAndPoll) {
            tokio::time::timeout(
                Duration::from_secs(30),
                f.host.post_join_gate.entered.notified(),
            )
            .await
            .unwrap();
        }
        f.core
            .call_service("one")
            .unwrap()
            .command(
                &client.client_id,
                CallCommand::Hangup {
                    request_id: "end".into(),
                    call_id: call.call_id,
                    expected_revision: call.revision,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result(&mut client, "end").await,
            CallCommandStatus::Accepted
        );
        if matches!(case, Case::HoldJoinAndPoll) {
            assert!(!worker.stop.load(Ordering::Acquire));
            f.host.post_join_gate.release();
            // Keep the single-thread Tokio runtime from polling the queued
            // backend stop. The actor must observe the accepted owner Hangup
            // when its unsent poll loses admission, before that task runs.
            let deadline = Instant::now() + Duration::from_secs(2);
            while worker.done.lock().unwrap().is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(matches!(
                *worker.done.lock().unwrap(),
                Some(BackendOutcome::Ended)
            ));
        }
    }
    f.finished().await;
    assert!(!f.snapshot().await.availability.busy);
    let operation = if rejecting { 3095 } else { 3361 };
    assert_eq!(
        f.host
            .seen()
            .iter()
            .filter(|(_, command)| *command == Some(operation))
            .count(),
        usize::from(member != 0)
    );
    assert_eq!(
        f.host
            .seen()
            .iter()
            .filter(|(_, command)| *command == Some(3380))
            .count(),
        usize::from(member != 0 && !rejecting)
    );
    if matches!(case, Case::HoldJoinAndPoll) {
        assert!(!f
            .core
            .store
            .call_action_records("one", &offer.call_id)
            .unwrap()
            .iter()
            .any(|record| record.route == CallHostRoute::LiveSync.command()));
        assert_eq!(
            f.host
                .seen()
                .iter()
                .filter(|(route, _)| *route == CallHostRoute::LiveSync)
                .count(),
            polls_before_stop
        );
    }
    assert!(!f.core.store.has_unresolved_call("one").unwrap());
    // Pre-submit fencing (`CallRpcNotSubmitted`) never sent the Transfer, so the
    // cached AppSession must stay intact for the next call.
    assert!(f
        .backend
        .inner
        .app_sessions
        .lock()
        .unwrap()
        .contains_key("one"));
}

#[tokio::test]
async fn incoming_join_unsupported_media_preserves_cached_app_session() {
    let f = Fixture::new(Case::UnsupportedJoinMedia);
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "answer-unsupported".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "answer-unsupported").await,
        CallCommandStatus::Accepted
    );
    f.finished().await;
    assert_eq!(
        f.host.seen(),
        [
            (CallHostRoute::AppAuth, None),
            (CallHostRoute::RingingAck, None),
            (CallHostRoute::Transfer, Some(3361)),
            (CallHostRoute::Transfer, Some(3380)),
        ]
    );
    assert!(!f.core.store.has_unresolved_call("one").unwrap());
    assert!(f
        .backend
        .inner
        .app_sessions
        .lock()
        .unwrap()
        .contains_key("one"));
}

#[tokio::test]
async fn foreign_member_cancel_does_not_interrupt_unsent_join() {
    held_owner_action_with_cancel(Case::HoldJoinAndPoll, 9).await;
}

#[tokio::test]
async fn foreign_member_cancel_does_not_interrupt_unsent_reject() {
    held_owner_action_with_cancel(Case::HoldReject, 9).await;
}

#[tokio::test]
async fn current_member_cancel_prevents_join_submission() {
    held_owner_action_with_cancel(Case::HoldJoin, 0).await;
}

#[tokio::test]
async fn current_member_cancel_prevents_reject_submission() {
    held_owner_action_with_cancel(Case::HoldReject, 0).await;
}

#[tokio::test]
async fn future_member_cancel_waits_for_authenticated_ack_binding() {
    let f = Fixture::new(Case::HoldChangedAck);
    let _client = f.client().await;
    f.stage(false, 0);
    tokio::time::timeout(Duration::from_secs(30), f.host.gate.entered.notified())
        .await
        .unwrap();
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
    f.stage(true, 4);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!worker.incoming.as_ref().unwrap().cancellation_pending());
    assert!(worker.done.lock().unwrap().is_none());
    assert!(f.snapshot().await.current_offer.is_none());
    f.host.gate.release();
    f.finished().await;
    assert_eq!(
        f.host.seen(),
        [
            (CallHostRoute::AppAuth, None),
            (CallHostRoute::RingingAck, None)
        ]
    );
    assert!(!f.snapshot().await.availability.busy);
}

#[tokio::test]
async fn foreign_member_cancel_does_not_spend_pre_auth_preparation() {
    let f = Fixture::new(Case::HoldPreAuth);
    let _client = f.client().await;
    f.stage(false, 0);
    tokio::time::timeout(Duration::from_secs(30), f.host.gate.entered.notified())
        .await
        .unwrap();
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
    let mut cancelling = f
        .backend
        .cancel_incoming(worker.identity.clone(), f.cancellation(9));
    assert!(cancelling
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        .is_pending());
    assert!(!worker.incoming.as_ref().unwrap().cancellation_pending());
    f.host.gate.release();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(30), cancelling)
            .await
            .unwrap()
            .unwrap(),
        IncomingCancellation::Ignored
    );
    let _offer = f.offer().await;
    f.stage(true, 0);
    f.finished().await;
    assert!(!f.snapshot().await.availability.busy);
    let routes = f.host.seen();
    for route in [CallHostRoute::AppAuth, CallHostRoute::RingingAck] {
        assert_eq!(routes.iter().filter(|(seen, _)| *seen == route).count(), 1);
    }
    assert!(!routes
        .iter()
        .any(|(route, _)| *route == CallHostRoute::Transfer));
}

#[tokio::test]
async fn unknown_cancel_fields_fence_even_a_foreign_member() {
    let f = Fixture::new(Case::Normal);
    let (mailbox, _) = Mailbox::new(ROOM, ROOM_KEY, 0);
    let mut note = f.cancellation(9);
    assert!(!mailbox.fences_submission(&note));
    Arc::get_mut(&mut note)
        .unwrap()
        .control
        .ilink_mut()
        .unwrap()
        .conference
        .unknown_fields = p::decode(&p::uint(99, 1)).unwrap();
    assert!(mailbox.fences_submission(&note));
}

#[derive(Clone, Copy)]
enum JoinReplyChange {
    Disconnect,
    DisconnectAndFence,
    Uncertain,
    UncertainThenDisconnect,
}

async fn held_join_reply_change(case: Case, change: JoinReplyChange) {
    let f = Fixture::new(case);
    let mut client = f.client().await;
    let mut observer = f
        .core
        .call_service("one")
        .unwrap()
        .connect("one", "observer", false)
        .await
        .unwrap();
    f.stage(false, 0);
    let offer = f.offer().await;
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "answer".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "answer").await,
        CallCommandStatus::Accepted
    );
    tokio::time::timeout(Duration::from_secs(30), f.host.gate.entered.notified())
        .await
        .unwrap();
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
    assert!(f
        .host
        .seen()
        .iter()
        .any(|(_, command)| *command == Some(3361)));
    if matches!(
        change,
        JoinReplyChange::Uncertain | JoinReplyChange::UncertainThenDisconnect
    ) {
        f.core
            .call_service("one")
            .unwrap()
            .incoming_uncertain(worker.lease.authority(), &worker.identity)
            .unwrap();
    }
    if !matches!(change, JoinReplyChange::Uncertain) {
        f.core
            .call_service("one")
            .unwrap()
            .disconnect(&client.client_id)
            .await;
    }
    if matches!(change, JoinReplyChange::DisconnectAndFence) {
        f.core.fence_call_authority("one");
    }
    f.host.gate.release();
    f.finished().await;
    let cleanup = matches!(change, JoinReplyChange::Disconnect);
    let confirmed = cleanup && !matches!(case, Case::LostOwnerExit);
    let outcome = *worker.done.lock().unwrap();
    assert!(if confirmed {
        matches!(outcome, Some(BackendOutcome::Ended))
    } else {
        matches!(outcome, Some(BackendOutcome::Uncertain))
    });
    assert!(!f.snapshot().await.availability.busy);
    let seen = f.host.seen();
    assert_eq!(
        seen.iter()
            .filter(|(_, operation)| *operation == Some(3361))
            .count(),
        1
    );
    assert_eq!(
        seen.iter()
            .filter(|(_, operation)| *operation == Some(3380))
            .count(),
        usize::from(cleanup)
    );
    assert_eq!(
        f.host.exits.lock().unwrap().as_slice(),
        if cleanup { &[[3, 1, 1]][..] } else { &[][..] }
    );
    assert_eq!(
        worker.metrics.rx_delivered_frames.load(Ordering::Acquire),
        0
    );
    assert_eq!(
        worker
            .metrics
            .tx_submitted_datagrams
            .load(Ordering::Acquire),
        0
    );
    assert_eq!(worker.metrics.tx_enqueued_frames.load(Ordering::Acquire), 0);
    while let Ok(event) = observer.events.try_recv() {
        assert!(!matches!(&event, CallEvent::State { call } if call.state == CallState::Connected));
        assert!(!matches!(event, CallEvent::TrackAdded { .. }));
    }
    let records = f
        .core
        .store
        .call_action_records("one", &offer.call_id)
        .unwrap();
    assert!(records
        .iter()
        .any(|record| record.route == 11421 && record.encrypted_reply.is_some()));
    assert!(!f.core.store.has_unresolved_call("one").unwrap());
    let status = f
        .core
        .store
        .call_session_status("one", &offer.call_id)
        .unwrap()
        .unwrap();
    assert!(status.local_closed);
    assert_eq!(status.remote_terminal_confirmed, confirmed);
}

#[tokio::test]
async fn owner_disconnect_after_join_handoff_exits_once_with_returned_member() {
    // A lost owner cannot resume the in-flight Answer. Cleanup still uses only
    // the received Join's known identity and never starts media.
    held_join_reply_change(Case::HoldJoinReply, JoinReplyChange::Disconnect).await;
}

#[tokio::test]
async fn lost_owner_cleanup_failure_keeps_unknown_without_retry() {
    held_join_reply_change(Case::LostOwnerExit, JoinReplyChange::Disconnect).await;
}

#[tokio::test]
async fn owner_disconnect_and_revoked_authority_never_submits_cleanup() {
    held_join_reply_change(Case::HoldJoinReply, JoinReplyChange::DisconnectAndFence).await;
}

#[tokio::test]
async fn same_authority_uncertainty_without_owner_loss_never_submits_cleanup() {
    held_join_reply_change(Case::HoldJoinReply, JoinReplyChange::Uncertain).await;
}

#[tokio::test]
async fn later_owner_loss_does_not_clear_preexisting_uncertainty() {
    held_join_reply_change(
        Case::HoldJoinReply,
        JoinReplyChange::UncertainThenDisconnect,
    )
    .await;
}

#[tokio::test]
async fn incoming_video_answer_camera_off_joins_with_video_bit_then_switches_av_on_first_frame() {
    let f = Fixture::new_video(Case::Normal);
    let mut client = f.client().await;
    f.stage(false, 0);
    let offer = f.offer().await;
    assert_eq!(offer.call_type, CallType::Video);
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "answer-cam-off".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                camera_enabled: Some(false),
                muted: Some(false),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "answer-cam-off").await,
        CallCommandStatus::Accepted
    );

    // Wait until Join(3361) completes.
    let deadline = Instant::now() + Duration::from_secs(30);
    while f.host.join_av_statuses.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "timed out waiting for Join");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Join must advertise av_status = 3 so the relay forwards initial IRequests,
    // while keeping local camera capture/send disabled.
    assert_eq!(f.host.join_av_statuses.lock().unwrap().as_slice(), &[3]);
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
    assert!(!worker.camera_enabled.load(Ordering::Acquire));
    assert!(worker.initial_camera_off_pending.load(Ordering::Acquire));
    assert!(f.host.switch_av_statuses.lock().unwrap().is_empty());

    // Simulate the first decoded/passthrough inbound video frame arriving.
    worker.rx_video_keyframe_seen.store(true, Ordering::Release);
    let sw_deadline = Instant::now() + Duration::from_secs(30);
    while f.host.switch_av_statuses.lock().unwrap().is_empty()
        || worker.initial_camera_off_pending.load(Ordering::Acquire)
    {
        assert!(
            Instant::now() < sw_deadline,
            "timed out waiting for deferred SwitchAV(camera=false)"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(f.host.switch_av_statuses.lock().unwrap().as_slice(), &[1]);
    assert!(!worker.initial_camera_off_pending.load(Ordering::Acquire));

    // Cleanly hang up the joined call.
    let rev = f.snapshot().await.current_call.unwrap().revision;
    f.core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "hangup".into(),
                call_id: offer.call_id,
                expected_revision: rev,
            },
        )
        .await
        .unwrap();
    f.finished().await;
}

#[tokio::test]
async fn deferred_initial_camera_off_extends_grace_while_packets_arrive_and_cancels_on_toggle() {
    let f = Fixture::new_video(Case::Normal);
    let _client = f.client().await;
    f.stage(false, 0);
    let _offer = f.offer().await;
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();

    assert!(!worker.initial_camera_off_due());
    worker.schedule_initial_camera_off();
    // Before media arms the grace window, not due yet.
    assert!(!worker.initial_camera_off_due());
    worker.arm_initial_camera_off(Duration::from_millis(20), Duration::from_millis(80));
    // While inbound video packets are arriving without a keyframe yet, the
    // shorter idle grace does not fire SwitchAV prematurely.
    worker.rx_video_packets_seen.store(true, Ordering::Release);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!worker.initial_camera_off_due());

    // A mute-only DirectCommand during the startup grace preserves wire camera=true
    // and keeps `initial_camera_off_pending` armed.
    let (reply_tx, reply_rx) = oneshot::channel();
    worker
        .direct_commands
        .lock()
        .unwrap()
        .push_back(DirectCommand {
            sets_camera: false,
            reply: reply_tx,
        });
    let mut sent_cameras = Vec::new();
    drain_direct_switch_av(&worker, &mut |cam| {
        sent_cameras.push(cam);
        Ok(())
    })
    .unwrap();
    assert_eq!(sent_cameras, vec![true]);
    assert!(reply_rx.await.unwrap().is_ok());
    assert!(worker.initial_camera_off_pending.load(Ordering::Acquire));

    // Once recovery_deadline elapses, deferred SwitchAV becomes due.
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(worker.initial_camera_off_due());

    // A transient CallRpcNotSubmitted keeps deferred camera-off armed for retry.
    drain_direct_switch_av(&worker, &mut |cam| {
        sent_cameras.push(cam);
        Err(CallRpcNotSubmitted.into())
    })
    .unwrap();
    assert_eq!(sent_cameras, vec![true, false]);
    assert!(worker.initial_camera_off_pending.load(Ordering::Acquire));

    // A real post-handoff failure clears pending (no blind retry) and keeps the
    // active call running instead of propagating an actor-terminating error.
    drain_direct_switch_av(&worker, &mut |_| {
        Err(anyhow::anyhow!("synthetic post-handoff SwitchAV failure"))
    })
    .unwrap();
    assert!(!worker.initial_camera_off_pending.load(Ordering::Acquire));

    // Explicit camera toggle cancels a pending deferred SwitchAV.
    worker.schedule_initial_camera_off();
    worker.rx_video_keyframe_seen.store(true, Ordering::Release);
    assert!(worker.initial_camera_off_due());
    worker.cancel_initial_camera_off();
    assert!(!worker.initial_camera_off_due());

    // Cancel the synthetic offer cleanly before dropping the fixture.
    f.stage(true, 0);
    f.finished().await;
}
