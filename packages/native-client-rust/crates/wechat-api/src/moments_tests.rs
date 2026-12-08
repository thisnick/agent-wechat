//! The Moments routes: unknown accounts, input checked before the account,
//! a signed-out account, and posts served from the profile.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use wechat_core::Core;
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";
const BIG: u64 = 1 << 63;

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = router(core.clone(), OWNER);
    (temp, core, app)
}

/// Give account `one` an empty official profile holding a stored feed page.
fn attach_profile_with_posts(core: &Core, tids: &[u64]) {
    let account = core.store.account("one").unwrap();
    let (location, keys, _) =
        wechat_profile::initialize_profile(&account.profile_path, &[42; 32]).unwrap();
    let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
    keys.write_new(&keyfile).unwrap();
    core.store.set_keys_file("one", &keyfile).unwrap();
    let rows: Vec<_> = tids
        .iter()
        .map(|tid| {
            let xml = format!(
                "<TimelineObject><username>wxid_friend</username><contentDesc>post {tid}</contentDesc>\
                 <ContentObject><type>2</type></ContentObject></TimelineObject>"
            );
            wechat_profile::stage_moment(
                &wechat_profile::MomentObject {
                    id: *tid,
                    create_time: 1_790_000_000,
                    object_desc: xml.into_bytes(),
                    ..Default::default()
                },
                true,
            )
            .unwrap()
        })
        .collect();
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-fixture".into(),
    };
    wechat_profile::apply_moments_page(
        &location,
        &keys,
        &wechat_profile::MomentTimeline::Feed,
        0,
        &rows,
        &options,
    )
    .unwrap();
}

async fn get(app: &Router, path: &str) -> (u16, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/v1/accounts/{path}"))
                .header("authorization", format!("Bearer {OWNER}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn code(value: &Value) -> &str {
    value["error"]["code"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn input_is_checked_before_the_account() {
    let (_temp, _core, app) = setup();
    for path in [
        "nobody/moments?limit=0",
        "nobody/moments?limit=101",
        "nobody/moments?before=abc",
        "nobody/moments?before=0",
        "nobody/moments?author=bad%20id",
        "nobody/moments/abc",
        "nobody/moments/12/media/x/content",
    ] {
        let (status, body) = get(&app, path).await;
        assert_eq!(
            (status, code(&body)),
            (400, "invalid_moments_request"),
            "{path}"
        );
    }
}

#[tokio::test]
async fn unknown_and_signed_out_accounts_are_reported() {
    let (_temp, _core, app) = setup();
    for path in [
        "nobody/moments",
        "nobody/moments/12",
        "nobody/moments/12/media/0/content",
    ] {
        let (status, body) = get(&app, path).await;
        assert_eq!((status, code(&body)), (404, "account_not_found"), "{path}");
    }
    for path in ["one/moments", "one/moments/12?refresh=true"] {
        let (status, body) = get(&app, path).await;
        assert_eq!((status, code(&body)), (409, "auth_required"), "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stored_posts_are_served_from_the_profile() {
    let (_temp, core, app) = setup();
    let t = |n: u64| BIG + n;
    attach_profile_with_posts(&core, &[t(4), t(3), t(2)]);
    let (status, page) = get(&app, &format!("one/moments?before={}&limit=1", t(4))).await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["items"][0]["id"], t(3).to_string());
    assert_eq!(page["items"][0]["kind"], "text");
    assert_eq!(page["items"][0]["likedByMe"], false);
    assert_eq!(page["next"], t(3).to_string());
    let (status, post) = get(&app, &format!("one/moments/{}", t(2))).await;
    assert_eq!(status, 200, "{post}");
    assert_eq!(post["text"], format!("post {}", t(2)));
    assert_eq!(post["author"], "wxid_friend");
    let parsed: wechat_core::Moment = serde_json::from_value(post).unwrap();
    assert!(parsed.media.is_empty());
    let (status, body) = get(&app, &format!("one/moments/{}/media/0/content", t(2))).await;
    assert_eq!((status, code(&body)), (404, "moment_media_unavailable"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn post_moment_requires_send_scope_and_validates_payload() {
    let (_temp, core, app) = setup();
    let read_token = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    core.store
        .issue_token(
            "read-only",
            &format!("{:x}", sha2::Sha256::digest(read_token.as_bytes())),
            &["one".into()],
            &["read".into()],
            None,
        )
        .unwrap();

    // Read-only token returns 403
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/moments")
                .header("authorization", format!("Bearer {read_token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": {
                            "kind": "link",
                            "title": "Test",
                            "url": "https://example.com"
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 403);
    // Invalid payload returns 400
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/moments")
                .header("authorization", format!("Bearer {OWNER}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": {
                            "kind": "link",
                            "title": "Test",
                            "url": "not-a-url"
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 400);

    // Unknown account returns 404
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/accounts/missing/moments")
                .header("authorization", format!("Bearer {OWNER}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "content": {
                            "kind": "link",
                            "title": "Test",
                            "url": "https://example.com"
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 404);
}
