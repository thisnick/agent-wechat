//! Account-owned requests of WeChat ClawBot chats, which have their own sync
//! and send services.
use super::*;
use crate::byp_send::ClawBotMessage;
use crate::transport::MaybeSend;

impl NativeClient {
    /// Read the ClawBot page after `position` (CGI 3673, `bypsync`).
    pub async fn clawbot_sync(&self, position: &[u8]) -> Result<crate::byp_sync::BypSyncPage> {
        let position = position.to_vec();
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::byp_sync::CGI,
                    Cow::Borrowed(crate::byp_sync::PATH),
                    crate::byp_sync::request(state, &position)?,
                ))
            },
            |_, raw| crate::byp_sync::response(&raw),
        )
        .await
    }

    /// Send one message to a ClawBot chat (CGI 3862, `bypsend`), checking
    /// `before_submit` right before transport handoff. No retry is performed.
    pub async fn send_clawbot<F>(
        &self,
        destination: &str,
        client_id: &str,
        message: ClawBotMessage,
        before_submit: F,
    ) -> Result<crate::media_send::MediaSendResult>
    where
        F: FnOnce() -> Result<()> + MaybeSend + 'static,
    {
        let (destination, client_id) = (destination.to_owned(), client_id.to_owned());
        self.account_single_rpc_guarded(
            move |state| {
                Ok((
                    crate::byp_send::CGI,
                    Cow::Borrowed(crate::byp_send::PATH),
                    crate::byp_send::request(state, &destination, &client_id, &message)?,
                ))
            },
            |_, raw| crate::byp_send::response(&raw),
            before_submit,
        )
        .await
    }

    /// Tell the account's other devices a ClawBot chat was read, once.
    pub async fn notify_clawbot_read(
        &self,
        notification: &crate::SessionReadNotification,
    ) -> Result<crate::SessionReadReply> {
        let notification = notification.clone();
        self.clawbot_status(move |state| crate::byp_send::read_request(state, &notification))
            .await
    }

    /// Tell the account's other devices a ClawBot chat was marked unread, or
    /// that its mark was taken away, once.
    pub async fn notify_clawbot_mark(
        &self,
        notification: &crate::SessionMarkNotification,
    ) -> Result<crate::SessionReadReply> {
        let notification = notification.clone();
        self.clawbot_status(move |state| crate::byp_send::mark_request(state, &notification))
            .await
    }

    async fn clawbot_status<F>(&self, request: F) -> Result<crate::SessionReadReply>
    where
        F: FnOnce(&AccountState) -> Result<Vec<u8>> + MaybeSend + 'static,
    {
        self.account_single_rpc(
            move |state| {
                Ok((
                    crate::byp_send::CGI,
                    Cow::Borrowed(crate::byp_send::PATH),
                    request(state)?,
                ))
            },
            |_, raw| crate::client::status_notify::response(&raw),
        )
        .await
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::super::tests::{
        client, synthetic_business_reply, synthetic_short_session, MockClock, ScriptedShortHttp,
        UnusedStreamTransport,
    };
    use super::*;
    use crate::protobuf as p;

    /// Only the chat a message goes to decides its service, not its text.
    #[tokio::test]
    async fn a_text_to_a_friend_may_name_a_clawbot_chat() {
        let initial = client().export_account_state().unwrap();
        let session = synthetic_short_session();
        let item = p::message(&[
            p::int32(1, 0),
            p::bytes(2, &p::bytes(1, b"friend")),
            p::uint(3, 1),
            p::uint(4, 7),
            p::uint(5, 1),
            p::uint(6, 1),
            p::uint(7, 1),
            p::uint(8, 9),
        ])
        .unwrap();
        let reply = p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &item),
        ])
        .unwrap();
        let http = Arc::new(ScriptedShortHttp {
            session: session.clone(),
            responses: Mutex::new(
                [Ok(synthetic_business_reply(&initial, 522, b"", &reply))].into(),
            ),
            seen_paths: Mutex::default(),
            seen_packets: Mutex::default(),
        });
        let clock = Arc::new(MockClock(100.into()));
        let transport = crate::transport::ProtocolTransport::new(
            Arc::new(UnusedStreamTransport),
            http.clone(),
            clock,
        );
        let client =
            NativeClient::from_account_with_transport(initial, NativeOptions::default(), transport)
                .unwrap();
        let owned = client.owned_account().unwrap();
        owned
            .short_link
            .put_at_ms("long.weixin.qq.com", session, 100);
        let options = TextSendOptions {
            created_at: 1,
            client_message_id: 7,
            source: None,
        };
        let sent = client.send_text("friend", "its ID is bot@weclaw", options);
        assert!(sent.await.unwrap().accepted);
        let path = "/cgi-bin/micromsg-bin/newsendmsg";
        assert_eq!(*http.seen_paths.lock().unwrap(), [path]);
    }
}
