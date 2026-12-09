//! Submitting a send whose payload holds its kind's exact content: a Group
//! Note, a quote, a contact card, a pat, a share or a text with mentions, and
//! the request hash that makes it idempotent. A child of runtime so it uses
//! the actual `SendPayload` type.
use super::*;

impl SendPayload {
    /// The idempotency hash of the request that queued this send: the kind's
    /// own request for a share, contact card, Group Note or pat; otherwise the
    /// chat, the text and the quote and mentions as requested.
    pub(super) fn request_hash(
        &self,
        quote: Option<&crate::QuoteSendReference>,
        mentions: Option<&crate::TextMentions>,
    ) -> Result<String> {
        let (destination, text) = (&self.thread_id, &self.text);
        let request = match (&self.share, &self.contact_card, &self.group_note) {
            (Some(share), _, _) => serde_json::to_vec(share)?,
            (_, Some(card), _) => serde_json::to_vec(&card.request)?,
            (_, _, Some(note)) => serde_json::to_vec(&note.request)?,
            (None, None, None) if self.pat.is_some() => {
                serde_json::to_vec(&self.pat.as_ref().map(|p| &p.request))?
            }
            (None, None, None) => match quote {
                Some(reference) => {
                    let mut input = json!({"threadId":destination,"text":text,"quote":reference});
                    if let Some(mentions) = mentions {
                        input["mentions"] = serde_json::to_value(mentions)?;
                    }
                    serde_json::to_vec(&input)?
                }
                None => match mentions {
                    Some(request) => serde_json::to_vec(
                        &json!({"threadId":destination,"text":text,"mentions":request}),
                    )?,
                    None => serde_json::to_vec(&json!({"threadId":destination,"text":text}))?,
                },
            },
        };
        Ok(format!("{:x}", Sha256::digest(request)))
    }
}

impl Core {
    /// Submit one sealed send once. `Ok(None)` for plain text, which
    /// `perform_send` submits under its own admission guard. An outer error
    /// stops before submission; an inner one leaves the outcome unknown. An
    /// accepted Group Note sets `server_time` to the reply's create time,
    /// which its own row takes.
    pub(super) fn submit_sealed_send(
        &self,
        native: &dyn crate::upstream::Upstream,
        state: &mut AccountState,
        payload: &SendPayload,
        account: &str,
        id: &str,
        server_time: &mut Option<u32>,
    ) -> Result<Option<Result<SendReceipt>>> {
        Ok(Some(if let Some(note) = &payload.group_note {
            Self::submit_group_note(native, state, payload, note).map(|(receipt, time)| {
                *server_time = time;
                receipt
            })
        } else if let Some(quote) = &payload.quote {
            native
                .send_quote(
                    state,
                    &payload.thread_id,
                    &payload.client_id.to_string(),
                    payload.created_at,
                    &quote.xml,
                    payload.mentions.as_ref().map(|m| m.source.as_str()),
                )
                .map(|result| SendReceipt {
                    accepted: result.status
                        == wechat_protocol::media_send::SendStatus::ServerAccepted,
                    correlated: result.client_id_matches == Some(true),
                    server_message_id: result.server_message_id,
                })
        } else if let Some(card) = &payload.contact_card {
            native
                .send_contact_card(
                    state,
                    &payload.thread_id,
                    &card.xml,
                    card.msg_type,
                    payload.created_at,
                    payload.client_id,
                )
                .map(|result| SendReceipt {
                    accepted: result.accepted,
                    correlated: result.returned_destination_matches
                        && result.returned_client_id_matches,
                    server_message_id: result.server_message_id,
                })
        } else if let Some(pat) = &payload.pat {
            native
                .send_pat(state, &pat.chat, &pat.patted, &pat.client_id)
                .and_then(|reply| self.keep_pat_reply(account, id, &reply))
        } else if let Some(share) = &payload.share {
            let xml = share.xml(&state.own_username)?;
            share
                .submit(
                    native,
                    state,
                    &payload.thread_id,
                    &payload.client_id.to_string(),
                    payload.created_at,
                    xml,
                )
                .map(|result| SendReceipt {
                    accepted: result.status
                        == wechat_protocol::media_send::SendStatus::ServerAccepted,
                    correlated: result.client_id_matches == Some(true),
                    server_message_id: result.server_message_id,
                })
        } else if let Some(mentions) = &payload.mentions {
            native
                .send_text_with_source(
                    state,
                    &payload.thread_id,
                    &mentions.text,
                    payload.created_at,
                    payload.client_id,
                    &mentions.source,
                )
                .map(|result| SendReceipt {
                    accepted: result.accepted,
                    correlated: result.returned_destination_matches
                        && result.returned_client_id_matches,
                    server_message_id: result.server_message_id,
                })
        } else {
            return Ok(None);
        }))
    }
}
