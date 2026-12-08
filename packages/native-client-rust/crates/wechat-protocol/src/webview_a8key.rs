//! Authenticated web page address upgrade (`geta8key` family).
//!
//! WeChat opens an address in its built-in browser only after the account asks one of five
//! `*geta8key` CGIs to authorize it. The reply carries the address to load, optional request
//! headers and a cookie buffer. Routing follows the WeChat 4.2.1 desktop client.
//! The reply carries credential material, so `Debug` output never includes it.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
};
use anyhow::{bail, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::fmt;

const MAX_URL_BYTES: usize = 8192;
const MAX_HEADERS: usize = 64;
const MAX_HEADER_BYTES: usize = 8192;
const MAX_COOKIE_BYTES: usize = 16 * 1024;
const OP_MINOR: u32 = 5;
const MP_HOSTS: [&str; 3] = [
    "mp.weixin.qq.com",
    "open.weixin.qq.com",
    "mp.weixinbridge.com",
];
const WECHAT_SUFFIXES: [&str; 5] = [
    ".qq.com",
    ".wechat.com",
    ".tenpay.com",
    ".url.cn",
    ".wechatpay.cn",
];
const WECHAT_HOSTS: [&str; 5] = [
    "qq.com",
    "wechat.com",
    "tenpay.com",
    "url.cn",
    "wechatpay.cn",
];

/// Which authorization CGI serves an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum A8KeyRoute {
    /// Minor-mode upgrade (`minor-geta8key`, CGI 812).
    Minor,
    /// Official Account and OAuth pages (`mp-geta8key`, CGI 238).
    Mp,
    /// WeChat Pay pages (`pay-geta8key`, CGI 835).
    Pay,
    /// WeChat/QQ/Tenpay domains (`geta8key`, CGI 233).
    WeChat,
    /// Third-party external pages (`3rd-geta8key`, CGI 226).
    ThirdParty,
}

impl A8KeyRoute {
    /// Numeric CGI ID for this route.
    pub fn cgi_id(self) -> u16 {
        match self {
            Self::Minor => 812,
            Self::Mp => 238,
            Self::Pay => 835,
            Self::WeChat => 233,
            Self::ThirdParty => 226,
        }
    }

    /// HTTP/MMTLS CGI path for this route.
    pub fn path(self) -> &'static str {
        match self {
            Self::Minor => "/cgi-bin/micromsg-bin/minor-geta8key",
            Self::Mp => "/cgi-bin/micromsg-bin/mp-geta8key",
            Self::Pay => "/cgi-bin/micromsg-bin/pay-geta8key",
            Self::WeChat => "/cgi-bin/micromsg-bin/geta8key",
            Self::ThirdParty => "/cgi-bin/micromsg-bin/3rd-geta8key",
        }
    }

    /// Short CGI name for diagnostics.
    pub fn name(self) -> &'static str {
        match self {
            Self::Minor => "minor-geta8key",
            Self::Mp => "mp-geta8key",
            Self::Pay => "pay-geta8key",
            Self::WeChat => "geta8key",
            Self::ThirdParty => "3rd-geta8key",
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

/// Pick the CGI the same way the desktop client does.
pub fn select_route(raw_url: &str, op_code: u32) -> Result<A8KeyRoute> {
    let parsed = checked_url(raw_url)?;
    if op_code == OP_MINOR {
        return Ok(A8KeyRoute::Minor);
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    if MP_HOSTS.contains(&host.as_str()) {
        return Ok(A8KeyRoute::Mp);
    }
    if raw_url.contains("wechat_pay") {
        return Ok(A8KeyRoute::Pay);
    }
    if WECHAT_HOSTS.contains(&host.as_str())
        || WECHAT_SUFFIXES.iter().any(|suffix| host.ends_with(suffix))
    {
        return Ok(A8KeyRoute::WeChat);
    }
    Ok(A8KeyRoute::ThirdParty)
}

/// One authorization request for a web address.
#[derive(Clone, PartialEq, Eq)]
pub struct WebA8KeyRequest {
    /// Target HTTP or HTTPS URL.
    pub url: String,
    /// WeChat WebView entry scene (for example `2` for chat, `3` for Moments).
    pub scene: u32,
    /// WeChat WebView trigger reason.
    pub reason: u32,
    /// Operation code (`2` for standard page open, `5` for minor mode).
    pub op_code: u32,
    /// Optional peer or chat username associated with the link.
    pub friend_username: Option<String>,
    /// Optional HTTP referer URL.
    pub referer: Option<String>,
    /// Optional opaque cookie bytes from a prior response.
    pub cookie: Option<Vec<u8>>,
    /// Font scale percentage (default `100`).
    pub font_scale: u32,
    /// Network type label (default `"WIFI"`).
    pub net_type: String,
    /// Client language tag (default `"zh_CN"`).
    pub language: String,
    /// 32-bit request ID (`0` defaults to the account UIN).
    pub request_id: u64,
}

impl WebA8KeyRequest {
    /// Construct a default `geta8key` request for `url` with the given `scene` and `reason`.
    pub fn new(url: impl Into<String>, scene: u32, reason: u32) -> Self {
        Self {
            url: url.into(),
            scene,
            reason,
            op_code: 2,
            friend_username: None,
            referer: None,
            cookie: None,
            font_scale: 100,
            net_type: "WIFI".to_owned(),
            language: "zh_CN".to_owned(),
            request_id: 0,
        }
    }
}

impl fmt::Debug for WebA8KeyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebA8KeyRequest(<redacted>)")
    }
}

/// One request header the reply asks the page load to carry.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebHttpHeader {
    /// HTTP header name.
    pub name: String,
    /// HTTP header value.
    pub value: String,
}

/// The reply, ready for an authenticated web view.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebA8KeyResponse {
    /// Authorized URL returned by WeChat (or the fallback URL when absent).
    #[serde(rename = "resolvedURL")]
    pub resolved_url: String,
    /// Optional canonical share URL.
    #[serde(rename = "shareURL")]
    pub share_url: Option<String>,
    /// Optional page title.
    pub title: Option<String>,
    /// Optional notice or content string.
    pub content: Option<String>,
    /// Optional Official Account or peer username.
    pub username: Option<String>,
    /// Optional A8Key token.
    pub a8key: Option<String>,
    /// Server action code (`0` when normal load).
    pub action_code: u32,
    /// Optional antispam ticket.
    pub antispam_ticket: Option<String>,
    /// Request headers to attach when loading `resolved_url`.
    pub http_headers: Vec<WebHttpHeader>,
    /// Optional base64-encoded cookie buffer.
    pub cookie_base64: Option<String>,
    /// User-Agent string matching the desktop/mobile WeChat client.
    pub user_agent: String,
    /// CGI route name used (`mp-geta8key`, `geta8key`, etc.).
    pub cgi_name: String,
    /// Signed-in account username.
    pub account_username: String,
    /// Hex-formatted client version (`8` uppercase hex digits).
    pub client_version_hex: String,
    /// Whether WeChat returned auth tokens/headers or an upgraded URL.
    pub authenticated: bool,
}

impl fmt::Debug for WebA8KeyResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebA8KeyResponse")
            .field("cgi_name", &self.cgi_name)
            .field("action_code", &self.action_code)
            .field("authenticated", &self.authenticated)
            .field("material", &"<redacted>")
            .finish()
    }
}

/// WeChat-owned pages are served over HTTPS; loading them over HTTP would lose request headers
/// on the redirect.
pub(crate) fn upgrade_wechat_scheme(url: String) -> String {
    for prefix in MP_HOSTS {
        let plain = format!("http://{prefix}/");
        if url.len() >= plain.len() && url[..plain.len()].eq_ignore_ascii_case(&plain) {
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
        "zh_CN"
    }
}

/// The browser identification string for a platform (`ios`, `macos`, `windows`, or `linux`).
pub fn webview_user_agent(platform: &str, client_version: u32, language: &str) -> String {
    let lang = normalized_language(language);
    match platform {
        "ios" => format!(
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 \
             (KHTML, like Gecko) Mobile/15E148 MicroMessenger/7.0.20.1781(0x6700143B) \
             MacWechat/3.8.7(0x13080712) UnifiedPCMac Wechat(0x{client_version:08X}) \
             NetType/WIFI Language/{lang}"
        ),
        "macos" => format!(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
             (KHTML, like Gecko) MicroMessenger/7.0.20.1781(0x6700143B) \
             MacWechat/3.8.7(0x13080712) UnifiedPCMac Wechat(0x{client_version:08X}) \
             NetType/WIFI Language/{lang}"
        ),
        "windows" => format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
             Chrome/126.0.0.0 Safari/537.36 MicroMessenger/7.0.20.1781(0x6700143B) \
             WindowsWechat(0x{client_version:08X}) UnifiedPCWindows Wechat(0x{client_version:08X}) \
             NetType/WIFI Language/{lang}"
        ),
        _ => format!(
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
             Chrome/126.0.0.0 Safari/537.36 MicroMessenger/7.0.20.1781(0x6700143B) \
             UnifiedPC Wechat(0x{client_version:08X}) NetType/WIFI Language/{lang}"
        ),
    }
}

/// Encode the request body after the base request has been built.
pub fn encode_fields(base_request: &[u8], req: &WebA8KeyRequest) -> Result<(A8KeyRoute, Vec<u8>)> {
    let route = select_route(&req.url, req.op_code)?;
    if let Some(referer) = &req.referer {
        ensure!(
            referer.len() <= MAX_URL_BYTES && !referer.chars().any(char::is_control),
            "web_url_invalid"
        );
    }
    if let Some(name) = &req.friend_username {
        ensure!(
            !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control),
            "web_peer_invalid"
        );
    }
    let language = normalized_language(&req.language);
    let net_type = if req.net_type.is_empty() || req.net_type.len() > 16 {
        "WIFI"
    } else {
        req.net_type.as_str()
    };
    let mut parts = vec![
        p::bytes(1, base_request),
        p::uint(2, u64::from(req.op_code)),
        // The address is a nested string message, as in other authenticated page requests.
        p::bytes(7, &p::message(&[p::bytes(1, req.url.as_bytes())])?),
    ];
    if let Some(name) = &req.friend_username {
        parts.push(p::bytes(8, name.as_bytes()));
    }
    parts.push(p::uint(10, u64::from(req.scene)));
    parts.push(p::uint(14, u64::from(req.font_scale)));
    parts.push(p::uint(15, 0));
    parts.push(p::uint(16, u64::from(req.reason)));
    parts.push(p::bytes(17, net_type.as_bytes()));
    parts.push(p::uint(18, 0));
    parts.push(p::uint(19, 0));
    parts.push(p::uint(20, req.request_id));
    if let Some(cookie) = &req.cookie {
        ensure!(cookie.len() <= MAX_COOKIE_BYTES, "web_cookie_invalid");
        if !cookie.is_empty() {
            parts.push(p::bytes(23, &p::buffer(cookie)));
        }
    }
    parts.push(p::uint(25, 0));
    if let Some(referer) = &req.referer {
        parts.push(p::bytes(26, referer.as_bytes()));
    }
    parts.push(p::uint(33, 0));
    parts.push(p::uint(34, 0));
    parts.push(p::bytes(39, language.as_bytes()));
    Ok((route, p::message(&parts)?))
}

/// Encode the request body for an account.
pub fn encode_get_a8key_request(
    state: &AccountState,
    req: &WebA8KeyRequest,
) -> Result<(A8KeyRoute, Vec<u8>)> {
    state.validate()?;
    let base = wire::base_request(&state.device, state.uin, 0)?;
    let mut req = req.clone();
    // Field 20 is a 32-bit value; the client sends the account's numeric ID.
    req.request_id = if req.request_id == 0 {
        u64::from(state.uin)
    } else {
        u64::from(req.request_id as u32)
    };
    encode_fields(&base, &req)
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
    ensure!(!value.chars().any(|c| c == '\0'), "web_reply_invalid");
    Ok(Some(value.to_owned()))
}

/// Decode a reply. `client_version` and `account_username` describe the account that asked.
pub fn decode_get_a8key_response(
    input: &[u8],
    fallback_url: &str,
    route: A8KeyRoute,
    account_username: &str,
    client_version: u32,
    platform: &str,
    language: &str,
) -> Result<WebA8KeyResponse> {
    ensure!(input.len() <= MAX_MESSAGE_BYTES, "web_reply_invalid");
    let fields = p::decode(input)?;
    ServiceRejected::check(Service::WebView, p::base_code(&fields)?)?;
    let full_url = text(&fields, 2, MAX_URL_BYTES)?;
    let resolved_url = match full_url {
        Some(url) if checked_url(&url).is_ok() => upgrade_wechat_scheme(url),
        Some(_) => bail!("web_reply_invalid"),
        None => fallback_url.to_owned(),
    };
    let a8key = text(&fields, 3, MAX_HEADER_BYTES)?;
    let action_code = match p::optional(&fields, 4)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v).unwrap_or(0),
        _ => 0,
    };
    let mut http_headers = Vec::new();
    for field in fields.iter().filter(|f| f.number == 25) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("web_reply_invalid");
        };
        ensure!(http_headers.len() < MAX_HEADERS, "web_reply_invalid");
        let pair = p::decode(raw)?;
        let (Some(name), Some(value)) = (
            text(&pair, 1, 256)?,
            text(&pair, 2, MAX_HEADER_BYTES)?.or(Some(String::new())),
        ) else {
            continue;
        };
        ensure!(
            !name.contains(':') && !name.chars().any(char::is_control),
            "web_reply_invalid"
        );
        ensure!(
            !value.chars().any(|c| c == '\r' || c == '\n'),
            "web_reply_invalid"
        );
        http_headers.push(WebHttpHeader { name, value });
    }
    let cookie_base64 = match p::optional_data(&fields, 28)? {
        Some(raw) if !raw.is_empty() => {
            let cookie = p::unbuffer(raw)?;
            ensure!(cookie.len() <= MAX_COOKIE_BYTES, "web_cookie_invalid");
            (!cookie.is_empty()).then(|| STANDARD.encode(cookie))
        }
        _ => None,
    };
    let authenticated = !http_headers.is_empty()
        || a8key.as_deref().is_some_and(|k| !k.is_empty())
        || resolved_url != fallback_url;
    Ok(WebA8KeyResponse {
        resolved_url,
        share_url: text(&fields, 15, MAX_URL_BYTES)?,
        title: text(&fields, 5, 2048)?,
        content: text(&fields, 6, 8192)?,
        username: text(&fields, 9, 256)?,
        a8key,
        action_code,
        antispam_ticket: text(&fields, 18, MAX_HEADER_BYTES)?,
        http_headers,
        cookie_base64,
        user_agent: webview_user_agent(platform, client_version, language),
        cgi_name: route.name().to_owned(),
        account_username: account_username.to_owned(),
        client_version_hex: format!("{client_version:08X}"),
        authenticated,
    })
}

#[cfg(test)]
#[path = "webview_a8key_tests.rs"]
mod tests;
