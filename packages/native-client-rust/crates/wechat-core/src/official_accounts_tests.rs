use super::*;
use crate::upstream::{Upstream, UpstreamKind};
use std::collections::VecDeque;
use std::sync::Mutex;
use wechat_protocol::official_accounts::{
    BizAttrEntry, BizAttrSyncReply, SubscribeMsgItem, SubscribeMsgReadAction, SubscribeMsgReply,
};
use wechat_protocol::transport::{HttpRequest, HttpResponse, HttpTransport, TransportFuture};
use wechat_protocol::webview_a8key::{A8KeyRoute, WebA8KeyRequest, WebA8KeyResponse};
use wechat_protocol::{protobuf as p, AccountState};
use wechat_store::Store;

#[derive(Default)]
struct MockState {
    attr_replies: Mutex<VecDeque<Result<BizAttrSyncReply>>>,
    notice_replies: Mutex<VecDeque<Result<SubscribeMsgReply>>>,
    contact_rpc_replies: Mutex<VecDeque<Result<Vec<u8>>>>,
    seen_contact_rpcs: Mutex<Vec<wechat_protocol::ContactRpc>>,
    contact_lookup_replies: Mutex<VecDeque<Result<Vec<u8>>>>,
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
    fn official_account_notices(
        &self,
        _: &mut AccountState,
        _: &str,
        _: SubscribeMsgReadAction,
    ) -> Result<SubscribeMsgReply> {
        self.0
            .notice_replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(anyhow::anyhow!("no mock subscribemsg queued")))
    }
    fn contact_rpc_raw(
        &self,
        _: &mut AccountState,
        request: &wechat_protocol::ContactRpc,
    ) -> Result<Vec<u8>> {
        self.0
            .seen_contact_rpcs
            .lock()
            .unwrap()
            .push(request.clone());
        self.0
            .contact_rpc_replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(anyhow::anyhow!("no mock contact_rpc queued")))
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, _: &[String]) -> Result<Vec<u8>> {
        self.0
            .contact_lookup_replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(anyhow::anyhow!("no mock lookup_contacts_raw queued")))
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

async fn wait_contact_op(core: &Core, id: &str) -> wechat_store::Operation {
    for _ in 0..200 {
        let op = core.store.operation("one", id).unwrap();
        if matches!(op.state.as_str(), "succeeded" | "failed" | "needs_review") {
            return op;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for operation {id}");
}

#[tokio::test(flavor = "multi_thread")]
async fn search_follow_unfollow_and_star_official_accounts() {
    let (_dir, core, mock) = fixture();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();

    // 1. Search returns verified OA profile with sealed targetRef (never raw @stranger/ticket).
    let customized = p::message(&[p::uint(1, 0), p::bytes(2, br#"{"ServiceType":1}"#)]).unwrap();
    let search_raw = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::bytes(1, b"v3_abc@stranger")),
        p::bytes(3, &p::bytes(1, b"Demo OA")),
        p::bytes(10, b"Brief"),
        p::uint(12, 24),
        p::bytes(13, b"Org"),
        p::bytes(24, &customized),
        p::bytes(26, b"demo-oa"),
        p::bytes(30, b"v4_tkt@stranger"),
    ])
    .unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(search_raw));
    let found = core
        .search_official_account("one", "demo-oa")
        .await
        .unwrap();
    assert_eq!(found.display_name, "Demo OA");
    assert_eq!(found.kind, OfficialAccountKind::Service);
    assert!(found.verified);
    assert!(!found.followed);
    let target_ref = found.target_ref.expect("sealed targetRef");
    assert!(!target_ref.contains("stranger"));
    assert!(!target_ref.contains("v4_tkt"));

    // 2. Follow using sealed targetRef submits CGI 137 OpCode=1 Scene=3 and returns canonical gh_ ID.
    let follow_reply =
        p::message(&[p::bytes(1, &p::int32(1, 0)), p::bytes(2, b"gh_demo")]).unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(follow_reply));
    let op = core
        .follow_official_account(
            "one",
            crate::FollowOfficialAccountRequest {
                id: None,
                target_ref: Some(target_ref),
            },
            "follow-key-1",
        )
        .await
        .unwrap();
    let done = wait_contact_op(&core, &op.id).await;
    assert_eq!(done.state, "succeeded", "{}", done.result);
    assert_eq!(done.result["accountId"], "gh_demo");
    assert_eq!(done.result["profileProjection"], "awaiting_contact_sync");

    // 3. Star a followed OA (gh_news) projects flag bit 0x40 immediately.
    let raw_record = p::message(&[
        p::bytes(1, &p::bytes(1, b"gh_news")),
        p::bytes(2, &p::bytes(1, b"Daily News")),
        p::bytes(3, &p::bytes(1, b"DN")),
        p::bytes(4, &p::bytes(1, b"DailyNews")),
        p::uint(5, 0),
        p::bytes(6, &p::buffer(b"")),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 3),
        p::uint(9, 0),
        p::bytes(10, &p::bytes(1, b"")),
        p::bytes(11, &p::bytes(1, b"")),
        p::bytes(12, &p::bytes(1, b"")),
        p::uint(13, 0),
        p::uint(14, 0),
    ])
    .unwrap();
    let lookup_raw = p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::uint(2, 1),
        p::bytes(3, &raw_record),
        p::uint(4, 0),
    ])
    .unwrap();
    mock.contact_lookup_replies
        .lock()
        .unwrap()
        .push_back(Ok(lookup_raw));
    let oplog_ok = p::message(&[
        p::int32(1, 0),
        p::bytes(
            2,
            &p::message(&[p::uint(1, 1), p::bytes(2, &p::varint(0)), p::bytes(3, b"")]).unwrap(),
        ),
    ])
    .unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(oplog_ok.clone()));
    let star_op = core
        .set_official_account_starred("one", "gh_news", true, "star-key-1")
        .await
        .unwrap();
    let star_done = wait_contact_op(&core, &star_op.id).await;
    assert_eq!(star_done.state, "succeeded", "{}", star_done.result);
    assert!(core.official_account("one", "gh_news").unwrap().starred);

    // 4. Unfollow gh_news sends CGI 681 opcode 4.
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(oplog_ok));
    let unfollow_op = core
        .unfollow_official_account("one", "gh_news", "unfollow-key-1")
        .await
        .unwrap();
    let unfollow_done = wait_contact_op(&core, &unfollow_op.id).await;
    assert_eq!(unfollow_done.state, "succeeded", "{}", unfollow_done.result);
    assert_eq!(unfollow_done.result["peerId"], "gh_news");

    // 5. Reject folding an Official Account while allowing pin/mute target admission.
    let fold_err = core
        .check_group_target(
            "one",
            &wechat_protocol::GroupMutation::Fold {
                thread_id: "gh_news".into(),
                folded: true,
            },
        )
        .unwrap_err();
    assert!(codes::ORDINARY_CONTACT_REQUIRED.is(&fold_err));
    assert!(core
        .check_group_target(
            "one",
            &wechat_protocol::GroupMutation::Mute {
                thread_id: "gh_news".into(),
                muted: true,
            },
        )
        .is_ok());
    // Seed a session row via an incoming message so thread_exists("gh_news") is true for Pin.
    let session_cmd = add_msg_cmd(1, "gh_news", "synthetic_self", "Hello", 9901, 1_735_000_900);
    core.apply_sync_command("one", &session_cmd, "oa-pin-session", "live")
        .unwrap();
    assert!(core
        .check_group_target(
            "one",
            &wechat_protocol::GroupMutation::Pin {
                thread_id: "gh_news".into(),
                pinned: true,
            },
        )
        .is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_gh_follow_already_followed_noop_and_stranger_filter() {
    let (_dir, core, mock) = fixture();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();

    // Direct gh_* follow uses Scene=33, already-followed direct follow is a no-op,
    // and bare "gh_" or "@stranger" echo never leaks into public operation result.
    let stranger_echo = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, b"v3_leak@stranger"),
    ])
    .unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(stranger_echo));
    let direct_op = core
        .follow_official_account(
            "one",
            crate::FollowOfficialAccountRequest {
                id: Some("gh_direct_only".into()),
                target_ref: None,
            },
            "follow-direct-1",
        )
        .await
        .unwrap();
    let direct_done = wait_contact_op(&core, &direct_op.id).await;
    assert_eq!(direct_done.state, "succeeded", "{}", direct_done.result);
    assert_eq!(direct_done.result["accountId"], "gh_direct_only");

    // Already-followed OA succeeds without an upstream RPC.
    let noop_op = core
        .follow_official_account(
            "one",
            crate::FollowOfficialAccountRequest {
                id: Some("weixin".into()),
                target_ref: None,
            },
            "follow-already-1",
        )
        .await
        .unwrap();
    let noop_done = wait_contact_op(&core, &noop_op.id).await;
    assert_eq!(noop_done.state, "succeeded", "{}", noop_done.result);
    assert_eq!(noop_done.result["changed"], false);
    assert_eq!(noop_done.result["relationship"], "followed");

    // Bare "gh_" is rejected.
    let bare_err = core
        .follow_official_account_rpc(
            "one",
            Some("gh_"),
            None,
            &crate::sync_projection::encrypted_roundtrip::state(),
        )
        .err()
        .expect("bare gh_ should fail");
    assert!(codes::INVALID_OFFICIAL_ACCOUNT.is(&bare_err));
}

#[tokio::test(flavor = "multi_thread")]
async fn target_ref_already_followed_skips_rpc_and_contact_sync_settles_follow() {
    let (_dir, core, mock) = fixture();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();

    // 1. Search matching an already-followed OA ("dailynews" -> gh_news):
    // following with that targetRef skips CGI 137 completely.
    let existing_search = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::bytes(1, b"v3_existing@stranger")),
        p::bytes(3, &p::bytes(1, b"Daily News")),
        p::uint(12, 24),
        p::bytes(16, b"dailynews"),
        p::bytes(30, b"v4_existing@stranger"),
    ])
    .unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(existing_search));
    let found_existing = core
        .search_official_account("one", "dailynews")
        .await
        .unwrap();
    assert!(found_existing.followed);
    let rpcs_before = mock.seen_contact_rpcs.lock().unwrap().len();
    let noop_ref_op = core
        .follow_official_account(
            "one",
            crate::FollowOfficialAccountRequest {
                id: None,
                target_ref: found_existing.target_ref,
            },
            "follow-existing-ref-1",
        )
        .await
        .unwrap();
    let noop_ref_done = wait_contact_op(&core, &noop_ref_op.id).await;
    assert_eq!(noop_ref_done.state, "succeeded", "{}", noop_ref_done.result);
    assert_eq!(noop_ref_done.result["changed"], false);
    assert_eq!(noop_ref_done.result["relationship"], "followed");
    assert_eq!(noop_ref_done.result["accountId"], "gh_news");
    assert_eq!(mock.seen_contact_rpcs.lock().unwrap().len(), rpcs_before);

    // 2. Follow with canonical username in CGI 137 reply settles via contact sync.
    let follow_ok = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, b"gh_settled_direct"),
    ])
    .unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(follow_ok));
    let op1 = core
        .follow_official_account(
            "one",
            crate::FollowOfficialAccountRequest {
                id: Some("gh_settled_direct".into()),
                target_ref: None,
            },
            "follow-settle-1",
        )
        .await
        .unwrap();
    let pending1 = wait_contact_op(&core, &op1.id).await;
    assert_eq!(
        pending1.result["profileProjection"],
        "awaiting_contact_sync"
    );
    core.settle_contact_relationship("one", "gh_settled_direct", true, "rcpt-1")
        .unwrap();
    let settled1 = core.store.operation("one", &op1.id).unwrap();
    assert_eq!(settled1.result["relationship"], "followed");
    assert_eq!(settled1.result["profileProjection"], "complete");
    assert_eq!(settled1.result["accountId"], "gh_settled_direct");

    // 3. Follow by targetRef where CGI 137 omits canonical username settles through
    // encrypt_username (@stranger) lookup in contact.db once ModContact projects.
    let anon_search = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::bytes(1, b"v3_settle_anon@stranger")),
        p::bytes(3, &p::bytes(1, b"Anon OA")),
        p::uint(12, 24),
        p::bytes(16, b"anonoa"),
        p::bytes(30, b"v4_settle_anon@stranger"),
    ])
    .unwrap();
    let follow_no_username = p::message(&[p::bytes(1, &p::int32(1, 0))]).unwrap();
    {
        let mut q = mock.contact_rpc_replies.lock().unwrap();
        q.push_back(Ok(anon_search));
        q.push_back(Ok(follow_no_username));
    }
    let found_anon = core.search_official_account("one", "anonoa").await.unwrap();
    let op2 = core
        .follow_official_account(
            "one",
            crate::FollowOfficialAccountRequest {
                id: None,
                target_ref: found_anon.target_ref,
            },
            "follow-settle-anon-1",
        )
        .await
        .unwrap();
    let pending2 = wait_contact_op(&core, &op2.id).await;
    assert_eq!(
        pending2.result["profileProjection"],
        "awaiting_contact_sync"
    );
    assert!(pending2.result["accountId"].is_null());

    let (location, _) = core.profile_location_keys("one").unwrap();
    let conn =
        rusqlite::Connection::open(location.root().join("db_storage/contact/contact.db")).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(conn.handle(), [7u8; 32].as_ptr().cast(), 32) },
        0
    );
    conn.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (20,'gh_settled_anon',1,'anonoa','v3_settle_anon@stranger',3,0,24,'','','','Anon OA',\
          'AO','AnonOA','','','',0,0,'',X'',0)",
        [],
    )
    .unwrap();
    drop(conn);

    core.settle_contact_relationship("one", "gh_settled_anon", true, "rcpt-2")
        .unwrap();
    let settled2 = core.store.operation("one", &op2.id).unwrap();
    assert_eq!(settled2.result["relationship"], "followed");
    assert_eq!(settled2.result["profileProjection"], "complete");
    assert_eq!(settled2.result["accountId"], "gh_settled_anon");
    assert_eq!(settled2.result["peerId"], "gh_settled_anon");
}

#[tokio::test(flavor = "multi_thread")]
async fn official_account_target_ref_security_and_search_errors() {
    let (_dir, core, mock) = fixture();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();

    // Non-OA search match (verify_flag == 0) maps to OFFICIAL_ACCOUNT_NOT_FOUND.
    let person_raw = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::bytes(1, b"v3_person@stranger")),
        p::bytes(3, &p::bytes(1, b"Regular Person")),
        p::uint(12, 0),
        p::bytes(30, b"v4_person@stranger"),
    ])
    .unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(person_raw));
    let err = core
        .search_official_account("one", "regular-person")
        .await
        .unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_NOT_FOUND.is(&err));

    // Ret = -4 maps to OFFICIAL_ACCOUNT_NOT_FOUND.
    let not_found_raw = p::message(&[p::bytes(1, &p::int32(1, -4))]).unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(not_found_raw));
    let err = core
        .search_official_account("one", "missing-oa")
        .await
        .unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_NOT_FOUND.is(&err));

    // Mint a valid targetRef, then verify tamper, wrong account, session rotation, and logout epoch.
    let search_raw = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::bytes(1, b"v3_sec@stranger")),
        p::bytes(3, &p::bytes(1, b"Sec OA")),
        p::uint(12, 24),
        p::bytes(30, b"v4_sec@stranger"),
    ])
    .unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(search_raw));
    let found = core.search_official_account("one", "sec-oa").await.unwrap();
    let target_ref = found.target_ref.expect("targetRef");

    // Ret = -13 preserves AUTH_REQUIRED rather than OFFICIAL_ACCOUNT_UPSTREAM_REJECTED.
    let auth_raw = p::message(&[p::bytes(1, &p::int32(1, -13))]).unwrap();
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(auth_raw));
    let err = core
        .search_official_account("one", "session-expired-oa")
        .await
        .unwrap_err();
    assert!(codes::AUTH_REQUIRED.is(&err));

    let mut state = crate::sync_projection::encrypted_roundtrip::state();
    state.session_key = vec![1; 16];

    // Malformed / tampered ref -> OFFICIAL_ACCOUNT_TARGET_INVALID.
    let err = core
        .follow_official_account_rpc("one", None, Some("not-valid-base64!!!"), &state)
        .err()
        .expect("tampered ref should fail");
    assert!(codes::OFFICIAL_ACCOUNT_TARGET_INVALID.is(&err));

    // Wrong account cannot open account "one"'s sealed ref.
    core.store.create_account("two").unwrap();
    let err = core
        .follow_official_account_rpc("two", None, Some(&target_ref), &state)
        .err()
        .expect("wrong account should fail");
    assert!(codes::OFFICIAL_ACCOUNT_TARGET_INVALID.is(&err));

    // Session key rotation invalidates with OFFICIAL_ACCOUNT_TARGET_STALE.
    let mut rotated = state.clone();
    rotated.session_key = vec![2; 16];
    let err = core
        .follow_official_account_rpc("one", None, Some(&target_ref), &rotated)
        .err()
        .expect("rotated session should fail");
    assert!(codes::OFFICIAL_ACCOUNT_TARGET_STALE.is(&err));

    // Logout epoch bump invalidates with OFFICIAL_ACCOUNT_TARGET_STALE.
    core.store
        .put_runtime("one", "logout-epoch", b"epoch-2")
        .unwrap();
    let err = core
        .follow_official_account_rpc("one", None, Some(&target_ref), &state)
        .err()
        .expect("logout epoch should fail");
    assert!(codes::OFFICIAL_ACCOUNT_TARGET_STALE.is(&err));

    // Pinning an OA whose ModContact omits optional fields 82/83 builds a valid pin request.
    let oa_raw = p::message(&[
        p::bytes(1, &p::bytes(1, b"gh_news")),
        p::bytes(2, &p::bytes(1, b"Daily News")),
        p::bytes(3, &p::bytes(1, b"DN")),
        p::bytes(4, &p::bytes(1, b"DailyNews")),
        p::uint(5, 0),
        p::bytes(6, &p::buffer(b"")),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 3),
        p::uint(9, 0),
        p::bytes(10, &p::bytes(1, b"")),
        p::bytes(11, &p::bytes(1, b"")),
        p::bytes(12, &p::bytes(1, b"")),
        p::uint(13, 0),
        p::uint(14, 0),
    ])
    .unwrap();
    let oa_record = wechat_protocol::ContactRecord {
        username: "gh_news".into(),
        nickname: Some("Daily News".into()),
        remark: None,
        alias: Some("dailynews".into()),
        large_avatar_url: None,
        small_avatar_url: None,
        raw: oa_raw,
    };
    let requests = wechat_protocol::contact_pinning_requests(&oa_record, true).unwrap();
    assert!(!requests.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn official_account_menu_click_and_notices_read_only() {
    let (_dir, core, mock) = fixture();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();

    // 1. Read saved custom menu tree from contact.db.
    let menu = core.official_account_menu("one", "gh_news").unwrap();
    assert_eq!(menu.account_id, "gh_news");
    assert!(menu.has_menu);
    assert_eq!(menu.buttons.len(), 2);
    assert_eq!(menu.buttons[0].name, "Help");
    assert_eq!(menu.buttons[0].key.as_deref(), Some("k_help"));
    assert_eq!(menu.buttons[1].sub_items.len(), 1);
    assert_eq!(
        menu.buttons[1].sub_items[0].url.as_deref(),
        Some("https://example.com")
    );
    let err = core
        .official_account_menu("one", "wxid_friend")
        .unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_NOT_FOUND.is(&err));

    // 2. Click menu button via CGI 359 with idempotency reuse & conflict detection.
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(p::message(&[p::bytes(1, &p::int32(1, 0))]).unwrap()));
    let op = core
        .click_official_account_menu(
            "one",
            "gh_news",
            crate::OfficialAccountMenuClickRequest {
                button_id: 10,
                key: "k_help".into(),
            },
            "click-key-1",
        )
        .await
        .unwrap();
    let done = wait_contact_op(&core, &op.id).await;
    assert_eq!(done.state, "succeeded", "{}", done.result);
    assert_eq!(done.result["accountId"], "gh_news");
    assert_eq!(done.result["buttonId"], 10);
    assert_eq!(done.result["key"], "k_help");
    assert_eq!(done.result["profileProjection"], "not_applicable");
    let events = core.store.events("one", 0, 100).unwrap();
    assert!(
        !events.iter().any(|e| e.kind == "friend_request.updated"),
        "menu click must not emit friend_request.updated: {events:?}"
    );

    // Replaying the same idempotency key with the same body returns the original operation without a second RPC.
    let replayed = core
        .click_official_account_menu(
            "one",
            "gh_news",
            crate::OfficialAccountMenuClickRequest {
                button_id: 10,
                key: "k_help".into(),
            },
            "click-key-1",
        )
        .await
        .unwrap();
    assert_eq!(replayed.id, op.id);
    assert_eq!(mock.seen_contact_rpcs.lock().unwrap().len(), 1);

    // Reusing the same idempotency key with a different button fails with IDEMPOTENCY_CONFLICT.
    let conflict = core
        .click_official_account_menu(
            "one",
            "gh_news",
            crate::OfficialAccountMenuClickRequest {
                button_id: 11,
                key: "k_other".into(),
            },
            "click-key-1",
        )
        .await
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is(&conflict));

    // 3. Read-only notices query returns decoded templates and preserves AUTH_REQUIRED on Ret = -13.
    mock.notice_replies
        .lock()
        .unwrap()
        .push_back(Ok(SubscribeMsgReply {
            is_open: true,
            wording: Some("Receive updates".into()),
            account_name: Some("Daily News".into()),
            account_icon_url: Some("https://img/i1".into()),
            notify_switch_status: Some(1),
            items: vec![SubscribeMsgItem {
                template_id: "tpl_1".into(),
                title: "Breaking alert".into(),
                setting_status: 1,
                is_open: true,
                is_ban: false,
            }],
        }));
    let notices = core
        .official_account_notices("one", "gh_news")
        .await
        .unwrap();
    assert!(notices.is_open);
    assert_eq!(notices.wording.as_deref(), Some("Receive updates"));
    assert_eq!(notices.items.len(), 1);
    assert_eq!(notices.items[0].template_id, "tpl_1");

    mock.notice_replies
        .lock()
        .unwrap()
        .push_back(Err(anyhow::Error::new(
            wechat_protocol::ServiceRejected::new(wechat_protocol::Service::Biz, -13),
        )));
    let auth_err = core
        .official_account_notices("one", "gh_news")
        .await
        .unwrap_err();
    assert!(codes::AUTH_REQUIRED.is(&auth_err));
}

#[tokio::test(flavor = "multi_thread")]
async fn official_account_menu_click_and_notices_error_paths() {
    let (_dir, core, mock) = fixture();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .put_runtime(
            "one",
            "validated-generation",
            core.ownership_generation.as_bytes(),
        )
        .unwrap();

    // Seed an unfollowed Official Account row (flag = 2, bit 1 clear) and confirm
    // menu clicks reject it with OFFICIAL_ACCOUNT_NOT_FOUND.
    let (location, _) = core.profile_location_keys("one").unwrap();
    let conn =
        rusqlite::Connection::open(location.root().join("db_storage/contact/contact.db")).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(conn.handle(), [7u8; 32].as_ptr().cast(), 32) },
        0
    );
    conn.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO contact(id,username,local_type,alias,encrypt_username,flag,delete_flag,\
         verify_flag,remark,remark_quan_pin,remark_pin_yin_initial,nick_name,pin_yin_initial,\
         quan_pin,big_head_url,small_head_url,head_img_md5,chat_room_notify,is_in_chat_room,\
         description,extra_buffer,chat_room_type) VALUES \
         (13,'gh_unfollowed',1,'oldoa','',2,0,24,'','','','Old OA','OO','OldOA',\
          '','','',0,0,'',X'',0)",
        [],
    )
    .unwrap();
    drop(conn);
    let unfollowed_err = core
        .click_official_account_menu(
            "one",
            "gh_unfollowed",
            crate::OfficialAccountMenuClickRequest {
                button_id: 1,
                key: "k_help".into(),
            },
            "click-unfollowed-1",
        )
        .await
        .unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_NOT_FOUND.is_in(&unfollowed_err));

    // Clicking a non-existent button ID, mismatched key, or non-click (view) button fails with INVALID_REQUEST.
    for (bad_id, bad_key, idem) in [
        (999, "k_help", "click-missing-id"),
        (10, "wrong_key", "click-wrong-key"),
        (21, "k_help", "click-view-button"),
    ] {
        let err = core
            .click_official_account_menu(
                "one",
                "gh_news",
                crate::OfficialAccountMenuClickRequest {
                    button_id: bad_id,
                    key: bad_key.into(),
                },
                idem,
            )
            .await
            .unwrap_err();
        assert!(
            codes::INVALID_REQUEST.is_in(&err),
            "expected INVALID_REQUEST for ({bad_id}, {bad_key}): {err}"
        );
    }

    // Malformed CGI 359 wire reply transitions operation to needs_review (never silently succeeds).
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(vec![0xff, 0xff, 0xff]));
    let bad_op = core
        .click_official_account_menu(
            "one",
            "gh_news",
            crate::OfficialAccountMenuClickRequest {
                button_id: 10,
                key: "k_help".into(),
            },
            "click-bad-wire",
        )
        .await
        .unwrap();
    let bad_done = wait_contact_op(&core, &bad_op.id).await;
    assert_eq!(bad_done.state, "needs_review", "{}", bad_done.result);

    // Non-session CGI 359 rejection (Ret = -1) records rejected failure with serviceCode.
    mock.contact_rpc_replies
        .lock()
        .unwrap()
        .push_back(Ok(p::message(&[p::bytes(1, &p::int32(1, -1))]).unwrap()));
    let rej_op = core
        .click_official_account_menu(
            "one",
            "gh_news",
            crate::OfficialAccountMenuClickRequest {
                button_id: 10,
                key: "k_help".into(),
            },
            "click-rejected",
        )
        .await
        .unwrap();
    let rej_done = wait_contact_op(&core, &rej_op.id).await;
    assert_eq!(rej_done.state, "failed", "{}", rej_done.result);
    assert_eq!(rej_done.result["remoteOutcome"], "rejected");
    assert_eq!(rej_done.result["serviceCode"], -1);

    // Notices error mapping: wrapped BizReplyInvalid, non-session ServiceRejected, unknown OA.
    mock.notice_replies
        .lock()
        .unwrap()
        .push_back(Err(anyhow::Error::new(
            wechat_protocol::official_accounts::BizReplyInvalid,
        )
        .context("wrapped_by_exchange")));
    let invalid_err = core
        .official_account_notices("one", "gh_news")
        .await
        .unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_REPLY_INVALID.is_in(&invalid_err));

    mock.notice_replies
        .lock()
        .unwrap()
        .push_back(Err(anyhow::Error::new(
            wechat_protocol::ServiceRejected::new(wechat_protocol::Service::Biz, -4),
        )));
    let rejected_err = core
        .official_account_notices("one", "gh_news")
        .await
        .unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_UPSTREAM_REJECTED.is_in(&rejected_err));

    let missing_err = core
        .official_account_notices("one", "wxid_friend")
        .await
        .unwrap_err();
    assert!(codes::OFFICIAL_ACCOUNT_NOT_FOUND.is_in(&missing_err));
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
