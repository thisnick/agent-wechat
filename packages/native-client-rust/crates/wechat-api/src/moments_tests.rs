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
fn attach_profile_with_posts(
    core: &Core,
    tids: &[u64],
) -> (wechat_profile::ProfileLocation, wechat_profile::KeyFile) {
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
    (location, keys)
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
        "nobody/moments?pinned=true",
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

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/v1/accounts/{path}"))
        .header("authorization", format!("Bearer {OWNER}"));
    if let Some(key) = key {
        request = request.header("idempotency-key", key);
    }
    let body = match body {
        Some(body) => {
            request = request.header("content-type", "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn reaction_and_notice_input_is_checked_before_the_account() {
    let (_temp, _core, app) = setup();
    for path in [
        "nobody/moment-notices?limit=0",
        "nobody/moment-notices?limit=101",
        "nobody/moment-notices?before=x",
    ] {
        let (status, body) = get(&app, path).await;
        assert_eq!(
            (status, code(&body)),
            (400, "invalid_moments_request"),
            "{path}"
        );
    }
    for (method, path) in [
        ("PUT", "nobody/moments/abc/like"),
        ("DELETE", "nobody/moments/0/like"),
        ("DELETE", "nobody/moments/12/comments/x"),
    ] {
        let (status, body) = send(&app, method, path, None, None).await;
        assert_eq!(
            (status, code(&body)),
            (400, "invalid_moments_request"),
            "{path}"
        );
    }
    // A comment's key is optional, but one that is given must be valid.
    let comment = Some(json!({"text": "hi"}));
    let (status, body) = send(&app, "POST", "nobody/moments/12/comments", None, comment).await;
    assert_eq!((status, code(&body)), (404, "account_not_found"));
    let comment = Some(json!({"text": "hi"}));
    let (status, body) = send(
        &app,
        "POST",
        "nobody/moments/12/comments",
        Some(""),
        comment,
    )
    .await;
    assert_eq!((status, code(&body)), (400, "invalid_idempotency_key"));
    // Its text and target are checked before the account.
    for body in [json!({"text": " "}), json!({"text": "hi", "replyTo": "x"})] {
        let (status, body) = send(
            &app,
            "POST",
            "nobody/moments/12/comments",
            Some("k"),
            Some(body),
        )
        .await;
        assert_eq!((status, code(&body)), (400, "invalid_moments_request"));
    }
    let (status, _) = send(
        &app,
        "POST",
        "nobody/moments/12/comments",
        Some("k"),
        Some(json!({"text": "hi", "other": 1})),
    )
    .await;
    assert_eq!(status, 422);
}

#[tokio::test]
async fn a_pin_checks_its_input_and_needs_the_send_scope() {
    let (_temp, core, app) = setup();
    let pin = || Some(json!({"pinned": true}));
    for (path, body, expected) in [
        ("nobody/moments/abc", pin(), 400),
        ("nobody/moments/12", pin(), 404),
        ("nobody/moments/12", Some(json!({})), 422),
        (
            "nobody/moments/12",
            Some(json!({"pinned": true, "other": 1})),
            422,
        ),
    ] {
        let (status, _) = send(&app, "PATCH", path, None, body).await;
        assert_eq!(status, expected, "{path}");
    }
    let token = "moments-pin-read-scope-token-0123456789ab";
    let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
    core.store
        .issue_token("t-pin", &hash, &["one".into()], &["read".into()], None)
        .unwrap();
    let request = Request::builder()
        .method("PATCH")
        .uri("/v1/accounts/one/moments/12")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(r#"{"pinned":true}"#))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status().as_u16(), 403);
}

#[tokio::test]
async fn reactions_on_unknown_accounts_are_reported() {
    let (_temp, _core, app) = setup();
    let (status, body) = get(&app, "nobody/moment-notices").await;
    assert_eq!((status, code(&body)), (404, "account_not_found"));
    for (method, path) in [
        ("PUT", "nobody/moments/12/like"),
        ("DELETE", "nobody/moments/12/like"),
        ("DELETE", "nobody/moments/12/comments/3"),
    ] {
        let (status, body) = send(&app, method, path, None, None).await;
        assert_eq!((status, code(&body)), (404, "account_not_found"), "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notices_are_served_from_the_profile_newest_first() {
    let (_temp, core, app) = setup();
    let (location, keys) = attach_profile_with_posts(&core, &[BIG + 1]);
    let notice = |client: &str, kind: u32, time: u32| {
        let mut notice = wechat_profile::stage_moment_notice(
            &wechat_profile::MomentActionGroupInput {
                id: BIG + 1,
                client_id: client.into(),
                current: wechat_profile::MomentActionInput {
                    from_username: "wxid_friend".into(),
                    from_nickname: "Friend".into(),
                    kind,
                    content: "nice".into(),
                    comment_id: 12,
                    ..Default::default()
                },
                ..Default::default()
            },
            "synthetic_self",
        );
        notice.create_time = time;
        wechat_profile::MomentSyncWrite::Notice(notice)
    };
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-fixture".into(),
    };
    wechat_profile::apply_moments_sync(
        &location,
        &keys,
        &[notice("a", 1, 10), notice("b", 2, 20), notice("c", 4, 30)],
        &options,
    )
    .unwrap();
    let (status, page) = get(&app, "one/moment-notices?limit=2").await;
    assert_eq!(status, 200, "{page}");
    let parsed: wechat_core::MomentNoticePage = serde_json::from_value(page.clone()).unwrap();
    let kinds: Vec<_> = parsed.items.iter().map(|n| n.kind).collect();
    assert_eq!(
        kinds,
        [
            wechat_core::MomentNoticeKind::Mention,
            wechat_core::MomentNoticeKind::Comment
        ]
    );
    assert_eq!(page["items"][1]["momentId"], (BIG + 1).to_string());
    assert_eq!(page["items"][1]["commentId"], "12");
    // A plain comment answers nothing.
    assert_eq!(page["items"][1]["replyTo"], Value::Null);
    let next = parsed.next.unwrap();
    let (status, page) = get(&app, &format!("one/moment-notices?before={next}")).await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["items"][0]["kind"], "like");
    assert_eq!(page["items"][0]["commentId"], Value::Null);
    assert_eq!(page["next"], Value::Null);
}

#[tokio::test]
async fn a_post_key_is_optional_but_one_given_must_be_valid() {
    let (_temp, _core, app) = setup();
    let post = || Some(json!({"content": {"kind": "text", "text": "hi"}}));
    // No key passes the key check and reaches the account.
    let (status, body) = send(&app, "POST", "nobody/moments", None, post()).await;
    assert_eq!((status, code(&body)), (404, "account_not_found"));
    let long = "k".repeat(201);
    for key in ["", long.as_str()] {
        let (status, body) = send(&app, "POST", "nobody/moments", Some(key), post()).await;
        assert_eq!(
            (status, code(&body)),
            (400, "invalid_idempotency_key"),
            "{key:?}"
        );
    }
}

async fn send_with_token(app: &Router, token: &str, method: &str, path: &str) -> (u16, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("/v1/accounts/{path}"))
                .header("authorization", format!("Bearer {token}"))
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mark_moment_notices_read_checks_account_auth_scope_and_updates_profile() {
    let (_temp, core, app) = setup();
    let (status, body) = send(&app, "POST", "nobody/moment-notices/read", None, None).await;
    assert_eq!((status, code(&body)), (404, "account_not_found"));

    // Signed-out account fails with auth_required.
    let (location, keys) = crate::test_accounts::profile(&core);
    let (status, body) = send(&app, "POST", "one/moment-notices/read", None, None).await;
    assert_eq!((status, code(&body)), (409, "auth_required"));

    // Sign in: read-only token is forbidden; read-state token is allowed.
    crate::test_accounts::sign_in(&core);
    let identity = core
        .store
        .account("one")
        .unwrap()
        .profile_path
        .join("identity");
    core.enable_profile_writes("one", "profile", &identity, &[9; 16])
        .unwrap();
    let read_token = "moment-read-only-token-0123456789abcdef";
    core.store
        .issue_token(
            "read-only",
            &format!("{:x}", Sha256::digest(read_token.as_bytes())),
            &["one".into()],
            &["read".into()],
            None,
        )
        .unwrap();
    let (status, body) = send_with_token(&app, read_token, "POST", "one/moment-notices/read").await;
    assert_eq!((status, code(&body)), (403, "forbidden"));

    let read_state_token = "moment-read-state-token-0123456789abcdef";
    core.store
        .issue_token(
            "read-state",
            &format!("{:x}", Sha256::digest(read_state_token.as_bytes())),
            &["one".into()],
            &["read-state".into()],
            None,
        )
        .unwrap();
    // Empty sns.db: no-op with remoteSync=not_needed and no event.
    let (status, body) =
        send_with_token(&app, read_state_token, "POST", "one/moment-notices/read").await;
    assert_eq!(status, 200, "{body}");
    let parsed: wechat_core::MomentNoticesRead = serde_json::from_value(body).unwrap();
    assert_eq!(
        parsed,
        wechat_core::MomentNoticesRead {
            updated: 0,
            up_to: None,
            remote_sync: wechat_core::MomentNoticeReadSyncState::NotNeeded,
            service_code: None,
        }
    );

    // Seed unread notices and mark them read without an Idempotency-Key.
    let notice = |client: &str, time: u32| {
        let mut staged = wechat_profile::stage_moment_notice(
            &wechat_profile::MomentActionGroupInput {
                id: BIG + 1,
                client_id: client.into(),
                current: wechat_profile::MomentActionInput {
                    from_username: "wxid_friend".into(),
                    kind: wechat_profile::MOMENT_ACTION_LIKE,
                    create_time: time,
                    ..Default::default()
                },
                ..Default::default()
            },
            "profile",
        );
        staged.create_time = time;
        wechat_profile::MomentSyncWrite::Notice(staged)
    };
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-notices-http-fixture".into(),
    };
    wechat_profile::apply_moments_sync(
        &location,
        &keys,
        &[notice("n1", 10), notice("n2", 30)],
        &options,
    )
    .unwrap();

    let (status, body) =
        send_with_token(&app, read_state_token, "POST", "one/moment-notices/read").await;
    assert_eq!(status, 200, "{body}");
    let parsed: wechat_core::MomentNoticesRead = serde_json::from_value(body).unwrap();
    assert_eq!((parsed.updated, parsed.up_to), (2, Some(30)));
    let (status, unread) = get(&app, "one/moment-notices?unread=true").await;
    assert_eq!(status, 200, "{unread}");
    assert_eq!(unread["items"].as_array().unwrap().len(), 0);

    // Event log carries one local moment_notice.read event.
    let (status, events) = get(&app, "one/events").await;
    assert_eq!(status, 200, "{events}");
    let read_events: Vec<_> = events["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "moment_notice.read")
        .collect();
    assert_eq!(read_events.len(), 1);
    assert_eq!(
        read_events[0]["data"],
        json!({"origin": "local", "upTo": 30, "updated": 2})
    );

    // Repeating without Idempotency-Key updates 0 rows and adds no second event.
    let (status, body) = send(&app, "POST", "one/moment-notices/read", None, None).await;
    assert_eq!(status, 200, "{body}");
    let repeat: wechat_core::MomentNoticesRead = serde_json::from_value(body).unwrap();
    assert_eq!((repeat.updated, repeat.up_to), (0, Some(30)));
    let (_, events_after) = get(&app, "one/events").await;
    let count = events_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "moment_notice.read")
        .count();
    assert_eq!(count, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_moments_payload_and_full_refusal_routes_work() {
    let (_temp, core, app) = setup();
    let (location, keys) = attach_profile_with_posts(&core, &[BIG + 50]);
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-channels-http-fixture".into(),
    };
    let playable_id = BIG + 51;
    let cover_only_id = BIG + 52;
    let live_id = BIG + 53;
    let rows: Vec<_> = [
        (
            playable_id,
            concat!(
                "<contentStyle>28</contentStyle><finderFeed>",
                "<objectId>18446744073709551000</objectId>",
                "<objectNonceId>12345678901234567890_0_38_12_4</objectNonceId>",
                "<feedType>4</feedType><nickname>Studio</nickname><desc>Harbor dusk</desc>",
                "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
                "<coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
                "<width>1080</width><height>1920</height><videoPlayDuration>96</videoPlayDuration>",
                "</media></mediaList></finderFeed>",
            ),
        ),
        (
            cover_only_id,
            concat!(
                "<contentStyle>28</contentStyle><finderFeed>",
                "<feedType>2</feedType><nickname>Gallery</nickname><desc>Photos</desc>",
                "<mediaCount>2</mediaCount><mediaList><media><mediaType>2</mediaType>",
                "<coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
                "</media></mediaList></finderFeed>",
            ),
        ),
        (
            live_id,
            concat!(
                "<contentStyle>34</contentStyle><finderLive>",
                "<finderLiveID>14539281726354910283</finderLiveID><nickname>Host</nickname>",
                "<desc>Evening set</desc><liveStatus>2</liveStatus></finderLive>",
            ),
        ),
    ]
    .into_iter()
    .map(|(id, content)| {
        let xml = format!(
            "<TimelineObject><username>wxid_friend</username><contentDesc>channels</contentDesc>\
             <ContentObject>{content}</ContentObject></TimelineObject>"
        );
        wechat_profile::stage_moment(
            &wechat_profile::MomentObject {
                id,
                create_time: 1_790_000_000,
                object_desc: xml.into_bytes(),
                ..Default::default()
            },
            true,
        )
        .unwrap()
    })
    .collect();
    wechat_profile::apply_moments_page(
        &location,
        &keys,
        &wechat_profile::MomentTimeline::Feed,
        0,
        &rows,
        &options,
    )
    .unwrap();

    let (status, playable) = get(&app, &format!("one/moments/{playable_id}")).await;
    assert_eq!(status, 200, "{playable}");
    assert_eq!(playable["kind"], "channels");
    assert_eq!(playable["media"][0]["kind"], "video");
    assert_eq!(playable["media"][0]["full"], true);
    assert_eq!(playable["media"][0]["durationSeconds"], 96.0);

    let (status, live) = get(&app, &format!("one/moments/{live_id}")).await;
    assert_eq!(status, 200, "{live}");
    assert_eq!(live["kind"], "channels_live");
    assert_eq!(live["share"]["liveStatus"], "ended");

    // Cover-only Channels post refuses full content with 404 moment_media_full_not_offered.
    let (status, body) = get(
        &app,
        &format!("one/moments/{cover_only_id}/media/0/content"),
    )
    .await;
    assert_eq!(
        (status, code(&body)),
        (404, "moment_media_full_not_offered")
    );

    // Index > 0 on Channels post returns 404 moment_media_unavailable.
    let (status, body) = get(&app, &format!("one/moments/{playable_id}/media/1/content")).await;
    assert_eq!((status, code(&body)), (404, "moment_media_unavailable"));
}

fn setup_signed_in_profile(
    core: &Core,
) -> (wechat_profile::ProfileLocation, wechat_profile::KeyFile) {
    let (location, keys) = crate::test_accounts::profile(core);
    crate::test_accounts::sign_in(core);
    let identity = core
        .store
        .account("one")
        .unwrap()
        .profile_path
        .join("identity");
    core.enable_profile_writes("one", "profile", &identity, &[9; 16])
        .unwrap();
    (location, keys)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_status_and_feed_read_enforce_account_auth_and_scopes() {
    let (_temp, core, app) = setup();
    let (status, body) = get(&app, "nobody/moments/status").await;
    assert_eq!((status, code(&body)), (404, "account_not_found"));
    let (status, body) = send(&app, "POST", "nobody/moments/read", None, None).await;
    assert_eq!((status, code(&body)), (404, "account_not_found"));

    let _ = crate::test_accounts::profile(&core);
    let (status, body) = send(&app, "POST", "one/moments/read", None, None).await;
    assert_eq!((status, code(&body)), (409, "auth_required"));

    crate::test_accounts::sign_in(&core);
    let identity = core
        .store
        .account("one")
        .unwrap()
        .profile_path
        .join("identity");
    core.enable_profile_writes("one", "profile", &identity, &[9; 16])
        .unwrap();
    let read_token = "moments-feed-read-scope-token-0123456789ab";
    let read_state_token = "moments-feed-read-state-token-0123456789ab";
    core.store
        .issue_token(
            "t-moments-feed-read",
            &format!("{:x}", Sha256::digest(read_token.as_bytes())),
            &["one".into()],
            &["read".into()],
            None,
        )
        .unwrap();
    core.store
        .issue_token(
            "t-moments-feed-read-state",
            &format!("{:x}", Sha256::digest(read_state_token.as_bytes())),
            &["one".into()],
            &["read-state".into()],
            None,
        )
        .unwrap();

    // Empty SnsTopItem_1: feed is null, unreadNoticeCount is 0, read returns not_needed.
    let (status, body) = send_with_token(&app, read_token, "GET", "one/moments/status").await;
    assert_eq!(status, 200, "{body}");
    let parsed: wechat_core::MomentsStatus = serde_json::from_value(body).unwrap();
    assert_eq!(
        parsed,
        wechat_core::MomentsStatus {
            feed: None,
            unread_notice_count: 0,
        }
    );
    let (status, body) = send_with_token(&app, read_token, "POST", "one/moments/read").await;
    assert_eq!((status, code(&body)), (403, "forbidden"));

    let (status, body) = send_with_token(&app, read_state_token, "POST", "one/moments/read").await;
    assert_eq!(status, 200, "{body}");
    let empty_read: wechat_core::MomentFeedRead = serde_json::from_value(body).unwrap();
    assert_eq!(
        empty_read,
        wechat_core::MomentFeedRead {
            cleared: false,
            up_to: None,
            remote_sync: wechat_core::MomentFeedReadSyncState::NotNeeded,
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_status_and_feed_read_validate_body_and_stay_idempotent() {
    let (_temp, core, app) = setup();
    let (location, keys) = setup_signed_in_profile(&core);
    let notice = wechat_profile::stage_moment_notice(
        &wechat_profile::MomentActionGroupInput {
            id: BIG + 1,
            client_id: "status-n1".into(),
            current: wechat_profile::MomentActionInput {
                from_username: "wxid_friend".into(),
                kind: wechat_profile::MOMENT_ACTION_LIKE,
                create_time: 1_790_000_200,
                ..Default::default()
            },
            ..Default::default()
        },
        "profile",
    );
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-status-http-fixture".into(),
    };
    wechat_profile::apply_moments_sync(
        &location,
        &keys,
        &[
            wechat_profile::MomentSyncWrite::TopItem {
                tid: BIG + 20,
                username: "wxid_friend".into(),
                create_time: 1_790_000_500,
            },
            wechat_profile::MomentSyncWrite::Notice(notice),
        ],
        &options,
    )
    .unwrap();

    let (status, body) = get(&app, "one/moments/status").await;
    assert_eq!(status, 200, "{body}");
    let populated: wechat_core::MomentsStatus = serde_json::from_value(body).unwrap();
    assert_eq!(populated.unread_notice_count, 1);
    assert_eq!(
        populated.feed,
        Some(wechat_core::MomentFeedIndicator {
            has_unread: true,
            latest_moment_id: (BIG + 20).to_string(),
            author: "wxid_friend".into(),
            created_at: 1_790_000_500,
            last_read_at: None,
        })
    );

    // Invalid body (upTo: 0, above 0x7fff_fffe, or unknown field) returns 400.
    for invalid in [
        json!({"upTo": 0}),
        json!({"upTo": 0x7fff_ffff_u32}),
        json!({"upTo": 4_000_000_000_u32}),
        json!({"extra": 1}),
    ] {
        let (status, body) = send(&app, "POST", "one/moments/read", None, Some(invalid)).await;
        assert_eq!((status, code(&body)), (400, "invalid_moments_request"));
    }

    // A future client cutoff is clamped locally to the stored post's create_time,
    // emits one event, and stays idempotent on repeat.
    let (status, body) = send(
        &app,
        "POST",
        "one/moments/read",
        None,
        Some(json!({"upTo": 1_790_090_000})),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let cleared: wechat_core::MomentFeedRead = serde_json::from_value(body).unwrap();
    assert_eq!(
        cleared,
        wechat_core::MomentFeedRead {
            cleared: true,
            up_to: Some(1_790_000_500),
            remote_sync: wechat_core::MomentFeedReadSyncState::NotSupported,
        }
    );
    let (status, body) = send(&app, "POST", "one/moments/read", None, None).await;
    assert_eq!(status, 200, "{body}");
    let repeat: wechat_core::MomentFeedRead = serde_json::from_value(body).unwrap();
    assert!(!repeat.cleared);
    let (_, events) = get(&app, "one/events").await;
    let feed_read_events: Vec<_> = events["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "moment_feed.read")
        .collect();
    assert_eq!(feed_read_events.len(), 1);
    assert_eq!(
        feed_read_events[0]["data"],
        json!({"origin": "local", "upTo": 1_790_000_500, "cleared": true})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_search_validates_inputs_supports_query_alias_and_works_signed_out() {
    let (_temp, core, app) = setup();
    let t = |n: u64| BIG + n;
    attach_profile_with_posts(&core, &[t(4), t(3), t(2)]);

    // Empty, whitespace, controls, >256 bytes, and refresh/pinned combinations fail with 400.
    let too_long = format!("nobody/moments?search={}", "a".repeat(257));
    for path in [
        "nobody/moments?search=",
        "nobody/moments?search=%20%20",
        "nobody/moments?query=",
        "nobody/moments?search=a%0Ab",
        &too_long,
        "nobody/moments?search=post&refresh=true",
        "nobody/moments?author=wxid_friend&search=post&pinned=true",
    ] {
        let (status, body) = get(&app, path).await;
        assert_eq!(
            (status, code(&body)),
            (400, "invalid_moments_request"),
            "{path}"
        );
    }

    // Account `one` is signed out (unfiltered GET /moments returns 409 auth_required),
    // yet local search via `search=` and alias `query=` succeeds from sns.db!
    let target = t(3).to_string();
    for path in [
        format!("one/moments?search={target}"),
        format!("one/moments?query={target}"),
    ] {
        let (status, page) = get(&app, &path).await;
        assert_eq!(status, 200, "{path}: {page}");
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["id"], target);
        assert_eq!(page["scanComplete"], true);
        assert_eq!(page["savedCount"], 3);
        assert_eq!(page["partial"], true);
    }
}
