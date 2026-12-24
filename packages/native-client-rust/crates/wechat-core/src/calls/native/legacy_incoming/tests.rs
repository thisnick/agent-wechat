//! Synthetic `TestCallIo` lifecycle and localhost UDP loopback tests for
//! incoming legacy VoIP voice calls.

use super::*;
use crate::{
    call_types::*,
    calls::{
        pcm_envelope::{self as frame, MediaHeader},
        service::ControlConnection,
    },
    Store,
};
use openssl::hash::{hash, MessageDigest};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Condvar;
use wechat_calls::audio::AudioFormat;
use wechat_protocol::{
    calls::{
        legacy::{LegacyCallRoute, LEGACY_RET_ROOM_CLOSED_214, LEGACY_RET_ROOM_CLOSED_222},
        legacy_media::{
            pack_legacy_audio, parse_legacy_audio, LegacyAudioCodec, LegacyEnvelopeKind,
            LegacyRelayCipher, LEGACY_DATA_TYPE_AUDIO,
        },
        relay::{decrypt_checkin, encrypt_checkin, frame_outer, unframe_outer},
    },
    protobuf as p,
    silk::SilkFrameEncoder,
    wire::{SyncBatch, SyncCommand},
    AuthSnapshot, DeviceProfile,
};

fn md5_16(data: &[u8]) -> [u8; 16] {
    hash(MessageDigest::md5(), data)
        .unwrap()
        .as_ref()
        .try_into()
        .unwrap()
}

const OWN: &str = "synthetic_self";
const PEER: &str = "synthetic_peer";
const ROOM: u32 = 4242;
const ROOM_KEY: u64 = 987_654_321;

#[derive(Clone, Copy)]
enum LegacyCase {
    AnswerThenCalleeHangup,
    RejectWhileRinging,
    CallerCancelRet222,
    OwnDeviceStatusWhileRinging(u32),
    JoinedPeerShutDown,
    JoinedHeartbeatClosed214,
    HoldSyncBeforeHandoff,
    HoldSyncAfterHandoff,
    LoopbackMedia {
        endpoint: SocketAddr,
        strategy: u32,
        key: Option<[u8; 32]>,
    },
}

#[derive(Default)]
struct LegacyGate {
    released: Mutex<bool>,
    changed: Condvar,
    entered: Notify,
}

impl LegacyGate {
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
                Duration::from_secs(10),
                |released| !*released,
            )
            .unwrap();
        ensure!(*released, "Synthetic legacy gate timed out");
        Ok(())
    }
}

struct LegacyHost {
    case: LegacyCase,
    routes: Mutex<Vec<LegacyCallRoute>>,
    sync_polls: AtomicU32,
    sync_held: AtomicBool,
    sync_gate: LegacyGate,
    answered: AtomicBool,
}

impl LegacyHost {
    fn new(case: LegacyCase) -> Arc<Self> {
        Arc::new(Self {
            case,
            routes: Mutex::new(Vec::new()),
            sync_polls: AtomicU32::new(0),
            sync_held: AtomicBool::new(false),
            sync_gate: LegacyGate::default(),
            answered: AtomicBool::new(false),
        })
    }

    fn seen(&self) -> Vec<LegacyCallRoute> {
        self.routes.lock().unwrap().clone()
    }
}

fn base_resp(ret: u64) -> Vec<u8> {
    p::message(&[p::uint(1, ret)]).unwrap()
}

fn relay_data_for_loopback(endpoint: SocketAddr, strategy: u32, key: Option<[u8; 32]>) -> Vec<u8> {
    let addr = p::message(&[
        p::uint(2, u64::from(endpoint.port())),
        p::bytes(3, endpoint.ip().to_string().as_bytes()),
    ])
    .unwrap();
    let addr_set = p::message(&[p::uint(1, 1), p::bytes(2, &addr)]).unwrap();
    let mut fields = vec![p::bytes(4, &addr_set), p::uint(18, u64::from(strategy))];
    if let Some(key) = key {
        fields.push(p::bytes(23, &p::buffer(&key)));
    }
    p::message(&fields).unwrap()
}

fn sync_resp(ret: u64, status: Option<(&str, u32)>) -> Vec<u8> {
    let mut parts = vec![p::bytes(1, &base_resp(ret)), p::uint(3, u64::from(ROOM))];
    if let Some((user, code)) = status {
        let status_item =
            p::message(&[p::bytes(1, user.as_bytes()), p::uint(2, u64::from(code))]).unwrap();
        let cmd_item = p::message(&[p::uint(1, 1), p::bytes(2, &p::buffer(&status_item))]).unwrap();
        let cmd_list = p::message(&[p::uint(1, 1), p::bytes(2, &cmd_item)]).unwrap();
        parts.push(p::bytes(5, &cmd_list));
    }
    parts.push(p::uint(7, 0));
    parts.push(p::uint(8, ROOM_KEY));
    p::message(&parts).unwrap()
}

impl TestCallIo for LegacyHost {
    fn call(
        &self,
        _state: &mut AccountState,
        route: CallHostRoute,
        _request: &[u8],
        _handoff: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Vec<u8>> {
        bail!("Unexpected iLink route {route:?} in legacy fixture")
    }

    fn call_legacy(
        &self,
        _state: &mut AccountState,
        route: LegacyCallRoute,
        request: &[u8],
        handoff: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Vec<u8>> {
        if route == LegacyCallRoute::VoipSync
            && matches!(self.case, LegacyCase::HoldSyncBeforeHandoff)
            && !self.sync_held.swap(true, Ordering::AcqRel)
        {
            self.sync_gate.wait()?;
        }
        handoff()?;
        self.routes.lock().unwrap().push(route);
        if route == LegacyCallRoute::VoipSync
            && matches!(self.case, LegacyCase::HoldSyncAfterHandoff)
            && !self.sync_held.swap(true, Ordering::AcqRel)
        {
            self.sync_gate.wait()?;
        }
        match route {
            LegacyCallRoute::VoipAck => p::message(&[
                p::bytes(1, &base_resp(0)),
                p::uint(2, u64::from(ROOM)),
                p::uint(3, ROOM_KEY),
                // Exercise absent/0 member in VoipAck: callee must keep default member = 1.
                p::uint(4, 0),
                p::uint(6, 0),
            ]),
            LegacyCallRoute::VoipAnswer => {
                let is_reject = route.is_reject_request(request)?;
                if !is_reject {
                    self.answered.store(true, Ordering::Release);
                }
                let mut parts = vec![
                    p::bytes(1, &base_resp(0)),
                    p::uint(4, u64::from(ROOM)),
                    p::uint(5, ROOM_KEY),
                    p::uint(6, 1),
                ];
                if !is_reject {
                    if let LegacyCase::LoopbackMedia {
                        endpoint,
                        strategy,
                        key,
                    } = self.case
                    {
                        parts.push(p::bytes(
                            7,
                            &relay_data_for_loopback(endpoint, strategy, key),
                        ));
                    }
                }
                p::message(&parts)
            }
            LegacyCallRoute::VoipSync => {
                let poll = self.sync_polls.fetch_add(1, Ordering::AcqRel);
                match self.case {
                    LegacyCase::CallerCancelRet222 if poll >= 1 => {
                        Ok(sync_resp(LEGACY_RET_ROOM_CLOSED_222 as u64, None))
                    }
                    LegacyCase::OwnDeviceStatusWhileRinging(code) if poll >= 1 => {
                        Ok(sync_resp(0, Some((OWN, code))))
                    }
                    LegacyCase::JoinedPeerShutDown if self.answered.load(Ordering::Acquire) => {
                        Ok(sync_resp(0, Some((PEER, 4))))
                    }
                    _ => Ok(sync_resp(0, None)),
                }
            }
            LegacyCallRoute::VoipHeartBeat => {
                let ret = if matches!(self.case, LegacyCase::JoinedHeartbeatClosed214) {
                    LEGACY_RET_ROOM_CLOSED_214 as u64
                } else {
                    0
                };
                p::message(&[
                    p::bytes(1, &base_resp(ret)),
                    p::uint(2, u64::from(ROOM)),
                    p::uint(3, ROOM_KEY),
                    p::uint(4, 0),
                ])
            }
            LegacyCallRoute::VoipShutDown => p::message(&[
                p::bytes(1, &base_resp(0)),
                p::uint(2, u64::from(ROOM)),
                p::uint(3, ROOM_KEY),
            ]),
            other => bail!("Unexpected synthetic legacy route {other:?}"),
        }
    }
}

struct LegacyFixture {
    _temp: tempfile::TempDir,
    core: Arc<Core>,
    backend: Arc<NativeCallBackend>,
    host: Arc<LegacyHost>,
}

impl LegacyFixture {
    fn new(case: LegacyCase) -> Self {
        Self::with_max_duration(case, Duration::from_secs(600))
    }

    fn with_max_duration(case: LegacyCase, max_duration: Duration) -> Self {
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
        let mut backend = NativeCallBackend::new(Arc::downgrade(&core));
        let inner = Arc::get_mut(&mut backend.inner).unwrap();
        inner.config.max_duration = max_duration;
        let host = LegacyHost::new(case);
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

    fn stage_legacy_xml(&self, xml: &str, cursor_tag: u8, server_id: u64) {
        let now = chrono::Utc::now().timestamp() as u64;
        let payload = p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::bytes(1, PEER.as_bytes())),
            p::bytes(3, &p::bytes(1, OWN.as_bytes())),
            p::uint(4, crate::call_records::CALL_RECORD_TYPE as u64),
            p::bytes(5, &p::bytes(1, xml.as_bytes())),
            p::uint(6, 0),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(&[])),
            p::uint(9, now),
            p::uint(12, server_id),
        ])
        .unwrap();
        let batch = SyncBatch {
            code: 0,
            flags: 0,
            cursor: vec![1, cursor_tag],
            commands: vec![SyncCommand { id: 5, payload }],
            continuation: false,
        };
        self.core.commit_sync_batch("one", batch).unwrap();
    }

    fn stage_legacy_invite(&self, invite_type: u32) {
        let xml = format!(
            "<voipinvitemsg><roomid>{ROOM}</roomid><key>{ROOM_KEY}</key><status>1</status><invite_type>{invite_type}</invite_type></voipinvitemsg>"
        );
        self.stage_legacy_xml(&xml, invite_type as u8, 500 + u64::from(invite_type));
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
        wait_command_result(&mut client, "ready").await;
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

    async fn wait_offer(&self) -> CallOffer {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(offer) = self.snapshot().await.current_offer {
                    return offer;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("legacy voice offer deadline")
    }

    async fn wait_ended(&self) -> BackendOutcome {
        tokio::time::timeout(Duration::from_secs(30), async {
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
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("legacy call end deadline")
    }

    fn mailbox(&self) -> Arc<Mailbox> {
        self.backend
            .inner
            .active
            .lock()
            .unwrap()
            .as_ref()
            .expect("active legacy worker")
            .incoming
            .clone()
            .expect("legacy incoming mailbox")
    }

    async fn wait_grace(&self, expected: bool) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if self.mailbox().unready_grace.active() == expected {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for legacy grace == {expected}"));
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
        wait_command_result(client, req_id).await;
    }
}

impl Drop for LegacyFixture {
    fn drop(&mut self) {
        self.host.sync_gate.release();
        if let Some(worker) = self.backend.inner.active.lock().unwrap().clone() {
            worker.stop.store(true, Ordering::Release);
            let deadline = Instant::now() + Duration::from_secs(2);
            while worker.done.lock().unwrap().is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

async fn wait_command_result(client: &mut ControlConnection, expected_id: &str) {
    loop {
        match tokio::time::timeout(Duration::from_secs(30), client.events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            CallEvent::CommandResult {
                request_id, status, ..
            } if request_id == expected_id => {
                assert_eq!(status, CallCommandStatus::Accepted);
                return;
            }
            _ => {}
        }
    }
}

async fn wait_owned_state(
    client: &mut ControlConnection,
    expected_state: CallState,
    min_revision: u32,
) -> CallView {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let CallEvent::State { call } = client.events.recv().await.unwrap() {
                if call.state == expected_state && call.revision >= min_revision {
                    return call;
                }
            }
        }
    })
    .await
    .expect("legacy owned state deadline")
}

#[tokio::test]
async fn legacy_voice_offer_answer_mute_and_callee_hangup() {
    let fixture = LegacyFixture::new(LegacyCase::AnswerThenCalleeHangup);
    let mut client = fixture.client().await;
    fixture.stage_legacy_invite(1);
    let offer = fixture.wait_offer().await;
    assert_eq!(offer.call_type, CallType::Voice);
    assert_eq!(offer.caller_id, PEER);

    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "ans".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                muted: Some(false),
                camera_enabled: None,
            },
        )
        .await
        .unwrap();
    wait_command_result(&mut client, "ans").await;
    // Wait until VoipAnswer completes and the service advances to the admitted
    // Connecting revision (offer.revision + 2) before issuing Mute / Hangup.
    let admitted = wait_owned_state(&mut client, CallState::Connecting, offer.revision + 2).await;

    // Mute must complete promptly without stalling control_serial.
    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Mute {
                request_id: "mute".into(),
                call_id: offer.call_id.clone(),
                muted: true,
            },
        )
        .await
        .unwrap();
    wait_command_result(&mut client, "mute").await;
    let identity = fixture
        .backend
        .inner
        .active
        .lock()
        .unwrap()
        .as_ref()
        .expect("active legacy worker")
        .identity
        .clone();
    tokio::time::timeout(
        Duration::from_secs(2),
        fixture.backend.set_muted(identity, true),
    )
    .await
    .expect("legacy set_muted deadline")
    .expect("legacy set_muted ok");

    let active_rev = fixture
        .snapshot()
        .await
        .current_call
        .map_or(admitted.revision, |call| call.revision);
    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "bye".into(),
                call_id: offer.call_id,
                expected_revision: active_rev,
            },
        )
        .await
        .unwrap();

    assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
    let routes = fixture.host.seen();
    assert!(routes.contains(&LegacyCallRoute::VoipAck));
    assert!(routes.contains(&LegacyCallRoute::VoipAnswer));
    assert!(routes.contains(&LegacyCallRoute::VoipShutDown));
}

#[tokio::test]
async fn legacy_voice_offer_reject() {
    let fixture = LegacyFixture::new(LegacyCase::RejectWhileRinging);
    let client = fixture.client().await;
    fixture.stage_legacy_invite(1);
    let offer = fixture.wait_offer().await;
    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Reject {
                request_id: "rej".into(),
                call_id: offer.call_id,
                expected_revision: offer.revision,
            },
        )
        .await
        .unwrap();

    assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
    let routes = fixture.host.seen();
    assert!(routes.contains(&LegacyCallRoute::VoipAck));
    assert!(routes.contains(&LegacyCallRoute::VoipAnswer));
    assert!(!routes.contains(&LegacyCallRoute::VoipShutDown));
}

#[tokio::test]
async fn legacy_voice_offer_remote_cancel_ret_222() {
    let fixture = LegacyFixture::new(LegacyCase::CallerCancelRet222);
    let _client = fixture.client().await;
    fixture.stage_legacy_invite(1);
    let _offer = fixture.wait_offer().await;

    assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
    let routes = fixture.host.seen();
    assert!(routes.contains(&LegacyCallRoute::VoipAck));
    assert!(routes.contains(&LegacyCallRoute::VoipSync));
}

#[tokio::test]
async fn legacy_voice_unready_listener_does_not_shutdown_remote_ring() {
    let fixture = LegacyFixture::new(LegacyCase::AnswerThenCalleeHangup);
    let client = fixture.client().await;
    fixture.stage_legacy_invite(1);
    let offer = fixture.wait_offer().await;

    // Dropping the sole ready listener enters the bounded unready grace while
    // keeping the offer alive; once grace expires, the actor ends locally
    // without sending VoipShutDown and frees the call slot.
    fixture
        .core
        .call_service("one")
        .unwrap()
        .disconnect(&client.client_id)
        .await;
    drop(client);
    fixture.wait_grace(true).await;
    assert_eq!(
        fixture.snapshot().await.current_offer.map(|o| o.call_id),
        Some(offer.call_id)
    );
    assert!(fixture.mailbox().unready_grace.expire());
    assert!(matches!(
        fixture.wait_ended().await,
        BackendOutcome::Uncertain
    ));
    assert!(!fixture.host.seen().contains(&LegacyCallRoute::VoipShutDown));
}

#[tokio::test]
async fn legacy_voice_short_unready_gap_between_polls_and_at_handoff_keeps_offer() {
    for (case, expected_polls_during_gap) in [
        (LegacyCase::HoldSyncAfterHandoff, 1u32),
        (LegacyCase::HoldSyncBeforeHandoff, 0u32),
    ] {
        let fixture = LegacyFixture::new(case);
        let mut client = fixture.client().await;
        fixture.stage_legacy_invite(1);
        let offer = fixture.wait_offer().await;
        tokio::time::timeout(
            Duration::from_secs(3),
            fixture.host.sync_gate.entered.notified(),
        )
        .await
        .expect("legacy VoipSync gate");

        fixture.set_ready(&mut client, false, "unready").await;
        fixture.host.sync_gate.release();
        fixture.wait_grace(true).await;
        assert_eq!(
            fixture.host.sync_polls.load(Ordering::Acquire),
            expected_polls_during_gap
        );
        assert_eq!(
            fixture.snapshot().await.current_offer.map(|o| o.call_id),
            Some(offer.call_id.clone())
        );

        fixture.set_ready(&mut client, true, "ready-again").await;
        fixture.wait_grace(false).await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while fixture.host.sync_polls.load(Ordering::Acquire) <= expected_polls_during_gap {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("legacy VoipSync resumed after reconnect");

        let service = fixture.core.call_service("one").unwrap();
        service
            .command(
                &client.client_id,
                CallCommand::Answer {
                    request_id: "ans".into(),
                    call_id: offer.call_id.clone(),
                    expected_revision: offer.revision,
                    muted: Some(false),
                    camera_enabled: None,
                },
            )
            .await
            .unwrap();
        wait_command_result(&mut client, "ans").await;
        let admitted =
            wait_owned_state(&mut client, CallState::Connecting, offer.revision + 2).await;
        service
            .command(
                &client.client_id,
                CallCommand::Hangup {
                    request_id: "bye".into(),
                    call_id: admitted.call_id,
                    expected_revision: admitted.revision,
                },
            )
            .await
            .unwrap();
        assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
        assert!(fixture.host.seen().contains(&LegacyCallRoute::VoipAnswer));
    }
}

#[tokio::test]
async fn legacy_voice_cancel_and_ring_expiry_win_during_unready_grace() {
    // Cancel arriving during unready grace ends immediately without VoipShutDown.
    let cancel_fixture = LegacyFixture::new(LegacyCase::AnswerThenCalleeHangup);
    let client = cancel_fixture.client().await;
    cancel_fixture.stage_legacy_invite(1);
    let _offer = cancel_fixture.wait_offer().await;
    cancel_fixture
        .core
        .call_service("one")
        .unwrap()
        .disconnect(&client.client_id)
        .await;
    drop(client);
    cancel_fixture.wait_grace(true).await;
    let cancel_xml = format!(
        "<voipinvitemsg><roomid>{ROOM}</roomid><key>{ROOM_KEY}</key><status>2</status><invite_type>1</invite_type></voipinvitemsg>"
    );
    cancel_fixture.stage_legacy_xml(&cancel_xml, 9, 599);
    assert!(matches!(
        cancel_fixture.wait_ended().await,
        BackendOutcome::Ended
    ));
    assert!(!cancel_fixture
        .host
        .seen()
        .contains(&LegacyCallRoute::VoipShutDown));

    // Ring limit expiring during unready grace wins immediately and sends VoipShutDown.
    let expire_fixture = LegacyFixture::new(LegacyCase::AnswerThenCalleeHangup);
    let client = expire_fixture.client().await;
    expire_fixture.stage_legacy_invite(1);
    let offer = expire_fixture.wait_offer().await;
    expire_fixture
        .core
        .call_service("one")
        .unwrap()
        .disconnect(&client.client_id)
        .await;
    drop(client);
    expire_fixture.wait_grace(true).await;
    assert!(expire_fixture
        .core
        .call_service("one")
        .unwrap()
        .expire_incoming(&offer.call_id));
    assert!(matches!(
        expire_fixture.wait_ended().await,
        BackendOutcome::Ended
    ));
    assert!(expire_fixture
        .host
        .seen()
        .contains(&LegacyCallRoute::VoipShutDown));
}

#[tokio::test]
async fn legacy_voice_stop_core_stopping_and_revoked_authority_win_during_unready_grace() {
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
        let fixture = LegacyFixture::new(LegacyCase::AnswerThenCalleeHangup);
        let client = fixture.client().await;
        fixture.stage_legacy_invite(1);
        let _offer = fixture.wait_offer().await;
        fixture
            .core
            .call_service("one")
            .unwrap()
            .disconnect(&client.client_id)
            .await;
        drop(client);
        fixture.wait_grace(true).await;

        match interruption {
            Interruption::WorkerStop => {
                let worker = fixture
                    .backend
                    .inner
                    .active
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap();
                worker.stop.store(true, Ordering::Release);
            }
            Interruption::CoreStopping => {
                fixture.core.stopping.store(true, Ordering::Release);
            }
            Interruption::RevokedAuthority => {
                fixture.core.fence_call_authority("one");
            }
        }
        assert!(matches!(
            fixture.wait_ended().await,
            BackendOutcome::Uncertain
        ));
        assert!(!fixture.host.seen().contains(&LegacyCallRoute::VoipShutDown));
    }
}

#[tokio::test]
async fn legacy_voice_joined_remote_shutdown_and_heartbeat_214() {
    for case in [
        LegacyCase::JoinedPeerShutDown,
        LegacyCase::JoinedHeartbeatClosed214,
    ] {
        let fixture = LegacyFixture::new(case);
        let client = fixture.client().await;
        fixture.stage_legacy_invite(1);
        let offer = fixture.wait_offer().await;
        fixture
            .core
            .call_service("one")
            .unwrap()
            .command(
                &client.client_id,
                CallCommand::Answer {
                    request_id: "ans".into(),
                    call_id: offer.call_id,
                    expected_revision: offer.revision,
                    muted: Some(false),
                    camera_enabled: None,
                },
            )
            .await
            .unwrap();
        assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
    }
}

#[tokio::test]
async fn legacy_video_invite_is_ignored() {
    let fixture = LegacyFixture::new(LegacyCase::RejectWhileRinging);
    let _client = fixture.client().await;
    fixture.stage_legacy_invite(0);
    tokio::time::sleep(Duration::from_millis(80)).await;
    let snap = fixture.snapshot().await;
    assert!(snap.current_offer.is_none());
    assert!(!snap.availability.busy);
    assert!(fixture.host.seen().is_empty());
}

fn frame_relay_0xd5(room_key: u64, command: u64, body: &[u8]) -> Vec<u8> {
    let key = md5_16(&room_key.to_le_bytes());
    let public = p::message(&[p::uint(1, command), p::uint(2, 3), p::uint(3, 0)]).unwrap();
    let header = p::message(&[
        p::bytes(1, &public),
        p::uint(2, u64::from(ROOM)),
        p::uint(3, 0),
    ])
    .unwrap();
    let pad = (8 - (body.len() + 10) % 8) % 8 + 3;
    let enc = encrypt_checkin(body, &key, &vec![5u8; pad]).unwrap();
    let inner = p::message(&[
        p::bytes(1, &header),
        p::uint(2, enc.len() as u64),
        p::bytes(3, &enc),
    ])
    .unwrap();
    frame_outer(&inner).unwrap()
}

struct LoopbackRelay {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    peer_rx_audio: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for LoopbackRelay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let joined = thread.join();
            if !thread::panicking() {
                joined.unwrap();
            }
        }
    }
}

fn spawn_loopback_relay(
    envelope: LegacyEnvelopeKind,
    chacha_key: Option<[u8; 32]>,
    start_rtp_seq: u16,
    start_rtp_ts: u32,
) -> LoopbackRelay {
    let relay_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    relay_sock
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let relay_addr = relay_sock.local_addr().unwrap();
    let stop_relay = Arc::new(AtomicBool::new(false));
    let peer_rx_audio = Arc::new(AtomicBool::new(false));
    let relay_stop_flag = stop_relay.clone();
    let peer_rx_flag = peer_rx_audio.clone();

    let relay_thread = thread::spawn(move || {
        let key = md5_16(&ROOM_KEY.to_le_bytes());
        let mut peer_cipher =
            LegacyRelayCipher::new(chacha_key, ROOM_KEY, u64::from(ROOM), 0, 0, envelope).unwrap();
        peer_cipher.set_allow_sequence_wrap(true);
        let mut silk_enc = SilkFrameEncoder::new(24_000).unwrap();
        let mut stage = 0u8;
        let mut seq = start_rtp_seq;
        let mut rtp_ts = start_rtp_ts;
        let mut buf = [0u8; 4096];
        let mut client_addr = None;
        while !relay_stop_flag.load(Ordering::Acquire) {
            if let Ok((n, src)) = relay_sock.recv_from(&mut buf) {
                client_addr = Some(src);
                if buf[0] == 0xd5 && n > 5 {
                    let outer = p::decode(unframe_outer(&buf[..n]).unwrap()).unwrap();
                    let enc = p::optional_data(&outer, 3).unwrap().unwrap();
                    let clear = decrypt_checkin(enc, &key, 4096).unwrap();
                    let req_body = p::decode(&clear).unwrap();
                    let is_initial = p::optional_data(&req_body, 14)
                        .unwrap()
                        .is_none_or(<[u8]>::is_empty);
                    if is_initial {
                        stage = stage.max(1);
                        let body = p::message(&[
                            p::uint(1, 0),
                            p::uint(2, u64::from(u32::from_le_bytes([127, 0, 0, 1]))),
                            p::uint(3, 0),
                            p::uint(4, u64::from(src.port())),
                            p::uint(5, u64::from(relay_addr.port())),
                            p::uint(6, 1),
                            p::uint(7, 0),
                            p::uint(8, 0),
                            p::uint(9, 0),
                            p::bytes(12, b"127.0.0.1"),
                            p::bytes(13, b"127.0.0.1"),
                        ])
                        .unwrap();
                        let _ = relay_sock.send_to(&frame_relay_0xd5(ROOM_KEY, 0x1002, &body), src);
                    } else {
                        stage = 2;
                        let body = p::message(&[p::uint(5, 1)]).unwrap();
                        let _ = relay_sock.send_to(&frame_relay_0xd5(ROOM_KEY, 0x1004, &body), src);
                    }
                } else if stage == 2 {
                    if let Ok(Some(opened)) = peer_cipher.open(&buf[..n]) {
                        if let Ok(parsed) = parse_legacy_audio(opened.payload()) {
                            if parsed.codec == LegacyAudioCodec::Silk && !parsed.frames.is_empty() {
                                peer_rx_flag.store(true, Ordering::Release);
                            }
                        }
                    }
                }
            }
            if stage == 2 {
                if let Some(dst) = client_addr {
                    let pcm: Vec<i16> = (0..320)
                        .map(|i| {
                            (6000.0
                                * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 16000.0).sin())
                                as i16
                        })
                        .collect();
                    let raw_silk = silk_enc.encode_frame(&pcm).unwrap();
                    let framed =
                        pack_legacy_audio(LegacyAudioCodec::Silk, seq, rtp_ts, &raw_silk).unwrap();
                    seq = seq.wrapping_add(1);
                    rtp_ts = rtp_ts.wrapping_add(320);
                    let pkt = peer_cipher.seal(LEGACY_DATA_TYPE_AUDIO, &framed).unwrap();
                    let _ = relay_sock.send_to(&pkt, dst);
                }
            }
        }
    });
    LoopbackRelay {
        addr: relay_addr,
        stop: stop_relay,
        peer_rx_audio,
        thread: Some(relay_thread),
    }
}

async fn run_legacy_loopback_strategy(
    strategy: u32,
    envelope: LegacyEnvelopeKind,
    key: Option<[u8; 32]>,
    start_seq: u16,
    start_ts: u32,
) {
    let relay = spawn_loopback_relay(envelope, key, start_seq, start_ts);

    let fixture = LegacyFixture::new(LegacyCase::LoopbackMedia {
        endpoint: relay.addr,
        strategy,
        key,
    });
    let mut client = fixture.client().await;
    fixture.stage_legacy_invite(1);
    let offer = fixture.wait_offer().await;
    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "ans".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                muted: Some(false),
                camera_enabled: None,
            },
        )
        .await
        .unwrap();
    // Wait for Answer acceptance (owner_token) and Connected state via localhost relay check-in.
    let (owner_token, connected_rev) = tokio::time::timeout(Duration::from_secs(30), async {
        let (mut token, mut rev) = (None, None);
        loop {
            match client.events.recv().await.unwrap() {
                CallEvent::CommandResult {
                    request_id,
                    status,
                    owner_token,
                    ..
                } if request_id == "ans" => {
                    assert_eq!(status, CallCommandStatus::Accepted);
                    token = owner_token;
                }
                CallEvent::State { call } if call.call_id == offer.call_id => {
                    if call.state == CallState::Connected {
                        rev = Some(call.revision);
                    } else {
                        assert!(
                            !matches!(call.state, CallState::Ended | CallState::Uncertain),
                            "legacy loopback call ended before connected: {:?}",
                            call.state
                        );
                    }
                }
                _ => {}
            }
            if let (Some(t), Some(r)) = (&token, rev) {
                return (t.clone(), r);
            }
        }
    })
    .await
    .expect("legacy loopback connected deadline");

    let service = fixture.core.call_service("one").unwrap();
    let mut media = service
        .attach_media(
            "one",
            "fixture",
            &offer.call_id,
            &client.client_id,
            &owner_token,
        )
        .await
        .unwrap();
    let CallEvent::MediaReady { send_tracks, .. } = &media.ready else {
        panic!("expected MediaReady");
    };
    let Some(CallTrack::Audio {
        id: send_id,
        generation: send_generation,
        ..
    }) = send_tracks.first()
    else {
        panic!("expected send audio track");
    };
    let (send_id, send_generation) = (*send_id, *send_generation);
    let audio_fmt = AudioFormat::new(16_000, 1, 20).unwrap();
    let tx_pcm = vec![1000i16; 320];
    let mut rx_frames = 0usize;
    let mut seq_idx = 0u64;
    let mut tx_tick = tokio::time::interval(Duration::from_millis(20));
    tx_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::time::timeout(Duration::from_secs(30), async {
        while rx_frames < 6 || !relay.peer_rx_audio.load(Ordering::Acquire) {
            tokio::select! {
                _ = tx_tick.tick() => {
                    let raw = frame::encode_pcm(
                        MediaHeader {
                            track_id: send_id,
                            generation: send_generation,
                            sequence: seq_idx,
                            timestamp_micros: seq_idx * 20_000,
                        },
                        audio_fmt,
                        &tx_pcm,
                    )
                    .unwrap();
                    seq_idx += 1;
                    let _ = service.media_frame(&media.id, &raw).await;
                }
                frame = media.frames.recv() => {
                    if frame.is_some() {
                        rx_frames += 1;
                    } else {
                        break;
                    }
                }
            }
        }
    })
    .await
    .expect("legacy loopback audio exchange deadline");
    assert!(
        rx_frames >= 6,
        "expected >= 6 decoded SILK RX frames across wrap from legacy loopback (strategy {strategy}, got {rx_frames})"
    );
    assert!(
        relay.peer_rx_audio.load(Ordering::Acquire),
        "expected encoded SILK TX frames at legacy loopback peer (strategy {strategy})"
    );

    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "bye".into(),
                call_id: offer.call_id,
                expected_revision: connected_rev,
            },
        )
        .await
        .unwrap();
    assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
    drop(relay);
}

#[tokio::test]
async fn legacy_voice_loopback_relay_delivers_silk_audio_both_ways() {
    for (strategy, envelope, key, start_seq, start_ts) in [
        (0u32, LegacyEnvelopeKind::LegacyXor, None, 1u16, 320u32),
        (
            5,
            LegacyEnvelopeKind::V75,
            Some([0x55u8; 32]),
            u16::MAX - 2,
            u32::MAX - 640,
        ),
        (
            6,
            LegacyEnvelopeKind::V97,
            Some([0x66u8; 32]),
            u16::MAX - 2,
            u32::MAX - 640,
        ),
    ] {
        run_legacy_loopback_strategy(strategy, envelope, key, start_seq, start_ts).await;
    }
}

#[tokio::test]
async fn legacy_voice_own_device_sync_status_ends_locally_without_shutdown() {
    // Own account Accept (1), Reject (2), or ShutDown (4) reported by VoipSync while
    // ringing indicates another device handled the call; daemon must end locally and
    // must NOT send VoipShutDown (which would kill the phone's active call).
    for status_code in [1u32, 2, 4] {
        let fixture = LegacyFixture::new(LegacyCase::OwnDeviceStatusWhileRinging(status_code));
        let _client = fixture.client().await;
        fixture.stage_legacy_invite(1);
        let _offer = fixture.wait_offer().await;

        assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
        let routes = fixture.host.seen();
        assert!(routes.contains(&LegacyCallRoute::VoipAck));
        assert!(routes.contains(&LegacyCallRoute::VoipSync));
        assert!(
            !routes.contains(&LegacyCallRoute::VoipShutDown),
            "must not send VoipShutDown when own account status {status_code} ended ring"
        );
    }
}

#[tokio::test]
async fn legacy_voice_cancel_while_queued_removes_pending_without_voipack() {
    let cancel_forms = [
        format!(
            "<voipinvitemsg><roomid>{ROOM}</roomid><key>{ROOM_KEY}</key><status>2</status><invite_type>1</invite_type></voipinvitemsg>"
        ),
        format!(
            "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><roomid>{ROOM}</roomid><room_type>1</room_type><red_dot>1</red_dot></VoIPBubbleMsg></voipmsg>"
        ),
    ];
    for (idx, cancel_xml) in cancel_forms.iter().enumerate() {
        let fixture = LegacyFixture::new(LegacyCase::AnswerThenCalleeHangup);
        // Connect control client WITHOUT calling Ready so the invite sits queued in
        // `call.pending` (just as when queued behind an active/busy call).
        let mut client = fixture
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

        fixture.stage_legacy_invite(1);
        let pending = fixture
            .snapshot()
            .await
            .current_pending_offer
            .expect("queued legacy pending offer");
        assert_eq!(pending.caller_id, PEER);

        fixture.stage_legacy_xml(cancel_xml, 10 + idx as u8, 600 + idx as u64);
        assert!(
            fixture.snapshot().await.current_pending_offer.is_none(),
            "legacy cancel form {idx} must clear queued call.pending"
        );

        // Becoming ready afterwards must NOT start the cancelled room or send VoipAck.
        fixture
            .core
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
        wait_command_result(&mut client, "ready").await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(
            fixture.host.seen().is_empty(),
            "cancelled queued legacy offer must never send VoipAck"
        );
    }
}

#[tokio::test]
async fn legacy_voice_cancel_while_ringing_ends_without_shutdown() {
    let fixture = LegacyFixture::new(LegacyCase::AnswerThenCalleeHangup);
    let _client = fixture.client().await;
    fixture.stage_legacy_invite(1);
    let _offer = fixture.wait_offer().await;

    let cancel_xml = format!(
        "<voipinvitemsg><roomid>{ROOM}</roomid><key>{ROOM_KEY}</key><status>2</status><invite_type>1</invite_type></voipinvitemsg>"
    );
    fixture.stage_legacy_xml(&cancel_xml, 20, 700);
    assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
    let routes = fixture.host.seen();
    assert!(routes.contains(&LegacyCallRoute::VoipAck));
    assert!(!routes.contains(&LegacyCallRoute::VoipShutDown));
}

#[tokio::test]
async fn legacy_voice_negative_int32_room_id_bubble_cancels_queued_pending() {
    let fixture = LegacyFixture::new(LegacyCase::AnswerThenCalleeHangup);
    let mut client = fixture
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

    // Invite with high-bit room id (0x8000_0001) formatted as negative signed int32.
    let invite_xml = format!(
        "<voipinvitemsg><roomid>-2147483647</roomid><key>{ROOM_KEY}</key><status>1</status><invite_type>1</invite_type></voipinvitemsg>"
    );
    fixture.stage_legacy_xml(&invite_xml, 30, 800);
    assert!(fixture.snapshot().await.current_pending_offer.is_some());

    // Bubble cancel with mismatched roomkey must NOT cancel the queued invite.
    let wrong_key_bubble = format!(
        "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><roomid>-2147483647</roomid><roomkey>{}</roomkey><room_type>1</room_type></VoIPBubbleMsg></voipmsg>",
        ROOM_KEY + 1
    );
    fixture.stage_legacy_xml(&wrong_key_bubble, 31, 801);
    assert!(fixture.snapshot().await.current_pending_offer.is_some());

    // Matching negative int32 <roomid> + <roomkey> clears queued call.pending.
    let bubble_xml = format!(
        "<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><roomid>-2147483647</roomid><roomkey>{ROOM_KEY}</roomkey><room_type>1</room_type></VoIPBubbleMsg></voipmsg>"
    );
    fixture.stage_legacy_xml(&bubble_xml, 32, 802);
    assert!(fixture.snapshot().await.current_pending_offer.is_none());
}

#[tokio::test]
async fn legacy_incoming_uses_24h_default_and_ends_cleanly_at_configured_limit() {
    assert_eq!(
        NativeCallConfig::default().max_duration,
        Duration::from_secs(86_400)
    );

    let fixture = LegacyFixture::with_max_duration(
        LegacyCase::AnswerThenCalleeHangup,
        Duration::from_millis(80),
    );
    let mut client = fixture.client().await;
    fixture.stage_legacy_invite(1);
    let offer = fixture.wait_offer().await;
    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "ans".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                muted: Some(false),
                camera_enabled: None,
            },
        )
        .await
        .unwrap();
    wait_command_result(&mut client, "ans").await;

    assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
    let routes = fixture.host.seen();
    assert!(routes.contains(&LegacyCallRoute::VoipAnswer));
    assert!(routes.contains(&LegacyCallRoute::VoipShutDown));
}

#[tokio::test]
async fn legacy_voice_without_media_client_sends_keepalive_silence() {
    let relay = spawn_loopback_relay(LegacyEnvelopeKind::LegacyXor, None, 1, 320);
    let fixture = LegacyFixture::new(LegacyCase::LoopbackMedia {
        endpoint: relay.addr,
        strategy: 0,
        key: None,
    });
    let mut client = fixture.client().await;
    fixture.stage_legacy_invite(1);
    let offer = fixture.wait_offer().await;

    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Answer {
                request_id: "ans-nomedia".into(),
                call_id: offer.call_id.clone(),
                expected_revision: offer.revision,
                muted: Some(true),
                camera_enabled: None,
            },
        )
        .await
        .unwrap();
    let connected_rev = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let CallEvent::State { call } = client.events.recv().await.unwrap() {
                if call.call_id == offer.call_id && call.state == CallState::Connected {
                    return call.revision;
                }
            }
        }
    })
    .await
    .expect("legacy no-media loopback connected deadline");

    // Without attaching a media client or sending PCM, legacy media must still emit
    // authenticated silence audio packets so the remote peer does not time out.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline && !relay.peer_rx_audio.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let received = relay.peer_rx_audio.load(Ordering::Acquire);

    fixture
        .core
        .call_service("one")
        .unwrap()
        .command(
            &client.client_id,
            CallCommand::Hangup {
                request_id: "bye".into(),
                call_id: offer.call_id,
                expected_revision: connected_rev,
            },
        )
        .await
        .unwrap();
    assert!(matches!(fixture.wait_ended().await, BackendOutcome::Ended));
    drop(relay);
    assert!(
        received,
        "expected legacy loopback peer to receive keepalive silence audio without a media client attached"
    );
}
