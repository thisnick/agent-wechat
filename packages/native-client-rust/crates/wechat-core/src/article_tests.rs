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

/// Answers `geta8key` by adding a key to the address, and serves queued pages.
#[derive(Default)]
struct Web {
    /// Reply with this address instead of the requested one plus a key.
    full_url: Option<String>,
    failure: Option<Failure>,
    authorized: Mutex<Vec<String>>,
    pages: Mutex<VecDeque<HttpResponse>>,
    fetched: Mutex<Vec<HttpRequest>>,
}

struct Pages(Arc<Web>);
impl HttpTransport for Pages {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            self.0.fetched.lock().unwrap().push(request);
            let next = self.0.pages.lock().unwrap().pop_front();
            next.context("no page queued")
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
        assert_eq!((request.scene, request.reason), (1, 0));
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
    web.pages.lock().unwrap().extend(pages);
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
        }
    );
    // Each hop is authorized, as https, before it is fetched.
    let https = LINK.replacen("http:", "https:", 1);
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
async fn a_page_that_is_not_an_article_is_unavailable() {
    let off_host = "https://other.invalid/s";
    let cases: Vec<(Vec<HttpResponse>, usize)> = vec![
        // A redirect that leaves the article host is not followed.
        (vec![page(302, Some(off_host), "")], 1),
        (vec![page(302, Some("http://mp.weixin.qq.com/s"), "")], 1),
        (
            vec![page(302, Some("https://mp.weixin.qq.com:8443/s"), "")],
            1,
        ),
        (vec![page(302, None, "")], 1),
        // A redirect loop stops after the hop limit.
        ((0..9).map(|_| page(302, Some("/s/again"), "")).collect(), 4),
        (vec![page(404, None, PAGE)], 1),
        (vec![page(200, None, "<html><body>Verify</body></html>")], 1),
        // The article host could not be reached.
        (Vec::new(), 1),
    ];
    // One account for every case. The stand-in leaves the account state as it
    // was, so each case only needs empty page, authorization and fetch logs.
    let (_temporary, core, web, id) = fixture(49, &link_message(LINK), Web::default());
    for (pages, fetches) in cases {
        web.pages.lock().unwrap().clear();
        web.authorized.lock().unwrap().clear();
        web.fetched.lock().unwrap().clear();
        queue(&web, pages);
        let error = core.message_article("one", &id).await.unwrap_err();
        assert!(codes::ARTICLE_UNAVAILABLE.is(&error), "{error:#}");
        assert_eq!(web.fetched.lock().unwrap().len(), fetches);
        assert!(!format!("{error:#}").contains("secret"));
    }
    // A reply that points away from the article host is not fetched at all.
    for full_url in [
        "https://other.invalid/s?key=k",
        "https://mp.weixin.qq.com.other.invalid/s",
    ] {
        let web = Web {
            full_url: Some(full_url.into()),
            ..Web::default()
        };
        let (_temporary, core, web, id) = fixture(49, &link_message(LINK), web);
        let error = core.message_article("one", &id).await.unwrap_err();
        assert!(codes::ARTICLE_UNAVAILABLE.is(&error));
        assert!(web.fetched.lock().unwrap().is_empty());
    }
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
    assert!(codes::ARTICLE_UNAVAILABLE.is(&read(Failure::Unreadable).await));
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
