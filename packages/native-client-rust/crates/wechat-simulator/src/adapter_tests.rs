use super::*;
use crate::{engine::Engine, service, test_hub::SIM_TOKEN};
use std::sync::atomic::{AtomicBool, Ordering};
use wechat_protocol::{DeviceProfile, NativeOptions};

async fn spawn_simulator() -> (
    wechat_platform::PrivateTempDir,
    Arc<Engine>,
    SimulatorUpstream,
    tokio::task::JoinHandle<()>,
) {
    let scratch = wechat_platform::private_tempdir("simulator-adapter-poll-").unwrap();
    let engine = Arc::new(Engine::open(&scratch.path().join("remote.sqlite")).unwrap());
    let (router, _stopping) = service::router(engine.clone(), SIM_TOKEN).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let upstream = SimulatorUpstream::new(addr, SIM_TOKEN.into()).unwrap();
    (scratch, engine, upstream, server)
}

async fn wait_for_poll_count(engine: &Arc<Engine>, target: u64, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        let polls = tokio::task::spawn_blocking({
            let engine = engine.clone();
            move || engine.snapshot()
        })
        .await
        .unwrap()
        .unwrap()["requests"]["poll_login"]
            .as_u64()
            .unwrap_or(0);
        if polls >= target {
            return true;
        }
        assert!(
            Instant::now() < deadline,
            "poll_login count did not reach {target} (last={polls})"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_poll_observes_approval_within_a_single_poll_window() {
    let (_scratch, engine, upstream, server) = spawn_simulator().await;
    let device = DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap();
    let mut challenge = tokio::task::spawn_blocking({
        let upstream = upstream.clone();
        move || {
            upstream.start_qr_login(
                "personal",
                NativeOptions::default(),
                device,
                "adapter-test",
                &[],
            )
        }
    })
    .await
    .unwrap()
    .unwrap();
    let qr_before = challenge.qr_png().to_vec();
    assert!(!qr_before.is_empty());

    let done = Arc::new(AtomicBool::new(false));
    let approver = tokio::spawn({
        let engine = engine.clone();
        let done = done.clone();
        async move {
            if !wait_for_poll_count(&engine, 2, &done).await {
                return;
            }
            tokio::task::spawn_blocking(move || {
                engine.control(Control::Login {
                    account: "personal".into(),
                    status: LoginStatus::Approved,
                })
            })
            .await
            .unwrap()
            .unwrap();
        }
    });

    let (challenge, status) = tokio::task::spawn_blocking(move || {
        let status = challenge
            .poll(Instant::now() + Duration::from_secs(10), Box::new(|| false))
            .unwrap();
        (challenge, status)
    })
    .await
    .unwrap();
    done.store(true, Ordering::Release);
    approver.await.unwrap();

    assert_eq!(status, LoginStatus::Approved);
    assert_eq!(
        challenge.qr_png(),
        qr_before.as_slice(),
        "poll must preserve the issued QR PNG bytes"
    );
    let snap = engine.snapshot().unwrap();
    assert!(
        snap["requests"]["poll_login"].as_u64().unwrap_or(0) >= 3,
        "poll should re-check within the wait window instead of returning Pending immediately: {snap}"
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_poll_transitions_pending_to_scanned_then_waits_for_approved() {
    let (_scratch, engine, upstream, server) = spawn_simulator().await;
    let device = DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap();
    let mut challenge = tokio::task::spawn_blocking({
        let upstream = upstream.clone();
        move || {
            upstream.start_qr_login(
                "personal",
                NativeOptions::default(),
                device,
                "adapter-test",
                &[],
            )
        }
    })
    .await
    .unwrap()
    .unwrap();
    let qr_before = challenge.qr_png().to_vec();

    // Pending -> Scanned must return immediately once scanned.
    let done_scan = Arc::new(AtomicBool::new(false));
    let scanner = tokio::spawn({
        let engine = engine.clone();
        let done = done_scan.clone();
        async move {
            if !wait_for_poll_count(&engine, 2, &done).await {
                return;
            }
            tokio::task::spawn_blocking(move || {
                engine.control(Control::Login {
                    account: "personal".into(),
                    status: LoginStatus::Scanned,
                })
            })
            .await
            .unwrap()
            .unwrap();
        }
    });
    let (mut challenge, first_status) = tokio::task::spawn_blocking(move || {
        let status = challenge
            .poll(Instant::now() + Duration::from_secs(10), Box::new(|| false))
            .unwrap();
        (challenge, status)
    })
    .await
    .unwrap();
    done_scan.store(true, Ordering::Release);
    scanner.await.unwrap();
    assert_eq!(first_status, LoginStatus::Scanned);
    assert_eq!(challenge.qr_png(), qr_before.as_slice());

    // Next poll starts with initial == Scanned and waits within the window for Approved.
    let polls_before = engine.snapshot().unwrap()["requests"]["poll_login"]
        .as_u64()
        .unwrap_or(0);
    let done_approve = Arc::new(AtomicBool::new(false));
    let approver = tokio::spawn({
        let engine = engine.clone();
        let done = done_approve.clone();
        async move {
            if !wait_for_poll_count(&engine, polls_before + 2, &done).await {
                return;
            }
            tokio::task::spawn_blocking(move || {
                engine.control(Control::Login {
                    account: "personal".into(),
                    status: LoginStatus::Approved,
                })
            })
            .await
            .unwrap()
            .unwrap();
        }
    });
    let (challenge, second_status) = tokio::task::spawn_blocking(move || {
        let status = challenge
            .poll(Instant::now() + Duration::from_secs(10), Box::new(|| false))
            .unwrap();
        (challenge, status)
    })
    .await
    .unwrap();
    done_approve.store(true, Ordering::Release);
    approver.await.unwrap();
    assert_eq!(second_status, LoginStatus::Approved);
    assert_eq!(challenge.qr_png(), qr_before.as_slice());
    let polls_after = engine.snapshot().unwrap()["requests"]["poll_login"]
        .as_u64()
        .unwrap_or(0);
    assert!(
        polls_after >= polls_before + 3,
        "second poll should keep waiting while Scanned until Approved (before={polls_before}, after={polls_after})"
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_poll_returns_pending_when_short_deadline_elapses() {
    let (_scratch, _engine, upstream, server) = spawn_simulator().await;
    let device = DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap();
    let mut challenge = tokio::task::spawn_blocking({
        let upstream = upstream.clone();
        move || {
            upstream.start_qr_login(
                "personal",
                NativeOptions::default(),
                device,
                "adapter-test",
                &[],
            )
        }
    })
    .await
    .unwrap()
    .unwrap();

    let status = tokio::task::spawn_blocking(move || {
        challenge.poll(
            Instant::now() + Duration::from_millis(80),
            Box::new(|| false),
        )
    })
    .await
    .unwrap()
    .unwrap();

    assert_eq!(status, LoginStatus::Pending);
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_poll_stops_when_cancelled_during_wait() {
    let (_scratch, engine, upstream, server) = spawn_simulator().await;
    let device = DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap();
    let mut challenge = tokio::task::spawn_blocking({
        let upstream = upstream.clone();
        move || {
            upstream.start_qr_login(
                "personal",
                NativeOptions::default(),
                device,
                "adapter-test",
                &[],
            )
        }
    })
    .await
    .unwrap()
    .unwrap();

    let cancelled = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let canceller = tokio::spawn({
        let engine = engine.clone();
        let trigger = cancelled.clone();
        let done = done.clone();
        async move {
            if !wait_for_poll_count(&engine, 2, &done).await {
                return;
            }
            trigger.store(true, Ordering::SeqCst);
        }
    });

    let err = tokio::task::spawn_blocking(move || {
        challenge.poll(
            Instant::now() + Duration::from_secs(10),
            Box::new(move || cancelled.load(Ordering::SeqCst)),
        )
    })
    .await
    .unwrap()
    .unwrap_err();
    done.store(true, Ordering::Release);
    canceller.await.unwrap();

    assert!(
        err.to_string().contains("simulator_login_cancelled"),
        "unexpected error: {err}"
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_login_poll_returns_approved_on_first_rpc() {
    let (_scratch, engine, upstream, server) = spawn_simulator().await;
    let device = DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap();
    let mut state = {
        let mut initial = tokio::task::spawn_blocking({
            let upstream = upstream.clone();
            let device = device.clone();
            move || {
                upstream.start_qr_login(
                    "personal",
                    NativeOptions::default(),
                    device,
                    "adapter-test",
                    &[],
                )
            }
        })
        .await
        .unwrap()
        .unwrap();
        engine
            .control(Control::Login {
                account: "personal".into(),
                status: LoginStatus::Approved,
            })
            .unwrap();
        tokio::task::spawn_blocking(move || initial.complete())
            .await
            .unwrap()
            .unwrap()
    };
    state.device = device;

    let before = engine.snapshot().unwrap()["requests"]["poll_login"]
        .as_u64()
        .unwrap_or(0);
    let mut saved = tokio::task::spawn_blocking({
        let upstream = upstream.clone();
        move || upstream.start_saved_device_login("personal", &state, "adapter-test")
    })
    .await
    .unwrap()
    .unwrap();
    let status = tokio::task::spawn_blocking(move || {
        saved.poll(Instant::now() + Duration::from_secs(10), Box::new(|| false))
    })
    .await
    .unwrap()
    .unwrap();
    let after = engine.snapshot().unwrap()["requests"]["poll_login"]
        .as_u64()
        .unwrap_or(0);

    assert_eq!(status, LoginStatus::Approved);
    assert_eq!(
        after - before,
        1,
        "already-approved saved login should return on the first PollLogin RPC"
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_route_syncs_tickets_lazily_and_records_simulator_events() {
    let hub = crate::test_hub::TestHub::start("typing-e2e", "one").await;

    // Idle startup performs zero typing ticket syncs.
    let initial_snap = hub.engine.snapshot().unwrap();
    assert_eq!(
        initial_snap["requests"]["sync_typing_tickets"]
            .as_u64()
            .unwrap_or(0),
        0
    );

    // Group chat is filtered locally without syncing tickets.
    let group_resp = hub
        .client
        .put(format!("{}/threads/sim_room%40chatroom/typing", hub.base))
        .bearer_auth(hub.token)
        .json(&serde_json::json!({"active": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(group_resp.status(), reqwest::StatusCode::OK);
    let group_body: serde_json::Value = group_resp.json().await.unwrap();
    assert_eq!(group_body["delivered"], false);
    assert_eq!(group_body["status"], "unsupported_thread");

    // 1:1 personal contact lazily syncs tickets once and delivers typing + recording + stop.
    let start_resp = hub
        .client
        .put(format!("{}/threads/sim_mei/typing", hub.base))
        .bearer_auth(hub.token)
        .json(&serde_json::json!({"active": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), reqwest::StatusCode::OK);
    let start_body: serde_json::Value = start_resp.json().await.unwrap();
    assert_eq!(
        start_body,
        serde_json::json!({
            "threadId": "sim_mei",
            "active": true,
            "mode": "typing",
            "delivered": true,
            "status": "sent",
        })
    );

    let stop_resp = hub
        .client
        .put(format!("{}/threads/sim_mei/typing", hub.base))
        .bearer_auth(hub.token)
        .json(&serde_json::json!({"active": false, "mode": "recording"}))
        .send()
        .await
        .unwrap();
    assert_eq!(stop_resp.status(), reqwest::StatusCode::OK);
    let stop_body: serde_json::Value = stop_resp.json().await.unwrap();
    assert_eq!(
        stop_body,
        serde_json::json!({
            "threadId": "sim_mei",
            "active": false,
            "mode": "recording",
            "delivered": true,
            "status": "sent",
        })
    );

    // Tickets were synced only once: the second call found the first one's.
    let snap = hub.engine.snapshot().unwrap();
    assert_eq!(snap["requests"]["sync_typing_tickets"].as_u64(), Some(1));

    // Unknown peer returns ticket_unavailable (200 OK, delivered: false).
    let missing_resp = hub
        .client
        .put(format!("{}/threads/wxid_no_ticket/typing", hub.base))
        .bearer_auth(hub.token)
        .json(&serde_json::json!({"active": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_resp.status(), reqwest::StatusCode::OK);
    let missing_body: serde_json::Value = missing_resp.json().await.unwrap();
    assert_eq!(missing_body["delivered"], false);
    assert_eq!(missing_body["status"], "ticket_unavailable");

    // Nothing was sent to the unknown peer.
    let final_snap = hub.engine.snapshot().unwrap();
    assert_eq!(
        final_snap["requests"]["send_typing"].as_u64().unwrap_or(0),
        2
    );
}
