//! Sending a pat through `POST /sends` (`kind: "pat"`, CGI 849 `sendpat`).
//! A child of runtime so the send intent uses the actual `SendPayload` type.
//!
//! The server doesn't echo a pat to the sender's devices, so the account's own
//! row is built from the reply, as the official client does: `status` 4, the
//! local send time and no MsgSource. The reply is kept, sealed, from the moment
//! it arrives until that row is written, so recovery can write it later.
use super::*;
use crate::pats::{PatRow, PatSendRequest, PatTarget, ResolvedPatSend};
use wechat_profile::MessageQuery;

/// The runtime key holding a pat send's sealed reply.
fn reply_key(id: &str) -> String {
    format!("pat-send-reply:{id}")
}

/// An accepted reply as kept until the account's own row is written: the
/// server-filled sysmsg and the local time the reply arrived, which the
/// official client uses as the pat's create time.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptPatReply {
    sysmsg: String,
    sent_at: u32,
}

/// The patted member's newest saved message in the chat with an avatar to
/// click: not a system line or another pat. Up to 1000 messages are read.
fn latest_from(
    reader: &wechat_profile::ProfileReader,
    thread: &str,
    user: &str,
    own: &str,
) -> Result<Option<wechat_profile::Message>> {
    let mut cursor = None;
    for _ in 0..5 {
        let page = reader.messages(&MessageQuery {
            chat: Some(thread.into()),
            own_username: Some(own.into()),
            limit: Some(200),
            cursor,
            message_type: None,
        })?;
        if let Some(found) = page.items.into_iter().find(|message| {
            message.sender.as_deref() == Some(user)
                && message.message_type < crate::pats::SYSTEM_TYPE_MIN
                && !crate::pats::is_pat(message)
        }) {
            return Ok(Some(found));
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    Ok(None)
}

impl Core {
    /// Pat a member of a chat (拍一拍). The pat is submitted once; a lost
    /// reply leaves the send `needs_review` instead of patting again.
    pub async fn send_pat(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: PatSendRequest,
    ) -> Result<SendIntent> {
        request.validate()?;
        // A replay returns the sealed send even if the reference message
        // later changes or is removed.
        if let Ok(prior) = self.store.send_by_key(account, key) {
            let sealed = self.store.send_payload(account, &prior.id)?;
            let old: SendPayload = serde_json::from_slice(&self.vault.open_record(
                account,
                "send-payload",
                &sealed,
            )?)?;
            if old.thread_id != request.thread_id()
                || old.pat.as_ref().map(|pat| &pat.request) != Some(&request)
            {
                bail!(codes::IDEMPOTENCY_CONFLICT);
            }
            return Ok(prior);
        }
        if self.media_job_by_key(account, key).is_ok() {
            bail!(codes::IDEMPOTENCY_CONFLICT);
        }
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        // Finding the reference message reads the profile; keep it off the
        // async worker.
        let resolved = {
            let (core, account, request) = (self.clone(), account.to_owned(), request.clone());
            blocking(move || core.resolve_pat(&account, &request)).await?
        };
        let destination = request.thread_id().to_owned();
        let options = SendOptions {
            pat: Some(resolved),
            ..Default::default()
        };
        self.queue_message_send(account, key, &destination, "", options)
            .await
    }

    /// Fix the reference message and the client ID, `<chat>_<reference
    /// create time>_<reference local ID>_<now in ms>`, as the official client
    /// builds it from the message whose avatar was clicked.
    fn resolve_pat(&self, account: &str, request: &PatSendRequest) -> Result<ResolvedPatSend> {
        let PatSendRequest::Pat {
            thread_id,
            user_id,
            reference_message_id,
        } = request;
        let own = self.account_state(account)?.own_username.clone();
        // In a direct chat only the peer or this account can be patted.
        anyhow::ensure!(
            crate::pats::is_group(thread_id) || user_id == thread_id || *user_id == own,
            codes::INVALID_PAT_REQUEST
        );
        let reader = self.profile_reader(account)?;
        let reference = match reference_message_id {
            Some(id) => crate::source_message_id(id)
                .ok()
                .and_then(|source| reader.message(&source, Some(&own)).ok()),
            None => latest_from(&reader, thread_id, user_id, &own)?,
        }
        .filter(|message| {
            message.peer.as_deref() == Some(thread_id.as_str())
                && message.sender.as_deref() == Some(user_id.as_str())
        })
        .context(codes::PAT_REFERENCE_UNAVAILABLE)?;
        let created = u32::try_from(reference.create_time)
            .ok()
            .filter(|time| *time > 0)
            .context(codes::PAT_REFERENCE_UNAVAILABLE)?;
        let local = reference
            .id
            .local_id
            .parse::<u32>()
            .ok()
            .filter(|id| *id > 0)
            .context(codes::PAT_REFERENCE_UNAVAILABLE)?;
        let sent_at_ms = u64::try_from(chrono::Utc::now().timestamp_millis())?;
        Ok(ResolvedPatSend {
            request: request.clone(),
            chat: thread_id.clone(),
            patted: user_id.clone(),
            client_id: wechat_protocol::pat::pat_client_id(thread_id, created, local, sent_at_ms),
        })
    }

    /// Keep an accepted reply, sealed, before the send is marked accepted, and
    /// say how it went. A reply without a server ID or a readable sysmsg can't
    /// be matched to a row, so the send is left for review.
    pub(super) fn keep_pat_reply(
        &self,
        account: &str,
        id: &str,
        reply: &wechat_protocol::pat::SendPatResponse,
    ) -> Result<SendReceipt> {
        let correlated =
            reply.server_message_id.is_some() && crate::pats::parse_sysmsg(&reply.sysmsg).is_some();
        if reply.accepted && correlated {
            let key = reply_key(id);
            let kept = KeptPatReply {
                sysmsg: reply.sysmsg.clone(),
                sent_at: wechat_protocol::wire::unix_time()?,
            };
            let sealed = self
                .vault
                .seal(account, &key, &serde_json::to_vec(&kept)?)?;
            self.store.put_runtime(account, &key, &sealed)?;
        }
        Ok(SendReceipt {
            accepted: reply.accepted,
            correlated,
            server_message_id: reply.server_message_id.clone(),
            service_code: reply.service_code,
        })
    }

    /// Store the account's own pat from its kept reply and announce it. When
    /// an echo of the pat is already stored, that row is the send's message.
    pub(super) fn project_pat_send(
        &self,
        account: &str,
        id: &str,
        payload: &SendPayload,
        server: &str,
        receipt: &str,
    ) -> Result<wechat_profile::SourceMessageId> {
        let pat = payload
            .pat
            .as_ref()
            .context(codes::PAT_SEND_REPLY_UNAVAILABLE)?;
        let key = reply_key(id);
        let sealed = self
            .store
            .runtime(account, &key)?
            .context(codes::PAT_SEND_REPLY_UNAVAILABLE)?;
        let kept: KeptPatReply =
            serde_json::from_slice(&self.vault.open_record(account, &key, &sealed)?)?;
        let info =
            crate::pats::parse_sysmsg(&kept.sysmsg).context(codes::PAT_SEND_REPLY_UNAVAILABLE)?;
        let own = self.account_state(account)?.own_username.clone();
        let title = crate::pats::render_with(&self.profile_reader(account)?, &info, &pat.chat);
        let content = crate::pats::content_document(&title, &info);
        let to = if info.chat.is_empty() {
            pat.chat.clone()
        } else {
            info.chat.clone()
        };
        let row = PatRow {
            created_at: i64::from(kept.sent_at),
            status: crate::pats::OWN_PAT_STATUS,
            server_seq: 0,
            content: &content,
            source: b"",
        };
        let target = PatTarget {
            thread: &pat.chat,
            from: &own,
            to: &to,
            sender: &own,
            server_id: server,
        };
        let source = match self.store_pat_row(account, receipt, &target, &row, &title)? {
            Some(source) => source,
            None => {
                let (location, keys) = self.profile_location_keys(account)?;
                let options = self.write_options(account, receipt)?;
                wechat_profile::find_projected_message(
                    &location, &keys, &pat.chat, server, &options,
                )?
                .context(codes::PAT_SEND_REPLY_UNAVAILABLE)?
            }
        };
        let message = crate::message_id(&source)?;
        self.store.append_event_once(
            account,
            &format!("message:{message}"),
            &crate::MessageCommittedEvent {
                direction: crate::MessageDirection::Outgoing,
                message_id: message.clone(),
                origin: "local_send".into(),
                thread_id: pat.chat.clone(),
            },
        )?;
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(source)
    }
}
