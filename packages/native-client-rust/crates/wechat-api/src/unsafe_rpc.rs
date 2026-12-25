//! Opt-in raw authenticated WeChat RPC route (`POST /v1/accounts/{a}/unsafe/rpc`).
//!
//! Disabled by default (`allowUnsafeProtocol = true` in `server/config.toml`),
//! refuses the owner token and `admin`, requires the exact `unsafe-rpc` scope and
//! `Idempotency-Key`, returns `Cache-Control: no-store`, and never logs or persists
//! request or reply bytes.

use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
use axum::http::header;
use wechat_core::{UnsafeRpcRequest, UnsafeRpcResponse};
use wechat_error::codes;

/// Per-route JSON body cap covering up to 512 KiB decoded payload plus base64 and JSON framing.
const MAX_UNSAFE_RPC_HTTP_BODY_BYTES: usize = 768 * 1024;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/unsafe/rpc", post(post_unsafe_rpc))
        .layer(DefaultBodyLimit::max(MAX_UNSAFE_RPC_HTTP_BODY_BYTES))
        .layer(middleware::from_fn(no_store_response))
}

async fn no_store_response(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

/// Interface listing rows for opt-in unsafe raw RPC routes.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[Route {
    method: "POST",
    path: "/v1/accounts/{a}/unsafe/rpc",
    id: "unsafeRpc",
    tag: "unsafe",
    scope: Scope::Unsafe("unsafe-rpc"),
    idempotency: Idempotency::Required,
    request: Body::Type("UnsafeRpcRequest"),
    query: Body::None,
    response: Body::Type("UnsafeRpcResponse"),
    status: 200,
    sdk: &[],
    summary: "UNSUPPORTED: Send raw bytes on the signed-in short-link session with no blocklist and return the raw reply. Disabled by default (allowUnsafeProtocol = true in server/config.toml), refuses the owner token and admin, requires scope unsafe-rpc and Idempotency-Key. Messages, posts, setting changes and financial requests take effect immediately; sign-in, renewal or sign-out requests can break the live daemon session. Never retried automatically; request and reply bytes are never logged or stored.",
}];

async fn post_unsafe_rpc(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> ApiResult<Response> {
    c.require_unsafe(
        &a,
        "unsafe-rpc",
        app.core.allows_unsafe_protocol(),
        codes::UNSAFE_RPC_SCOPE_REQUIRED,
    )?;
    let key = idempotency_key(&headers)?;
    let raw_bytes = axum::body::to_bytes(body, MAX_UNSAFE_RPC_HTTP_BODY_BYTES)
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                codes::INVALID_RAW_RPC_BODY.as_str(),
            )
        })?;
    let input: UnsafeRpcRequest = serde_json::from_slice(&raw_bytes).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            codes::INVALID_RAW_RPC_REQUEST.as_str(),
        )
    })?;
    let response: UnsafeRpcResponse = app.core.execute_unsafe_rpc(&a, key, &input).await?;
    Ok((StatusCode::OK, Json(response)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use base64::Engine as _;
    use tower::ServiceExt;

    async fn send_req(
        app: &Router,
        token: &str,
        method: &str,
        path: &str,
        key: Option<&str>,
        body: String,
    ) -> (u16, Option<String>, Value) {
        let mut req = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json");
        if let Some(k) = key {
            req = req.header("idempotency-key", k);
        }
        let response: axum::response::Response = app
            .clone()
            .oneshot(req.body(Body::from(body)).unwrap())
            .await
            .unwrap();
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
    async fn unsafe_rpc_route_enforces_switch_refuses_owner_and_admin_and_requires_exact_scope() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        let core = Core::new(store, None).unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        let app = crate::router(core.clone(), owner);

        // Owner token can mint tokens with unsafe-rpc and unsafe-save.
        let (_, _, admin_issued) = send_req(
            &app,
            owner,
            "POST",
            "/v1/tokens",
            None,
            r#"{"name":"admin","accounts":["one"],"scopes":["admin","send"]}"#.into(),
        )
        .await;
        let admin_tok = admin_issued["token"].as_str().unwrap().to_owned();

        let (_, _, save_only_issued) = send_req(
            &app,
            owner,
            "POST",
            "/v1/tokens",
            None,
            r#"{"name":"saver","accounts":["one"],"scopes":["unsafe-save"]}"#.into(),
        )
        .await;
        let save_only_tok = save_only_issued["token"].as_str().unwrap().to_owned();

        let (_, _, wrong_acct_issued) = send_req(
            &app,
            owner,
            "POST",
            "/v1/tokens",
            None,
            r#"{"name":"rpc-two","accounts":["two"],"scopes":["unsafe-rpc"]}"#.into(),
        )
        .await;
        let wrong_acct_tok = wrong_acct_issued["token"].as_str().unwrap().to_owned();

        let (mint_st, _, rpc_issued) = send_req(
            &app,
            owner,
            "POST",
            "/v1/tokens",
            None,
            r#"{"name":"rpc-one","accounts":["one"],"scopes":["unsafe-rpc"]}"#.into(),
        )
        .await;
        assert_eq!(mint_st, 200);
        let rpc_tok = rpc_issued["token"].as_str().unwrap().to_owned();

        // Owner auth context does not claim unsafe-rpc / unsafe-save directly.
        let (ctx_st, _, ctx) =
            send_req(&app, owner, "GET", "/v1/status", None, String::new()).await;
        assert_eq!(ctx_st, 200);
        let owner_scopes: Vec<&str> = ctx["auth"]["scopes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(!owner_scopes.contains(&"unsafe-rpc"));
        assert!(!owner_scopes.contains(&"unsafe-save"));

        let path = "/v1/accounts/one/unsafe/rpc";
        let body = json!({
            "cgi": 222,
            "path": "/cgi-bin/micromsg-bin/sendappmsg",
            "bodyBase64": base64::engine::general_purpose::STANDARD.encode(b"hello")
        })
        .to_string();

        // Off by default: wrong-account key gets `forbidden` (no config leak); allowed-account keys & owner get `unsafe_protocol_disabled`.
        let (st, _, res) = send_req(
            &app,
            &wrong_acct_tok,
            "POST",
            path,
            Some("k0"),
            body.clone(),
        )
        .await;
        assert_eq!(
            (st, res["error"]["code"].as_str()),
            (403, Some("forbidden"))
        );
        for tok in [owner, &admin_tok, &rpc_tok] {
            let (st, _, res) = send_req(&app, tok, "POST", path, Some("k1"), body.clone()).await;
            assert_eq!(
                (st, res["error"]["code"].as_str()),
                (403, Some("unsafe_protocol_disabled"))
            );
        }

        // Switch enabled: owner token, admin/send token, and unsafe-save-only token are ALL refused.
        core.configure_allow_unsafe_protocol(true);
        for tok in [owner, &admin_tok, &save_only_tok] {
            let (st, _, res) = send_req(&app, tok, "POST", path, Some("k2"), body.clone()).await;
            assert_eq!(
                (st, res["error"]["code"].as_str()),
                (403, Some("unsafe_rpc_scope_required"))
            );
        }
        // Wrong-account unsafe-rpc token still gets 403 forbidden.
        let (st, _, res) = send_req(
            &app,
            &wrong_acct_tok,
            "POST",
            path,
            Some("k3"),
            body.clone(),
        )
        .await;
        assert_eq!(
            (st, res["error"]["code"].as_str()),
            (403, Some("forbidden"))
        );

        // Dedicated unsafe-rpc token reaches idempotency & validation checks.
        let (st, _, res) = send_req(&app, &rpc_tok, "POST", path, None, body.clone()).await;
        assert_eq!(
            (st, res["error"]["code"].as_str()),
            (400, Some("idempotency_key_required"))
        );

        // Long transport is rejected cleanly.
        let long_body = json!({
            "transport": "long",
            "cgi": 222,
            "path": "/cgi-bin/micromsg-bin/sendappmsg",
            "bodyBase64": ""
        })
        .to_string();
        let (st, _, res) = send_req(&app, &rpc_tok, "POST", path, Some("k4"), long_body).await;
        assert_eq!(
            (st, res["error"]["code"].as_str()),
            (400, Some("unsupported_transport"))
        );

        // Signed-out account reaches auth_required (409).
        let (st, cc, res) = send_req(&app, &rpc_tok, "POST", path, Some("k5"), body).await;
        assert_eq!(
            (st, cc.as_deref(), res["error"]["code"].as_str()),
            (409, Some("no-store"), Some("auth_required"))
        );
    }

    #[tokio::test]
    async fn malformed_json_still_enforces_auth_gating_and_never_echoes_secret_text() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        let core = Core::new(store, None).unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        let app = crate::router(core.clone(), owner);

        let (_, _, rpc_issued) = send_req(
            &app,
            owner,
            "POST",
            "/v1/tokens",
            None,
            r#"{"name":"rpc-one","accounts":["one"],"scopes":["unsafe-rpc"]}"#.into(),
        )
        .await;
        let rpc_tok = rpc_issued["token"].as_str().unwrap().to_owned();
        let (_, _, wrong_issued) = send_req(
            &app,
            owner,
            "POST",
            "/v1/tokens",
            None,
            r#"{"name":"rpc-two","accounts":["two"],"scopes":["unsafe-rpc"]}"#.into(),
        )
        .await;
        let wrong_tok = wrong_issued["token"].as_str().unwrap().to_owned();

        let path = "/v1/accounts/one/unsafe/rpc";
        let bad_json = r#"{"cgi":"SECRET_JSON_LEAK_MARKER_9911"}"#.to_owned();

        // Off by default: malformed JSON must still hit wrong-account 403 / disabled 403, not 422.
        let (st, cc, res) = send_req(&app, &wrong_tok, "POST", path, None, bad_json.clone()).await;
        assert_eq!(
            (st, cc.as_deref(), res["error"]["code"].as_str()),
            (403, Some("no-store"), Some("forbidden"))
        );
        let (st, cc, res) = send_req(&app, owner, "POST", path, None, bad_json.clone()).await;
        assert_eq!(
            (st, cc.as_deref(), res["error"]["code"].as_str()),
            (403, Some("no-store"), Some("unsafe_protocol_disabled"))
        );

        // Switch enabled: owner token still gets 403 unsafe_rpc_scope_required before body parse.
        core.configure_allow_unsafe_protocol(true);
        let (st, cc, res) = send_req(&app, owner, "POST", path, None, bad_json.clone()).await;
        assert_eq!(
            (st, cc.as_deref(), res["error"]["code"].as_str()),
            (403, Some("no-store"), Some("unsafe_rpc_scope_required"))
        );

        // Authorized caller with malformed/mistyped JSON gets 400 invalid_raw_rpc_request,
        // Cache-Control: no-store, and zero leaked secret text in the response body.
        let (st, cc, res) = send_req(&app, &rpc_tok, "POST", path, Some("k-bad"), bad_json).await;
        assert_eq!(
            (st, cc.as_deref(), res["error"]["code"].as_str()),
            (400, Some("no-store"), Some("invalid_raw_rpc_request"))
        );
        assert!(!res.to_string().contains("SECRET_JSON_LEAK_MARKER_9911"));
    }
}
