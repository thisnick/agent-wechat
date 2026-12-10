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
