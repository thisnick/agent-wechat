//! Reading the Official Account article a message links to.
//!
//! The daemon asks WeChat to authorize the address for the account (`geta8key`), fetches
//! the page over HTTPS without running it, and returns Markdown. The authorized address and
//! its headers are credential material for the account's web session: they are used for
//! that one fetch and never returned, logged or stored. Nothing about the article is kept.
use crate::account_network::AccountNetworkPermit;
use crate::article_markdown::ArticlePage;
use crate::Core;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use ts_rs::TS;
use url::Url;
use wechat_error::codes;
use wechat_protocol::transport::{HttpMethod, HttpRequest};
use wechat_protocol::webview_a8key::{
    webview_user_agent, WebA8KeyRequest, WebA8KeyResponse, WebReplyInvalid,
};

/// The only host articles are read from.
const ARTICLE_HOST: &str = "mp.weixin.qq.com";
/// The first page and up to three redirects. The official web view authorizes every hop.
const MAX_HOPS: usize = 4;
/// Article pages carry several megabytes of inline script around a small body.
const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;
const PAGE_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest address an authorization request carries.
const MAX_ADDRESS_BYTES: usize = 8192;
/// Headers the page request sets itself; a reply cannot replace them.
const OWN_HEADERS: [&str; 5] = [
    "host",
    "user-agent",
    "connection",
    "content-length",
    "transfer-encoding",
];

/// An Official Account article as Markdown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageArticle {
    /// The article's address as the message carries it.
    pub url: String,
    /// Article title. Empty when the page has none.
    pub title: String,
    /// Author named on the article. Omitted when the page names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author: Option<String>,
    /// Name of the Official Account that published the article. Omitted when the page
    /// names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_name: Option<String>,
    /// When the article was published, as an RFC 3339 time. Omitted when the page does
    /// not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub published_at: Option<String>,
    /// The article body as Markdown: headings, paragraphs, emphasis, links, lists, quotes,
    /// code blocks, simple tables and images by address. Scripts, styles and embedded
    /// players are left out.
    pub markdown: String,
}

/// An https address on the article host with no port or sign-in part.
fn on_article_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(ARTICLE_HOST)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

/// The page to ask for, from a link a message carries. Links are often stored as `http`.
fn article_address(link: &str) -> Result<Url> {
    let mut url = Url::parse(link)
        .ok()
        .context(codes::ARTICLE_LINK_REQUIRED)?;
    if url.scheme() == "http" {
        url.set_scheme("https")
            .ok()
            .context(codes::ARTICLE_LINK_REQUIRED)?;
    }
    ensure!(
        on_article_host(&url) && url.as_str().len() <= MAX_ADDRESS_BYTES,
        codes::ARTICLE_LINK_REQUIRED
    );
    Ok(url)
}

/// Where a redirect leads. A hop that leaves the article host is refused.
fn redirect_target(from: &Url, location: Option<&str>) -> Result<Url> {
    let target = location
        .and_then(|location| from.join(location).ok())
        .context(codes::ARTICLE_UNAVAILABLE)?;
    ensure!(
        on_article_host(&target) && target.as_str().len() <= MAX_ADDRESS_BYTES,
        codes::ARTICLE_UNAVAILABLE
    );
    Ok(target)
}

/// One authorized page load: where to fetch and what to send.
struct PageGrant {
    reply: WebA8KeyResponse,
    user_agent: String,
}

struct Page {
    status: u16,
    location: Option<String>,
    body: Vec<u8>,
}

impl Core {
    /// Read the Official Account article a saved message links to, as Markdown.
    pub async fn message_article(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<MessageArticle> {
        let (reading, id) = (account.to_owned(), message_id.to_owned());
        let link = self
            .read(account, move |core| core.article_link(&reading, &id))
            .await?;
        let mut target = article_address(&link)?;
        for _ in 0..MAX_HOPS {
            let grant = self.authorize_page(account, &target).await?;
            let page_url = match &grant.reply.full_url {
                Some(full) => Url::parse(full).ok().context(codes::ARTICLE_UNAVAILABLE)?,
                None => target.clone(),
            };
            ensure!(on_article_host(&page_url), codes::ARTICLE_UNAVAILABLE);
            let page = self.fetch_page(account, &page_url, grant).await?;
            match page.status {
                200 => {
                    // Parsing needs no account resource, so it runs outside `read`, which can
                    // hold the account guard and the read permits for its whole closure.
                    let article = tokio::task::spawn_blocking(move || {
                        let html = String::from_utf8_lossy(&page.body);
                        crate::article_markdown::convert(&html).context(codes::ARTICLE_UNAVAILABLE)
                    })
                    .await
                    .context("article conversion stopped")??;
                    let (reading, id) = (account.to_owned(), message_id.to_owned());
                    self.read(account, move |core| {
                        core.ensure_message_not_recalled(&reading, &id)
                    })
                    .await?;
                    return Ok(message_article(link, article));
                }
                301 | 302 | 303 | 307 | 308 => {
                    target = redirect_target(&page_url, page.location.as_deref())?;
                }
                _ => bail!(codes::ARTICLE_UNAVAILABLE),
            }
        }
        bail!(codes::ARTICLE_UNAVAILABLE)
    }

    /// The address of the message's own link card. A Channels card, a quoted card and a
    /// message without a card have no article.
    fn article_link(&self, account: &str, id: &str) -> Result<String> {
        self.ensure_message_not_recalled(account, id)?;
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let message = reader.message(&crate::source_message_id(id)?, own.as_deref())?;
        crate::quotes::message_app(&message)
            .and_then(|app| app.link)
            .filter(|link| link.channels.is_none())
            .and_then(|link| link.card.url)
            .context(codes::ARTICLE_LINK_REQUIRED)
    }

    /// Ask WeChat to authorize one page load, as an interactive account request: it holds
    /// the account guard and session fence, and saves renewed credentials only if nothing
    /// replaced them.
    async fn authorize_page(self: &Arc<Self>, account: &str, target: &Url) -> Result<PageGrant> {
        let request = WebA8KeyRequest::from_chat(target.as_str());
        let granted = self
            .session_request(account, "message_article", |fence| async move {
                let guard = self.lock_account(account).await?;
                let core = self.clone();
                let account = account.to_owned();
                tokio::task::spawn_blocking(move || {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    };
                    let mut state = core.session_state(&account, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account, "desired")?;
                    let reply = permit.transfer(&core, &account, || {
                        core.account_upstream(&account)?
                            .resolve_web_a8key(&mut state, &request)
                    })?;
                    core.save_network_state(
                        &account,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    Ok(PageGrant {
                        reply,
                        user_agent: webview_user_agent(state.device.client_version as u32),
                    })
                })
                .await
                .context("account worker stopped")?
            })
            .await;
        // Only WeChat's answer about this page is an article error. A session that is no
        // longer accepted keeps its own code, so the caller is told to sign in again.
        granted.map_err(|error| {
            let refused = wechat_protocol::ServiceRejected::find(&error)
                .is_some_and(|rejected| rejected.service == wechat_protocol::Service::WebView);
            if refused {
                error.context(codes::ARTICLE_UPSTREAM_REJECTED)
            } else if error.chain().any(|cause| cause.is::<WebReplyInvalid>()) {
                error.context(codes::ARTICLE_UNAVAILABLE)
            } else {
                error
            }
        })
    }

    /// Fetch one page with the reply's headers and the Linux web view's identification.
    /// The transport connects only to public addresses and never follows a redirect.
    async fn fetch_page(
        self: &Arc<Self>,
        account: &str,
        url: &Url,
        grant: PageGrant,
    ) -> Result<Page> {
        let _permit = self.download_permit(account).await?;
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        let mut headers = vec![("User-Agent".to_owned(), grant.user_agent)];
        headers.extend(
            grant
                .reply
                .http_headers
                .into_iter()
                .filter(|header| !OWN_HEADERS.contains(&header.name.to_ascii_lowercase().as_str()))
                .map(|header| (header.name, header.value)),
        );
        let response = http
            .send(HttpRequest {
                method: HttpMethod::Get,
                url: url.clone(),
                headers,
                body: Vec::new(),
                timeout: PAGE_TIMEOUT,
                max_response_bytes: MAX_PAGE_BYTES,
            })
            .await
            // The transport's error can name the authorized address, so it is not kept.
            .map_err(|_| anyhow::anyhow!(codes::ARTICLE_UNAVAILABLE))?;
        Ok(Page {
            status: response.status,
            location: response.header("location").map(str::to_owned),
            body: response.body,
        })
    }
}

fn message_article(url: String, page: ArticlePage) -> MessageArticle {
    MessageArticle {
        url,
        title: page.title.unwrap_or_default(),
        author: page.author,
        account_name: page.account_name,
        published_at: page
            .published_at
            .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
            .map(|time| time.to_rfc3339()),
        markdown: page.markdown,
    }
}

#[cfg(test)]
#[path = "article_tests.rs"]
mod tests;
