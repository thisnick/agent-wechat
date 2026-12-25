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
}

impl crate::upstream::Upstream for CountingMomentsUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn moments(&self, _: &mut AccountState, _: &MomentsRequest) -> Result<MomentsReply> {
        self.calls.fetch_add(1, Ordering::SeqCst);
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

    // Excludes deleted own posts, deleted comments, XML tags, CDN URLs, and stripped
    // private article query params.
    for excluded in [
        "unique_deleted_own_post",
        "deleted_secret_comment",
        "TimelineObject",
        "ContentObject",
        "LocalExtraInfo",
        "secret_media_path",
        "secret_ticket",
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
