use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};
use tower::ServiceExt;
use wechat_core::Core;
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";

fn setup_download_api() -> (tempfile::TempDir, Arc<Core>, Router, String, String, String) {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    let account = core.store.account("one").unwrap();
    let (location, keys, _) =
        wechat_profile::initialize_profile(&account.profile_path, &[42; 32]).unwrap();
    let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
    keys.write_new(&keyfile).unwrap();
    core.store.set_keys_file("one", &keyfile).unwrap();

    let opts = |id: &str| wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: id.into(),
    };
    let applied1 = wechat_profile::apply_incoming_text(
        &location,
        &keys,
        &wechat_profile::IncomingText {
            peer: "peer_http".into(),
            own_username: "wxid_self".into(),
            server_message_id: "71001".into(),
            server_sequence: 1,
            create_time: 1_700_000_010,
            content: "Alpha message".into(),
            source_xml: "<msgsource/>".into(),
            unread: false,
        },
        &opts("http-dl-1"),
    )
    .unwrap();
    let applied2 = wechat_profile::apply_incoming_text(
        &location,
        &keys,
        &wechat_profile::IncomingText {
            peer: "peer_http".into(),
            own_username: "wxid_self".into(),
            server_message_id: "71002".into(),
            server_sequence: 2,
            create_time: 1_700_000_020,
            content: "Beta message".into(),
            source_xml: "<msgsource/>".into(),
            unread: false,
        },
        &opts("http-dl-2"),
    )
    .unwrap();

    let img_xml = r#"<msg><img aeskey="00112233445566778899aabbccddeeff" cdnbigimgurl="f_big" cdnmidimgurl="f_mid" hdlength="5000" length="1000" /></msg>"#;
    let mut fields = BTreeMap::new();
    fields.insert("local_type".into(), wechat_profile::SqlValue::Integer("3".into()));
    fields.insert(
        "create_time".into(),
        wechat_profile::SqlValue::Integer("1700000030".into()),
    );
    fields.insert(
        "sort_seq".into(),
        wechat_profile::SqlValue::Integer("1700000030000".into()),
    );
    fields.insert(
        "server_seq".into(),
        wechat_profile::SqlValue::Integer("3".into()),
    );
    fields.insert(
        "message_content".into(),
        wechat_profile::SqlValue::Text(img_xml.into()),
    );
    fields.insert(
        "source".into(),
        wechat_profile::SqlValue::Text("<msgsource/>".into()),
    );
    fields.insert("status".into(), wechat_profile::SqlValue::Integer("3".into()));
    fields.insert(
        "WCDB_CT_message_content".into(),
        wechat_profile::SqlValue::Null,
    );
    fields.insert("WCDB_CT_source".into(), wechat_profile::SqlValue::Null);
    let applied_img = wechat_profile::apply_message_projection(
        &location,
        &keys,
        &wechat_profile::MessageProjection {
            peer: "peer_http".into(),
            sender: "peer_http".into(),
            from: "peer_http".into(),
            to: "wxid_self".into(),
            server_message_id: "71003".into(),
            fields: wechat_profile::RawFields(fields),
            packed_other_fields: Vec::new(),
        },
        &opts("http-dl-3"),
    )
    .unwrap();

    let text1 = wechat_core::message_id(&applied1.source_id).unwrap();
    let text2 = wechat_core::message_id(&applied2.source_id).unwrap();
    let img_id = wechat_core::message_id(&applied_img.source_id).unwrap();

    let app = router(core.clone(), OWNER);
    (tmp, core, app, text1, text2, img_id)
}

async fn send_json(
    app: Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header("authorization", format!("Bearer {tok}"));
    }
    let req = if let Some(b) = body {
        builder
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&b).unwrap()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, val)
}

#[tokio::test]
async fn capabilities_advertise_message_download_and_enforce_scopes() {
    let (_tmp, core, app, text1, _text2, img_id) = setup_download_api();

    let (status, caps) = send_json(
        app.clone(),
        "GET",
        "/v1/accounts/one/capabilities",
        Some(OWNER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(caps["messageDownload"], true);

    // Unauthenticated rejected.
    let (status, _) = send_json(
        app.clone(),
        "POST",
        "/v1/accounts/one/downloads/preview",
        None,
        Some(json!({ "messageIds": [text1] })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Read-only token can preview text-only but gets 403 on media.
    let read_token = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    core.store
        .issue_token(
            "reader",
            &format!("{:x}", Sha256::digest(read_token.as_bytes())),
            &["one".into()],
            &["read".into()],
            None,
        )
        .unwrap();
    let (status, preview) = send_json(
        app.clone(),
        "POST",
        "/v1/accounts/one/downloads/preview",
        Some(read_token),
        Some(json!({ "messageIds": [text1] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["packaging"], "single_file");

    let (status, err) = send_json(
        app.clone(),
        "POST",
        "/v1/accounts/one/downloads/preview",
        Some(read_token),
        Some(json!({ "messageIds": [img_id] })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(err["error"], "media_scope_required");
}

#[tokio::test]
async fn download_routes_stream_single_file_zip_and_cleanup() {
    let (_tmp, _core, app, text1, text2, _img_id) = setup_download_api();

    // Validation errors map cleanly to 400/404.
    let (status, err) = send_json(
        app.clone(),
        "POST",
        "/v1/accounts/one/downloads/preview",
        Some(OWNER),
        Some(json!({ "messageIds": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"], "invalid_download_request");

    let (status, _) = send_json(
        app.clone(),
        "GET",
        "/v1/accounts/one/downloads/dl_missing",
        Some(OWNER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Single text message streams raw UTF-8 text.
    let (status, single) = send_json(
        app.clone(),
        "POST",
        "/v1/accounts/one/downloads",
        Some(OWNER),
        Some(json!({ "messageIds": [text1] })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(single["state"], "ready");
    assert_eq!(single["packaging"], "single_file");
    let single_id = single["id"].as_str().unwrap();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/v1/accounts/one/downloads/{single_id}/content"))
                .header("authorization", format!("Bearer {OWNER}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["content-type"], "text/plain; charset=utf-8");
    assert!(resp.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .contains("filename*="));
    let expected_len: usize = resp.headers()["content-length"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body.len(), expected_len);
    assert!(std::str::from_utf8(&body).unwrap().contains("Alpha message"));

    // Multi-message streams ZIP archive and DELETE cleans up.
    let (status, multi) = send_json(
        app.clone(),
        "POST",
        "/v1/accounts/one/downloads",
        Some(OWNER),
        Some(json!({ "messageIds": [text1, text2], "sourceThreadId": "peer_http" })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(multi["packaging"], "zip");
    let multi_id = multi["id"].as_str().unwrap();

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/v1/accounts/one/downloads/{multi_id}/content"))
                .header("authorization", format!("Bearer {OWNER}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["content-type"], "application/zip");
    let zip_bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(zip_bytes.starts_with(b"PK\x03\x04"));

    let (status, deleted) = send_json(
        app.clone(),
        "DELETE",
        &format!("/v1/accounts/one/downloads/{multi_id}"),
        Some(OWNER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(deleted["state"], "cancelled");

    let (status, _) = send_json(
        app,
        "GET",
        &format!("/v1/accounts/one/downloads/{multi_id}"),
        Some(OWNER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
