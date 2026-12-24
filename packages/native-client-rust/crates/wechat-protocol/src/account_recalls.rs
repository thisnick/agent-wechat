//! Account-owned recall requests: one message (CGI 594) or several of one chat
//! (CGI 24609).
use super::*;

impl NativeClient {
    pub async fn recall_message(
        &self,
        request: &crate::MessageRecall,
    ) -> Result<crate::MessageRecallReply> {
        let request = request.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    super::super::revoke::CGI,
                    Cow::Borrowed(super::super::revoke::PATH),
                    super::super::revoke::request(state, &request)?,
                ))
            },
            |_, raw| super::super::revoke::response(&raw),
        )
        .await
    }

    /// Recall several own messages of one chat (`batchrevokemsg`, CGI 24609).
    ///
    /// Returns one entry per server ID, in request order. `None` means the reply
    /// does not say what happened to that message. Never resend after an error.
    pub async fn recall_messages(
        &self,
        request: &crate::BatchMessageRecall,
    ) -> Result<Vec<Option<crate::MessageRecallReply>>> {
        let (sent, expected) = (request.clone(), request.clone());
        self.account_single_rpc(
            move |state| {
                Ok((
                    super::super::revoke::batch::CGI,
                    Cow::Borrowed(super::super::revoke::batch::PATH),
                    super::super::revoke::batch::request(state, &sent)?,
                ))
            },
            move |_, raw| super::super::revoke::batch::response(&expected, &raw),
        )
        .await
    }
}
