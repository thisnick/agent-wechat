//! Account-owned extended `statusnotify` requests (CGI 251 opcodes 13, 19, and 20).
use super::*;

impl NativeClient {
    /// Send a cross-device mark-conversation-unread notification via `statusnotify` (opcode 13).
    pub async fn send_thread_mark_unread(
        &self,
        notification: &crate::ThreadMarkUnreadNotification,
    ) -> Result<crate::SessionReadReply> {
        let notification = notification.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    super::super::status_notify::CGI,
                    Cow::Borrowed(super::super::status_notify::PATH),
                    super::super::status_notify::mark_unread_request(state, &notification)?,
                ))
            },
            |_, raw| super::super::status_notify::response(&raw),
        )
        .await
    }

    /// Send a chat migration lifecycle notification via `statusnotify` (opcode 19 or 20).
    pub async fn send_migration_status_notify(
        &self,
        notification: &crate::MigrationStatusNotification,
    ) -> Result<crate::SessionReadReply> {
        let notification = notification.clone();
        self.account_single_rpc(
            move |state| {
                Ok((
                    super::super::status_notify::CGI,
                    Cow::Borrowed(super::super::status_notify::PATH),
                    super::super::status_notify::migration_status_request(state, &notification)?,
                ))
            },
            |_, raw| super::super::status_notify::response(&raw),
        )
        .await
    }
}
