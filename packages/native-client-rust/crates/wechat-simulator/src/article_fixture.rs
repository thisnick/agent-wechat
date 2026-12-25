//! Synthetic Official Account articles for scenes and journeys.
//!
//! The hub reads an article as it does from WeChat: it asks the upstream to authorize the
//! link, fetches the page and converts it to Markdown. Here the upstream authorizes without
//! any network, and the page comes from this file, so the hub's own converter produces the
//! Markdown a client shows. Every address, name and sentence is made up. The pictures are
//! addresses on a reserved `.invalid` host that no network serves; a scene supplies them.
use anyhow::{bail, Result};
use wechat_protocol::transport::{HttpRequest, HttpResponse, HttpTransport, TransportFuture};
use wechat_protocol::webview_a8key::{A8KeyRoute, WebA8KeyRequest, WebA8KeyResponse};
use wechat_protocol::{Service, ServiceRejected};

/// The host the hub reads articles from.
const HOST: &str = "mp.weixin.qq.com";
/// A link whose page holds the article below.
const READABLE: &str = "/s/simulator-article";
/// A second readable article for multi-article Official Account pushes (`--item 1`).
const READABLE_SECOND: &str = "/s/simulator-article-2";
/// A link whose page has no article body, as a removed article's page has none.
const REMOVED: &str = "/s/simulator-removed";
/// A link the upstream refuses to authorize.
const REFUSED: &str = "/s/simulator-refused";
/// The host the article's pictures name.
const PICTURES: &str = "https://pictures.simulator.invalid/article";

/// A link card the simulator can deliver.
#[derive(Clone, Copy)]
pub(crate) enum Link {
    /// An article that can be read.
    Article,
    /// An article whose page no longer has a body.
    Removed,
    /// An article WeChat refuses to open for the account.
    Refused,
    /// A link to another site, which is never read as an article.
    OtherSite,
}

impl Link {
    /// The link card's XML, as `sender` sends it.
    pub(crate) fn xml(self, sender: &str) -> String {
        let (title, text, url) = match self {
            Self::Article => (
                "Five quiet trails for an autumn weekend",
                "Routes, travel times and what to pack.",
                format!("http://{HOST}{READABLE}"),
            ),
            Self::Removed => (
                "Summer timetable changes",
                "This article has since been removed.",
                format!("http://{HOST}{REMOVED}"),
            ),
            Self::Refused => (
                "Members-only trail notes",
                "WeChat does not open this page for the account.",
                format!("http://{HOST}{REFUSED}"),
            ),
            Self::OtherSite => (
                "Trail conditions this week",
                "A page on another site.",
                "https://trails.simulator.invalid/conditions".to_owned(),
            ),
        };
        format!(
            "<msg><appmsg appid=\"\" sdkver=\"0\"><title>{title}</title><des>{text}</des>\
             <type>5</type><url>{url}</url><appattach><totallen>0</totallen></appattach>\
             <extinfo></extinfo></appmsg><fromusername>{sender}</fromusername></msg>"
        )
    }
}

/// Authorize a page load: every article link but the refused one, with no key to add.
pub(crate) fn authorize(request: &WebA8KeyRequest) -> Result<WebA8KeyResponse> {
    if request.url.ends_with(REFUSED) {
        return Err(anyhow::Error::new(ServiceRejected {
            service: Service::WebView,
            code: -1,
        }));
    }
    Ok(WebA8KeyResponse {
        route: A8KeyRoute::Mp,
        full_url: None,
        http_headers: Vec::new(),
        action_code: 7,
        share_url: None,
    })
}

/// Serves the synthetic article pages and Mini Program package, and nothing else.
pub(crate) struct Pages;

impl HttpTransport for Pages {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            if request.url.host_str() == Some(crate::miniprogram_fixture::HOST) {
                let package = crate::miniprogram_fixture::download(request.url.path());
                return Ok(HttpResponse {
                    status: if package.is_some() { 200 } else { 404 },
                    headers: Vec::new(),
                    body: package.unwrap_or_default(),
                });
            }
            if request.url.host_str() != Some(HOST) {
                bail!("the simulator serves only its synthetic pages and packages");
            }
            let is_seeded_moment_article = request.url.path() == "/s"
                && request
                    .url
                    .query_pairs()
                    .any(|(key, value)| key == "sn" && value == "article1");
            let (status, body) = if request.url.path() == READABLE || is_seeded_moment_article {
                (200, article_page())
            } else if request.url.path() == READABLE_SECOND {
                (200, SECOND_ARTICLE_PAGE.to_owned())
            } else if request.url.path() == REMOVED {
                (200, REMOVED_PAGE.to_owned())
            } else {
                (404, String::new())
            };
            Ok(HttpResponse {
                status,
                headers: Vec::new(),
                body: body.into_bytes(),
            })
        })
    }
}

const REMOVED_PAGE: &str = "<html><body><div class=\"weui-msg\">\
    <p>This content has been removed by its author.</p></div></body></html>";

const SECOND_ARTICLE_PAGE: &str = r#"<!DOCTYPE html>
<html><head><meta property="og:title" content="Packing for ridge fog" /></head>
<body>
<h1 id="activity-name">Packing for ridge fog</h1>
<span id="js_author_name">Chen Mei</span>
<a id="js_name">Harbour Hiking Club</a>
<div id="js_content"><section>
<p>Coastal fog can roll across the upper ridge in less than ten minutes, dropping visibility
to a few metres even after a bright start at the pier.</p>
<h2>Essential checklist</h2>
<ul><li>A windproof shell and dry mid-layer</li><li>Spare headlamp batteries</li><li>Offline trail map and whistle</li></ul>
</section></div>
<script>var create_time = "1700001200";</script>
</body></html>"#;

fn article_page() -> String {
    ARTICLE_PAGE.replace("{PICTURES}", PICTURES)
}

/// The page shape the article editor writes: the title, account and author in their own
/// elements, the body in `#js_content`, and the publish time in a script variable.
const ARTICLE_PAGE: &str = r#"<!DOCTYPE html>
<html><head><meta property="og:title" content="Five quiet trails for an autumn weekend" /></head>
<body>
<h1 id="activity-name">Five quiet trails for an autumn weekend</h1>
<span id="js_author_name">Lin Wei</span>
<a id="js_name">Harbour Hiking Club</a>
<div id="js_content"><section>
<p><img data-src="{PICTURES}/ridge.png" alt="Morning light on the ridge path" /></p>
<p>The first cold mornings are the best time to walk the hills behind the harbour. These
five routes stay quiet even on a holiday, and each one starts within reach of a bus stop.</p>
<h2>Before you set out</h2>
<p>Check the forecast the evening before, <strong>carry more water than you expect to
drink</strong> and tell someone <em>which route</em> you chose. The club keeps an up-to-date
<a href="https://trails.simulator.invalid/conditions">list of trail conditions</a>.</p>
<ul><li>Two litres of water for each walker</li><li>A wind shell, even on a clear day
<ul><li>and a dry layer for the summit</li></ul></li><li>A paper copy of the map</li></ul>
<h2>The routes</h2>
<table><tbody>
<tr><td>Route</td><td>Distance</td><td>Time</td></tr>
<tr><td>Lighthouse loop</td><td>6 km</td><td>2 h</td></tr>
<tr><td>Reservoir ridge</td><td>11 km</td><td>4 h</td></tr>
<tr><td>Old tea road</td><td>14 km</td><td>5 h 30 min</td></tr>
</tbody></table>
<h3>Lighthouse loop</h3>
<p>An easy circuit along the cliff top.<br />Start from the ferry pier and keep the sea on
your left.</p>
<ol><li>Follow the paved lane to the old signal station.</li><li>Take the stone steps down
to the lighthouse.</li><li>Return along the fishermen's path.</li></ol>
<blockquote><p>We met nobody for the last hour, only a pair of kites over the bay.</p>
<p>A club member, last October</p></blockquote>
<h3>Reservoir ridge</h3>
<p><img data-src="{PICTURES}/reservoir.png" alt="The reservoir from the second summit" /></p>
<p>The ridge has no shade and no water. Members who log their walks can paste this into the
club's tracker, where <code>pace</code> is minutes for each kilometre:</p>
<pre data-lang="python"><code>def finish_time(distance_km, pace=22):</code>
<code>    minutes = distance_km * pace</code>
<code>    return f"{minutes // 60} h {minutes % 60} min"</code></pre>
<hr />
<p>Send your own route notes to the club and we will add them to the next list.</p>
<script type="text/javascript">document.write("<p>never shown</p>");</script>
</section></div>
<script type="text/javascript">var ct = "1699920000";</script>
</body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn fetch(url: &str) -> HttpResponse {
        let request = HttpRequest {
            method: wechat_protocol::transport::HttpMethod::Get,
            url: url.parse().unwrap(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: std::time::Duration::from_secs(1),
            max_response_bytes: 1 << 20,
        };
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(Pages.send(request))
            .unwrap()
    }

    #[test]
    fn only_the_readable_link_serves_an_article_body() {
        let page = fetch(&format!("https://{HOST}{READABLE}"));
        let html = String::from_utf8(page.body).unwrap();
        assert_eq!(page.status, 200);
        assert!(html.contains("id=\"js_content\""));
        assert!(html.contains("https://pictures.simulator.invalid/article/ridge.png"));
        assert!(!html.contains("{PICTURES}"));
        let moment_page = fetch(&format!(
            "https://{HOST}/s?__biz=sim&mid=1&idx=1&sn=article1"
        ));
        assert_eq!(moment_page.status, 200);
        assert!(String::from_utf8(moment_page.body)
            .unwrap()
            .contains("id=\"js_content\""));
        let removed = fetch(&format!("https://{HOST}{REMOVED}"));
        assert_eq!(removed.status, 200);
        assert!(!String::from_utf8(removed.body)
            .unwrap()
            .contains("js_content"));
        assert_eq!(fetch(&format!("https://{HOST}/s/other")).status, 404);
    }

    #[test]
    fn the_refused_link_is_refused_as_a_web_page_authorization() {
        let ask =
            |path: &str| authorize(&WebA8KeyRequest::from_chat(format!("https://{HOST}{path}")));
        assert!(ask(READABLE).unwrap().full_url.is_none());
        let refused = ask(REFUSED).unwrap_err();
        let rejected = ServiceRejected::find(&refused).unwrap();
        assert_eq!(rejected.service, Service::WebView);
    }

    #[test]
    fn link_cards_name_the_pages_the_simulator_serves() {
        assert!(Link::Article
            .xml("sim_mei")
            .contains(&format!("<url>http://{HOST}{READABLE}</url>")));
        assert!(Link::Removed.xml("sim_mei").contains(REMOVED));
        assert!(Link::Refused.xml("sim_mei").contains(REFUSED));
        assert!(!Link::OtherSite.xml("sim_mei").contains(HOST));
    }
}
