//! Group Note sends ride the text-send intent: one sealed payload, one submission, never
//! retried, and an uncertain outcome stops at `needs_review`. A child of runtime so the
//! intent uses the actual `SendPayload` type, queue, worker and projection.
use super::*;
use crate::group_note_send::{GroupNoteSendRequest, ResolvedGroupNoteSend, MSG_SOURCE};
use anyhow::ensure;

impl Core {
    /// Start a Group Note or add our entry to one in a group.
    pub async fn send_group_note(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: GroupNoteSendRequest,
    ) -> Result<SendIntent> {
        request.validate()?;
        // A replay uses the sealed note even if the copy it joined later changes or goes.
        if let Ok(prior) = self.store.send_by_key(account, key) {
            let sealed = self.store.send_payload(account, &prior.id)?;
            let old: SendPayload = serde_json::from_slice(&self.vault.open_record(
                account,
                "send-payload",
                &sealed,
            )?)?;
            ensure!(
                old.thread_id == request.destination()
                    && old.group_note.as_ref().map(|note| &note.request) == Some(&request),
                codes::IDEMPOTENCY_CONFLICT
            );
            return Ok(prior);
        }
        if self.media_job_by_key(account, key).is_ok() {
            bail!(codes::IDEMPOTENCY_CONFLICT);
        }
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        let (resolve_account, resolve_request) = (account.to_owned(), request.clone());
        let resolved = self
            .read(account, move |core| {
                core.resolve_group_note(&resolve_account, &resolve_request)
            })
            .await?;
        let destination = request.destination().to_owned();
        // A join builds on the newest stored copy. An earlier entry of ours that is not stored
        // yet would be left out of it, so wait for that send first.
        for sealed in self.store.unsettled_send_payloads(account, &destination)? {
            let pending: SendPayload = serde_json::from_slice(&self.vault.open_record(
                account,
                "send-payload",
                &sealed,
            )?)?;
            ensure!(
                pending
                    .group_note
                    .is_none_or(|note| note.note_id != resolved.note_id),
                codes::GROUP_NOTE_SEND_PENDING
            );
        }
        self.queue_message_send(
            account,
            key,
            &destination,
            "",
            SendOptions {
                group_note: Some(resolved),
                ..Default::default()
            },
        )
        .await
    }

    /// Submit one Group Note: CGI 222 with the official msgsource in AppMsg field 12. Returns
    /// the receipt and the server create time of an accepted note.
    pub(super) fn submit_group_note(
        native: &dyn crate::upstream::Upstream,
        state: &mut AccountState,
        payload: &SendPayload,
        note: &ResolvedGroupNoteSend,
    ) -> Result<(SendReceipt, Option<u32>)> {
        let params = wechat_protocol::forward::AppMsgSendParams {
            destination: payload.thread_id.clone(),
            client_id: payload.client_id.to_string(),
            created_at: payload.created_at,
            subtype: crate::group_notes::SUBTYPE.unsigned_abs(),
            content_xml: note.xml.clone(),
            md5: None,
            file_type: None,
            msg_forward_type: 2,
        };
        let (result, server_time) =
            native.send_app_msg_with_source(state, &params, Some(MSG_SOURCE))?;
        Ok((
            SendReceipt {
                accepted: result.status == wechat_protocol::media_send::SendStatus::ServerAccepted,
                correlated: result.client_id_matches == Some(true),
                server_message_id: result.server_message_id,
            },
            server_time,
        ))
    }

    /// Store our own copy of an accepted note. The sender gets no sync echo, so the row comes
    /// from the reply: its server ID, and its create time when the reply was read in this run.
    /// A projection recovered after a restart uses the client time instead.
    pub(super) fn project_group_note(
        &self,
        account: &str,
        payload: &SendPayload,
        note: &ResolvedGroupNoteSend,
        server: &str,
        receipt: &str,
        server_time: Option<u32>,
    ) -> Result<wechat_profile::SourceMessageId> {
        self.project_accepted_media_source(
            account,
            &payload.thread_id,
            49,
            &crate::xml_writer::wrap_msg(&note.xml),
            &note.summary,
            u64::from(server_time.unwrap_or(payload.created_at)),
            server,
            receipt,
            Some(MSG_SOURCE),
        )
    }
}
