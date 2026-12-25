//! End-to-end simulator + hub tests for opt-in unrecognized pushes SSE stream,
//! pre-switch retained exclusion, call-signaling filtering, and raw message reads.

use crate::{contract::Control, test_hub::TestHub};
use base64::Engine as _;
use serde_json::{json, Value};
use std::time::Duration;

async fn mint_read_token(hub: &TestHub) -> String {
    let issued: Value = hub
        .client
        .post(format!("{}/tokens", hub.api))
        .bearer_auth(hub.token)
        .json(&json!({
            "name": "unsafe-read-test",
            "accounts": ["alpha"],
            "scopes": ["unsafe-read"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    issued["token"].as_str().unwrap().to_owned()
}

async fn trigger_sync(hub: &TestHub) {
    let op: Value = hub
        .client
        .post(format!("{}/sync", hub.base))
        .bearer_auth(hub.token)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let op_id = op["id"].as_str().unwrap().to_owned();
    for _ in 0..80 {
        let cur: Value = hub
            .client
            .get(format!("{}/account-operations/{op_id}", hub.base))
            .bearer_auth(hub.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if matches!(cur["state"].as_str(), Some("succeeded" | "failed")) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("sync operation did not finish");
}

async fn read_sse_pushes(hub: &TestHub, read_token: &str, expected: usize) -> String {
    let mut sse_resp = hub
        .client
        .get(format!("{}/unsafe/pushes/stream", hub.base))
        .bearer_auth(read_token)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status().as_u16(), 200);
    assert_eq!(
        sse_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let mut text = String::new();
    while text.matches("event: push").count() < expected {
        let chunk = tokio::time::timeout(Duration::from_secs(5), sse_resp.chunk())
            .await
            .expect("sse timeout")
            .expect("chunk ok")
            .expect("stream open");
        text.push_str(&String::from_utf8_lossy(&chunk));
    }
    text
}

async fn assert_raw_and_call_refusal(
    hub: &TestHub,
    read_token: &str,
    card_msg_id: &str,
    custom_card_xml: &str,
) {
    let raw_msg: Value = hub
        .client
        .get(format!("{}/unsafe/messages/{card_msg_id}/raw", hub.base))
        .bearer_auth(read_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(raw_msg["messageType"], 49);
    assert_eq!(raw_msg["contentText"], custom_card_xml);
    assert_eq!(
        raw_msg["source"],
        "<msgsource><custom>1</custom></msgsource>"
    );

    let card_server_id = raw_msg["serverId"].as_str().unwrap().to_owned();
    hub.engine
        .control(Control::RecallMessage {
            account: "alpha".into(),
            peer: "sim_mei".into(),
            server_id: card_server_id,
            replacement_text: None,
            sender: None,
        })
        .unwrap();
    trigger_sync(hub).await;
    let recalled_raw = hub
        .client
        .get(format!("{}/unsafe/messages/{card_msg_id}/raw", hub.base))
        .bearer_auth(read_token)
        .send()
        .await
        .unwrap();
    assert!(
        recalled_raw.status().is_client_error(),
        "recalled message must be refused, got {}",
        recalled_raw.status()
    );

    hub.engine
        .control(Control::RawInboundMessage {
            account: "alpha".into(),
            peer: "sim_mei".into(),
            message_type: 50,
            content: b"<voipmsg type=\"VoIPBubbleMsg\"><VoIPBubbleMsg><msg>Call duration 00:05</msg><room_type>1</room_type><roomid>12345</roomid><inviteid>67890</inviteid></VoIPBubbleMsg></voipmsg>".to_vec(),
            source: None,
            notify: true,
        })
        .unwrap();
    trigger_sync(hub).await;
    let msgs: Value = hub
        .client
        .get(format!("{}/threads/sim_mei/messages?limit=20", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let call_msg = msgs["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["type"] == 50)
        .expect("type-50 call row must be saved before asserting raw-read refusal");
    let call_id = call_msg["id"].as_str().unwrap();
    let call_raw = hub
        .client
        .get(format!("{}/unsafe/messages/{call_id}/raw", hub.base))
        .bearer_auth(read_token)
        .send()
        .await
        .unwrap();
    assert_eq!(call_raw.status().as_u16(), 409);
    let err: Value = call_raw.json().await.unwrap();
    assert_eq!(err["error"]["code"], "unsafe_message_raw_unavailable");
}

#[tokio::test]
async fn simulator_unsafe_pushes_end_to_end_streams_filters_calls_and_reads_raw_messages() {
    let hub = TestHub::start("aw-sim-unsafe-pushes", "alpha").await;

    // 1. Pre-switch unknown sync command arrives while allowUnsafeProtocol is OFF.
    hub.engine
        .control(Control::RawSyncCommand {
            account: "alpha".into(),
            command_id: 777,
            payload: b"PRE_SWITCH_UNKNOWN_CMD".to_vec(),
            notify: true,
        })
        .unwrap();
    trigger_sync(&hub).await;

    hub.core.configure_allow_unsafe_protocol(true);
    let read_token = mint_read_token(&hub).await;

    let initial: Value = hub
        .client
        .get(format!("{}/unsafe/pushes", hub.base))
        .bearer_auth(&read_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial["pendingCount"], 0);

    let with_retained: Value = hub
        .client
        .get(format!("{}/unsafe/pushes?includeRetained=true", hub.base))
        .bearer_auth(&read_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(with_retained["items"].as_array().unwrap().len(), 1);
    assert_eq!(with_retained["items"][0]["retained"], true);

    let events_before: Value = hub
        .client
        .get(format!("{}/events?newest=true&limit=1", hub.base))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let event_cursor_before = events_before["nextCursor"].as_str().unwrap().to_owned();

    // 2. While switch is ON, inject unknown cmd, ilinkvoip sysmsg, and unparsed type-49 card.
    hub.engine
        .control(Control::RawSyncCommand {
            account: "alpha".into(),
            command_id: 888,
            payload: b"LIVE_UNKNOWN_CMD_PAYLOAD".to_vec(),
            notify: true,
        })
        .unwrap();
    hub.engine
        .control(Control::RawInboundMessage {
            account: "alpha".into(),
            peer: "sim_mei".into(),
            message_type: 10002,
            content: b"<sysmsg type=\"ilinkvoip\"><voipmt><roomid>99</roomid></voipmt></sysmsg>"
                .to_vec(),
            source: None,
            notify: true,
        })
        .unwrap();
    let custom_card_xml = "<msg><appmsg appid=\"\"><title>Custom</title><type>9999</type><customtag>SECRET_CARD_XML</customtag></appmsg></msg>";
    hub.engine
        .control(Control::RawInboundMessage {
            account: "alpha".into(),
            peer: "sim_mei".into(),
            message_type: 49,
            content: custom_card_xml.as_bytes().to_vec(),
            source: Some("<msgsource><custom>1</custom></msgsource>".into()),
            notify: true,
        })
        .unwrap();
    trigger_sync(&hub).await;

    let text = read_sse_pushes(&hub, &read_token, 2).await;
    assert!(text.contains("event: hello"));
    assert!(!text.contains("ilinkvoip"));
    assert!(text
        .contains(&base64::engine::general_purpose::STANDARD.encode(b"LIVE_UNKNOWN_CMD_PAYLOAD")));
    assert!(text
        .contains(&base64::engine::general_purpose::STANDARD.encode(custom_card_xml.as_bytes())));

    // Normal `/events` stream must NEVER emit any unsafe push event.
    let events_after: Value = hub
        .client
        .get(format!(
            "{}/events?after={event_cursor_before}&limit=50",
            hub.base
        ))
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for ev in events_after["items"].as_array().unwrap() {
        assert!(!ev["kind"].as_str().unwrap_or("").contains("unsafe"));
    }

    let pending: Value = hub
        .client
        .get(format!("{}/unsafe/pushes?state=pending", hub.base))
        .bearer_auth(&read_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pending["pendingCount"], 2);
    let items = pending["items"].as_array().unwrap();
    let card_msg_id = items
        .iter()
        .find(|item| item["source"] == "unsupported_message")
        .unwrap()["messageId"]
        .as_str()
        .unwrap()
        .to_owned();

    assert_raw_and_call_refusal(&hub, &read_token, &card_msg_id, custom_card_xml).await;

    for item in items {
        let id = item["id"].as_str().unwrap();
        let ack = hub
            .client
            .post(format!("{}/unsafe/pushes/{id}/ack", hub.base))
            .bearer_auth(&read_token)
            .json(&json!({"outcome": "handled"}))
            .send()
            .await
            .unwrap();
        assert_eq!(ack.status().as_u16(), 200);
    }
    let after_ack: Value = hub
        .client
        .get(format!("{}/unsafe/pushes?state=pending", hub.base))
        .bearer_auth(&read_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_ack["pendingCount"], 0);
}
