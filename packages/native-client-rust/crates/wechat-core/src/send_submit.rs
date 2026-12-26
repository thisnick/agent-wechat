//! Submitting a send whose payload holds its kind's exact content: a Group
//! Note, a quote, a contact card, a location, a pat, a share or a text with mentions, and
//! the request hash that makes it idempotent. A child of runtime so it uses
//! the actual `SendPayload` type.
use super::*;
use wechat_protocol::{
    media_send::{MediaSendResult, SendStatus},
    wire::TextSendResult,
};

/// How WeChat answered a send.
pub(super) struct SendReceipt {
    pub(super) accepted: bool,
    pub(super) correlated: bool,
    pub(super) server_message_id: Option<String>,
    /// WeChat's result code, 0 for an accepted send.
    pub(super) service_code: i32,
}

impl From<TextSendResult> for SendReceipt {
    fn from(result: TextSendResult) -> Self {
        Self {
            accepted: result.accepted,
            correlated: result.returned_destination_matches && result.returned_client_id_matches,
            server_message_id: result.server_message_id,
            // The code of the message itself, or of the whole request when
            // WeChat refused that.
            service_code: result.item_code.unwrap_or(result.outer_code),
        }
    }
}

impl From<MediaSendResult> for SendReceipt {
    fn from(result: MediaSendResult) -> Self {
        Self {
            accepted: result.status == SendStatus::ServerAccepted,
            correlated: result.client_id_matches == Some(true),
            server_message_id: result.server_message_id,
            service_code: result.service_code,
        }
    }
}

impl SendOptions {
    /// Whether this sends something other than text whose content is sealed when it is queued.
    pub(super) fn has_sealed_target(&self) -> bool {
        self.contact_card.is_some()
            || self.location.is_some()
            || self.group_note.is_some()
            || self.pat.is_some()
    }
}

impl Core {
    /// The send already queued under this key, or `None` when the key is new. The same key with
    /// another request is refused.
    ///
    /// A replay uses the sealed reference even if the profile row was later removed or changed.
    /// It must never create a second submission.
    pub(super) fn replayed_send(
        &self,
        account: &str,
        key: &str,
        destination: &str,
        text: &str,
        options: &SendOptions,
    ) -> Result<Option<SendIntent>> {
        let Ok(prior) = self.store.send_by_key(account, key) else {
            return Ok(None);
        };
        let sealed = self.store.send_payload(account, &prior.id)?;
        let old: SendPayload =
            serde_json::from_slice(&self.vault.open_record(account, "send-payload", &sealed)?)?;
        if old.thread_id != destination
            || old.text != text
            || old.share.is_some()
            || old.quote.as_ref().map(|q| q.request()) != options.quote.as_ref()
            || old.mentions.as_ref().map(|m| &m.request) != options.mentions.as_ref()
            || old.contact_card.as_ref().map(|c| &c.request)
                != options.contact_card.as_ref().map(|c| &c.request)
            || old.location != options.location
            || old.group_note.as_ref().map(|n| &n.request)
                != options.group_note.as_ref().map(|n| &n.request)
            || old.pat.as_ref().map(|p| &p.request) != options.pat.as_ref().map(|p| &p.request)
        {
            bail!(codes::IDEMPOTENCY_CONFLICT);
        }
        Ok(Some(prior))
    }
}

impl SendPayload {
    /// Whether this is text alone, which `perform_send` submits itself.
    pub(super) fn is_plain_text(&self) -> bool {
        self.quote.is_none()
            && self.share.is_none()
            && self.mentions.is_none()
            && self.contact_card.is_none()
            && self.location.is_none()
            && self.group_note.is_none()
            && self.pat.is_none()
    }

    /// The idempotency hash of the request that queued this send: the kind's
    /// own request for a share, contact card, Group Note or pat; otherwise the
    /// chat, the text and the quote and mentions as requested.
    pub(super) fn request_hash(
        &self,
        quote: Option<&crate::QuoteSendReference>,
        mentions: Option<&crate::TextMentions>,
    ) -> Result<String> {
        let (destination, text) = (&self.thread_id, &self.text);
        if let Some(pin) = &self.location {
            // The XML has the coordinates as sent, so equal pins hash equally however their
            // numbers were written in the request.
            let request = json!({"threadId":destination,"location":pin.xml});
            return Ok(format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&request)?)
            ));
        }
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
    /// Claim a queued send and give it the current time. A send can wait long
    /// after it was queued, for example until the account reconnects. The time
    /// is saved with the claim, so the request, the row in the profile and the
    /// time left to recall it all count from the submission.
    pub(super) fn claim_send_now(
        &self,
        account: &str,
        id: &str,
        payload: &mut SendPayload,
    ) -> Result<bool> {
        payload.created_at = wechat_protocol::wire::unix_time()?;
        let sealed = self
            .vault
            .seal(account, "send-payload", &serde_json::to_vec(payload)?)?;
        self.store.claim_send_with(account, id, &sealed)
    }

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
                .map(SendReceipt::from)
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
                .map(SendReceipt::from)
        } else if let Some(pin) = &payload.location {
            native
                .send_location(
                    state,
                    &payload.thread_id,
                    &pin.xml,
                    payload.created_at,
                    payload.client_id,
                )
                .map(SendReceipt::from)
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
                .map(SendReceipt::from)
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
                .map(SendReceipt::from)
        } else {
            return Ok(None);
        }))
    }
}

#[cfg(test)]
mod receipt_tests {
    use super::SendReceipt;
    use wechat_protocol::wire::decode_text_send;

    #[test]
    fn a_refusal_keeps_the_code_of_the_message_or_of_the_request() {
        // Written by hand: base code 0, one item with code -24 for `peer`.
        let item = b"\x0a\x02\x08\x00\x10\x01\x1a\x1d\
            \x08\xe8\xff\xff\xff\xff\xff\xff\xff\xff\x01\x12\x06\x0a\x04peer\
            \x18\x00\x20\x05\x28\x00\x30\x00\x38\x00";
        // Base code -13, and no item.
        let request = b"\x0a\x0b\x08\xf3\xff\xff\xff\xff\xff\xff\xff\xff\x01\x10\x00";
        for (reply, code) in [(item.as_slice(), -24), (request.as_slice(), -13)] {
            let receipt = SendReceipt::from(decode_text_send(reply, "peer", 5).unwrap());
            assert!(!receipt.accepted);
            assert_eq!(receipt.service_code, code);
        }
    }
}

#[cfg(test)]
mod quote_hash_tests {
    use super::*;

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct LegacyQuoteRef {
        message_id: String,
        server_id: String,
    }

    fn text_payload() -> SendPayload {
        SendPayload {
            thread_id: "peer".into(),
            text: "Reply".into(),
            created_at: 1,
            client_id: 1,
            share: None,
            quote: None,
            mentions: None,
            contact_card: None,
            location: None,
            group_note: None,
            pat: None,
        }
    }

    #[test]
    fn text_quote_request_hash_matches_legacy_both_fields_and_omits_absent_fields() {
        let payload = text_payload();
        let both = crate::QuoteSendReference {
            message_id: Some("msg_1".into()),
            server_id: Some("101".into()),
            partial: None,
        };
        let legacy = LegacyQuoteRef {
            message_id: "msg_1".into(),
            server_id: "101".into(),
        };
        let expected_plain = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&json!({"threadId": "peer", "text": "Reply", "quote": legacy}))
                    .unwrap()
            )
        );
        assert_eq!(
            expected_plain,
            "5fc2329a606020fbb989b96ac7b1fe405c5ba8ac4572231603aa2cb31e091a66"
        );
        assert_eq!(
            payload.request_hash(Some(&both), None).unwrap(),
            expected_plain
        );

        let mentions = crate::TextMentions {
            user_ids: vec!["alice".into()],
            all: false,
            positions: vec![],
        };
        let expected_mentions = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&json!({
                    "threadId": "peer",
                    "text": "Reply",
                    "quote": legacy,
                    "mentions": mentions,
                }))
                .unwrap()
            )
        );
        assert_eq!(
            expected_mentions,
            "4ef2f72df5443b50103973ae09d2ae04a85bab3a66e05ade44b17494090b2a5d"
        );
        assert_eq!(
            payload.request_hash(Some(&both), Some(&mentions)).unwrap(),
            expected_mentions
        );

        let msg_only = crate::QuoteSendReference {
            message_id: Some("msg_1".into()),
            server_id: None,
            partial: None,
        };
        let srv_only = crate::QuoteSendReference {
            message_id: None,
            server_id: Some("101".into()),
            partial: None,
        };
        let msg_hash = payload.request_hash(Some(&msg_only), None).unwrap();
        let srv_hash = payload.request_hash(Some(&srv_only), None).unwrap();
        let expected_msg = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&json!({
                    "threadId": "peer",
                    "text": "Reply",
                    "quote": {"messageId": "msg_1"}
                }))
                .unwrap()
            )
        );
        let expected_srv = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&json!({
                    "threadId": "peer",
                    "text": "Reply",
                    "quote": {"serverId": "101"}
                }))
                .unwrap()
            )
        );
        assert_eq!(msg_hash, expected_msg);
        assert_eq!(srv_hash, expected_srv);
        assert_ne!(msg_hash, expected_plain);
        assert_ne!(srv_hash, expected_plain);
        assert_ne!(msg_hash, srv_hash);
    }
}
