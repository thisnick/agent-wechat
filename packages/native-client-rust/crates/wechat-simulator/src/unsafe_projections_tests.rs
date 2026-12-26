//! End-to-end simulator + hub test covering the full 3-part opt-in unsafe extension loop:
//! raw RPC -> unrecognized push SSE -> local message projection (outgoing & incoming) ->
//! real-sync-wins replacement -> safe undo -> explicit ack.

use crate::{contract::Control, test_hub::TestHub};
use base64::Engine as _;
use serde_json::{json, Value};
use std::time::Duration;
use wechat_protocol::protobuf as p;

async fn mint_token(hub: &TestHub, name: &str, scopes: &[&str]) -> String {
    let issued: Value = hub
        .client
        .post(format!("{}/tokens", hub.api))
        .bearer_auth(hub.token)
        .json(&json!({
            "name": name,
            "accounts": ["alpha"],
            "scopes": scopes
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
        if cur["state"].as_str() == Some("succeeded") {
            return;
        }
        if cur["state"].as_str() == Some("failed") {
            panic!("sync operation failed: {cur}");
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("sync operation did not finish");
}

fn encode_add_msg(
    from: &str,
    to: &str,
    msg_type: u32,
    content: &str,
    sid: u64,
    time: u32,
    seq: u32,
) -> Vec<u8> {
    p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::bytes(1, from.as_bytes())),
        p::bytes(3, &p::bytes(1, to.as_bytes())),
        p::uint(4, msg_type.into()),
        p::bytes(5, &p::bytes(1, content.as_bytes())),
        p::uint(6, 0),
        p::uint(7, 0),
        p::bytes(8, &p::buffer(&[])),
        p::uint(9, time.into()),
        p::bytes(10, b"<msgsource/>"),
        p::uint(12, sid),
        p::uint(13, seq.into()),
    ])
    .unwrap()
}

async fn post_projection(hub: &TestHub, save_token: &str, body: &Value) -> Value {
    hub.client
        .post(format!("{}/unsafe/projections/messages", hub.base))
        .bearer_auth(save_token)
        .json(body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn list_mei_messages(hub: &TestHub) -> Vec<Value> {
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
    msgs["items"].as_array().unwrap().clone()
}

#[tokio::test]
async fn simulator_full_unsafe_loop_rpc_push_project_real_sync_wins_and_undo() {
    let hub = TestHub::start("aw-sim-unsafe-projections", "alpha").await;
    hub.core.configure_allow_unsafe_protocol(true);

    let rpc_token = mint_token(&hub, "rpc", &["unsafe-rpc"]).await;
    let read_token = mint_token(&hub, "read", &["unsafe-read"]).await;
    let save_token = mint_token(&hub, "save", &["unsafe-save"]).await;

    // 1. Outgoing raw RPC + local outgoing message projection.
    let rpc_body = p::message(&[p::uint(2, 1)]).unwrap();
    let rpc_res: Value = hub
        .client
        .post(format!("{}/unsafe/rpc", hub.base))
        .bearer_auth(&rpc_token)
        .header("idempotency-key", "loop-send-1")
        .json(&json!({
            "transport": "short",
            "cgi": 222,
            "path": "/cgi-bin/micromsg-bin/sendappmsg",
            "bodyBase64": base64::engine::general_purpose::STANDARD.encode(&rpc_body),
            "baseRequest": "prepend_field_1"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rpc_res["cgi"], 222);

    let out_card_xml =
        "<msg><appmsg appid=\"\"><title>Loop Card</title><type>9999</type></appmsg></msg>";
    let out_proj = post_projection(
        &hub,
        &save_token,
        &json!({
            "threadId": "sim_mei",
            "direction": "outgoing",
            "messageType": 49,
            "serverId": "770001",
            "createTime": 1_790_000_100,
            "content": out_card_xml,
            "summary": "[Custom] Loop Card"
        }),
    )
    .await;
    assert_eq!(out_proj["created"], true);
    assert_eq!(out_proj["origin"], "unsafe_local");
    let out_proj_id = out_proj["projectionId"].as_str().unwrap().to_owned();

    // 2. Unrecognized push arrives -> read via inbox -> project incoming tied to sourcePushId -> ack.
    hub.engine
        .control(Control::RawSyncCommand {
            account: "alpha".into(),
            command_id: 777,
            payload: b"CUSTOM_PUSH_PAYLOAD".to_vec(),
            notify: true,
        })
        .unwrap();
    trigger_sync(&hub).await;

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
    let push_id = pending["items"][0]["id"].as_str().unwrap().to_owned();

    let in_req = json!({
        "threadId": "sim_mei",
        "direction": "incoming",
        "senderId": "sim_mei",
        "messageType": 1,
        "serverId": "770002",
        "createTime": 1_790_000_500,
        "content": "Provisional incoming body",
        "summary": "Provisional incoming body",
        "sourcePushId": push_id
    });
    let in_proj = post_projection(&hub, &save_token, &in_req).await;
    assert_eq!(in_proj["created"], true);
    let in_proj_id = in_proj["projectionId"].as_str().unwrap().to_owned();

    let in_replay = post_projection(&hub, &save_token, &in_req).await;
    assert_eq!(in_replay["created"], false);
    assert_eq!(in_replay["projectionId"], in_proj_id);

    let ack = hub
        .client
        .post(format!("{}/unsafe/pushes/{push_id}/ack", hub.base))
        .bearer_auth(&read_token)
        .json(&json!({"outcome": "projected"}))
        .send()
        .await
        .unwrap();
    assert_eq!(ack.status().as_u16(), 200);

    // 3. Real sync later delivers authoritative serverId 770002 with different body AND time!
    let real_cmd = encode_add_msg(
        "sim_mei",
        "sim_alpha",
        1,
        "Authoritative server body",
        770002,
        1_790_000_200,
        99,
    );
    hub.engine
        .control(Control::RawSyncCommand {
            account: "alpha".into(),
            command_id: 5,
            payload: real_cmd,
            notify: true,
        })
        .unwrap();
    trigger_sync(&hub).await;

    let items = list_mei_messages(&hub).await;
    let real_msg = items
        .iter()
        .find(|m| m["serverId"] == "770002")
        .expect("real synced 770002 must exist");
    assert_eq!(real_msg["body"], "Authoritative server body");

    // Undo of the superseded incoming projection must fail with 409 unsafe_projection_superseded.
    let undo_sup = hub
        .client
        .delete(format!("{}/unsafe/projections/{in_proj_id}", hub.base))
        .bearer_auth(&save_token)
        .send()
        .await
        .unwrap();
    assert_eq!(undo_sup.status().as_u16(), 409);
    let sup_err: Value = undo_sup.json().await.unwrap();
    assert_eq!(sup_err["error"]["code"], "unsafe_projection_superseded");

    // 4. Undo of the non-superseded outgoing projection succeeds and removes only that row.
    let undo_out: Value = hub
        .client
        .delete(format!("{}/unsafe/projections/{out_proj_id}", hub.base))
        .bearer_auth(&save_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(undo_out["deleted"], true);
    assert_eq!(undo_out["origin"], "unsafe_local");

    let items_after = list_mei_messages(&hub).await;
    assert!(items_after.iter().all(|m| m["serverId"] != "770001"));
    assert!(items_after.iter().any(|m| m["serverId"] == "770002"));
}
