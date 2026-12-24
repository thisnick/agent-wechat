//! Mini Program (`wxa*`) protocol codecs, H5 transfer/search codecs, `.wxapkg` container
//! parser/builder, and `V1MMWX` package decryption (pure-Rust PBKDF2-HMAC-SHA1 + AES-256-CBC).

use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;
use anyhow::Result;

mod attr;
mod auth;
mod crypto;
mod download;
mod launch;
mod usage_search;
mod wxapkg;

#[cfg(test)]
mod tests;

pub use attr::{
    decode_batch_wxa_attr_sync_response, decode_check_short_link_response,
    decode_get_runtime_session_response, decode_launch_business_wxaapp_response,
    decode_launch_wxa_app_response, decode_wxa_attr_sync_response,
    decode_wxa_attr_sync_response_merging, encode_batch_wxa_attr_sync_request,
    encode_check_short_link_request, encode_get_runtime_session_request,
    encode_get_runtime_session_request_with_profile, encode_launch_business_wxaapp_request,
    encode_launch_wxa_app_request, encode_wxa_attr_sync_request,
    encode_wxa_attr_sync_request_with_version, BatchWxaAttrSyncReqItem, CheckShortLinkResult,
    LaunchActionResult, LaunchBusinessWxaappResult, MiniProgramMetadata, WxaModuleInfo,
    WxaPluginInfo, WxaWidgetInfo, CGI_BATCH_WXA_ATTR_SYNC, CGI_GET_RUNTIME_SESSION,
    CGI_LAUNCH_BIZ_WXA_APP, CGI_LAUNCH_WXA_APP, CGI_WXA_ATTR_SYNC, CGI_WXA_CHECK_SHORT_LINK,
    PATH_BATCH_WXA_ATTR_SYNC, PATH_GET_RUNTIME_SESSION, PATH_LAUNCH_BIZ_WXA_APP,
    PATH_LAUNCH_WXA_APP, PATH_WXA_ATTR_SYNC, PATH_WXA_CHECK_SHORT_LINK, WXA_RUNTIME_APP_ID,
};
pub use auth::{
    decode_js_authorize_confirm_response, decode_js_authorize_response, decode_js_login_response,
    decode_js_operate_wx_data_response, decode_js_refresh_session_response,
    decode_jsapi_preverify_response, decode_wxa_get_auth_info_response,
    encode_js_authorize_confirm_request, encode_js_authorize_request,
    encode_js_get_user_wx_phone_request, encode_js_get_user_wx_phone_request_with_profile,
    encode_js_login_request, encode_js_operate_wx_data_request, encode_js_refresh_session_request,
    encode_jsapi_preverify_request, encode_wxa_get_auth_info_request, mask_mobile_number,
    JsApiPreVerifyResult, JsAuthorizeResult, JsLoginResult, JsOperateWxDataResult,
    JsRefreshSessionResult, WxaAuthItem, WxaGetAuthInfoResult, CGI_JSAPI_PREVERIFY,
    CGI_JS_AUTHORIZE, CGI_JS_AUTHORIZE_CONFIRM, CGI_JS_GET_USER_WX_PHONE, CGI_JS_LOGIN,
    CGI_JS_OPERATE_WX_DATA, CGI_JS_REFRESH_SESSION, CGI_WXA_GET_AUTH_INFO, PATH_JSAPI_PREVERIFY,
    PATH_JS_AUTHORIZE, PATH_JS_AUTHORIZE_CONFIRM, PATH_JS_GET_USER_WX_PHONE, PATH_JS_LOGIN,
    PATH_JS_OPERATE_WX_DATA, PATH_JS_REFRESH_SESSION, PATH_WXA_GET_AUTH_INFO,
};
pub use crypto::{decrypt_wxapkg_if_needed, hmac_sha1, pbkdf2_hmac_sha1, sha1, V1MMWX_MAGIC};
pub use download::{
    decode_batch_get_download_url_response, decode_get_wxa_cdn_download_url_response,
    encode_batch_get_download_url_requests, encode_batch_get_download_url_requests_with_profile,
    encode_get_wxa_cdn_download_url_request, CdnDownloadUrlReqSpec, CdnDownloadUrlResult,
    DownloadRequestProfile, DownloadUrlItem, DownloadUrlReqSpec, SessionKeyMode,
    CGI_BATCH_GET_DOWNLOAD_URL, CGI_GET_WXA_CDN_DOWNLOAD_URL, PATH_BATCH_GET_DOWNLOAD_URL,
    PATH_GET_WXA_CDN_DOWNLOAD_URL, WXA_ANDROID_CLIENT_VERSION, WXA_IMAC_PLUGIN_CLIENT_VERSION,
    WXA_IOS_CLIENT_VERSION, WXA_MAC_CLIENT_VERSION, WXA_MAC_DEVICE_TYPE,
};
pub use launch::{scene, MiniProgramLaunchContext, MiniProgramReferrerInfo};
pub use usage_search::{
    build_wxa_pc_search_json, build_wxa_search_json, decode_get_wxa_usage_record_response,
    decode_h5_auth_response, decode_h5_ext_transfer_response,
    decode_update_wxa_usage_record_response, decode_web_search_response,
    encode_get_wxa_usage_record_request, encode_h5_auth_request,
    encode_h5_auth_request_with_profile, encode_h5_ext_transfer_request,
    encode_h5_ext_transfer_request_with_profile, encode_update_wxa_usage_record_request,
    encode_web_search_request, inspect_search_json_error, parse_miniprogram_search_json,
    strip_search_highlight_tags, H5AuthSession, H5ExtTransferReply, MiniProgramSearchItem,
    MiniProgramSearchPage, TransferCgiRoute, WxaUsageRecordItem, WxaUsageRecordList,
    CGI_ACCOUNT_SUG_SEARCH, CGI_ACCOUNT_WEB_SEARCH, CGI_GET_WXA_USAGE_RECORD, CGI_H5_AUTH,
    CGI_H5_EXT_TRANSFER, CGI_MM_PC_WEB_SEARCH, CGI_SEARCH_SUGGESTION, CGI_UPDATE_WXA_USAGE_RECORD,
    CGI_WEAPP_SUG_SEARCH, H5_AUTH_CONTEXT, H5_SEARCH_URL, H5_TRANSFER_CONTROL_DEFAULT,
    PATH_ACCOUNT_SUG_SEARCH, PATH_ACCOUNT_WEB_SEARCH, PATH_GET_WXA_USAGE_RECORD, PATH_H5_AUTH,
    PATH_H5_EXT_TRANSFER, PATH_MM_PC_WEB_SEARCH, PATH_SEARCH_SUGGESTION,
    PATH_UPDATE_WXA_USAGE_RECORD, PATH_WEAPP_SUG_SEARCH, WXA_SEARCH_BUSINESS_TYPE,
    WXA_SEARCH_CLI_VERSION, WXA_SEARCH_SCENE_GLOBAL, WXA_SEARCH_SCENE_WXAPP,
};
pub use wxapkg::{
    mime_type_for_path, normalize_asset_path, normalize_route, parse_app_config, AppConfig,
    GlobalConfig, MiniProgramPackage, PageConfigEntry, SubPackageEntry, TabBarConfig, TabBarItem,
    WindowConfig, MAX_PACKAGE_BYTES,
};

pub(crate) fn opt_str(fields: &[p::Field], number: u32) -> Result<Option<String>> {
    match p::optional_data(fields, number)? {
        Some(raw) if !raw.is_empty() => Ok(Some(String::from_utf8_lossy(raw).into_owned())),
        _ => Ok(None),
    }
}

pub(crate) fn opt_u64(fields: &[p::Field], number: u32) -> Result<Option<u64>> {
    match p::optional(fields, number)? {
        Some(p::Value::Varint(v)) => Ok(Some(*v)),
        _ => Ok(None),
    }
}

pub(crate) fn check_base(fields: &[p::Field]) -> Result<()> {
    ServiceRejected::check(Service::MiniProgram, p::base_code(fields)?)
}

pub(crate) fn encode_comm_request_source(scene: u32) -> Result<Vec<u8>> {
    p::message(&[
        p::uint(1, u64::from(scene)),
        p::uint(2, 0),
        p::uint(3, 1),
        p::uint(4, 0),
    ])
}

pub(crate) fn encode_wxa_external_info(scene: u32) -> Result<Vec<u8>> {
    p::message(&[p::uint(2, u64::from(scene)), p::uint(3, 1)])
}

pub(crate) fn decode_jsapi_base_response(raw: &[u8]) -> Result<(i64, String)> {
    let f = p::decode(raw)?;
    Ok((
        opt_u64(&f, 1)?.unwrap_or(0) as i64,
        opt_str(&f, 2)?.unwrap_or_default(),
    ))
}
