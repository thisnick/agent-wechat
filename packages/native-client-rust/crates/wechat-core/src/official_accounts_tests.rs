use super::*;
use crate::upstream::{Upstream, UpstreamKind};
use std::collections::VecDeque;
use std::sync::Mutex;
use wechat_protocol::official_accounts::{BizAttrEntry, BizAttrSyncReply};
use wechat_protocol::transport::{HttpRequest, HttpResponse, HttpTransport, TransportFuture};
use wechat_protocol::webview_a8key::{A8KeyRoute, WebA8KeyRequest, WebA8KeyResponse};
use wechat_protocol::{protobuf as p, AccountState};
use wechat_store::Store;

#[derive(Default)]
struct MockState {
    attr_replies: Mutex<VecDeque<Result<BizAttrSyncReply>>>,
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
    fn sync_official_account_attributes(
        &self,
        _: &mut AccountState,
        _: &str,
        _: &[u8],
    ) -> Result<BizAttrSyncReply> {
        self.0
            .attr_replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(anyhow::anyhow!("no mock bizattrsync queued")))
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

fn fixture() -> (tempfile::TempDir, Arc<Core>, Arc<MockState>) {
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

    // Seed two followed Official Accounts (one gh_ subscription, one non-gh_ verified system service)
    // plus one ordinary friend in contact.db.
    let (location, _) = core.profile_location_keys("one").unwrap();
    let conn =
        rusqlite::Connection::open(location.root().join("db_storage/contact/contact.db")).unwrap();
    assert_eq!(
        unsafe {
            rusqlite::ffi::sqlite3_key(conn.handle(), state.database_password.as_ptr().cast(), 32)
        },
        0
    );
    conn.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    let mut extra = Vec::new();
    extra.extend_from_slice(&[0x22, 0x0c]);
    extra.extend_from_slice(b"Daily briefs");
    extra.extend_from_slice(&[0x4a, 0x0d]);
    extra.extend_from_slice(b"Verified Corp");
    let menu_json = r#"{"ServiceType":0,"MMBizMenu":{"button_list":[{"id":"10","name":"Help","type":1,"key":"k_help"},{"id":"20","name":"More","type":0,"sub_button_list":[{"id":"21","name":"Site","type":2,"value":"https://example.com"}]}]}}"#;
    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (10,'gh_news',1,'dailynews','',3,0,24,'','','','Daily News','DN','DailyNews',\
          'https://img/b1','https://img/s1','',0,0,'',?1,0),\
         (11,'weixin',1,'weixin','',67,0,56,'','','','WeChat Team','WT','WeChatTeam',\
          'https://img/b2','https://img/s2','',0,0,'',?1,0),\
         (12,'wxid_friend',1,'bob','',3,0,0,'','','','Bob','B','Bob',\
          '','','',0,0,'',X'',0)",
        [&extra],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO biz_info(id,username,type,accept_type,child_type,home_url,version,\
         sync_version,external_info,brand_info,brand_icon_url,brand_list,brand_flag,\
         belong,ext_buffer) VALUES \
         (10,'gh_news',0,0,0,'',0,'',?1,'','https://img/i1','',0,'',X''),\
         (11,'weixin',1,0,0,'',0,'','{\"ServiceType\":1}','','https://img/i2','',0,'',X'')",
        [menu_json],
    )
    .unwrap();
    drop(conn);
    (dir, core, mock)
}

#[tokio::test(flavor = "multi_thread")]
async fn list_get_and_refresh_official_accounts() {
    let (_dir, core, mock) = fixture();

    // 1. List all followed official accounts (starred first: weixin, then gh_news).
    let list = core
        .official_accounts("one", &OfficialAccountsQuery::default())
        .unwrap();
    assert_eq!(list.total, 2);
    assert_eq!(list.items[0].id, "weixin");
    assert_eq!(list.items[0].kind, OfficialAccountKind::Service);
    assert!(list.items[0].starred);
    assert_eq!(list.items[1].id, "gh_news");
    assert_eq!(list.items[1].kind, OfficialAccountKind::Subscription);
    assert!(list.items[1].has_menu);
    assert_eq!(list.items[1].menu_item_count, 3);
    assert_eq!(list.items[1].signature.as_deref(), Some("Daily briefs"));
    assert_eq!(list.items[1].verify_info.as_deref(), Some("Verified Corp"));

    // Filter by kind and query.
    let subs = core
        .official_accounts(
            "one",
            &OfficialAccountsQuery {
                kind: Some(OfficialAccountKind::Subscription),
                q: Some("daily".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(subs.total, 1);
    assert_eq!(subs.items[0].id, "gh_news");

    // Get or refresh on a personal contact fails with OFFICIAL_ACCOUNT_NOT_FOUND.
    let err = core.official_account("one", "wxid_friend").unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_NOT_FOUND.is(&err));
    let err = core
        .refresh_official_account("one", "wxid_friend")
        .await
        .unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_NOT_FOUND.is(&err));
    // Mini Program (@app) and other @-domain IDs are rejected before upstream.
    let err = core
        .refresh_official_account("one", "gh_0123456789ab@app")
        .await
        .unwrap_err();
    assert!(codes::INVALID_OFFICIAL_ACCOUNT.is(&err));

    let events_before = core.store.events("one", 0, 200).unwrap().len();
    // 2. Refresh updates contact + biz_info in place, extracts ServiceType from
    // ExternalInfo JSON when top-level ServiceType is absent, and emits contact.updated.
    mock.attr_replies
        .lock()
        .unwrap()
        .push_back(Ok(BizAttrSyncReply {
            last_attr_version: b"v2".to_vec(),
            attributes: vec![
                BizAttrEntry {
                    key: "NickName".into(),
                    value: "Daily News 24/7".into(),
                },
                BizAttrEntry {
                    key: "Signature".into(),
                    value: "Refreshed intro".into(),
                },
                BizAttrEntry {
                    key: "ExternalInfo".into(),
                    value: r#"{"ServiceType":1}"#.into(),
                },
            ],
        }));
    let refreshed = core
        .refresh_official_account("one", "gh_news")
        .await
        .unwrap();
    assert_eq!(refreshed.display_name, "Daily News 24/7");
    assert_eq!(refreshed.signature.as_deref(), Some("Refreshed intro"));
    assert_eq!(refreshed.kind, OfficialAccountKind::Service);
    assert_eq!(refreshed.sync_version.as_deref(), Some("djI="));
    assert!(refreshed.followed);
    assert_eq!(
        core.official_account("one", "gh_news")
            .unwrap()
            .display_name,
        "Daily News 24/7"
    );
    let events_after = core.store.events("one", 0, 200).unwrap();
    assert!(
        events_after.len() > events_before
            && events_after
                .iter()
                .any(|e| e.kind == "contact.updated" && e.data["contactId"] == "gh_news"),
        "expected contact.updated event for gh_news"
    );

    // 3. Session rejection (Ret = -13) surfaces AUTH_REQUIRED rather than upstream_rejected.
    mock.attr_replies
        .lock()
        .unwrap()
        .push_back(Err(anyhow::Error::new(
            wechat_protocol::ServiceRejected::new(wechat_protocol::Service::Biz, -13),
        )));
    let err = core
        .refresh_official_account("one", "gh_news")
        .await
        .unwrap_err();
    assert!(
        codes::AUTH_REQUIRED.is(&err),
        "expected AUTH_REQUIRED for Ret=-13, got: {err:?}"
    );
    assert!(!codes::OFFICIAL_ACCOUNT_UPSTREAM_REJECTED.is(&err));
}

#[tokio::test(flavor = "multi_thread")]
async fn feed_pagination_and_secondary_article_read() {
    let (_dir, core, mock) = fixture();

    // Multi-article push appears in feed and supports --item 1 article read.
    let push_xml = r#"<msg><appmsg>
        <title>Cover Story</title>
        <type>5</type>
        <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=10&amp;idx=1&amp;sn=one</url>
        <sourcedisplayname>Daily News 24/7</sourcedisplayname>
        <mmreader>
            <publisher><username>gh_news</username><nickname>Daily News 24/7</nickname></publisher>
            <category count="2">
                <item>
                    <title>Cover Story</title>
                    <digest>First summary</digest>
                    <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=10&amp;idx=1&amp;sn=one</url>
                    <cover>https://mmbiz.qpic.cn/c1</cover>
                </item>
                <item>
                    <title>Second Story</title>
                    <digest>Second summary</digest>
                    <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=10&amp;idx=2&amp;sn=two</url>
                    <cover>https://mmbiz.qpic.cn/c2</cover>
                </item>
            </category>
        </mmreader>
    </appmsg></msg>"#;
    let cmd = add_msg_cmd(
        49,
        "gh_news",
        "synthetic_self",
        push_xml,
        9001,
        1_735_000_100,
    );
    core.apply_sync_command("one", &cmd, "oa-feed-seed", "live")
        .unwrap();

    let feed = core
        .official_accounts_feed("one", &OfficialAccountFeedQuery::default())
        .unwrap();
    assert_eq!(feed.items.len(), 1);
    let push = &feed.items[0];
    assert_eq!(push.account_id, "gh_news");
    assert_eq!(push.articles.len(), 2);
    assert_eq!(push.articles[1].title, "Second Story");

    // Read item 1 (secondary article).
    mock.http_pages.lock().unwrap().push_back(Ok(HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: br#"<html><body><h1 id="activity-name">Second Story</h1>
            <div id="js_content"><p>Body of second article.</p></div></body></html>"#
            .to_vec(),
    }));
    let second = core
        .message_article_item("one", &push.message_id, 1)
        .await
        .unwrap();
    assert_eq!(second.title, "Second Story");
    assert!(second.markdown.contains("Body of second article."));
    assert!(mock.seen_urls.lock().unwrap()[0].contains("idx=2"));

    // Out-of-range item index returns ARTICLE_ITEM_NOT_FOUND.
    let err = core
        .message_article_item("one", &push.message_id, 5)
        .await
        .unwrap_err();
    assert!(codes::ARTICLE_ITEM_NOT_FOUND.is(&err));

    // 4. Add a second push from the other followed OA and verify cursor pagination.
    let newer_xml = r#"<msg><appmsg>
        <title>Security Notice</title>
        <type>5</type>
        <url>https://mp.weixin.qq.com/s?__biz=b&amp;mid=20&amp;idx=1&amp;sn=three</url>
        <mmreader>
            <category count="1">
                <item>
                    <title>Security Notice</title>
                    <url>https://mp.weixin.qq.com/s?__biz=b&amp;mid=20&amp;idx=1&amp;sn=three</url>
                </item>
            </category>
        </mmreader>
    </appmsg></msg>"#;
    let newer_cmd = add_msg_cmd(
        49,
        "weixin",
        "synthetic_self",
        newer_xml,
        9002,
        1_735_000_200,
    );
    core.apply_sync_command("one", &newer_cmd, "oa-feed-seed-2", "live")
        .unwrap();

    let page1 = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                limit: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(page1.items.len(), 1);
    assert_eq!(page1.items[0].account_id, "weixin");
    let cursor = page1.next_cursor.expect("expected next cursor for page 2");

    // A newer push arriving before page 2 must not invalidate or drift the keyset cursor.
    let newest_cmd = add_msg_cmd(
        49,
        "weixin",
        "synthetic_self",
        newer_xml,
        9003,
        1_735_000_300,
    );
    core.apply_sync_command("one", &newest_cmd, "oa-feed-seed-3", "live")
        .unwrap();

    let page2 = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                limit: Some(1),
                cursor: Some(cursor),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].account_id, "gh_news");
    assert!(page2.next_cursor.is_none());

    // Malformed cursor fails with INVALID_CURSOR.
    let bad = core
        .official_accounts_feed(
            "one",
            &OfficialAccountFeedQuery {
                cursor: Some("not-a-valid-cursor!".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(codes::INVALID_CURSOR.is(&bad));
}

#[test]
fn feed_excludes_push_with_pending_recall() {
    let (_dir, core, _mock) = fixture();
    let push_xml = r#"<msg><appmsg>
        <title>Daily Briefing</title>
        <type>5</type>
        <url>https://mp.weixin.qq.com/s?__biz=b&amp;mid=30&amp;idx=1&amp;sn=brief</url>
        <mmreader>
            <category count="1">
                <item>
                    <title>Daily Briefing</title>
                    <url>https://mp.weixin.qq.com/s?__biz=b&amp;mid=30&amp;idx=1&amp;sn=brief</url>
                </item>
            </category>
        </mmreader>
    </appmsg></msg>"#;
    for (seq, (peer, sid, ts)) in [
        ("gh_news", 9101, 1_735_001_100),
        ("weixin", 9102, 1_735_001_200),
        ("weixin", 9103, 1_735_001_300),
    ]
    .into_iter()
    .enumerate()
    {
        let cmd = add_msg_cmd(49, peer, "synthetic_self", push_xml, sid, ts);
        core.apply_sync_command("one", &cmd, &format!("oa-recall-seed-{seq}"), "live")
            .unwrap();
    }

    let before = core
        .official_accounts_feed("one", &OfficialAccountFeedQuery::default())
        .unwrap();
    assert_eq!(before.items.len(), 3);
    let recalled_message_id = before.items[1].message_id.clone();

    // A recall still pending projection leaves the profile row as a type-49
    // article message; observe_profile_recall must hide that push from the feed
    // while keeping the other pushes intact.
    core.store
        .record_recall(
            "one",
            "weixin",
            "9102",
            None,
            None,
            Some(1_735_001_250),
            "sync",
        )
        .unwrap();
    assert_eq!(core.store.pending_recall_projections("one").unwrap(), 1);

    let after = core
        .official_accounts_feed("one", &OfficialAccountFeedQuery::default())
        .unwrap();
    assert_eq!(after.items.len(), 2);
    assert!(
        after
            .items
            .iter()
            .all(|item| item.message_id != recalled_message_id),
        "recalled push 9102 should be excluded from the feed"
    );
    assert_eq!(after.items[0].account_id, "weixin");
    assert_eq!(after.items[1].account_id, "gh_news");
}
