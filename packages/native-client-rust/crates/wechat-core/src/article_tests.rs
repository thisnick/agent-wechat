//! Reading an article against a stand-in for WeChat and for the article host. All
//! addresses, keys and page text are synthetic.
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::{add, state};
use crate::upstream::{Upstream, UpstreamKind};
use std::collections::VecDeque;
use std::sync::Mutex;
use wechat_protocol::protobuf as p;
use wechat_protocol::transport::{HttpResponse, HttpTransport, TransportFuture};
use wechat_protocol::webview_a8key::{decode_get_a8key_response, A8KeyRoute, WebHttpHeader};
use wechat_protocol::{AccountState, Service, ServiceRejected};
use wechat_store::Store;

const LINK: &str = "http://mp.weixin.qq.com/s?__biz=synthetic&mid=1&idx=1&sn=abc";
const PAGE: &str = "<html><body><h1 id=\"activity-name\">Synthetic title</h1>\
    <a id=\"js_name\">Synthetic Account</a>\
    <div id=\"js_content\"><p>Synthetic body.</p></div>\
    <script>var ct = \"1767225600\";</script></body></html>";

/// How the stand-in fails an authorization.
#[derive(Clone, Copy)]
enum Failure {
    /// WeChat refuses this page.
    Refused,
    /// Another part of the exchange reports a rejection.
    OtherService,
    /// The reply cannot be read.
    Unreadable,
}

/// Answers `geta8key` by adding a key to the address, and serves queued pages or transport errors.
#[derive(Default)]
struct Web {
    /// Reply with this address instead of the requested one plus a key.
    full_url: Option<String>,
    failure: Option<Failure>,
    authorized: Mutex<Vec<String>>,
    scenes: Mutex<Vec<u32>>,
    pages: Mutex<VecDeque<Result<HttpResponse>>>,
    fetched: Mutex<Vec<HttpRequest>>,
}

struct Pages(Arc<Web>);
impl HttpTransport for Pages {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            self.0.fetched.lock().unwrap().push(request);
            let next = self.0.pages.lock().unwrap().pop_front();
            match next {
                Some(result) => result,
                None => Err(anyhow::anyhow!("no page queued")),
            }
        })
    }
}

struct Account(Arc<Web>);
impl Upstream for Account {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(Pages(self.0.clone())))
    }
    fn resolve_web_a8key(
        &self,
        _: &mut AccountState,
        request: &WebA8KeyRequest,
    ) -> Result<WebA8KeyResponse> {
        assert_eq!(request.reason, 0);
        self.0.scenes.lock().unwrap().push(request.scene);
        self.0.authorized.lock().unwrap().push(request.url.clone());
        match self.0.failure {
            Some(Failure::Refused) => {
                // A reply whose base response carries a refusal.
                let refused = p::message(&[p::bytes(1, &p::int32(1, -3))])?;
                return decode_get_a8key_response(&refused, A8KeyRoute::Mp);
            }
            Some(Failure::OtherService) => {
                return Err(anyhow::Error::new(ServiceRejected {
                    service: Service::Moments,
                    code: -5,
                }));
            }
            Some(Failure::Unreadable) => return decode_get_a8key_response(&[0xff], A8KeyRoute::Mp),
            None => {}
        }
        let header = |name: &str, value: &str| WebHttpHeader {
            name: name.into(),
            value: value.into(),
        };
        Ok(WebA8KeyResponse {
            route: A8KeyRoute::Mp,
            full_url: Some(
                self.0
                    .full_url
                    .clone()
                    .unwrap_or_else(|| format!("{}&key=signed-secret", request.url)),
            ),
            http_headers: vec![
                header("exportkey", "header-secret"),
                header("Host", "other.invalid"),
            ],
            action_code: 7,
            share_url: None,
        })
    }
}

fn page(status: u16, location: Option<&str>, body: &str) -> HttpResponse {
    HttpResponse {
        status,
        headers: location
            .map(|location| ("Location".to_owned(), location.to_owned()))
            .into_iter()
            .collect(),
        body: body.as_bytes().to_vec(),
    }
}

fn link_message(url: &str) -> String {
    format!(
        "<msg><appmsg><title>Card title</title><des>Card text</des><type>5</type>\
         <url>{}</url></appmsg></msg>",
        url.replace('&', "&amp;")
    )
}

/// An account holding one received message, and its ID.
fn fixture(kind: u32, content: &str, web: Web) -> (tempfile::TempDir, Arc<Core>, Arc<Web>, String) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let mut core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    let web = Arc::new(web);
    let shared = Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared).unwrap();
    shared.upstream = Arc::new(Account(web.clone()));
    let command = add(kind, "peer", "synthetic_self", content.as_bytes(), 11, 100);
    core.apply_sync_command("one", &command, "article-fixture", "live")
        .unwrap();
    let listed = core.messages("one", "peer", Some(50), None).unwrap();
    let id = listed["items"][0]["id"].as_str().unwrap().to_owned();
    (temporary, core, web, id)
}

fn queue(web: &Web, pages: impl IntoIterator<Item = HttpResponse>) {
    web.pages.lock().unwrap().extend(pages.into_iter().map(Ok));
}

fn queue_error(web: &Web, error: anyhow::Error) {
    web.pages.lock().unwrap().push_back(Err(error));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_article_is_read_through_an_authorized_redirect() {
    let (_temporary, core, web, id) = fixture(49, &link_message(LINK), Web::default());
    queue(
        &web,
        [page(302, Some("/s/moved?x=1"), ""), page(200, None, PAGE)],
    );
    let article = core.message_article("one", &id).await.unwrap();
    assert_eq!(
        article,
        MessageArticle {
            url: LINK.into(),
            title: "Synthetic title".into(),
            author: None,
            account_name: Some("Synthetic Account".into()),
            published_at: Some("2026-01-01T00:00:00+00:00".into()),
            markdown: "Synthetic body.".into(),
            media: Vec::new(),
        }
    );
    // Empty `media` is omitted from serialized JSON.
    let serialized = serde_json::to_value(&article).unwrap();
    assert!(serialized.get("media").is_none());
    // Each hop is authorized, as https, before it is fetched.
    let https = LINK.replacen("http:", "https:", 1);
    assert_eq!(*web.scenes.lock().unwrap(), [SCENE_CHAT, SCENE_CHAT]);
    assert_eq!(
        *web.authorized.lock().unwrap(),
        [https.clone(), "https://mp.weixin.qq.com/s/moved?x=1".into()]
    );
    let fetched = web.fetched.lock().unwrap();
    assert_eq!(fetched.len(), 2);
    assert_eq!(
        fetched[0].url.as_str(),
        format!("{https}&key=signed-secret")
    );
    let header = |name: &str| {
        fetched[0]
            .headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(header("exportkey"), ["header-secret"]);
    assert!(header("host").is_empty());
    let agent = header("user-agent");
    assert!(agent[0].ends_with("UnifiedPCLinuxWechat(0xf2741d1a) XWEB/25806"));
    // Neither the authorized address nor its header is in what the caller gets.
    let returned = serde_json::to_string(&article).unwrap();
    assert!(!returned.contains("secret") && !returned.contains("key="));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_is_not_an_article_reports_its_factual_reason() {
    use ArticleUnavailableReason as Reason;
    let off_host = "https://other.invalid/s";
    let cases: Vec<(Vec<HttpResponse>, usize, Reason, Option<u16>)> = vec![
        // A redirect that leaves the article host or has no valid target is refused.
        (
            vec![page(302, Some(off_host), "")],
            1,
            Reason::RedirectNotAllowed,
            None,
        ),
        (
            vec![page(302, Some("http://mp.weixin.qq.com/s"), "")],
            1,
            Reason::RedirectNotAllowed,
            None,
        ),
        (
            vec![page(302, Some("https://mp.weixin.qq.com:8443/s"), "")],
            1,
            Reason::RedirectNotAllowed,
            None,
        ),
        (
            vec![page(302, None, "")],
            1,
            Reason::RedirectNotAllowed,
            None,
        ),
        (
            vec![page(302, Some("   "), "")],
            1,
            Reason::RedirectNotAllowed,
            None,
        ),
        // A redirect loop stops after the hop limit.
        (
            (0..9).map(|_| page(302, Some("/s/again"), "")).collect(),
            4,
            Reason::TooManyRedirects,
            None,
        ),
        (
            vec![page(404, None, PAGE)],
            1,
            Reason::HttpStatus,
            Some(404),
        ),
        (
            vec![page(503, None, "<html><body>Busy</body></html>")],
            1,
            Reason::HttpStatus,
            Some(503),
        ),
        (vec![page(999, None, "")], 1, Reason::FetchFailed, None),
        (
            vec![page(
                200,
                None,
                "<html><body>Verify secret-html</body></html>",
            )],
            1,
            Reason::BodyMissing,
            None,
        ),
        (
            vec![page(
                200,
                None,
                r#"<html><body><div id="js_content">  <script>var secret = 1;</script> </div></body></html>"#,
            )],
            1,
            Reason::BodyEmpty,
            None,
        ),
        // The article host could not be reached.
        (Vec::new(), 1, Reason::FetchFailed, None),
    ];
    // One account for every case. The stand-in leaves the account state as it
    // was, so each case only needs empty page, authorization and fetch logs.
    let (_temporary, core, web, id) = fixture(49, &link_message(LINK), Web::default());
    for (pages, fetches, expected_reason, expected_status) in cases {
        web.pages.lock().unwrap().clear();
        web.authorized.lock().unwrap().clear();
        web.fetched.lock().unwrap().clear();
        queue(&web, pages);
        let error = core.message_article("one", &id).await.unwrap_err();
        assert!(codes::ARTICLE_UNAVAILABLE.is(&error), "{error:#}");
        let detail = ArticleUnavailable::find(&error).expect("typed ArticleUnavailable");
        assert_eq!(detail.reason(), expected_reason);
        assert_eq!(detail.upstream_status(), expected_status);
        assert_eq!(web.fetched.lock().unwrap().len(), fetches);
        let rendered = format!("{error:#}");
        assert!(!rendered.contains("secret"), "{rendered}");
        assert!(!rendered.contains("header-secret"), "{rendered}");
        assert!(!rendered.contains("Verify"), "{rendered}");
    }
    // Simulated transport errors map to factual reasons and discard raw error details.
    for (transport_err, expected_reason) in [
        (
            TransportError::DestinationNotAllowed,
            Reason::DestinationNotAllowed,
        ),
        (TransportError::Timeout, Reason::Timeout),
        (TransportError::ResponseTooLarge, Reason::ResponseTooLarge),
        (TransportError::Disconnected, Reason::FetchFailed),
        (TransportError::Interrupted, Reason::FetchFailed),
    ] {
        web.pages.lock().unwrap().clear();
        web.authorized.lock().unwrap().clear();
        web.fetched.lock().unwrap().clear();
        queue_error(
            &web,
            anyhow::Error::new(transport_err).context(
                "https://mp.weixin.qq.com/s?key=signed-secret exportkey=header-secret raw-detail",
            ),
        );
        let error = core.message_article("one", &id).await.unwrap_err();
        assert!(codes::ARTICLE_UNAVAILABLE.is(&error), "{error:#}");
        let detail = ArticleUnavailable::find(&error).expect("typed ArticleUnavailable");
        assert_eq!(detail.reason(), expected_reason);
        assert_eq!(detail.upstream_status(), None);
        let rendered = format!("{error:#}");
        assert_eq!(rendered, "article_unavailable");
        assert_eq!(error.chain().count(), 1);
    }
    // A reply that points away from the article host or is unparseable is not fetched at all.
    for full_url in [
        "https://other.invalid/s?key=k",
        "https://mp.weixin.qq.com.other.invalid/s",
        "://not-a-url",
    ] {
        let web = Web {
            full_url: Some(full_url.into()),
            ..Web::default()
        };
        let (_temporary, core, web, id) = fixture(49, &link_message(LINK), web);
        let error = core.message_article("one", &id).await.unwrap_err();
        assert!(codes::ARTICLE_UNAVAILABLE.is(&error));
        let detail = ArticleUnavailable::find(&error).expect("typed ArticleUnavailable");
        assert_eq!(detail.reason(), Reason::AuthorizationInvalid);
        assert_eq!(detail.upstream_status(), None);
        assert!(web.fetched.lock().unwrap().is_empty());
    }
}

/// Both ways a read can leave the article host: the authorized address and a redirect.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_sent_to_the_blocked_page_notice_says_so() {
    let read = async |full_url: Option<&str>, redirect: Option<&str>| {
        let web = Web {
            full_url: full_url.map(Into::into),
            ..Web::default()
        };
        let (_temporary, core, web, id) = fixture(49, &link_message(LINK), web);
        queue(&web, redirect.map(|to| page(302, Some(to), "")));
        let error = core.message_article("one", &id).await.unwrap_err();
        // The notice itself is never fetched.
        assert_eq!(
            web.fetched.lock().unwrap().len(),
            usize::from(redirect.is_some())
        );
        error
    };
    for notice in [
        "https://weixin110.qq.com/cgi-bin/notice?key=signed-secret",
        "http://weixin110.qq.com/",
        "https://WEIXIN110.QQ.COM/a",
    ] {
        for error in [
            read(Some(notice), None).await,
            read(None, Some(notice)).await,
        ] {
            assert!(codes::ARTICLE_BLOCKED.is(&error), "{notice}: {error:#}");
            assert_eq!(format!("{error:#}"), "article_blocked");
        }
    }
    // Only the host decides, and only that exact host.
    for other in [
        "https://weixin110.qq.com.other.invalid/",
        "https://a.weixin110.qq.com/",
        "https://weixin110.qq.com@other.invalid/",
        "https://other.invalid/?to=https://weixin110.qq.com/",
    ] {
        for error in [read(Some(other), None).await, read(None, Some(other)).await] {
            assert!(codes::ARTICLE_UNAVAILABLE.is(&error), "{other}: {error:#}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn favorites_and_moments_report_a_blocked_page_too() {
    let (_temporary, core, web, _) = fixture(1, "hello", Web::default());
    seed_favorite(&core, 10, 5, Some(&favorite_link_xml(LINK)));
    let escaped = LINK.replace('&', "&amp;");
    let post = format!(
        "<TimelineObject><username>wxid_friend</username><ContentObject><type>3</type>\
         <title>Post title</title><contentUrl>{escaped}</contentUrl>\
         </ContentObject></TimelineObject>"
    );
    seed_moments(&core, &[(1001, &post)]);
    let notice = || page(302, Some("https://weixin110.qq.com/a"), "");
    queue(&web, [notice(), notice()]);
    let favorite = core.favorite_article("one", 10).await.unwrap_err();
    assert!(codes::ARTICLE_BLOCKED.is(&favorite), "{favorite:#}");
    let moment = core.moment_article("one", "1001").await.unwrap_err();
    assert!(codes::ARTICLE_BLOCKED.is(&moment), "{moment:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_without_an_article_link_asks_nothing() {
    let other = link_message("https://example.invalid/post");
    let lookalike = link_message("https://mp.weixin.qq.com.example.invalid/s/a");
    for (kind, content) in [
        (1, "see https://mp.weixin.qq.com/s/abc"),
        (49, other.as_str()),
        (49, lookalike.as_str()),
        (
            49,
            "<msg><appmsg><title>No address</title><type>5</type></appmsg></msg>",
        ),
    ] {
        let (_temporary, core, web, id) = fixture(kind, content, Web::default());
        let error = core.message_article("one", &id).await.unwrap_err();
        assert!(codes::ARTICLE_LINK_REQUIRED.is(&error), "{error:#}");
        assert!(web.authorized.lock().unwrap().is_empty());
        assert!(web.fetched.lock().unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_refusal_of_the_page_is_reported_as_one() {
    let read = async |failure| {
        let web = Web {
            failure: Some(failure),
            ..Web::default()
        };
        let (_temporary, core, web, id) = fixture(49, &link_message(LINK), web);
        let error = core.message_article("one", &id).await.unwrap_err();
        assert!(web.fetched.lock().unwrap().is_empty());
        error
    };
    assert!(codes::ARTICLE_UPSTREAM_REJECTED.is(&read(Failure::Refused).await));
    let unreadable = read(Failure::Unreadable).await;
    assert!(codes::ARTICLE_UNAVAILABLE.is(&unreadable));
    assert_eq!(
        ArticleUnavailable::find(&unreadable).map(ArticleUnavailable::reason),
        Some(ArticleUnavailableReason::AuthorizationInvalid)
    );
    assert_eq!(unreadable.chain().count(), 1);
    // A rejection from elsewhere, such as the session, keeps its own meaning.
    let other = read(Failure::OtherService).await;
    assert!(!codes::ARTICLE_UPSTREAM_REJECTED.is_in(&other));
    assert!(!codes::ARTICLE_UNAVAILABLE.is_in(&other));
    assert!(ServiceRejected::find(&other).is_some());
}

#[test]
fn only_the_article_host_over_https_is_accepted() {
    let accepted = |link: &str| article_address(link).map(String::from).ok();
    assert_eq!(
        accepted("http://mp.weixin.qq.com/s/a?b=1#c").as_deref(),
        Some("https://mp.weixin.qq.com/s/a?b=1#c")
    );
    assert_eq!(
        accepted("HTTPS://MP.WEIXIN.QQ.COM/s/a").as_deref(),
        Some("https://mp.weixin.qq.com/s/a")
    );
    for refused in [
        "",
        "mp.weixin.qq.com/s/a",
        "ftp://mp.weixin.qq.com/s/a",
        "weixin://mp.weixin.qq.com/s/a",
        "https://mp.weixin.qq.com:444/s/a",
        "https://user@mp.weixin.qq.com/s/a",
        "https://open.weixin.qq.com/s/a",
        "https://a.mp.weixin.qq.com/s/a",
        "https://mp.weixin.qq.com.example.invalid/s/a",
        "https://127.0.0.1/s/a",
    ] {
        let error = article_address(refused).unwrap_err();
        assert!(codes::ARTICLE_LINK_REQUIRED.is(&error), "{refused}");
    }
}

fn seed_favorite(core: &Core, id: u32, item_type: i32, xml: Option<&str>) {
    core.ensure_profile_database(
        "one",
        "article-fixture",
        wechat_profile::FAVORITE_DATABASE,
        wechat_profile::apply_initialize_favorites,
    )
    .unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "article-fixture").unwrap();
    let item = wechat_profile::FavoriteItemChange {
        id,
        item_type,
        flag: 0,
        update_time: 10,
        update_seq: 10,
    };
    wechat_profile::apply_favorite_item_page(&location, &keys, &[item], b"i", &options).unwrap();
    if let Some(xml) = xml {
        let detail = wechat_profile::FavoriteDetail {
            id,
            flag: 0,
            update_time: 10,
            update_seq: 10,
            edit_count: 1,
            xml: xml.into(),
        };
        wechat_profile::apply_favorite_details(&location, &keys, &[detail], &options).unwrap();
    }
}

fn seed_moments(core: &Core, posts: &[(u64, &str)]) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "article-fixture").unwrap();
    let rows: Vec<_> = posts
        .iter()
        .map(|(tid, xml)| {
            wechat_profile::stage_moment(
                &wechat_profile::MomentObject {
                    id: *tid,
                    nickname: "Friend".into(),
                    create_time: 1_790_000_000,
                    object_desc: xml.as_bytes().to_vec(),
                    ..Default::default()
                },
                true,
            )
            .unwrap()
        })
        .collect();
    wechat_profile::apply_moments_page(
        &location,
        &keys,
        &wechat_profile::MomentTimeline::Feed,
        0,
        &rows,
        &options,
    )
    .unwrap();
}

fn favorite_link_xml(url: &str) -> String {
    let escaped = url.replace('&', "&amp;");
    format!(
        "<favitem type=\"5\"><weburlitem><pagetitle>Card title</pagetitle>\
         <clean_url>{escaped}</clean_url></weburlitem>\
         <source sourcetype=\"1\"><link>{escaped}</link></source></favitem>"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn favorite_article_reads_link_favorites_with_favorites_scene() {
    let (_temporary, core, web, _) = fixture(1, "hello", Web::default());
    seed_favorite(&core, 10, 5, Some(&favorite_link_xml(LINK)));
    seed_favorite(
        &core,
        11,
        5,
        Some(&favorite_link_xml("https://example.invalid/post")),
    );
    seed_favorite(
        &core,
        12,
        1,
        Some("<favitem type=\"1\"><desc>https://mp.weixin.qq.com/s/abc</desc></favitem>"),
    );
    seed_favorite(&core, 13, 5, None);

    queue(&web, [page(200, None, PAGE)]);
    let article = core.favorite_article("one", 10).await.unwrap();
    assert_eq!(article.url, LINK);
    assert_eq!(article.title, "Synthetic title");
    assert_eq!(article.markdown, "Synthetic body.");
    assert_eq!(*web.scenes.lock().unwrap(), [SCENE_FAVORITES]);

    let missing = core.favorite_article("one", 999).await.unwrap_err();
    assert!(codes::FAVORITE_NOT_FOUND.is(&missing), "{missing:#}");
    for id in [11, 12, 13] {
        let error = core.favorite_article("one", id).await.unwrap_err();
        assert!(codes::ARTICLE_LINK_REQUIRED.is(&error), "{id}: {error:#}");
    }
    assert_eq!(web.authorized.lock().unwrap().len(), 1);
    assert_eq!(web.fetched.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn moment_article_reads_shared_articles_with_moments_scene() {
    let (_temporary, core, web, _) = fixture(1, "hello", Web::default());
    let escaped = LINK.replace('&', "&amp;");
    let article_xml = format!(
        "<TimelineObject><username>wxid_friend</username><ContentObject><type>3</type>\
         <title>Post title</title>\
         <contentUrl>{escaped}&amp;pass_ticket=drop</contentUrl>\
         </ContentObject></TimelineObject>"
    );
    let deleted_xml = format!(
        "<TimelineObject><username>wxid_friend</username><ContentObject><type>3</type>\
         <title>Deleted</title><contentUrl>{escaped}</contentUrl>\
         </ContentObject></TimelineObject>"
    );
    seed_moments(
        &core,
        &[
            (1001, &article_xml),
            (
                1002,
                "<TimelineObject><username>wxid_friend</username><ContentObject><type>3</type>\
                 <title>External</title><contentUrl>https://example.invalid/post</contentUrl>\
                 </ContentObject></TimelineObject>",
            ),
            (
                1003,
                "<TimelineObject><username>wxid_friend</username>\
                 <contentDesc>Text only</contentDesc>\
                 <ContentObject><type>2</type></ContentObject></TimelineObject>",
            ),
            (1004, &deleted_xml),
        ],
    );
    core.store
        .put_runtime("one", "moment-deleted:1004", br#"{"deletedAt":1}"#)
        .unwrap();

    queue(&web, [page(200, None, PAGE)]);
    let article = core.moment_article("one", "1001").await.unwrap();
    assert_eq!(article.url, LINK.replacen("http:", "https:", 1));
    assert_eq!(article.title, "Synthetic title");
    assert_eq!(article.markdown, "Synthetic body.");
    assert_eq!(*web.scenes.lock().unwrap(), [SCENE_MOMENTS]);

    for id in ["1002", "1003"] {
        let error = core.moment_article("one", id).await.unwrap_err();
        assert!(codes::ARTICLE_LINK_REQUIRED.is(&error), "{id}: {error:#}");
    }
    for id in ["9999", "1004"] {
        let error = core.moment_article("one", id).await.unwrap_err();
        assert!(codes::MOMENT_NOT_FOUND.is(&error), "{id}: {error:#}");
    }
    let bad = core
        .moment_article("one", "not-a-number")
        .await
        .unwrap_err();
    assert!(codes::INVALID_MOMENTS_REQUEST.is(&bad), "{bad:#}");
    assert_eq!(web.authorized.lock().unwrap().len(), 1);
    assert_eq!(web.fetched.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn media_only_and_mixed_articles_return_structured_media_without_leaking_secrets() {
    let (_temporary, core, web, id) = fixture(49, &link_message(LINK), Web::default());
    let media_only = r#"<html><body>
        <h1 id="activity-name">Media Only</h1>
        <div id="js_content" style="visibility: hidden; opacity: 0;">
            <iframe class="video_iframe" data-src="https://v.example.invalid/player?vid=demo"></iframe>
            <mpvoice voice_encode_fileid="voice_123" name="Voice clip" play_length="15000"></mpvoice>
        </div>
    </body></html>"#;
    queue(&web, [page(200, None, media_only)]);
    let article = core.message_article("one", &id).await.unwrap();
    assert_eq!(article.title, "Media Only");
    assert!(article.markdown.is_empty());
    assert_eq!(article.media.len(), 2);
    assert_eq!(article.media[0].kind, ArticleMediaKind::Video);
    assert_eq!(article.media[0].source_kind, ArticleMediaSourceKind::Player);
    assert_eq!(
        article.media[0].url.as_deref(),
        Some("https://v.example.invalid/player?vid=demo")
    );
    assert_eq!(article.media[0].media_id.as_deref(), Some("demo"));
    assert_eq!(article.media[1].kind, ArticleMediaKind::Audio);
    assert_eq!(
        article.media[1].source_kind,
        ArticleMediaSourceKind::Reference
    );
    assert_eq!(article.media[1].url, None);
    assert_eq!(article.media[1].media_id.as_deref(), Some("voice_123"));
    assert_eq!(article.media[1].duration_seconds, Some(15));
    let returned = serde_json::to_string(&article).unwrap();
    assert!(!returned.contains("secret") && !returned.contains("key="));
}
