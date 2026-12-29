use super::*;
use tower::ServiceExt;
use wechat_profile::{MessageProjection, RawFields, SqlValue, WriteOptions};

const TEST_PASSWORD: [u8; 32] = [44u8; 32];

struct SeedMessage<'a> {
    peer: &'a str,
    sender: &'a str,
    server_id: &'a str,
    sort_seq: i64,
    create_time: i64,
    text: &'a str,
}

fn project_text(
    location: &wechat_profile::ProfileLocation,
    keys: &wechat_profile::KeyFile,
    msg: SeedMessage<'_>,
) {
    let mut fields = RawFields::new();
    for (k, v) in [
        ("local_type", 1i64),
        ("sort_seq", msg.sort_seq),
        ("create_time", msg.create_time),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 1),
        ("origin_source", 0),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    fields.insert("message_content".into(), SqlValue::Text(msg.text.into()));
    fields.insert("source".into(), SqlValue::Text(String::new()));
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: format!("api-search-test-{}", msg.server_id),
    };
    wechat_profile::apply_message_projection(
        location,
        keys,
        &MessageProjection {
            peer: msg.peer.into(),
            sender: msg.sender.into(),
            from: msg.peer.into(),
            to: "wxid_self".into(),
            server_message_id: msg.server_id.into(),
            fields,
            packed_other_fields: vec![],
        },
        &options,
    )
    .unwrap();
}

pub(crate) fn setup_profile_api() -> (tempfile::TempDir, Arc<Core>, Router) {
    let (temp, core, app) = tests::setup();
    let account = core.store.account("one").unwrap();
    let (location, keys, _) =
        wechat_profile::initialize_profile(&account.profile_path, &TEST_PASSWORD).unwrap();
    for msg in [
        SeedMessage {
            peer: "alice",
            sender: "alice",
            server_id: "10",
            sort_seq: 1000,
            create_time: 100,
            text: "Quarterly PDF report",
        },
        SeedMessage {
            peer: "alice",
            sender: "alice",
            server_id: "20",
            sort_seq: 2000,
            create_time: 200,
            text: "Unrelated note",
        },
        SeedMessage {
            peer: "alice",
            sender: "alice",
            server_id: "30",
            sort_seq: 3000,
            create_time: 300,
            text: "Second PDF invoice",
        },
        SeedMessage {
            peer: "team@chatroom",
            sender: "alice",
            server_id: "40",
            sort_seq: 2500,
            create_time: 250,
            text: "alice:\nGroup ＰＤＦ summary",
        },
    ] {
        project_text(&location, &keys, msg);
    }

    let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
    keys.write_new(&keyfile).unwrap();
    core.store.set_keys_file("one", &keyfile).unwrap();
    (temp, core, app)
}

async fn get_json(app: &Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", format!("Bearer {}", tests::OWNER))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, value)
}

#[tokio::test]
async fn streaming_message_search_routes_support_search_query_alias_kind_and_cursor() {
    let (_temp, core, app) = setup_profile_api();

    // Account-wide search accepts both `search=` and `query=`, returns `scanComplete` and pages cleanly.
    let (status, page1) = get_json(&app, "/v1/accounts/one/messages?search=pdf&limit=2").await;
    assert_eq!(status, StatusCode::OK, "page1: {page1}");
    assert_eq!(page1["items"].as_array().unwrap().len(), 2);
    assert_eq!(page1["items"][0]["serverId"], "30");
    assert_eq!(page1["items"][1]["serverId"], "40");
    assert_eq!(page1["scanComplete"], false);
    let cursor = page1["nextCursor"].as_str().unwrap();

    let (status, page2) = get_json(
        &app,
        &format!("/v1/accounts/one/messages?query=pdf&limit=2&cursor={cursor}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page2["items"].as_array().unwrap().len(), 1);
    assert_eq!(page2["items"][0]["serverId"], "10");
    assert_eq!(page2["scanComplete"], true);
    assert!(page2["nextCursor"].is_null());

    // `kind=group` restricts account-wide search to group threads.
    let (status, group_only) =
        get_json(&app, "/v1/accounts/one/messages?search=pdf&kind=group").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(group_only["items"].as_array().unwrap().len(), 1);
    assert_eq!(group_only["items"][0]["threadId"], "team@chatroom");
    assert_eq!(group_only["scanComplete"], true);

    // `kind=group` without `search` also streams matching group messages.
    let (status, group_unfiltered) = get_json(&app, "/v1/accounts/one/messages?kind=group").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(group_unfiltered["items"].as_array().unwrap().len(), 1);
    assert_eq!(group_unfiltered["items"][0]["serverId"], "40");
    assert_eq!(group_unfiltered["scanComplete"], true);

    // Single-chat search uses `/threads/{thread}/messages?search=...`.
    let (status, chat_search) =
        get_json(&app, "/v1/accounts/one/threads/alice/messages?search=pdf").await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = chat_search["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["serverId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["30", "10"]);
    assert_eq!(chat_search["scanComplete"], true);

    // Stateless keyset search writes no pagination_views rows.
    assert!(!core.store.pagination_views_exist().unwrap());
}
