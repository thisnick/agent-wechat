//! Mini Program usage record, H5 auth/transfer, and `mmsearch-bin` web search CGI codecs.

use super::{check_base, decode_jsapi_base_response, opt_str, opt_u64};
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI ID for `getwxausagerecord`.
pub const CGI_GET_WXA_USAGE_RECORD: u16 = 1148;
/// Short-link path for `getwxausagerecord`.
pub const PATH_GET_WXA_USAGE_RECORD: &str = "/cgi-bin/mmbiz-bin/wxaapp/getwxausagerecord";

/// CGI ID for `updatewxausagerecord`.
pub const CGI_UPDATE_WXA_USAGE_RECORD: u16 = 1149;
/// Short-link path for `updatewxausagerecord`.
pub const PATH_UPDATE_WXA_USAGE_RECORD: &str = "/cgi-bin/mmbiz-bin/wxaapp/updatewxausagerecord";

/// CGI ID for `h5auth`.
pub const CGI_H5_AUTH: u16 = 5805;
/// Short-link path for `h5auth`.
pub const PATH_H5_AUTH: &str = "/cgi-bin/micromsg-bin/h5auth";
/// Context word passed in `H5AuthRequest` field 2.
pub const H5_AUTH_CONTEXT: u64 = 0xe100_1000;

/// CGI ID for `transfer/h5exttransfer`.
pub const CGI_H5_EXT_TRANSFER: u16 = 6673;
/// Short-link path for `transfer/h5exttransfer`.
pub const PATH_H5_EXT_TRANSFER: &str = "/cgi-bin/micromsg-bin/transfer/h5exttransfer";
/// Default `jsapi_control_byte` for `H5ExtTransferRequest` field 6.
pub const H5_TRANSFER_CONTROL_DEFAULT: u64 = 400;

/// CGI ID for `mmpcwebsearch`.
pub const CGI_MM_PC_WEB_SEARCH: u16 = 6423;
/// Short-link path for `mmpcwebsearch`.
pub const PATH_MM_PC_WEB_SEARCH: &str = "/cgi-bin/mmsearch-bin/mmpcwebsearch";

/// CGI ID for `searchsuggestion`.
pub const CGI_SEARCH_SUGGESTION: u16 = 1161;
/// Short-link path for `searchsuggestion`.
pub const PATH_SEARCH_SUGGESTION: &str = "/cgi-bin/mmsearch-bin/searchsuggestion";

/// CGI ID for `accountwebsearch`.
pub const CGI_ACCOUNT_WEB_SEARCH: u16 = 13348;
/// Short-link path for `accountwebsearch`.
pub const PATH_ACCOUNT_WEB_SEARCH: &str = "/cgi-bin/mmsearch-bin/accountwebsearch";

/// CGI ID for `accountweappsugsearch`.
pub const CGI_ACCOUNT_SUG_SEARCH: u16 = 19524;
/// Short-link path for `accountweappsugsearch`.
pub const PATH_ACCOUNT_SUG_SEARCH: &str = "/cgi-bin/mmsearch-bin/accountweappsugsearch";

/// CGI ID for `weappsugsearch`.
pub const CGI_WEAPP_SUG_SEARCH: u16 = 23542;
/// Short-link path for `weappsugsearch`.
pub const PATH_WEAPP_SUG_SEARCH: &str = "/cgi-bin/mmsearch-bin/weappsugsearch";

/// Search business type constant for Mini Programs.
pub const WXA_SEARCH_BUSINESS_TYPE: u64 = 262_208;
/// Search scene constant for global search.
pub const WXA_SEARCH_SCENE_GLOBAL: u32 = 3;
/// Search scene constant for Mini Program search.
pub const WXA_SEARCH_SCENE_WXAPP: u32 = 201;
/// Search client version constant observed in `WebSearchRequest`.
pub const WXA_SEARCH_CLI_VERSION: u32 = 80_214_302;

/// One starred or recent Mini Program entry from `getwxausagerecord` (CGI 1148).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WxaUsageRecordItem {
    /// Original Mini Program username (`gh_...@app`).
    pub username: String,
    /// AppID when present and valid (`wx...`).
    pub app_id: String,
    /// Last-used Unix timestamp in seconds.
    pub update_time: u32,
    /// Package version type (`0` = release, `1` = debug, `2` = trial).
    pub version_type: u32,
    /// App version number.
    pub app_version: u32,
    /// Whether this entry is starred.
    pub is_star: bool,
    /// Optional display nickname populated by higher layers.
    #[serde(default)]
    pub nickname: String,
    /// Optional icon URL populated by higher layers.
    #[serde(default)]
    pub icon_url: String,
}

/// Decoded reply from `getwxausagerecord` (CGI 1148).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WxaUsageRecordList {
    /// Inner JSAPI error code.
    pub errcode: i64,
    /// Inner JSAPI error message.
    pub errmsg: String,
    /// Starred Mini Program entries.
    pub starred: Vec<WxaUsageRecordItem>,
    /// Deduplicated recent Mini Program entries sorted by `update_time` descending.
    pub recent: Vec<WxaUsageRecordItem>,
}

/// Dynamic transfer route returned inside `H5AuthResponse.transfer_cgi_info_list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransferCgiRoute {
    /// Scope string identifying the target route.
    pub scope: String,
    /// Dynamic short-link CGI ID.
    pub cgi_id: u16,
    /// Dynamic short-link CGI path.
    pub cgi_url: String,
}

/// Cached `h5auth` token and dynamic transfer routing table.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct H5AuthSession {
    /// Short-lived authorization token for `h5exttransfer`.
    pub token: String,
    /// Public key token returned by `h5auth`.
    pub pub_key_token: String,
    /// Expiration timestamp in Unix seconds relative to caller-supplied `now_unix`.
    pub expires_at_unix: u64,
    /// Whether dynamic routing entries should be honored.
    pub enable_dynamic_routing: bool,
    /// Dynamic transfer routes returned by the server.
    pub routes: Vec<TransferCgiRoute>,
}

impl std::fmt::Debug for H5AuthSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("H5AuthSession")
            .field("token", &"<redacted>")
            .field("pub_key_token", &"<redacted>")
            .field("expires_at_unix", &self.expires_at_unix)
            .field("enable_dynamic_routing", &self.enable_dynamic_routing)
            .field("routes", &self.routes)
            .finish()
    }
}

impl H5AuthSession {
    /// Returns `true` when the token is non-empty and has at least 30 seconds remaining.
    pub fn is_valid(&self, now_unix: u64) -> bool {
        !self.token.is_empty() && self.expires_at_unix > now_unix.saturating_add(30)
    }

    /// Resolve `(cgi_id, cgi_url)` for `scope`, falling back to `h5exttransfer` (6673).
    pub fn resolve_route(&self, scope: &str) -> (u16, String) {
        if self.enable_dynamic_routing {
            if let Some(route) = self
                .routes
                .iter()
                .find(|r| r.scope == scope && r.cgi_id != 0 && !r.cgi_url.is_empty())
            {
                return (route.cgi_id, route.cgi_url.clone());
            }
        }
        (CGI_H5_EXT_TRANSFER, PATH_H5_EXT_TRANSFER.to_string())
    }
}

/// Decoded `JsApiResponse` inside `H5ExtTransferResponse` (CGI 6673).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct H5ExtTransferReply {
    /// Inner JSAPI return code.
    pub ret: i32,
    /// Inner error message.
    pub err_msg: String,
    /// JSON payload returned by the proxied service.
    pub resp_json: String,
}

/// Encode `GetWxaUsageRecordRequest` (CGI 1148).
pub fn encode_get_wxa_usage_record_request(
    account: &AccountState,
    history_count: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, 0),
        p::uint(3, 0),
        p::uint(4, u64::from(history_count)),
        p::uint(5, 0),
    ])
}

fn decode_wxa_app_item(raw: &[u8]) -> Result<WxaUsageRecordItem> {
    let f = p::decode(raw)?;
    let raw_f6 = opt_str(&f, 6)?.unwrap_or_default();
    let app_id = if raw_f6.starts_with("wx") && raw_f6.bytes().all(|b| b.is_ascii_alphanumeric()) {
        raw_f6
    } else {
        String::new()
    };
    Ok(WxaUsageRecordItem {
        username: opt_str(&f, 1)?.unwrap_or_default(),
        update_time: opt_u64(&f, 2)?.unwrap_or(0) as u32,
        version_type: opt_u64(&f, 3)?.unwrap_or(0) as u32,
        is_star: opt_u64(&f, 5)?.unwrap_or(0) != 0,
        app_id,
        app_version: opt_u64(&f, 7)?.unwrap_or(0) as u32,
        ..Default::default()
    })
}

/// Decode `GetWxaUsageRecordResponse` (CGI 1148).
pub fn decode_get_wxa_usage_record_response(raw: &[u8]) -> Result<WxaUsageRecordList> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = WxaUsageRecordList::default();
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        let (c, m) = decode_jsapi_base_response(js_raw)?;
        out.errcode = c;
        out.errmsg = m;
    }
    for field in fields.iter().filter(|f| f.number == 3) {
        if let p::Value::Bytes(raw_item) = &field.value {
            out.starred.push(decode_wxa_app_item(raw_item)?);
        }
    }
    for field in fields.iter().filter(|f| f.number == 4) {
        if let p::Value::Bytes(raw_item) = &field.value {
            let item = decode_wxa_app_item(raw_item)?;
            if let Some(existing) = out.recent.iter_mut().find(|r| {
                r.version_type == item.version_type
                    && ((!item.username.is_empty() && r.username == item.username)
                        || (!item.app_id.is_empty() && r.app_id == item.app_id))
            }) {
                if item.update_time >= existing.update_time {
                    existing.update_time = item.update_time;
                }
                if existing.app_id.is_empty() && !item.app_id.is_empty() {
                    existing.app_id = item.app_id;
                }
                if existing.username.is_empty() && !item.username.is_empty() {
                    existing.username = item.username;
                }
                if item.app_version > existing.app_version {
                    existing.app_version = item.app_version;
                }
                existing.is_star = existing.is_star || item.is_star;
            } else {
                out.recent.push(item);
            }
        }
    }
    out.recent.sort_by(|a, b| b.update_time.cmp(&a.update_time));
    Ok(out)
}

/// Encode `UpdateWxaUsageRecordRequest` (CGI 1149).
///
/// `record_type` is `1` for recent/history or `2` for starred/favorite.
pub fn encode_update_wxa_usage_record_request(
    account: &AccountState,
    username: &str,
    version_type: u32,
    record_type: u32,
    scene: u32,
    is_delete: bool,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let op_type = if is_delete { 2u64 } else { 1u64 };
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(scene)),
        p::uint(3, 0),
        p::uint(4, u64::from(version_type)),
        p::uint(5, u64::from(record_type)),
        p::uint(6, op_type),
        p::bytes(7, username.as_bytes()),
        p::uint(8, u64::from(is_delete)),
    ])
}

/// Decode `UpdateWxaUsageRecordResponse` (CGI 1149).
pub fn decode_update_wxa_usage_record_response(raw: &[u8]) -> Result<(i64, String)> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        return decode_jsapi_base_response(js_raw);
    }
    Ok((0, String::new()))
}

/// Encode `H5AuthRequest` (CGI 5805).
pub fn encode_h5_auth_request(account: &AccountState) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[p::bytes(1, &base), p::uint(2, H5_AUTH_CONTEXT)])
}

/// Decode `H5AuthResponse` (CGI 5805) using caller-supplied `now_unix`.
pub fn decode_h5_auth_response(raw: &[u8], now_unix: u64) -> Result<H5AuthSession> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let token = opt_str(&fields, 2)?.unwrap_or_default();
    let expired_secs = opt_u64(&fields, 3)?.unwrap_or(0);
    let pub_key_token = opt_str(&fields, 4)?.unwrap_or_default();
    let enable_dynamic_routing = opt_u64(&fields, 6)?.is_none_or(|v| v != 0);
    let mut routes = Vec::new();
    let mut push_route = |entry_raw: &[u8]| {
        if let Ok(ef) = p::decode(entry_raw) {
            let scope = opt_str(&ef, 1).ok().flatten().unwrap_or_default();
            let cgi_id = opt_u64(&ef, 2).ok().flatten().unwrap_or(0) as u16;
            let cgi_url = opt_str(&ef, 3).ok().flatten().unwrap_or_default();
            if !scope.is_empty() && cgi_id != 0 && !cgi_url.is_empty() {
                routes.push(TransferCgiRoute {
                    scope,
                    cgi_id,
                    cgi_url,
                });
            }
        }
    };
    for field in fields.iter().filter(|f| f.number == 5) {
        if let p::Value::Bytes(list_raw) = &field.value {
            if let Ok(list_fields) = p::decode(list_raw) {
                for f in &list_fields {
                    if let p::Value::Bytes(entry_raw) = &f.value {
                        push_route(entry_raw);
                    }
                }
            }
            push_route(list_raw);
        }
    }
    Ok(H5AuthSession {
        token,
        pub_key_token,
        expires_at_unix: now_unix.saturating_add(expired_secs),
        enable_dynamic_routing,
        routes,
    })
}

/// Encode `H5ExtTransferRequest` (CGI 6673 or dynamic route from `h5auth`).
#[allow(clippy::too_many_arguments)]
pub fn encode_h5_ext_transfer_request(
    account: &AccountState,
    auth_token: &str,
    scope: &str,
    target_cgi_id: u32,
    target_url: &str,
    req_json: &str,
    h5_url: &str,
    control_byte: u64,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let jsapi_req = p::message(&[
        p::bytes(1, target_url.as_bytes()),
        p::bytes(2, req_json.as_bytes()),
        p::uint(3, u64::from(target_cgi_id)),
    ])?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, &jsapi_req),
        p::bytes(3, auth_token.as_bytes()),
        p::bytes(5, h5_url.as_bytes()),
        p::uint(6, control_byte),
        p::bytes(7, scope.as_bytes()),
        p::uint(10, 0),
    ])
}

/// Decode `H5ExtTransferResponse` (CGI 6673).
pub fn decode_h5_ext_transfer_response(raw: &[u8]) -> Result<H5ExtTransferReply> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = H5ExtTransferReply::default();
    if let Some(resp_raw) = p::optional_data(&fields, 2)? {
        let rf = p::decode(resp_raw)?;
        if let Some(v) = opt_u64(&rf, 1)? {
            out.ret = v as i64 as i32;
        }
        out.err_msg = opt_str(&rf, 2)?.unwrap_or_default();
        out.resp_json = opt_str(&rf, 3)?.unwrap_or_default();
    }
    Ok(out)
}

/// Encode `WebSearchRequest` for direct `mmsearch-bin` CGIs (6423, 1161, 13348, 19524, 23542).
#[allow(clippy::too_many_arguments)]
pub fn encode_web_search_request(
    keyword: &str,
    offset: u32,
    business_type: u64,
    scene: u32,
    search_id: &str,
    session_id: &str,
    language: &str,
) -> Result<Vec<u8>> {
    let mut parts = vec![
        p::uint(1, 0),
        p::bytes(2, keyword.as_bytes()),
        p::uint(3, u64::from(offset)),
        p::uint(4, business_type),
        p::uint(5, u64::from(WXA_SEARCH_CLI_VERSION)),
        p::uint(8, u64::from(scene)),
    ];
    if !search_id.is_empty() {
        parts.push(p::bytes(9, search_id.as_bytes()));
    }
    parts.push(p::uint(10, 1));
    let lang = if language.trim().is_empty() {
        "en"
    } else {
        language.trim()
    };
    parts.push(p::bytes(19, lang.as_bytes()));
    if !session_id.is_empty() {
        parts.push(p::bytes(21, session_id.as_bytes()));
    }
    parts.push(p::uint(26, 2));
    p::message(&parts)
}

/// Decode `WebSearchResponse`, returning `(offset, json_payload, has_more)`.
pub fn decode_web_search_response(raw: &[u8]) -> Result<(u32, String, bool)> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let offset = opt_u64(&fields, 3)?.unwrap_or(0) as u32;
    let json_str = opt_str(&fields, 4)?.unwrap_or_default();
    let has_more = opt_u64(&fields, 5)?.unwrap_or(0) != 0;
    Ok((offset, json_str, has_more))
}
