//! The Favorites add route (exactly one of a message ID, a text and a note),
//! the tag update route, and the note edit sub-resource route (`PUT .../note`),
//! checked before anything is looked up or sent.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use wechat_core::Core;
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";

async fn post(app: &Router, body: &str) -> (u16, Value) {
    send(app, "POST", "/v1/accounts/one/favorites", body).await
}

async fn send(app: &Router, method: &str, uri: &str, body: &str) -> (u16, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {OWNER}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_owned()))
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

#[tokio::test]
async fn an_add_takes_exactly_one_of_a_message_a_text_and_a_note() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let app = router(Core::new(store, None).unwrap(), OWNER);
    for (body, code) in [
        ("{}", "invalid_request"),
        (r#"{"messageId":"x","text":"y"}"#, "invalid_request"),
        (r#"{"text":""}"#, "invalid_favorite_text"),
        (r#"{"text":"a\u0000b"}"#, "invalid_favorite_text"),
        (r#"{"text":"y","note":{"text":"z"}}"#, "invalid_request"),
        (
            r#"{"messageId":"x","note":{"text":"z"}}"#,
            "invalid_request",
        ),
        (r#"{"note":{"text":""}}"#, "invalid_favorite_text"),
        (r#"{"note":{"text":"a\u0000b"}}"#, "invalid_favorite_text"),
        (r#"{"note":{}}"#, "invalid_favorite_note"),
        (
            r#"{"note":{"text":"a","blocks":[{"kind":"text","text":"b"}]}}"#,
            "invalid_favorite_note",
        ),
        (r#"{"note":{"blocks":[]}}"#, "invalid_favorite_note"),
        (
            r#"{"note":{"blocks":[{"kind":"existing","dataId":"d1"}]}}"#,
            "invalid_favorite_note",
        ),
    ] {
        let (status, value) = post(&app, body).await;
        assert_eq!(
            (status, value["error"]["code"].as_str().unwrap_or_default()),
            (400, code),
            "{body}"
        );
    }
}

#[tokio::test]
async fn sending_a_note_requires_an_idempotency_key_before_account_access() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let app = router(Core::new(store, None).unwrap(), OWNER);
    let (status, value) = send(
        &app,
        "POST",
        "/v1/accounts/one/favorites/7/send",
        r#"{"destination":"filehelper"}"#,
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(value["error"]["code"], "idempotency_key_required");
}

#[tokio::test]
async fn note_edit_uses_its_own_sub_resource_and_patch_takes_tags_or_a_star() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let app = router(Core::new(store, None).unwrap(), OWNER);
    for (body, code) in [
        (r#"{"text":""}"#, "invalid_favorite_text"),
        (r#"{"text":"\n"}"#, "invalid_favorite_text"),
        (r#"{"text":"a\u0000b"}"#, "invalid_favorite_text"),
        ("{}", "invalid_favorite_note"),
        (
            r#"{"text":"a","blocks":[{"kind":"text","text":"b"}]}"#,
            "invalid_favorite_note",
        ),
        (r#"{"blocks":[]}"#, "invalid_favorite_note"),
        (
            r#"{"blocks":[{"kind":"existing","dataId":"d1"},{"kind":"existing","dataId":"d1"}]}"#,
            "invalid_favorite_note",
        ),
    ] {
        let (status, value) = send(&app, "PUT", "/v1/accounts/one/favorites/5/note", body).await;
        assert_eq!(
            (status, value["error"]["code"].as_str().unwrap_or_default()),
            (400, code),
            "{body}"
        );
    }
    let (status, value) = send(
        &app,
        "PUT",
        "/v1/accounts/one/favorites/0/note",
        r#"{"text":"ok"}"#,
    )
    .await;
    assert_eq!(
        (status, value["error"]["code"].as_str().unwrap_or_default()),
        (404, "favorite_not_found")
    );
    let (status, _) = send(
        &app,
        "PUT",
        "/v1/accounts/one/favorites/5/note",
        r#"{"text":"ok","addTags":["a"]}"#,
    )
    .await;
    assert_eq!(status, 422);

    // PATCH takes tags or a star, not both and not a note.
    let (status, value) = send(&app, "PATCH", "/v1/accounts/one/favorites/5", "{}").await;
    assert_eq!(
        (status, value["error"]["code"].as_str().unwrap_or_default()),
        (400, "invalid_favorite_tag")
    );
    let (status, value) = send(
        &app,
        "PATCH",
        "/v1/accounts/one/favorites/5",
        r#"{"starred":true,"addTags":["a"]}"#,
    )
    .await;
    assert_eq!(
        (status, value["error"]["code"].as_str().unwrap_or_default()),
        (400, "invalid_request")
    );
    let (status, _) = send(
        &app,
        "PATCH",
        "/v1/accounts/one/favorites/5",
        r#"{"note":{"text":"x"}}"#,
    )
    .await;
    assert_eq!(status, 422);
}

#[tokio::test]
async fn favorite_item_media_routes_return_html_id_404s_and_202_without_idempotency_key() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    let core = Core::new(store.clone(), None).unwrap();
    core.create_account("one").unwrap();
    let (location, keys) = crate::test_accounts::profile(&core);
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "api-fav-media-test".into(),
    };
    let key = "0123456789abcdef0123456789abcdef";
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"body_1\" htmlid=\"WeNoteHtmlFile\">\
           <datafmt>htm</datafmt><datatitle>body_1.htm</datatitle>\
           <cdn_dataurl>cid-body-1</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>\
           <fullsize>24</fullsize>\
         </dataitem>\
         <dataitem datatype=\"1\" dataid=\"text_1\" htmlid=\"-1\"><datadesc>hello</datadesc></dataitem>\
         <dataitem datatype=\"2\" dataid=\"img_1\" htmlid=\"WeNote_1\">\
           <datafmt>png</datafmt><cdn_dataurl>cid-img-1</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>\
           <fullsize>1024</fullsize>\
         </dataitem>\
         </datalist></favitem>"
    );
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[wechat_profile::FavoriteItemChange {
            id: 42,
            item_type: 18,
            flag: 0,
            update_time: 1_700_000_000,
            update_seq: 1,
        }],
        b"cursor-1",
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[wechat_profile::FavoriteDetail {
            id: 42,
            flag: 0,
            update_time: 1_700_000_000,
            update_seq: 1,
            edit_count: 1,
            xml,
        }],
        &options,
    )
    .unwrap();

    let app = router(core, OWNER);

    // GET /favorites/42 exposes `htmlId` on every `dataItems[]` entry.
    let (status, fav) = send(&app, "GET", "/v1/accounts/one/favorites/42", "").await;
    assert_eq!(status, 200, "{fav}");
    let items = fav["dataItems"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["dataId"], "body_1");
    assert_eq!(items[0]["htmlId"], "WeNoteHtmlFile");
    assert_eq!(items[1]["dataId"], "text_1");
    assert_eq!(items[1]["htmlId"], "-1");
    assert_eq!(items[2]["dataId"], "img_1");
    assert_eq!(items[2]["htmlId"], "WeNote_1");

    // 404s for unknown favorite (0, non-numeric, missing) and unknown dataId.
    for (uri, expected_code) in [
        (
            "/v1/accounts/one/favorites/0/items/img_1/media",
            "favorite_not_found",
        ),
        (
            "/v1/accounts/one/favorites/abc/items/img_1/media",
            "favorite_not_found",
        ),
        (
            "/v1/accounts/one/favorites/999/items/img_1/media",
            "favorite_not_found",
        ),
        (
            "/v1/accounts/one/favorites/42/items/missing/media",
            "favorite_item_not_found",
        ),
    ] {
        let (status, body) = send(&app, "GET", uri, "").await;
        assert_eq!(
            (status, body["error"]["code"].as_str().unwrap_or_default()),
            (404, expected_code),
            "{uri}"
        );
    }

    // Text item lists empty `items`.
    let (status, text_media) = send(
        &app,
        "GET",
        "/v1/accounts/one/favorites/42/items/text_1/media",
        "",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(text_media["items"].as_array().unwrap().len(), 0);

    // Picture item lists `original` with `messageId: null`, `favoriteId: 42`, `itemId: "img_1"`.
    let (status, img_media) = send(
        &app,
        "GET",
        "/v1/accounts/one/favorites/42/items/img_1/media",
        "",
    )
    .await;
    assert_eq!(status, 200, "{img_media}");
    let listed = img_media["items"].as_array().unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0]["messageId"].is_null());
    assert_eq!(listed[0]["favoriteId"], 42);
    assert_eq!(listed[0]["itemId"], "img_1");
    assert_eq!(listed[0]["variant"], "original");

    // POST transfer returns 202 with MediaJob and requires NO Idempotency-Key header.
    let (status, job) = send(
        &app,
        "POST",
        "/v1/accounts/one/favorites/42/items/img_1/media-transfers",
        r#"{"assetId":null,"quality":"original"}"#,
    )
    .await;
    assert_eq!(status, 202, "{job}");
    assert_eq!(job["kind"], "download");
    assert_eq!(job["assetId"], listed[0]["id"]);

    // 404 on transfer for unknown favorite or dataId.
    let (status, body) = send(
        &app,
        "POST",
        "/v1/accounts/one/favorites/42/items/missing/media-transfers",
        r#"{"assetId":null,"quality":"best"}"#,
    )
    .await;
    assert_eq!(
        (status, body["error"]["code"].as_str().unwrap_or_default()),
        (404, "favorite_item_not_found")
    );
}

#[tokio::test]
async fn favorite_media_http_returns_410_media_expired_and_serves_range_content() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    let core = Core::new(store.clone(), None).unwrap();
    core.create_account("one").unwrap();
    let (location, mut keys) = crate::test_accounts::profile(&core);
    keys.image_dat = Some(wechat_profile::ImageDatKey::new(*b"0123456789abcdef", 0x5a));
    let keyfile = store.root.join("accounts/one/agent/profile-keys.json");
    std::fs::remove_file(&keyfile).unwrap();
    keys.write_new(&keyfile).unwrap();
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "api-fav-range-exp".into(),
    };
    let payload: Vec<u8> = (0..2048).map(|i| (i % 251) as u8).collect();
    // MD5 of `payload` and `md5("d_cached" + md5 + "_data")` (official Favorites filekey).
    let md5 = "1544ef7a46131a30cf328f55979db73d";
    let fk = "dda8d9361e642b838e5e21751e83eabb";
    let key = "0123456789abcdef0123456789abcdef";
    let xml = format!(
        "<favitem type=\"18\"><version>1</version><datalist>\
         <dataitem datatype=\"8\" dataid=\"d_cached\"><datatitle>doc.bin</datatitle>\
           <cdn_dataurl>cid-cached</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>\
           <fullmd5>{md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         <dataitem datatype=\"8\" dataid=\"d_expired\"><datatitle>old.bin</datatitle>\
           <cdn_dataurl>cid-exp</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>\
           <fullmd5>{md5}</fullmd5><fullsize>{}</fullsize></dataitem>\
         </datalist></favitem>",
        payload.len(),
        payload.len(),
    );
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[wechat_profile::FavoriteItemChange {
            id: 43,
            item_type: 18,
            flag: 0,
            update_time: 1_700_000_043,
            update_seq: 43,
        }],
        &[43],
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[wechat_profile::FavoriteDetail {
            id: 43,
            flag: 0,
            update_time: 1_700_000_043,
            update_seq: 43,
            edit_count: 1,
            xml,
        }],
        &options,
    )
    .unwrap();
    // Write verified V2 official cache file for `d_cached`.
    wechat_profile::apply_favorite_media(
        &location,
        &keys,
        wechat_profile::FavoriteMediaSlot::Data,
        fk,
        wechat_profile::MediaPayload::Bytes(&payload),
        &options,
    )
    .unwrap();

    let app = router(core.clone(), OWNER);

    // 1. Adopted cached asset serves 206 Partial Content across the 1024-byte V2 boundary.
    let (status, media) = send(
        &app,
        "GET",
        "/v1/accounts/one/favorites/43/items/d_cached/media",
        "",
    )
    .await;
    assert_eq!(status, 200, "{media}");
    let asset_id = media["items"][0]["id"].as_str().unwrap();
    assert_eq!(media["items"][0]["state"], "available");

    let range_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/v1/accounts/one/media/{asset_id}/content"))
                .header("authorization", format!("Bearer {OWNER}"))
                .header("range", "bytes=1000-1049")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(range_resp.status().as_u16(), 206);
    assert_eq!(
        range_resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 1000-1049/2048")
    );
    let body = range_resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], &payload[1000..=1049]);

    // 2. Expired Favorite asset returns 410 `media_expired` on POST media-transfers.
    let (status, exp_media) = send(
        &app,
        "GET",
        "/v1/accounts/one/favorites/43/items/d_expired/media",
        "",
    )
    .await;
    assert_eq!(status, 200);
    let exp_id = exp_media["items"][0]["id"].as_str().unwrap();
    let mut rec = store.media_asset("one", exp_id).unwrap();
    rec.metadata["state"] = serde_json::json!("expired");
    rec.metadata["reason"] = serde_json::json!("media_expired");
    rec.metadata["retryable"] = serde_json::json!(false);
    store
        .save_media_asset("one", exp_id, &rec.metadata, None)
        .unwrap();
    let (status, body) = send(
        &app,
        "POST",
        "/v1/accounts/one/favorites/43/items/d_expired/media-transfers",
        r#"{"assetId":null,"quality":"original"}"#,
    )
    .await;
    assert_eq!(
        (status, body["error"]["code"].as_str().unwrap_or_default()),
        (410, "media_expired")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favorites_search_validates_query_supports_alias_and_returns_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    let core = Core::new(store, None).unwrap();
    core.create_account("one").unwrap();
    let (location, keys) = crate::test_accounts::profile(&core);
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "api-fav-search-test".into(),
    };
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[
            wechat_profile::FavoriteItemChange {
                id: 11,
                item_type: 1,
                flag: 0,
                update_time: 1_700_000_011,
                update_seq: 11,
            },
            wechat_profile::FavoriteItemChange {
                id: 12,
                item_type: 1,
                flag: 0,
                update_time: 1_700_000_012,
                update_seq: 12,
            },
        ],
        b"cursor-search",
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[wechat_profile::FavoriteDetail {
            id: 11,
            flag: 0,
            update_time: 1_700_000_011,
            update_seq: 11,
            edit_count: 1,
            xml: "<favitem type=\"1\"><desc>发票清单 ２０２６</desc></favitem>".into(),
        }],
        &options,
    )
    .unwrap();
    let app = router(core, OWNER);

    // Empty, whitespace-only, control characters, and >256 bytes fail with 400 invalid_request.
    let too_long = format!("/v1/accounts/one/favorites?search={}", "a".repeat(257));
    for uri in [
        "/v1/accounts/one/favorites?search=",
        "/v1/accounts/one/favorites?search=%20%20",
        "/v1/accounts/one/favorites?query=",
        "/v1/accounts/one/favorites?search=a%0Ab",
        &too_long,
    ] {
        let (status, body) = send(&app, "GET", uri, "").await;
        assert_eq!(
            (status, body["error"]["code"].as_str().unwrap_or_default()),
            (400, "invalid_request"),
            "{uri}"
        );
    }

    // Both `search=` and alias `query=` work locally and return search metadata.
    for uri in [
        "/v1/accounts/one/favorites?search=%E5%8F%91%E7%A5%A8%202026",
        "/v1/accounts/one/favorites?query=%E5%8F%91%E7%A5%A8",
    ] {
        let (status, body) = send(&app, "GET", uri, "").await;
        assert_eq!(status, 200, "{uri}: {body}");
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        assert_eq!(body["items"][0]["id"], 11);
        assert_eq!(body["scanComplete"], true);
        assert_eq!(body["pendingDetailsCount"], 1);
        assert_eq!(body["synced"], true);
    }
}

#[tokio::test]
async fn favorites_list_accepts_starred_query_and_rejects_bad_cursor_or_limit() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let app = router(Core::new(store, None).unwrap(), OWNER);

    for uri in [
        "/v1/accounts/one/favorites?starred=true&limit=0",
        "/v1/accounts/one/favorites?starred=true&cursor=not-valid-cursor",
    ] {
        let (status, body) = send(&app, "GET", uri, "").await;
        assert_eq!(
            (status, body["error"]["code"].as_str().unwrap_or_default()),
            (400, "invalid_request"),
            "{uri}"
        );
    }

    let (status, _) = send(&app, "GET", "/v1/accounts/one/favorites?starred=maybe", "").await;
    assert_eq!(status, 400);
}
