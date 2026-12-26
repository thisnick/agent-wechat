//! Tests for strictly local-only Favorites text search: field matching,
//! Chinese/full-width/pinyin resolution, XML tag/CDN exclusion, zero WeChat
//! sync guarantee, deterministic row-bounded scanning, cursor isolation, and
//! partial-sync honesty metadata.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::state;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use wechat_protocol::{
    favorites::{
        FavoriteBatch, FavoriteSyncPage, FavoriteSyncScene, FavoriteSyncSelector, FavoritesInfo,
    },
    protobuf as p,
};

#[derive(Default)]
struct CountingFavoritesUpstream {
    calls: AtomicUsize,
}

impl crate::upstream::Upstream for CountingFavoritesUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn favorites_info(&self, _: &mut AccountState) -> Result<FavoritesInfo> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(FavoritesInfo {
            used_bytes: 1,
            total_bytes: 2,
            new_note_upload: true,
            raw: vec![],
        })
    }
    fn favorites_sync_page(
        &self,
        _: &mut AccountState,
        _: FavoriteSyncSelector,
        _: &[u8],
        _: FavoriteSyncScene,
    ) -> Result<FavoriteSyncPage> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(FavoriteSyncPage {
            items: vec![],
            tags: vec![],
            skipped: vec![],
            next_key: b"k".to_vec(),
            more: false,
            raw: vec![],
        })
    }
    fn favorites_batch_get(&self, _: &mut AccountState, _: &[u32]) -> Result<FavoriteBatch> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(FavoriteBatch {
            objects: vec![],
            skipped: vec![],
            missing: vec![],
            raw: vec![],
        })
    }
}

struct FavFixture {
    _temp: tempfile::TempDir,
    core: Arc<Core>,
    upstream: Arc<CountingFavoritesUpstream>,
    location: wechat_profile::ProfileLocation,
    keys: wechat_profile::KeyFile,
    password: [u8; 32],
}

impl FavFixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        let upstream = Arc::new(CountingFavoritesUpstream::default());
        let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
        core.create_account("one").unwrap();
        let password = [7u8; 32];
        let mut accepted = state();
        accepted.database_password = password.to_vec();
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
        let (location, keys) = core.profile_location_keys("one").unwrap();
        Self {
            _temp: temp,
            core,
            upstream,
            location,
            keys,
            password,
        }
    }

    fn write_options(&self) -> wechat_profile::WriteOptions {
        self.core.write_options("one", "fav-search-test").unwrap()
    }

    fn seed_contacts(&self) {
        let db =
            rusqlite::Connection::open(self.location.root().join("db_storage/contact/contact.db"))
                .unwrap();
        assert_eq!(
            unsafe { rusqlite::ffi::sqlite3_key(db.handle(), self.password.as_ptr().cast(), 32) },
            0
        );
        db.execute_batch(
            "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
        )
        .unwrap();
        db.execute(
            "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,alias,\
             quan_pin,pin_yin_initial,remark,remark_quan_pin,remark_pin_yin_initial) \
             VALUES(1,'wxid_haogang',1,1,0,'昊罡','hg_alias','haogang','HG',\
                    '张伟','zhangwei','ZW'),\
                   (2,'wxid_fallback',1,1,0,'陈明',NULL,NULL,NULL,NULL,NULL,NULL),\
                   (3,'group_proj@chatroom',2,2,0,'项目组',NULL,'xiangmuzu','XMZ',NULL,NULL,NULL)",
            [],
        )
        .unwrap();
    }

    fn seed_tags(&self, tags: &[(u32, &str)]) {
        let changes: Vec<_> = tags
            .iter()
            .enumerate()
            .map(|(idx, (id, name))| wechat_profile::FavoriteTagChange {
                id: *id,
                name: (*name).to_owned(),
                deleted: false,
                seq: idx as u32 + 1,
            })
            .collect();
        wechat_profile::apply_favorite_tag_page(
            &self.location,
            &self.keys,
            &changes,
            b"tag-sync-1",
            &self.write_options(),
        )
        .unwrap();
    }

    fn seed_items(&self, items: &[(u32, i32, u32, Option<&str>)]) {
        let changes: Vec<_> = items
            .iter()
            .map(|(id, kind, time, _)| wechat_profile::FavoriteItemChange {
                id: *id,
                item_type: *kind,
                flag: 0,
                update_time: *time,
                update_seq: *time,
            })
            .collect();
        wechat_profile::apply_favorite_item_page(
            &self.location,
            &self.keys,
            &changes,
            b"item-sync-1",
            &self.write_options(),
        )
        .unwrap();
        let details: Vec<_> = items
            .iter()
            .filter_map(|(id, _, time, xml)| {
                Some(wechat_profile::FavoriteDetail {
                    id: *id,
                    flag: 0,
                    update_time: *time,
                    update_seq: *time,
                    edit_count: 1,
                    xml: (*xml)?.to_owned(),
                })
            })
            .collect();
        if !details.is_empty() {
            wechat_profile::apply_favorite_details(
                &self.location,
                &self.keys,
                &details,
                &self.write_options(),
            )
            .unwrap();
        }
    }

    async fn search(&self, query: &str) -> FavoriteList {
        self.core
            .favorites(
                "one",
                &FavoriteFilter {
                    search: Some(query.to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
    }
}

fn ids(list: &FavoriteList) -> Vec<u32> {
    list.items.iter().map(|item| item.id).collect()
}

fn seed_rich_favorites(f: &FavFixture) {
    f.seed_contacts();
    f.seed_tags(&[(10, "税务发票"), (20, "Travel")]);
    f.seed_items(&[
        // 1: Text with full-width ASCII, Chinese, sender with remark/alias/pinyin, tag 10
        (
            1,
            item_type::TEXT,
            100,
            Some(
                "<favitem type=\"1\"><title>年度报告</title><desc>Ｒ＆Ｄ　计划书 ２０２６</desc>\
                 <source><fromusr>wxid_haogang</fromusr><realchatname>group_proj@chatroom</realchatname></source>\
                 <tagidlist><tagid>10</tagid></tagidlist></favitem>",
            ),
        ),
        // 2: Link with XML-escaped &amp; in title/url and CDN noise that must NOT match
        (
            2,
            item_type::LINK,
            200,
            Some(
                "<favitem type=\"5\"><weburlitem><pagetitle>Rust &amp; SQLite Guide</pagetitle>\
                 <pagedesc>Fast local search</pagedesc>\
                 <clean_url>https://example.invalid/articles/rust-sqlite</clean_url></weburlitem>\
                 <datalist><dataitem datatype=\"2\" dataid=\"d1\">\
                 <cdn_dataurl>https://cdn.invalid/secret_cdn_marker</cdn_dataurl>\
                 <cdn_datakey>deadbeef_secret_key</cdn_datakey></dataitem></datalist>\
                 <source><fromusr>wxid_fallback</fromusr></source>\
                 <tagidlist><tagid>20</tagid></tagidlist></favitem>",
            ),
        ),
        // 3: Location
        (
            3,
            item_type::LOCATION,
            300,
            Some(
                "<favitem type=\"6\"><locitem><poiname>西湖断桥</poiname>\
                 <label>杭州市西湖区北山街</label><lat>30.259</lat><lng>120.151</lng></locitem></favitem>",
            ),
        ),
        // 4: File with data_items title/desc/format
        (
            4,
            item_type::FILE,
            400,
            Some(
                "<favitem type=\"8\"><datalist><dataitem datatype=\"8\" dataid=\"f1\">\
                 <datatitle>Q4-Budget-Sheet</datatitle><datadesc>Final spreadsheet</datadesc>\
                 <datafmt>xlsx</datafmt></dataitem></datalist></favitem>",
            ),
        ),
        // 5: Chat history with sender_name + description
        (
            5,
            item_type::CHAT_HISTORY,
            500,
            Some(
                "<favitem type=\"14\"><title>Sprint Review</title><datalist>\
                 <dataitem datatype=\"1\" dataid=\"m1\"><datasrcname>Alice Lin</datasrcname>\
                 <datadesc>Shipped the prototype</datadesc></dataitem></datalist></favitem>",
            ),
        ),
        // 6: Channels video with author + description
        (
            6,
            item_type::CHANNELS,
            600,
            Some(
                "<favitem type=\"20\"><finderFeed><nickname>Harbor Studio</nickname>\
                 <desc>Sunset over Puget Sound</desc></finderFeed></favitem>",
            ),
        ),
        // 7: Pending favorite (no details yet)
        (7, item_type::TEXT, 700, None),
    ]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favorites_search_matches_all_fields_chinese_pinyin_and_never_xml_tags() {
    let f = FavFixture::new();
    seed_rich_favorites(&f);

    // Title, description, full-width ASCII, Chinese substrings, ideographic space, XML &amp;
    assert_eq!(ids(&f.search("年度").await), [1]);
    assert_eq!(ids(&f.search("r&d 2026").await), [1]);
    assert_eq!(ids(&f.search("计划书\u{3000}报告").await), [1]);
    assert_eq!(ids(&f.search("rust & sqlite").await), [2]);
    assert_eq!(ids(&f.search("rust-sqlite").await), [2]);
    // Location, file/data_items, chat_history, channels
    assert_eq!(ids(&f.search("西湖 杭州").await), [3]);
    assert_eq!(ids(&f.search("budget xlsx").await), [4]);
    assert_eq!(ids(&f.search("alice prototype").await), [5]);
    assert_eq!(ids(&f.search("harbor puget").await), [6]);
    // Tag names + cross-field AND (tag + title / desc)
    assert_eq!(ids(&f.search("发票 报告").await), [1]);
    assert_eq!(ids(&f.search("travel local").await), [2]);
    // Contact display name, remark, alias, stored pinyin/initials, derived pinyin, group pinyin
    for q in [
        "昊罡",
        "hg",
        "haogang",
        "张伟",
        "zw",
        "hg_alias",
        "xmz",
        "项目组",
    ] {
        assert_eq!(ids(&f.search(q).await), [1], "sender/chat query {q}");
    }
    for q in ["陈明", "chenming", "cm"] {
        assert_eq!(ids(&f.search(q).await), [2], "derived pinyin query {q}");
    }
    // Cross-field AND combining sender pinyin + link description
    assert_eq!(ids(&f.search("cm local").await), [2]);
    assert!(ids(&f.search("hg local").await).is_empty());

    // NEVER match XML tag names, CDN URLs/keys, or raw username/chatroom ID substrings
    for noise in [
        "favitem",
        "weburlitem",
        "datalist",
        "cdn_dataurl",
        "secret_cdn_marker",
        "deadbeef_secret_key",
        "chat",
        "room",
        "wx",
        "wxid",
        "fallback",
    ] {
        assert!(
            ids(&f.search(noise).await).is_empty(),
            "must not match {noise}"
        );
    }
    // Exact whole WeChat ID still matches
    assert_eq!(ids(&f.search("wxid_haogang").await), [1]);

    // Metadata on search response reports synced + pending count accurately
    let res = f.search("年度").await;
    assert_eq!(res.scan_complete, Some(true));
    assert_eq!(res.pending_details_count, Some(1));
    assert_eq!(res.synced, Some(true));

    // Unfiltered listing omits search-only optional fields in JSON
    let plain = f
        .core
        .stored_favorites("one", &FavoriteFilter::default())
        .unwrap();
    let json = serde_json::to_value(&plain).unwrap();
    assert!(json.get("scanComplete").is_none());
    assert!(json.get("pendingDetailsCount").is_none());
    assert!(json.get("synced").is_none());
}

#[tokio::test]
async fn favorites_search_never_triggers_sync_unlike_unfiltered_first_page() {
    let f = FavFixture::new();
    seed_rich_favorites(&f);
    f.core
        .push_health
        .lock()
        .unwrap()
        .insert("one".into(), Arc::new(AtomicBool::new(true)));
    let sync_started = || {
        f.core
            .favorite_runs
            .lock()
            .unwrap()
            .accounts
            .get("one")
            .is_some_and(|entry| entry.running)
    };

    // First-page search must NEVER trigger sync or upstream calls
    let res = f.search("年度").await;
    assert_eq!(ids(&res), [1]);
    assert!(!sync_started());
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);

    // Search with no matches must ALSO never trigger sync
    let empty = f.search("nonexistent_term_xyz").await;
    assert!(empty.items.is_empty());
    assert!(!sync_started());
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);

    // Contrast: unfiltered first page DOES start background sync
    f.core
        .favorites("one", &FavoriteFilter::default())
        .await
        .unwrap();
    assert!(sync_started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favorites_search_row_budget_stops_deterministically_and_resumes_with_cursor_isolation() {
    let f = FavFixture::new();
    // 6 items newest-first: ids 60..=10 (update_time 600..=100); only ids 10 and 20 match "needle".
    let items = [
        (
            10,
            item_type::TEXT,
            100,
            Some("<favitem type=\"1\"><desc>old needle 10</desc></favitem>"),
        ),
        (
            20,
            item_type::TEXT,
            200,
            Some("<favitem type=\"1\"><desc>mid needle 20</desc></favitem>"),
        ),
        (
            30,
            item_type::TEXT,
            300,
            Some("<favitem type=\"1\"><desc>filler 30</desc></favitem>"),
        ),
        (
            40,
            item_type::TEXT,
            400,
            Some("<favitem type=\"1\"><desc>filler 40</desc></favitem>"),
        ),
        (
            50,
            item_type::TEXT,
            500,
            Some("<favitem type=\"1\"><desc>filler 50</desc></favitem>"),
        ),
        (
            60,
            item_type::TEXT,
            600,
            Some("<favitem type=\"1\"><desc>filler 60</desc></favitem>"),
        ),
    ];
    f.seed_items(&items);
    let terms = vec!["needle".to_owned()];

    // Page 1 with budget=3 scans rows 60, 50, 40 -> 0 matches, 0 XML parses (pre-check skips all 3!),
    // scanComplete=false, nextCursor set to row 40.
    let (page1, stats1) = f
        .core
        .search_favorites_with_budget("one", &FavoriteFilter::default(), &terms, 3)
        .unwrap();
    assert!(page1.items.is_empty());
    assert_eq!(page1.scan_complete, Some(false));
    assert!(page1.next_cursor.is_some());
    assert_eq!(stats1.scanned_rows, 3);
    assert_eq!(stats1.batches, 1);
    assert_eq!(stats1.xml_parsed, 0);

    // Cursor cannot be reused with a different search term, type, tag, or unfiltered query.
    let cursor = page1.next_cursor.clone().unwrap();
    let other_terms = vec!["other".to_owned()];
    assert!(codes::INVALID_CURSOR.is(&f
        .core
        .search_favorites_with_budget(
            "one",
            &FavoriteFilter {
                cursor: Some(cursor.clone()),
                ..Default::default()
            },
            &other_terms,
            3,
        )
        .unwrap_err()));
    assert!(codes::INVALID_CURSOR.is(&f
        .core
        .search_favorites_with_budget(
            "one",
            &FavoriteFilter {
                favorite_type: Some(FavoriteType::Text),
                cursor: Some(cursor.clone()),
                ..Default::default()
            },
            &terms,
            3,
        )
        .unwrap_err()));
    assert!(f
        .core
        .stored_favorites(
            "one",
            &FavoriteFilter {
                cursor: Some(cursor.clone()),
                ..Default::default()
            }
        )
        .is_err());

    // Page 2 resumes from cursor with budget=3 -> scans rows 30, 20, 10, exhausts table!
    let (page2, stats2) = f
        .core
        .search_favorites_with_budget(
            "one",
            &FavoriteFilter {
                cursor: Some(cursor),
                ..Default::default()
            },
            &terms,
            3,
        )
        .unwrap();
    assert_eq!(ids(&page2), [20, 10]);
    assert_eq!(page2.scan_complete, Some(true));
    assert_eq!(page2.next_cursor, None);
    assert_eq!(stats2.scanned_rows, 3);
    assert_eq!(stats2.xml_parsed, 2);

    // Limit pagination: limit=1 returns id 20 with scanComplete=true and exact nextCursor -> id 10.
    let (lim1, _) = f
        .core
        .search_favorites_with_budget(
            "one",
            &FavoriteFilter {
                limit: Some(1),
                ..Default::default()
            },
            &terms,
            100,
        )
        .unwrap();
    assert_eq!(ids(&lim1), [20]);
    assert_eq!(lim1.scan_complete, Some(true));
    assert!(lim1.next_cursor.is_some());

    let (lim2, _) = f
        .core
        .search_favorites_with_budget(
            "one",
            &FavoriteFilter {
                limit: Some(1),
                cursor: lim1.next_cursor,
                ..Default::default()
            },
            &terms,
            100,
        )
        .unwrap();
    assert_eq!(ids(&lim2), [10]);
    assert_eq!(lim2.scan_complete, Some(true));
    assert_eq!(lim2.next_cursor, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favorites_search_reports_unsynced_when_fav_sync_key_is_absent() {
    let f = FavFixture::new();
    let res = f.search("anything").await;
    assert!(res.items.is_empty());
    assert_eq!(res.scan_complete, Some(true));
    assert_eq!(res.pending_details_count, Some(0));
    assert_eq!(res.synced, Some(false));
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favorites_search_combines_with_starred_filter_and_isolates_cursors() {
    let f = FavFixture::new();
    f.seed_items(&[
        (
            31,
            1,
            100,
            Some("<favitem type=\"1\"><startype>1</startype><desc>alpha starred one</desc></favitem>"),
        ),
        (
            32,
            1,
            200,
            Some("<favitem type=\"1\"><startype>1</startype><desc>alpha starred two</desc></favitem>"),
        ),
        (
            33,
            1,
            300,
            Some("<favitem type=\"1\"><startype>0</startype><desc>alpha unstarred</desc></favitem>"),
        ),
        (
            34,
            1,
            400,
            Some("<favitem type=\"1\"><desc>alpha unknown star</desc></favitem>"),
        ),
    ]);

    let starred = f
        .core
        .favorites(
            "one",
            &FavoriteFilter {
                starred: Some(true),
                search: Some("alpha".into()),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(ids(&starred), [32]);
    assert!(starred.next_cursor.is_some());

    // Cursor bound to starred=true is rejected for starred=None and starred=false.
    let err = f
        .core
        .favorites(
            "one",
            &FavoriteFilter {
                starred: None,
                search: Some("alpha".into()),
                cursor: starred.next_cursor.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(codes::INVALID_CURSOR.is(&err));

    let starred_p2 = f
        .core
        .favorites(
            "one",
            &FavoriteFilter {
                starred: Some(true),
                search: Some("alpha".into()),
                limit: Some(1),
                cursor: starred.next_cursor,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(ids(&starred_p2), [31]);
    assert_eq!(starred_p2.next_cursor, None);

    let unstarred = f
        .core
        .favorites(
            "one",
            &FavoriteFilter {
                starred: Some(false),
                search: Some("alpha".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(ids(&unstarred), [33]);
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);
}

#[test]
#[ignore = "large-profile timing measurement; run explicitly with -- --ignored --nocapture"]
fn bench_favorites_search_large_profile_5000_rows_2000_contacts() {
    let f = FavFixture::new();
    // Seed 2,000 realistic synthetic contacts.
    let contact_db =
        rusqlite::Connection::open(f.location.root().join("db_storage/contact/contact.db"))
            .unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(contact_db.handle(), f.password.as_ptr().cast(), 32) },
        0
    );
    contact_db
        .execute_batch(
            "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
        )
        .unwrap();
    let tx = contact_db.unchecked_transaction().unwrap();
    for i in 1..=2_000i64 {
        let user = format!("wxid_contact_{i:04}");
        let nick = format!("联系人{i}");
        let qp = format!("lianxiren{i}");
        let pyi = format!("LXR{i}");
        tx.execute(
            "INSERT INTO contact(id,username,local_type,flag,delete_flag,nick_name,alias,\
             quan_pin,pin_yin_initial,remark,remark_quan_pin,remark_pin_yin_initial) \
             VALUES(?1,?2,1,1,0,?3,NULL,?4,?5,NULL,NULL,NULL)",
            rusqlite::params![i, user, nick, qp, pyi],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(contact_db);

    // Seed 5,000 realistic synthetic Favorites rows in batches via official writer.
    f.seed_tags(&[(1, "Work"), (2, "Travel")]);
    let items_data: Vec<(u32, i32, u32, String)> = (1..=5_000u32)
        .map(|i| {
            let xml = if i == 10 {
                "<favitem type=\"5\"><title>rare_obsidian_token_999 架构文档</title>\
                 <desc>年度规划与复盘笔记</desc><weburlitem><link>https://example.com/arch</link>\
                 </weburlitem></favitem>"
                    .to_owned()
            } else if i % 100 == 0 {
                format!(
                    "<favitem type=\"5\"><title>common_quarterly_notes #{i}</title>\
                     <desc>季度项目总结和行动清单</desc></favitem>"
                )
            } else {
                format!(
                    "<favitem type=\"1\"><desc>普通收藏条目 #{i}：阅读摘录、待办事项和灵感记录，\
                     等待后续整理归档</desc></favitem>"
                )
            };
            (i, item_type::TEXT, 1_700_000_000 + i, xml)
        })
        .collect();
    for chunk in items_data.chunks(500) {
        let refs: Vec<(u32, i32, u32, Option<&str>)> = chunk
            .iter()
            .map(|(id, kind, ts, xml)| (*id, *kind, *ts, Some(xml.as_str())))
            .collect();
        f.seed_items(&refs);
    }

    let measure = |label: &str, query: &str, expected_hits: usize| {
        let terms = parse_search_terms(query, codes::INVALID_REQUEST).unwrap();
        let filter = FavoriteFilter {
            limit: Some(20),
            ..Default::default()
        };
        let mut samples_ms = Vec::with_capacity(5);
        let mut last_stats = FavoriteSearchStats::default();
        for _ in 0..5 {
            let started = std::time::Instant::now();
            let (page, stats) = f
                .core
                .search_favorites_with_budget("one", &filter, &terms, MAX_FAVORITE_SEARCH_SCAN_ROWS)
                .unwrap();
            samples_ms.push(started.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(page.items.len(), expected_hits);
            last_stats = stats;
        }
        samples_ms.sort_by(|a, b| a.total_cmp(b));
        eprintln!(
            "favorites_bench workload={label} median_ms={:.2} min_ms={:.2} max_ms={:.2} \
             scanned_rows={} batches={} xml_parsed={}",
            samples_ms[2],
            samples_ms[0],
            samples_ms[4],
            last_stats.scanned_rows,
            last_stats.batches,
            last_stats.xml_parsed
        );
    };

    measure("full_5000_miss", "absent_query_zzz", 0);
    measure("full_5000_rare_hit", "rare_obsidian_token_999", 1);
    measure("common_limit_20", "common_quarterly_notes", 20);
}
