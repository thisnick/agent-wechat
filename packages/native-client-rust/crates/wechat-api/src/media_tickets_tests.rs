use super::*;
use crate::router;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use wechat_core::Core;
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";
const BIG: u64 = 1 << 63;

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    store.create_account("two").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = router(core.clone(), OWNER);
    (temp, core, app)
}

fn sample_mp4() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1',
    ]);
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x10, b'm', b'o', b'o', b'v', 0x00, 0x00, 0x00, 0x08, b'm', b'v', b'h',
        b'd',
    ]);
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x20, b'm', b'd', b'a', b't', 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13,
        14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
    ]);
    out
}

fn attach_video_moment(core: &Core, tid: u64, video_bytes: &[u8]) {
    let account = core.store.account("one").unwrap();
    let (location, keys, _) =
        wechat_profile::initialize_profile(&account.profile_path, &[42; 32]).unwrap();
    let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
    keys.write_new(&keyfile).unwrap();
    core.store.set_keys_file("one", &keyfile).unwrap();
    let xml = concat!(
        "<TimelineObject><username>wxid_friend</username><ContentObject><contentStyle>15</contentStyle>",
        "<mediaList><media><id>media_v1</id><type>6</type>",
        "<url type=\"1\">https://sns.invalid/video.mp4</url>",
        "<thumb type=\"1\">https://sns.invalid/thumb.jpg</thumb>",
        "</media></mediaList></ContentObject></TimelineObject>",
    );
    let row = wechat_profile::stage_moment(
        &wechat_profile::MomentObject {
            id: tid,
            create_time: 1_790_000_000,
            object_desc: xml.as_bytes().to_vec(),
            ..Default::default()
        },
        true,
    )
    .unwrap();
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "moments-ticket-fixture".into(),
    };
    wechat_profile::apply_moments_page(
        &location,
        &keys,
        &wechat_profile::MomentTimeline::Feed,
        0,
        &[row],
        &options,
    )
    .unwrap();
    let reader = wechat_profile::ProfileReader::open(
        location.clone(),
        keys.clone(),
        wechat_profile::ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap();
    let post = reader.moment(tid).unwrap().unwrap();
    wechat_profile::apply_moment_media(
        &location,
        &keys,
        &post,
        0,
        wechat_profile::MomentMediaVariant::Video,
        video_bytes,
        &options,
    )
    .unwrap();
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    bearer: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = bearer {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req = if let Some(json_body) = body {
        builder
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&json_body).unwrap()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

#[test]
fn format_unix_rfc3339_matches_reference_utc_dates() {
    assert_eq!(format_unix_rfc3339(0), "1970-01-01T00:00:00Z");
    assert_eq!(format_unix_rfc3339(1_709_164_800), "2024-02-29T00:00:00Z");
    assert_eq!(format_unix_rfc3339(1_790_000_000), "2026-09-21T14:13:20Z");
}

#[tokio::test]
async fn media_tickets_enforce_scopes_validation_binding_and_revocation() {
    let (_tmp, core, app) = setup();
    let tid = BIG + 501;
    let video = sample_mp4();
    attach_video_moment(&core, tid, &video);

    let read_token = "11111111111111111111111111111111";
    let media_token = "22222222222222222222222222222222";
    let other_acct_token = "33333333333333333333333333333333";
    core.store
        .issue_token(
            "read-only",
            &format!("{:x}", Sha256::digest(read_token.as_bytes())),
            &["one".into()],
            &["read".into()],
            None,
        )
        .unwrap();
    let media_grant = core
        .store
        .issue_token(
            "media-one",
            &format!("{:x}", Sha256::digest(media_token.as_bytes())),
            &["one".into()],
            &["media".into()],
            None,
        )
        .unwrap();
    core.store
        .issue_token(
            "media-two",
            &format!("{:x}", Sha256::digest(other_acct_token.as_bytes())),
            &["two".into()],
            &["media".into()],
            None,
        )
        .unwrap();

    let moment_req = json!({"kind": "moment", "postId": tid.to_string(), "index": 0});
    for token in [read_token, other_acct_token] {
        assert_eq!(
            send(
                &app,
                "POST",
                "/v1/accounts/one/media-tickets",
                Some(token),
                &[],
                Some(moment_req.clone()),
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }

    for bad in [
        json!({"kind": "asset", "assetId": ""}),
        json!({"kind": "asset", "assetId": "../escape"}),
        json!({"kind": "moment", "postId": "0", "index": 0}),
        json!({"kind": "moment", "postId": "abc", "index": 0}),
        json!({"kind": "moment", "postId": tid.to_string(), "index": 64}),
    ] {
        assert_eq!(
            send(
                &app,
                "POST",
                "/v1/accounts/one/media-tickets",
                Some(media_token),
                &[],
                Some(bad),
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        send(
            &app,
            "POST",
            "/v1/accounts/one/media-tickets",
            Some(media_token),
            &[],
            Some(json!({"kind": "moment", "postId": tid.to_string(), "index": 0, "extra": true})),
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let (status, headers, body) = send(
        &app,
        "POST",
        "/v1/accounts/one/media-tickets",
        Some(media_token),
        &[],
        Some(moment_req),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("cache-control").and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let issued: NativeMediaTicket = serde_json::from_slice(&body).unwrap();
    assert_eq!(issued.ticket.len(), 64);
    assert!(issued.url.starts_with(&format!(
        "/v1/accounts/one/moments/{tid}/media/0/content?ticket="
    )));
    assert!(issued.expires_at.ends_with('Z'));

    // Target, variant, account, and persistent-token-in-query isolation.
    for unauthorized_url in [
        format!(
            "/v1/accounts/one/moments/{tid}/media/0/content?variant=thumb&ticket={}",
            issued.ticket
        ),
        format!(
            "/v1/accounts/one/moments/{tid}/media/1/content?ticket={}",
            issued.ticket
        ),
        format!(
            "/v1/accounts/two/moments/{tid}/media/0/content?ticket={}",
            issued.ticket
        ),
        format!(
            "/v1/accounts/one/media/asset_x/content?ticket={}",
            issued.ticket
        ),
        format!("/v1/accounts/one/moments/{tid}/media/0/content?ticket={OWNER}{OWNER}"),
    ] {
        assert_eq!(
            send(&app, "GET", &unauthorized_url, None, &[], None)
                .await
                .0,
            StatusCode::UNAUTHORIZED,
            "{unauthorized_url}"
        );
    }

    // Revoking the issuing grant immediately invalidates the ticket on the next request.
    assert_eq!(
        send(&app, "GET", &issued.url, None, &[], None).await.0,
        StatusCode::OK
    );
    core.store.revoke_token(&media_grant.id).unwrap();
    assert_eq!(
        send(&app, "GET", &issued.url, None, &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn media_tickets_support_multi_use_moment_ranges_conditional_headers_and_download() {
    let (_tmp, core, app) = setup();
    let tid = BIG + 502;
    let video = sample_mp4();
    attach_video_moment(&core, tid, &video);

    let (status, _, body) = send(
        &app,
        "POST",
        "/v1/accounts/one/media-tickets",
        Some(OWNER),
        &[],
        Some(json!({"kind": "moment", "postId": tid.to_string(), "index": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let issued: NativeMediaTicket = serde_json::from_slice(&body).unwrap();

    // Multi-use Range 206 requests with NO Authorization header.
    let (status, headers, part1) = send(
        &app,
        "GET",
        &issued.url,
        None,
        &[("range", "bytes=0-15")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        headers.get("accept-ranges").and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert_eq!(
        headers.get("content-range").and_then(|v| v.to_str().ok()),
        Some(format!("bytes 0-15/{}", video.len()).as_str())
    );
    assert_eq!(part1, &video[0..=15]);
    let etag = headers.get("etag").unwrap().to_str().unwrap().to_owned();

    let (status, _, part2) = send(
        &app,
        "GET",
        &issued.url,
        None,
        &[("range", "bytes=16-31")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(part2, &video[16..=31]);

    // HEAD, 304 Not Modified, and 416 Range Not Satisfiable.
    let (status, head_headers, head_body) = send(&app, "HEAD", &issued.url, None, &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(head_body.is_empty());
    assert_eq!(
        head_headers
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some(video.len().to_string().as_str())
    );

    let (status, _, not_mod_body) = send(
        &app,
        "GET",
        &issued.url,
        None,
        &[("if-none-match", &etag)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(not_mod_body.is_empty());

    let (status, r416_headers, _) = send(
        &app,
        "GET",
        &issued.url,
        None,
        &[("range", "bytes=999999-")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        r416_headers
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some(format!("bytes */{}", video.len()).as_str())
    );

    // ?download=1&filename=clip.mp4 adds Content-Disposition and nosniff; invalid filenames return 400.
    let dl_url = format!("{}&download=1&filename=clip.mp4", issued.url);
    let (status, dl_headers, dl_body) = send(&app, "GET", &dl_url, None, &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dl_body, video);
    assert_eq!(
        dl_headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let disp = dl_headers
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(disp.starts_with("attachment;"), "{disp}");
    assert!(disp.contains("clip.mp4"), "{disp}");

    let bad_dl_url = format!("{}&download=1&filename=../evil.mp4", issued.url);
    assert_eq!(
        send(&app, "GET", &bad_dl_url, None, &[], None).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[test]
fn per_account_ticket_cap_prunes_oldest_entries() {
    let store = MediaStreamTickets::default();
    let claims = Claims { grant: None };
    let first = store
        .issue(
            "one",
            claims.clone(),
            NativeMediaTicketRequest::Asset {
                asset_id: "asset_0".into(),
                representation: None,
            },
        )
        .unwrap();
    let mut last = first.clone();
    for i in 1..=MAX_TICKETS_PER_ACCOUNT {
        last = store
            .issue(
                "one",
                claims.clone(),
                NativeMediaTicketRequest::Asset {
                    asset_id: format!("asset_{i}"),
                    representation: None,
                },
            )
            .unwrap();
    }
    assert!(store
        .verify(
            &first.ticket,
            "one",
            &MediaTicketTarget::Asset {
                asset_id: "asset_0".into(),
                representation: crate::media::ContentRepresentation::Original,
            },
        )
        .is_none());
    assert!(store
        .verify(
            &last.ticket,
            "one",
            &MediaTicketTarget::Asset {
                asset_id: format!("asset_{MAX_TICKETS_PER_ACCOUNT}"),
                representation: crate::media::ContentRepresentation::Original,
            },
        )
        .is_some());
}

#[tokio::test]
async fn favorite_channels_tickets_enforce_validation_isolation_and_revocation() {
    let (_tmp, core, app) = setup();
    let media_token = "44444444444444444444444444444444";
    let media_grant = core
        .store
        .issue_token(
            "media-fav",
            &format!("{:x}", Sha256::digest(media_token.as_bytes())),
            &["one".into()],
            &["media".into()],
            None,
        )
        .unwrap();

    // favoriteId 0 is rejected.
    assert_eq!(
        send(
            &app,
            "POST",
            "/v1/accounts/one/media-tickets",
            Some(media_token),
            &[],
            Some(json!({"kind": "favorite_channels", "favoriteId": 0})),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    let (status, _, body) = send(
        &app,
        "POST",
        "/v1/accounts/one/media-tickets",
        Some(media_token),
        &[],
        Some(json!({"kind": "favorite_channels", "favoriteId": 42})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let full: NativeMediaTicket = serde_json::from_slice(&body).unwrap();
    assert!(full
        .url
        .starts_with("/v1/accounts/one/favorites/42/channels/content?ticket="));

    let (status, _, body) = send(
        &app,
        "POST",
        "/v1/accounts/one/media-tickets",
        Some(media_token),
        &[],
        Some(json!({"kind": "favorite_channels", "favoriteId": 42, "variant": "thumb"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let thumb: NativeMediaTicket = serde_json::from_slice(&body).unwrap();
    assert!(thumb
        .url
        .starts_with("/v1/accounts/one/favorites/42/channels/content?variant=thumb&ticket="));

    // Cross-favorite, cross-account, cross-variant, and cross-resource isolation.
    for unauthorized_url in [
        format!(
            "/v1/accounts/one/favorites/43/channels/content?ticket={}",
            full.ticket
        ),
        format!(
            "/v1/accounts/two/favorites/42/channels/content?ticket={}",
            full.ticket
        ),
        format!(
            "/v1/accounts/one/favorites/42/channels/content?variant=thumb&ticket={}",
            full.ticket
        ),
        format!(
            "/v1/accounts/one/favorites/42/channels/content?ticket={}",
            thumb.ticket
        ),
        format!(
            "/v1/accounts/one/favorites/42/channels/content?variant=full&ticket={}",
            thumb.ticket
        ),
        format!(
            "/v1/accounts/one/moments/1/media/0/content?ticket={}",
            full.ticket
        ),
        format!(
            "/v1/accounts/one/media/asset_x/content?ticket={}",
            full.ticket
        ),
    ] {
        assert_eq!(
            send(&app, "GET", &unauthorized_url, None, &[], None)
                .await
                .0,
            StatusCode::UNAUTHORIZED,
            "{unauthorized_url}"
        );
    }

    // Matching ticket passes auth into the route handler (which validates filename -> 400).
    let bad_dl_url = format!("{}&download=1&filename=../evil.mp4", full.url);
    assert_eq!(
        send(&app, "GET", &bad_dl_url, None, &[], None).await.0,
        StatusCode::BAD_REQUEST
    );
    let head_status = send(&app, "HEAD", &thumb.url, None, &[], None).await.0;
    assert_ne!(head_status, StatusCode::UNAUTHORIZED);

    // Revoking the issuing grant invalidates the ticket immediately.
    core.store.revoke_token(&media_grant.id).unwrap();
    assert_eq!(
        send(&app, "GET", &full.url, None, &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&app, "GET", &thumb.url, None, &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn media_tickets_cleared_on_account_disconnect_only_for_that_account() {
    let (_tmp, core, app) = setup();
    let tid = BIG + 504;
    attach_video_moment(&core, tid, &sample_mp4());

    let (status_one, _, body_one) = send(
        &app,
        "POST",
        "/v1/accounts/one/media-tickets",
        Some(OWNER),
        &[],
        Some(json!({"kind": "moment", "postId": tid.to_string(), "index": 0})),
    )
    .await;
    assert_eq!(status_one, StatusCode::OK);
    let ticket_one: NativeMediaTicket = serde_json::from_slice(&body_one).unwrap();

    let (status_two, _, body_two) = send(
        &app,
        "POST",
        "/v1/accounts/two/media-tickets",
        Some(OWNER),
        &[],
        Some(json!({"kind": "favorite_channels", "favoriteId": 9})),
    )
    .await;
    assert_eq!(status_two, StatusCode::OK);
    let ticket_two: NativeMediaTicket = serde_json::from_slice(&body_two).unwrap();

    assert_eq!(
        send(&app, "GET", &ticket_one.url, None, &[], None).await.0,
        StatusCode::OK
    );

    // Disconnecting account `one` immediately invalidates its tickets while leaving `two` untouched.
    assert_eq!(
        send(
            &app,
            "POST",
            "/v1/accounts/one/auth/disconnect",
            Some(OWNER),
            &[],
            None
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        send(&app, "GET", &ticket_one.url, None, &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_ne!(
        send(&app, "HEAD", &ticket_two.url, None, &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn media_tickets_end_with_a_local_sign_out_whose_request_was_dropped() {
    let (_tmp, core, app) = setup();
    let tid = BIG + 505;
    attach_video_moment(&core, tid, &sample_mp4());
    let body = json!({"kind": "moment", "postId": tid.to_string(), "index": 0});
    let path = "/v1/accounts/one/media-tickets";
    let (status, _, body) = send(&app, "POST", path, Some(OWNER), &[], Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    let ticket: NativeMediaTicket = serde_json::from_slice(&body).unwrap();
    // Running work holds this lock, so the sign-out waits.
    let running = core.lock_account("one").await.unwrap();
    let request = Request::builder()
        .method("POST")
        .uri("/v1/accounts/one/auth/logout-local")
        .header("authorization", format!("Bearer {OWNER}"))
        .body(Body::empty())
        .unwrap();
    let answer = tokio::spawn(app.clone().oneshot(request));
    while core.store.runtime("one", "logged-out").unwrap().is_none() {
        assert!(!answer.is_finished(), "answered without signing out");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    // The client goes away before the answer.
    answer.abort();
    assert!(answer.await.unwrap_err().is_cancelled());
    drop(running);
    for _ in 0..500 {
        let answer = send(&app, "GET", &ticket.url, None, &[], None).await;
        if answer.0 == StatusCode::UNAUTHORIZED {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!("the ticket still works after the sign-out");
}
