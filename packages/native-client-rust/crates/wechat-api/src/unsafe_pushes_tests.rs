use super::*;
use axum::body::{to_bytes, Body};
use axum::http::header;
use futures_util::StreamExt;
use tower::ServiceExt;

async fn send_req(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: Option<&str>,
) -> (u16, Option<String>, serde_json::Value) {
    let mut req = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"));
    if body.is_some() {
        req = req.header("content-type", "application/json");
    }
    let response = app
        .clone()
        .oneshot(req.body(Body::from(body.unwrap_or("").to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let cache_control = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let json: serde_json::Value =
        serde_json::from_slice(&bytes).unwrap_or_else(|_| serde_json::json!({}));
    (status, cache_control, json)
}

async fn issue_token(app: &Router, name: &str, scopes: &[&str]) -> String {
    let payload = serde_json::json!({
        "name": name,
        "accounts": ["acct"],
        "scopes": scopes,
    })
    .to_string();
    let (st, _, resp) = send_req(app, "POST", "/v1/tokens", "owner-secret", Some(&payload)).await;
    assert_eq!(st, 200);
    resp["token"].as_str().unwrap().to_owned()
}

fn seed_test_push(core: &Core, marker: &[u8]) {
    let vault =
        wechat_store::vault::Vault::open(&core.store.root.join("storage-key"), false).unwrap();
    core.store
        .enqueue_unsafe_push(
            "acct",
            "0000000000000000000000000000000000000000000000000000000000000001",
            |seq, id| wechat_store::UnsafePushStoredMeta {
                id,
                seq,
                source: "sync_control".into(),
                stream: "message".into(),
                command_id: Some(777),
                message_type: None,
                app_message_type: None,
                classification: Some("unknown_native_command".into()),
                reason: Some("unsupported_sync_control".into()),
                system_kind: None,
                peer_kind: None,
                operation_ids: vec![],
                message_id: None,
                received_at: 1_800_000_000,
                payload_bytes: marker.len(),
                acknowledged_at: None,
                outcome: None,
            },
            |raw_key| vault.seal("acct", raw_key, marker),
        )
        .unwrap();
}

#[tokio::test]
async fn unsafe_pushes_routes_enforce_switch_refuse_owner_admin_and_require_unsafe_read_scope() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("acct").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = router(Arc::clone(&core), "owner-secret");

    // Disabled switch -> 403 unsafe_protocol_disabled + no-store even on bad query/body.
    let (status, cc, body) = send_req(
        &app,
        "GET",
        "/v1/accounts/acct/unsafe/pushes?unknownField=1",
        "owner-secret",
        None,
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["error"]["code"], "unsafe_protocol_disabled");

    let admin_token = issue_token(&app, "admin-key", &["admin", "read"]).await;
    let rpc_only = issue_token(&app, "rpc-key", &["unsafe-rpc"]).await;
    let read_token = issue_token(&app, "read-key", &["unsafe-read"]).await;

    // Enable switch: owner, admin+read, and unsafe-rpc-only must all get 403 unsafe_read_scope_required.
    core.configure_allow_unsafe_protocol(true);
    for token in ["owner-secret", &admin_token, &rpc_only] {
        for (method, path) in [
            ("GET", "/v1/accounts/acct/unsafe/pushes"),
            ("GET", "/v1/accounts/acct/unsafe/pushes/stream"),
            (
                "GET",
                "/v1/accounts/acct/unsafe/pushes/push_00000000000000000001",
            ),
            (
                "POST",
                "/v1/accounts/acct/unsafe/pushes/push_00000000000000000001/ack",
            ),
            ("GET", "/v1/accounts/acct/unsafe/messages/msg_1/raw"),
        ] {
            let (st, cc, body) = send_req(&app, method, path, token, None).await;
            assert_eq!(st, 403, "{method} {path}");
            assert_eq!(cc.as_deref(), Some("no-store"));
            assert_eq!(body["error"]["code"], "unsafe_read_scope_required");
        }
    }

    let (st, cc, list) = send_req(
        &app,
        "GET",
        "/v1/accounts/acct/unsafe/pushes",
        &read_token,
        None,
    )
    .await;
    assert_eq!(
        (st, cc.as_deref(), list["pendingCount"].as_u64()),
        (200, Some("no-store"), Some(0))
    );

    seed_test_push(&core, b"HTTP_SSE_SECRET_MARKER_42");

    // Connect SSE stream and read first two events (hello + push), then disconnect.
    let req = axum::http::Request::builder()
        .method("GET")
        .uri("/v1/accounts/acct/unsafe/pushes/stream")
        .header("authorization", format!("Bearer {read_token}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let mut stream = resp.into_body().into_data_stream();
    let mut collected = String::new();
    while !collected.contains("event: push") {
        let chunk = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .expect("sse chunk")
            .expect("stream open")
            .expect("bytes");
        collected.push_str(&String::from_utf8_lossy(&chunk));
    }
    drop(stream);
    assert!(collected.contains("event: hello"));
    assert!(collected.contains("\"listeners\":1"));
    assert!(collected.contains("push_00000000000000000001"));

    // Still pending after stream disconnect!
    let (st, _, list_after_disc) = send_req(
        &app,
        "GET",
        "/v1/accounts/acct/unsafe/pushes?state=pending",
        &read_token,
        None,
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(list_after_disc["pendingCount"], 1);

    // Explicit ack removes it from pending.
    let (st, cc, acked) = send_req(
        &app,
        "POST",
        "/v1/accounts/acct/unsafe/pushes/push_00000000000000000001/ack",
        &read_token,
        Some(r#"{"outcome":"handled"}"#),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(acked["state"], "handled");

    let (st, _, list_after_ack) = send_req(
        &app,
        "GET",
        "/v1/accounts/acct/unsafe/pushes?state=pending",
        &read_token,
        None,
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(list_after_ack["pendingCount"], 0);
}

#[tokio::test]
async fn sse_replay_emits_caught_up_handles_multi_chunk_ack_and_missing_raw_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("acct").unwrap();
    let core = Core::new(store, None).unwrap();
    core.configure_allow_unsafe_protocol(true);
    let app = router(Arc::clone(&core), "owner-secret");
    let read_token = issue_token(&app, "read-only", &["unsafe-read"]).await;

    // Seed 105 pending pushes (> STREAM_REPLAY_CHUNK = 100), then ack push #1 so
    // the first chunk scans 100 rows and delivers 104 pending pushes across 2 chunks.
    let vault =
        wechat_store::vault::Vault::open(&core.store.root.join("storage-key"), false).unwrap();
    for i in 0..105u64 {
        let digest = format!("{i:064x}");
        let payload = format!("chunk-payload-{i}");
        core.store
            .enqueue_unsafe_push(
                "acct",
                &digest,
                |seq, id| wechat_store::UnsafePushStoredMeta {
                    id,
                    seq,
                    source: "moments_control".into(),
                    stream: "moments".into(),
                    command_id: Some(99),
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
                |raw_key| vault.seal("acct", raw_key, payload.as_bytes()),
            )
            .unwrap();
    }
    core.ack_unsafe_push(
        "acct",
        "push_00000000000000000001",
        wechat_core::UnsafePushAckOutcome::Handled,
    )
    .unwrap();

    let req = axum::http::Request::builder()
        .method("GET")
        .uri("/v1/accounts/acct/unsafe/pushes/stream")
        .header("authorization", format!("Bearer {read_token}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let mut stream = resp.into_body().into_data_stream();
    let mut collected = String::new();
    while !collected.contains("event: caught_up") {
        let chunk = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("sse chunk")
            .expect("stream open")
            .expect("bytes");
        collected.push_str(&String::from_utf8_lossy(&chunk));
    }
    drop(stream);
    assert_eq!(collected.matches("event: push").count(), 104);
    assert!(collected.contains("push_00000000000000000105"));
    assert!(collected.contains("event: caught_up"));

    // Missing raw message must report 404 message_not_found (never media_not_cached).
    let (st, _, err) = send_req(
        &app,
        "GET",
        "/v1/accounts/acct/unsafe/messages/no-such-message/raw",
        &read_token,
        None,
    )
    .await;
    assert_eq!(st, 404);
    assert_eq!(err["error"]["code"], "message_not_found");
}

#[tokio::test]
async fn expired_unsafe_push_returns_410_and_unissued_returns_404() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("acct").unwrap();
    let core = Core::new(store, None).unwrap();
    core.configure_allow_unsafe_protocol(true);
    let app = router(Arc::clone(&core), "owner-secret");
    let read_token = issue_token(&app, "read-exp", &["unsafe-read"]).await;

    let vault =
        wechat_store::vault::Vault::open(&core.store.root.join("storage-key"), false).unwrap();
    for i in 0..515u64 {
        let digest = format!("{i:064x}");
        let payload = format!("evict-{i}");
        core.store
            .enqueue_unsafe_push(
                "acct",
                &digest,
                |seq, id| wechat_store::UnsafePushStoredMeta {
                    id,
                    seq,
                    source: "sync_control".into(),
                    stream: "message".into(),
                    command_id: Some(777),
                    message_type: None,
                    app_message_type: None,
                    classification: Some("unknown_native_command".into()),
                    reason: Some("unsupported_sync_control".into()),
                    system_kind: None,
                    peer_kind: None,
                    operation_ids: vec![],
                    message_id: None,
                    received_at: 1_800_000_000,
                    payload_bytes: payload.len(),
                    acknowledged_at: None,
                    outcome: None,
                },
                |raw_key| vault.seal("acct", raw_key, payload.as_bytes()),
            )
            .unwrap();
    }
    let mut after = 0i64;
    loop {
        let step = core
            .store
            .retention_step("acct", 1_800_000_000, after)
            .unwrap();
        if !step.more {
            break;
        }
        after = step.runtime_after;
    }

    // Seq 1 was issued and evicted -> 410 unsafe_push_expired with Cache-Control: no-store.
    let (st, cc, body) = send_req(
        &app,
        "GET",
        "/v1/accounts/acct/unsafe/pushes/push_00000000000000000001",
        &read_token,
        None,
    )
    .await;
    assert_eq!(st, 410);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["error"]["code"], "unsafe_push_expired");

    let (st, cc, body) = send_req(
        &app,
        "POST",
        "/v1/accounts/acct/unsafe/pushes/push_00000000000000000001/ack",
        &read_token,
        Some(r#"{"outcome":"handled"}"#),
    )
    .await;
    assert_eq!(st, 410);
    assert_eq!(cc.as_deref(), Some("no-store"));
    assert_eq!(body["error"]["code"], "unsafe_push_expired");

    // Unissued seq 9999 -> 404 unsafe_push_not_found.
    let (st, _, body) = send_req(
        &app,
        "GET",
        "/v1/accounts/acct/unsafe/pushes/push_00000000000000009999",
        &read_token,
        None,
    )
    .await;
    assert_eq!(st, 404);
    assert_eq!(body["error"]["code"], "unsafe_push_not_found");
}
