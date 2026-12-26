//! Favorites sync end to end against a scripted server, and the API view of
//! stored favorites. All data is synthetic.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::state;
use std::{collections::VecDeque, sync::atomic::AtomicBool};
use wechat_protocol::{
    favorites::{
        FavoriteBatch, FavoriteItemChange, FavoriteObject, FavoriteSkipReason, FavoriteTagChange,
        FavoritesInfo,
    },
    protobuf as p, Service, ServiceRejected,
};

/// A scripted Favorites server: pages are served in order per stream, and an
/// empty page (no commands) once a stream's script runs out.
#[derive(Default)]
struct Server {
    pages: Mutex<VecDeque<(FavoriteSyncSelector, FavoriteSyncPage)>>,
    requests: Mutex<Vec<(FavoriteSyncSelector, Vec<u8>, FavoriteSyncScene)>>,
    batches: Mutex<Vec<Vec<u32>>>,
    /// Service code every detail read is refused with.
    reject_details: Mutex<Option<i32>>,
    /// Service code the usage read is refused with.
    reject_usage: Option<i32>,
    /// Items up to this ID come back with a per-item status, like item 3.
    fail_up_to: u32,
    /// Tags each item's details name; tag 7 when not listed.
    item_tags: BTreeMap<u32, Vec<u32>>,
    /// The request during which the account is logged out, as a logout
    /// that takes the account lock while a request is in flight does.
    logout_during: Mutex<Option<(Arc<Store>, Request)>>,
}

/// One kind of Favorites request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    Usage,
    Page(FavoriteSyncSelector),
    Details,
}

impl Server {
    fn observe(&self, request: Request) {
        if let Some((store, during)) = &*self.logout_during.lock().unwrap() {
            if *during == request {
                store
                    .put_runtime("one", "logout-epoch", b"newer-epoch")
                    .unwrap();
            }
        }
    }
}

fn page(next_key: &[u8], more: bool) -> FavoriteSyncPage {
    FavoriteSyncPage {
        items: vec![],
        tags: vec![],
        skipped: vec![],
        next_key: next_key.to_vec(),
        more,
        raw: vec![],
    }
}

fn change(id: u32, flag: u32, time: u32) -> FavoriteItemChange {
    FavoriteItemChange {
        id,
        kind: 1,
        flag,
        update_time: time,
        update_seq: time,
    }
}

fn favitem(id: u32, tags: &[u32]) -> String {
    let tags: String = tags.iter().map(|t| format!("<tagid>{t}</tagid>")).collect();
    format!(
        "<favitem type=\"1\"><desc>text {id}</desc><source sourcetype=\"1\">\
         <fromusr>wxid_synthetic</fromusr><createtime>1700000000</createtime>\
         <sourceid>src{id}</sourceid></source><tagidlist>{tags}</tagidlist></favitem>"
    )
}

impl crate::upstream::Upstream for Server {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn favorites_info(&self, _: &mut AccountState) -> Result<FavoritesInfo> {
        self.observe(Request::Usage);
        if let Some(code) = self.reject_usage {
            return Err(ServiceRejected::new(Service::Favorites, code).into());
        }
        Ok(FavoritesInfo {
            used_bytes: 1024,
            total_bytes: 4096,
            new_note_upload: true,
            raw: vec![],
        })
    }
    fn favorites_sync_page(
        &self,
        _: &mut AccountState,
        selector: FavoriteSyncSelector,
        key: &[u8],
        scene: FavoriteSyncScene,
    ) -> Result<FavoriteSyncPage> {
        self.observe(Request::Page(selector));
        self.requests
            .lock()
            .unwrap()
            .push((selector, key.to_vec(), scene));
        let mut pages = self.pages.lock().unwrap();
        match pages.iter().position(|(stream, _)| *stream == selector) {
            Some(index) => Ok(pages.remove(index).unwrap().1),
            None => Ok(page(b"unused", false)),
        }
    }
    fn favorites_batch_get(&self, _: &mut AccountState, ids: &[u32]) -> Result<FavoriteBatch> {
        self.observe(Request::Details);
        let read = {
            let mut batches = self.batches.lock().unwrap();
            batches.push(ids.to_vec());
            batches.len()
        };
        if let Some(code) = *self.reject_details.lock().unwrap() {
            return Err(ServiceRejected::new(Service::Favorites, code).into());
        }
        // Item 3 comes back with a per-item status and stays pending. Each
        // read gives different content.
        let objects = ids
            .iter()
            .map(|id| {
                let fails = *id == 3 || *id <= self.fail_up_to;
                (id, fails)
            })
            .map(|(id, fails)| FavoriteObject {
                id: *id,
                status: if fails { -1 } else { 0 },
                xml: if fails {
                    String::new()
                } else {
                    let tags = self.item_tags.get(id).map_or(&[7][..], Vec::as_slice);
                    favitem(*id, tags).replace("<favitem", &format!("<favitem read=\"{read}\""))
                },
                flag: 0,
                update_time: 20,
                update_seq: 20,
                edit_count: 1,
            })
            .collect();
        Ok(FavoriteBatch {
            objects,
            skipped: vec![],
            missing: vec![],
            raw: vec![],
        })
    }
}

fn fixture(server: Server) -> (tempfile::TempDir, Arc<Store>, Arc<Core>, Arc<Server>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    let server = Arc::new(server);
    let core = Core::with_upstream(store.clone(), None, server.clone()).unwrap();
    core.create_account("one").unwrap();
    let mut accepted = state();
    accepted.database_password = vec![7; 32];
    accepted.key_info = vec![8; 32];
    accepted.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(&[1; 16])),
        p::bytes(2, &p::buffer(&[2; 16])),
    ])
    .unwrap();
    core.test_managed_profile("one", &accepted).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temporary, store, core, server)
}

fn script(server: &Server) {
    let mut tags = page(b"tag-1", false);
    tags.tags.push(FavoriteTagChange {
        id: 7,
        name: "work".into(),
        deleted: false,
        seq: 1,
    });
    let mut first = page(b"item-1", true);
    first.items = vec![change(1, 0, 10), change(2, 0, 11)];
    first.skipped.push(FavoriteSkippedCommand {
        id: 201,
        payload: b"kept".to_vec(),
        reason: FavoriteSkipReason::UnsupportedCommand,
    });
    let mut second = page(b"item-2", true);
    second.items = vec![change(3, 0, 12), change(2, 1, 13)];
    let mut pages = server.pages.lock().unwrap();
    pages.push_back((FavoriteSyncSelector::Tags, tags));
    pages.push_back((FavoriteSyncSelector::Items, first));
    pages.push_back((FavoriteSyncSelector::Items, second));
    // An empty page ends the item stream; its key is not stored.
    pages.push_back((FavoriteSyncSelector::Items, page(b"item-empty", true)));
}

const LOGIN: FavoriteSyncScene = FavoriteSyncScene::Login;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_stores_tags_items_and_details_and_keeps_skipped_commands() {
    let server = Server::default();
    script(&server);
    let (_temporary, store, core, server) = fixture(server);
    let fence = core.session_fence("one").unwrap();
    let report = core.sync_favorites("one", fence, LOGIN).await.unwrap();
    assert_eq!(
        (report.tags_saved, report.items_added, report.items_deleted),
        (1, 3, 1)
    );
    assert_eq!((report.skipped_commands, report.details_applied), (1, 1));
    assert_eq!((report.details_pending, report.details_error), (1, None));
    assert_eq!((report.pages_stored, report.usage_error), (3, None));
    assert!(!report.page_limit_reached && !report.detail_limit_reached);
    assert!(!report.wants_another_run());
    // Tags first, then items from each stored key; every request uses the
    // run's scene.
    let requests = server.requests.lock().unwrap().clone();
    let keys: Vec<_> = requests
        .iter()
        .map(|(stream, key, scene)| {
            assert_eq!(*scene, FavoriteSyncScene::Login);
            (*stream, key.clone())
        })
        .collect();
    assert_eq!(
        keys,
        [
            (FavoriteSyncSelector::Tags, vec![]),
            (FavoriteSyncSelector::Items, vec![]),
            (FavoriteSyncSelector::Items, b"item-1".to_vec()),
            (FavoriteSyncSelector::Items, b"item-2".to_vec()),
        ]
    );
    // Item 2 was deleted before its details were read; item 3 failed once and
    // is not asked for again in the same run.
    assert_eq!(*server.batches.lock().unwrap(), [vec![1, 3]]);
    let reader = core.profile_reader("one").unwrap();
    assert_eq!(
        reader
            .favorite_sync_key(wechat_profile::FavoriteSyncKey::Items)
            .unwrap()
            .unwrap(),
        b"item-2"
    );
    assert_eq!(
        store
            .runtime_prefix("one", SKIPPED_PREFIX, 10)
            .unwrap()
            .len(),
        1
    );
    let list = core
        .favorites("one", &FavoriteFilter::default())
        .await
        .unwrap();
    let shown: Vec<_> = list
        .items
        .iter()
        .map(|item| (item.id, item.status, item.description.clone()))
        .collect();
    assert_eq!(
        shown,
        [
            (1, FavoriteStatus::Complete, Some("text 1".into())),
            (3, FavoriteStatus::Pending, None),
        ]
    );
    assert_eq!(
        list.usage,
        Some(FavoriteUsage {
            used_bytes: 1024,
            total_bytes: 4096
        })
    );
    let one = core.favorite("one", 1).await.unwrap();
    assert_eq!(
        one.summary.tags,
        [FavoriteTagRef {
            id: 7,
            name: Some("work".into())
        }]
    );
    assert_eq!(one.summary.source.from.as_deref(), Some("wxid_synthetic"));
    assert_eq!(one.summary.created_at, Some(1_700_000_000));
    assert!(codes::FAVORITE_NOT_FOUND.is(&core.favorite("one", 2).await.unwrap_err()));
    assert_eq!(
        core.favorite_tags("one").await.unwrap().tags,
        [FavoriteTag {
            id: 7,
            name: "work".into(),
            item_count: 1
        }]
    );
    assert!(codes::INVALID_FAVORITE_TYPE.is(&core
        .favorites(
            "one",
            &FavoriteFilter {
                favorite_type: Some(FavoriteType::Other),
                ..Default::default()
            }
        )
        .await
        .unwrap_err()));
    // A notice runs the tag stream and then the item stream. A changed item
    // is read again and replaces its details; this managed profile has no
    // search index to reset.
    let before = server.requests.lock().unwrap().len();
    server
        .pages
        .lock()
        .unwrap()
        .push_back((FavoriteSyncSelector::Items, {
            let mut changed = page(b"item-3", false);
            changed.items = vec![change(1, 0, 30)];
            changed
        }));
    let fence = core.session_fence("one").unwrap();
    let report = core
        .sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(report.items_updated, 1);
    assert_eq!(report.search_reindex, Some("no_index"));
    let streams: Vec<_> = server.requests.lock().unwrap()[before..]
        .iter()
        .map(|(stream, _, scene)| (*stream, *scene))
        .collect();
    assert_eq!(
        streams,
        [
            (FavoriteSyncSelector::Tags, FavoriteSyncScene::Notified),
            (FavoriteSyncSelector::Items, FavoriteSyncScene::Notified),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_detail_read_keeps_pages_and_leaves_items_pending() {
    for (code, reported) in [
        (-1, "favorite_details_failed"),
        (
            BATCH_GET_SECURITY_CHECK,
            "favorites_security_check_required",
        ),
    ] {
        let server = Server {
            reject_details: Mutex::new(Some(code)),
            ..Server::default()
        };
        script(&server);
        let (_temporary, _store, core, server) = fixture(server);
        let fence = core.session_fence("one").unwrap();
        let report = core.sync_favorites("one", fence, LOGIN).await.unwrap();
        assert_eq!(report.items_added, 3);
        assert_eq!(report.details_error, Some(reported));
        assert_eq!(report.details_pending, 2);
        // The failed read is not repeated within the run.
        assert_eq!(server.batches.lock().unwrap().len(), 1);
    }
}

fn sync_key(core: &Core, key: wechat_profile::FavoriteSyncKey) -> Option<Vec<u8>> {
    core.profile_reader("one")
        .unwrap()
        .favorite_sync_key(key)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_logout_during_a_usage_or_page_read_stores_nothing_it_read() {
    use wechat_profile::FavoriteSyncKey::{Items, Tags};
    for during in [Request::Usage, Request::Page(FavoriteSyncSelector::Items)] {
        let server = Server::default();
        script(&server);
        let (_temporary, store, core, server) = fixture(server);
        *server.logout_during.lock().unwrap() = Some((store.clone(), during));
        let fence = core.session_fence("one").unwrap();
        let error = core
            .sync_favorites("one", fence, LOGIN)
            .await
            .err()
            .unwrap();
        assert!(codes::PUSH_SESSION_SUPERSEDED.is_in(&error));
        // The first item page is neither stored nor has its cursor or its
        // skipped command kept; nothing is asked for after it.
        assert_eq!(sync_key(&core, Items), None);
        assert!(store
            .runtime_prefix("one", SKIPPED_PREFIX, 10)
            .unwrap()
            .is_empty());
        assert!(core
            .stored_favorites("one", &FavoriteFilter::default())
            .unwrap()
            .items
            .is_empty());
        assert!(server.batches.lock().unwrap().is_empty());
        let requests = server.requests.lock().unwrap().len();
        if during == Request::Usage {
            assert_eq!((core.favorites_usage("one"), requests), (None, 0));
            assert_eq!(sync_key(&core, Tags), None);
        } else {
            assert!(core.favorites_usage("one").is_some());
            assert_eq!(requests, 2);
            assert_eq!(sync_key(&core, Tags).as_deref(), Some(&b"tag-1"[..]));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_logout_during_a_detail_read_stores_no_details() {
    let server = Server::default();
    script(&server);
    let (_temporary, store, core, server) = fixture(server);
    *server.logout_during.lock().unwrap() = Some((store.clone(), Request::Details));
    let fence = core.session_fence("one").unwrap();
    let error = core
        .sync_favorites("one", fence, LOGIN)
        .await
        .err()
        .unwrap();
    assert!(codes::PUSH_SESSION_SUPERSEDED.is_in(&error));
    assert_eq!(*server.batches.lock().unwrap(), [vec![1, 3]]);
    // The pages read before stay; the details read during the logout do not.
    assert_eq!(
        sync_key(&core, wechat_profile::FavoriteSyncKey::Items).as_deref(),
        Some(&b"item-2"[..])
    );
    let pending: BTreeSet<_> = core
        .profile_reader("one")
        .unwrap()
        .favorite_pending_ids(0, MAX_PENDING_SCAN)
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(pending, BTreeSet::from([1, 3]));
    let shown: BTreeMap<_, _> = core
        .stored_favorites("one", &FavoriteFilter::default())
        .unwrap()
        .items
        .iter()
        .map(|item| (item.id, item.status))
        .collect();
    assert_eq!(
        shown,
        BTreeMap::from([(1, FavoriteStatus::Pending), (3, FavoriteStatus::Pending)])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_profile_without_favorites_gets_the_database_and_its_key() {
    let (_temporary, _store, core, _server) = fixture(Server::default());
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let path = location
        .root()
        .join("db_storage")
        .join(wechat_profile::FAVORITE_DATABASE);
    let old = keys.databases[wechat_profile::FAVORITE_DATABASE].salt;
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, LOGIN).await.unwrap();
    assert!(path.exists());
    let (_, keys) = core.profile_location_keys("one").unwrap();
    assert_ne!(keys.databases[wechat_profile::FAVORITE_DATABASE].salt, old);
    assert!(core
        .favorites("one", &FavoriteFilter::default())
        .await
        .unwrap()
        .items
        .is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_naming_an_unknown_tag_is_read_again_after_the_tags() {
    let server = Server {
        item_tags: BTreeMap::from([(1, vec![7, 9])]),
        ..Server::default()
    };
    script(&server);
    // The second tag page only arrives when the tag stream runs again.
    server
        .pages
        .lock()
        .unwrap()
        .push_back((FavoriteSyncSelector::Tags, {
            let mut later = page(b"tag-2", false);
            later.tags.push(FavoriteTagChange {
                id: 9,
                name: "home".into(),
                deleted: false,
                seq: 2,
            });
            later
        }));
    let (_temporary, _store, core, server) = fixture(server);
    let fence = core.session_fence("one").unwrap();
    let report = core.sync_favorites("one", fence, LOGIN).await.unwrap();
    // Item 1 is stored but stays pending until tag 9 is stored, then its
    // details are read once more in the same run; item 3 is not asked again.
    assert_eq!(*server.batches.lock().unwrap(), [vec![1, 3], vec![1]]);
    assert_eq!((report.tags_saved, report.details_applied), (2, 1));
    assert_eq!(report.details_pending, 1);
    let one = core.favorite("one", 1).await.unwrap();
    assert_eq!(
        one.summary
            .tags
            .iter()
            .map(|tag| (tag.id, tag.name.clone()))
            .collect::<Vec<_>>(),
        [(7, Some("work".into())), (9, Some("home".into()))]
    );
    assert_eq!(one.summary.status, FavoriteStatus::Complete);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_pending_item_gets_one_read_per_run() {
    // More pending items than one scan of the profile returns, and the first
    // 1,000 never complete.
    let server = Server {
        fail_up_to: 1_000,
        ..Server::default()
    };
    let mut tags = page(b"tag-1", false);
    tags.tags.push(FavoriteTagChange {
        id: 7,
        name: "work".into(),
        deleted: false,
        seq: 1,
    });
    let mut items = page(b"item-1", false);
    items.items = (1..=1_100).map(|id| change(id, 0, 10)).collect();
    server.pages.lock().unwrap().extend([
        (FavoriteSyncSelector::Tags, tags),
        (FavoriteSyncSelector::Items, items),
    ]);
    let (_temporary, _store, core, server) = fixture(server);
    let fence = core.session_fence("one").unwrap();
    let report = core.sync_favorites("one", fence, LOGIN).await.unwrap();
    let batches = server.batches.lock().unwrap().clone();
    assert_eq!(batches.len(), 22);
    let asked: BTreeSet<u32> = batches.iter().flatten().copied().collect();
    assert_eq!((asked.len(), asked.last()), (1_100, Some(&1_100)));
    assert_eq!(report.details_applied, 100);
}

/// #1137: a Favorites read copied the whole profile without the account lock,
/// so a write by the daemon during the copy failed it with
/// `profile_unavailable`. Reads now go through a read view, which reads a
/// pinned snapshot of a profile this daemon owns: no copy at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_of_an_owned_profile_copy_nothing() {
    let server = Server::default();
    script(&server);
    let (_temporary, _store, core, _server) = fixture(server);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, LOGIN).await.unwrap();
    assert!(core.owns_profile("one").unwrap());
    let copies = || {
        core.profile_snapshot_opens
            .load(std::sync::atomic::Ordering::Relaxed)
    };
    let before = copies();
    let list = core
        .favorites("one", &FavoriteFilter::default())
        .await
        .unwrap();
    assert!(!list.items.is_empty());
    core.favorite("one", 1).await.unwrap();
    core.favorite_tags("one").await.unwrap();
    assert_eq!(copies(), before);
}

#[test]
fn a_detail_pass_asks_for_each_item_once_and_moves_past_every_row() {
    let row = |local_id, id| wechat_profile::FavoritePending { local_id, id };
    let mut cursor = DetailCursor::default();
    let mut ids = vec![];
    // Item 5 has a sign-extended row and an unsigned row.
    assert!(!cursor.take(vec![row(1, 5), row(2, 6), row(9, 5)], &mut ids));
    assert_eq!((ids, cursor.after), (vec![5, 6], 9));
    let mut ids = vec![];
    assert!(!cursor.take(vec![row(10, 6), row(11, 7)], &mut ids));
    assert_eq!(ids, [7]);
    // A full batch stops at its last row.
    let rows: Vec<_> = (100..200).map(|id| row(i64::from(id), id)).collect();
    let mut ids = vec![];
    assert!(cursor.take(rows, &mut ids));
    assert_eq!((ids.len(), cursor.after), (BATCH_GET_LIMIT, 149));
    // A pass limited to some items skips the others.
    let mut only = DetailCursor {
        only: Some(BTreeSet::from([6])),
        ..DetailCursor::default()
    };
    let mut ids = vec![];
    assert!(!only.take(vec![row(1, 5), row(2, 6)], &mut ids));
    assert_eq!((ids, only.after), (vec![6], 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_security_check_opened_runs_read_no_details_until_another_run_does() {
    let server = Server {
        reject_details: Mutex::new(Some(BATCH_GET_SECURITY_CHECK)),
        ..Server::default()
    };
    script(&server);
    let (_temporary, _store, core, server) = fixture(server);
    let run = |scene| {
        let core = core.clone();
        async move {
            let fence = core.session_fence("one").unwrap();
            core.sync_favorites("one", fence, scene).await.unwrap()
        }
    };
    let reads = || server.batches.lock().unwrap().len();
    let check = Some("favorites_security_check_required");
    assert_eq!(run(LOGIN).await.details_error, check);
    assert_eq!(reads(), 1);
    // An opened run stops before reading, as the official client does.
    assert_eq!(run(FavoriteSyncScene::Opened).await.details_error, check);
    assert_eq!(reads(), 1);
    // A notified run tries again; once a read succeeds, opened runs read too.
    *server.reject_details.lock().unwrap() = None;
    let report = run(FavoriteSyncScene::Notified).await;
    assert_eq!((report.details_error, reads()), (None, 2));
    run(FavoriteSyncScene::Opened).await;
    assert_eq!(reads(), 3);
    // Logging out forgets it.
    *server.reject_details.lock().unwrap() = Some(BATCH_GET_SECURITY_CHECK);
    run(LOGIN).await;
    core.forget_favorites("one");
    run(FavoriteSyncScene::Opened).await;
    assert_eq!(reads(), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_usage_read_is_reported_and_the_run_goes_on() {
    let server = Server {
        reject_usage: Some(-1),
        ..Server::default()
    };
    script(&server);
    let (_temporary, _store, core, _server) = fixture(server);
    let fence = core.session_fence("one").unwrap();
    let report = core.sync_favorites("one", fence, LOGIN).await.unwrap();
    assert_eq!(report.usage_error, Some("favorites_usage_failed"));
    assert_eq!((report.items_added, report.details_applied), (3, 1));
    let list = core
        .favorites("one", &FavoriteFilter::default())
        .await
        .unwrap();
    assert_eq!((list.items.len(), list.usage), (2, None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_stopped_at_the_page_cap_after_progress_asks_for_another() {
    let server = Server::default();
    {
        let mut pages = server.pages.lock().unwrap();
        for index in 0..=MAX_PAGES as u32 {
            let mut tags = page(format!("tag-{index}").as_bytes(), true);
            tags.tags.push(FavoriteTagChange {
                id: index + 1,
                name: format!("tag {index}"),
                deleted: false,
                seq: index,
            });
            pages.push_back((FavoriteSyncSelector::Tags, tags));
        }
    }
    let (_temporary, _store, core, _server) = fixture(server);
    let fence = core.session_fence("one").unwrap();
    let report = core.sync_favorites("one", fence, LOGIN).await.unwrap();
    assert!(report.page_limit_reached);
    assert_eq!(report.pages_stored, MAX_PAGES);
    assert!(report.wants_another_run());
}

#[test]
fn only_a_capped_run_that_made_progress_asks_for_another() {
    let report = |pages_limit, details_limit, pages_stored, details_applied| FavoritesReport {
        page_limit_reached: pages_limit,
        detail_limit_reached: details_limit,
        pages_stored,
        details_applied,
        ..FavoritesReport::default()
    };
    assert!(report(false, true, 0, 1).wants_another_run());
    assert!(report(true, false, 2, 0).wants_another_run());
    assert!(!report(false, true, 0, 0).wants_another_run());
    assert!(!report(false, false, 3, 3).wants_another_run());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_and_continued_runs_merge_into_one() {
    let (_temporary, _store, core, _server) = fixture(Server::default());
    let set = |queued| {
        let mut memory = core.favorite_runs.lock().unwrap();
        let entry = memory.accounts.entry("one".into()).or_default();
        entry.running = true;
        entry.queued = queued;
    };
    let running = || core.favorite_runs.lock().unwrap().accounts["one"].running;
    set(None);
    let notified = Some(FavoriteSyncScene::Notified);
    assert_eq!(core.next_favorites_run("one", notified), notified);
    assert!(running());
    // An opened request does not demote a continued notified run.
    set(Some(FavoriteSyncScene::Opened));
    assert_eq!(core.next_favorites_run("one", notified), notified);
    set(Some(FavoriteSyncScene::Login));
    assert_eq!(
        core.next_favorites_run("one", Some(FavoriteSyncScene::Opened)),
        Some(FavoriteSyncScene::Login)
    );
    set(None);
    assert_eq!(core.next_favorites_run("one", None), None);
    assert!(!running());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_task_that_panics_or_is_cancelled_frees_the_account() {
    let (_temporary, _store, core, _server) = fixture(Server::default());
    let busy = || {
        let mut memory = core.favorite_runs.lock().unwrap();
        let entry = memory.accounts.entry("one".into()).or_default();
        entry.running = true;
        entry.queued = Some(FavoriteSyncScene::Opened);
    };
    let free = || {
        let memory = core.favorite_runs.lock().unwrap();
        let entry = &memory.accounts["one"];
        !entry.running && entry.queued.is_none()
    };
    busy();
    let guard = core.favorites_run_guard("one");
    let task = tokio::spawn(async move {
        let _guard = guard;
        panic!("synthetic failure in a Favorites run");
    });
    assert!(task.await.unwrap_err().is_panic());
    assert!(free());
    busy();
    let guard = core.favorites_run_guard("one");
    let task = tokio::spawn(async move {
        let _guard = guard;
        std::future::pending::<()>().await;
    });
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(free());
}

#[tokio::test]
async fn only_a_valid_first_page_read_starts_a_run() {
    let server = Server::default();
    script(&server);
    let (_temporary, _store, core, _server) = fixture(server);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, LOGIN).await.unwrap();
    let first = core
        .stored_favorites(
            "one",
            &FavoriteFilter {
                limit: Some(1),
                ..FavoriteFilter::default()
            },
        )
        .unwrap();
    core.push_health
        .lock()
        .unwrap()
        .insert("one".into(), Arc::new(AtomicBool::new(true)));
    // This runtime has one thread, so a started run waits until the test
    // yields and its state can be read first.
    let started = || {
        core.favorite_runs
            .lock()
            .unwrap()
            .accounts
            .get("one")
            .is_some_and(|entry| entry.running)
    };
    let refused = FavoriteFilter {
        favorite_type: Some(FavoriteType::Other),
        ..FavoriteFilter::default()
    };
    assert!(core.favorites("one", &refused).await.is_err());
    assert!(!started());
    let later = FavoriteFilter {
        limit: Some(1),
        cursor: first.next_cursor,
        ..FavoriteFilter::default()
    };
    assert_eq!(core.favorites("one", &later).await.unwrap().items.len(), 1);
    assert!(!started());
    core.favorites("one", &FavoriteFilter::default())
        .await
        .unwrap();
    assert!(started());
}

fn stored(item_type: i32, content: &str) -> wechat_profile::FavoriteItem {
    wechat_profile::FavoriteItem {
        local_id: 1,
        id: 9,
        item_type,
        flag: 0,
        update_time: 50,
        update_seq: 1,
        version: 0,
        content: content.into(),
        source_id: String::new(),
        from_user: String::new(),
        real_chat_name: String::new(),
        sync_status: Some(wechat_profile::FavoriteSyncStatus::Complete),
        upload_status: Some(wechat_profile::FavoriteUploadStatus::Uploaded),
        tag_ids: vec![4],
    }
}

/// Synthetic documents in the shape of official link, location, file and
/// chat history favorites.
#[test]
fn the_view_reads_the_fields_of_each_type() {
    let tags = BTreeMap::new();
    let link = view::favorite(
        &stored(
            5,
            "<favitem type=\"5\"><source sourcetype=\"1\"><link>https://example.com/a?from=1</link>\
             </source><weburlitem><pagetitle>Page</pagetitle><pagedesc>About it</pagedesc>\
             <clean_url>https://example.com/a</clean_url></weburlitem></favitem>",
        ),
        &tags,
    );
    assert_eq!(link.summary.favorite_type, FavoriteType::Link);
    // The root has no title or description; the page's are shown.
    assert_eq!(
        (
            link.summary.title.as_deref(),
            link.summary.description.as_deref()
        ),
        (Some("Page"), Some("About it"))
    );
    assert_eq!(
        link.link,
        Some(FavoriteLink {
            url: Some("https://example.com/a".into()),
            title: Some("Page".into()),
            description: Some("About it".into()),
        })
    );
    assert_eq!(link.summary.tags, [FavoriteTagRef { id: 4, name: None }]);
    // Without `clean_url`, the address comes from `source/link`.
    let bare = view::favorite(
        &stored(
            5,
            "<favitem type=\"5\"><source><link>https://example.com/b</link></source>\
             <weburlitem><pagetitle>Other</pagetitle></weburlitem></favitem>",
        ),
        &tags,
    );
    assert_eq!(
        (bare.summary.title.as_deref(), bare.summary.description),
        (Some("Other"), None)
    );
    assert_eq!(
        bare.link.and_then(|link| link.url).as_deref(),
        Some("https://example.com/b")
    );
    let place = view::favorite(
        &stored(
            6,
            "<favitem type=\"6\"><locitem><label>Street 1</label><poiname>Cafe</poiname>\
             <lat>31.5</lat><lng>121.25</lng></locitem></favitem>",
        ),
        &tags,
    )
    .location
    .unwrap();
    assert_eq!(
        (
            place.poi_name.as_deref(),
            place.wechat_latitude,
            place.wechat_longitude
        ),
        (Some("Cafe"), Some(31.5), Some(121.25))
    );
    // The position is given in WGS-84, a few hundred metres from the saved numbers here.
    let moved = 121.25 - place.longitude.unwrap();
    assert!((0.003..0.006).contains(&moved), "{moved}");
    assert_ne!(place.latitude, Some(31.5));
    let file = view::favorite(
        &stored(
            8,
            "<favitem type=\"8\"><datalist count=\"1\"><dataitem datatype=\"8\" dataid=\"x\">\
             <datafmt>pdf</datafmt><datatitle>report.pdf</datatitle><fullsize>2048</fullsize>\
             </dataitem></datalist></favitem>",
        ),
        &tags,
    );
    let item = &file.data_items[0];
    assert_eq!(item.data_type, FavoriteDataType::File);
    assert_eq!(
        (item.title.as_deref(), item.format.as_deref(), item.size),
        (Some("report.pdf"), Some("pdf"), Some(2048))
    );
    assert!(file.chat_history.is_none());
    let record = view::favorite(
        &stored(
            14,
            "<favitem type=\"14\"><title>Chat</title><datalist count=\"2\">\
             <dataitem datatype=\"1\"><datasrcname>Ann</datasrcname>\
             <datasrctime>2026-12-07 10:00</datasrctime><datadesc>hi</datadesc>\
             <srcmsgcreatetime>1765101600</srcmsgcreatetime></dataitem>\
             <dataitem datatype=\"2\"><datasrcname>Bo</datasrcname></dataitem>\
             </datalist></favitem>",
        ),
        &tags,
    );
    let messages = record.chat_history.unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(
        (
            messages[0].sender_name.as_deref(),
            messages[0].description.as_deref(),
            messages[0].sent_at
        ),
        (Some("Ann"), Some("hi"), Some(1_765_101_600))
    );
    assert_eq!(messages[1].data_type, FavoriteDataType::Image);
    assert!(record.data_items.is_empty());
    // The star is in the copy WeChat sends, in the shape a lab run read.
    let starred = |field: &str| {
        let xml = format!("<favitem type=\"1\"><desc>startype 1</desc>{field}</favitem>");
        view::favorite(&stored(1, &xml), &tags).summary.starred
    };
    assert_eq!(
        starred("<startype>1</startype><starbizkey></starbizkey>"),
        Some(true)
    );
    assert_eq!(
        starred("<startype>0</startype><starbizkey></starbizkey>"),
        Some(false)
    );
    assert_eq!(starred(""), None);
    // Unknown types keep their number; unreadable XML gives no fields.
    let other = view::favorite(&stored(77, "<favitem><desc>"), &tags);
    assert_eq!(
        (other.summary.favorite_type, other.summary.type_code),
        (FavoriteType::Other, 77)
    );
    assert_eq!(other.summary.description, None);
}

fn seed_starred_favorites(core: &Core) {
    core.ensure_profile_database(
        "one",
        INTENT,
        wechat_profile::FAVORITE_DATABASE,
        wechat_profile::apply_initialize_favorites,
    )
    .unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", INTENT).unwrap();
    wechat_profile::apply_favorite_tag_page(
        &location,
        &keys,
        &[wechat_profile::FavoriteTagChange {
            id: 7,
            name: "work".into(),
            deleted: false,
            seq: 1,
        }],
        b"tag-1",
        &options,
    )
    .unwrap();
    let item = |id: u32, item_type: i32, update_time: u32, update_seq: u32| {
        wechat_profile::FavoriteItemChange {
            id,
            item_type,
            flag: 0,
            update_time,
            update_seq,
        }
    };
    // Seed 6 items: 3 starred (ids 10, 12, 14), 1 unstarred (11), 1 unknown (13), 1 pending (15).
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[
            item(10, 1, 100, 1),
            item(11, 1, 101, 2),
            item(12, 1, 102, 3),
            item(13, 1, 103, 4),
            item(14, 5, 104, 5),
            item(15, 1, 105, 6),
        ],
        b"item-1",
        &options,
    )
    .unwrap();
    let detail = |id: u32, item_type: i32, time: u32, startype: Option<u8>, tag: Option<u32>| {
        let star_xml = match startype {
            Some(v) => format!("<startype>{v}</startype><starbizkey></starbizkey>"),
            None => String::new(),
        };
        let tag_xml = tag
            .map(|t| format!("<tagid>{t}</tagid>"))
            .unwrap_or_default();
        wechat_profile::FavoriteDetail {
            id,
            flag: 0,
            update_time: time,
            update_seq: time,
            edit_count: 1,
            xml: format!(
                "<favitem type=\"{item_type}\"><desc>item {id}</desc><source sourcetype=\"1\">\
                 <fromusr>wxid_synthetic</fromusr><createtime>1700000000</createtime>\
                 <sourceid>s{id}</sourceid></source><tagidlist>{tag_xml}</tagidlist>\
                 {star_xml}</favitem>"
            ),
        }
    };
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[
            detail(10, 1, 100, Some(1), Some(7)),
            detail(11, 1, 101, Some(0), Some(7)),
            detail(12, 1, 102, Some(1), None),
            detail(13, 1, 103, None, Some(7)),
            detail(14, 5, 104, Some(1), Some(7)),
        ],
        &options,
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stored_favorites_filters_by_starred_with_cursor_pagination() {
    let (_temporary, _store, core, _server) = fixture(Server::default());
    seed_starred_favorites(&core);

    // starred=true pages newest-first (14, 12, then 10) and excludes unstarred (11), unknown (13), and pending (15).
    let page1 = core
        .stored_favorites(
            "one",
            &FavoriteFilter {
                starred: Some(true),
                limit: Some(2),
                ..FavoriteFilter::default()
            },
        )
        .unwrap();
    let ids1: Vec<u32> = page1.items.iter().map(|i| i.id).collect();
    assert_eq!(ids1, [14, 12]);
    assert!(page1.items.iter().all(|i| i.starred == Some(true)));
    let cursor = page1.next_cursor.expect("page 1 cursor");

    let page2 = core
        .stored_favorites(
            "one",
            &FavoriteFilter {
                starred: Some(true),
                limit: Some(2),
                cursor: Some(cursor.clone()),
                ..FavoriteFilter::default()
            },
        )
        .unwrap();
    let ids2: Vec<u32> = page2.items.iter().map(|i| i.id).collect();
    assert_eq!(ids2, [10]);
    assert_eq!(page2.next_cursor, None);

    // Reusing a starred=true cursor with starred=false or unfiltered list is rejected,
    // and an unfiltered cursor is rejected by starred=true.
    for starred in [Some(false), None] {
        let wrong = core.stored_favorites(
            "one",
            &FavoriteFilter {
                starred,
                cursor: Some(cursor.clone()),
                ..FavoriteFilter::default()
            },
        );
        assert!(
            wrong.is_err(),
            "starred={starred:?} must reject starred=true cursor"
        );
    }
    let unfiltered_page = core
        .stored_favorites(
            "one",
            &FavoriteFilter {
                limit: Some(2),
                ..FavoriteFilter::default()
            },
        )
        .unwrap();
    let unfiltered_cursor = unfiltered_page.next_cursor.expect("unfiltered cursor");
    let cross_wrong = core.stored_favorites(
        "one",
        &FavoriteFilter {
            starred: Some(true),
            cursor: Some(unfiltered_cursor),
            ..FavoriteFilter::default()
        },
    );
    assert!(
        cross_wrong.is_err(),
        "starred=true must reject unfiltered cursor"
    );

    // starred=false returns only explicitly unstarred item 11 (excludes unknown 13 and pending 15).
    let unstarred = core
        .stored_favorites(
            "one",
            &FavoriteFilter {
                starred: Some(false),
                ..FavoriteFilter::default()
            },
        )
        .unwrap();
    let unstarred_ids: Vec<u32> = unstarred.items.iter().map(|i| i.id).collect();
    assert_eq!(unstarred_ids, [11]);

    // Combining starred=true with tag=7 and type=text narrows to item 10.
    let combined = core
        .stored_favorites(
            "one",
            &FavoriteFilter {
                favorite_type: Some(FavoriteType::Text),
                tag: Some(7),
                starred: Some(true),
                ..FavoriteFilter::default()
            },
        )
        .unwrap();
    let combined_ids: Vec<u32> = combined.items.iter().map(|i| i.id).collect();
    assert_eq!(combined_ids, [10]);
}
