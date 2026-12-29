use super::*;
use crate::tests;
use serde_json::json;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

async fn post_batch(
    app: &Router,
    account: &str,
    token: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    let mut builder = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/v1/accounts/{account}/messages/batch"))
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(
            builder
                .body(axum::body::Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

#[tokio::test]
async fn batch_reads_local_messages_in_first_requested_order_and_reports_missing() {
    let (_temp, _core, app) = message_search_tests::setup_profile_api();

    // Find local IDs of three saved messages through the normal list route.
    let (status, page) = tests::call(
        app.clone(),
        "GET",
        "/v1/accounts/one/messages?limit=50",
        Some(tests::OWNER),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let by_server = |server: &str| -> String {
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["serverId"] == server)
            .unwrap_or_else(|| panic!("serverId {server} missing in {page}"))["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let id_10 = by_server("10");
    let id_20 = by_server("20");
    let id_40 = by_server("40");

    // Order: 40, 20, 10; duplicate 40 collapses to its first position; missing and
    // malformed IDs are reported once each and never fail the batch.
    let mut absent = wechat_core::source_message_id(&id_10).unwrap();
    absent.local_id = "999999999".into();
    let missing_row = wechat_core::message_id(&absent).unwrap();
    let bogus = "not-a-message-id";
    let (status, batch) = post_batch(
        &app,
        "one",
        Some(tests::OWNER),
        json!({
            "messageIds": [id_40, id_20, id_40, bogus, id_10, missing_row, bogus]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{batch}");
    let returned: Vec<&str> = batch["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        vec![id_40.as_str(), id_20.as_str(), id_10.as_str()]
    );
    let missing: Vec<&str> = batch["missingIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(missing, vec![bogus, missing_row.as_str()]);
    assert!(batch["sourceGeneration"]
        .as_str()
        .is_some_and(|g| !g.is_empty()));
    assert_eq!(batch["coverage"]["partial"], false);

    // Found messages carry the same fields as GET /messages/{id}.
    for item in batch["items"].as_array().unwrap() {
        let id = item["id"].as_str().unwrap();
        let (status, single) = tests::call(
            app.clone(),
            "GET",
            &format!("/v1/accounts/one/messages/{id}"),
            Some(tests::OWNER),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(item["body"], single["body"]);
        assert_eq!(item["threadId"], single["threadId"]);
        assert_eq!(item["serverId"], single["serverId"]);
    }

    // Missing-only batch is still 200 with an empty items array.
    let (status, only_missing) = post_batch(
        &app,
        "one",
        Some(tests::OWNER),
        json!({ "messageIds": ["bad", "worse"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{only_missing}");
    assert_eq!(only_missing["items"].as_array().unwrap().len(), 0);
    assert_eq!(only_missing["missingIds"], json!(["bad", "worse"]));
}

#[tokio::test]
async fn batch_validates_input_bounds_scope_and_unknown_fields() {
    let (_temp, core, app) = message_search_tests::setup_profile_api();

    // Empty or oversized batches are 400 invalid_request.
    for body in [
        json!({ "messageIds": [] }),
        json!({ "messageIds": vec!["x"; 101] }),
    ] {
        let (status, body_out) = post_batch(&app, "one", Some(tests::OWNER), body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body_out}");
        assert_eq!(body_out["error"]["code"], "invalid_request");
    }
    // Unknown or missing fields are refused by request deserialization.
    for body in [
        json!({ "messageIds": [""], "extra": true }),
        json!({ "ids": ["x"] }),
    ] {
        let (status, _) = post_batch(&app, "one", Some(tests::OWNER), body).await;
        assert!(status.is_client_error(), "{status}");
    }

    // Unauthenticated requests are 401.
    let (status, _) = post_batch(&app, "one", None, json!({ "messageIds": ["x"] })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // A token limited to send scope cannot read messages.
    let send_token = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    core.store
        .issue_token(
            "send-only",
            &format!("{:x}", Sha256::digest(send_token.as_bytes())),
            &["one".into()],
            &["send".into()],
            None,
        )
        .unwrap();
    let (status, body) = post_batch(
        &app,
        "one",
        Some(send_token),
        json!({ "messageIds": ["x"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // A token with read scope on another account cannot read this account.
    let other_token = "cccccccccccccccccccccccccccccccc";
    core.store
        .issue_token(
            "other-read",
            &format!("{:x}", Sha256::digest(other_token.as_bytes())),
            &["two".into()],
            &["read".into()],
            None,
        )
        .unwrap();
    let (status, _) = post_batch(
        &app,
        "one",
        Some(other_token),
        json!({ "messageIds": ["x"] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
