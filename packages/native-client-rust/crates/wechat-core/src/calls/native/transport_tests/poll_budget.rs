use super::*;
use wechat_protocol::calls::legacy::LegacyCallRoute;

struct PollBudgetHost {
    live_sync_calls: AtomicU32,
    voip_sync_calls: AtomicU32,
    voip_heartbeat_calls: AtomicU32,
    mutating_calls: AtomicU32,
}

impl PollBudgetHost {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            live_sync_calls: AtomicU32::new(0),
            voip_sync_calls: AtomicU32::new(0),
            voip_heartbeat_calls: AtomicU32::new(0),
            mutating_calls: AtomicU32::new(0),
        })
    }
}

impl TestCallIo for PollBudgetHost {
    fn call(
        &self,
        _state: &mut AccountState,
        route: CallHostRoute,
        _request: &[u8],
        handoff: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Vec<u8>> {
        handoff()?;
        match route {
            CallHostRoute::LiveSync => {
                self.live_sync_calls.fetch_add(1, Ordering::AcqRel);
                Ok(reply(CallHostRoute::LiveSync))
            }
            other => {
                self.mutating_calls.fetch_add(1, Ordering::AcqRel);
                Ok(reply(other))
            }
        }
    }

    fn call_legacy(
        &self,
        _state: &mut AccountState,
        route: LegacyCallRoute,
        _request: &[u8],
        handoff: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Vec<u8>> {
        handoff()?;
        match route {
            LegacyCallRoute::VoipSync => {
                self.voip_sync_calls.fetch_add(1, Ordering::AcqRel);
                Ok(vec![])
            }
            LegacyCallRoute::VoipHeartBeat => {
                self.voip_heartbeat_calls.fetch_add(1, Ordering::AcqRel);
                Ok(vec![])
            }
            other => bail!("unexpected legacy route {other:?}"),
        }
    }
}

#[tokio::test]
async fn read_only_polls_exceed_4096_without_journaling_while_mutating_actions_keep_cap() {
    let f = Fixture::new(Hold::AfterHandoff).await;
    let host = PollBudgetHost::new();
    let transport = Arc::new(FencedTransport {
        core: Arc::downgrade(&f.core),
        account: f.transport.account.clone(),
        lease: f.transport.lease.clone(),
        call_id: f.transport.call_id.clone(),
        ordinal: AtomicU64::new(1),
        worker: f.transport.worker.clone(),
        admission: f.transport.admission.clone(),
        runtime: f.transport.runtime.clone(),
        timeout: f.transport.timeout,
        test_io: Some(host.clone()),
    });
    let mut state = f.core.account_state("one").unwrap();
    let live_sync_req = wechat_protocol::calls::signaling::CommonRequest {
        base_request: Some(wire::base_request(&state.device, state.uin, 1).unwrap()),
        body: Some(
            wechat_protocol::calls::personal::live_sync(99, b"cursor", 6, 1)
                .unwrap()
                .body()
                .to_vec(),
        ),
        unknown_fields: vec![],
    }
    .encode()
    .unwrap();
    let auth_req = wechat_protocol::calls::signaling::CommonRequest {
        base_request: Some(wire::base_request(&state.device, state.uin, 1).unwrap()),
        body: Some(p::bytes(1, &p::bytes(1, &[9; 32]))),
        unknown_fields: vec![],
    }
    .encode()
    .unwrap();

    // Prove >4,096 read-only polls check real call_sessions state without
    // consuming the 4,096 action budget or writing journal rows, without paying
    // 4,200 redundant AccountState SQLite fsyncs on ext4 test filesystems.
    let run_polls = {
        let core = f.core.clone();
        let transport = transport.clone();
        let live_sync_req = live_sync_req.clone();
        let auth_req = auth_req.clone();
        tokio::task::spawn_blocking(move || -> Result<AccountState> {
            for _ in 0..4_200 {
                let action = begin_journaled_action(
                    &core,
                    &transport.account,
                    &transport.call_id,
                    &transport.ordinal,
                    AnyCallRoute::ILink(CallHostRoute::LiveSync),
                    &live_sync_req,
                )?;
                assert!(action.is_none());
            }
            for _ in 0..50 {
                assert!(begin_journaled_action(
                    &core,
                    &transport.account,
                    &transport.call_id,
                    &transport.ordinal,
                    AnyCallRoute::Legacy(LegacyCallRoute::VoipSync),
                    b"sync",
                )?
                .is_none());
                assert!(begin_journaled_action(
                    &core,
                    &transport.account,
                    &transport.call_id,
                    &transport.ordinal,
                    AnyCallRoute::Legacy(LegacyCallRoute::VoipHeartBeat),
                    b"hb",
                )?
                .is_none());
            }
            assert_eq!(transport.ordinal.load(Ordering::Acquire), 1);

            // Exercise the full FencedTransport path for all three read-only routes.
            for _ in 0..3 {
                transport.call_rpc(&mut state, CallHostRoute::LiveSync, &live_sync_req)?;
                transport.call_legacy_rpc(&mut state, LegacyCallRoute::VoipSync, b"sync")?;
                transport.call_legacy_rpc(&mut state, LegacyCallRoute::VoipHeartBeat, b"hb")?;
            }
            assert_eq!(transport.ordinal.load(Ordering::Acquire), 1);

            // A mutating action still consumes an ordinal and records its journal row.
            transport.call_rpc(&mut state, CallHostRoute::AppAuth, &auth_req)?;
            assert_eq!(transport.ordinal.load(Ordering::Acquire), 2);

            // Mutating actions still hit the 4,096 ceiling (4095 succeeds, 4096 fails),
            // while read-only polls and keepalives keep succeeding past the ceiling.
            transport.ordinal.store(4095, Ordering::Release);
            transport.call_rpc(&mut state, CallHostRoute::AppAuth, &auth_req)?;
            assert_eq!(transport.ordinal.load(Ordering::Acquire), 4096);
            let capped = transport
                .call_rpc(&mut state, CallHostRoute::AppAuth, &auth_req)
                .unwrap_err();
            assert!(
                capped.to_string().contains("Call action budget exhausted"),
                "unexpected error: {capped}"
            );
            transport.call_rpc(&mut state, CallHostRoute::LiveSync, &live_sync_req)?;
            transport.call_legacy_rpc(&mut state, LegacyCallRoute::VoipSync, b"sync")?;
            transport.call_legacy_rpc(&mut state, LegacyCallRoute::VoipHeartBeat, b"hb")?;
            Ok(state)
        })
    };
    let mut state = run_polls.await.unwrap().unwrap();
    assert_eq!(host.live_sync_calls.load(Ordering::Acquire), 4);
    assert_eq!(host.voip_sync_calls.load(Ordering::Acquire), 4);
    assert_eq!(host.voip_heartbeat_calls.load(Ordering::Acquire), 4);
    assert_eq!(host.mutating_calls.load(Ordering::Acquire), 2);
    let records = f.records();
    assert_eq!(records.len(), 2);
    assert!(records
        .iter()
        .all(|row| row.route == CallHostRoute::AppAuth.command() && row.outcome == "received"));

    // Once the session leaves active state (needs_review), read-only polls and
    // keepalives must still be fenced by call_sessions.
    f.core
        .store
        .finish_call("one", &transport.call_id, false)
        .unwrap();
    let fenced = tokio::task::spawn_blocking(move || {
        for check in [
            transport.call_rpc(&mut state, CallHostRoute::LiveSync, &live_sync_req),
            transport.call_legacy_rpc(&mut state, LegacyCallRoute::VoipSync, b"sync"),
            transport.call_legacy_rpc(&mut state, LegacyCallRoute::VoipHeartBeat, b"hb"),
        ] {
            let error = check.unwrap_err();
            assert!(
                wechat_error::codes::CALL_NEEDS_REVIEW.is(&error),
                "expected CALL_NEEDS_REVIEW, got {error}"
            );
        }
    });
    fenced.await.unwrap();
}

#[test]
fn tasks_seed_leaves_half_of_u32_space_for_long_calls() {
    for _ in 0..256 {
        let mut tasks = Tasks::new().unwrap();
        assert!(tasks.host >= 1 && tasks.host <= 0x7fff_ffff);
        for step in 1..=15_000u32 {
            let ids = tasks.next().unwrap();
            assert_eq!(ids.sdk, step);
            assert!(ids.host > 1);
        }
    }
}
