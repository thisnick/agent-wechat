//! Account-owned web page authorization (`geta8key` family).
use super::*;
use crate::webview_a8key;

impl NativeClient {
    /// Ask WeChat to authorize an http or https address for the signed-in account. The reply
    /// is credential material for the account's web session.
    pub async fn resolve_web_a8key(
        &self,
        request: &webview_a8key::WebA8KeyRequest,
    ) -> Result<webview_a8key::WebA8KeyResponse> {
        let request = request.clone();
        let route = webview_a8key::select_route(&request.url, request.op_code)?;
        self.account_single_rpc(
            move |state| {
                let (route, body) = webview_a8key::encode_get_a8key_request(state, &request)?;
                Ok((route.cgi_id(), Cow::Borrowed(route.path()), body))
            },
            move |_, raw| webview_a8key::decode_get_a8key_response(&raw, route),
        )
        .await
    }
}
