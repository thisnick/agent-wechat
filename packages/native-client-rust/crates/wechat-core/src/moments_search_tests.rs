//! Tests for strictly local-only Moments text search: field matching,
//! Chinese/full-width/pinyin resolution, XML tag/CDN/deleted-comment exclusion,
//! deleted own post exclusion, notice-muted retention, zero WeChat RPC guarantee,
//! unsigned 64-bit tid ordering across 2^63, deterministic row-bounded scanning,
//! and coverage/partial honesty metadata.
use super::*;
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use std::sync::atomic::{AtomicUsize, Ordering};
use wechat_profile::MomentObject;
use wechat_store::Store;

const BIG: u64 = 1 << 63;

#[derive(Default)]
struct CountingMomentsUpstream {
    calls: AtomicUsize,
    replies: std::sync::Mutex<std::collections::VecDeque<Result<MomentsReply>>>,
}

impl crate::upstream::Upstream for CountingMomentsUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn moments(&self, _: &mut AccountState, _: &MomentsRequest) -> Result<MomentsReply> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(reply) = self.replies.lock().unwrap().pop_front() {
            return reply;
        }
        bail!("local moments search must never contact upstream");
    }
}

struct MomentsFixture {
    _temp: tempfile::TempDir,
    core: Arc<Core>,
    upstream: Arc<CountingMomentsUpstream>,
    location: wechat_profile::ProfileLocation,
    keys: wechat_profile::KeyFile,
    password: [u8; 32],
}

impl MomentsFixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let upstream = Arc::new(CountingMomentsUpstream::default());
        let core = Core::with_upstream(store, None, upstream.clone()).unwrap();
        let password = [42u8; 32];
        let mut state = crate::runtime::tests::state();
        state.own_username = "wxid_self".into();
        state.device.device_id = vec![b'A'; 16];
        state.uin = 7;
        state.cookie = vec![1; 15];
        state.auto_auth_key = wechat_protocol::protobuf::message(&[
            wechat_protocol::protobuf::bytes(1, &wechat_protocol::protobuf::buffer(b"synthetic-a")),
            wechat_protocol::protobuf::bytes(2, &wechat_protocol::protobuf::buffer(b"synthetic-b")),
        ])
        .unwrap();
        state.key_info = vec![4; 180];
        state.database_password = password.to_vec();
        core.test_managed_profile("one", &state).unwrap();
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
        self.core
            .write_options("one", "moments-search-test")
            .unwrap()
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
             VALUES(1,'wxid_haogang',1,1,0,'昊罡','hg_id','haogang','HG',\
                    '张伟','zhangwei','ZW'),\
                   (2,'wxid_chen',1,1,0,'陈明',NULL,NULL,NULL,NULL,NULL,NULL)",
            [],
        )
        .unwrap();
    }

    fn store_feed(&self, posts: Vec<MomentObject>) {
        let rows: Vec<_> = posts
            .iter()
            .map(|obj| wechat_profile::stage_moment(obj, true).unwrap())
            .collect();
        wechat_profile::apply_moments_page(
            &self.location,
            &self.keys,
            &MomentTimeline::Feed,
            0,
            &rows,
            &self.write_options(),
        )
        .unwrap();
    }

    fn store_album(&self, author: &str, posts: Vec<MomentObject>) {
        let rows: Vec<_> = posts
            .iter()
            .map(|obj| wechat_profile::stage_moment(obj, true).unwrap())
            .collect();
        wechat_profile::apply_moments_page(
            &self.location,
            &self.keys,
            &MomentTimeline::Album(author.to_owned()),
            0,
            &rows,
            &self.write_options(),
        )
        .unwrap();
    }

    async fn search(&self, author: Option<&str>, q: &str) -> MomentPage {
        let query = MomentQuery::new(author, None, Some(20))
            .unwrap()
            .with_search(Some(q))
            .unwrap();
        self.core.moments_page("one", query).await.unwrap()
    }
}

fn ids(page: &MomentPage) -> Vec<String> {
    page.items.iter().map(|m| m.id.clone()).collect()
}

fn text_post(tid: u64, author: &str, nickname: &str, text: &str) -> MomentObject {
    let xml = format!(
        "<TimelineObject><username>{author}</username><contentDesc>{text}</contentDesc>\
         <ContentObject><type>2</type></ContentObject></TimelineObject>"
    );
    MomentObject {
        id: tid,
        nickname: nickname.into(),
        create_time: 1_790_000_000,
        object_desc: xml.into_bytes(),
        ..Default::default()
    }
}

fn seed_rich_moments(f: &MomentsFixture) {
    f.seed_contacts();
    // 1: Text with full-width ASCII, Chinese, XML-escaped &amp;, location, active + deleted comment
    let xml1 = "<TimelineObject><username>wxid_haogang</username>\
                <contentDesc>周末去西湖喝咖啡 Ｒ＆Ｄ ２０２６</contentDesc>\
                <location city=\"杭州\" poiName=\"湖滨银泰\" poiAddress=\"延安路258号\"/>\
                <ContentObject><type>1</type><mediaList><media><id>m1</id><type>2</type>\
                <url>https://cdn.invalid/secret_media_path.jpg</url></media></mediaList>\
                </ContentObject></TimelineObject>";
    let post1 = MomentObject {
        id: BIG + 100,
        nickname: "昊罡".into(),
        create_time: 1_790_000_100,
        object_desc: xml1.as_bytes().to_vec(),
        comments: vec![
            wechat_profile::MomentObjectComment {
                username: "wxid_commenter".into(),
                nickname: "林小雅".into(),
                kind: 2,
                content: "一起去喝拿铁".into(),
                comment_id: 1,
                ..Default::default()
            },
            wechat_profile::MomentObjectComment {
                username: "wxid_ghost".into(),
                nickname: "Ghost".into(),
                kind: 2,
                content: "deleted_secret_comment".into(),
                comment_id: 2,
                delete_flag: 1,
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    // 2: Shared Official Account article (http -> https, private pass_ticket before __biz stripped)
    let xml2 = "<TimelineObject><username>wxid_chen</username>\
                <sourceNickName>技术周刊</sourceNickName>\
                <contentDesc>Good read &#x53D1;&#x7968;</contentDesc>\
                <ContentObject><type>3</type><title>SQLite &amp; WAL Internals</title>\
                <contentUrl>http://mp.weixin.qq.com/s?pass_ticket=secret_ticket&amp;__biz=abc&amp;sn=99</contentUrl>\
                </ContentObject></TimelineObject>";
    let post2 = MomentObject {
        id: BIG + 50,
        nickname: "陈明".into(),
        create_time: 1_790_000_050,
        object_desc: xml2.as_bytes().to_vec(),
        ..Default::default()
    };

    // 3: Music share card with subtitle, album and source
    let xml3 = "<TimelineObject><username>wxid_other</username>\
                <appInfo><appName>QQ Music</appName></appInfo>\
                <musicInfo><singer>Jay Chou</singer></musicInfo>\
                <ContentObject><contentStyle>4</contentStyle><title>Nocturne</title>\
                <contentUrl>https://music.invalid/nocturne</contentUrl>\
                <musicShareItem><mvAlbumName>November Chopin</mvAlbumName></musicShareItem>\
                </ContentObject></TimelineObject>";
    let post3 = MomentObject {
        id: 500,
        nickname: "Melody".into(),
        create_time: 1_790_000_010,
        object_desc: xml3.as_bytes().to_vec(),
        ..Default::default()
    };

    // 4: Own post with local deletion receipt (MUST be excluded)
    let own_deleted = text_post(BIG + 200, "wxid_self", "Me", "unique_deleted_own_post");
    // 5: Notice-muted post in SnsIgnoredDataItem (stays visible and searchable like GET /moments)
    let muted_post = text_post(
        BIG + 150,
        "wxid_haogang",
        "昊罡",
        "unique_notice_muted_post",
    );

    f.store_feed(vec![own_deleted, muted_post, post1, post2, post3]);
    f.core
        .store
        .put_runtime(
            "one",
            &read::deleted_key(BIG + 200),
            br#"{"deletedAt":1790000300,"createTime":1790000000}"#,
        )
        .unwrap();
    wechat_profile::apply_moments_sync(
        &f.location,
        &f.keys,
        &[wechat_profile::MomentSyncWrite::Mute {
            tid: BIG + 150,
            muted: true,
        }],
        &f.write_options(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_search_matches_all_fields_excludes_deleted_and_never_calls_wechat() {
    let f = MomentsFixture::new();
    seed_rich_moments(&f);

    let p_muted = (BIG + 150).to_string();
    let p1 = (BIG + 100).to_string();
    let p2 = (BIG + 50).to_string();
    let p3 = "500".to_string();

    // Text, Chinese substrings, full-width ASCII, location, comments, cross-field AND
    assert_eq!(ids(&f.search(None, "西湖 2026").await), [p1.as_str()]);
    assert_eq!(ids(&f.search(None, "r&d 咖啡").await), [p1.as_str()]);
    assert_eq!(ids(&f.search(None, "湖滨银泰 延安路").await), [p1.as_str()]);
    assert_eq!(ids(&f.search(None, "杭州 拿铁").await), [p1.as_str()]);
    assert_eq!(ids(&f.search(None, "林小雅 咖啡").await), [p1.as_str()]);
    assert_eq!(ids(&f.search(None, "wxid_commenter").await), [p1.as_str()]);

    // Notice-muted post (SnsIgnoredDataItem) remains visible and searchable
    assert_eq!(
        ids(&f.search(None, "unique_notice_muted_post").await),
        [p_muted.as_str()]
    );

    // Author contact resolution: remark, alias, stored pinyin/initials, derived pinyin
    for q in ["张伟", "zw", "zhangwei", "hg_id", "hg", "haogang"] {
        assert_eq!(
            ids(&f.search(None, q).await),
            [p_muted.as_str(), p1.as_str()],
            "author {q}"
        );
    }
    for q in ["陈明", "cm", "chenming"] {
        assert_eq!(ids(&f.search(None, q).await), [p2.as_str()], "derived {q}");
    }
    // Share card: article title/source/url (with &amp;, numeric refs, http->https upgrade,
    // and stripped pass_ticket before __biz) and music card including album
    assert_eq!(ids(&f.search(None, "sqlite & wal").await), [p2.as_str()]);
    assert_eq!(ids(&f.search(None, "技术周刊").await), [p2.as_str()]);
    assert_eq!(ids(&f.search(None, "发票").await), [p2.as_str()]);
    for (url_q, expected) in [
        ("https://mp.weixin.qq.com", vec![p2.as_str()]),
        ("https", vec![p2.as_str(), p3.as_str()]),
        ("https:", vec![p2.as_str(), p3.as_str()]),
        ("s://mp.weixin.qq.com", vec![p2.as_str()]),
        ("/s?__biz=abc", vec![p2.as_str()]),
    ] {
        assert_eq!(
            ids(&f.search(None, url_q).await),
            expected,
            "article url {url_q}"
        );
    }
    assert_eq!(
        ids(&f.search(None, "nocturne jay chopin qq").await),
        [p3.as_str()]
    );

    // Excludes deleted own posts, deleted comments, XML tags, CDN URLs, stripped
    // private article query params, and raw account ID substrings.
    for excluded in [
        "unique_deleted_own_post",
        "deleted_secret_comment",
        "TimelineObject",
        "ContentObject",
        "LocalExtraInfo",
        "secret_media_path",
        "secret_ticket",
        "wx",
        "wxid",
        "commenter",
        "chat",
        "room",
    ] {
        assert!(
            ids(&f.search(None, excluded).await).is_empty(),
            "must exclude {excluded}"
        );
    }

    // Coverage metadata: all 5 SnsTimeLine rows counted.
    let res = f.search(None, "西湖").await;
    assert_eq!(res.scan_complete, Some(true));
    assert_eq!(res.saved_count, Some(5));
    assert_eq!(res.partial, Some(true));

    // Row with NULL `SnsTimeLine.user_name` still falls back to parsed `post.username`
    // for contact remark/pinyin matching without raw pre-check false negatives.
    let db = rusqlite::Connection::open(f.location.root().join("db_storage/sns/sns.db")).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), f.password.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;\
         UPDATE SnsTimeLine SET user_name=NULL WHERE tid=(SELECT tid FROM SnsTimeLine WHERE content LIKE '%湖滨银泰%');",
    )
    .unwrap();
    drop(db);
    assert_eq!(
        ids(&f.search(None, "张伟 咖啡").await),
        [p1.as_str()],
        "NULL user_name row must still match contact remark"
    );
    assert_eq!(
        ids(&f.search(None, "zw 咖啡").await),
        [p1.as_str()],
        "NULL user_name row must still match contact remark pinyin"
    );

    // ZERO WeChat upstream calls across every search above!
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);

    // Unfiltered MomentPage omits search-only optional fields in JSON
    let plain =
        page::stored_page(&f.core, "one", &MomentTimeline::Feed, None, 10, None, false).unwrap();
    let json = serde_json::to_value(&plain).unwrap();
    assert!(json.get("scanComplete").is_none());
    assert!(json.get("savedCount").is_none());
    assert!(json.get("partial").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_search_orders_unsigned_64bit_tids_and_respects_row_budget() {
    let f = MomentsFixture::new();
    let tids = [u64::MAX, BIG + 10, BIG, BIG - 1, 100, 1];
    let posts: Vec<_> = tids
        .iter()
        .map(|&tid| {
            let text = if tid == BIG - 1 || tid == 1 {
                format!("target post {tid}")
            } else {
                format!("filler post {tid}")
            };
            text_post(tid, "wxid_friend", "Friend", &text)
        })
        .collect();
    f.store_feed(posts);
    let terms = vec!["target".to_owned()];

    // Page 1 with budget=3 scans u64::MAX, BIG+10, BIG (all >= 2^63): 0 matches, 0 XML parses,
    // scanComplete=false, next=BIG.
    let (p1, s1) = f
        .core
        .search_moments_with_budget("one", &MomentTimeline::Feed, None, 10, &terms, 3)
        .unwrap();
    assert!(p1.items.is_empty());
    assert_eq!(p1.scan_complete, Some(false));
    assert_eq!(p1.next.as_deref(), Some(BIG.to_string().as_str()));
    assert_eq!(s1.scanned_rows, 3);
    assert_eq!(s1.batches, 1);
    assert_eq!(s1.xml_parsed, 0);

    // Page 2 resumes strictly below BIG -> crosses 2^63 cleanly to BIG-1, 100, 1!
    let (p2, s2) = f
        .core
        .search_moments_with_budget("one", &MomentTimeline::Feed, Some(BIG), 10, &terms, 3)
        .unwrap();
    assert_eq!(ids(&p2), [(BIG - 1).to_string(), "1".to_owned()]);
    assert_eq!(p2.scan_complete, Some(true));
    assert_eq!(p2.next, None);
    assert_eq!(s2.scanned_rows, 3);
    assert_eq!(s2.xml_parsed, 2);
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_search_reports_partial_false_only_for_complete_gapless_album_and_true_when_sns_missing(
) {
    let f = MomentsFixture::new();
    // Simulate a profile without sns.db yet: search succeeds locally with saved_count=0, partial=true.
    std::fs::remove_file(f.location.root().join("db_storage/sns/sns.db")).unwrap();
    let empty = f.search(None, "hello").await;
    assert!(empty.items.is_empty());
    assert_eq!(empty.scan_complete, Some(true));
    assert_eq!(empty.saved_count, Some(0));
    assert_eq!(empty.partial, Some(true));

    // Re-initialize sns.db and seed an album (apply_moments_page sets break_flag=1 on oldest row -> partial=true).
    let mut keys = f.keys.clone();
    keys.databases.remove("sns/sns.db");
    let key = wechat_profile::apply_initialize_moments(
        &f.location,
        &keys,
        &f.password,
        &f.write_options(),
    )
    .unwrap();
    keys.databases.insert("sns/sns.db".into(), key);
    let keyfile = f.core.store.keys_file("one").unwrap().unwrap();
    std::fs::remove_file(&keyfile).unwrap();
    keys.write_new(&keyfile).unwrap();
    let f = MomentsFixture { keys, ..f };
    f.store_album(
        "wxid_alice",
        vec![text_post(10, "wxid_alice", "Alice", "hello world")],
    );
    let album_gap = f.search(Some("wxid_alice"), "hello").await;
    assert_eq!(ids(&album_gap), ["10"]);
    assert_eq!(album_gap.saved_count, Some(1));
    assert_eq!(album_gap.partial, Some(true));

    // Recording album_end at the oldest row (10) turns partial=false even though
    // apply_moments_page keeps break_flag=1 on that terminal row as the official client does.
    f.core.remember_moments("one", |m| {
        m.ends.insert(
            "wxid_alice".into(),
            ListEnd {
                below: 10,
                notice: None,
            },
        );
    });
    let album_complete = f.search(Some("wxid_alice"), "hello").await;
    assert_eq!(ids(&album_complete), ["10"]);
    assert_eq!(album_complete.partial, Some(false));
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn moments_query_rejects_invalid_search_and_forbidden_combinations() {
    for bad in ["", "   ", "\t", "\u{3000}", "a\nb", &"x".repeat(257)] {
        let err = MomentQuery::new(None, None, None)
            .unwrap()
            .with_search(Some(bad))
            .err()
            .unwrap();
        assert!(codes::INVALID_MOMENTS_REQUEST.is(&err), "{bad:?}");
    }
    let refresh_err = MomentQuery::new(None, None, None)
        .unwrap()
        .with_refresh(true)
        .with_search(Some("hello"))
        .err()
        .unwrap();
    assert!(codes::INVALID_MOMENTS_REQUEST.is(&refresh_err));
    let pinned_err = MomentQuery::new(Some("wxid_alice"), None, None)
        .unwrap()
        .with_pinned(true)
        .unwrap()
        .with_search(Some("hello"))
        .err()
        .unwrap();
    assert!(codes::INVALID_MOMENTS_REQUEST.is(&pinned_err));
}

fn settle_store_retention(store: &Store, now: i64) {
    let mut after = 0;
    for _ in 0..1000 {
        let step = store.retention_step("one", now, after).unwrap();
        after = step.runtime_after;
        if !step.more {
            return;
        }
    }
    panic!("retention did not settle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_search_excludes_sync_deleted_friend_posts_and_prunes_tombstone() {
    let f = MomentsFixture::new();
    f.core
        .store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    f.core
        .store
        .mark_validated_if_active("one", &f.core.ownership_generation)
        .unwrap();

    let friend_live = BIG + 301;
    let friend_feed_only = BIG + 302;
    let friend_both = BIG + 305;
    let id_only_live = BIG + 306;
    f.store_feed(vec![
        text_post(
            friend_both,
            "wxid_friend",
            "Alice",
            "lantern festival in both",
        ),
        text_post(
            friend_feed_only,
            "wxid_friend",
            "Alice",
            "lantern festival feed only",
        ),
        text_post(friend_live, "wxid_friend", "Alice", "lantern festival live"),
    ]);
    f.store_album(
        "wxid_friend",
        vec![text_post(
            friend_both,
            "wxid_friend",
            "Alice",
            "lantern festival in both",
        )],
    );
    // Live post fetched only by ID (CGI 210, unlisted in break-flag tables) is excluded as documented.
    let id_only_row = wechat_profile::stage_moment(
        &text_post(id_only_live, "wxid_friend", "Alice", "lantern id only"),
        true,
    )
    .unwrap();
    wechat_profile::apply_moment(&f.location, &f.keys, &id_only_row, &f.write_options()).unwrap();
    assert_eq!(ids(&f.search(None, "lantern").await).len(), 3);

    // Apply Moments sync DeletePost for `friend_both` (feed + album) and `friend_feed_only` (feed only).
    let delete_reply = wechat_protocol::moments::SyncReply {
        commands: vec![
            crate::moments_sync::tests::item(
                wechat_protocol::moments::SYNC_CMD_ACTION_GROUP,
                crate::moments_sync::tests::group(
                    friend_both,
                    11,
                    "del-friend-both",
                    0,
                    0,
                    1_790_000_900,
                ),
            ),
            crate::moments_sync::tests::item(
                wechat_protocol::moments::SYNC_CMD_ACTION_GROUP,
                crate::moments_sync::tests::group(
                    friend_feed_only,
                    11,
                    "del-friend-feed",
                    0,
                    0,
                    1_790_000_901,
                ),
            ),
        ],
        ..Default::default()
    };
    f.core.stage_moments_reply("one", &delete_reply).unwrap();
    f.core.apply_staged_moments("one").await.unwrap();

    // Feed-only deletion writes NO sidecar tombstone; stale-album deletion keeps a non-expiring tombstone.
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{friend_feed_only}"))
        .unwrap()
        .is_none());
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{friend_both}"))
        .unwrap()
        .is_some());

    // Advance retention past 30 days: stale-album tombstone survives with zero expiry gap.
    let now = chrono::Utc::now().timestamp();
    settle_store_retention(&f.core.store, now);
    settle_store_retention(&f.core.store, now + 32 * 86_400);
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{friend_both}"))
        .unwrap()
        .is_some());

    let live_id = friend_live.to_string();
    assert_eq!(ids(&f.search(None, "lantern").await), [live_id.as_str()]);
    assert_eq!(
        ids(&f.search(Some("wxid_friend"), "lantern").await),
        [live_id.as_str()]
    );

    // Reading `friend_both` by ID reports deleted=true while stored.
    let read_deleted = f.core.moment_post("one", friend_both, false).await.unwrap();
    assert!(read_deleted.deleted);
    assert_eq!(read_deleted.post.username, "wxid_friend");

    // Once a later album refresh sweeps `friend_both`, cleanup removes the tombstone and it stays excluded.
    f.store_album(
        "wxid_friend",
        vec![text_post(
            friend_live,
            "wxid_friend",
            "Alice",
            "lantern festival live",
        )],
    );
    f.core
        .prune_cleared_deleted_listed("one", &[friend_live])
        .unwrap();
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{friend_both}"))
        .unwrap()
        .is_none());
    assert_eq!(ids(&f.search(None, "lantern").await), [live_id.as_str()]);
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_search_excludes_own_deleted_posts_after_receipt_expires() {
    let f = MomentsFixture::new();
    let own_feed_expired = BIG + 303;
    let own_album_expired = BIG + 304;
    let own_live = BIG + 307;
    f.store_feed(vec![
        text_post(
            own_feed_expired,
            "wxid_self",
            "Self",
            "lantern festival own feed",
        ),
        text_post(
            own_album_expired,
            "wxid_self",
            "Self",
            "lantern festival own album",
        ),
        text_post(own_live, "wxid_self", "Self", "lantern festival own live"),
    ]);
    f.store_album(
        "wxid_self",
        vec![text_post(
            own_album_expired,
            "wxid_self",
            "Self",
            "lantern festival own album",
        )],
    );

    for tid in [own_feed_expired, own_album_expired] {
        f.core
            .store
            .put_runtime(
                "one",
                &format!("moment-deleted:{tid}"),
                br#"{"deletedAt":1790000902,"createTime":1790000100}"#,
            )
            .unwrap();
        wechat_profile::apply_moment_deleted(&f.location, &f.keys, tid, &f.write_options())
            .unwrap();
        f.core.sync_deleted_listed("one", tid).await.unwrap();
    }
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{own_feed_expired}"))
        .unwrap()
        .is_none());
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{own_album_expired}"))
        .unwrap()
        .is_some());

    // Advance retention 32 days: both 30-day `moment-deleted:` receipts expire.
    let now = chrono::Utc::now().timestamp();
    settle_store_retention(&f.core.store, now);
    settle_store_retention(&f.core.store, now + 32 * 86_400);
    for tid in [own_feed_expired, own_album_expired] {
        assert!(f
            .core
            .store
            .runtime("one", &format!("moment-deleted:{tid}"))
            .unwrap()
            .is_none());
    }

    // Neither deleted own post reappears in feed or own-album search.
    let live_id = own_live.to_string();
    assert_eq!(ids(&f.search(None, "lantern").await), [live_id.as_str()]);
    assert_eq!(
        ids(&f.search(Some("wxid_self"), "lantern").await),
        [live_id.as_str()]
    );
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_listed_tombstone_clears_when_friend_post_returns_live() {
    use wechat_protocol::moments::{SnsObject, UserPage};

    let f = MomentsFixture::new();
    let friend_page_tid = BIG + 401;
    let friend_detail_tid = BIG + 402;
    let friend_page_post = text_post(
        friend_page_tid,
        "wxid_friend",
        "Alice",
        "lantern restored via page",
    );
    let friend_detail_post = text_post(
        friend_detail_tid,
        "wxid_friend",
        "Alice",
        "lantern restored via refresh",
    );
    f.store_feed(vec![friend_page_post.clone(), friend_detail_post.clone()]);
    f.store_album(
        "wxid_friend",
        vec![friend_page_post.clone(), friend_detail_post.clone()],
    );
    for tid in [friend_page_tid, friend_detail_tid] {
        wechat_profile::apply_moment_deleted(&f.location, &f.keys, tid, &f.write_options())
            .unwrap();
        f.core.sync_deleted_listed("one", tid).await.unwrap();
        assert!(f
            .core
            .store
            .runtime("one", &format!("moment-deleted-listed:{tid}"))
            .unwrap()
            .is_some());
    }

    let to_sns_object = |p: &MomentObject| SnsObject {
        id: p.id,
        username: "wxid_friend".into(),
        nickname: p.nickname.clone(),
        create_time: p.create_time,
        object_desc: p.object_desc.clone(),
        ..Default::default()
    };
    // 1. WeChat returns `friend_page_tid` live in a friend album refresh -> tombstone clears.
    f.upstream
        .replies
        .lock()
        .unwrap()
        .push_back(Ok(MomentsReply::UserPage(
            UserPage {
                objects: vec![to_sns_object(&friend_page_post)],
                ..Default::default()
            },
            Default::default(),
        )));
    let album_page = f
        .core
        .moments_page(
            "one",
            MomentQuery::new(Some("wxid_friend"), None, Some(20))
                .unwrap()
                .with_refresh(true),
        )
        .await
        .unwrap();
    let page_id = friend_page_tid.to_string();
    assert_eq!(ids(&album_page), [page_id.as_str()]);
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{friend_page_tid}"))
        .unwrap()
        .is_none());
    assert_eq!(
        ids(&f.search(Some("wxid_friend"), "lantern").await),
        [page_id.as_str()]
    );
    assert!(
        !f.core
            .moment_post("one", friend_page_tid, false)
            .await
            .unwrap()
            .deleted
    );

    // 2. Direct detail read with `refresh=true` asks WeChat even while tombstoned; when WeChat
    // returns the friend's post live (`delete_flag = 0`), the tombstone clears.
    f.upstream
        .replies
        .lock()
        .unwrap()
        .push_back(Ok(MomentsReply::ObjectDetail(Some(Box::new(
            to_sns_object(&friend_detail_post),
        )))));
    let refreshed = f
        .core
        .moment_post("one", friend_detail_tid, true)
        .await
        .unwrap();
    assert!(!refreshed.deleted);
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{friend_detail_tid}"))
        .unwrap()
        .is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_listed_tombstone_survives_stale_album_while_own_receipt_active() {
    use wechat_protocol::moments::{SnsObject, UserPage};

    let f = MomentsFixture::new();
    let own_tid = BIG + 403;
    let own_post = text_post(own_tid, "wxid_self", "Self", "lantern own deleted");
    f.store_feed(vec![own_post.clone()]);
    f.store_album("wxid_self", vec![own_post.clone()]);

    f.core
        .store
        .put_runtime(
            "one",
            &format!("moment-deleted:{own_tid}"),
            br#"{"deletedAt":1790000902,"createTime":1790000000}"#,
        )
        .unwrap();
    wechat_profile::apply_moment_deleted(&f.location, &f.keys, own_tid, &f.write_options())
        .unwrap();
    f.core.sync_deleted_listed("one", own_tid).await.unwrap();

    // A stale self-album page returning an own post that still has an active `moment-deleted:`
    // receipt MUST keep `moment-deleted-listed:` so it stays hidden even after receipt expiry.
    let own_sns = SnsObject {
        id: own_post.id,
        username: "wxid_self".into(),
        nickname: own_post.nickname.clone(),
        create_time: own_post.create_time,
        object_desc: own_post.object_desc.clone(),
        ..Default::default()
    };
    f.upstream
        .replies
        .lock()
        .unwrap()
        .push_back(Ok(MomentsReply::UserPage(
            UserPage {
                objects: vec![own_sns],
                ..Default::default()
            },
            Default::default(),
        )));
    let own_album = f
        .core
        .moments_page(
            "one",
            MomentQuery::new(Some("wxid_self"), None, Some(20))
                .unwrap()
                .with_refresh(true),
        )
        .await
        .unwrap();
    assert!(own_album.items.is_empty());
    assert!(f
        .core
        .store
        .runtime("one", &format!("moment-deleted-listed:{own_tid}"))
        .unwrap()
        .is_some());

    // Expire the 30-day receipt: the kept tombstone still hides `own_tid`.
    let now = chrono::Utc::now().timestamp();
    settle_store_retention(&f.core.store, now);
    settle_store_retention(&f.core.store, now + 32 * 86_400);
    assert!(f
        .search(Some("wxid_self"), "lantern")
        .await
        .items
        .is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_listed_post_blocks_live_post_cached_media_stream_and_shared_article() {
    use crate::moments_sync::tests::{group, item};
    use wechat_protocol::moments::{SyncReply, SYNC_CMD_ACTION_GROUP};

    let f = MomentsFixture::new();
    let tid = BIG + 501;
    let article_url = "https://mp.weixin.qq.com/s/test-deleted-listed-article";
    let xml = format!(
        "<TimelineObject><username>wxid_friend</username>\
         <contentDesc>lantern shared story</contentDesc>\
         <ContentObject><type>3</type><title>Lantern Article</title>\
         <contentUrl>{article_url}</contentUrl><mediaList><media><id>m501</id><type>2</type>\
         <url>https://mmsns.qpic.cn/sns/m501/0</url></media></mediaList>\
         </ContentObject></TimelineObject>"
    );
    let post = MomentObject {
        id: tid,
        nickname: "Alice".into(),
        create_time: 1_790_000_500,
        object_desc: xml.into_bytes(),
        ..Default::default()
    };
    f.store_feed(vec![post.clone()]);
    f.store_album("wxid_friend", vec![post.clone()]);

    // Cache valid 1x1 PNG bytes for media index 0 so cached-hit paths run before `moment_post`.
    let png_hex = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c489\
                   0000000d49444154789c63606060f80f00010401005fe5c34b0000000049454e44ae426082";
    let png: Vec<u8> = (0..png_hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&png_hex[i..i + 2], 16).unwrap())
        .collect();
    let stored = f.core.stored_moment("one", tid).await.unwrap().unwrap();
    wechat_profile::apply_moment_media(
        &f.location,
        &f.keys,
        &stored,
        0,
        wechat_profile::MomentMediaVariant::Full,
        &png,
        &f.write_options(),
    )
    .unwrap();

    let id_str = tid.to_string();
    // Baseline before deletion: live post, cached media, cached stream, and article link all work.
    assert_eq!(f.core.live_moment_post("one", tid).await.unwrap().id, tid);
    assert_eq!(
        f.core
            .moment_media("one", &id_str, 0, false)
            .await
            .unwrap()
            .bytes,
        png
    );
    assert!(f
        .core
        .moment_media_stream("one", &id_str, 0, false, Default::default())
        .await
        .is_ok());
    assert_eq!(f.core.moment_article_link("one", tid).unwrap(), article_url);

    // Apply friend's sync DeletePost (type 11) while album row remains -> writes tombstone.
    let delete_reply = SyncReply {
        commands: vec![item(
            SYNC_CMD_ACTION_GROUP,
            group(tid, 11, "del-friend-media", 0, 0, 1_790_000_950),
        )],
        ..Default::default()
    };
    f.core.stage_moments_reply("one", &delete_reply).unwrap();
    f.core.apply_staged_moments("one").await.unwrap();

    // All four readers + unfiltered album list refuse/hide the deleted post with 0 upstream calls.
    let live_err = f
        .core
        .live_moment_post("one", tid)
        .await
        .err()
        .expect("deleted post must fail live_moment_post");
    assert!(codes::MOMENT_NOT_FOUND.is(&live_err));
    assert!(codes::MOMENT_NOT_FOUND.is(&f
        .core
        .moment_media("one", &id_str, 0, false)
        .await
        .unwrap_err()));
    let stream_err = match f
        .core
        .moment_media_stream("one", &id_str, 0, false, Default::default())
        .await
    {
        Ok(_) => panic!("cached media stream must not be served for a deleted post"),
        Err(err) => err,
    };
    assert!(codes::MOMENT_NOT_FOUND.is(&stream_err));
    assert!(codes::MOMENT_NOT_FOUND.is(&f.core.moment_article_link("one", tid).unwrap_err()));
    assert!(codes::MOMENT_NOT_FOUND.is(&f.core.moment_article("one", &id_str).await.unwrap_err()));
    let stored_album = super::super::page::stored_page(
        &f.core,
        "one",
        &MomentTimeline::Album("wxid_friend".into()),
        None,
        20,
        None,
        false,
    )
    .unwrap();
    assert!(stored_album.items.is_empty());
    assert_eq!(f.upstream.calls.load(Ordering::SeqCst), 0);

    // Once WeChat returns the friend's post live again, clearing the tombstone restores all reads.
    f.core.prune_cleared_deleted_listed("one", &[tid]).unwrap();
    assert_eq!(f.core.live_moment_post("one", tid).await.unwrap().id, tid);
    assert_eq!(
        f.core
            .moment_media("one", &id_str, 0, false)
            .await
            .unwrap()
            .bytes,
        png
    );
    assert!(f
        .core
        .moment_media_stream("one", &id_str, 0, false, Default::default())
        .await
        .is_ok());
    assert_eq!(f.core.moment_article_link("one", tid).unwrap(), article_url);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_of_deleted_listed_post_handles_refusal_empty_and_transport_error() {
    let f = MomentsFixture::new();
    let tid = BIG + 551;
    let post = text_post(tid, "wxid_friend", "Alice", "lantern refresh check");
    f.store_feed(vec![post.clone()]);
    f.store_album("wxid_friend", vec![post]);
    wechat_profile::apply_moment_deleted(&f.location, &f.keys, tid, &f.write_options()).unwrap();
    f.core.sync_deleted_listed("one", tid).await.unwrap();
    let key = format!("moment-deleted-listed:{tid}");
    assert!(f.core.store.runtime("one", &key).unwrap().is_some());

    // 1. WeChat refuses lookup as deleted (-2): returns stored post with deleted=true and keeps marker.
    f.upstream
        .replies
        .lock()
        .unwrap()
        .push_back(Err(wechat_protocol::ServiceRejected::new(
            wechat_protocol::Service::Moments,
            -2,
        )
        .into()));
    let refused = f.core.moment_post("one", tid, true).await.unwrap();
    assert!(refused.deleted);
    assert_eq!(refused.post.id, tid);
    assert!(f.core.store.runtime("one", &key).unwrap().is_some());

    // 2. WeChat returns no post (empty detail reply): returns stored post with deleted=true and keeps marker.
    f.upstream
        .replies
        .lock()
        .unwrap()
        .push_back(Ok(MomentsReply::ObjectDetail(None)));
    let empty = f.core.moment_post("one", tid, true).await.unwrap();
    assert!(empty.deleted);
    assert_eq!(empty.post.id, tid);
    assert!(f.core.store.runtime("one", &key).unwrap().is_some());

    // 3. Transport failure propagates as an error rather than pretending the post was checked.
    f.upstream
        .replies
        .lock()
        .unwrap()
        .push_back(Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "transport reset",
        )
        .into()));
    let err = f
        .core
        .moment_post("one", tid, true)
        .await
        .err()
        .expect("transport error on refresh must not be swallowed");
    assert_eq!(
        err.downcast_ref::<std::io::Error>().map(|e| e.kind()),
        Some(std::io::ErrorKind::ConnectionReset)
    );
    assert!(f.core.store.runtime("one", &key).unwrap().is_some());
}

#[test]
#[ignore = "large-profile timing measurement; run explicitly with -- --ignored --nocapture"]
fn bench_moments_search_large_profile_2000_rows_2000_contacts() {
    let f = MomentsFixture::new();
    // Seed 2,000 realistic synthetic contacts (mix of Chinese + Latin + stored pinyin).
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
        let nick = format!("朋友{i}");
        let qp = format!("pengyou{i}");
        let pyi = format!("PY{i}");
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

    // Seed 2,000 realistic synthetic Moments posts in batches via official writer.
    let mut all_posts = Vec::with_capacity(2_000);
    for i in 0..2_000u64 {
        let tid = BIG + 10_000 + i;
        let author = format!("wxid_contact_{:04}", (i % 2_000) + 1);
        let text = if i == 10 {
            "rare_obsidian_token_999 周末徒步记录与照片整理"
        } else if i % 40 == 0 {
            "common_coffee_meeting 周末喝咖啡聊天记录，顺便整理下周项目安排"
        } else {
            "日常随手拍和城市漫步笔记，记录今天看到的风景和读书摘录，明天继续加油"
        };
        all_posts.push(text_post(tid, &author, "朋友", text));
    }
    // Insert in descending order in chunks of 200 to match official page storage.
    all_posts.reverse();
    for chunk in all_posts.chunks(200) {
        let rows: Vec<_> = chunk
            .iter()
            .map(|obj| wechat_profile::stage_moment(obj, true).unwrap())
            .collect();
        let anchor = if chunk[0].id == all_posts[0].id {
            0
        } else {
            chunk[0].id + 1
        };
        wechat_profile::apply_moments_page(
            &f.location,
            &f.keys,
            &MomentTimeline::Feed,
            anchor,
            &rows,
            &f.write_options(),
        )
        .unwrap();
    }

    let measure = |label: &str, query: &str, expected_hits: usize| {
        let terms =
            crate::search_text::parse_search_terms(query, codes::INVALID_MOMENTS_REQUEST).unwrap();
        let mut samples_ms = Vec::with_capacity(5);
        let mut last_stats = MomentSearchStats::default();
        for _ in 0..5 {
            let started = std::time::Instant::now();
            let (page, stats) = f
                .core
                .search_moments_with_budget(
                    "one",
                    &MomentTimeline::Feed,
                    None,
                    20,
                    &terms,
                    MAX_MOMENT_SEARCH_SCAN_ROWS,
                )
                .unwrap();
            samples_ms.push(started.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(page.items.len(), expected_hits);
            last_stats = stats;
        }
        samples_ms.sort_by(|a, b| a.total_cmp(b));
        eprintln!(
            "moments_bench workload={label} median_ms={:.2} min_ms={:.2} max_ms={:.2} \
             scanned_rows={} batches={} xml_parsed={}",
            samples_ms[2],
            samples_ms[0],
            samples_ms[4],
            last_stats.scanned_rows,
            last_stats.batches,
            last_stats.xml_parsed
        );
    };

    measure("full_2000_miss", "absent_query_zzz", 0);
    measure("full_2000_rare_hit", "rare_obsidian_token_999", 1);
    measure("common_limit_20", "common_coffee_meeting", 20);
}
