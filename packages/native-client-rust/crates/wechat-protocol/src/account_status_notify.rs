//! Account-owned conversation marks sent through `statusnotify` (CGI 251).
use super::*;

impl NativeClient {
    /// Tell the account's other devices that a conversation was marked unread,
    /// or read without naming a message. Sent once; the server does not echo
    /// the mark back to this session, so the caller records it locally.
    pub async fn notify_session_mark(
        &self,
        notification: &crate::SessionMarkNotification,
    ) -> Result<crate::SessionReadReply> {
        let notification = notification.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    super::super::status_notify::CGI,
                    Cow::Borrowed(super::super::status_notify::PATH),
                    super::super::status_notify::mark_request(state, &notification)?,
                ))
            },
            |_, raw| super::super::status_notify::response(&raw),
        )
        .await
    }
}
