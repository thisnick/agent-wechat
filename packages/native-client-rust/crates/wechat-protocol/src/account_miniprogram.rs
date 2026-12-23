//! Account-owned Mini Program (`wxa*`), H5 transfer, and search RPC helpers.

use super::*;
use crate::miniprogram;

impl NativeClient {
    /// Fetch or incrementally sync Mini Program metadata (`wxaattrsync`, CGI 1151).
    pub async fn sync_wxa_attributes(
        &self,
        username: Option<&str>,
        app_id: Option<&str>,
        scene: u32,
        last_attr_version: Option<&[u8]>,
    ) -> Result<miniprogram::MiniProgramMetadata> {
        let user = username.map(str::to_owned);
        let aid = app_id.map(str::to_owned);
        let ver = last_attr_version.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_wxa_attr_sync_request_with_version(
                    state,
                    user.as_deref(),
                    aid.as_deref(),
                    scene,
                    ver.as_deref(),
                )?;
                Ok((
                    miniprogram::CGI_WXA_ATTR_SYNC,
                    Cow::Borrowed(miniprogram::PATH_WXA_ATTR_SYNC),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_wxa_attr_sync_response(&raw),
        )
        .await
    }

    /// Batch-sync metadata for multiple Mini Programs (`batchwxaattrsync`, CGI 1192).
    pub async fn batch_sync_wxa_attributes(
        &self,
        items: &[miniprogram::BatchWxaAttrSyncReqItem],
    ) -> Result<Vec<miniprogram::MiniProgramMetadata>> {
        let items = items.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_batch_wxa_attr_sync_request(state, &items)?;
                Ok((
                    miniprogram::CGI_BATCH_WXA_ATTR_SYNC,
                    Cow::Borrowed(miniprogram::PATH_BATCH_WXA_ATTR_SYNC),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_batch_wxa_attr_sync_response(&raw),
        )
        .await
    }

    /// Request launch authorization for a Mini Program (`launchwxaapp`, CGI 1122).
    pub async fn launch_wxa_app(
        &self,
        app_id: &str,
        version_type: u32,
        app_version: u32,
        scene: u32,
        page_path: Option<&str>,
    ) -> Result<miniprogram::LaunchActionResult> {
        let aid = app_id.to_owned();
        let path = page_path.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_launch_wxa_app_request(
                    state,
                    &aid,
                    version_type,
                    app_version,
                    scene,
                    path.as_deref(),
                )?;
                Ok((
                    miniprogram::CGI_LAUNCH_WXA_APP,
                    Cow::Borrowed(miniprogram::PATH_LAUNCH_WXA_APP),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_launch_wxa_app_response(&raw),
        )
        .await
    }

    /// Fetch download URLs for one or more `.wxapkg` packages (`batchgetwxadownloadurl`, CGI 1713).
    pub async fn batch_get_wxa_download_urls(
        &self,
        specs: &[miniprogram::DownloadUrlReqSpec],
        scene: u32,
    ) -> Result<Vec<miniprogram::DownloadUrlItem>> {
        let specs = specs.to_vec();
        self.account_single_rpc(
            move |state| {
                let body =
                    miniprogram::encode_batch_get_download_url_requests(state, &specs, scene)?;
                Ok((
                    miniprogram::CGI_BATCH_GET_DOWNLOAD_URL,
                    Cow::Borrowed(miniprogram::PATH_BATCH_GET_DOWNLOAD_URL),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_batch_get_download_url_response(&raw),
        )
        .await
    }

    /// Fetch a CDN download URL for one `.wxapkg` package (`getwxacdndownloadurl`, CGI 1139).
    pub async fn get_wxa_cdn_download_url(
        &self,
        spec: miniprogram::CdnDownloadUrlReqSpec,
    ) -> Result<miniprogram::CdnDownloadUrlResult> {
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_get_wxa_cdn_download_url_request(state, &spec)?;
                Ok((
                    miniprogram::CGI_GET_WXA_CDN_DOWNLOAD_URL,
                    Cow::Borrowed(miniprogram::PATH_GET_WXA_CDN_DOWNLOAD_URL),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_get_wxa_cdn_download_url_response(&raw),
        )
        .await
    }

    /// Resolve a Mini Program short link (`wxaapp_checkshortlink`, CGI 4428).
    pub async fn check_wxa_short_link(
        &self,
        short_link: &str,
        scene: u32,
        business_type: u32,
    ) -> Result<miniprogram::CheckShortLinkResult> {
        let link = short_link.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_check_short_link_request(
                    state,
                    &link,
                    scene,
                    business_type,
                )?;
                Ok((
                    miniprogram::CGI_WXA_CHECK_SHORT_LINK,
                    Cow::Borrowed(miniprogram::PATH_WXA_CHECK_SHORT_LINK),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_check_short_link_response(&raw),
        )
        .await
    }

    /// Resolve a business Mini Program launch target (`launchbizwxaapp`, CGI 1268).
    pub async fn launch_business_wxa_app(
        &self,
        business_type: &str,
        query: &str,
        referrer_appid: &str,
        referrer_url: &str,
        source: u32,
    ) -> Result<miniprogram::LaunchBusinessWxaappResult> {
        let btype = business_type.to_owned();
        let q = query.to_owned();
        let ref_app = referrer_appid.to_owned();
        let ref_url = referrer_url.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_launch_business_wxaapp_request(
                    state, &btype, &q, &ref_app, &ref_url, source,
                )?;
                Ok((
                    miniprogram::CGI_LAUNCH_BIZ_WXA_APP,
                    Cow::Borrowed(miniprogram::PATH_LAUNCH_BIZ_WXA_APP),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_launch_business_wxaapp_response(&raw),
        )
        .await
    }

    /// Obtain a Mini Program runtime session identifier (`getruntimesession`, CGI 3540).
    pub async fn get_wxa_runtime_session(&self, app_id: &str) -> Result<String> {
        let aid = app_id.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_get_runtime_session_request(state, &aid)?;
                Ok((
                    miniprogram::CGI_GET_RUNTIME_SESSION,
                    Cow::Borrowed(miniprogram::PATH_GET_RUNTIME_SESSION),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_get_runtime_session_response(&raw),
        )
        .await
    }

    /// Execute Mini Program `wx.login` (`js-login`, CGI 1029).
    pub async fn wxa_js_login(
        &self,
        app_id: &str,
        scopes: &[String],
        version_type: u32,
        scene: u32,
    ) -> Result<miniprogram::JsLoginResult> {
        let aid = app_id.to_owned();
        let scopes = scopes.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_js_login_request(
                    state,
                    &aid,
                    &scopes,
                    version_type,
                    scene,
                )?;
                Ok((
                    miniprogram::CGI_JS_LOGIN,
                    Cow::Borrowed(miniprogram::PATH_JS_LOGIN),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_js_login_response(&raw),
        )
        .await
    }

    /// Request Mini Program scope authorization (`js-authorize`, CGI 1157).
    pub async fn wxa_js_authorize(
        &self,
        app_id: &str,
        scopes: &[String],
        version_type: u32,
        scene: u32,
    ) -> Result<miniprogram::JsAuthorizeResult> {
        let aid = app_id.to_owned();
        let scopes = scopes.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_js_authorize_request(
                    state,
                    &aid,
                    &scopes,
                    version_type,
                    scene,
                )?;
                Ok((
                    miniprogram::CGI_JS_AUTHORIZE,
                    Cow::Borrowed(miniprogram::PATH_JS_AUTHORIZE),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_js_authorize_response(&raw),
        )
        .await
    }

    /// Confirm or deny Mini Program scope authorization (`js-authorize-confirm`, CGI 1158).
    pub async fn wxa_js_authorize_confirm(
        &self,
        app_id: &str,
        scopes: &[String],
        allow: bool,
        version_type: u32,
        scene: u32,
    ) -> Result<(i64, String)> {
        let aid = app_id.to_owned();
        let scopes = scopes.to_vec();
        let opt = if allow { 1 } else { 2 };
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_js_authorize_confirm_request(
                    state,
                    &aid,
                    &scopes,
                    opt,
                    version_type,
                    scene,
                )?;
                Ok((
                    miniprogram::CGI_JS_AUTHORIZE_CONFIRM,
                    Cow::Borrowed(miniprogram::PATH_JS_AUTHORIZE_CONFIRM),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_js_authorize_confirm_response(&raw),
        )
        .await
    }

    /// Query Mini Program authorization settings (`wxaapp_getauthinfo`, CGI 1115).
    pub async fn wxa_get_auth_info(
        &self,
        app_id: &str,
        username: Option<&str>,
    ) -> Result<miniprogram::WxaGetAuthInfoResult> {
        let aid = app_id.to_owned();
        let user = username.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                let body =
                    miniprogram::encode_wxa_get_auth_info_request(state, &aid, user.as_deref())?;
                Ok((
                    miniprogram::CGI_WXA_GET_AUTH_INFO,
                    Cow::Borrowed(miniprogram::PATH_WXA_GET_AUTH_INFO),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_wxa_get_auth_info_response(&raw),
        )
        .await
    }

    /// Call `js-operatewxdata` (CGI 1133).
    pub async fn wxa_js_operate_wx_data(
        &self,
        app_id: &str,
        data: &[u8],
        grant_scope: Option<&str>,
        version_type: u32,
        scene: u32,
    ) -> Result<miniprogram::JsOperateWxDataResult> {
        let aid = app_id.to_owned();
        let payload = data.to_vec();
        let scope = grant_scope.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_js_operate_wx_data_request(
                    state,
                    &aid,
                    &payload,
                    scope.as_deref(),
                    version_type,
                    scene,
                )?;
                Ok((
                    miniprogram::CGI_JS_OPERATE_WX_DATA,
                    Cow::Borrowed(miniprogram::PATH_JS_OPERATE_WX_DATA),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_js_operate_wx_data_response(&raw),
        )
        .await
    }

    /// Call `js-getuserwxphone` (CGI 1141).
    pub async fn wxa_js_get_user_wx_phone(
        &self,
        app_id: &str,
        data: &[u8],
    ) -> Result<miniprogram::JsOperateWxDataResult> {
        let aid = app_id.to_owned();
        let payload = data.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_js_get_user_wx_phone_request(state, &aid, &payload)?;
                Ok((
                    miniprogram::CGI_JS_GET_USER_WX_PHONE,
                    Cow::Borrowed(miniprogram::PATH_JS_GET_USER_WX_PHONE),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_js_operate_wx_data_response(&raw),
        )
        .await
    }

    /// Refresh a Mini Program login session (`js-refreshsession`, CGI 1196).
    pub async fn wxa_js_refresh_session(
        &self,
        app_id: &str,
        version_type: u32,
        scene: u32,
    ) -> Result<miniprogram::JsRefreshSessionResult> {
        let aid = app_id.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_js_refresh_session_request(
                    state,
                    &aid,
                    version_type,
                    scene,
                )?;
                Ok((
                    miniprogram::CGI_JS_REFRESH_SESSION,
                    Cow::Borrowed(miniprogram::PATH_JS_REFRESH_SESSION),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_js_refresh_session_response(&raw),
        )
        .await
    }

    /// Pre-verify JSAPI permissions (`jsapi-preverify`, CGI 1093).
    pub async fn wxa_jsapi_preverify(
        &self,
        app_id: &str,
        url: &str,
        jsapi_list: &[String],
        scene: u32,
    ) -> Result<miniprogram::JsApiPreVerifyResult> {
        let aid = app_id.to_owned();
        let page_url = url.to_owned();
        let apis = jsapi_list.to_vec();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_jsapi_preverify_request(
                    state, &aid, &page_url, &apis, scene,
                )?;
                Ok((
                    miniprogram::CGI_JSAPI_PREVERIFY,
                    Cow::Borrowed(miniprogram::PATH_JSAPI_PREVERIFY),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_jsapi_preverify_response(&raw),
        )
        .await
    }

    /// Fetch starred and recent Mini Program usage records (`getwxausagerecord`, CGI 1148).
    pub async fn get_wxa_usage_records(
        &self,
        history_count: u32,
    ) -> Result<miniprogram::WxaUsageRecordList> {
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_get_wxa_usage_record_request(state, history_count)?;
                Ok((
                    miniprogram::CGI_GET_WXA_USAGE_RECORD,
                    Cow::Borrowed(miniprogram::PATH_GET_WXA_USAGE_RECORD),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_get_wxa_usage_record_response(&raw),
        )
        .await
    }

    /// Add or delete a starred or recent Mini Program record (`updatewxausagerecord`, CGI 1149).
    pub async fn update_wxa_usage_record(
        &self,
        username: &str,
        version_type: u32,
        record_type: u32,
        scene: u32,
        is_delete: bool,
    ) -> Result<(i64, String)> {
        let user = username.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_update_wxa_usage_record_request(
                    state,
                    &user,
                    version_type,
                    record_type,
                    scene,
                    is_delete,
                )?;
                Ok((
                    miniprogram::CGI_UPDATE_WXA_USAGE_RECORD,
                    Cow::Borrowed(miniprogram::PATH_UPDATE_WXA_USAGE_RECORD),
                    body,
                ))
            },
            |_, raw| miniprogram::decode_update_wxa_usage_record_response(&raw),
        )
        .await
    }

    /// Obtain a short-lived `h5auth` token and dynamic routing table (CGI 5805).
    pub async fn h5_auth(&self, now_unix: u64) -> Result<miniprogram::H5AuthSession> {
        self.account_single_rpc(
            |state| {
                let body = miniprogram::encode_h5_auth_request(state)?;
                Ok((
                    miniprogram::CGI_H5_AUTH,
                    Cow::Borrowed(miniprogram::PATH_H5_AUTH),
                    body,
                ))
            },
            move |_, raw| miniprogram::decode_h5_auth_response(&raw, now_unix),
        )
        .await
    }

    /// Forward a proxied JSON request through `h5exttransfer` (CGI 6673 or dynamic route).
    #[allow(clippy::too_many_arguments)]
    pub async fn h5_ext_transfer(
        &self,
        auth: &miniprogram::H5AuthSession,
        scope: &str,
        target_cgi_id: u32,
        target_url: &str,
        req_json: &str,
        h5_url: &str,
        control_byte: u64,
    ) -> Result<miniprogram::H5ExtTransferReply> {
        let (cgi_id, cgi_path) = auth.resolve_route(scope);
        let token = auth.token.clone();
        let scope = scope.to_owned();
        let target_url = target_url.to_owned();
        let req_json = req_json.to_owned();
        let h5_url = h5_url.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = miniprogram::encode_h5_ext_transfer_request(
                    state,
                    &token,
                    &scope,
                    target_cgi_id,
                    &target_url,
                    &req_json,
                    &h5_url,
                    control_byte,
                )?;
                Ok((cgi_id, Cow::Owned(cgi_path), body))
            },
            |_, raw| miniprogram::decode_h5_ext_transfer_response(&raw),
        )
        .await
    }

    /// Call a direct `mmsearch-bin` CGI (`6423`, `1161`, `13348`, `19524`, or `23542`).
    #[allow(clippy::too_many_arguments)]
    pub async fn wxa_web_search(
        &self,
        cgi_id: u16,
        path: &'static str,
        keyword: &str,
        offset: u32,
        business_type: u64,
        scene: u32,
        search_id: &str,
        session_id: &str,
        language: &str,
    ) -> Result<(u32, String, bool)> {
        let keyword = keyword.to_owned();
        let search_id = search_id.to_owned();
        let session_id = session_id.to_owned();
        let language = language.to_owned();
        self.account_single_rpc(
            move |_| {
                let body = miniprogram::encode_web_search_request(
                    &keyword,
                    offset,
                    business_type,
                    scene,
                    &search_id,
                    &session_id,
                    &language,
                )?;
                Ok((cgi_id, Cow::Borrowed(path), body))
            },
            |_, raw| miniprogram::decode_web_search_response(&raw),
        )
        .await
    }
}
