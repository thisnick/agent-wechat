//! End-to-end simulator + hub HTTP API tests for Official Accounts pinyin
//! matching (`GET /official-accounts?search=...`) and saved article feed search
//! (`GET /official-accounts/feed?search=...`).

use crate::{
    contract::Control,
    test_hub::{TestHub, HUB_TOKEN, SETTLE_TIMEOUT},
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use wechat_core::{MessageArticle, OfficialAccountFeed, OfficialAccountList};
use wechat_store::Operation;

async fn trigger_sync(hub: &TestHub) {
    let op: Operation = hub
        .client
        .post(format!("{}/sync", hub.base))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    wait_operation(hub, &op.id).await;
}

async fn wait_operation(hub: &TestHub, op_id: &str) -> Operation {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let op: Operation = hub
            .client
            .get(format!("{}/account-operations/{op_id}", hub.base))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if matches!(op.state.as_str(), "succeeded" | "failed" | "needs_review") {
            return op;
        }
        assert!(
            Instant::now() < deadline,
            "operation {op_id} did not settle: {op:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn wait_official_accounts(hub: &TestHub, expected_min: usize) -> OfficialAccountList {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let list: OfficialAccountList = hub
            .client
            .get(format!("{}/official-accounts", hub.base))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if list.items.len() >= expected_min {
            return list;
        }
        assert!(
            Instant::now() < deadline,
            "expected at least {expected_min} official accounts, got {}",
            list.items.len()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn wait_feed_count(hub: &TestHub, expected_min: usize) -> OfficialAccountFeed {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let feed: OfficialAccountFeed = hub
            .client
            .get(format!("{}/official-accounts/feed", hub.base))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if feed.items.len() >= expected_min {
            return feed;
        }
        assert!(
            Instant::now() < deadline,
            "expected at least {expected_min} feed pushes, got {}",
            feed.items.len()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn get_oa_list(hub: &TestHub, param: &str, value: &str) -> OfficialAccountList {
    hub.client
        .get(format!("{}/official-accounts", hub.base))
        .bearer_auth(HUB_TOKEN)
        .query(&[(param, value)])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn get_oa_feed_search(hub: &TestHub, param: &str, value: &str) -> OfficialAccountFeed {
    hub.client
        .get(format!("{}/official-accounts/feed", hub.base))
        .bearer_auth(HUB_TOKEN)
        .query(&[(param, value)])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simulator_official_accounts_pinyin_and_feed_search_preserve_secondary_item_index() {
    let hub = TestHub::start("sim-oa-search-", "personal").await;

    // 1. Seed default simulator Official Accounts (`gh_sim_harbour` + `gh_sim_transit`)
    // including the 2-article push on `gh_sim_harbour`.
    let engine = hub.engine.clone();
    tokio::task::spawn_blocking(move || {
        engine.control(Control::SeedOfficialAccounts {
            account: "personal".into(),
        })
    })
    .await
    .unwrap()
    .unwrap();
    trigger_sync(&hub).await;
    let initial = wait_official_accounts(&hub, 2).await;
    assert_eq!(initial.total, 2);
    let initial_feed = wait_feed_count(&hub, 1).await;
    assert_eq!(initial_feed.items[0].articles.len(), 2);
    assert_eq!(initial_feed.scan_complete, None);

    // 2. Verify `search`, `q`, and `query` on GET /official-accounts.
    for (param, val, expected_id) in [
        ("search", "harbourhiking", "gh_sim_harbour"),
        ("q", "harbourtransit", "gh_sim_transit"),
        ("query", "ＦＥＲＲＹ", "gh_sim_transit"),
    ] {
        let found = get_oa_list(&hub, param, val).await;
        assert_eq!(found.total, 1, "{param}={val}");
        assert_eq!(found.items[0].id, expected_id, "{param}={val}");
    }

    // 3. Search the 2-article push for its secondary item ("ridge fog"):
    // only index 1 is returned, index 0 is omitted, and GET /messages/{id}/article?item=1 opens it.
    let fog = get_oa_feed_search(&hub, "search", "ridge fog").await;
    assert_eq!(fog.scan_complete, Some(true));
    assert_eq!(fog.items.len(), 1);
    assert_eq!(fog.items[0].account_id, "gh_sim_harbour");
    assert_eq!(fog.items[0].articles.len(), 1);
    assert_eq!(fog.items[0].articles[0].index, 1);
    assert_eq!(fog.items[0].articles[0].title, "Packing for ridge fog");

    let msg_id = &fog.items[0].message_id;
    let article: MessageArticle = hub
        .client
        .get(format!("{}/messages/{msg_id}/article", hub.base))
        .bearer_auth(HUB_TOKEN)
        .query(&[("item", fog.items[0].articles[0].index.to_string())])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(article.title, "Packing for ridge fog");

    // 4. Follow the synthetic Chinese OA (`gh_sim_coffee`, "山海咖啡志"), whose ModContact
    // populates WeChat-format pinyin (`shanhaikafeizhi` / `SHKFZ`) and delivers a 2-article push.
    let follow_op: Operation = hub
        .client
        .post(format!("{}/official-accounts", hub.base))
        .bearer_auth(HUB_TOKEN)
        .header("Idempotency-Key", "sim-oa-follow-coffee-1")
        .json(&json!({ "id": "gh_sim_coffee" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let done = wait_operation(&hub, &follow_op.id).await;
    assert_eq!(done.state, "succeeded", "{done:?}");
    trigger_sync(&hub).await;
    wait_official_accounts(&hub, 3).await;
    wait_feed_count(&hub, 2).await;

    // 5. Verify Chinese, full pinyin, pinyin initials, full-width ASCII, and alias matching.
    for (param, val) in [
        ("search", "山海咖啡志"),
        ("search", "shanhaikafeizhi"),
        ("search", "shkfz"),
        ("search", "ＳＨＫＦＺ"),
        ("q", "shanhaicoffee"),
        ("query", "shkf"),
    ] {
        let found = get_oa_list(&hub, param, val).await;
        assert_eq!(found.total, 1, "{param}={val}");
        assert_eq!(found.items[0].id, "gh_sim_coffee", "{param}={val}");
    }

    // 6. Verify publisher-pinyin + Chinese/English article multi-term AND search preserves index 1.
    for (param, val) in [
        ("search", "shkfz 手冲"),
        ("q", "山海 pour-over"),
        ("query", "ＳＨＫＦＺ\u{3000}水温"),
    ] {
        let feed = get_oa_feed_search(&hub, param, val).await;
        assert_eq!(feed.scan_complete, Some(true), "{param}={val}");
        assert_eq!(feed.items.len(), 1, "{param}={val}");
        assert_eq!(feed.items[0].account_id, "gh_sim_coffee", "{param}={val}");
        assert_eq!(feed.items[0].articles.len(), 1, "{param}={val}");
        assert_eq!(feed.items[0].articles[0].index, 1, "{param}={val}");
        assert_eq!(feed.items[0].articles[0].title, "手冲滤杯与水温指南");
    }

    // 7. Whitespace-only feed search returns 400 invalid_request.
    let bad = hub
        .client
        .get(format!("{}/official-accounts/feed", hub.base))
        .bearer_auth(HUB_TOKEN)
        .query(&[("search", "   ")])
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);
    let err_body: Value = bad.json().await.unwrap();
    assert_eq!(err_body["error"]["code"], "invalid_request");
}
