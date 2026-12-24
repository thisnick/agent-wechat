//! Mini Program JavaScript authorization, session, phone, and JSAPI pre-verification CGIs.

use super::download::{wxa_base_request, DownloadRequestProfile};
use super::{check_base, decode_jsapi_base_response, encode_wxa_external_info, opt_str, opt_u64};
use crate::{protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI ID for `js-login`.
pub const CGI_JS_LOGIN: u16 = 1029;
/// Short-link path for `js-login`.
pub const PATH_JS_LOGIN: &str = "/cgi-bin/mmbiz-bin/js-login";

/// CGI ID for `js-authorize`.
pub const CGI_JS_AUTHORIZE: u16 = 1157;
/// Short-link path for `js-authorize`.
pub const PATH_JS_AUTHORIZE: &str = "/cgi-bin/mmbiz-bin/js-authorize";

/// CGI ID for `js-authorize-confirm`.
pub const CGI_JS_AUTHORIZE_CONFIRM: u16 = 1158;
/// Short-link path for `js-authorize-confirm`.
pub const PATH_JS_AUTHORIZE_CONFIRM: &str = "/cgi-bin/mmbiz-bin/js-authorize-confirm";

/// CGI ID for `wxaapp_getauthinfo`.
pub const CGI_WXA_GET_AUTH_INFO: u16 = 1115;
/// Short-link path for `wxaapp_getauthinfo`.
pub const PATH_WXA_GET_AUTH_INFO: &str = "/cgi-bin/mmbiz-bin/wxaapp_getauthinfo";

/// CGI ID for `js-operatewxdata`.
pub const CGI_JS_OPERATE_WX_DATA: u16 = 1133;
/// Short-link path for `js-operatewxdata`.
pub const PATH_JS_OPERATE_WX_DATA: &str = "/cgi-bin/mmbiz-bin/js-operatewxdata";

/// CGI ID for `js-getuserwxphone`.
pub const CGI_JS_GET_USER_WX_PHONE: u16 = 1141;
/// Short-link path for `js-getuserwxphone`.
pub const PATH_JS_GET_USER_WX_PHONE: &str = "/cgi-bin/mmbiz-bin/js-getuserwxphone";

/// CGI ID for `js-refreshsession`.
pub const CGI_JS_REFRESH_SESSION: u16 = 1196;
/// Short-link path for `js-refreshsession`.
pub const PATH_JS_REFRESH_SESSION: &str = "/cgi-bin/mmbiz-bin/js-refreshsession";

/// CGI ID for `jsapi-preverify`.
pub const CGI_JSAPI_PREVERIFY: u16 = 1093;
/// Short-link path for `jsapi-preverify`.
pub const PATH_JSAPI_PREVERIFY: &str = "/cgi-bin/mmbiz-bin/jsapi-preverify";

/// Decoded reply from `js-login` (CGI 1029).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JsLoginResult {
    /// Inner JSAPI error code (`0` means success).
    pub errcode: i64,
    /// Inner JSAPI error message.
    pub errmsg: String,
    /// Temporary login code returned to the Mini Program.
    pub code: String,
    /// Display name of the Mini Program.
    pub app_name: String,
    /// Icon URL of the Mini Program.
    pub app_icon_url: String,
    /// OpenID issued for the app.
    pub open_id: String,
}

/// One authorization scope entry returned by `wxaapp_getauthinfo` or `js-authorize`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WxaAuthItem {
    /// Scope identifier (for example `scope.userInfo`).
    pub scope: String,
    /// Human-readable description of the scope.
    #[serde(default)]
    pub scope_desc: String,
    /// Server authorization state integer.
    pub state: u32,
}

/// Decoded reply from `wxaapp_getauthinfo` (CGI 1115).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WxaGetAuthInfoResult {
    /// Inner JSAPI error code.
    pub errcode: i64,
    /// Inner JSAPI error message.
    pub errmsg: String,
    /// Authorization scope entries.
    pub items: Vec<WxaAuthItem>,
}

/// Decoded reply from `js-refreshsession` (CGI 1196).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JsRefreshSessionResult {
    /// Inner JSAPI error code.
    pub errcode: i64,
    /// Inner JSAPI error message.
    pub errmsg: String,
    /// Remaining session lifetime in seconds.
    pub session_expire_in: u32,
}

/// Decoded reply from `js-authorize` (CGI 1157).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JsAuthorizeResult {
    /// Inner JSAPI error code.
    pub errcode: i64,
    /// Inner JSAPI error message.
    pub errmsg: String,
    /// Requested authorization scopes.
    pub scopes: Vec<WxaAuthItem>,
    /// Display name of the Mini Program.
    pub app_name: String,
    /// Icon URL of the Mini Program.
    pub app_icon_url: String,
}

/// Decoded reply from `js-operatewxdata` (CGI 1133) and `js-getuserwxphone` (CGI 1141).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JsOperateWxDataResult {
    /// Inner JSAPI error code.
    pub errcode: i64,
    /// Inner JSAPI error message.
    pub errmsg: String,
    /// UTF-8 JSON payload returned by the backend.
    pub data_utf8: String,
    /// Scope name when authorization is required.
    #[serde(default)]
    pub scope: String,
    /// Scope description when authorization is required.
    #[serde(default)]
    pub scope_desc: String,
    /// Display name of the Mini Program.
    #[serde(default)]
    pub app_name: String,
    /// Icon URL of the Mini Program.
    #[serde(default)]
    pub app_icon_url: String,
}

/// Decoded reply from `jsapi-preverify` (CGI 1093).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JsApiPreVerifyResult {
    /// Inner JSAPI error code.
    pub errcode: i64,
    /// Inner JSAPI error message.
    pub errmsg: String,
    /// `true` when pre-verification succeeded (`errcode == 0` or absent inner header).
    pub verify_ok: bool,
}

/// Encode `JSLoginRequest` (CGI 1029).
pub fn encode_js_login_request(
    account: &AccountState,
    app_id: &str,
    scopes: &[String],
    version_type: u32,
    scene: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let ext = encode_wxa_external_info(scene)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(2, app_id.as_bytes())];
    for s in scopes {
        parts.push(p::bytes(3, s.as_bytes()));
    }
    parts.push(p::uint(4, 1));
    parts.push(p::uint(7, u64::from(version_type)));
    parts.push(p::bytes(8, &ext));
    p::message(&parts)
}

/// Decode `JSLoginResponse` (CGI 1029).
pub fn decode_js_login_response(raw: &[u8]) -> Result<JsLoginResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = JsLoginResult::default();
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        let (c, m) = decode_jsapi_base_response(js_raw)?;
        out.errcode = c;
        out.errmsg = m;
    }
    out.code = opt_str(&fields, 3)?.unwrap_or_default();
    out.app_name = opt_str(&fields, 5)?.unwrap_or_default();
    out.app_icon_url = opt_str(&fields, 6)?.unwrap_or_default();
    out.open_id = opt_str(&fields, 7)?.unwrap_or_default();
    Ok(out)
}

/// Encode `JSOperateWxDataRequest` (CGI 1133).
pub fn encode_js_operate_wx_data_request(
    account: &AccountState,
    app_id: &str,
    data: &[u8],
    grant_scope: Option<&str>,
    version_type: u32,
    scene: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let ext = encode_wxa_external_info(scene)?;
    let scope = grant_scope.filter(|s| !s.is_empty());
    let opt: u64 = u64::from(scope.is_some());
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, app_id.as_bytes()),
        p::bytes(3, data),
    ];
    if let Some(s) = scope {
        parts.push(p::bytes(4, s.as_bytes()));
    }
    parts.push(p::uint(5, opt));
    parts.push(p::uint(6, u64::from(version_type)));
    parts.push(p::bytes(7, &ext));
    p::message(&parts)
}

/// Encode `JSOperateWxDataRequest` for `js-getuserwxphone` (CGI 1141).
///
/// Only `base_request` (1), `app_id` (2), and `data` (3) are populated on the wire.
pub fn encode_js_get_user_wx_phone_request(
    account: &AccountState,
    app_id: &str,
    data: &[u8],
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, app_id.as_bytes()),
        p::bytes(3, data),
    ])
}

/// Encode `JSOperateWxDataRequest` for `js-getuserwxphone` (CGI 1141) using an explicit
/// [`DownloadRequestProfile`].
pub fn encode_js_get_user_wx_phone_request_with_profile(
    account: &AccountState,
    app_id: &str,
    data: &[u8],
    profile: &DownloadRequestProfile,
) -> Result<Vec<u8>> {
    let base = wxa_base_request(account, profile)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, app_id.as_bytes()),
        p::bytes(3, data),
    ])
}

/// Decode `JSOperateWxDataResponse` (CGI 1133 and CGI 1141).
pub fn decode_js_operate_wx_data_response(raw: &[u8]) -> Result<JsOperateWxDataResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = JsOperateWxDataResult::default();
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        let (c, m) = decode_jsapi_base_response(js_raw)?;
        out.errcode = c;
        out.errmsg = m;
    }
    out.data_utf8 = opt_str(&fields, 3)?.unwrap_or_default();
    if let Some(scope_raw) = p::optional_data(&fields, 4)? {
        let sf = p::decode(scope_raw)?;
        out.scope = opt_str(&sf, 1)?.unwrap_or_default();
        out.scope_desc = opt_str(&sf, 2)?.unwrap_or_default();
    }
    out.app_name = opt_str(&fields, 5)?.unwrap_or_default();
    out.app_icon_url = opt_str(&fields, 6)?.unwrap_or_default();
    Ok(out)
}

/// Encode `WxaAppGetAuthInfoReq` (CGI 1115).
pub fn encode_wxa_get_auth_info_request(
    account: &AccountState,
    app_id: &str,
    username: Option<&str>,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(2, app_id.as_bytes())];
    if let Some(u) = username.filter(|s| !s.is_empty()) {
        parts.push(p::bytes(3, u.as_bytes()));
    }
    p::message(&parts)
}

fn decode_wxa_auth_item(raw: &[u8]) -> Result<WxaAuthItem> {
    let f = p::decode(raw)?;
    Ok(WxaAuthItem {
        scope: opt_str(&f, 1)?.unwrap_or_default(),
        scope_desc: opt_str(&f, 2)?.unwrap_or_default(),
        state: opt_u64(&f, 3)?.unwrap_or(0) as u32,
    })
}

/// Decode `WxaAppGetAuthInfoResp` (CGI 1115).
pub fn decode_wxa_get_auth_info_response(raw: &[u8]) -> Result<WxaGetAuthInfoResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = WxaGetAuthInfoResult::default();
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        let (c, m) = decode_jsapi_base_response(js_raw)?;
        out.errcode = c;
        out.errmsg = m;
    }
    for field in fields.iter().filter(|f| f.number == 3) {
        if let p::Value::Bytes(raw_item) = &field.value {
            out.items.push(decode_wxa_auth_item(raw_item)?);
        }
    }
    Ok(out)
}

/// Encode `JSRefreshSessionRequest` (CGI 1196).
pub fn encode_js_refresh_session_request(
    account: &AccountState,
    app_id: &str,
    version_type: u32,
    scene: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let ext = encode_wxa_external_info(scene)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, app_id.as_bytes()),
        p::uint(3, u64::from(version_type)),
        p::bytes(4, &ext),
    ])
}

/// Decode `JSRefreshSessionResponse` (CGI 1196).
pub fn decode_js_refresh_session_response(raw: &[u8]) -> Result<JsRefreshSessionResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = JsRefreshSessionResult::default();
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        let (c, m) = decode_jsapi_base_response(js_raw)?;
        out.errcode = c;
        out.errmsg = m;
    }
    out.session_expire_in = opt_u64(&fields, 3)?.unwrap_or(0) as u32;
    Ok(out)
}

/// Encode `JSAuthorizeRequest` (CGI 1157).
pub fn encode_js_authorize_request(
    account: &AccountState,
    app_id: &str,
    scopes: &[String],
    version_type: u32,
    scene: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let ext = encode_wxa_external_info(scene)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(2, app_id.as_bytes())];
    for s in scopes {
        parts.push(p::bytes(3, s.as_bytes()));
    }
    parts.push(p::uint(4, u64::from(version_type)));
    parts.push(p::bytes(5, &ext));
    p::message(&parts)
}

/// Decode `JSAuthorizeResponse` (CGI 1157).
pub fn decode_js_authorize_response(raw: &[u8]) -> Result<JsAuthorizeResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = JsAuthorizeResult::default();
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        let (c, m) = decode_jsapi_base_response(js_raw)?;
        out.errcode = c;
        out.errmsg = m;
    }
    for field in fields.iter().filter(|f| f.number == 3) {
        if let p::Value::Bytes(raw_scope) = &field.value {
            out.scopes.push(decode_wxa_auth_item(raw_scope)?);
        }
    }
    out.app_name = opt_str(&fields, 4)?.unwrap_or_default();
    out.app_icon_url = opt_str(&fields, 5)?.unwrap_or_default();
    Ok(out)
}

/// Encode `JSAuthorizeConfirmRequest` (CGI 1158). `opt` is `1` to allow or `2` to deny.
pub fn encode_js_authorize_confirm_request(
    account: &AccountState,
    app_id: &str,
    scopes: &[String],
    opt: u32,
    version_type: u32,
    scene: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let ext = encode_wxa_external_info(scene)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(2, app_id.as_bytes())];
    for s in scopes {
        parts.push(p::bytes(3, s.as_bytes()));
    }
    parts.push(p::uint(4, u64::from(opt)));
    parts.push(p::uint(5, u64::from(version_type)));
    parts.push(p::bytes(6, &ext));
    p::message(&parts)
}

/// Decode `JSAuthorizeConfirmResponse` (CGI 1158).
pub fn decode_js_authorize_confirm_response(raw: &[u8]) -> Result<(i64, String)> {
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

/// Encode `JSAPIPreVerifyRequest` (CGI 1093).
pub fn encode_jsapi_preverify_request(
    account: &AccountState,
    app_id: &str,
    url: &str,
    jsapi_list: &[String],
    scene: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::bytes(2, url.as_bytes()),
        p::bytes(3, app_id.as_bytes()),
    ];
    for api in jsapi_list {
        parts.push(p::bytes(4, api.as_bytes()));
    }
    parts.push(p::uint(10, u64::from(scene)));
    p::message(&parts)
}

/// Decode `JSAPIPreVerifyResponse` (CGI 1093).
pub fn decode_jsapi_preverify_response(raw: &[u8]) -> Result<JsApiPreVerifyResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply too large"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = JsApiPreVerifyResult::default();
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        let (c, m) = decode_jsapi_base_response(js_raw)?;
        out.errcode = c;
        out.errmsg = m;
        out.verify_ok = c == 0;
    } else {
        out.verify_ok = true;
    }
    Ok(out)
}

/// Mask a numeric phone number for authorization display (for example `138****0000`).
pub fn mask_mobile_number(mobile: &str) -> String {
    let trimmed = mobile.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let digits: Vec<char> = trimmed.chars().collect();
    if digits.len() == 11 && digits.iter().all(|c| c.is_ascii_digit()) {
        let prefix: String = digits[..3].iter().collect();
        let suffix: String = digits[7..].iter().collect();
        return format!("{prefix}****{suffix}");
    }
    if digits.len() >= 7 && digits.iter().all(|c| c.is_ascii_digit()) {
        let mid_start = (digits.len() - 4) / 2;
        let prefix: String = digits[..mid_start].iter().collect();
        let suffix: String = digits[mid_start + 4..].iter().collect();
        return format!("{prefix}****{suffix}");
    }
    trimmed.to_string()
}
