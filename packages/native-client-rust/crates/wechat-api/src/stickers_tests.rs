//! The sticker routes reach the account through `StickerAccount`. Its typed
//! identities reject a malformed ID before any lookup, and the account check
//! still comes first.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;
use wechat_core::Core;
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";
const SAVED: &str = "abcdef0123456789abcdef0123456789";

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = router(core.clone(), OWNER);
    (temp, core, app)
}

/// Give account `one` an official profile whose Saved collection holds `SAVED`.
fn save_one(core: &Core) {
    let (location, keys) = crate::test_accounts::profile(core);
    wechat_profile::apply_saved_stickers(
        &location,
        &keys,
        &wechat_profile::SavedStickerProjection {
            order: vec![SAVED.into()],
            removed_metadata: vec![],
            records: vec![wechat_profile::SavedStickerRecord {
                id: SAVED.into(),
                cdn_url: "https://wxapp.tc.qq.com/synthetic-unfetched".into(),
                ..Default::default()
            }],
        },
        &wechat_profile::WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "http-sticker-handle-fixture".into(),
        },
    )
    .unwrap();
}

/// Send one owner request with an idempotency key; return the status and the JSON body.
async fn send(app: Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    send_with_key(app, method, uri, body, Some("sticker-handle-test")).await
}

/// Like `send`, with the idempotency key given or left out.
async fn send_with_key(
    app: Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    key: Option<&str>,
) -> (StatusCode, Value) {
    send_matching(app, method, uri, body, key, None).await
}

/// Like `send_with_key`, with an `If-Match` collection revision when given.
async fn send_matching(
    app: Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    key: Option<&str>,
    revision: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {OWNER}"));
    if let Some(key) = key {
        request = request.header("idempotency-key", key);
    }
    if let Some(revision) = revision {
        request = request.header("if-match", revision);
    }
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let body = body.map_or_else(Body::empty, |v| Body::from(serde_json::to_vec(&v).unwrap()));
    let response = app.oneshot(request.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

fn error(status: StatusCode, body: &Value) -> (StatusCode, &str) {
    (status, body["error"]["code"].as_str().unwrap_or_default())
}

#[tokio::test]
async fn saved_item_reads_canonicalize_the_id_and_reject_a_malformed_one() {
    let (_temp, core, app) = setup();
    save_one(&core);
    let item = |id: &str| format!("/v1/accounts/one/custom-stickers/{id}");
    // An uppercase spelling names the same item, as PATCH and DELETE on this path already accept.
    let (status, body) = send(app.clone(), "GET", &item(&SAVED.to_uppercase()), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], SAVED);
    // Before routing through the handle this was 404 custom_sticker_not_found.
    let (status, body) = send(app.clone(), "GET", &item("not-a-sticker"), None).await;
    assert_eq!(
        error(status, &body),
        (StatusCode::BAD_REQUEST, "invalid_sticker_id")
    );
    let (status, body) = send(app.clone(), "GET", &item(&"0".repeat(32)), None).await;
    assert_eq!(
        error(status, &body),
        (StatusCode::NOT_FOUND, "custom_sticker_not_found")
    );
    let (status, body) = send(
        app,
        "GET",
        "/v1/accounts/nobody/custom-stickers/not-a-sticker",
        None,
    )
    .await;
    assert_eq!(
        error(status, &body),
        (StatusCode::NOT_FOUND, "account_not_found")
    );
}

#[tokio::test]
async fn saved_original_downloads_reject_a_malformed_sticker_id() {
    let (_temp, core, app) = setup();
    save_one(&core);
    // Signed in: an account that isn't gets 409 auth_required before the lookup.
    crate::test_accounts::sign_in(&core);
    let uri = "/v1/accounts/one/sticker-downloads";
    // Before routing through the handle this was 404 custom_sticker_not_found.
    let (status, body) = send(
        app.clone(),
        "POST",
        uri,
        Some(json!({"stickerId":"not-a-sticker"})),
    )
    .await;
    assert_eq!(
        error(status, &body),
        (StatusCode::BAD_REQUEST, "invalid_sticker_id")
    );
    let (status, body) = send(
        app.clone(),
        "POST",
        uri,
        Some(json!({"stickerId":"0".repeat(32)})),
    )
    .await;
    assert_eq!(
        error(status, &body),
        (StatusCode::NOT_FOUND, "custom_sticker_not_found")
    );
    let (status, body) = send(app, "POST", uri, Some(json!({}))).await;
    assert_eq!(
        error(status, &body),
        (StatusCode::BAD_REQUEST, "invalid_sticker_download")
    );
    assert!(core.store.queued_media_jobs("one").unwrap().is_empty());
}

#[tokio::test]
async fn preparation_references_reject_a_malformed_id() {
    let (_temp, core, app) = setup();
    let long = "x".repeat(101);
    // Before routing through the handle this was 404 not_found.
    let (status, body) = send(
        app.clone(),
        "GET",
        &format!("/v1/accounts/one/sticker-preparations/{long}"),
        None,
    )
    .await;
    assert_eq!(
        error(status, &body),
        (StatusCode::BAD_REQUEST, "invalid_request")
    );
    let (status, body) = send(
        app.clone(),
        "GET",
        "/v1/accounts/one/sticker-preparations/job_unknown",
        None,
    )
    .await;
    assert_eq!(error(status, &body), (StatusCode::NOT_FOUND, "not_found"));
    let add = |id: &str| json!({"source":{"kind":"prepared","preparationId":id}});
    // Before routing through the handle admission ran first; signed out, that was 409 auth_required.
    let uri = "/v1/accounts/one/custom-stickers";
    let (status, body) = send(app.clone(), "POST", uri, Some(add(&long))).await;
    assert_eq!(
        error(status, &body),
        (StatusCode::BAD_REQUEST, "invalid_request")
    );
    let (status, body) = send(app, "POST", uri, Some(add("job_unknown"))).await;
    assert_eq!(
        error(status, &body),
        (StatusCode::CONFLICT, "auth_required")
    );
    assert!(core.store.queued_media_jobs("one").unwrap().is_empty());
}

#[tokio::test]
async fn the_account_and_key_checks_still_come_before_the_id_check() {
    let (_temp, core, app) = setup();
    let bad_add = json!({"source":{"kind":"prepared","preparationId":"x".repeat(101)}});
    for (method, uri, body) in [
        (
            "GET",
            "/v1/accounts/nobody/sticker-preparations/a%01b".to_string(),
            None,
        ),
        (
            "POST",
            "/v1/accounts/nobody/sticker-downloads".to_string(),
            Some(json!({"stickerId":"not-a-sticker"})),
        ),
        (
            "POST",
            "/v1/accounts/nobody/custom-stickers".to_string(),
            Some(bad_add),
        ),
    ] {
        let (status, body) = send(app.clone(), method, &uri, body).await;
        assert_eq!(
            error(status, &body),
            (StatusCode::NOT_FOUND, "account_not_found"),
            "{method} {uri}"
        );
    }
    // A missing idempotency key is reported before a malformed sticker ID.
    let (status, body) = send_with_key(
        app,
        "POST",
        "/v1/accounts/one/sticker-downloads",
        Some(json!({"stickerId":"not-a-sticker"})),
        None,
    )
    .await;
    assert_eq!(
        error(status, &body),
        (StatusCode::BAD_REQUEST, "idempotency_key_required")
    );
    assert!(core.store.queued_media_jobs("one").unwrap().is_empty());
}

#[tokio::test]
async fn a_preparation_id_with_a_control_character_is_rejected() {
    let (_temp, _core, app) = setup();
    let (status, body) = send(
        app,
        "GET",
        "/v1/accounts/one/sticker-preparations/a%01b",
        None,
    )
    .await;
    assert_eq!(
        error(status, &body),
        (StatusCode::BAD_REQUEST, "invalid_request")
    );
}

/// Sign account `one` out through `POST /logout`, as a user does. Its saved
/// credentials, and so its `account-state`, stay until they are forgotten.
async fn sign_out(core: &Core, app: &Router) {
    crate::test_accounts::sign_in(core);
    let uri = "/v1/accounts/one/logout";
    let (status, _) = send_with_key(app.clone(), "POST", uri, None, Some("sign-out")).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(core.store.runtime("one", "logged-out").unwrap().is_some());
    assert!(core
        .store
        .runtime("one", "account-state")
        .unwrap()
        .is_some());
}

/// Every sticker admission's request for a signed-out account, with the
/// `If-Match` revision the Saved mutations require.
fn sticker_admissions() -> Vec<(&'static str, String, Option<Value>, Option<String>)> {
    use wechat_core::{
        AddCustomStickerRequest, CustomStickerPosition, CustomStickerSource,
        MoveCustomStickerRequest, StickerDownloadRequest, StickerSendKind, StickerSendRequest,
        StickerSendSource, StickerSyncRequest, StickerSyncScope,
    };
    fn json<T: serde::Serialize>(value: &T) -> Value {
        serde_json::to_value(value).unwrap()
    }
    let send = StickerSendRequest {
        kind: StickerSendKind::Sticker,
        thread_id: "peer".into(),
        source: StickerSendSource::Saved {
            sticker_id: SAVED.into(),
        },
        quote: None,
    };
    let download = |pack_id: Option<&str>, sticker_id: Option<&str>, asset_id: Option<&str>| {
        StickerDownloadRequest {
            asset_id: asset_id.map(Into::into),
            sticker_id: sticker_id.map(Into::into),
            pack_id: pack_id.map(Into::into),
        }
    };
    let add = AddCustomStickerRequest {
        source: CustomStickerSource::Prepared {
            preparation_id: "job_unknown".into(),
        },
    };
    let position = CustomStickerPosition { after_id: None };
    let sync = |scope| StickerSyncRequest { scope };
    let revision = Some(format!("\"{}\"", "0".repeat(64)));
    let one = |tail: &str| format!("/v1/accounts/one/{tail}");
    let saved = one(&format!("custom-stickers/{SAVED}"));
    let pack = one("sticker-packs/synthetic.pack/membership");
    vec![
        ("POST", one("sends"), Some(json(&send)), None),
        (
            "POST",
            one("sticker-downloads"),
            Some(json(&download(Some("synthetic.pack"), None, None))),
            None,
        ),
        (
            "POST",
            one("sticker-downloads"),
            Some(json(&download(None, Some(SAVED), None))),
            None,
        ),
        (
            "POST",
            one("sticker-downloads"),
            Some(json(&download(
                None,
                None,
                Some("sticker_preview_synthetic"),
            ))),
            None,
        ),
        ("POST", one("custom-stickers"), Some(json(&add)), None),
        (
            "PATCH",
            saved.clone(),
            Some(json(&MoveCustomStickerRequest { position })),
            revision.clone(),
        ),
        ("DELETE", saved, None, revision),
        ("PUT", pack.clone(), Some(json!({})), None),
        ("DELETE", pack, None, None),
        (
            "POST",
            one("sticker-syncs"),
            Some(json(&sync(StickerSyncScope::Saved))),
            None,
        ),
        (
            "POST",
            one("sticker-syncs"),
            Some(json(&sync(StickerSyncScope::All))),
            None,
        ),
    ]
}

#[tokio::test]
async fn sticker_admissions_report_a_signed_out_account_as_auth_required() {
    let (_temp, core, app) = setup();
    save_one(&core);
    sign_out(&core, &app).await;
    let mut actual = vec![];
    let mut expected = vec![];
    for (method, uri, body, revision) in sticker_admissions() {
        let key = Some("signed-out");
        let preview = body
            .clone()
            .and_then(|body| {
                serde_json::from_value::<wechat_core::StickerDownloadRequest>(body).ok()
            })
            .is_some_and(|request| request.asset_id.is_some());
        let (status, body) =
            send_matching(app.clone(), method, &uri, body, key, revision.as_deref()).await;
        let (status, code) = error(status, &body);
        actual.push(format!("{method} {uri}: {} {code}", status.as_u16()));
        // Before, the requests that take the media fence were 500
        // operation_failed (media_authorization_changed), and a Saved original
        // download that needs a transfer was 202 with a job that fails later.
        // Downloads check the sign-in only when they need a transfer, so an
        // unknown preview asset is still not found.
        let want = if preview {
            "404 not_found"
        } else {
            "409 auth_required"
        };
        expected.push(format!("{method} {uri}: {want}"));
    }
    assert_eq!(actual, expected);
    assert!(core.store.queued_media_jobs("one").unwrap().is_empty());
}
