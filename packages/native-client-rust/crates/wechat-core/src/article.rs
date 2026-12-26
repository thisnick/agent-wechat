//! Reading the Official Account article a message, favorite or Moments post links to.
//!
//! The daemon asks WeChat to authorize the address for the account (`geta8key`), fetches
//! the page over HTTPS without running it, and returns Markdown. The authorized address and
//! its headers are credential material for the account's web session: they are used for
//! that one fetch and never returned, logged or stored. Nothing about the article is kept.
use crate::account_network::AccountNetworkPermit;
use crate::article_markdown::{ArticlePage, ArticleParseError};
pub use crate::article_media::{ArticleMedia, ArticleMediaKind, ArticleMediaSourceKind};
use crate::moments_types::MomentShareKind;
use crate::{Core, FavoriteStatus, FavoriteType};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{fmt, sync::Arc, time::Duration};
use ts_rs::TS;
use url::Url;
use wechat_error::codes;
use wechat_protocol::transport::{HttpMethod, HttpRequest, TransportError};
use wechat_protocol::webview_a8key::{
    webview_user_agent, WebA8KeyRequest, WebA8KeyResponse, WebReplyInvalid, SCENE_CHAT,
    SCENE_FAVORITES, SCENE_MOMENTS,
};

/// The only host articles are read from.
const ARTICLE_HOST: &str = "mp.weixin.qq.com";
/// The host of the notice WeChat shows in place of a page it blocks.
const BLOCKED_PAGE_HOST: &str = "weixin110.qq.com";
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

/// Factual reason an Official Account article read failed with `article_unavailable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArticleUnavailableReason {
    /// WeChat's page authorization reply was unreadable or pointed outside `mp.weixin.qq.com`.
    AuthorizationInvalid,
    /// The article host resolved to an address refused by the public-address network policy.
    DestinationNotAllowed,
    /// Fetching the article page exceeded the request timeout.
    Timeout,
    /// The article page exceeded the maximum response size budget.
    ResponseTooLarge,
    /// The HTTP request to fetch the article page failed before a valid response arrived.
    FetchFailed,
    /// A redirect had no valid `Location` header or pointed outside `mp.weixin.qq.com`.
    RedirectNotAllowed,
    /// The page redirected more than the allowed hop limit.
    TooManyRedirects,
    /// The article host answered with a non-200, non-redirect HTTP status code.
    HttpStatus,
    /// The HTTP 200 page contained no `#js_content` article body container.
    BodyMissing,
    /// The HTTP 200 page had `#js_content`, but it contained no readable content.
    BodyEmpty,
}

impl ArticleUnavailableReason {
    /// Stable snake_case identifier for this reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthorizationInvalid => "authorization_invalid",
            Self::DestinationNotAllowed => "destination_not_allowed",
            Self::Timeout => "timeout",
            Self::ResponseTooLarge => "response_too_large",
            Self::FetchFailed => "fetch_failed",
            Self::RedirectNotAllowed => "redirect_not_allowed",
            Self::TooManyRedirects => "too_many_redirects",
            Self::HttpStatus => "http_status",
            Self::BodyMissing => "body_missing",
            Self::BodyEmpty => "body_empty",
        }
    }
}

impl fmt::Display for ArticleUnavailableReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed `article_unavailable` error carrying a factual [`ArticleUnavailableReason`] and, for
/// [`ArticleUnavailableReason::HttpStatus`], the bounded upstream HTTP status (`100..=599`).
///
/// Displays as `article_unavailable` so [`wechat_error::codes::ARTICLE_UNAVAILABLE`] checks keep
/// matching, and never retains authorized URLs, request headers, raw transport errors or page HTML.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArticleUnavailable {
    reason: ArticleUnavailableReason,
    upstream_status: Option<u16>,
}

impl ArticleUnavailable {
    /// Construct an `article_unavailable` error for a factual reason without an upstream status.
    pub const fn new(reason: ArticleUnavailableReason) -> Self {
        Self {
            reason,
            upstream_status: None,
        }
    }

    /// Construct an `article_unavailable` error for a non-200, non-redirect HTTP response status.
    /// Statuses outside `100..=599` fall back to [`ArticleUnavailableReason::FetchFailed`].
    pub const fn http_status(status: u16) -> Self {
        if status >= 100 && status <= 599 {
            Self {
                reason: ArticleUnavailableReason::HttpStatus,
                upstream_status: Some(status),
            }
        } else {
            Self::new(ArticleUnavailableReason::FetchFailed)
        }
    }

    /// The factual failure reason.
    pub const fn reason(self) -> ArticleUnavailableReason {
        self.reason
    }

    /// Upstream HTTP status code (`100..=599`), set only for [`ArticleUnavailableReason::HttpStatus`].
    pub const fn upstream_status(self) -> Option<u16> {
        self.upstream_status
    }

    /// Find an [`ArticleUnavailable`] cause anywhere in `error`'s chain.
    pub fn find(error: &anyhow::Error) -> Option<Self> {
        error
            .chain()
            .find_map(|cause| cause.downcast_ref::<Self>().copied())
    }
}

impl fmt::Display for ArticleUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(codes::ARTICLE_UNAVAILABLE.as_str())
    }
}

impl std::error::Error for ArticleUnavailable {}

fn unavailable(reason: ArticleUnavailableReason) -> anyhow::Error {
    anyhow::Error::new(ArticleUnavailable::new(reason))
}

fn find_transport_error(error: &anyhow::Error) -> Option<TransportError> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<TransportError>().copied())
}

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
    /// players are left out; may be empty for a media-only article (see `media`).
    pub markdown: String,
    /// Visible media items declared in `#js_content` in document order: images, videos,
    /// embedded players and ID-only media references. Omitted when the article has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<_>")]
    pub media: Vec<ArticleMedia>,
}

/// An https address on the article host with no port or sign-in part.
fn on_article_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(ARTICLE_HOST)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

/// The error for an address that leaves the article host: `article_blocked` when it is
/// WeChat's blocked-page notice, otherwise `article_unavailable` with `reason`. The notice
/// itself is never fetched.
fn left_article_host(url: &Url, reason: ArticleUnavailableReason) -> anyhow::Error {
    if url.host_str() == Some(BLOCKED_PAGE_HOST) {
        anyhow::anyhow!(codes::ARTICLE_BLOCKED)
    } else {
        unavailable(reason)
    }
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
        .map(str::trim)
        .filter(|location| !location.is_empty())
        .and_then(|location| from.join(location).ok())
        .ok_or_else(|| unavailable(ArticleUnavailableReason::RedirectNotAllowed))?;
    if !on_article_host(&target) || target.as_str().len() > MAX_ADDRESS_BYTES {
        return Err(left_article_host(
            &target,
            ArticleUnavailableReason::RedirectNotAllowed,
        ));
    }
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
        self.message_article_item(account, message_id, 0).await
    }

    /// Read article `item` (0-based) from a saved message or multi-article Official Account push.
    pub async fn message_article_item(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        item: usize,
    ) -> Result<MessageArticle> {
        let (reading, id) = (account.to_owned(), message_id.to_owned());
        let link = self
            .read(account, move |core| {
                core.article_link_item(&reading, &id, item)
            })
            .await?;
        let article = self
            .read_article(account, link, SCENE_CHAT, "message_article")
            .await?;
        let (reading, id) = (account.to_owned(), message_id.to_owned());
        self.read(account, move |core| {
            core.ensure_message_not_recalled(&reading, &id)
        })
        .await?;
        Ok(article)
    }

    /// Read the Official Account article a saved link favorite points to, as Markdown.
    pub async fn favorite_article(
        self: &Arc<Self>,
        account: &str,
        id: u32,
    ) -> Result<MessageArticle> {
        let favorite = self.favorite(account, id).await?;
        let link = (favorite.summary.status == FavoriteStatus::Complete
            && favorite.summary.favorite_type == FavoriteType::Link)
            .then_some(favorite.link)
            .flatten()
            .and_then(|link| link.url)
            .filter(|url| !url.is_empty())
            .context(codes::ARTICLE_LINK_REQUIRED)?;
        self.read_article(account, link, SCENE_FAVORITES, "favorite_article")
            .await
    }

    /// Read the Official Account article a stored Moments post links to, as Markdown.
    pub async fn moment_article(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<MessageArticle> {
        let parsed_id = crate::moments::parse_id(id)?;
        let reading = account.to_owned();
        let link = self
            .read(account, move |core| {
                core.moment_article_link(&reading, parsed_id)
            })
            .await?;
        self.read_article(account, link, SCENE_MOMENTS, "moment_article")
            .await
    }

    async fn read_article(
        self: &Arc<Self>,
        account: &str,
        link: String,
        scene: u32,
        operation: &'static str,
    ) -> Result<MessageArticle> {
        let mut target = article_address(&link)?;
        for _ in 0..MAX_HOPS {
            let grant = self
                .authorize_page(account, &target, scene, operation)
                .await?;
            let page_url = match &grant.reply.full_url {
                Some(full) => Url::parse(full)
                    .ok()
                    .ok_or_else(|| unavailable(ArticleUnavailableReason::AuthorizationInvalid))?,
                None => target.clone(),
            };
            if !on_article_host(&page_url) || page_url.as_str().len() > MAX_ADDRESS_BYTES {
                return Err(left_article_host(
                    &page_url,
                    ArticleUnavailableReason::AuthorizationInvalid,
                ));
            }
            let page = self.fetch_page(account, &page_url, grant).await?;
            match page.status {
                200 => {
                    // Parsing needs no account resource, so it runs outside `read`, which can
                    // hold the account guard and the read permits for its whole closure.
                    let article = tokio::task::spawn_blocking(move || {
                        let html = String::from_utf8_lossy(&page.body);
                        crate::article_markdown::convert(&html).map_err(|err| {
                            let reason = match err {
                                ArticleParseError::BodyMissing => {
                                    ArticleUnavailableReason::BodyMissing
                                }
                                ArticleParseError::BodyEmpty => ArticleUnavailableReason::BodyEmpty,
                            };
                            unavailable(reason)
                        })
                    })
                    .await
                    .context("article conversion stopped")??;
                    return Ok(message_article(link, article));
                }
                301 | 302 | 303 | 307 | 308 => {
                    target = redirect_target(&page_url, page.location.as_deref())?;
                }
                status => return Err(anyhow::Error::new(ArticleUnavailable::http_status(status))),
            }
        }
        Err(unavailable(ArticleUnavailableReason::TooManyRedirects))
    }

    /// The address of item `item` (0-based) in a multi-article Official Account push, or of the
    /// message's own link card when `item == 0`. A Channels card, a quoted card and a message
    /// without a card have no article.
    fn article_link_item(&self, account: &str, id: &str, item: usize) -> Result<String> {
        self.ensure_message_not_recalled(account, id)?;
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let message = reader.message(&crate::source_message_id(id)?, own.as_deref())?;
        let app = crate::quotes::message_app(&message).context(codes::ARTICLE_LINK_REQUIRED)?;
        if let Some(crate::MessageSummary::OfficialAccountArticles { items, .. }) = &app.summary {
            let entry = items.get(item).context(codes::ARTICLE_ITEM_NOT_FOUND)?;
            return entry.url.clone().context(codes::ARTICLE_LINK_REQUIRED);
        }
        ensure!(item == 0, codes::ARTICLE_ITEM_NOT_FOUND);
        app.link
            .filter(|link| link.channels.is_none())
            .and_then(|link| link.card.url)
            .context(codes::ARTICLE_LINK_REQUIRED)
    }

    /// The address of a stored Moments post's shared article or link.
    pub(crate) fn moment_article_link(&self, account: &str, id: u64) -> Result<String> {
        ensure!(
            !self.is_moment_deleted(account, id)?,
            codes::MOMENT_NOT_FOUND
        );
        let reader = self.profile_reader_owned(account)?;
        let post = reader.moment(id)?.context(codes::MOMENT_NOT_FOUND)?;
        let own = self.profile_username(account)?;
        let cards = crate::moments_view::cards(&reader, [(id, &post)])?;
        let moment =
            crate::moments_view::moment(&post, cards.get(&id), None, None, None, own.as_deref());
        let share = moment.share.context(codes::ARTICLE_LINK_REQUIRED)?;
        ensure!(
            matches!(share.kind, MomentShareKind::Article | MomentShareKind::Link),
            codes::ARTICLE_LINK_REQUIRED
        );
        share
            .url
            .filter(|url| !url.is_empty())
            .context(codes::ARTICLE_LINK_REQUIRED)
    }

    /// Ask WeChat to authorize one page load, as an interactive account request: it holds
    /// the account guard and session fence, and saves renewed credentials only if nothing
    /// replaced them.
    async fn authorize_page(
        self: &Arc<Self>,
        account: &str,
        target: &Url,
        scene: u32,
        operation: &'static str,
    ) -> Result<PageGrant> {
        let request = a8key_request(target, scene);
        let granted = self
            .session_request(account, operation, |fence| async move {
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
                // Discard the underlying reply error so wire or address details never escape.
                unavailable(ArticleUnavailableReason::AuthorizationInvalid)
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
            // The transport's error can name the authorized address or headers, so it is
            // mapped to a closed factual reason and discarded.
            .map_err(|error| {
                let reason = match find_transport_error(&error) {
                    Some(TransportError::DestinationNotAllowed) => {
                        ArticleUnavailableReason::DestinationNotAllowed
                    }
                    Some(TransportError::Timeout) => ArticleUnavailableReason::Timeout,
                    Some(TransportError::ResponseTooLarge) => {
                        ArticleUnavailableReason::ResponseTooLarge
                    }
                    _ => ArticleUnavailableReason::FetchFailed,
                };
                unavailable(reason)
            })?;
        Ok(Page {
            status: response.status,
            location: response.header("location").map(str::to_owned),
            body: response.body,
        })
    }
}

fn a8key_request(target: &Url, scene: u32) -> WebA8KeyRequest {
    match scene {
        SCENE_CHAT => WebA8KeyRequest::from_chat(target.as_str()),
        SCENE_MOMENTS => WebA8KeyRequest::from_moments(target.as_str()),
        SCENE_FAVORITES => WebA8KeyRequest::from_favorites(target.as_str()),
        _ => {
            let mut request = WebA8KeyRequest::from_chat(target.as_str());
            request.scene = scene;
            request
        }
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
        media: page.media,
    }
}

#[cfg(test)]
#[path = "article_tests.rs"]
mod tests;
