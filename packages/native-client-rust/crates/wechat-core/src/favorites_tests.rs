//! Favorites sync end to end against a scripted server, and the API view of
//! stored favorites. All data is synthetic.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::state;
use std::collections::VecDeque;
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
    reject_details: Option<i32>,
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
        self.batches.lock().unwrap().push(ids.to_vec());
        if let Some(code) = self.reject_details {
            return Err(ServiceRejected::new(Service::Favorites, code).into());
        }
        // Item 3 comes back with a per-item status and stays pending.
        let objects = ids
            .iter()
            .map(|id| FavoriteObject {
                id: *id,
                status: if *id == 3 { -1 } else { 0 },
                xml: if *id == 3 {
                    String::new()
                } else {
                    favitem(*id, &[7])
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

const LOGIN: FavoritesRun = FavoritesRun {
    scene: FavoriteSyncScene::Login,
    tags: true,
};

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
    assert!(!report.page_limit_reached);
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
    let list = core.favorites("one", &FavoriteFilter::default()).unwrap();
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
    let one = core.favorite("one", 1).unwrap();
    assert_eq!(
        one.summary.tags,
        [FavoriteTagRef {
            id: 7,
            name: Some("work".into())
        }]
    );
    assert_eq!(one.summary.source.from.as_deref(), Some("wxid_synthetic"));
    assert_eq!(one.summary.created_at, Some(1_700_000_000));
    assert!(codes::FAVORITE_NOT_FOUND.is(&core.favorite("one", 2).unwrap_err()));
    assert_eq!(
        core.favorite_tags("one").unwrap().tags,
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
        .unwrap_err()));
    // A changed item is read again and replaces its details; this managed
    // profile has no search index to reset.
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
        .sync_favorites(
            "one",
            fence,
            FavoritesRun {
                scene: FavoriteSyncScene::Notified,
                tags: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(report.items_updated, 1);
    assert_eq!(report.search_reindex, Some("no_index"));
    assert_eq!(
        server.requests.lock().unwrap().last().unwrap().0,
        FavoriteSyncSelector::Items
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
            reject_details: Some(code),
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
        .unwrap()
        .items
        .is_empty());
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
            "<favitem type=\"5\"><title>Page</title><weburlitem><title>Page</title>\
             <desc>About it</desc><link>https://example.com/a</link></weburlitem></favitem>",
        ),
        &tags,
    );
    assert_eq!(link.summary.favorite_type, FavoriteType::Link);
    assert_eq!(
        link.link.unwrap().url.as_deref(),
        Some("https://example.com/a")
    );
    assert_eq!(link.summary.tags, [FavoriteTagRef { id: 4, name: None }]);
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
        (place.poi_name.as_deref(), place.latitude, place.longitude),
        (Some("Cafe"), Some(31.5), Some(121.25))
    );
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
    // Unknown types keep their number; unreadable XML gives no fields.
    let other = view::favorite(&stored(77, "<favitem><desc>"), &tags);
    assert_eq!(
        (other.summary.favorite_type, other.summary.type_code),
        (FavoriteType::Other, 77)
    );
    assert_eq!(other.summary.description, None);
}
