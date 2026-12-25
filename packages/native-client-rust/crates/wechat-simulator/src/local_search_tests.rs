//! End-to-end simulator integration tests verifying that local text search on
//! `GET /favorites?search=...` and `GET /moments?search=...` searches the real
//! `favorite.db` and `sns.db` written by the hub and triggers ZERO simulator
//! Favorites sync RPCs and ZERO simulator Moments timeline/album/pinned/post RPCs.
use crate::{
    contract::Control,
    test_hub::{TestHub, HUB_TOKEN, SETTLE_TIMEOUT},
};
use std::time::{Duration, Instant};
use wechat_core::{FavoriteList, FavoriteStatus, MomentPage};

fn rpc_count(hub: &TestHub, op: &str) -> u64 {
    hub.engine.snapshot().unwrap()["requests"][op]
        .as_u64()
        .unwrap_or(0)
}

async fn wait_for_seeded_favorites(hub: &TestHub, expected: usize) -> FavoriteList {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let list: FavoriteList = hub
            .client
            .get(format!("{}/favorites?limit=50", hub.base))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if list.items.len() >= expected
            && list
                .items
                .iter()
                .all(|item| item.status == FavoriteStatus::Complete)
        {
            return list;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "seeded favorites did not finish syncing (have {})",
            list.items.len()
        );
        tokio::time::sleep(remaining.min(Duration::from_millis(50))).await;
    }
}

async fn wait_for_favorites_sync_idle(hub: &TestHub) {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let mut stable = 0usize;
    let mut last = (
        rpc_count(hub, "favorites_info"),
        rpc_count(hub, "favorites_sync"),
        rpc_count(hub, "favorites_batch_get"),
    );
    loop {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let current = (
            rpc_count(hub, "favorites_info"),
            rpc_count(hub, "favorites_sync"),
            rpc_count(hub, "favorites_batch_get"),
        );
        if current == last {
            stable += 1;
            if stable >= 6 {
                return;
            }
        } else {
            stable = 0;
            last = current;
        }
        assert!(Instant::now() < deadline, "favorites sync did not go idle");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favorites_and_moments_search_read_local_dbs_with_zero_upstream_rpcs() {
    let hub = TestHub::start("simulator-local-search-", "personal").await;

    // 1. Seed Favorites and wait for the initial sync to populate favorite.db.
    hub.engine
        .control(Control::SeedFavorites {
            account: "personal".into(),
            notify: true,
            include_media: false,
        })
        .unwrap();
    let seeded_favs = wait_for_seeded_favorites(&hub, 6).await;
    assert!(seeded_favs.items.len() >= 6);
    wait_for_favorites_sync_idle(&hub).await;

    // 2. Seed synthetic Moments posts and fetch page 1 once so sns.db holds them.
    let moment_a = hub
        .engine
        .control(Control::MomentPost {
            account: "personal".into(),
            author: Some("sim_mei".into()),
            text: "周末西湖徒步 Ｒ＆Ｄ 笔记".into(),
            notify: false,
            location: None,
            media: Vec::new(),
            share: None,
            content_style: None,
        })
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _moment_b = hub
        .engine
        .control(Control::MomentPost {
            account: "personal".into(),
            author: Some("sim_daniel".into()),
            text: "Unrelated weather update".into(),
            notify: false,
            location: None,
            media: Vec::new(),
            share: None,
            content_style: None,
        })
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let initial_moments: MomentPage = hub
        .client
        .get(format!("{}/moments?limit=20", hub.base))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(initial_moments.items.iter().any(|m| m.id == moment_a));

    // 3. Snapshot all Favorites and Moments upstream RPC counters BEFORE searching.
    let before_fav_info = rpc_count(&hub, "favorites_info");
    let before_fav_sync = rpc_count(&hub, "favorites_sync");
    let before_fav_batch = rpc_count(&hub, "favorites_batch_get");
    let before_mom_feed = rpc_count(&hub, "moments_feed");
    let before_mom_album = rpc_count(&hub, "moments_album");
    let before_mom_pinned = rpc_count(&hub, "moments_pinned");
    let before_mom_post = rpc_count(&hub, "moments_post");

    // 4. Search Favorites locally (by tag name "Travel" and via `query=` alias).
    let fav_hit: FavoriteList = hub
        .client
        .get(format!("{}/favorites?search=Travel", hub.base))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!fav_hit.items.is_empty());
    assert_eq!(fav_hit.scan_complete, Some(true));
    assert_eq!(fav_hit.synced, Some(true));
    assert_eq!(fav_hit.pending_details_count, Some(0));

    let fav_alias: FavoriteList = hub
        .client
        .get(format!("{}/favorites?query=Design", hub.base))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!fav_alias.items.is_empty());

    // 5. Search Moments locally (Chinese + full-width folded, author-scoped, and via `query=` alias).
    let mom_hit: MomentPage = hub
        .client
        .get(format!(
            "{}/moments?search=%E8%A5%BF%E6%B9%96%20r%26d",
            hub.base
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mom_hit.items.len(), 1);
    assert_eq!(mom_hit.items[0].id, moment_a);
    assert_eq!(mom_hit.scan_complete, Some(true));
    assert!(mom_hit.saved_count.unwrap_or(0) >= 2);
    assert_eq!(mom_hit.partial, Some(true));

    let mom_author_alias: MomentPage = hub
        .client
        .get(format!(
            "{}/moments?author=sim_mei&query=%E5%BE%92%E6%AD%A5",
            hub.base
        ))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mom_author_alias.items.len(), 1);
    assert_eq!(mom_author_alias.items[0].id, moment_a);

    // Give any hypothetical background task a moment to run, then verify ZERO new RPCs.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(rpc_count(&hub, "favorites_info"), before_fav_info);
    assert_eq!(rpc_count(&hub, "favorites_sync"), before_fav_sync);
    assert_eq!(rpc_count(&hub, "favorites_batch_get"), before_fav_batch);
    assert_eq!(rpc_count(&hub, "moments_feed"), before_mom_feed);
    assert_eq!(rpc_count(&hub, "moments_album"), before_mom_album);
    assert_eq!(rpc_count(&hub, "moments_pinned"), before_mom_pinned);
    assert_eq!(rpc_count(&hub, "moments_post"), before_mom_post);
}
