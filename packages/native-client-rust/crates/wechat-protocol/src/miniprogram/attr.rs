//! Mini Program metadata sync, launch, short-link resolution, and runtime session codecs.

use super::{check_base, opt_str, opt_u64};
use crate::client::AccountState;
use crate::protobuf as p;
use crate::{wire, MAX_MESSAGE_BYTES};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// CGI number for `wxaattrsync` (1151).
pub const CGI_WXA_ATTR_SYNC: u16 = 1151;
/// Short-link path for `wxaattrsync`.
pub const PATH_WXA_ATTR_SYNC: &str = "/cgi-bin/mmbiz-bin/wxaattr/wxaattrsync";
/// CGI number for `launchwxaapp` (1122).
pub const CGI_LAUNCH_WXA_APP: u16 = 1122;
/// Short-link path for `launchwxaapp`.
pub const PATH_LAUNCH_WXA_APP: &str = "/cgi-bin/mmbiz-bin/wxaattr/launchwxaapp";
/// CGI number for `batchwxaattrsync` (1192).
pub const CGI_BATCH_WXA_ATTR_SYNC: u16 = 1192;
/// Short-link path for `batchwxaattrsync`.
pub const PATH_BATCH_WXA_ATTR_SYNC: &str = "/cgi-bin/mmbiz-bin/wxaattr/batchwxaattrsync";
/// CGI number for `wxaapp_checkshortlink` (4428).
pub const CGI_WXA_CHECK_SHORT_LINK: u16 = 4428;
/// Short-link path for `wxaapp_checkshortlink`.
pub const PATH_WXA_CHECK_SHORT_LINK: &str = "/cgi-bin/mmbiz-bin/wxaapp/wxaapp_checkshortlink";
/// CGI number for `getruntimesession` (3540).
pub const CGI_GET_RUNTIME_SESSION: u16 = 3540;
/// Short-link path for `getruntimesession`.
pub const PATH_GET_RUNTIME_SESSION: &str = "/cgi-bin/mmbiz-bin/wxabusiness/getruntimesession";
/// CGI number for `launchbizwxaapp` (1268).
pub const CGI_LAUNCH_BIZ_WXA_APP: u16 = 1268;
/// Short-link path for `launchbizwxaapp`.
pub const PATH_LAUNCH_BIZ_WXA_APP: &str = "/cgi-bin/mmbiz-bin/wxabusiness/launchbizwxaapp";
/// Standard runtime AppID used by `getruntimesession`.
pub const WXA_RUNTIME_APP_ID: &str = "wxd7f003a9a2679061";

/// Widget descriptor inside `WxaAppVersionInfo`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WxaWidgetInfo {
    /// Package type integer.
    #[serde(default)]
    pub package_type: u32,
    /// Package MD5 digest string.
    #[serde(default)]
    pub md5: String,
}

/// Sub-package module descriptor inside `WxaAppVersionInfo`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WxaModuleInfo {
    /// Module name (empty or `__APP__` for main package).
    #[serde(default)]
    pub name: String,
    /// Full module MD5 digest.
    #[serde(default)]
    pub md5: String,
    /// Without-lib MD5 digest, if provided.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub without_lib_md5: String,
    /// Whether the module declares separated plugins.
    #[serde(default)]
    pub has_separated_plugins: bool,
    /// Whether the module is independent.
    #[serde(default)]
    pub independent: bool,
    /// Associated widget descriptors.
    #[serde(default)]
    pub widgets: Vec<WxaWidgetInfo>,
}

/// Plugin dependency descriptor inside `WxaAppVersionInfo`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WxaPluginInfo {
    /// Plugin provider AppID.
    #[serde(default)]
    pub provider: String,
    /// Plugin inner version number.
    #[serde(default)]
    pub inner_version: u32,
    /// Plugin package MD5 digest.
    #[serde(default)]
    pub md5: String,
    /// Prefix path where plugin files mount.
    #[serde(default)]
    pub prefix_path: String,
}

/// Synchronized Mini Program attribute metadata.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MiniProgramMetadata {
    /// Mini Program AppID.
    #[serde(default)]
    pub app_id: String,
    /// `@app` username.
    #[serde(default)]
    pub username: String,
    /// Display nickname.
    #[serde(default)]
    pub nickname: String,
    /// Icon URL.
    #[serde(default)]
    pub icon_url: String,
    /// Description/signature text.
    #[serde(default)]
    pub signature: String,
    /// Latest released version number.
    #[serde(default)]
    pub app_version: u32,
    /// Main package MD5 digest.
    #[serde(default)]
    pub version_md5: String,
    /// Without-lib main package MD5 digest.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub without_lib_md5: String,
    /// Whether separated plugins are declared.
    #[serde(default)]
    pub has_separated_plugins: bool,
    /// Sub-package module entries.
    #[serde(default)]
    pub modules: Vec<WxaModuleInfo>,
    /// Root widget entries.
    #[serde(default)]
    pub widgets: Vec<WxaWidgetInfo>,
    /// Plugin entries.
    #[serde(default)]
    pub plugins: Vec<WxaPluginInfo>,
    /// Optional app service type code (`4` for mini game).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_service_type: Option<u32>,
    /// Allowed HTTPS request domains.
    #[serde(default)]
    pub request_domains: Vec<String>,
    /// Allowed WebSocket domains.
    #[serde(default)]
    pub ws_request_domains: Vec<String>,
    /// Allowed upload domains.
    #[serde(default)]
    pub upload_domains: Vec<String>,
    /// Allowed download domains.
    #[serde(default)]
    pub download_domains: Vec<String>,
    /// Allowed web-view business domains.
    #[serde(default)]
    pub biz_domains: Vec<String>,
    /// Allowed TCP domains.
    #[serde(default)]
    pub tcp_domains: Vec<String>,
    /// Allowed UDP domains.
    #[serde(default)]
    pub udp_domains: Vec<String>,
    /// Allowed open-URL domains.
    #[serde(default)]
    pub open_url_domains: Vec<String>,
    /// Whether the Mini Program uses modular packages.
    #[serde(default)]
    pub use_module: bool,
    /// Base64-encoded incremental sync cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_attr_version_b64: Option<String>,
    /// Local status map (skipped during serialization).
    #[serde(skip)]
    pub extra_status: BTreeMap<String, String>,
}

/// Decoded launch decision from `launchwxaapp` (CGI 1122).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LaunchActionResult {
    /// Server action code (`1` allow launch).
    pub action_code: u32,
    /// Optional redirect URL.
    pub open_url: String,
    /// Optional alert dialog title.
    pub alert_title: String,
    /// Optional alert dialog body.
    pub alert_msg: String,
    /// Account-scoped OpenID for this Mini Program.
    pub open_id: String,
}

/// One entry in a `BatchWxaAttrSyncRequest` (CGI 1192).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchWxaAttrSyncReqItem {
    /// Optional `@app` username.
    pub username: Option<String>,
    /// Optional AppID.
    pub app_id: Option<String>,
    /// Optional previous sync cursor bytes.
    pub last_attr_version: Option<Vec<u8>>,
}

/// Decoded response from `wxaapp_checkshortlink` (CGI 4428).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CheckShortLinkResult {
    /// JSAPI error code (`0` on success).
    pub errcode: i64,
    /// JSAPI error message.
    pub errmsg: String,
    /// Resolved AppID.
    pub app_id: String,
    /// Resolved page path.
    pub path: String,
    /// Display nickname.
    pub nickname: String,
    /// Icon URL.
    pub icon_url: String,
    /// Package version number.
    pub app_version: u32,
    /// Version type (`0` release, `1` debug, `2` trial).
    pub version_type: u32,
}

/// Decoded response from `launchbizwxaapp` (CGI 1268).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LaunchBusinessWxaappResult {
    /// Target AppID.
    pub app_id: String,
    /// Target page path and query string.
    pub path_and_query: String,
    /// Target page path without query string.
    pub path: String,
    /// Optional LiteApp identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lite_app_id: Option<String>,
    /// Optional LiteApp page name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lite_app_page: Option<String>,
    /// Optional LiteApp query string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lite_app_query: Option<String>,
    /// Business error code.
    pub errcode: i32,
    /// Business error message.
    pub errmsg: String,
}

fn json_u32(v: &serde_json::Value) -> Option<u32> {
    v.as_u64()
        .or_else(|| v.as_str()?.parse().ok())
        .and_then(|n| u32::try_from(n).ok())
}

fn json_truthy(v: &serde_json::Value) -> bool {
    v.as_bool()
        .or_else(|| v.as_u64().map(|n| n != 0))
        .or_else(|| v.as_str().map(|s| matches!(s, "1" | "true")))
        .unwrap_or(false)
}

fn apply_attr_kv(meta: &mut MiniProgramMetadata, key: &str, value: &str) {
    match key {
        "AppID" | "Appid" | "AppId" | "WxaAppID" if !value.is_empty() => {
            meta.app_id = value.to_string();
        }
        "NickName" => meta.nickname = value.to_string(),
        "UseModule" => meta.use_module = matches!(value, "1" | "true"),
        "BrandIconURL" | "BigHeadImgUrl" | "SmallHeadImgUrl"
            if meta.icon_url.is_empty() && !value.is_empty() =>
        {
            meta.icon_url = value.to_string();
        }
        "Signature" => meta.signature = value.to_string(),
        "WxaAppVersionInfo" => {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(value) {
                if let Some(ver) = json
                    .get("AppVersion")
                    .or_else(|| json.get("Version"))
                    .and_then(json_u32)
                {
                    meta.app_version = ver;
                }
                meta.version_md5 = json
                    .get("VersionMD5")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned();
                meta.without_lib_md5 = json
                    .get("without_lib_md5")
                    .or_else(|| json.get("WithoutLibMd5"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned();
                if let Some(u) = json.get("UseModule") {
                    meta.use_module = json_truthy(u);
                }
                meta.modules.clear();
                if let Some(items) = json
                    .get("module_list")
                    .or_else(|| json.get("NewPackageList"))
                    .or_else(|| json.get("ModuleList"))
                    .and_then(|v| v.as_array())
                {
                    for item in items {
                        let name = item
                            .get("PackageName")
                            .or_else(|| item.get("name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_owned();
                        let md5 = item
                            .get("PackageMD5")
                            .or_else(|| item.get("md5"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_owned();
                        let without_lib_md5 = item
                            .get("without_lib_md5")
                            .or_else(|| item.get("WithoutLibMd5"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default()
                            .to_owned();
                        if !md5.is_empty() || !without_lib_md5.is_empty() {
                            meta.modules.push(WxaModuleInfo {
                                name,
                                md5,
                                without_lib_md5,
                                has_separated_plugins: item
                                    .get("separated_plugin_list")
                                    .and_then(|v| v.as_array())
                                    .is_some_and(|a| !a.is_empty()),
                                independent: item
                                    .get("Independent")
                                    .or_else(|| item.get("independent"))
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false),
                                widgets: Vec::new(),
                            });
                        }
                    }
                }
                meta.widgets.clear();
                if let Some(ws) = json
                    .get("widget_list")
                    .or_else(|| json.get("widgetList"))
                    .and_then(|v| v.as_array())
                {
                    for w in ws {
                        meta.widgets.push(WxaWidgetInfo {
                            package_type: w
                                .get("package_type")
                                .or_else(|| w.get("packageType"))
                                .and_then(json_u32)
                                .unwrap_or(0),
                            md5: w
                                .get("wxapkg_md5")
                                .or_else(|| w.get("md5"))
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_owned(),
                        });
                    }
                }
            }
        }
        "WxaAppInfo" => {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(value) {
                if let Some(st) = json
                    .get("AppServiceType")
                    .or_else(|| json.get("app_service_type"))
                    .and_then(json_u32)
                {
                    meta.app_service_type = Some(st);
                }
                for (k, target) in [
                    ("RequestDomain", &mut meta.request_domains),
                    ("WsRequestDomain", &mut meta.ws_request_domains),
                    ("UploadDomain", &mut meta.upload_domains),
                    ("DownloadDomain", &mut meta.download_domains),
                    ("BizDomain", &mut meta.biz_domains),
                    ("TcpDomain", &mut meta.tcp_domains),
                    ("UdpDomain", &mut meta.udp_domains),
                ] {
                    if let Some(v) = json
                        .get("Network")
                        .and_then(|n| n.get(k))
                        .or_else(|| json.get(k))
                    {
                        *target = v
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|e| e.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect();
                    }
                }
            }
        }
        _ => {}
    }
}

/// Encode `WxaAttrSyncRequest` (CGI 1151) with an optional incremental version cursor.
pub fn encode_wxa_attr_sync_request_with_version(
    account: &AccountState,
    username: Option<&str>,
    app_id: Option<&str>,
    scene: u32,
    last_attr_version: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let src = p::message(&[p::uint(1, u64::from(scene)), p::uint(2, 0)])?;
    let mut parts = vec![p::bytes(1, &base)];
    match (
        username.filter(|s| !s.is_empty()),
        app_id.filter(|s| !s.is_empty()),
    ) {
        (Some(user), _) => parts.push(p::bytes(2, user.as_bytes())),
        (None, Some(id)) => parts.push(p::bytes(4, id.as_bytes())),
        (None, None) => {}
    }
    parts.push(p::bytes(3, last_attr_version.unwrap_or(b"")));
    parts.push(p::bytes(7, &src));
    p::message(&parts)
}

/// Encode `WxaAttrSyncRequest` (CGI 1151) for a cold sync.
pub fn encode_wxa_attr_sync_request(
    account: &AccountState,
    username: Option<&str>,
    app_id: Option<&str>,
    scene: u32,
) -> Result<Vec<u8>> {
    encode_wxa_attr_sync_request_with_version(account, username, app_id, scene, None)
}

/// Decode `WxaAttrSyncResponse` (CGI 1151).
pub fn decode_wxa_attr_sync_response(raw: &[u8]) -> Result<MiniProgramMetadata> {
    decode_wxa_attr_sync_response_merging(raw, None)
}

/// Decode `WxaAttrSyncResponse` (CGI 1151), optionally merging over prior metadata.
pub fn decode_wxa_attr_sync_response_merging(
    raw: &[u8],
    base: Option<&MiniProgramMetadata>,
) -> Result<MiniProgramMetadata> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut meta = base.cloned().unwrap_or_default();
    if let Some(ver_bytes) = p::optional_data(&fields, 2)? {
        if !ver_bytes.is_empty() {
            meta.last_attr_version_b64 = Some(STANDARD.encode(ver_bytes));
        }
    }
    for field in fields.iter().filter(|f| f.number == 3) {
        if let p::Value::Bytes(kv_raw) = &field.value {
            let kv = p::decode(kv_raw)?;
            let k = opt_str(&kv, 1)?.unwrap_or_default();
            let v = opt_str(&kv, 2)?.unwrap_or_default();
            apply_attr_kv(&mut meta, &k, &v);
        }
    }
    if meta.username.is_empty() {
        if let Some(u) = opt_str(&fields, 4)? {
            meta.username = u;
        }
    }
    if meta.app_id.is_empty() {
        if let Some(a) = opt_str(&fields, 5)? {
            meta.app_id = a;
        }
    }
    Ok(meta)
}

/// Encode `LaunchWxaAppRequest` (CGI 1122).
pub fn encode_launch_wxa_app_request(
    account: &AccountState,
    app_id: &str,
    version_type: u32,
    app_version: u32,
    scene: u32,
    page_path: Option<&str>,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut base_info_parts = vec![
        p::uint(1, u64::from(version_type)),
        p::uint(2, u64::from(app_version)),
        p::uint(3, u64::from(scene)),
    ];
    if let Some(path) = page_path.filter(|s| !s.is_empty()) {
        base_info_parts.push(p::bytes(4, path.as_bytes()));
    }
    base_info_parts.push(p::uint(5, 0));
    base_info_parts.push(p::uint(6, 0));
    let base_info = p::message(&base_info_parts)?;
    let pub_lib = p::message(&[p::uint(1, 0), p::uint(2, 0), p::uint(3, 0)])?;
    let src = p::message(&[p::uint(1, u64::from(scene)), p::uint(2, 0)])?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, app_id.as_bytes()),
        p::bytes(3, &base_info),
        p::uint(4, 1),
        p::bytes(6, &pub_lib),
        p::bytes(18, &src),
    ])
}

/// Decode `LaunchWxaAppResponse` (CGI 1122).
pub fn decode_launch_wxa_app_response(raw: &[u8]) -> Result<LaunchActionResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = LaunchActionResult::default();
    if let Some(action_raw) = p::optional_data(&fields, 2)? {
        let action = p::decode(action_raw)?;
        out.action_code = opt_u64(&action, 1)?.unwrap_or(0) as u32;
        out.open_url = opt_str(&action, 2)?.unwrap_or_default();
        out.alert_msg = opt_str(&action, 4)?.unwrap_or_default();
        out.alert_title = opt_str(&action, 5)?.unwrap_or_default();
    }
    out.open_id = opt_str(&fields, 8)?.unwrap_or_default();
    Ok(out)
}

/// Encode `BatchWxaAttrSyncRequest` (CGI 1192).
pub fn encode_batch_wxa_attr_sync_request(
    account: &AccountState,
    items: &[BatchWxaAttrSyncReqItem],
) -> Result<Vec<u8>> {
    ensure!(
        !items.is_empty(),
        "Batch attribute sync items must not be empty"
    );
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base)];
    for item in items {
        let mut req_parts = Vec::new();
        if let Some(user) = item.username.as_deref().filter(|s| !s.is_empty()) {
            req_parts.push(p::bytes(1, user.as_bytes()));
        }
        req_parts.push(p::bytes(
            2,
            item.last_attr_version.as_deref().unwrap_or(b""),
        ));
        if let Some(aid) = item.app_id.as_deref().filter(|s| !s.is_empty()) {
            req_parts.push(p::bytes(3, aid.as_bytes()));
        }
        parts.push(p::bytes(2, &p::message(&req_parts)?));
    }
    p::message(&parts)
}

/// Decode `BatchWxaAttrSyncResponse` (CGI 1192).
pub fn decode_batch_wxa_attr_sync_response(raw: &[u8]) -> Result<Vec<MiniProgramMetadata>> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = Vec::new();
    for field in fields.iter().filter(|f| f.number == 2) {
        if let p::Value::Bytes(entry_raw) = &field.value {
            let ef = p::decode(entry_raw)?;
            let mut meta = MiniProgramMetadata::default();
            if let Some(u) = opt_str(&ef, 1)? {
                meta.username = u;
            }
            if let Some(ver_bytes) = p::optional_data(&ef, 2)? {
                if !ver_bytes.is_empty() {
                    meta.last_attr_version_b64 = Some(STANDARD.encode(ver_bytes));
                }
            }
            for kv_field in ef.iter().filter(|f| f.number == 3) {
                if let p::Value::Bytes(kv_raw) = &kv_field.value {
                    let kv = p::decode(kv_raw)?;
                    let k = opt_str(&kv, 1)?.unwrap_or_default();
                    let v = opt_str(&kv, 2)?.unwrap_or_default();
                    apply_attr_kv(&mut meta, &k, &v);
                }
            }
            if meta.app_id.is_empty() {
                if let Some(a) = opt_str(&ef, 4)? {
                    meta.app_id = a;
                }
            }
            out.push(meta);
        }
    }
    Ok(out)
}

/// Encode `CheckShortLinkReq` (CGI 4428).
pub fn encode_check_short_link_request(
    account: &AccountState,
    short_link: &str,
    scene: u32,
    business_type: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, short_link.as_bytes()),
        p::uint(5, u64::from(scene)),
        p::uint(6, u64::from(business_type)),
    ])
}

/// Decode `CheckShortLinkResp` (CGI 4428).
pub fn decode_check_short_link_response(raw: &[u8]) -> Result<CheckShortLinkResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = CheckShortLinkResult::default();
    if let Some(js_raw) = p::optional_data(&fields, 2)? {
        if let Ok(inner) = p::decode(js_raw) {
            out.errcode = opt_u64(&inner, 1)?.unwrap_or(0) as i64;
            out.errmsg = opt_str(&inner, 2)?.unwrap_or_default();
        }
    }
    if let Some(info_raw) = p::optional_data(&fields, 3)? {
        if let Ok(info) = p::decode(info_raw) {
            out.app_id = opt_str(&info, 1)?.unwrap_or_default();
            out.path = opt_str(&info, 2)?.unwrap_or_default();
            out.app_version = opt_u64(&info, 3)?.unwrap_or(0) as u32;
            out.version_type = opt_u64(&info, 4)?.unwrap_or(0) as u32;
            out.nickname = opt_str(&info, 5)?.unwrap_or_default();
            out.icon_url = opt_str(&info, 6)?.unwrap_or_default();
        } else if let Some(s) = opt_str(&fields, 3)? {
            out.app_id = s;
        }
    }
    if out.app_id.is_empty() {
        out.app_id = opt_str(&fields, 4)?.unwrap_or_default();
    }
    Ok(out)
}

/// Encode `LaunchBusinessWxaappRequest` (CGI 1268).
pub fn encode_launch_business_wxaapp_request(
    account: &AccountState,
    business_type: &str,
    query: &str,
    referrer_appid: &str,
    referrer_url: &str,
    source: u32,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let mut parts = vec![p::bytes(1, &base), p::bytes(2, business_type.as_bytes())];
    if !query.is_empty() {
        parts.push(p::bytes(3, query.as_bytes()));
    }
    if !referrer_appid.is_empty() {
        parts.push(p::bytes(4, referrer_appid.as_bytes()));
    }
    if !referrer_url.is_empty() {
        parts.push(p::bytes(5, referrer_url.as_bytes()));
    }
    parts.push(p::uint(6, u64::from(source)));
    p::message(&parts)
}

/// Decode `LaunchBusinessWxaappResponse` (CGI 1268).
pub fn decode_launch_business_wxaapp_response(raw: &[u8]) -> Result<LaunchBusinessWxaappResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut out = LaunchBusinessWxaappResult {
        app_id: opt_str(&fields, 2)?.unwrap_or_default(),
        path_and_query: opt_str(&fields, 3)?.unwrap_or_default(),
        path: opt_str(&fields, 7)?.unwrap_or_default(),
        ..Default::default()
    };
    if let Some(lite_raw) = p::optional_data(&fields, 8)? {
        if let Ok(lf) = p::decode(lite_raw) {
            out.lite_app_id = opt_str(&lf, 1)?;
            out.lite_app_page = opt_str(&lf, 2)?;
            out.lite_app_query = opt_str(&lf, 3)?;
        }
    }
    if let Some(err_raw) = p::optional_data(&fields, 9)? {
        if let Ok(ef) = p::decode(err_raw) {
            out.errcode = opt_u64(&ef, 1)?.unwrap_or(0) as i32;
            out.errmsg = opt_str(&ef, 2)?.unwrap_or_default();
        }
    }
    Ok(out)
}

/// Encode `GetRuntimeSessionRequest` (CGI 3540).
pub fn encode_get_runtime_session_request(account: &AccountState, app_id: &str) -> Result<Vec<u8>> {
    ensure!(!app_id.trim().is_empty(), "Runtime AppID must not be empty");
    let base = wire::base_request(&account.device, account.uin, 0)?;
    p::message(&[
        p::bytes(1, &base),
        p::bytes(2, app_id.trim().as_bytes()),
        p::uint(3, 0),
    ])
}

/// Decode `GetRuntimeSessionResponse` (CGI 3540) and return the session ID.
pub fn decode_get_runtime_session_response(raw: &[u8]) -> Result<String> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let session_id = opt_str(&fields, 2)?.unwrap_or_default();
    ensure!(
        !session_id.trim().is_empty(),
        "getruntimesession returned an empty session ID"
    );
    Ok(session_id)
}
