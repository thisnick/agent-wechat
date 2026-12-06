//! App-message sends that carry a msgsource and read the reply's server time.
use super::*;

impl NativeClient {
    /// Submit one type-`49` application message over CGI `222` with AppMsg field `12`
    /// (msgsource), as the official client sends a Group Note, and read the server create time
    /// from the reply. No automatic renewal or retry is performed; a lost reply is an uncertain
    /// outcome.
    pub async fn send_app_msg_with_source(
        &self,
        params: &crate::forward::AppMsgSendParams,
        msg_source: Option<&str>,
    ) -> Result<crate::forward::AppMsgSendReply> {
        let req_params = params.clone();
        let client_id_dec = params.client_id.clone();
        let source = msg_source.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                Ok((
                    222,
                    Cow::Borrowed("/cgi-bin/micromsg-bin/sendappmsg"),
                    crate::forward::app_msg_send_request_with_source(
                        state,
                        &req_params,
                        source.as_deref(),
                    )?,
                ))
            },
            move |_, raw| crate::forward::decode_app_msg_send(&raw, &client_id_dec),
        )
        .await
    }
}
