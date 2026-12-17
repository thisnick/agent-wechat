use super::*;
use crate::tests::{call, setup, OWNER};
use axum::body::to_bytes;
use serde_json::json;
use tower::ServiceExt;

async fn request_full(
    app: Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = axum::http::Request::builder().method(method).uri(path);
    if let Some(t) = token {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }
    let req = match body {
        Some(payload) => builder
            .header("content-type", "application/json")
            .body(axum::body::Body::from(payload.to_string()))
            .unwrap(),
        None => builder.body(axum::body::Body::empty()).unwrap(),
    };
    let response = app.oneshot(req).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, value)
}

#[tokio::test]
async fn status_reports_owner_and_scoped_auth_context_and_records_last_used() {
    let (_t, _core, app) = setup();
    let (status, v) = call(app.clone(), "GET", "/v1/status", Some(OWNER), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["auth"]["kind"], "owner");
    assert_eq!(v["auth"]["canManageTokens"], true);
    assert_eq!(v["auth"]["accounts"], json!(["*"]));
    assert!(v["auth"].get("tokenId").is_none());

    let (status, headers, issued) = request_full(
        app.clone(),
        "POST",
        "/v1/tokens",
        Some(OWNER),
        Some(json!({
            "name": "Message archiver",
            "accounts": ["one"],
            "scopes": ["media", "read"],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let raw_token = issued["token"].as_str().unwrap().to_owned();
    assert!(raw_token.starts_with("wxk_"));
    assert_eq!(raw_token.len(), 68);
    assert_eq!(issued["grant"]["tokenPrefix"], &raw_token[..12]);
    assert_eq!(issued["grant"]["scopes"], json!(["read", "media"]));
    assert!(issued["grant"]["createdAt"].is_i64());
    assert!(issued["grant"].get("lastUsedAt").is_none());
    assert!(issued["grant"].get("digest").is_none());

    // Scoped token sees its own auth summary in /v1/status and cannot manage /v1/tokens.
    let (status, scoped_status) =
        call(app.clone(), "GET", "/v1/status", Some(&raw_token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(scoped_status["auth"]["kind"], "scoped");
    assert_eq!(scoped_status["auth"]["canManageTokens"], false);
    assert_eq!(scoped_status["auth"]["tokenId"], issued["grant"]["id"]);
    assert_eq!(scoped_status["auth"]["tokenName"], "Message archiver");
    assert_eq!(scoped_status["auth"]["accounts"], json!(["one"]));
    assert_eq!(scoped_status["auth"]["scopes"], json!(["read", "media"]));

    let (status, err) = call(app.clone(), "GET", "/v1/tokens", Some(&raw_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(err["error"]["code"], "owner_token_required");

    // Listing as owner shows lastUsedAt recorded and carries Cache-Control: no-store.
    let (status, list_headers, listed) =
        request_full(app.clone(), "GET", "/v1/tokens", Some(OWNER), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        list_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], issued["grant"]["id"]);
    assert_eq!(items[0]["tokenPrefix"], &raw_token[..12]);
    assert!(items[0]["lastUsedAt"].is_i64());

    // Revoking sets revoked=true + revokedAt and rejects subsequent calls immediately.
    let token_id = issued["grant"]["id"].as_str().unwrap();
    let (status, revoke_headers, revoked) = request_full(
        app.clone(),
        "DELETE",
        &format!("/v1/tokens/{token_id}"),
        Some(OWNER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        revoke_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(revoked["revoked"], true);

    let (status, _) = call(app.clone(), "GET", "/v1/status", Some(&raw_token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (_, listed_after) = call(app, "GET", "/v1/tokens", Some(OWNER), None).await;
    assert_eq!(listed_after["items"][0]["revoked"], true);
    assert!(listed_after["items"][0]["revokedAt"].is_i64());
}

#[tokio::test]
async fn issue_token_returns_structured_400_codes_including_past_expiry() {
    let (_t, _core, app) = setup();
    let past = wechat_store::unix_seconds() - 60;
    for (body, expected_status, expected_code) in [
        (
            json!({"name": "   ", "accounts": ["*"], "scopes": ["read"]}),
            StatusCode::BAD_REQUEST,
            "invalid_token_name",
        ),
        (
            json!({"name": "bad", "accounts": [], "scopes": ["read"]}),
            StatusCode::BAD_REQUEST,
            "invalid_token_accounts",
        ),
        (
            json!({"name": "bad", "accounts": ["*", "one"], "scopes": ["read"]}),
            StatusCode::BAD_REQUEST,
            "invalid_token_accounts",
        ),
        (
            json!({"name": "bad", "accounts": ["*"], "scopes": ["unknown"]}),
            StatusCode::BAD_REQUEST,
            "invalid_token_scopes",
        ),
        (
            json!({"name": "expired", "accounts": ["*"], "scopes": ["read"], "expiresAt": past}),
            StatusCode::BAD_REQUEST,
            "invalid_token_expiry",
        ),
        (
            json!({"name": "missing", "accounts": ["no-such-account"], "scopes": ["read"]}),
            StatusCode::NOT_FOUND,
            "account_not_found",
        ),
    ] {
        let (status, v) = call(app.clone(), "POST", "/v1/tokens", Some(OWNER), Some(body)).await;
        assert_eq!(status, expected_status, "{v}");
        assert_eq!(v["error"]["code"], expected_code, "{v}");
    }
}
