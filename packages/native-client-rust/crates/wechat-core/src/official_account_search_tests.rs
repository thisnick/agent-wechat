use super::*;
use crate::official_account_types::{
    OfficialAccountFeedQuery, OfficialAccountKind, OfficialAccountsQuery,
};
use crate::upstream::{Upstream, UpstreamKind};
use crate::Core;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use wechat_protocol::transport::{HttpRequest, HttpResponse, HttpTransport, TransportFuture};
use wechat_protocol::webview_a8key::{A8KeyRoute, WebA8KeyRequest, WebA8KeyResponse};
use wechat_protocol::{protobuf as p, AccountState};
use wechat_store::Store;

#[derive(Default)]
struct MockState {
    http_pages: Mutex<VecDeque<Result<HttpResponse>>>,
    seen_urls: Mutex<Vec<String>>,
}

struct MockHttp(Arc<MockState>);
impl HttpTransport for MockHttp {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            self.0
                .seen_urls
                .lock()
                .unwrap()
                .push(request.url.to_string());
            self.0
                .http_pages
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(anyhow::anyhow!("no mock page queued")))
        })
    }
}

struct MockUpstream(Arc<MockState>);
impl Upstream for MockUpstream {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(MockHttp(self.0.clone())))
    }
    fn resolve_web_a8key(
        &self,
        _: &mut AccountState,
        request: &WebA8KeyRequest,
    ) -> Result<WebA8KeyResponse> {
        Ok(WebA8KeyResponse {
            route: A8KeyRoute::Mp,
            full_url: Some(request.url.clone()),
            http_headers: Vec::new(),
            action_code: 7,
            share_url: None,
        })
    }
}

fn add_msg_cmd(
    kind: u32,
    from: &str,
    to: &str,
    content: &str,
    sid: u64,
    time: u32,
) -> wechat_protocol::wire::SyncCommand {
    let payload = p::message(&[
        p::uint(1, 0),
        p::bytes(2, &p::bytes(1, from.as_bytes())),
        p::bytes(3, &p::bytes(1, to.as_bytes())),
        p::uint(4, u64::from(kind)),
        p::bytes(5, &p::bytes(1, content.as_bytes())),
        p::uint(6, 3),
        p::uint(7, 1),
        p::bytes(8, &p::buffer(b"")),
        p::uint(9, u64::from(time)),
        p::bytes(10, b""),
        p::uint(12, sid),
        p::uint(13, 1),
    ])
    .unwrap();
    wechat_protocol::wire::SyncCommand { id: 5, payload }
}

fn open_encrypted_db(path: &std::path::Path, password: &[u8; 32]) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(conn.handle(), password.as_ptr().cast(), 32) },
        0
    );
    conn.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    conn
}

fn fixture_empty() -> (tempfile::TempDir, Arc<Core>, Arc<MockState>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let mock = Arc::new(MockState::default());
    let core =
        Core::with_upstream(store.clone(), None, Arc::new(MockUpstream(mock.clone()))).unwrap();

    let mut state = crate::sync_projection::encrypted_roundtrip::state();
    state.own_username = "synthetic_self".into();
    state.uin = 1001;
    state.session_key = vec![1; 16];
    state.database_password = vec![7; 32];
    state.key_info = vec![8; 32];
    core.test_managed_profile("one", &state).unwrap();
    let state_bytes = serde_json::to_vec(&state).unwrap();
    let sealed = core
        .vault
        .seal("one", "account-state", &state_bytes)
        .unwrap();
    store.put_runtime("one", "account-state", &sealed).unwrap();
    store.save_accepted_authorization("one", &sealed).unwrap();
    (dir, core, mock)
}

fn fixture_with_oas() -> (tempfile::TempDir, Arc<Core>, Arc<MockState>) {
    let (dir, core, mock) = fixture_empty();
    let (location, _) = core.profile_location_keys("one").unwrap();
    let conn = open_encrypted_db(
        &location.root().join("db_storage/contact/contact.db"),
        &[7; 32],
    );
    // Seed four followed Official Accounts covering:
    // 1. Stored nickname & remark pinyin (`少数派`, alias `sspai`, remark `效率笔记`)
    // 2. Empty stored pinyin columns requiring fallback derivation (`科技早报`, remark `常用清单`)
    // 3. Polyphonic character where server quan_pin (`shanxiangli`) overrides default derivation
    // 4. Plain ASCII Official Account (`Daily News`, alias `dailynews`)
    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (10,'gh_sspai',1,'sspai','',3,0,24,'效率笔记','xiaolvbiji','XLBJ','少数派','SSP',\
          'shaoshupai','','','',0,0,'',X'',0),\
         (11,'gh_keji',1,'kejizb','',3,0,24,'常用清单','','','科技早报','','',\
          '','','',0,0,'',X'',0),\
         (12,'gh_poly',1,'polycal','',3,0,24,'','','','单向历','SXL','shanxiangli',\
          '','','',0,0,'',X'',0),\
         (13,'gh_news',1,'dailynews','',67,0,24,'','','','Daily News','DN','DailyNews',\
          '','','',0,0,'',X'',0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO biz_info(id,username,type,accept_type,child_type,home_url,version,\
         sync_version,external_info,brand_info,brand_icon_url,brand_list,brand_flag,\
         belong,ext_buffer) VALUES \
         (10,'gh_sspai',0,0,0,'',0,'','{\"ServiceType\":0}','','','',0,'',X''),\
         (11,'gh_keji',0,0,0,'',0,'','{\"ServiceType\":0}','','','',0,'',X''),\
         (12,'gh_poly',0,0,0,'',0,'','{\"ServiceType\":0}','','','',0,'',X''),\
         (13,'gh_news',1,0,0,'',0,'','{\"ServiceType\":1}','','','',0,'',X'')",
        [],
    )
    .unwrap();
    drop(conn);
    (dir, core, mock)
}

fn single_article_xml(publisher: &str, title: &str, digest: &str, url: &str) -> String {
    format!(
        "<msg><appmsg><title>{title}</title><type>5</type><url>{url}</url>\
         <mmreader><publisher><nickname>{publisher}</nickname></publisher>\
         <category count=\"1\"><item>\
         <title>{title}</title><digest>{digest}</digest><url>{url}</url>\
         </item></category></mmreader></appmsg></msg>"
    )
}

const SSPAI_MULTI_ARTICLE_XML: &str = r#"<msg><appmsg>
    <title>周末好物推荐</title>
    <type>5</type>
    <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=10&amp;idx=1&amp;sn=desk</url>
    <mmreader>
        <publisher><username>gh_sspai</username><nickname>少数派</nickname></publisher>
        <category count="3">
            <item>
                <title>周末好物推荐</title>
                <digest>数码与桌面配件整理</digest>
                <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=10&amp;idx=1&amp;sn=desk</url>
                <cover>https://mmbiz.qpic.cn/c0</cover>
            </item>
            <item>
                <title>手冲咖啡入门指南</title>
                <digest>从研磨到水温的 pour-over coffee 技巧</digest>
                <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=10&amp;idx=2&amp;sn=brew_latte</url>
                <cover>https://mmbiz.qpic.cn/c1</cover>
            </item>
            <item>
                <title>Q&amp;A: Reader Mailbag</title>
                <digest>Answers to reader questions</digest>
                <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=10&amp;idx=3&amp;sn=qa</url>
                <cover>https://mmbiz.qpic.cn/c2</cover>
            </item>
        </category>
    </mmreader>
</appmsg></msg>"#;

fn seed_nine_bounded_pushes(core: &Core) {
    // Seed 9 pushes (seq 1 oldest .. seq 9 newest).
    // Matches for "needle" live at seq 8 (2nd newest) and seq 2 (2nd oldest).
    // Match for "ancient" lives only at seq 1 (oldest).
    for seq in 1u64..=9 {
        let title = match seq {
            8 => "Needle Recent Story",
            2 => "Needle Older Story",
            1 => "Ancient Archive Entry",
            _ => "Ordinary Filler Article",
        };
        let xml = single_article_xml(
            "Daily News",
            title,
            "Summary",
            &format!("https://mp.weixin.qq.com/s?__biz=c&amp;mid={seq}&amp;idx=1&amp;sn=s{seq}"),
        );
        core.apply_sync_command(
            "one",
            &add_msg_cmd(
                49,
                "gh_news",
                "synthetic_self",
                &xml,
                9300 + seq,
                1_735_002_000 + (seq as u32) * 100,
            ),
            &format!("oa-bound-seed-{seq}"),
            "live",
        )
        .unwrap();
    }
}

#[test]
fn official_accounts_list_matches_pinyin_fullwidth_and_query_aliases() {
    let (_dir, core, _mock) = fixture_with_oas();

    for raw in [
        r#"{"q":"sspai"}"#,
        r#"{"search":"sspai"}"#,
        r#"{"query":"sspai"}"#,
    ] {
        let parsed: OfficialAccountsQuery = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.q.as_deref(), Some("sspai"), "{raw}");
    }

    let find = |q: &str| -> Vec<String> {
        core.official_accounts(
            "one",
            &OfficialAccountsQuery {
                q: Some(q.into()),
                ..Default::default()
            },
        )
        .unwrap()
        .items
        .into_iter()
        .map(|oa| oa.id)
        .collect()
    };

    for query in [
        "sspai",
        "shaoshupai",
        "ssp",
        "少数派",
        "ＳＳＰ",
        "ＳＳＰＡＩ",
        "效率笔记",
        "xiaolvbiji",
        "xlbj",
        "ＳＳＰ\u{3000}效率",
    ] {
        assert_eq!(find(query), vec!["gh_sspai"], "query={query}");
    }

    for query in ["kejizaobao", "kjzb", "ＫＪＺＢ", "changyongqingdan", "cyqd"] {
        assert_eq!(find(query), vec!["gh_keji"], "query={query}");
    }

    assert_eq!(find("shanxiangli"), vec!["gh_poly"]);
    assert_eq!(find("sxl"), vec!["gh_poly"]);
    assert!(find("danxiangli").is_empty());

    let service_only = core
        .official_accounts(
            "one",
            &OfficialAccountsQuery {
                q: Some("ＤＡＩＬＹ".into()),
                kind: Some(OfficialAccountKind::Service),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(service_only.total, 1);
    assert_eq!(service_only.items[0].id, "gh_news");

    // Existing list route stays lenient: accepts >256-byte Chinese queries (within
    // OpenClaw's 512-character limit) and treats tabs/newlines as term separators.
    let long_cn_nomatch = "少".repeat(100); // 100 Chinese chars = 300 UTF-8 bytes
    assert!(long_cn_nomatch.len() > MAX_SEARCH_QUERY_BYTES);
    assert!(find(&long_cn_nomatch).is_empty());

    let long_cn_match = "少数派 ".repeat(30); // 300 UTF-8 bytes, all matching gh_sspai
    assert!(long_cn_match.len() > MAX_SEARCH_QUERY_BYTES);
    assert_eq!(find(&long_cn_match), vec!["gh_sspai"]);

    for sep_query in ["sspai\t效率笔记\n少数派", "sspai\r\n效率笔记", "\t\n  "] {
        let res = find(sep_query);
        if sep_query.trim().is_empty() {
            assert_eq!(res.len(), 4, "whitespace-only must return all OAs");
        } else {
            assert_eq!(res, vec!["gh_sspai"], "sep_query={sep_query:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_search_filters_articles_and_preserves_secondary_item_index() {
    let (_dir, core, mock) = fixture_with_oas();

    core.apply_sync_command(
        "one",
        &add_msg_cmd(
            49,
            "gh_sspai",
            "synthetic_self",
            SSPAI_MULTI_ARTICLE_XML,
            9201,
            1_735_001_000,
        ),
        "oa-search-seed-1",
        "live",
    )
    .unwrap();
    let news_xml = single_article_xml(
        "Daily News",
        "Morning Headlines",
        "Weather and transit briefing",
        "https://mp.weixin.qq.com/s?__biz=b&amp;mid=20&amp;idx=1&amp;sn=morning",
    );
    core.apply_sync_command(
        "one",
        &add_msg_cmd(
            49,
            "gh_news",
            "synthetic_self",
            &news_xml,
            9202,
            1_735_001_100,
        ),
        "oa-search-seed-2",
        "live",
    )
    .unwrap();

    for query in [
        "咖啡",
        "sspai 咖啡",
        "少数派 coffee",
        "shaoshupai pour-over",
        "ＳＳＰ\u{3000}咖啡",
        "xlbj brew_latte",
        "ＣＯＦＦＥＥ",
    ] {
        let outcome = core
            .official_accounts_feed_scan(
                "one",
                &OfficialAccountFeedQuery {
                    search: Some(query.into()),
                    ..Default::default()
                },
                MAX_FEED_SEARCH_SCAN_PUSHES,
                200,
            )
            .unwrap();
        assert_eq!(outcome.feed.scan_complete, Some(true), "query={query}");
        assert_eq!(outcome.feed.items.len(), 1, "query={query}");
        let push = &outcome.feed.items[0];
        assert_eq!(push.account_id, "gh_sspai");
        assert_eq!(push.articles.len(), 1, "siblings must be omitted: {query}");
        assert_eq!(
            push.articles[0].index, 1,
            "original index must be preserved"
        );
        assert_eq!(push.articles[0].title, "手冲咖啡入门指南");
    }

    // Preserved item.index == 1 opens the exact secondary article URL (idx=2).
    let coffee_feed = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("sspai 咖啡".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let push = &coffee_feed.items[0];
    mock.http_pages.lock().unwrap().push_back(Ok(HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: r#"<html><body><h1 id="activity-name">手冲咖啡入门指南</h1>
            <div id="js_content"><p>Pour-over notes.</p></div></body></html>"#
            .as_bytes()
            .to_vec(),
    }));
    let article = core
        .message_article_item("one", &push.message_id, push.articles[0].index as usize)
        .await
        .unwrap();
    assert_eq!(article.title, "手冲咖啡入门指南");
    assert!(mock.seen_urls.lock().unwrap()[0].contains("idx=2"));

    // Publisher-only search keeps all 3 articles in gh_sspai's push and omits gh_news.
    let by_publisher = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("sspai".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(by_publisher.items.len(), 1);
    assert_eq!(by_publisher.items[0].articles.len(), 3);
}

#[test]
fn feed_search_handles_zstd_and_xml_entities() {
    let (_dir, core, _mock) = fixture_with_oas();

    core.apply_sync_command(
        "one",
        &add_msg_cmd(
            49,
            "gh_sspai",
            "synthetic_self",
            SSPAI_MULTI_ARTICLE_XML,
            9211,
            1_735_001_000,
        ),
        "oa-zstd-seed-1",
        "live",
    )
    .unwrap();
    // Push projected through sync_projection is stored Zstd-compressed (WCDB_CT=4).
    let zstd_xml = single_article_xml(
        "少数派",
        "抹茶拿铁风味笔记",
        "宇治抹茶与鲜奶比例",
        "https://mp.weixin.qq.com/s?__biz=a&amp;mid=11&amp;idx=1&amp;sn=matcha",
    );
    core.apply_sync_command(
        "one",
        &add_msg_cmd(
            49,
            "gh_sspai",
            "synthetic_self",
            &zstd_xml,
            9214,
            1_735_001_300,
        ),
        "oa-zstd-seed-4",
        "live",
    )
    .unwrap();
    {
        use md5::{Digest as _, Md5};
        let (location, _) = core.profile_location_keys("one").unwrap();
        let table = format!("Msg_{:x}", Md5::digest(b"gh_sspai"));
        let conn = open_encrypted_db(
            &location.root().join("db_storage/message/biz_message_0.db"),
            &[7; 32],
        );
        let (ct, bytes): (i64, Vec<u8>) = conn
            .query_row(
                &format!(
                    "SELECT WCDB_CT_message_content, message_content FROM \"{table}\" \
                     WHERE server_id=9214"
                ),
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(ct, 4, "expected Zstd-compressed profile row");
        assert!(bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]));
    }

    // XML-special `&` bypasses raw pre-check and matches `&amp;` title at index 2.
    let qa = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("Q&A".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(qa.items.len(), 1);
    assert_eq!(qa.items[0].articles.len(), 1);
    assert_eq!(qa.items[0].articles[0].index, 2);
    assert_eq!(qa.items[0].articles[0].title, "Q&A: Reader Mailbag");

    // Zstd-compressed row matches and Stage-1 pre-check skips XML parsing on non-matches.
    let matcha = core
        .official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("抹茶拿铁".into()),
                ..Default::default()
            },
            MAX_FEED_SEARCH_SCAN_PUSHES,
            200,
        )
        .unwrap();
    assert_eq!(matcha.feed.items.len(), 1);
    assert_eq!(matcha.feed.items[0].articles[0].title, "抹茶拿铁风味笔记");
    assert_eq!(matcha.scanned_pushes, 2);
    assert_eq!(matcha.xml_parsed, 1);

    // Multi-term AND must not match across sibling articles in the same multi-article push:
    // "桌面" appears only in index 0 and "咖啡" appears only in index 1 of SSPAI_MULTI_ARTICLE_XML.
    let cross_article = core
        .official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("桌面 咖啡".into()),
                ..Default::default()
            },
            MAX_FEED_SEARCH_SCAN_PUSHES,
            200,
        )
        .unwrap();
    assert!(cross_article.feed.items.is_empty());
    assert_eq!(cross_article.xml_parsed, 1);

    // Numeric character references (`&#x...;`) bypass Stage-1 raw pre-check even when the
    // query has no XML-special characters.
    let entity_xml = single_article_xml(
        "少数派",
        "&#x70D8;&#x7119;笔记",
        "Numeric entity decode check",
        "https://mp.weixin.qq.com/s?__biz=a&amp;mid=19&amp;idx=1&amp;sn=numref",
    );
    core.apply_sync_command(
        "one",
        &add_msg_cmd(
            49,
            "gh_sspai",
            "synthetic_self",
            &entity_xml,
            9215,
            1_735_001_400,
        ),
        "oa-zstd-seed-5",
        "live",
    )
    .unwrap();
    let decoded = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("烘焙".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(decoded.items.len(), 1);
    assert_eq!(decoded.items[0].articles[0].title, "烘焙笔记");
}

#[test]
fn feed_search_excludes_recalls_templates_and_xml_tag_names() {
    let (_dir, core, _mock) = fixture_with_oas();

    core.apply_sync_command(
        "one",
        &add_msg_cmd(
            49,
            "gh_sspai",
            "synthetic_self",
            SSPAI_MULTI_ARTICLE_XML,
            9221,
            1_735_001_000,
        ),
        "oa-excl-seed-1",
        "live",
    )
    .unwrap();
    // Template notification card containing "咖啡" must NOT appear in feed search.
    let template_xml = r#"<msg><appmsg>
        <title>咖啡订单通知</title><type>5</type>
        <mmreader>
            <template_header><title>咖啡订单通知</title></template_header>
            <template_detail><line_content><lines>
                <line><key><word>状态</word></key><value><word>已出杯</word></value></line>
            </lines></line_content></template_detail>
        </mmreader>
    </appmsg></msg>"#;
    core.apply_sync_command(
        "one",
        &add_msg_cmd(
            49,
            "gh_sspai",
            "synthetic_self",
            template_xml,
            9222,
            1_735_001_100,
        ),
        "oa-excl-seed-2",
        "live",
    )
    .unwrap();
    // Recalled push containing "咖啡" stays hidden.
    let recalled_xml = single_article_xml(
        "Daily News",
        "Recalled 咖啡 Special",
        "Should stay hidden",
        "https://mp.weixin.qq.com/s?__biz=b&amp;mid=21&amp;idx=1&amp;sn=recalled",
    );
    core.apply_sync_command(
        "one",
        &add_msg_cmd(
            49,
            "gh_news",
            "synthetic_self",
            &recalled_xml,
            9223,
            1_735_001_200,
        ),
        "oa-excl-seed-3",
        "live",
    )
    .unwrap();
    core.store
        .record_recall(
            "one",
            "gh_news",
            "9223",
            None,
            None,
            Some(1_735_001_250),
            "sync",
        )
        .unwrap();

    // Recalled push & template card are excluded when searching "咖啡".
    let coffee = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("咖啡".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(coffee.items.len(), 1);
    assert_eq!(coffee.items[0].articles[0].title, "手冲咖啡入门指南");

    // XML tag names, cover URLs, and raw `gh_` publisher ID substrings NEVER match.
    for xml_token in [
        "mmreader",
        "category",
        "appmsg",
        "publisher",
        "mmbiz.qpic.cn",
        "gh",
        "gh_",
    ] {
        let res = core
            .official_accounts_feed(
                "one",
                &OfficialAccountFeedQuery {
                    search: Some(xml_token.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(res.items.is_empty(), "token `{xml_token}` must not match");
        assert_eq!(res.scan_complete, Some(true));
    }

    // Exact whole publisher ID still matches its articles.
    let exact_id = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("gh_sspai".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(exact_id.items.len(), 1);
    assert_eq!(exact_id.items[0].account_id, "gh_sspai");

    // Unfiltered feed omits `scanComplete` from JSON.
    let unfiltered = core
        .official_accounts_feed("one", &OfficialAccountFeedQuery::default())
        .unwrap();
    assert_eq!(unfiltered.scan_complete, None);
    let json = serde_json::to_value(&unfiltered).unwrap();
    assert!(json.get("scanComplete").is_none());
}

#[test]
fn feed_search_scan_cap_stops_and_resumes_without_duplicates_or_gaps() {
    let (_dir, core, _mock) = fixture_with_oas();
    seed_nine_bounded_pushes(&core);

    // Scan cap of 5 pushes (batches of 3 then 2) stops before reaching seq 2.
    let page1 = core
        .official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("needle".into()),
                limit: Some(2),
                ..Default::default()
            },
            5,
            3,
        )
        .unwrap();
    assert_eq!(page1.scanned_pushes, 5);
    assert_eq!(page1.batches, 2);
    assert_eq!(page1.feed.scan_complete, Some(false));
    assert_eq!(page1.feed.items.len(), 1);
    assert_eq!(page1.feed.items[0].articles[0].title, "Needle Recent Story");
    let cursor = page1
        .feed
        .next_cursor
        .clone()
        .expect("expected nextCursor when scan cap reached");

    // Page 2 resumes strictly after the 5th scanned push and finishes remaining 4 pushes.
    let page2 = core
        .official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("needle".into()),
                limit: Some(2),
                cursor: Some(cursor),
                ..Default::default()
            },
            5,
            3,
        )
        .unwrap();
    assert_eq!(page2.scanned_pushes, 4);
    assert_eq!(page2.batches, 2);
    assert_eq!(page2.feed.scan_complete, Some(true));
    assert!(page2.feed.next_cursor.is_none());
    assert_eq!(page2.feed.items.len(), 1);
    assert_eq!(page2.feed.items[0].articles[0].title, "Needle Older Story");
    assert_ne!(
        page1.feed.items[0].message_id,
        page2.feed.items[0].message_id
    );
}

#[test]
fn feed_search_scan_cap_handles_empty_first_page_and_clean_page_fill() {
    let (_dir, core, _mock) = fixture_with_oas();
    seed_nine_bounded_pushes(&core);

    // Zero matches in the first scan budget -> empty page with scanComplete=false + cursor,
    // followed by page 2 finding the older match and ending with scanComplete=true.
    let empty_p1 = core
        .official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("ancient".into()),
                limit: Some(5),
                ..Default::default()
            },
            5,
            3,
        )
        .unwrap();
    assert_eq!(empty_p1.scanned_pushes, 5);
    assert_eq!(empty_p1.batches, 2);
    assert!(empty_p1.feed.items.is_empty());
    assert_eq!(empty_p1.feed.scan_complete, Some(false));
    let next = empty_p1
        .feed
        .next_cursor
        .expect("expected continuation cursor");

    let empty_p2 = core
        .official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("ancient".into()),
                limit: Some(5),
                cursor: Some(next),
                ..Default::default()
            },
            5,
            3,
        )
        .unwrap();
    assert_eq!(empty_p2.scanned_pushes, 4);
    assert_eq!(empty_p2.feed.items.len(), 1);
    assert_eq!(
        empty_p2.feed.items[0].articles[0].title,
        "Ancient Archive Entry"
    );
    assert_eq!(empty_p2.feed.scan_complete, Some(true));
    assert!(empty_p2.feed.next_cursor.is_none());

    // Page fills cleanly before scan cap (limit = 1 across 2 matches).
    let filled_p1 = core
        .official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("needle".into()),
                limit: Some(1),
                ..Default::default()
            },
            10,
            10,
        )
        .unwrap();
    assert_eq!(filled_p1.feed.items.len(), 1);
    assert_eq!(
        filled_p1.feed.items[0].articles[0].title,
        "Needle Recent Story"
    );
    assert_eq!(filled_p1.feed.scan_complete, Some(true));
    let filled_cursor = filled_p1.feed.next_cursor.expect("expected nextCursor");

    let filled_p2 = core
        .official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("needle".into()),
                limit: Some(1),
                cursor: Some(filled_cursor),
                ..Default::default()
            },
            10,
            10,
        )
        .unwrap();
    assert_eq!(filled_p2.feed.items.len(), 1);
    assert_eq!(
        filled_p2.feed.items[0].articles[0].title,
        "Needle Older Story"
    );
    assert_eq!(filled_p2.feed.scan_complete, Some(true));
    assert!(filled_p2.feed.next_cursor.is_none());
}

#[test]
fn feed_search_validates_query_and_accepts_aliases() {
    for raw in [
        r#"{"search":"coffee"}"#,
        r#"{"q":"coffee"}"#,
        r#"{"query":"coffee"}"#,
    ] {
        let parsed: OfficialAccountFeedQuery = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.search.as_deref(), Some("coffee"), "{raw}");
    }

    let (_dir, empty_core, _) = fixture_empty();
    let (_dir2, core, _) = fixture_with_oas();
    for target in [&empty_core, &core] {
        for invalid in [
            "".to_owned(),
            "   ".to_owned(),
            "\u{3000}".to_owned(),
            "a\nb".to_owned(),
            "a\tb".to_owned(),
            "a\0b".to_owned(),
            "x".repeat(257),
        ] {
            let err = target
                .official_accounts_feed(
                    "one",
                    &OfficialAccountFeedQuery {
                        search: Some(invalid.clone()),
                        ..Default::default()
                    },
                )
                .unwrap_err();
            assert!(
                codes::INVALID_REQUEST.is(&err),
                "expected INVALID_REQUEST for {invalid:?}, got {err:?}"
            );
        }
    }

    let empty_res = empty_core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                search: Some("coffee".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(empty_res.items.is_empty());
    assert!(empty_res.next_cursor.is_none());
    assert_eq!(empty_res.scan_complete, Some(true));
}

#[test]
#[ignore = "Manual timing benchmark for 2,500-push large-profile scan; never asserts duration"]
fn feed_search_large_profile_timing_benchmark() {
    use md5::{Digest as _, Md5};
    use std::time::Instant;

    let (_dir, core, _mock) = fixture_with_oas();
    let oas = ["gh_sspai", "gh_keji", "gh_poly", "gh_news"];
    for (idx, oa) in oas.iter().enumerate() {
        let seed_xml = SSPAI_MULTI_ARTICLE_XML.replace("gh_sspai", oa);
        core.apply_sync_command(
            "one",
            &add_msg_cmd(
                49,
                oa,
                "synthetic_self",
                &seed_xml,
                100_000 + idx as u64,
                1_700_000_000 + idx as u32,
            ),
            &format!("oa-bench-seed-{idx}"),
            "live",
        )
        .unwrap();
    }

    let (location, _) = core.profile_location_keys("one").unwrap();
    let mut conn = open_encrypted_db(
        &location.root().join("db_storage/message/biz_message_0.db"),
        &[7; 32],
    );
    let filler_xml = SSPAI_MULTI_ARTICLE_XML.replace("手冲咖啡入门指南", "常规每日精选文章");
    let filler_zstd = zstd::bulk::compress(filler_xml.as_bytes(), 3).unwrap();
    let rare_xml = SSPAI_MULTI_ARTICLE_XML.replace("手冲咖啡入门指南", "稀缺长尾关键词文章");
    let rare_zstd = zstd::bulk::compress(rare_xml.as_bytes(), 3).unwrap();

    // Populate 2,600 Zstd-compressed 3-article pushes across 4 Official Account tables:
    // - push #2500 (from newest) carries the rare term (so a rare-term scan inspects the full
    //   2,500-push budget and parses XML once);
    // - 100 even older pushes remain behind it so scanComplete=false & nextCursor are exercised;
    // - all filler rows carry "常规每日精选" so a common-term search fills limit=20 immediately.
    let total_pushes = 2_600usize;
    let tx = conn.transaction().unwrap();
    for i in 0..total_pushes {
        let oa = oas[i % oas.len()];
        let table = format!("Msg_{:x}", Md5::digest(oa.as_bytes()));
        let create_time = 1_700_010_000i64 + (i as i64) * 60;
        let server_id = 200_000i64 + i as i64;
        let sort_seq = create_time * 1_000;
        let blob: &[u8] = if i == total_pushes - MAX_FEED_SEARCH_SCAN_PUSHES {
            &rare_zstd
        } else {
            &filler_zstd
        };
        tx.execute(
            &format!(
                "INSERT INTO \"{table}\"(server_id,local_type,sort_seq,real_sender_id,\
                 create_time,status,upload_status,download_status,server_seq,origin_source,\
                 source,message_content,compress_content,packed_info_data,\
                 WCDB_CT_message_content,WCDB_CT_source) \
                 SELECT ?1,local_type,?2,real_sender_id,?3,status,upload_status,\
                 download_status,?4,origin_source,source,?5,compress_content,\
                 packed_info_data,4,WCDB_CT_source FROM \"{table}\" LIMIT 1"
            ),
            rusqlite::params![server_id, sort_seq, create_time, server_id, blob],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(conn);

    // Warm up once, then collect 5 timed runs for each workload.
    let run_query = |q: &str| {
        core.official_accounts_feed_scan(
            "one",
            &OfficialAccountFeedQuery {
                search: Some(q.into()),
                limit: Some(20),
                ..Default::default()
            },
            MAX_FEED_SEARCH_SCAN_PUSHES,
            200,
        )
        .unwrap()
    };
    let _ = run_query("绝无仅有的缺失词");

    for (
        label,
        query,
        expected_hits,
        expected_scanned,
        expected_batches,
        expected_parsed,
        expected_complete,
    ) in [
        ("full_2500_miss", "绝无仅有的缺失词", 0, 2_500, 13, 0, false),
        (
            "full_2500_rare_hit",
            "稀缺长尾关键词",
            1,
            2_500,
            13,
            1,
            false,
        ),
        ("common_limit_20", "常规每日精选", 20, 21, 1, 21, true),
    ] {
        let mut samples_ms = Vec::with_capacity(5);
        for _ in 0..5 {
            let start = Instant::now();
            let outcome = run_query(query);
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(outcome.feed.items.len(), expected_hits, "{label}");
            assert_eq!(outcome.scanned_pushes, expected_scanned, "{label}");
            assert_eq!(outcome.batches, expected_batches, "{label}");
            assert_eq!(outcome.xml_parsed, expected_parsed, "{label}");
            assert_eq!(
                outcome.feed.scan_complete,
                Some(expected_complete),
                "{label}"
            );
            samples_ms.push(elapsed_ms);
        }
        samples_ms.sort_by(f64::total_cmp);
        println!(
            "oa_feed_bench label={label} total_pushes={total_pushes} scanned={expected_scanned} \
             batches={expected_batches} xml_parsed={expected_parsed} zstd_blob_bytes={} \
             raw_xml_bytes={} min_ms={:.2} median_ms={:.2} max_ms={:.2}",
            filler_zstd.len(),
            filler_xml.len(),
            samples_ms[0],
            samples_ms[2],
            samples_ms[4],
        );
    }
}
