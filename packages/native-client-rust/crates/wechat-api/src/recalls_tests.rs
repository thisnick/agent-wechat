use super::*;
use crate::tests::setup;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use tower::ServiceExt;

const SEND: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const READ: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

async fn recall(
    app: &Router,
    token: &str,
    key: Option<&str>,
    messages: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/accounts/one/messages/recall")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    if let Some(key) = key {
        request = request.header("idempotency-key", key);
    }
    let body = Body::from(json!({ "messages": messages }).to_string());
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_batch_recall_needs_the_send_scope_a_key_and_exact_targets() {
    let (_temp, core, app) = setup();
    for (token, scope) in [(READ, "read"), (SEND, "send")] {
        let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
        core.store
            .issue_token(scope, &hash, &["one".into()], &[scope.into()], None)
            .unwrap();
    }
    let valid = json!([{"messageId":"m","serverId":"18446744073709551615"}]);
    let (status, _) = recall(&app, READ, Some("key"), valid.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = recall(&app, SEND, None, valid).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for server in ["0", "01", "18446744073709551616", ""] {
        let targets = json!([{"messageId":"m","serverId":server}]);
        let (status, body) = recall(&app, SEND, Some("key"), targets).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "invalid_recall_server_id");
    }
    let many: Vec<_> = (1..=101)
        .map(|n| json!({"messageId":format!("m{n}"),"serverId":n.to_string()}))
        .collect();
    for targets in [json!([]), json!(many)] {
        let (status, body) = recall(&app, SEND, Some("key"), targets).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "invalid_recall_request");
    }
    let numeric = json!([{"messageId":"m","serverId":9007199254740993u64}]);
    let (status, _) = recall(&app, SEND, Some("key"), numeric).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn a_batch_recall_during_shutdown_reports_service_stopping() {
    let (_temp, core, app) = setup();
    core.shutdown();
    let targets = json!([{"messageId":"m","serverId":"1"}]);
    let (status, body) = recall(&app, crate::tests::OWNER, Some("key"), targets).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "service_stopping");
}
