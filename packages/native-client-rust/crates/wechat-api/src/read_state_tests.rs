//! `POST /threads/{thread}/read-state` tells a chat the profile doesn't have,
//! which other thread routes report as `404 not_found`, from a known chat
//! that has no saved message with a server ID to mark read through.
//! `PUT /threads/{thread}/unread-mark` checks the token, sign-in and chat in
//! the same order.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use sha2::Digest;
use tower::ServiceExt;

const OWNER: &str = "0123456789abcdef0123456789abcdef";

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = crate::router(core.clone(), OWNER);
    (temp, core, app)
}

/// Give account `one` a profile with session rows for `peer` and an official
/// account, and no messages.
fn known_chat_without_messages(core: &Core) {
    let (location, keys) = crate::test_accounts::profile(core);
    let options = wechat_profile::ReadOptions {
        stopped_or_consistent_snapshot: true,
        ..Default::default()
    };
    let reader =
        wechat_profile::ProfileReader::open(location.clone(), keys.clone(), options).unwrap();
    let table = reader
        .schemas()
        .iter()
        .flat_map(|schema| &schema.tables)
        .find(|table| table.name == "SessionTable")
        .unwrap();
    // A new session row names every column.
    let mut session: wechat_profile::RawFields = table
        .columns
        .iter()
        .filter(|column| column.name != "username")
        .map(|column| (column.name.clone(), wechat_profile::SqlValue::Null))
        .collect();
    let time = wechat_profile::SqlValue::Integer("100".into());
    session.insert("last_timestamp".into(), time.clone());
    session.insert("sort_timestamp".into(), time);
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "http-read-state-fixture".into(),
    };
    for chat in ["peer", "gh_synthetic"] {
        wechat_profile::apply_session_projection(&location, &keys, chat, &session, &options)
            .unwrap();
    }
}

/// Send one owner request; return the status and the error code, if any.
async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (u16, String) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {OWNER}"));
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let body = body.map_or_else(Body::empty, |v| Body::from(serde_json::to_vec(&v).unwrap()));
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let code = value["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    (status, code)
}

async fn mark_read(app: &Router, thread: &str) -> (u16, String) {
    let body = contracts::NativeReadRequest {
        expected_version: "synthetic-version".into(),
    };
    let uri = format!("/v1/accounts/one/threads/{thread}/read-state");
    let body = serde_json::to_value(body).unwrap();
    send(app, "POST", &uri, Some(body)).await
}

#[tokio::test]
async fn an_unknown_chat_is_not_found_and_a_known_one_needs_a_saved_message() {
    let (_temp, core, app) = setup();
    known_chat_without_messages(&core);
    crate::test_accounts::sign_in(&core);
    // `GET /threads/{id}` decides from the same session rows.
    let thread = |id: &str| format!("/v1/accounts/one/threads/{id}");
    assert_eq!(send(&app, "GET", &thread("peer"), None).await.0, 200);
    let unknown = (404, "not_found".to_owned());
    assert_eq!(send(&app, "GET", &thread("nobody"), None).await, unknown);
    // Before, both chats reported 409 read_notification_boundary_unavailable.
    assert_eq!(mark_read(&app, "nobody").await, unknown);
    let boundary = (409, "read_notification_boundary_unavailable".to_owned());
    assert_eq!(mark_read(&app, "peer").await, boundary);
}

#[tokio::test]
async fn the_sign_in_check_still_comes_before_the_chat_lookup() {
    let (_temp, core, app) = setup();
    known_chat_without_messages(&core);
    assert_eq!(
        mark_read(&app, "nobody").await,
        (409, "auth_required".to_owned())
    );
}

async fn mark_unread(app: &Router, thread: &str) -> (u16, String) {
    let uri = format!("/v1/accounts/one/threads/{thread}/unread-mark");
    send(app, "PUT", &uri, None).await
}

#[tokio::test]
async fn an_unread_mark_needs_sign_in_and_an_ordinary_known_chat() {
    let (_temp, core, app) = setup();
    known_chat_without_messages(&core);
    let signed_out = (409, "auth_required".to_owned());
    assert_eq!(mark_unread(&app, "nobody").await, signed_out);
    crate::test_accounts::sign_in(&core);
    let unknown = (404, "not_found".to_owned());
    assert_eq!(mark_unread(&app, "nobody").await, unknown);
    let unsupported = (409, "ordinary_thread_required".to_owned());
    assert_eq!(mark_unread(&app, "gh_synthetic").await, unsupported);
    // Only a PUT sets the mark; marking the chat read removes it.
    let uri = "/v1/accounts/one/threads/peer/unread-mark";
    assert_eq!(send(&app, "DELETE", uri, None).await.0, 405);
}

#[tokio::test]
async fn an_unread_mark_needs_the_read_state_scope() {
    let (_temp, core, app) = setup();
    let reader = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let digest = format!("{:x}", sha2::Sha256::digest(reader.as_bytes()));
    let accounts = ["one".to_owned()];
    core.store
        .issue_token("reader", &digest, &accounts, &["read".into()], None)
        .unwrap();
    let request = Request::builder()
        .method("PUT")
        .uri("/v1/accounts/one/threads/peer/unread-mark")
        .header("authorization", format!("Bearer {reader}"))
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status().as_u16(), 403);
}
