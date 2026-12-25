//! Bounded listener reconnect grace (`UNREADY_GRACE`) for acknowledged direct
//! incoming offers. Uses deterministic host gates and `UnreadyGrace::expire`
//! instead of sleeping through wall-clock thresholds.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::sync::atomic::AtomicUsize;

const LONG_RING: Duration = Duration::from_secs(600);
const ROOM_2: u64 = 8;
const ROOM_KEY_2: u64 = 10;
const PEER_2: &str = "synthetic_peer_2";

#[derive(Clone, Copy, PartialEq, Eq)]
enum GraceMode {
    Normal,
    /// Hold `RingingAck` right after `handoff()` while its reply is in flight.
    HoldAckReply,
    /// Hold the first pre-answer `LiveSync` right before `handoff()`.
    HoldBeforeHandoff,
    /// Hold Poll #1 before `handoff()`, then pause after `handoff()` refuses
    /// so a queued `Answer` is present before `Actor::poll()` drains commands.
    HoldBeforeHandoffThenPauseRefusal,
    /// Hold the first pre-answer `LiveSync` right after `handoff()` so its
    /// reply lands when no listener is ready, reaching the between-polls check.
    HoldAfterHandoff,
    /// Park the pre-answer `LiveSync` indefinitely until `Mailbox::interrupted`.
    ParkIncomingSync,
}

struct RoomSpec {
    room: u64,
    room_key: u64,
    peer: &'static str,
    peer_openid: &'static [u8],
}

impl RoomSpec {
    const FIRST: Self = Self {
        room: ROOM,
        room_key: ROOM_KEY,
        peer: PEER,
        peer_openid: b"peer-open",
    };
    const SECOND: Self = Self {
        room: ROOM_2,
        room_key: ROOM_KEY_2,
        peer: PEER_2,
        peer_openid: b"peer-2-open",
    };
}

struct GraceHost {
    mode: GraceMode,
    active_room: Mutex<RoomSpec>,
    gate: Gate,
    after_refused_gate: Gate,
    sync_held: AtomicBool,
    parked_syncs: AtomicUsize,
    routes: Mutex<Vec<(CallHostRoute, Option<u32>)>>,
    exits: Mutex<Vec<[u64; 3]>>,
}

impl GraceHost {
    fn new(mode: GraceMode) -> Arc<Self> {
        Arc::new(Self {
            mode,
            active_room: Mutex::new(RoomSpec::FIRST),
            gate: Gate::default(),
            after_refused_gate: Gate::default(),
            sync_held: AtomicBool::new(false),
            parked_syncs: AtomicUsize::new(0),
            routes: Mutex::new(vec![]),
            exits: Mutex::new(vec![]),
        })
    }

    fn set_room(&self, spec: RoomSpec) {
        *self.active_room.lock().unwrap() = spec;
    }

    fn live_sync_count(&self) -> usize {
        self.routes
            .lock()
            .unwrap()
            .iter()
            .filter(|(route, _)| *route == CallHostRoute::LiveSync)
            .count()
    }

    fn ack_count(&self) -> usize {
        self.routes
            .lock()
            .unwrap()
            .iter()
            .filter(|(route, _)| *route == CallHostRoute::RingingAck)
            .count()
    }

    fn transfers(&self) -> Vec<Option<u32>> {
        self.routes
            .lock()
            .unwrap()
            .iter()
            .filter(|(route, _)| *route == CallHostRoute::Transfer)
            .map(|(_, cmd)| *cmd)
            .collect()
    }
}

impl TestCallIo for GraceHost {
    fn parks_incoming_sync(&self) -> bool {
        self.mode == GraceMode::ParkIncomingSync
    }

    fn incoming_sync_parked(&self) {
        self.parked_syncs.fetch_add(1, Ordering::AcqRel);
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
            .any(|(_, cmd)| *cmd == Some(3361));
        if route == CallHostRoute::LiveSync
            && !joined
            && matches!(
                self.mode,
                GraceMode::HoldBeforeHandoff | GraceMode::HoldBeforeHandoffThenPauseRefusal
            )
            && !self.sync_held.swap(true, Ordering::AcqRel)
        {
            self.gate.wait()?;
            if self.mode == GraceMode::HoldBeforeHandoffThenPauseRefusal {
                let err = handoff().expect_err("expected handoff refusal while unready");
                self.after_refused_gate.wait()?;
                return Err(err);
            }
        }
        handoff()?;
        self.routes.lock().unwrap().push((route, command));
        if route == CallHostRoute::RingingAck && self.mode == GraceMode::HoldAckReply {
            self.gate.wait()?;
        }
        if route == CallHostRoute::LiveSync
            && !joined
            && self.mode == GraceMode::HoldAfterHandoff
            && !self.sync_held.swap(true, Ordering::AcqRel)
        {
            self.gate.wait()?;
        }
        if route == CallHostRoute::Transfer && command == Some(3380) {
            let frame = TaskFrame::decode(p::data(&fields, 5)?, 3380)?;
            let clear = wechat_protocol::calls::app_frame::lz4_decode(&frame.payload, 64 * 1024)?;
            let cloud = p::decode(&clear)?;
            let exit = p::decode(p::data(&cloud, 2)?)?;
            let [member_id, reason, talk_fail] = [5, 6, 8].map(|n| p::scalar(&exit, n));
            self.exits
                .lock()
                .unwrap()
                .push([member_id?, reason?, talk_fail?]);
        }
        state.cookie = vec![route.command() as u8];
        let (room, room_key, peer, peer_openid) = {
            let spec = self.active_room.lock().unwrap();
            (spec.room, spec.room_key, spec.peer, spec.peer_openid)
        };
        match route {
            CallHostRoute::AppAuth => Ok(auth_reply()),
            CallHostRoute::RingingAck => Ok(host_reply(&p::bytes(
                1,
                &p::message(&[
                    p::uint(1, room),
                    p::uint(2, room_key),
                    p::uint(3, 0),
                    p::uint(4, 99),
                    p::bytes(5, b"ack-cursor"),
                    p::bytes(6, &p::message(&[p::uint(1, 0), p::bytes(3, b"")])?),
                    p::bytes(7, &p::uint(14, 0)),
                ])?,
            ))),
            CallHostRoute::LiveSync => Ok(host_reply(&p::bytes(2, b"cursor"))),
            CallHostRoute::Transfer => match command {
                Some(3361) => {
                    let members = p::message(&[
                        p::uint(1, 2),
                        p::bytes(2, &member(OWN, b"self-open", 3, 1)),
                        p::bytes(2, &member(peer, peer_openid, PEER_MEMBER, 1)),
                    ])?;
                    let engine = p::message(&[
                        p::uint(5, 17),
                        p::uint(6, (2 << 8) | 6),
                        p::uint(7, 0x800000),
                    ])?;
                    let channel = p::message(&[p::uint(1, 2), p::uint(2, 3)])?;
                    let capabilities = p::message(&[
                        p::uint(1, 1),
                        p::bytes(
                            2,
                            &p::message(&[p::bytes(1, &engine), p::bytes(2, &channel)])?,
                        ),
                    ])?;
                    let endpoint = SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 6000));
                    let address = p::message(&[
                        p::bytes(1, endpoint.ip().to_string().as_bytes()),
                        p::uint(2, u64::from(endpoint.port())),
                    ])?;
                    let strategy = p::message(&[
                        p::bytes(10, &[7; 32]),
                        p::bytes(13, &capabilities),
                        p::uint(14, 0),
                        p::bytes(15, &p::message(&[p::uint(1, 1), p::bytes(4, &address)])?),
                    ])?;
                    // Signaling-only voice fixture without a UDP peer uses
                    // unsupported av_status=4 so media_ready() stays false.
                    let av = p::message(&[
                        p::uint(3, 1),
                        p::bytes(4, &p::message(&[p::uint(1, 3), p::uint(2, 4)])?),
                        p::bytes(
                            4,
                            &p::message(&[p::uint(1, u64::from(PEER_MEMBER)), p::uint(2, 4)])?,
                        ),
                    ])?;
                    Ok(wrapped_reply(
                        3361,
                        &p::message(&[
                            p::uint(1, room),
                            p::uint(2, room_key),
                            p::uint(3, 3),
                            p::bytes(4, &strategy),
                            p::uint(8, 2),
                            p::bytes(9, &av),
                            p::uint(11, 99),
                            p::bytes(12, b"join-cursor"),
                            p::bytes(13, &members),
                        ])?,
                    ))
                }
                Some(3380) => {
                    let member_id = self.exits.lock().unwrap().last().map_or(3, |exit| exit[0]);
                    Ok(wrapped_reply(
                        3380,
                        &p::message(&[
                            p::uint(1, room),
                            p::uint(2, room_key),
                            p::uint(3, member_id),
                        ])?,
                    ))
                }
                _ => bail!("Unexpected synthetic transfer {command:?}"),
            },
            _ => bail!("Unexpected synthetic route {route:?}"),
        }
    }
}

struct GraceFixture {
    _temp: tempfile::TempDir,
    core: Arc<Core>,
    backend: Arc<NativeCallBackend>,
    host: Arc<GraceHost>,
}

impl GraceFixture {
    fn new(mode: GraceMode) -> Self {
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
        inner.config.max_duration = Duration::from_secs(600);
        let host = GraceHost::new(mode);
        inner.test_io = Some(host.clone());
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

    async fn connect_ready(&self, tag: &str, scope: CallReadyScope) -> ControlConnection {
        let mut client = self
            .core
            .call_service("one")
            .unwrap()
            .connect("one", tag, true)
            .await
            .unwrap();
        assert!(matches!(
            client.events.recv().await,
            Some(CallEvent::Hello { .. })
        ));
        let req_id = format!("ready-{tag}");
        self.core
            .call_service("one")
            .unwrap()
            .command(
                &client.client_id,
                CallCommand::Ready {
                    request_id: req_id.clone(),
                    ready: true,
                    format: CallAudioFormat::default(),
                    video: None,
                    scope: Some(scope),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            result(&mut client, &req_id).await,
            CallCommandStatus::Accepted
        );
        client
    }

    async fn set_ready(&self, client: &mut ControlConnection, ready: bool, req_id: &str) {
        self.core
            .call_service("one")
            .unwrap()
            .command(
                &client.client_id,
                CallCommand::Ready {
                    request_id: req_id.into(),
                    ready,
                    format: CallAudioFormat::default(),
                    video: None,
                    scope: ready.then_some(CallReadyScope::All),
                },
            )
            .await
            .unwrap();
        assert_eq!(result(client, req_id).await, CallCommandStatus::Accepted);
    }

    fn notification(
        &self,
        spec: &RoomSpec,
        cancel: bool,
        receipt_id: &str,
    ) -> IncomingNotification {
        let now = chrono::Utc::now().timestamp() as u64;
        let inner = if cancel {
            p::message(&[
                p::uint(1, spec.room),
                p::uint(2, spec.room_key),
                p::uint(3, 0),
                p::uint(4, 2),
            ])
            .unwrap()
        } else {
            p::message(&[
                p::uint(1, spec.room),
                p::uint(2, spec.room_key),
                p::uint(3, 0),
                p::uint(4, 2),
                p::bytes(5, spec.peer_openid),
                p::bytes(6, b"self-open"),
                p::bytes(7, spec.peer.as_bytes()),
                p::bytes(8, OWN.as_bytes()),
                p::bytes(10, b"wechat"),
                p::bytes(11, b"voip-2p"),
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
        let raw = p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::bytes(1, b"synthetic-system")),
            p::bytes(3, &p::bytes(1, OWN.as_bytes())),
            p::uint(4, 10002),
            p::bytes(5, &p::bytes(1, xml.as_bytes())),
            p::uint(6, 0),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(&[])),
            p::uint(9, now),
            p::uint(12, 200 + spec.room * 10 + u64::from(cancel)),
        ])
        .unwrap();
        let message = wechat_protocol::wire::decode_add_message(&raw, OWN).unwrap();
        let control = wechat_protocol::calls::system_message::decode_system_control(&message)
            .unwrap()
            .unwrap();
        IncomingNotification {
            lease: self.core.cached_call_authority("one").unwrap(),
            receipt_id: receipt_id.into(),
            source_created_at: u64::from(message.created_at),
            received_at_unix_ms: unix_ms().unwrap(),
            own_username: OWN.into(),
            caller_username: spec.peer.into(),
            original_message: raw.into(),
            control: crate::calls::notifications::IncomingControl::ILink(Box::new(control)),
            core: Arc::downgrade(&self.core),
            header_from: message.from,
        }
    }

    fn ring(&self, spec: &RoomSpec, receipt_id: &str) {
        self.core
            .call_service("one")
            .unwrap()
            .ingest_incoming(self.notification(spec, false, receipt_id), LONG_RING);
    }

    fn stage_cancel(&self, spec: &RoomSpec, receipt_id: &str) {
        self.core
            .call_service("one")
            .unwrap()
            .ingest_incoming(self.notification(spec, true, receipt_id), LONG_RING);
    }

    async fn snapshot(&self) -> CallSnapshot {
        self.core
            .call_service("one")
            .unwrap()
            .current("one", "grace-fixture")
            .await
            .unwrap()
    }

    async fn offer(&self) -> CallOffer {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(offer) = self.snapshot().await.current_offer {
                    return offer;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("offer deadline")
    }

    async fn entered(&self) {
        tokio::time::timeout(
            FIRST_ANSWER_WINDOW + Duration::from_secs(5),
            self.host.gate.entered.notified(),
        )
        .await
        .expect("pre-answer poll gate deadline");
    }

    fn mailbox(&self) -> Arc<Mailbox> {
        self.backend
            .inner
            .active
            .lock()
            .unwrap()
            .as_ref()
            .expect("active worker")
            .incoming
            .clone()
            .expect("incoming mailbox")
    }

    async fn wait_grace(&self, expected: bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if self.mailbox().unready_grace.active() == expected {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for unready_grace.active() == {expected}"));
    }

    async fn wait_live_syncs(&self, min_count: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.host.live_sync_count() < min_count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("live sync count deadline");
    }

    async fn ended(&self) -> BackendOutcome {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let active = self.backend.inner.active.lock().unwrap().clone();
                if let Some(worker) = active {
                    let done = *worker.done.lock().unwrap();
                    if let Some(outcome) = done {
                        let snap = self.snapshot().await;
                        let closed = matches!(outcome, BackendOutcome::Ended)
                            || worker.locally_closed.load(Ordering::Acquire);
                        if !snap.availability.busy && snap.current_offer.is_none() && closed {
                            return outcome;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("call end deadline")
    }

    async fn answer_and_hangup(&self, client: &mut ControlConnection, offer: &CallOffer) {
        let service = self.core.call_service("one").unwrap();
        service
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
        assert_eq!(result(client, "answer").await, CallCommandStatus::Accepted);
        let call = owned_state(client, CallState::Connecting, offer.revision + 2).await;
        service
            .command(
                &client.client_id,
                CallCommand::Hangup {
                    request_id: "hangup".into(),
                    call_id: call.call_id,
                    expected_revision: call.revision,
                },
            )
            .await
            .unwrap();
        assert_eq!(result(client, "hangup").await, CallCommandStatus::Accepted);
        assert!(matches!(self.ended().await, BackendOutcome::Ended));
    }
}

impl Drop for GraceFixture {
    fn drop(&mut self) {
        self.host.gate.release();
        self.host.after_refused_gate.release();
        if let Some(worker) = self.backend.inner.active.lock().unwrap().clone() {
            worker.stop.store(true, Ordering::Release);
            let deadline = Instant::now() + Duration::from_secs(2);
            while worker.done.lock().unwrap().is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[tokio::test]
async fn between_polls_unready_gap_within_grace_keeps_offer_resets_and_answers() {
    let f = GraceFixture::new(GraceMode::HoldAfterHandoff);
    let client1 = f.connect_ready("c1", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-1");
    let offer = f.offer().await;
    // Wait until Poll #1 is in flight after handoff, disconnect the sole
    // listener, then release Poll #1 so the actor lands on the between-polls
    // check with no ready listener.
    f.entered().await;
    f.core
        .call_service("one")
        .unwrap()
        .disconnect(&client1.client_id)
        .await;
    drop(client1);
    f.host.gate.release();

    f.wait_grace(true).await;
    // While no listener is ready, no second pre-answer poll is started and the
    // offer remains intact for a reconnecting listener.
    assert_eq!(f.host.live_sync_count(), 1);
    assert_eq!(
        f.snapshot().await.current_offer.map(|o| o.call_id),
        Some(offer.call_id.clone())
    );

    // Reconnecting delivers the same offer on Hello, clears grace, and resumes
    // pre-answer polling.
    let mut client2 = f
        .core
        .call_service("one")
        .unwrap()
        .connect("one", "c2", true)
        .await
        .unwrap();
    let hello_offer = match client2.events.recv().await {
        Some(CallEvent::Hello { current_offer, .. }) => current_offer,
        _ => panic!("expected Hello on reconnect"),
    };
    assert_eq!(hello_offer.map(|o| o.call_id), Some(offer.call_id.clone()));
    f.set_ready(&mut client2, true, "ready-c2").await;
    f.wait_grace(false).await;
    f.wait_live_syncs(2).await;

    // A second gap starts a fresh grace window, then returning lets the
    // listener answer and hang up cleanly.
    f.set_ready(&mut client2, false, "unready-2").await;
    f.wait_grace(true).await;
    f.set_ready(&mut client2, true, "ready-2").await;
    f.wait_grace(false).await;

    f.answer_and_hangup(&mut client2, &offer).await;
    assert!(f.host.transfers().contains(&Some(3361)));
}

#[tokio::test]
async fn handoff_refusal_on_unready_gap_enters_grace_without_sending_poll_and_answers() {
    let f = GraceFixture::new(GraceMode::HoldBeforeHandoff);
    let mut client = f.connect_ready("c1", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-handoff");
    let offer = f.offer().await;
    // Poll #1 passed unanswered() while ready and is paused right before
    // handoff(). Dropping readiness now makes handoff() refuse submission with
    // CallRpcNotSubmitted.
    f.entered().await;
    f.set_ready(&mut client, false, "unready-handoff").await;
    f.host.gate.release();

    f.wait_grace(true).await;
    assert_eq!(f.host.live_sync_count(), 0);
    assert_eq!(
        f.snapshot().await.current_offer.map(|o| o.call_id),
        Some(offer.call_id.clone())
    );

    f.set_ready(&mut client, true, "ready-after-handoff").await;
    f.wait_grace(false).await;
    f.wait_live_syncs(1).await;

    f.answer_and_hangup(&mut client, &offer).await;
    assert!(f.host.transfers().contains(&Some(3361)));
}

#[tokio::test]
async fn expired_unready_grace_ends_without_reject_or_exit_and_frees_slot() {
    for mode in [GraceMode::HoldAfterHandoff, GraceMode::ParkIncomingSync] {
        let f = GraceFixture::new(mode);
        let client = f.connect_ready("c1", CallReadyScope::All).await;
        f.ring(&RoomSpec::FIRST, "invite-expire");
        let offer = f.offer().await;
        f.entered().await;

        f.core
            .call_service("one")
            .unwrap()
            .disconnect(&client.client_id)
            .await;
        drop(client);
        if mode == GraceMode::HoldAfterHandoff {
            f.host.gate.release();
        } else {
            assert_eq!(f.host.parked_syncs.load(Ordering::Acquire), 1);
        }

        f.wait_grace(true).await;
        assert!(f.mailbox().unready_grace.expire());
        assert!(matches!(f.ended().await, BackendOutcome::Uncertain));
        assert!(f.host.transfers().is_empty());
        assert!(f.host.exits.lock().unwrap().is_empty());
        assert!(!f.core.store.has_unresolved_call("one").unwrap());
        let status = f
            .core
            .store
            .call_session_status("one", &offer.call_id)
            .unwrap()
            .unwrap();
        assert!(status.local_closed && !status.remote_terminal_confirmed);
    }
}

#[tokio::test]
async fn cancel_during_unready_grace_ends_immediately_without_exit() {
    let f = GraceFixture::new(GraceMode::HoldAfterHandoff);
    let client = f.connect_ready("c1", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-cancel");
    let _offer = f.offer().await;
    f.entered().await;

    f.core
        .call_service("one")
        .unwrap()
        .disconnect(&client.client_id)
        .await;
    drop(client);
    f.host.gate.release();
    f.wait_grace(true).await;

    f.stage_cancel(&RoomSpec::FIRST, "cancel-during-grace");
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert!(f.host.transfers().is_empty());
    assert!(f.host.exits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn ring_limit_during_unready_grace_sends_accept_timeout_exit() {
    let f = GraceFixture::new(GraceMode::HoldAfterHandoff);
    let client = f.connect_ready("c1", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-ring-limit");
    let offer = f.offer().await;
    f.entered().await;

    f.core
        .call_service("one")
        .unwrap()
        .disconnect(&client.client_id)
        .await;
    drop(client);
    f.host.gate.release();
    f.wait_grace(true).await;

    assert!(f
        .core
        .call_service("one")
        .unwrap()
        .expire_incoming(&offer.call_id));
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert_eq!(f.host.transfers(), [Some(3380)]);
    assert_eq!(f.host.exits.lock().unwrap().as_slice(), [[0, 4, 1]]);
}

#[tokio::test]
async fn second_incoming_call_waits_during_grace_and_promotes_when_slot_frees() {
    let f = GraceFixture::new(GraceMode::Normal);
    let client_a = f.connect_ready("a", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-first");
    let offer1 = f.offer().await;

    // Client A disconnects for good, placing Offer 1 in unready grace.
    f.core
        .call_service("one")
        .unwrap()
        .disconnect(&client_a.client_id)
        .await;
    drop(client_a);
    f.wait_grace(true).await;

    // A second incoming call arrives while Offer 1 is in grace. It is queued as
    // current_pending_offer and not ACKed while Offer 1 holds the slot.
    f.ring(&RoomSpec::SECOND, "invite-second");
    let pending2 = f
        .snapshot()
        .await
        .current_pending_offer
        .expect("second incoming call should remain queued as pending offer");
    assert_eq!(pending2.caller_id, PEER_2);
    assert_eq!(pending2.phase, CallPendingPhase::WaitingForReady);
    assert_eq!(f.host.ack_count(), 1);

    // Client B is ready only for Offer 2, so Offer 1 remains unready and does
    // not hold the slot past UNREADY_GRACE.
    let mut client_b = f
        .connect_ready(
            "b",
            CallReadyScope::Offer {
                call_id: pending2.call_id.clone(),
                expected_revision: pending2.revision,
            },
        )
        .await;
    assert!(f.mailbox().unready_grace.active());

    // Switch the synthetic host to Room 2, then expire Offer 1's grace. Offer 1
    // ends locally without Reject/Exit, freeing the slot so Offer 2 is promoted
    // and can be answered by Client B.
    f.host.set_room(RoomSpec::SECOND);
    assert!(f.mailbox().unready_grace.expire());
    let offer2 = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(offer) = f.snapshot().await.current_offer {
                if offer.call_id == pending2.call_id {
                    return offer;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("second offer promoted once first grace expired");
    assert_eq!(offer2.caller_id, PEER_2);
    assert_ne!(offer2.call_id, offer1.call_id);
    assert_eq!(f.host.ack_count(), 2);
    assert!(f.host.transfers().is_empty());

    f.answer_and_hangup(&mut client_b, &offer2).await;
    assert!(f.host.transfers().contains(&Some(3361)));
}

#[tokio::test]
async fn handoff_refusal_followed_by_queued_answer_joins_cleanly() {
    let f = GraceFixture::new(GraceMode::HoldBeforeHandoffThenPauseRefusal);
    let mut client = f.connect_ready("c1", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-refusal-answer");
    let offer = f.offer().await;

    // Hold Poll #1 before handoff, drop readiness so handoff refuses with
    // CallRpcNotSubmitted, then pause before returning to Actor::poll().
    f.entered().await;
    f.set_ready(&mut client, false, "unready").await;
    f.host.gate.release();
    tokio::time::timeout(
        Duration::from_secs(5),
        f.host.after_refused_gate.entered.notified(),
    )
    .await
    .expect("after-refused gate");
    assert_eq!(f.host.live_sync_count(), 0);

    // Re-ready and queue Answer while Actor::poll() has not yet called
    // drain_commands(), then release the refused poll.
    f.set_ready(&mut client, true, "ready").await;
    let service = f.core.call_service("one").unwrap();
    service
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
    f.host.after_refused_gate.release();

    let call = owned_state(&mut client, CallState::Connecting, offer.revision + 2).await;
    service
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "hangup".into(),
                call_id: call.call_id,
                expected_revision: call.revision,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result(&mut client, "hangup").await,
        CallCommandStatus::Accepted
    );
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert_eq!(f.host.transfers(), [Some(3361), Some(3380)]);
}

#[tokio::test]
async fn disconnect_during_ringing_ack_reply_enters_unready_grace_and_answers() {
    let f = GraceFixture::new(GraceMode::HoldAckReply);
    let client1 = f.connect_ready("c1", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-ack-rtt");
    // RingingAck passed handoff; disconnect the sole listener before its reply
    // returns so registration and finish_preparation run with no ready listener.
    f.entered().await;
    f.core
        .call_service("one")
        .unwrap()
        .disconnect(&client1.client_id)
        .await;
    drop(client1);
    f.host.gate.release();

    let offer = f.offer().await;
    f.wait_grace(true).await;

    let mut client2 = f.connect_ready("c2", CallReadyScope::All).await;
    f.wait_grace(false).await;
    f.answer_and_hangup(&mut client2, &offer).await;
    assert!(f.host.transfers().contains(&Some(3361)));
}

#[tokio::test]
async fn cancel_during_parked_poll_in_unready_grace_ends_immediately_without_exit() {
    let f = GraceFixture::new(GraceMode::ParkIncomingSync);
    let client = f.connect_ready("c1", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-parked-cancel");
    let _offer = f.offer().await;
    f.entered().await;
    assert_eq!(f.host.parked_syncs.load(Ordering::Acquire), 1);

    f.core
        .call_service("one")
        .unwrap()
        .disconnect(&client.client_id)
        .await;
    drop(client);
    f.wait_grace(true).await;

    // Staging Cancel wakes Mailbox::interrupted() without expiring grace or
    // the ring limit, ending cleanly with neither Reject nor Exit.
    f.stage_cancel(&RoomSpec::FIRST, "cancel-parked-grace");
    assert!(matches!(f.ended().await, BackendOutcome::Ended));
    assert!(f.host.transfers().is_empty());
    assert!(f.host.exits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn stop_core_stopping_and_revoked_authority_win_immediately_during_unready_grace() {
    #[derive(Clone, Copy)]
    enum Interruption {
        WorkerStop,
        CoreStopping,
        RevokedAuthority,
    }
    for interruption in [
        Interruption::WorkerStop,
        Interruption::CoreStopping,
        Interruption::RevokedAuthority,
    ] {
        let f = GraceFixture::new(GraceMode::HoldAfterHandoff);
        let client = f.connect_ready("c1", CallReadyScope::All).await;
        f.ring(&RoomSpec::FIRST, "invite-immediate-stop");
        let _offer = f.offer().await;
        f.entered().await;

        f.core
            .call_service("one")
            .unwrap()
            .disconnect(&client.client_id)
            .await;
        drop(client);
        f.host.gate.release();
        f.wait_grace(true).await;

        match interruption {
            Interruption::WorkerStop => {
                let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
                worker.stop.store(true, Ordering::Release);
            }
            Interruption::CoreStopping => {
                f.core.stopping.store(true, Ordering::Release);
            }
            Interruption::RevokedAuthority => {
                f.core.fence_call_authority("one");
            }
        }
        assert!(matches!(f.ended().await, BackendOutcome::Uncertain));
        assert!(f.host.transfers().is_empty());
        assert!(f.host.exits.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn ringing_preconnect_tolerates_unready_grace_and_stops_when_grace_expires() {
    let f = GraceFixture::new(GraceMode::HoldAfterHandoff);
    let client = f.connect_ready("c1", CallReadyScope::All).await;
    f.ring(&RoomSpec::FIRST, "invite-preconnect-grace");
    let _offer = f.offer().await;
    let worker = f.backend.inner.active.lock().unwrap().clone().unwrap();
    let mailbox = f.mailbox();
    let core = Arc::downgrade(&f.core);

    assert!(unanswered::preconnect_admitted(&core, &worker, &mailbox));

    // Drop the sole listener into unready grace: pre-connect stays admitted so
    // the warm relay handshake survives a brief reconnect.
    f.entered().await;
    f.core
        .call_service("one")
        .unwrap()
        .disconnect(&client.client_id)
        .await;
    drop(client);
    f.host.gate.release();
    f.wait_grace(true).await;
    assert!(unanswered::preconnect_admitted(&core, &worker, &mailbox));

    // Once grace expires, pre-connect admission stops immediately.
    assert!(mailbox.unready_grace.expire());
    assert!(!unanswered::preconnect_admitted(&core, &worker, &mailbox));
    assert!(matches!(f.ended().await, BackendOutcome::Uncertain));
}
