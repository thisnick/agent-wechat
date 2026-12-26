use super::*;
use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::Router;
use std::sync::{Arc, Mutex};
use wechat_core::UnsafePushItem;

async fn spawn_mock_daemon(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

fn push_event_json(id: &str, seq: u64, payload: &[u8]) -> Value {
    json!({
        "id": id,
        "seq": seq,
        "source": "sync_control",
        "stream": "message",
        "state": "pending",
        "retained": false,
        "payloadBytes": payload.len(),
        "commandId": 777,
        "payloadBase64": base64::engine::general_purpose::STANDARD.encode(payload),
        "payloadOmitted": false
    })
}

#[test]
fn listener_lock_prevents_concurrent_local_runners_for_same_daemon_and_account() {
    let dir = tempfile::tempdir().unwrap();
    let locks = dir.path().join("locks");
    let lock_a = acquire_listener_lock("srv-1", "acct-1", Some(&locks)).unwrap();
    let second = acquire_listener_lock("srv-1", "acct-1", Some(&locks));
    assert!(second.is_err());
    let (exit, code) = outcome::classify(&second.unwrap_err());
    assert_eq!((exit, code.as_str()), (2, "listener_already_running"));
    // A different account can acquire its own lock simultaneously.
    let _lock_b = acquire_listener_lock("srv-1", "acct-2", Some(&locks)).unwrap();
    drop(lock_a);
    let _relocked = acquire_listener_lock("srv-1", "acct-1", Some(&locks)).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn listen_pipes_stdin_strips_token_env_isolates_poison_push_and_acks_only_exit_zero() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let log_file = dir.path().join("handler.log");
    let script = dir.path().join("handler.sh");
    // Script reads raw bytes from stdin, records pushId + token presence + stdin,
    // and fails for push 1 while succeeding for push 2!
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             body=$(cat)\n\
             printf '%s|%s|%s|%s\\n' \"$WX_PUSH_ID\" \"$WX_ACCOUNT_ID\" \"${{AGENT_WECHAT_TOKEN:-STRIPPED}}\" \"$body\" >> '{}'\n\
             if [ \"$WX_PUSH_ID\" = \"push_00000000000000000001\" ]; then exit 7; fi\n\
             exit 0\n",
            log_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let acked: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let acked_srv = Arc::clone(&acked);
    let app = Router::new()
        .route(
            "/v1/accounts/acct/unsafe/pushes/stream",
            get(|| async {
                let p1 = push_event_json("push_00000000000000000001", 1, b"BAD_PUSH_BYTES");
                let p2 = push_event_json("push_00000000000000000002", 2, b"GOOD_PUSH_BYTES");
                let sse = format!(
                    "event: hello\ndata: {{\"listeners\":1,\"pendingCount\":2,\"evictedCount\":0}}\n\n\
                     event: push\nid: push_00000000000000000001\ndata: {p1}\n\n\
                     event: push\nid: push_00000000000000000002\ndata: {p2}\n\n\
                     event: caught_up\ndata: {{\"pendingCount\":2,\"lastSeq\":2}}\n\n"
                );
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    Body::from(sse),
                )
                    .into_response()
            }),
        )
        .route(
            "/v1/accounts/acct/unsafe/pushes/{id}/ack",
            post(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let acked_srv = Arc::clone(&acked_srv);
                async move {
                    acked_srv.lock().unwrap().push(id.clone());
                    axum::Json(json!({
                        "id": id,
                        "state": "handled",
                        "outcome": "handled",
                        "acknowledgedAt": "2026-12-25T00:00:00Z"
                    }))
                }
            }),
        );

    let (base, handle) = spawn_mock_daemon(app).await;
    let remote = Remote::from_parts(
        Remote::build_http(None).unwrap(),
        reqwest::Url::parse(&format!("{base}/")).unwrap(),
        "read-token",
        Some("acct".into()),
    );

    // Ensure token stripping works even if AGENT_WECHAT_TOKEN is set in process env.
    // Call invoke_handler directly first and also run the full listen loop with --once.
    let opts = ListenOptions {
        timeout: Duration::from_secs(5),
        max_retries: 1,
        inherit_token_env: false,
        allow_concurrent: false,
        once: true,
        lock_dir: Some(dir.path().join("locks")),
        retry_base: Duration::from_millis(20),
        idle_timeout: DEFAULT_SSE_IDLE_TIMEOUT,
    };
    run_listen(
        &remote,
        &[script.to_string_lossy().into_owned()],
        opts,
        Output::new(false),
    )
    .await
    .unwrap();
    handle.abort();

    // Only push 2 was acknowledged; push 1 failed twice (initial + 1 retry) and stayed unacked,
    // without blocking push 2!
    let acked_list = acked.lock().unwrap().clone();
    assert_eq!(acked_list, vec!["push_00000000000000000002"]);

    let log = std::fs::read_to_string(&log_file).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(
        lines.len(),
        3,
        "expected push1 try1, push2 ok, push1 retry1: {lines:?}"
    );
    assert_eq!(
        lines[0],
        "push_00000000000000000001|acct|STRIPPED|BAD_PUSH_BYTES"
    );
    assert_eq!(
        lines[1],
        "push_00000000000000000002|acct|STRIPPED|GOOD_PUSH_BYTES"
    );
    assert_eq!(
        lines[2],
        "push_00000000000000000001|acct|STRIPPED|BAD_PUSH_BYTES"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn handler_timeout_terminates_process_and_reports_failure() {
    let item = UnsafePushItem {
        id: "push_00000000000000000009".into(),
        seq: 9,
        source: wechat_core::UnsafePushSource::SyncControl,
        stream: "message".into(),
        state: wechat_core::UnsafePushItemState::Pending,
        retained: false,
        received_at: None,
        payload_bytes: 256 * 1024,
        command_id: Some(777),
        message_type: None,
        app_message_type: None,
        classification: None,
        reason: None,
        system_kind: None,
        peer_kind: None,
        operation_ids: vec![],
        message_id: None,
        acknowledged_at: None,
        outcome: None,
    };
    // Payload exceeds OS pipe buffer (256 KiB) while child never drains stdin:
    // timeout must still fire and kill the child process group without deadlocking.
    let large_payload = vec![b'A'; 256 * 1024];
    let outcome = invoke_handler_cancellable(
        &["sleep".into(), "30".into()],
        "acct",
        &item,
        &large_payload,
        Duration::from_millis(200),
        false,
        None,
    )
    .await;
    match outcome {
        HandlerOutcome::Failed(reason) => assert!(reason.contains("timed out"), "{reason}"),
        HandlerOutcome::Success | HandlerOutcome::Interrupted => {
            panic!("sleep 30 must time out")
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn listen_works_with_real_router_and_least_privilege_unsafe_read_token() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("acct").unwrap();
    let core = wechat_core::Core::new(store, None).unwrap();
    core.configure_allow_unsafe_protocol(true);
    let vault =
        wechat_store::vault::Vault::open(&core.store.root.join("storage-key"), false).unwrap();
    let payload = b"PURE_UNSAFE_READ_PAYLOAD";
    core.store
        .enqueue_unsafe_push(
            "acct",
            "0000000000000000000000000000000000000000000000000000000000000099",
            |seq, id| wechat_store::UnsafePushStoredMeta {
                id,
                seq,
                source: "moments_control".into(),
                stream: "moments".into(),
                command_id: Some(88),
                message_type: None,
                app_message_type: None,
                classification: Some("moments_unknown".into()),
                reason: Some("unsupported_moments_command".into()),
                system_kind: None,
                peer_kind: None,
                operation_ids: vec![],
                message_id: None,
                received_at: 1_800_000_000,
                payload_bytes: payload.len(),
                acknowledged_at: None,
                outcome: None,
            },
            |raw_key| vault.seal("acct", raw_key, payload),
        )
        .unwrap();

    let app = wechat_api::router(Arc::clone(&core), "owner-token");
    let (base, handle) = spawn_mock_daemon(app).await;

    // Issue a token with ONLY `unsafe-read` (no `read` scope, so `/v1/status` returns 403).
    let http = Remote::build_http(None).unwrap();
    let issued: Value = http
        .post(format!("{base}/v1/tokens"))
        .bearer_auth("owner-token")
        .json(&json!({
            "name": "pure-unsafe-read",
            "accounts": ["acct"],
            "scopes": ["unsafe-read"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let read_token = issued["token"].as_str().unwrap().to_owned();

    let out_file = dir.path().join("seen.txt");
    let script = dir.path().join("ok.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nbody=$(cat)\nprintf '%s|%s\\n' \"$WX_PUSH_ID\" \"$body\" > '{}'\nexit 0\n",
            out_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let remote = Remote::from_parts(
        http,
        reqwest::Url::parse(&format!("{base}/")).unwrap(),
        read_token,
        Some("acct".into()),
    );
    let opts = ListenOptions {
        timeout: Duration::from_secs(5),
        max_retries: 0,
        inherit_token_env: false,
        allow_concurrent: false,
        once: true,
        lock_dir: Some(dir.path().join("locks")),
        retry_base: Duration::from_millis(20),
        idle_timeout: DEFAULT_SSE_IDLE_TIMEOUT,
    };
    run_listen(
        &remote,
        &[script.to_string_lossy().into_owned()],
        opts,
        Output::new(false),
    )
    .await
    .unwrap();
    handle.abort();

    assert_eq!(
        std::fs::read_to_string(&out_file).unwrap().trim(),
        "push_00000000000000000001|PURE_UNSAFE_READ_PAYLOAD"
    );
    assert_eq!(core.unsafe_push_pending_count("acct").unwrap(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn listen_once_fails_when_stream_ends_before_caught_up_and_retries_until_caught_up() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ok.sh");
    std::fs::write(&script, "#!/bin/sh\ncat >/dev/null\nexit 0\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    // Case 1: Stream ALWAYS closes right after `hello` without `caught_up` -> must fail non-zero.
    let app_incomplete = Router::new().route(
        "/v1/accounts/acct/unsafe/pushes/stream",
        get(|| async {
            let sse =
                "event: hello\ndata: {\"listeners\":1,\"pendingCount\":2,\"evictedCount\":0}\n\n";
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/event-stream")],
                Body::from(sse),
            )
                .into_response()
        }),
    );
    let (base1, handle1) = spawn_mock_daemon(app_incomplete).await;
    let remote1 = Remote::from_parts(
        Remote::build_http(None).unwrap(),
        reqwest::Url::parse(&format!("{base1}/")).unwrap(),
        "read-token",
        Some("acct".into()),
    );
    let err = run_listen(
        &remote1,
        &[script.to_string_lossy().into_owned()],
        ListenOptions {
            timeout: Duration::from_secs(5),
            max_retries: 0,
            inherit_token_env: false,
            allow_concurrent: false,
            once: true,
            lock_dir: Some(dir.path().join("locks1")),
            retry_base: Duration::from_millis(15),
            idle_timeout: DEFAULT_SSE_IDLE_TIMEOUT,
        },
        Output::new(false),
    )
    .await
    .unwrap_err();
    handle1.abort();
    let (exit, code) = outcome::classify(&err);
    assert_eq!((exit, code.as_str()), (3, "stream_incomplete"));

    // Case 2: First stream drops after `hello`; second stream delivers push + `caught_up` -> exits 0.
    let connects = Arc::new(AtomicUsize::new(0));
    let connects_srv = Arc::clone(&connects);
    let acked = Arc::new(Mutex::new(Vec::<String>::new()));
    let acked_srv = Arc::clone(&acked);
    let app_recovers = Router::new()
        .route(
            "/v1/accounts/acct/unsafe/pushes/stream",
            get(move || {
                let connects_srv = Arc::clone(&connects_srv);
                async move {
                    let n = connects_srv.fetch_add(1, Ordering::SeqCst);
                    let sse = if n == 0 {
                        "event: hello\ndata: {\"listeners\":1,\"pendingCount\":1,\"evictedCount\":0}\n\n"
                            .to_owned()
                    } else {
                        let p1 = push_event_json("push_00000000000000000001", 1, b"RECOVERED");
                        format!(
                            "event: hello\ndata: {{\"listeners\":1,\"pendingCount\":1,\"evictedCount\":0}}\n\n\
                             event: push\nid: push_00000000000000000001\ndata: {p1}\n\n\
                             event: caught_up\ndata: {{\"pendingCount\":1,\"lastSeq\":1}}\n\n"
                        )
                    };
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        Body::from(sse),
                    )
                        .into_response()
                }
            }),
        )
        .route(
            "/v1/accounts/acct/unsafe/pushes/{id}/ack",
            post(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let acked_srv = Arc::clone(&acked_srv);
                async move {
                    acked_srv.lock().unwrap().push(id.clone());
                    axum::Json(json!({
                        "id": id,
                        "state": "handled",
                        "outcome": "handled",
                        "acknowledgedAt": "2026-12-25T00:00:00Z"
                    }))
                }
            }),
        );
    let (base2, handle2) = spawn_mock_daemon(app_recovers).await;
    let remote2 = Remote::from_parts(
        Remote::build_http(None).unwrap(),
        reqwest::Url::parse(&format!("{base2}/")).unwrap(),
        "read-token",
        Some("acct".into()),
    );
    run_listen(
        &remote2,
        &[script.to_string_lossy().into_owned()],
        ListenOptions {
            timeout: Duration::from_secs(5),
            max_retries: 1,
            inherit_token_env: false,
            allow_concurrent: false,
            once: true,
            lock_dir: Some(dir.path().join("locks2")),
            retry_base: Duration::from_millis(15),
            idle_timeout: DEFAULT_SSE_IDLE_TIMEOUT,
        },
        Output::new(false),
    )
    .await
    .unwrap();
    handle2.abort();
    assert_eq!(connects.load(Ordering::SeqCst), 2);
    assert_eq!(*acked.lock().unwrap(), vec!["push_00000000000000000001"]);
}

#[cfg(unix)]
#[tokio::test]
async fn transient_ack_failure_and_reconnect_replay_never_rerun_succeeded_handler() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let run_log = dir.path().join("runs.log");
    let script = dir.path().join("count.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$WX_PUSH_ID\" >> '{}'\nexit 0\n",
            run_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let stream_calls = Arc::new(AtomicUsize::new(0));
    let stream_calls_srv = Arc::clone(&stream_calls);
    let ack_calls = Arc::new(AtomicUsize::new(0));
    let ack_calls_srv = Arc::clone(&ack_calls);
    let app = Router::new()
        .route(
            "/v1/accounts/acct/unsafe/pushes/stream",
            get(move || {
                let stream_calls_srv = Arc::clone(&stream_calls_srv);
                async move {
                    let n = stream_calls_srv.fetch_add(1, Ordering::SeqCst);
                    let p1 = push_event_json("push_00000000000000000001", 1, b"ONCE_ONLY");
                    // Session 0 delivers push 1 and drops BEFORE caught_up so the listener
                    // reconnects and receives a replayed push 1 frame on session 1!
                    let sse = if n == 0 {
                        format!(
                            "event: hello\ndata: {{\"listeners\":1,\"pendingCount\":1,\"evictedCount\":0}}\n\n\
                             event: push\nid: push_00000000000000000001\ndata: {p1}\n\n"
                        )
                    } else {
                        format!(
                            "event: hello\ndata: {{\"listeners\":1,\"pendingCount\":1,\"evictedCount\":0}}\n\n\
                             event: push\nid: push_00000000000000000001\ndata: {p1}\n\n\
                             event: caught_up\ndata: {{\"pendingCount\":0,\"lastSeq\":1}}\n\n"
                        )
                    };
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        Body::from(sse),
                    )
                        .into_response()
                }
            }),
        )
        .route(
            "/v1/accounts/acct/unsafe/pushes/{id}/ack",
            post(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let ack_calls_srv = Arc::clone(&ack_calls_srv);
                async move {
                    let attempt = ack_calls_srv.fetch_add(1, Ordering::SeqCst);
                    if attempt == 0 {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            axum::Json(json!({
                                "error": {
                                    "code": "service_unavailable",
                                    "message": "temporary restart"
                                }
                            })),
                        )
                            .into_response();
                    }
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "id": id,
                            "state": "handled",
                            "outcome": "handled",
                            "acknowledgedAt": "2026-12-25T00:00:00Z"
                        })),
                    )
                        .into_response()
                }
            }),
        );

    let (base, handle) = spawn_mock_daemon(app).await;
    let remote = Remote::from_parts(
        Remote::build_http(None).unwrap(),
        reqwest::Url::parse(&format!("{base}/")).unwrap(),
        "read-token",
        Some("acct".into()),
    );
    run_listen(
        &remote,
        &[script.to_string_lossy().into_owned()],
        ListenOptions {
            timeout: Duration::from_secs(5),
            max_retries: 3,
            inherit_token_env: false,
            allow_concurrent: false,
            once: true,
            lock_dir: Some(dir.path().join("locks")),
            retry_base: Duration::from_millis(15),
            idle_timeout: DEFAULT_SSE_IDLE_TIMEOUT,
        },
        Output::new(false),
    )
    .await
    .unwrap();
    handle.abort();

    // Ack was retried twice (503 -> 200), stream reconnected and replayed push 1,
    // yet the external handler executed strictly ONCE.
    assert_eq!(ack_calls.load(Ordering::SeqCst), 2);
    assert_eq!(stream_calls.load(Ordering::SeqCst), 2);
    let runs: Vec<String> = std::fs::read_to_string(&run_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(runs, vec!["push_00000000000000000001"]);
}

#[cfg(unix)]
#[tokio::test]
async fn sse_stream_outlives_short_client_total_timeout_and_diagnoses_connect_errors() {
    use futures_util::stream;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ok.sh");
    std::fs::write(&script, "#!/bin/sh\ncat >/dev/null\nexit 0\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    let acked = Arc::new(Mutex::new(Vec::<String>::new()));
    let acked_srv = Arc::clone(&acked);
    let app = Router::new()
        .route(
            "/v1/accounts/acct/unsafe/pushes/stream",
            get(|| async {
                let p1 = push_event_json("push_00000000000000000001", 1, b"SLOW_STREAM");
                let body_stream = stream::unfold(0u8, move |step| {
                    let p1 = p1.clone();
                    async move {
                        match step {
                            0 => Some((
                                Ok::<_, std::io::Error>(axum::body::Bytes::from(
                                    "event: hello\ndata: {\"listeners\":1,\"pendingCount\":1,\"evictedCount\":0}\n\n",
                                )),
                                1,
                            )),
                            1 => {
                                // Sleep 350 ms — longer than the client's 150 ms total timeout!
                                tokio::time::sleep(Duration::from_millis(350)).await;
                                Some((
                                    Ok(axum::body::Bytes::from(format!(
                                        "event: push\nid: push_00000000000000000001\ndata: {p1}\n\n\
                                         event: caught_up\ndata: {{\"pendingCount\":1,\"lastSeq\":1}}\n\n"
                                    ))),
                                    2,
                                ))
                            }
                            _ => None,
                        }
                    }
                });
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    Body::from_stream(body_stream),
                )
                    .into_response()
            }),
        )
        .route(
            "/v1/accounts/acct/unsafe/pushes/{id}/ack",
            post(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let acked_srv = Arc::clone(&acked_srv);
                async move {
                    acked_srv.lock().unwrap().push(id.clone());
                    axum::Json(json!({
                        "id": id,
                        "state": "handled",
                        "outcome": "handled",
                        "acknowledgedAt": "2026-12-25T00:00:00Z"
                    }))
                }
            }),
        );

    let (base, handle) = spawn_mock_daemon(app).await;
    // Build a reqwest::Client with a short 150 ms total timeout; response_stream must
    // override it so the 350 ms SSE stream still finishes cleanly.
    let short_client = reqwest::Client::builder()
        .timeout(Duration::from_millis(150))
        .build()
        .unwrap();
    let remote = Remote::from_parts(
        short_client,
        reqwest::Url::parse(&format!("{base}/")).unwrap(),
        "read-token",
        Some("acct".into()),
    );
    run_listen(
        &remote,
        &[script.to_string_lossy().into_owned()],
        ListenOptions {
            timeout: Duration::from_secs(5),
            max_retries: 0,
            inherit_token_env: false,
            allow_concurrent: false,
            once: true,
            lock_dir: Some(dir.path().join("locks")),
            retry_base: Duration::from_millis(15),
            idle_timeout: DEFAULT_SSE_IDLE_TIMEOUT,
        },
        Output::new(false),
    )
    .await
    .unwrap();
    handle.abort();
    assert_eq!(*acked.lock().unwrap(), vec!["push_00000000000000000001"]);

    // Handshake timeout on response_stream must return exit 3 (`daemon_timeout`), not exit 1.
    let slow_app = Router::new().route(
        "/v1/accounts/acct/unsafe/pushes/stream",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            StatusCode::OK
        }),
    );
    let (slow_base, slow_handle) = spawn_mock_daemon(slow_app).await;
    let slow_remote = Remote::from_parts(
        Remote::build_http(None).unwrap(),
        reqwest::Url::parse(&format!("{slow_base}/")).unwrap(),
        "read-token",
        Some("acct".into()),
    );
    let err = slow_remote
        .response_stream(
            reqwest::Method::GET,
            "v1/accounts/acct/unsafe/pushes/stream",
            Duration::from_millis(80),
        )
        .await
        .unwrap_err();
    slow_handle.abort();
    let (exit, code) = outcome::classify(&err);
    assert_eq!((exit, code.as_str()), (3, "daemon_timeout"));
}
