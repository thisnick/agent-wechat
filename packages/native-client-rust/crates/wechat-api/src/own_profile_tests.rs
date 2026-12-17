//! HTTP route tests for `/v1/accounts/{a}/profile*`: auth scopes, upload bounds,
//! query validation, unknown accounts, and error code mapping.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use wechat_core::Core;
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = router(core.clone(), OWNER);
    (temp, core, app)
}

async fn req(
    app: &Router,
    token: &str,
    method: &str,
    uri: &str,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> (u16, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    if let Some(ct) = content_type {
        builder = builder.header("content-type", ct);
    }
    let response = app
        .clone()
        .oneshot(builder.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn err_code(value: &Value) -> &str {
    value["error"]["code"].as_str().unwrap_or_default()
}

async fn create_scoped_token(app: &Router, name: &str, scopes: &[&str]) -> String {
    let (status, body) = req(
        app,
        OWNER,
        "POST",
        "/v1/tokens",
        Some("application/json"),
        serde_json::to_vec(&serde_json::json!({
            "name": name,
            "accounts": ["one"],
            "scopes": scopes,
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    body["token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn own_profile_routes_enforce_scopes() {
    let (_temp, _core, app) = setup();
    let read_only = create_scoped_token(&app, "read-only", &["read"]).await;
    let media_only = create_scoped_token(&app, "media-only", &["media"]).await;

    // Mutations and QR code require `admin`.
    for (method, path, ct, body) in [
        (
            "PATCH",
            "/v1/accounts/one/profile",
            Some("application/json"),
            b"{}".to_vec(),
        ),
        (
            "PUT",
            "/v1/accounts/one/profile/avatar",
            Some("image/jpeg"),
            vec![1, 2, 3],
        ),
        (
            "PUT",
            "/v1/accounts/one/profile/cover",
            Some("image/jpeg"),
            vec![1, 2, 3],
        ),
        ("GET", "/v1/accounts/one/profile/qr-code", None, Vec::new()),
        (
            "POST",
            "/v1/accounts/one/profile/qr-code/reset",
            None,
            Vec::new(),
        ),
    ] {
        let (status, payload) = req(&app, &read_only, method, path, ct, body).await;
        assert_eq!(
            (status, err_code(&payload)),
            (403, "forbidden"),
            "{method} {path}"
        );
    }

    // Avatar and cover reads require `media`.
    for path in [
        "/v1/accounts/one/profile/avatar",
        "/v1/accounts/one/profile/cover",
    ] {
        let (status, payload) = req(&app, &read_only, "GET", path, None, Vec::new()).await;
        assert_eq!(
            (status, err_code(&payload)),
            (403, "forbidden"),
            "GET {path}"
        );
    }

    // Profile metadata read requires `read`, not `media`.
    let (status, payload) = req(
        &app,
        &media_only,
        "GET",
        "/v1/accounts/one/profile",
        None,
        Vec::new(),
    )
    .await;
    assert_eq!((status, err_code(&payload)), (403, "forbidden"));
}

#[tokio::test]
async fn own_profile_upload_bounds_and_validation() {
    let (_temp, _core, app) = setup();

    // Empty body is rejected with 400 invalid_own_profile_image.
    for path in [
        "/v1/accounts/one/profile/avatar",
        "/v1/accounts/one/profile/cover",
    ] {
        let (status, payload) = req(&app, OWNER, "PUT", path, Some("image/jpeg"), Vec::new()).await;
        assert_eq!(
            (status, err_code(&payload)),
            (400, "invalid_own_profile_image"),
            "empty {path}"
        );
    }

    // Empty JSON patch is rejected with 400 no_own_profile_change.
    let (status, payload) = req(
        &app,
        OWNER,
        "PATCH",
        "/v1/accounts/one/profile",
        Some("application/json"),
        b"{}".to_vec(),
    )
    .await;
    assert_eq!((status, err_code(&payload)), (400, "no_own_profile_change"));

    // Invalid cover offset is rejected with 400 invalid_own_profile_field.
    let (status, payload) = req(
        &app,
        OWNER,
        "PUT",
        "/v1/accounts/one/profile/cover?offset=2.5",
        Some("image/jpeg"),
        vec![0xff, 0xd8, 0xff],
    )
    .await;
    assert_eq!(
        (status, err_code(&payload)),
        (400, "invalid_own_profile_field")
    );

    // Unknown account reports 404 account_not_found.
    let (status, payload) = req(
        &app,
        OWNER,
        "GET",
        "/v1/accounts/nobody/profile",
        None,
        Vec::new(),
    )
    .await;
    assert_eq!((status, err_code(&payload)), (404, "account_not_found"));

    // Signed-out account reports 409 auth_required on live profile reads.
    let (status, payload) = req(
        &app,
        OWNER,
        "GET",
        "/v1/accounts/one/profile?refresh=true",
        None,
        Vec::new(),
    )
    .await;
    assert_eq!((status, err_code(&payload)), (409, "auth_required"));
}

#[test]
fn qr_response_percent_encodes_non_ascii_utf8_footer_header() {
    let footer = "扫一扫上面的二维码图案，加我为朋友。 100%";
    let response = qr_response(wechat_core::OwnQrImage {
        bytes: vec![0x89, b'P', b'N', b'G'],
        media_type: "image/png",
        url: Some("https://u.wechat.com/test".into()),
        style: 0,
        footer: footer.into(),
    });
    assert_eq!(
        response
            .headers()
            .get(QR_CODE_URL_HEADER)
            .and_then(|v| v.to_str().ok()),
        Some("https://u.wechat.com/test")
    );
    let raw_footer = response
        .headers()
        .get(QR_CODE_FOOTER_HEADER)
        .and_then(|v| v.to_str().ok())
        .expect("utf-8 footer must produce a valid ASCII header");
    assert!(raw_footer.is_ascii());
    assert!(raw_footer.contains("%25"));
    assert!(raw_footer.starts_with("%E6%89%AB"));
}

#[test]
fn cover_response_returns_304_when_if_none_match_matches_etag() {
    let sample = || wechat_core::OwnCoverImage {
        bytes: vec![0xff, 0xd8, 0xff, 0xd9],
        media_type: "image/jpeg".into(),
        revision: "deadbeef01234567".into(),
    };

    let fresh = cover_response(sample(), &HeaderMap::new()).unwrap();
    assert_eq!(fresh.status(), StatusCode::OK);
    assert_eq!(
        fresh
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok()),
        Some("\"deadbeef01234567\"")
    );

    let mut matching = HeaderMap::new();
    matching.insert(
        header::IF_NONE_MATCH,
        "\"deadbeef01234567\"".parse().unwrap(),
    );
    let not_modified = cover_response(sample(), &matching).unwrap();
    assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        not_modified
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok()),
        Some("\"deadbeef01234567\"")
    );

    let mut stale = HeaderMap::new();
    stale.insert(
        header::IF_NONE_MATCH,
        "\"0000000000000000\"".parse().unwrap(),
    );
    let refreshed = cover_response(sample(), &stale).unwrap();
    assert_eq!(refreshed.status(), StatusCode::OK);
}
