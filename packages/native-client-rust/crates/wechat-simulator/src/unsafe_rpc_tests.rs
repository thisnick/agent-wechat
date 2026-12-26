//! End-to-end simulator + hub tests for `POST /v1/accounts/{a}/unsafe/rpc`.

use crate::{
    contract::{Control, RawRpcSimBehavior},
    test_hub::TestHub,
};
use base64::Engine as _;
use serde_json::{json, Value};

async fn post_rpc(
    hub: &TestHub,
    token: &str,
    key: &str,
    body: &Value,
) -> (u16, Option<String>, Value) {
    let url = format!("{}/unsafe/rpc", hub.base);
    let res = hub
        .client
        .post(&url)
        .bearer_auth(token)
        .header("idempotency-key", key)
        .json(body)
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    let cache = res
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let json: Value = res.json().await.unwrap();
    (status, cache, json)
}

async fn mint_rpc_token(hub: &TestHub) -> String {
    let issued: Value = hub
        .client
        .post(format!("{}/tokens", hub.api))
        .bearer_auth(hub.token)
        .json(&json!({
            "name": "unsafe-rpc-test",
            "accounts": ["alpha"],
            "scopes": ["unsafe-rpc"]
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

fn set_rule(hub: &TestHub, cgi: u16, path: &str, behavior: RawRpcSimBehavior) {
    hub.engine
        .control(Control::RawRpcRule {
            account: "alpha".into(),
            cgi,
            path: path.into(),
            behavior,
        })
        .unwrap();
}

#[tokio::test]
async fn simulator_unsafe_rpc_end_to_end_gates_cookie_uncertainty_and_signout() {
    let hub = TestHub::start("aw-sim-unsafe-rpc", "alpha").await;
    let body_b64 = base64::engine::general_purpose::STANDARD.encode(
        wechat_protocol::protobuf::message(&[wechat_protocol::protobuf::uint(2, 42)]).unwrap(),
    );
    let req_body = json!({
        "transport": "short",
        "cgi": 222,
        "path": "/cgi-bin/micromsg-bin/sendappmsg",
        "bodyBase64": body_b64,
        "baseRequest": "prepend_field_1",
        "baseRequestScene": 0,
        "timeoutSeconds": 10
    });

    // 1. Off by default even for owner token.
    let (st, _, res) = post_rpc(&hub, hub.token, "sim-off-1", &req_body).await;
    assert_eq!(
        (st, res["error"]["code"].as_str()),
        (403, Some("unsafe_protocol_disabled"))
    );

    // 2. Enable switch: owner token still refused; mint dedicated unsafe-rpc token.
    hub.core.configure_allow_unsafe_protocol(true);
    let (st, _, res) = post_rpc(&hub, hub.token, "sim-owner-1", &req_body).await;
    assert_eq!(
        (st, res["error"]["code"].as_str()),
        (403, Some("unsafe_rpc_scope_required"))
    );
    let rpc_token = mint_rpc_token(&hub).await;

    // 3. Successful raw RPC returns reply with Cache-Control: no-store and updates cookie.
    let reply_bytes = vec![10, 4, 8, 0, 16, 1];
    set_rule(
        &hub,
        222,
        "/cgi-bin/micromsg-bin/sendappmsg",
        RawRpcSimBehavior::Reply {
            body: reply_bytes.clone(),
            update_cookie: true,
        },
    );
    let (st, cache, ok_json) = post_rpc(&hub, &rpc_token, "sim-ok-1", &req_body).await;
    assert_eq!(st, 200);
    assert_eq!(cache.as_deref(), Some("no-store"));
    assert_eq!(ok_json["cookieUpdated"], true);
    assert_eq!(ok_json["replyBytes"], reply_bytes.len());
    assert_eq!(
        ok_json["replyBase64"],
        base64::engine::general_purpose::STANDARD.encode(&reply_bytes)
    );

    // 4. Repeat same key -> 409 unsafe_rpc_already_submitted (reason: completed).
    let (st, _, repeat_json) = post_rpc(&hub, &rpc_token, "sim-ok-1", &req_body).await;
    assert_eq!(st, 409);
    assert_eq!(repeat_json["error"]["code"], "unsafe_rpc_already_submitted");
    assert_eq!(repeat_json["error"]["reason"], "completed");

    // 5. Lost reply after submit -> 502 unsafe_rpc_uncertain (retryable: false).
    set_rule(
        &hub,
        222,
        "/cgi-bin/micromsg-bin/sendappmsg",
        RawRpcSimBehavior::DropAfterSubmit,
    );
    let (st, _, drop_json) = post_rpc(&hub, &rpc_token, "sim-drop-1", &req_body).await;
    assert_eq!(st, 502);
    assert_eq!(drop_json["error"]["code"], "unsafe_rpc_uncertain");
    assert_eq!(drop_json["error"]["retryable"], false);

    // 6. Caller sign-out RPC breaks session; next call reports signed out without looping.
    set_rule(
        &hub,
        282,
        "/cgi-bin/micromsg-bin/logout",
        RawRpcSimBehavior::SignOutSession,
    );
    let signout_body = json!({
        "cgi": 282,
        "path": "/cgi-bin/micromsg-bin/logout",
        "bodyBase64": ""
    });
    let (st, _, _) = post_rpc(&hub, &rpc_token, "sim-signout-1", &signout_body).await;
    assert_eq!(st, 200);

    let (st, _, after_json) = post_rpc(&hub, &rpc_token, "sim-after-signout-1", &req_body).await;
    assert_eq!(
        (st, after_json["error"]["code"].as_str()),
        (409, Some("auth_required"))
    );

    let acct: Value = hub
        .client
        .get(&hub.base)
        .bearer_auth(hub.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(acct["authenticated"], false);
}
