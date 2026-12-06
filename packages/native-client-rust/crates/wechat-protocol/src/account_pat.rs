//! Account-owned pat request (CGI 849 `sendpat`).
use super::*;

impl NativeClient {
    /// Send one pat: `chat` is the peer in a direct chat or the chatroom in a
    /// group, `patted` the member being patted. A lost reply is an uncertain
    /// outcome; never retry it. The reply carries the server-worded sysmsg and
    /// the pat's server message ID, which the sender's devices don't get
    /// through sync.
    pub async fn send_pat(
        &self,
        chat: &str,
        patted: &str,
        client_id: &str,
    ) -> Result<crate::pat::SendPatResponse> {
        let (chat, patted, client_id) = (chat.to_owned(), patted.to_owned(), client_id.to_owned());
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::pat::CGI,
                    Cow::Borrowed(crate::pat::PATH),
                    crate::pat::send_pat_request(state, &chat, &patted, &client_id)?,
                ))
            },
            |_, raw| crate::pat::decode_send_pat_response(&raw),
        )
        .await
    }
}
