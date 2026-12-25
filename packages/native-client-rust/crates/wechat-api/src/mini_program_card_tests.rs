//! HTTP integration tests verifying Mini Program card single-read enrichment,
//! permissions, and privacy across lists, search, chat lists, events, SSE, and exports.
use super::*;
use crate::contracts::{NativeMessage, NativePage, NativePageItem};
use crate::tokens::NativeIssuedAccessToken;
use axum::body::{to_bytes, Body};
use axum::http::Request;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use tower::ServiceExt;
use wechat_core::downloads::{DownloadBundleState, MessageDownload};
use wechat_core::Core;
use wechat_store::Store;

const OWNER: &str = "owner-token-0123456789abcdef0123456789abcdef";

/// Realistic WeChat client Mini Program card XML (`<type>33</type>`), based on the
/// documented public `<appmsg><weappinfo>` wire layout with synthetic identifiers.
const CARD_XML: &str = r#"<?xml version="1.0"?>
<msg>
	<appmsg appid="" sdkver="0">
		<title>Parcel delivery status</title>
		<des>Tap to view shipment details</des>
		<type>33</type>
		<url>https://mp.weixin.qq.com/mp/waerrpage?appid=wx0123456789abcdef&amp;type=upgrade</url>
		<sourceusername>gh_0123456789ab@app</sourceusername>
		<sourcedisplayname>Express Demo</sourcedisplayname>
		<weappinfo>
			<username><![CDATA[gh_0123456789ab@app]]></username>
			<appid><![CDATA[wx0123456789abcdef]]></appid>
			<type>2</type>
			<version>197</version>
			<pagepath><![CDATA[pages/detail/index.html?waybillCode=DEMO123&from=share]]></pagepath>
			<shareId><![CDATA[0_wx0123456789abcdef_synthetic_share_id_secret_1700000000_0]]></shareId>
		</weappinfo>
	</appmsg>
	<fromusername>wxid_sender_demo</fromusername>
</msg>"#;

const SENSITIVE: &[&str] = &[
    "wx0123456789abcdef",
    "gh_0123456789ab@app",
    "pages/detail/index.html",
    "waybillCode=DEMO123",
    "DEMO123",
    "synthetic_share_id_secret",
    "miniProgram",
    "hasShareToken",
    "pagePath",
    "appUsername",
    "appId",
];

fn assert_clean(raw: &str, label: &str) {
    for needle in SENSITIVE {
        assert!(!raw.contains(needle), "{label} leaked {needle:?}: {raw}");
    }
}

fn setup() -> (tempfile::TempDir, Arc<Core>, Router, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    // No upstream client: proves single-message read is strictly offline / read-only.
    let core = Core::new(store, None).unwrap();
    let (location, keys) = crate::test_accounts::profile(&core);

    let mut fields = BTreeMap::new();
    for (k, v) in [
        ("local_type", (33i64 << 32) | 49),
        ("sort_seq", 1_700_000_010_000i64),
        ("create_time", 1_700_000_010i64),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 10),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 4),
        ("WCDB_CT_source", 4),
    ] {
        fields.insert(k.into(), wechat_profile::SqlValue::Integer(v.to_string()));
    }
    fields.insert(
        "message_content".into(),
        wechat_profile::compressed_profile_field(CARD_XML.as_bytes()).unwrap(),
    );
    fields.insert(
        "source".into(),
        wechat_profile::compressed_profile_field(b"<msgsource/>").unwrap(),
    );
    fields.insert(
        "compress_content".into(),
        wechat_profile::SqlValue::Text(String::new()),
    );
    let applied = wechat_profile::apply_message_projection(
        &location,
        &keys,
        &wechat_profile::MessageProjection {
            peer: "peer_http".into(),
            sender: "peer_http".into(),
            from: "peer_http".into(),
            to: "profile".into(),
            server_message_id: "88001".into(),
            fields,
            packed_other_fields: vec![88, 0],
        },
        &wechat_profile::WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "http-mp-1".into(),
        },
    )
    .unwrap();
    let id = wechat_core::message_id(&applied.source_id).unwrap();
    core.store
        .append_event_once(
            "one",
            &format!("message:{id}"),
            &wechat_core::MessageCommittedEvent {
                direction: wechat_core::MessageDirection::Incoming,
                message_id: id.clone(),
                origin: "sync".into(),
                thread_id: "peer_http".into(),
            },
        )
        .unwrap();
    let app = router(core.clone(), OWNER);
    (dir, core, app, id)
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, String) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn get_path(app: &Router, token: &str, path: &str) -> (StatusCode, String) {
    let req = Request::builder()
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    send(app, req).await
}

async fn scoped_token(app: &Router, scopes: &[&str]) -> String {
    let req = Request::builder()
        .method("POST")
        .uri("/v1/tokens")
        .header("authorization", format!("Bearer {OWNER}"))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"name": "test-scope", "accounts": ["one"], "scopes": scopes}).to_string(),
        ))
        .unwrap();
    let (status, raw) = send(app, req).await;
    assert_eq!(status, StatusCode::OK);
    let created: NativeIssuedAccessToken = serde_json::from_str(&raw).unwrap();
    created.token
}

#[tokio::test(flavor = "multi_thread")]
async fn single_message_route_returns_mini_program_link_with_read_scope() {
    let (_dir, _core, app, id) = setup();
    let read_token = scoped_token(&app, &["read"]).await;
    let send_only = scoped_token(&app, &["send"]).await;

    // Missing auth -> 401; missing read scope -> 403; neither leaks card data.
    let (status, unauth) = send(
        &app,
        Request::builder()
            .uri(format!("/v1/accounts/one/messages/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_clean(&unauth, "401 response");

    let (status, forbidden) =
        get_path(&app, &send_only, &format!("/v1/accounts/one/messages/{id}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_clean(&forbidden, "403 response");

    // Same `read` scope returns top-level `miniProgram` without raw shareId, while keeping
    // `summary` identical to the list read so released OpenClaw extensions stay compatible.
    let (list_status, list_raw) = get_path(
        &app,
        &read_token,
        "/v1/accounts/one/threads/peer_http/messages",
    )
    .await;
    assert_eq!(list_status, StatusCode::OK);
    let listed: NativePage<NativeMessage> = serde_json::from_str(&list_raw).unwrap();
    assert_eq!(listed.items.len(), 1);
    let NativePageItem::Resource(listed_msg) = &listed.items[0] else {
        panic!("expected message resource in thread list");
    };
    assert!(listed_msg.mini_program.is_none());

    let (status, raw) = get_path(
        &app,
        &read_token,
        &format!("/v1/accounts/one/messages/{id}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!raw.contains("synthetic_share_id_secret"));
    let parsed: NativeMessage = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed.summary, listed_msg.summary);
    assert_eq!(
        parsed.summary,
        Some(wechat_core::MessageSummary::MiniProgram {
            title: Some("Parcel delivery status".into()),
            description: Some("Tap to view shipment details".into()),
            app_name: Some("Express Demo".into()),
            is_profile_card: false,
        })
    );
    assert_eq!(
        parsed.mini_program,
        Some(wechat_core::MiniProgramCard {
            app_id: Some("wx0123456789abcdef".into()),
            app_username: Some("gh_0123456789ab@app".into()),
            page_path: Some("pages/detail/index.html?waybillCode=DEMO123&from=share".into()),
            has_share_token: true,
        })
    );

    // Error responses on this card or invalid IDs never leak card link fields or fallback URLs.
    let (status, invalid_err) =
        get_path(&app, &read_token, "/v1/accounts/one/messages/msg_invalid").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_clean(&invalid_err, "invalid message id error");

    let (status, article_err) = get_path(
        &app,
        &read_token,
        &format!("/v1/accounts/one/messages/{id}/article"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_clean(&article_err, "article error on mini program card");
    assert!(!article_err.contains("waerrpage"), "{article_err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_search_threads_events_and_downloads_never_expose_mini_program_link_fields() {
    let (_dir, _core, app, id) = setup();

    // Thread messages list and archive messages list.
    for (label, path) in [
        (
            "thread messages",
            "/v1/accounts/one/threads/peer_http/messages",
        ),
        ("archive messages", "/v1/accounts/one/messages"),
        ("threads list", "/v1/accounts/one/threads"),
        ("events list", "/v1/accounts/one/events"),
        ("search by title", "/v1/accounts/one/messages?query=Parcel"),
    ] {
        let (status, raw) = get_path(&app, OWNER, path).await;
        assert_eq!(status, StatusCode::OK, "{label}: {raw}");
        assert_clean(&raw, label);
    }

    // Searching by hidden pagePath query param matches zero items.
    let (status, search_secret) =
        get_path(&app, OWNER, "/v1/accounts/one/messages?query=DEMO123").await;
    assert_eq!(status, StatusCode::OK);
    let page: NativePage<NativeMessage> = serde_json::from_str(&search_secret).unwrap();
    assert!(page.items.is_empty());

    // Download preview and completed single-file text export omit all link fields and tokens.
    let preview_req = Request::builder()
        .method("POST")
        .uri("/v1/accounts/one/downloads/preview")
        .header("authorization", format!("Bearer {OWNER}"))
        .header("content-type", "application/json")
        .body(Body::from(json!({"messageIds": [id]}).to_string()))
        .unwrap();
    let (status, preview_raw) = send(&app, preview_req).await;
    assert_eq!(status, StatusCode::OK);
    assert_clean(&preview_raw, "downloads preview");

    let create_req = Request::builder()
        .method("POST")
        .uri("/v1/accounts/one/downloads")
        .header("authorization", format!("Bearer {OWNER}"))
        .header("content-type", "application/json")
        .body(Body::from(json!({"messageIds": [id]}).to_string()))
        .unwrap();
    let (status, created_raw) = send(&app, create_req).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_clean(&created_raw, "downloads create");
    let created: MessageDownload = serde_json::from_str(&created_raw).unwrap();
    let dl_id = created.id;

    let mut ready = false;
    for _ in 0..50 {
        let (status, state_raw) =
            get_path(&app, OWNER, &format!("/v1/accounts/one/downloads/{dl_id}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_clean(&state_raw, "downloads status");
        let state: MessageDownload = serde_json::from_str(&state_raw).unwrap();
        if state.state == DownloadBundleState::Ready {
            ready = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(ready, "text download job did not become ready");

    let (status, export_txt) = get_path(
        &app,
        OWNER,
        &format!("/v1/accounts/one/downloads/{dl_id}/content"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(export_txt.contains("Parcel delivery status"));
    assert_clean(&export_txt, "downloads content");

    // SSE stream event frames omit all link fields and tokens.
    let sse_req = Request::builder()
        .uri("/v1/accounts/one/events/stream?after=0")
        .header("authorization", format!("Bearer {OWNER}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(sse_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let mut sse_body = resp.into_body();
    let mut saw_committed = false;
    for _ in 0..8 {
        let Some(frame) = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            http_body_util::BodyExt::frame(&mut sse_body),
        )
        .await
        .unwrap() else {
            break;
        };
        let chunk = String::from_utf8(frame.unwrap().into_data().unwrap().to_vec()).unwrap();
        assert_clean(&chunk, "SSE stream frame");
        if chunk.contains("message.committed") {
            saw_committed = true;
            break;
        }
    }
    assert!(saw_committed, "SSE stream did not emit message.committed");
}
