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
async fn note_edit_uses_its_own_sub_resource_and_patch_stays_tags_only() {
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

    // PATCH stays strictly for tags.
    let (status, value) = send(&app, "PATCH", "/v1/accounts/one/favorites/5", "{}").await;
    assert_eq!(
        (status, value["error"]["code"].as_str().unwrap_or_default()),
        (400, "invalid_favorite_tag")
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
