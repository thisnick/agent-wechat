//! Sends to WeChat ClawBot chats, which go through their own service.
use super::*;
use crate::upstream::media::{MediaBody, MediaSubmission};
use wechat_protocol::byp_send::ClawBotMessage;
use wechat_protocol::media_send::{MediaSendResult, SendStatus};
use wechat_protocol::TextSendResult;

/// The reply repeats neither the chat nor the client ID. The exchange itself
/// ties it to its request, so an accepted one matches.
pub(super) fn text_result(sent: MediaSendResult) -> TextSendResult {
    let accepted = sent.status == SendStatus::ServerAccepted;
    TextSendResult {
        accepted,
        outer_code: sent.service_code,
        item_code: None,
        server_message_id: sent.server_message_id,
        returned_destination_matches: accepted,
        returned_client_id_matches: accepted,
    }
}

impl BoundUpstream {
    pub(super) fn send_clawbot(
        &self,
        state: &mut AccountState,
        destination: &str,
        client_id: &str,
        message: ClawBotMessage,
        before_submit: crate::upstream::TextSendGuard,
    ) -> Result<MediaSendResult> {
        mirror(&self.client, state, async |request| {
            request
                .send_clawbot(destination, client_id, message, before_submit)
                .await
        })
    }

    pub(super) fn submit_clawbot_media(
        &self,
        state: &mut AccountState,
        input: MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        anyhow::ensure!(
            input.quote.is_none() && input.group.is_none(),
            wechat_error::codes::CLAWBOT_SEND_UNSUPPORTED
        );
        let message = match input.body {
            MediaBody::File {
                upload,
                reservation: None,
            } => ClawBotMessage::File(Box::new(upload.clone())),
            MediaBody::Image(upload) => ClawBotMessage::Image(Box::new(upload.clone())),
            MediaBody::Video { upload, seconds } => ClawBotMessage::Video {
                upload: Box::new(upload.clone()),
                play_seconds: seconds,
            },
            MediaBody::UploadedVoice {
                upload,
                duration_ms,
            } => ClawBotMessage::Voice {
                upload: Box::new(upload.clone()),
                duration_ms,
            },
            // A reserved file, or a voice note that was not uploaded first.
            MediaBody::File { .. } | MediaBody::Voice { .. } => {
                anyhow::bail!(wechat_error::codes::CLAWBOT_SEND_UNSUPPORTED)
            }
        };
        let guard = Box::new(|| Ok(()));
        self.send_clawbot(state, input.destination, input.client_id, message, guard)
    }
}
