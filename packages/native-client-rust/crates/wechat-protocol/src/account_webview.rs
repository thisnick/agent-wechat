//! Account-owned authenticated web-page authorization (`geta8key` family).
use super::*;
use crate::webview_a8key;

impl NativeClient {
    /// Ask WeChat to authorize an HTTP or HTTPS URL for the signed-in account.
    pub async fn resolve_web_a8key(
        &self,
        request: &webview_a8key::WebA8KeyRequest,
        platform: &str,
    ) -> Result<webview_a8key::WebA8KeyResponse> {
        let request = request.clone();
        let fallback = request.url.clone();
        let language = request.language.clone();
        let platform = platform.to_owned();
        let route = webview_a8key::select_route(&request.url, request.op_code)?;
        self.account_single_rpc(
            move |state| {
                let (route, body) = webview_a8key::encode_get_a8key_request(state, &request)?;
                Ok((route.cgi_id(), Cow::Borrowed(route.path()), body))
            },
            move |state, raw| {
                webview_a8key::decode_get_a8key_response(
                    &raw,
                    &fallback,
                    route,
                    &state.own_username,
                    state.device.client_version as u32,
                    &platform,
                    &language,
                )
            },
        )
        .await
    }
}
