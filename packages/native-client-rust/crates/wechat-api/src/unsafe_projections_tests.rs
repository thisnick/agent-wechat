use super::*;
use axum::body::{to_bytes, Body};
use axum::http::header;
use tower::ServiceExt;

async fn send_req(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    body: String,
) -> (u16, Option<String>, Value) {
    let req = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap();
    let response: axum::response::Response = app.clone().oneshot(req).await.unwrap();
    let status = response.status().as_u16();
    let cache_control = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    (status, cache_control, json)
}

#[tokio::test]
async fn unsafe_projections_routes_enforce_switch_scope_no_store_and_auth_before_parse() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    store.create_account("two").unwrap();
    let core = Core::new(store, None).unwrap();
    let owner = "0123456789abcdef0123456789abcdef";
    let app = crate::router(core.clone(), owner);

    let (_, _, admin_issued) = send_req(
        &app,
        owner,
        "POST",
        "/v1/tokens",
        r#"{"name":"admin","accounts":["one"],"scopes":["admin","send"]}"#.into(),
    )
    .await;
    let admin_tok = admin_issued["token"].as_str().unwrap().to_owned();

    let (_, _, rpc_issued) = send_req(
        &app,
        owner,
        "POST",
        "/v1/tokens",
        r#"{"name":"rpc","accounts":["one"],"scopes":["unsafe-rpc","unsafe-read"]}"#.into(),
    )
    .await;
    let rpc_tok = rpc_issued["token"].as_str().unwrap().to_owned();

    let (mint_st, _, save_issued) = send_req(
        &app,
        owner,
        "POST",
        "/v1/tokens",
        r#"{"name":"save","accounts":["one"],"scopes":["unsafe-save"]}"#.into(),
    )
    .await;
    assert_eq!(mint_st, 200);
    let save_tok = save_issued["token"].as_str().unwrap().to_owned();

    let (_, _, wrong_acct_issued) = send_req(
        &app,
        owner,
        "POST",
        "/v1/tokens",
        r#"{"name":"save-two","accounts":["two"],"scopes":["unsafe-save"]}"#.into(),
    )
    .await;
    let wrong_acct_tok = wrong_acct_issued["token"].as_str().unwrap().to_owned();

    // Owner auth context must not claim unsafe-save directly.
    let (ctx_st, _, ctx) = send_req(&app, owner, "GET", "/v1/status", String::new()).await;
    assert_eq!(ctx_st, 200);
    let owner_scopes: Vec<&str> = ctx["auth"]["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(!owner_scopes.contains(&"unsafe-save"));

    let path = "/v1/accounts/one/unsafe/projections/messages";
    let undo_path = "/v1/accounts/one/unsafe/projections/uproj_000000000000000000000000";
    let body = json!({
        "threadId": "wxid_peer",
        "direction": "outgoing",
        "messageType": 1,
        "serverId": "12345",
        "createTime": 1_700_000_000,
        "content": "hello",
        "summary": "hello"
    })
    .to_string();

    // Switch OFF: wrong account gets 403 forbidden; owner/admin/save get 403 unsafe_protocol_disabled.
    let (st, cc, res) = send_req(&app, &wrong_acct_tok, "POST", path, body.clone()).await;
    assert_eq!(
        (st, cc.as_deref(), res["error"]["code"].as_str()),
        (403, Some("no-store"), Some("forbidden"))
    );
    for tok in [owner, &admin_tok, &save_tok] {
        let (st, cc, res) = send_req(&app, tok, "POST", path, body.clone()).await;
        assert_eq!(
            (st, cc.as_deref(), res["error"]["code"].as_str()),
            (403, Some("no-store"), Some("unsafe_protocol_disabled"))
        );
    }

    // Switch ON: owner, admin, and unsafe-rpc/unsafe-read tokens are refused with unsafe_save_scope_required.
    core.configure_allow_unsafe_protocol(true);
    for tok in [owner, &admin_tok, &rpc_tok] {
        let (st, cc, res) = send_req(&app, tok, "POST", path, body.clone()).await;
        assert_eq!(
            (st, cc.as_deref(), res["error"]["code"].as_str()),
            (403, Some("no-store"), Some("unsafe_save_scope_required"))
        );
        let (ust, ucc, ures) = send_req(&app, tok, "DELETE", undo_path, String::new()).await;
        assert_eq!(
            (ust, ucc.as_deref(), ures["error"]["code"].as_str()),
            (403, Some("no-store"), Some("unsafe_save_scope_required"))
        );
    }

    // Auth runs BEFORE body parsing: malformed JSON with owner token gets 403, not 400.
    let secret_marker = "SECRET_UNSAFE_PROJ_JSON_MARKER";
    let malformed = format!("{{\"content\":\"{secret_marker}");
    let (st, cc, res) = send_req(&app, owner, "POST", path, malformed.clone()).await;
    assert_eq!(
        (st, cc.as_deref(), res["error"]["code"].as_str()),
        (403, Some("no-store"), Some("unsafe_save_scope_required"))
    );
    assert!(!res.to_string().contains(secret_marker));

    // Dedicated unsafe-save token with malformed JSON gets body-free 400 invalid_unsafe_projection.
    let (st, cc, res) = send_req(&app, &save_tok, "POST", path, malformed).await;
    assert_eq!(
        (st, cc.as_deref(), res["error"]["code"].as_str()),
        (400, Some("no-store"), Some("invalid_unsafe_projection"))
    );
    assert!(!res.to_string().contains(secret_marker));

    // Dedicated unsafe-save token on DELETE for missing projection gets 404 unsafe_projection_not_found.
    let (st, cc, res) = send_req(&app, &save_tok, "DELETE", undo_path, String::new()).await;
    assert_eq!(
        (st, cc.as_deref(), res["error"]["code"].as_str()),
        (404, Some("no-store"), Some("unsafe_projection_not_found"))
    );
}
