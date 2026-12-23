//! Web page authorization (`geta8key` family).
//!
//! Before WeChat loads a web address for the signed-in account, it asks one of five
//! `*geta8key` CGIs to authorize it. The reply carries the address to load and request
//! headers to send with it. Route selection, the open constants and the browser
//! identification string follow WeChat for Linux 4.1.13.26.
//!
//! The reply is credential material for the account's web session: `Debug` output never
//! includes it, and a caller should not hand it to anything outside the process that asked.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
};
use anyhow::{bail, ensure, Result};
use std::fmt;

const MAX_URL_BYTES: usize = 8192;
const MAX_HEADERS: usize = 64;
const MAX_HEADER_NAME_BYTES: usize = 256;
const MAX_HEADER_BYTES: usize = 8192;
const DEFAULT_LANGUAGE: &str = "zh_CN";

/// Operation code for opening a page. Every route sends it.
const OP_OPEN: u64 = 2;
/// Reason for a first load of a page.
pub const REASON_OPEN: u32 = 0;
/// Reason that selects the minor-mode CGI.
pub const REASON_MINOR: u32 = 5;
/// Scene of a link opened from a chat message.
pub const SCENE_CHAT: u32 = 1;
/// Scene of a link opened from Moments.
pub const SCENE_MOMENTS: u32 = 2;
/// Scene of a link opened from Favorites.
pub const SCENE_FAVORITES: u32 = 14;

const MP_HOSTS: [&str; 3] = [
    "mp.weixin.qq.com",
    "open.weixin.qq.com",
    "mp.weixinbridge.com",
];
const WECHAT_DOMAINS: [&str; 5] = [
    "qq.com",
    "wechat.com",
    "tenpay.com",
    "url.cn",
    "wechatpay.cn",
];

/// Which authorization CGI serves an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum A8KeyRoute {
    /// Minor-mode pages (`minor-geta8key`, CGI 812).
    Minor,
    /// Official Account and Open Platform pages (`mp-geta8key`, CGI 238).
    Mp,
    /// WeChat Pay pages (`pay-geta8key`, CGI 835).
    Pay,
    /// Other WeChat, QQ and Tenpay domains (`geta8key`, CGI 233).
    WeChat,
    /// Every other address (`3rd-geta8key`, CGI 226).
    ThirdParty,
}

impl A8KeyRoute {
    /// Numeric CGI ID of this route.
    pub fn cgi_id(self) -> u16 {
        match self {
            Self::Minor => 812,
            Self::Mp => 238,
            Self::Pay => 835,
            Self::WeChat => 233,
            Self::ThirdParty => 226,
        }
    }

    /// CGI path of this route.
    pub fn path(self) -> &'static str {
        match self {
            Self::Minor => "/cgi-bin/micromsg-bin/minor-geta8key",
            Self::Mp => "/cgi-bin/micromsg-bin/mp-geta8key",
            Self::Pay => "/cgi-bin/micromsg-bin/pay-geta8key",
            Self::WeChat => "/cgi-bin/micromsg-bin/geta8key",
            Self::ThirdParty => "/cgi-bin/micromsg-bin/3rd-geta8key",
        }
    }
}

fn checked_url(raw: &str) -> Result<url::Url> {
    ensure!(
        !raw.is_empty() && raw.len() <= MAX_URL_BYTES && !raw.chars().any(char::is_control),
        "web_url_invalid"
    );
    let parsed = url::Url::parse(raw).map_err(|_| anyhow::anyhow!("web_url_invalid"))?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some_and(|h| !h.is_empty()),
        "web_url_invalid"
    );
    Ok(parsed)
}

/// Pick the CGI for an http or https address, in the Linux client's order: the minor
/// reason first, then the three Official Account hosts by exact name, then a
/// `wechat_pay` fragment, then the WeChat-owned domains and their subdomains.
pub fn select_route(raw_url: &str, reason: u32) -> Result<A8KeyRoute> {
    let parsed = checked_url(raw_url)?;
    if reason == REASON_MINOR {
        return Ok(A8KeyRoute::Minor);
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    if MP_HOSTS.contains(&host.as_str()) {
        return Ok(A8KeyRoute::Mp);
    }
    if parsed
        .fragment()
        .is_some_and(|fragment| fragment.contains("wechat_pay"))
    {
        return Ok(A8KeyRoute::Pay);
    }
    let owned = WECHAT_DOMAINS.iter().any(|domain| {
        host.strip_suffix(domain)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    });
    Ok(if owned {
        A8KeyRoute::WeChat
    } else {
        A8KeyRoute::ThirdParty
    })
}

/// Return `true` when `url` points to a WeChat `weixin110` interstitial/block page host
/// (`weixin110.qq.com`, any subdomain of `weixin110.qq.com`, or `weixin110.wechat.com`).
pub fn is_weixin110_block_url(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .is_some_and(|host| {
            host == "weixin110.qq.com"
                || host.ends_with(".weixin110.qq.com")
                || host == "weixin110.wechat.com"
        })
}

/// One authorization request for a web address.
#[derive(Clone, PartialEq, Eq)]
pub struct WebA8KeyRequest {
    /// The http or https address to authorize.
    pub url: String,
    /// Where the link was opened from: [`SCENE_CHAT`], [`SCENE_MOMENTS`], or
    /// [`SCENE_FAVORITES`].
    pub scene: u32,
    /// Why the page is loading: [`REASON_OPEN`] for a first load, or [`REASON_MINOR`] for
    /// minor mode.
    pub reason: u32,
    /// Client language tag, such as `zh_CN`.
    pub language: String,
}

impl WebA8KeyRequest {
    /// A request to open `url` from a chat message.
    pub fn from_chat(url: impl Into<String>) -> Self {
        Self::with_scene(url, SCENE_CHAT)
    }

    /// A request to open `url` from Moments.
    pub fn from_moments(url: impl Into<String>) -> Self {
        Self::with_scene(url, SCENE_MOMENTS)
    }

    /// A request to open `url` from Favorites.
    pub fn from_favorites(url: impl Into<String>) -> Self {
        Self::with_scene(url, SCENE_FAVORITES)
    }

    fn with_scene(url: impl Into<String>, scene: u32) -> Self {
        Self {
            url: url.into(),
            scene,
            reason: REASON_OPEN,
            language: DEFAULT_LANGUAGE.to_owned(),
        }
    }
}

impl fmt::Debug for WebA8KeyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebA8KeyRequest(<redacted>)")
    }
}

/// One request header the reply asks the page load to carry.
#[derive(Clone, PartialEq, Eq)]
pub struct WebHttpHeader {
    /// Header name.
    pub name: String,
    /// Header value.
    pub value: String,
}

/// The authorization reply.
#[derive(Clone, PartialEq, Eq)]
pub struct WebA8KeyResponse {
    /// The CGI that answered.
    pub route: A8KeyRoute,
    /// The address to load in place of the requested one. `None` when the reply names none.
    pub full_url: Option<String>,
    /// Headers to send, unchanged, with the request for the page.
    pub http_headers: Vec<WebHttpHeader>,
    /// The server's action code. An authorized article load reports `7`.
    pub action_code: u32,
    /// The address to share in place of the loaded one, when the reply names one.
    pub share_url: Option<String>,
}

impl fmt::Debug for WebA8KeyResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebA8KeyResponse")
            .field("route", &self.route)
            .field("action_code", &self.action_code)
            .field("material", &"<redacted>")
            .finish()
    }
}

/// WeChat's own pages are served over HTTPS; loading one over HTTP would drop the request
/// headers at the redirect.
fn upgrade_wechat_scheme(url: String) -> String {
    for host in MP_HOSTS {
        let plain = format!("http://{host}/");
        let matches = url
            .as_bytes()
            .get(..plain.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(plain.as_bytes()));
        if matches {
            // The matched prefix is ASCII, so byte 7 is a character boundary.
            return format!("https://{}", &url[7..]);
        }
    }
    url
}

fn normalized_language(language: &str) -> &str {
    let ok = !language.is_empty()
        && language.len() <= 16
        && language
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        language
    } else {
        DEFAULT_LANGUAGE
    }
}

/// The browser identification string the Linux client's web view sends, for an account's
/// protocol client version.
pub fn webview_user_agent(client_version: u32) -> String {
    format!(
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/144.0.7559.236 Safari/537.36 NetType/WIFI \
         MicroMessenger/7.0.20.1781(0x6700143B) WindowsWechat(0x63090a13) \
         UnifiedPCLinuxWechat(0x{client_version:x}) XWEB/25806"
    )
}

/// Encode the request body around an already built base request. `request_id` is the
/// account's numeric ID.
pub fn encode_fields(
    base_request: &[u8],
    request: &WebA8KeyRequest,
    request_id: u32,
) -> Result<(A8KeyRoute, Vec<u8>)> {
    let route = select_route(&request.url, request.reason)?;
    let language = normalized_language(&request.language);
    let body = p::message(&[
        p::bytes(1, base_request),
        p::uint(2, OP_OPEN),
        // The address is a nested string message, not raw bytes.
        p::bytes(7, &p::message(&[p::bytes(1, request.url.as_bytes())])?),
        p::uint(10, u64::from(request.scene)),
        p::uint(14, u64::from(request.reason)),
        p::uint(16, 0),
        p::uint(18, 0),
        p::uint(19, 0),
        p::uint(20, u64::from(request_id)),
        p::uint(33, 0),
        p::uint(34, 0),
        p::bytes(39, language.as_bytes()),
    ])?;
    Ok((route, body))
}

/// Encode the request body for an account.
pub fn encode_get_a8key_request(
    state: &AccountState,
    request: &WebA8KeyRequest,
) -> Result<(A8KeyRoute, Vec<u8>)> {
    state.validate()?;
    let base = wire::base_request(&state.device, state.uin, 0)?;
    encode_fields(&base, request, state.uin)
}

fn text(fields: &[p::Field], number: u32, max: usize) -> Result<Option<String>> {
    let Some(raw) = p::optional_data(fields, number)? else {
        return Ok(None);
    };
    if raw.is_empty() {
        return Ok(None);
    }
    ensure!(raw.len() <= max, "web_reply_invalid");
    let value = std::str::from_utf8(raw).map_err(|_| anyhow::anyhow!("web_reply_invalid"))?;
    ensure!(!value.chars().any(char::is_control), "web_reply_invalid");
    Ok(Some(value.to_owned()))
}

fn headers(fields: &[p::Field]) -> Result<Vec<WebHttpHeader>> {
    let mut found = Vec::new();
    for field in fields.iter().filter(|field| field.number == 25) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("web_reply_invalid");
        };
        ensure!(found.len() < MAX_HEADERS, "web_reply_invalid");
        let pair = p::decode(raw)?;
        let Some(name) = text(&pair, 1, MAX_HEADER_NAME_BYTES)? else {
            continue;
        };
        ensure!(
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "web_reply_invalid"
        );
        let value = text(&pair, 2, MAX_HEADER_BYTES)?.unwrap_or_default();
        found.push(WebHttpHeader { name, value });
    }
    Ok(found)
}

/// A `geta8key` reply this client could not read: not the expected message, or an address
/// or header it will not use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebReplyInvalid;

impl fmt::Display for WebReplyInvalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("web_reply_invalid")
    }
}

impl std::error::Error for WebReplyInvalid {}

/// Decode a reply from the CGI `route`. A rejection is a [`ServiceRejected`] for
/// [`Service::WebView`]; any other failure is a [`WebReplyInvalid`].
pub fn decode_get_a8key_response(input: &[u8], route: A8KeyRoute) -> Result<WebA8KeyResponse> {
    decode_reply(input, route).map_err(|error| {
        if ServiceRejected::find(&error).is_some() {
            error
        } else {
            anyhow::Error::new(WebReplyInvalid)
        }
    })
}

fn decode_reply(input: &[u8], route: A8KeyRoute) -> Result<WebA8KeyResponse> {
    ensure!(input.len() <= MAX_MESSAGE_BYTES, "web_reply_invalid");
    let fields = p::decode(input)?;
    ServiceRejected::check(Service::WebView, p::base_code(&fields)?)?;
    let full_url = match text(&fields, 2, MAX_URL_BYTES)? {
        Some(url) => {
            checked_url(&url).map_err(|_| anyhow::anyhow!("web_reply_invalid"))?;
            Some(upgrade_wechat_scheme(url))
        }
        None => None,
    };
    let action_code = match p::optional(&fields, 4)? {
        Some(p::Value::Varint(value)) => u32::try_from(*value).unwrap_or(0),
        _ => 0,
    };
    Ok(WebA8KeyResponse {
        route,
        full_url,
        http_headers: headers(&fields)?,
        action_code,
        share_url: text(&fields, 15, MAX_URL_BYTES)?,
    })
}

#[cfg(test)]
#[path = "webview_a8key_tests.rs"]
mod tests;
