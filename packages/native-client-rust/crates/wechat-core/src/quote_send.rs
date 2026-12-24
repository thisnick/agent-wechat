//! Quote targets are resolved from the selected account, never caller XML.
use crate::{source_message_id, xml_writer::XmlWriter, Core};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use wechat_error::codes;
use wechat_profile::{ListQuery, Message};

/// Selects a verified substring of the quoted message for a partial-text reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuotePartialSelection {
    /// Exact substring of the quoted message to quote. Must be non-empty and shorter than the
    /// full quoted message text.
    pub text: String,
    /// Zero-based occurrence index of `text` within the quoted message. Optional when `text`
    /// appears once; required when `text` appears more than once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub occurrence: Option<u32>,
}

/// Identifies the saved message that a text, image, video, voice, media-batch or sticker reply
/// quotes, by its stored `messageId`, its `serverId`, or both. Supplying both adds a cross-check
/// that the saved message still has that server ID. The daemon reads the original itself, so
/// callers never supply its content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuoteSendReference {
    /// ID of the saved message to quote, copied from `id` on the message. Optional when
    /// `serverId` is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<String>,
    /// Exact server ID of the quoted message, copied as a string from `serverId`. Optional when
    /// `messageId` is given; when both are given, the request is refused if they do not match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub server_id: Option<String>,
    /// Optional substring selection within a text-bearing quoted message. Supported on text,
    /// photo, video, media-batch, and sticker replies; rejected on voice replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub partial: Option<QuotePartialSelection>,
}

fn parse_quote_server_id(server_id: &str) -> Result<u64> {
    let value = server_id
        .parse::<u64>()
        .context(codes::INVALID_QUOTE_REFERENCE)?;
    ensure!(
        value > 0 && value.to_string() == server_id,
        codes::INVALID_QUOTE_REFERENCE
    );
    Ok(value)
}

fn validate_partial_quote_text(text: &str) -> Result<()> {
    ensure!(
        !text.is_empty()
            && text.len() <= 16 * 1024
            && text.chars().all(|c| {
                (!c.is_control() || matches!(c, '\t' | '\n' | '\r'))
                    && !matches!(c, '\u{fffe}' | '\u{ffff}')
            }),
        codes::INVALID_QUOTE_PARTIAL_TEXT
    );
    Ok(())
}

/// Validates a partial-text quote selection against `canonical` message text and builds its
/// verified [`wechat_protocol::quote_send::PartialQuoteText`] marker.
pub fn resolve_partial_quote_text(
    canonical: &str,
    text: &str,
    occurrence: Option<u32>,
) -> Result<wechat_protocol::quote_send::PartialQuoteText> {
    validate_partial_quote_text(text)?;
    ensure!(text != canonical, codes::INVALID_QUOTE_PARTIAL_TEXT);
    let Some(first_char) = text.chars().next() else {
        bail!(codes::INVALID_QUOTE_PARTIAL_TEXT);
    };
    let step = first_char.len_utf8();
    let target_index = occurrence.unwrap_or(0) as usize;
    let mut seen = 0usize;
    let mut start_byte = None;
    let mut search_from = 0usize;
    while let Some(rel) = canonical[search_from..].find(text) {
        let pos = search_from + rel;
        if seen == target_index {
            start_byte = Some(pos);
        }
        seen += 1;
        if occurrence.is_none() {
            if seen > 1 {
                bail!(codes::QUOTE_PARTIAL_TEXT_AMBIGUOUS);
            }
        } else if seen > target_index {
            break;
        }
        search_from = pos + step;
    }
    let start_byte = start_byte.context(codes::QUOTE_PARTIAL_TEXT_NOT_FOUND)?;
    wechat_protocol::quote_send::PartialQuoteText::from_byte_range(
        canonical,
        start_byte,
        start_byte + text.len(),
    )
    .context(codes::INVALID_QUOTE_PARTIAL_TEXT)
}

impl QuoteSendReference {
    #[cfg(test)]
    pub(crate) fn both(message_id: String, server_id: &str) -> Self {
        Self {
            message_id: Some(message_id),
            server_id: Some(server_id.into()),
            partial: None,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.message_id.is_some() || self.server_id.is_some(),
            codes::INVALID_QUOTE_REFERENCE
        );
        if let Some(server_id) = &self.server_id {
            parse_quote_server_id(server_id)?;
        }
        if let Some(message_id) = &self.message_id {
            source_message_id(message_id).context(codes::INVALID_QUOTE_REFERENCE)?;
        }
        if let Some(partial) = &self.partial {
            validate_partial_quote_text(&partial.text)?;
        }
        Ok(())
    }
}

fn resolve_partial_selection(
    original: &Message,
    selection: Option<&QuotePartialSelection>,
) -> Result<Option<wechat_protocol::quote_send::PartialQuoteText>> {
    let Some(selection) = selection else {
        return Ok(None);
    };
    let canonical = crate::quotes::canonical_partial_quote_text(original)
        .context(codes::QUOTE_PARTIAL_TEXT_UNSUPPORTED)?;
    resolve_partial_quote_text(&canonical, &selection.text, selection.occurrence).map(Some)
}
#[derive(Serialize, Deserialize)]
pub(crate) struct ResolvedQuote {
    /// Both IDs of the resolved original message, so older daemons can always deserialize this
    /// record and `perform_send` always cross-checks both IDs before submission.
    pub target: QuoteSendReference,
    /// The caller's original reference when only one ID was supplied, kept for idempotency replay
    /// comparison. Omitted when both IDs were supplied so sealed payloads stay byte-identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested: Option<QuoteSendReference>,
    /// Generated once at admission; replay and local repair reuse these bytes.
    pub xml: String,
}
impl ResolvedQuote {
    /// The quote reference supplied by the caller, for idempotency replay checks.
    pub(crate) fn request(&self) -> &QuoteSendReference {
        self.requested.as_ref().unwrap_or(&self.target)
    }
}
// A quote copies an owned descriptor; it does not require a supported/downloadable
// source URL. Keep alternative/expired representations available for references.
fn sticker_identity(content: &str, shared: bool) -> Option<()> {
    if content.to_ascii_uppercase().contains("<!DOCTYPE")
        || content.to_ascii_uppercase().contains("<!ENTITY")
    {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg"
        || root.tag_name().namespace().is_some()
        || doc
            .descendants()
            .any(|n| n.ancestors().take(34).count() > 32)
    {
        return None;
    }
    let md5 = if shared {
        let app = crate::quotes::child(root, "appmsg")?;
        let attach = crate::quotes::child(app, "appattach")?;
        crate::quotes::leaf(crate::quotes::child(attach, "emoticonmd5")?)?
    } else {
        crate::quotes::child(root, "emoji")?
            .attribute("md5")?
            .to_owned()
    };
    (md5.len() == 32 && md5.bytes().all(|b| b.is_ascii_hexdigit())).then_some(())
}

fn forwarded_reference_content(content: &str) -> Result<String> {
    fn parse(value: &str) -> Result<roxmltree::Document<'_>> {
        ensure!(
            value.len() <= 1024 * 1024
                && !value.to_ascii_uppercase().contains("<!DOCTYPE")
                && !value.to_ascii_uppercase().contains("<!ENTITY"),
            codes::QUOTE_CONTENT_UNAVAILABLE
        );
        let doc = roxmltree::Document::parse_with_options(
            value,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 20_000,
                ..Default::default()
            },
        )
        .context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
        ensure!(
            doc.descendants()
                .all(|n| n.ancestors().take(34).count() <= 32),
            codes::QUOTE_CONTENT_UNAVAILABLE
        );
        Ok(doc)
    }
    fn field(node: roxmltree::Node<'_, '_>, name: &str) -> Result<String> {
        let nodes: Vec<_> = node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == name)
            .collect();
        if nodes.is_empty() {
            return Ok(String::new());
        }
        ensure!(
            nodes.len() == 1 && nodes[0].tag_name().namespace().is_none(),
            codes::QUOTE_CONTENT_UNAVAILABLE
        );
        let value = crate::quotes::leaf(nodes[0]).context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
        ensure!(
            value.len() <= 16384 && !value.contains('\0'),
            codes::QUOTE_CONTENT_UNAVAILABLE
        );
        Ok(value)
    }
    let doc = parse(content)?;
    let root = doc.root_element();
    ensure!(
        root.tag_name().name() == "msg" && root.tag_name().namespace().is_none(),
        codes::QUOTE_CONTENT_UNAVAILABLE
    );
    let app = crate::quotes::child(root, "appmsg").context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
    ensure!(
        crate::quotes::child(app, "type")
            .and_then(crate::quotes::leaf)
            .is_some_and(|t| t.trim() == "19"),
        codes::QUOTE_CONTENT_UNAVAILABLE
    );
    let title = field(app, "title")?;
    let description = field(app, "des")?;
    let record =
        crate::quotes::child(app, "recorditem").context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
    let embedded;
    let embedded_doc;
    let record = if let Some(node) = crate::quotes::child(record, "recordinfo") {
        node
    } else {
        embedded = crate::quotes::leaf(record).context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
        embedded_doc = parse(&embedded)?;
        embedded_doc.root_element()
    };
    ensure!(
        record.tag_name().name() == "recordinfo"
            && record.tag_name().namespace().is_none()
            && crate::quotes::child(record, "datalist").is_some(),
        codes::QUOTE_CONTENT_UNAVAILABLE
    );
    let record_title = field(record, "title")?;
    let record_description = field(record, "desc")?;
    ensure!(
        !title.trim().is_empty()
            || !record_title.trim().is_empty()
            || !description.trim().is_empty()
            || !record_description.trim().is_empty(),
        codes::QUOTE_CONTENT_UNAVAILABLE
    );
    let mut summary = XmlWriter::new();
    summary.element("recordinfo", &[], |w| {
        w.text_element("fromscene", "0");
        w.text_element("favcreatetime", "0");
        w.text_element("isChatRoom", "0");
        for (name, value) in [("title", record_title), ("desc", record_description)] {
            if !value.is_empty() {
                w.text_element(name, &value);
            }
        }
        w.empty_element("datalist", &[("count", "0")]);
    });
    let summary = summary.into_string();
    let mut out = XmlWriter::new();
    out.element("msg", &[], |w| {
        w.element("appmsg", &[], |w| {
            w.text_element("title", &title);
            w.text_element("des", &description);
            w.text_element("type", "19");
            w.text_element("recorditem", &summary);
        });
    });
    Ok(out.into_string())
}
fn source_content(message: &Message) -> Result<String> {
    let content = message
        .content
        .text
        .as_deref()
        .context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
    let stored_subtype = message.local_type.parse::<u64>().ok().map(|v| v >> 32);
    let max_bytes = if message.message_type == 49 && stored_subtype == Some(19) {
        1024 * 1024
    } else {
        128 * 1024
    };
    ensure!(
        content.len() <= max_bytes && !content.contains('\0'),
        codes::QUOTE_CONTENT_UNAVAILABLE
    );
    let raw_content = content;
    let content = crate::message_summary::strip_group_sender_prefix(
        message.peer.as_deref(),
        message.sender.as_deref(),
        content,
    );
    if message.message_type == 1 {
        let content = if message.outgoing == Some(true) {
            raw_content
        } else {
            content
        };
        ensure!(!content.is_empty(), codes::QUOTE_CONTENT_UNAVAILABLE);
        return Ok(content.into());
    }
    if message.message_type == 49 {
        if stored_subtype == Some(19) {
            return forwarded_reference_content(content);
        }
        let app = crate::quotes::message_app(message).context(codes::UNSUPPORTED_QUOTE_TYPE)?;
        match app.subtype {
            19 => return forwarded_reference_content(content),
            1 | 87 => {
                ensure!(
                    app.text
                        .as_deref()
                        .is_some_and(|title| !title.trim().is_empty()),
                    codes::QUOTE_CONTENT_UNAVAILABLE
                );
                return Ok(raw_content.into());
            }
            51 => {
                ensure!(app.link.is_some(), codes::QUOTE_CONTENT_UNAVAILABLE);
                return Ok(raw_content.into());
            }
            3..=6 => return Ok(raw_content.into()),
            8 => {
                sticker_identity(content, true).context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
                return Ok(if message.outgoing == Some(true) {
                    raw_content
                } else {
                    content
                }
                .into());
            }
            57 => {
                let title = app.title.context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
                // The official content adapter retains the immediate quoted
                // message's comment, without recursively copying its reference.
                let mut out = XmlWriter::new();
                out.element("msg", &[], |w| {
                    w.element("appmsg", &[], |w| {
                        w.text_element("title", &title);
                        w.text_element("type", "57");
                    });
                });
                return Ok(out.into_string());
            }
            _ => bail!(codes::UNSUPPORTED_QUOTE_TYPE),
        }
    }
    if message.message_type == 47 {
        sticker_identity(content, false).context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
        return Ok(if message.outgoing == Some(true) {
            raw_content
        } else {
            content
        }
        .into());
    }
    if message.message_type == 42 {
        crate::quotes::contact_card_text(content).context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
        return Ok(if message.outgoing == Some(true) {
            raw_content
        } else {
            content
        }
        .into());
    }
    if message.message_type == 48 {
        ensure!(
            crate::locations::parse(content).is_some(),
            codes::QUOTE_CONTENT_UNAVAILABLE
        );
        return Ok(raw_content.into());
    }
    let expected = match message.message_type {
        3 => "img",
        34 => "voicemsg",
        43 => "videomsg",
        _ => bail!(codes::UNSUPPORTED_QUOTE_TYPE),
    };
    ensure!(
        !content.to_ascii_uppercase().contains("<!DOCTYPE")
            && !content.to_ascii_uppercase().contains("<!ENTITY"),
        codes::QUOTE_CONTENT_UNAVAILABLE
    );
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
    let root = doc.root_element();
    ensure!(
        root.tag_name().name() == "msg"
            && root.tag_name().namespace().is_none()
            && crate::quotes::child(root, expected).is_some()
            && doc
                .descendants()
                .all(|n| n.ancestors().take(34).count() <= 32),
        codes::QUOTE_CONTENT_UNAVAILABLE
    );
    Ok(raw_content.into())
}
/// The name of `chat`'s message table in its message shard.
pub(crate) fn message_table(chat: &str) -> String {
    use md5::Digest;
    format!("Msg_{:x}", md5::Md5::digest(chat.as_bytes()))
}
impl Core {
    fn quote_target_with_reader(
        &self,
        account: &str,
        thread: &str,
        reference: &QuoteSendReference,
        reader: &wechat_profile::ProfileReader,
    ) -> Result<Message> {
        let own = self.profile_username(account)?;
        let original = match (&reference.message_id, &reference.server_id) {
            (Some(message_id), expected_server_id) => {
                let mut original = reader
                    .message(&source_message_id(message_id)?, own.as_deref())
                    .context(codes::QUOTE_TARGET_UNAVAILABLE)?;
                // A chat's message table is named after its hash, which proves the peer when
                // neither the contact list nor the shard's Name2Id still has the chat's label,
                // as `messages_by_server_id` already accepts for `serverId`-only references.
                if original.peer.is_none() && original.id.table == message_table(thread) {
                    original.peer = Some(thread.into());
                }
                ensure!(
                    original.peer.as_deref() == Some(thread),
                    codes::QUOTE_TARGET_MISMATCH
                );
                let server_id = match expected_server_id {
                    Some(expected) => {
                        ensure!(
                            original.server_message_id.as_deref() == Some(expected.as_str()),
                            codes::QUOTE_TARGET_MISMATCH
                        );
                        expected.as_str()
                    }
                    None => original
                        .server_message_id
                        .as_deref()
                        .filter(|id| parse_quote_server_id(id).is_ok())
                        .context(codes::QUOTE_TARGET_UNAVAILABLE)?,
                };
                let matches = reader.messages_by_server_id(thread, server_id, own.as_deref())?;
                ensure!(
                    matches.len() == 1 && matches[0].id == original.id,
                    codes::QUOTE_TARGET_AMBIGUOUS
                );
                original
            }
            (None, Some(server_id)) => {
                let mut matches =
                    reader.messages_by_server_id(thread, server_id, own.as_deref())?;
                ensure!(matches.len() <= 1, codes::QUOTE_TARGET_AMBIGUOUS);
                matches.pop().context(codes::QUOTE_TARGET_UNAVAILABLE)?
            }
            (None, None) => bail!(codes::INVALID_QUOTE_REFERENCE),
        };
        let server_id = original
            .server_message_id
            .as_deref()
            .filter(|id| parse_quote_server_id(id).is_ok())
            .context(codes::QUOTE_TARGET_UNAVAILABLE)?;
        ensure!(
            !self.quote_is_recalled(account, thread, server_id, reader, own.as_deref())?,
            codes::MESSAGE_RECALLED
        );
        Ok(original)
    }
    pub(crate) fn quote_target(
        &self,
        account: &str,
        thread: &str,
        reference: &QuoteSendReference,
    ) -> Result<Message> {
        reference.validate()?;
        let reader = self.profile_reader_owned(account)?;
        self.quote_target_with_reader(account, thread, reference, &reader)
    }
    pub(crate) fn resolve_quote(
        &self,
        account: &str,
        thread: &str,
        text: &str,
        target: &QuoteSendReference,
        own: &str,
    ) -> Result<ResolvedQuote> {
        target.validate()?;
        let reader = self.profile_reader_owned(account)?;
        let original = self.quote_target_with_reader(account, thread, target, &reader)?;
        let server_id = original
            .server_message_id
            .as_deref()
            .context(codes::QUOTE_TARGET_UNAVAILABLE)?;
        ensure!(
            !original
                .source
                .text
                .as_deref()
                .is_some_and(|s| s.contains("announcement@all")),
            codes::UNSUPPORTED_QUOTE_TYPE
        );
        let content = source_content(&original)?;
        let sender = original
            .sender
            .as_deref()
            .context(codes::QUOTE_SENDER_UNAVAILABLE)?;
        ensure!(original.outgoing.is_some(), codes::QUOTE_SENDER_UNAVAILABLE);
        let mut name = match reader.contact(sender) {
            Ok(contact) => contact.label,
            Err(wechat_profile::ProfileError::NotCached) => sender.into(),
            Err(error) => return Err(error.into()),
        };
        if thread.ends_with("@chatroom") {
            let query = ListQuery {
                limit: Some(100),
                search: Some(sender.into()),
                ..Default::default()
            };
            if let Ok(page) = reader.group_members(thread, &query) {
                if let Some(member) = page.items.into_iter().find(|m| m.username == sender) {
                    name = member.label;
                }
            }
        }
        let partial_text = resolve_partial_selection(&original, target.partial.as_ref())?;
        let source = original.source.text.filter(|s| !s.is_empty());
        ensure!(
            source
                .as_ref()
                .is_none_or(|s| s.len() <= 16384 && !s.contains('\0')),
            codes::QUOTE_CONTENT_UNAVAILABLE
        );
        let reference = wechat_protocol::quote_send::QuoteReference {
            message_type: i32::try_from(original.message_type)?,
            server_id: server_id.into(),
            from_user: if original.outgoing == Some(true) {
                own.into()
            } else if thread.ends_with("@chatroom") {
                thread.into()
            } else {
                sender.into()
            },
            chat_user: sender.into(),
            display_name: name,
            content,
            created_at: u32::try_from(original.create_time)
                .context(codes::QUOTE_CONTENT_UNAVAILABLE)?,
            msg_source: source,
            partial_text,
        };
        let resolved_target = QuoteSendReference {
            message_id: Some(match &target.message_id {
                Some(id) => id.clone(),
                None => crate::message_id(&original.id)?,
            }),
            server_id: Some(server_id.into()),
            partial: target.partial.clone(),
        };
        let requested =
            (target.message_id.is_none() || target.server_id.is_none()).then(|| target.clone());
        Ok(ResolvedQuote {
            target: resolved_target,
            requested,
            xml: wechat_protocol::quote_send::quote_xml(own, text, &reference)?,
        })
    }

    pub(crate) fn resolve_media_quote(
        &self,
        account: &str,
        thread: &str,
        target: &QuoteSendReference,
        allow_partial: bool,
    ) -> Result<wechat_protocol::media_send::MediaQuote> {
        ensure!(
            allow_partial || target.partial.is_none(),
            codes::UNSUPPORTED_QUOTE_SEND_KIND
        );
        let original = self.quote_target(account, thread, target)?;
        ensure!(
            (1..crate::downloads::MSG_TYPE_SYSTEM_MIN).contains(&original.message_type)
                && !original
                    .source
                    .text
                    .as_deref()
                    .is_some_and(|s| s.contains("announcement@all")),
            codes::UNSUPPORTED_QUOTE_TYPE
        );
        let partial_text = resolve_partial_selection(&original, target.partial.as_ref())?;
        let server_id = original
            .server_message_id
            .as_deref()
            .context(codes::QUOTE_TARGET_UNAVAILABLE)
            .and_then(parse_quote_server_id)?;
        let created_at = u32::try_from(original.create_time)
            .ok()
            .filter(|time| (1..=i32::MAX as u32).contains(time))
            .context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
        let quote = wechat_protocol::media_send::MediaQuote::new(server_id, created_at)
            .context(codes::QUOTE_CONTENT_UNAVAILABLE)?;
        match partial_text {
            Some(partial) => quote
                .with_partial_text(partial)
                .context(codes::INVALID_QUOTE_PARTIAL_TEXT),
            None => Ok(quote),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn message(kind: i64, subtype: u64, body: &str) -> Message {
        Message {
            id: wechat_profile::SourceMessageId {
                database: "message/message_0.db".into(),
                table: "Msg_synthetic".into(),
                local_id: "1".into(),
            },
            server_message_id: Some("123".into()),
            server_id_signed: Some("123".into()),
            peer: Some("room@chatroom".into()),
            sender: Some("sender".into()),
            outgoing: Some(false),
            message_type: kind,
            local_type: ((subtype << 32) | kind as u64).to_string(),
            create_time: 42,
            sort_seq: None,
            content: wechat_profile::DecodedField {
                text: Some(body.into()),
                state: wechat_profile::DecodeState::Utf8,
                compression_flag: Some(0),
            },
            source: wechat_profile::DecodedField {
                text: None,
                state: wechat_profile::DecodeState::Null,
                compression_flag: None,
            },
            raw_fields: Default::default(),
        }
    }
    #[test]
    fn ordinary_reference_content_is_scoped_and_nested_quotes_are_pruned() {
        for (kind, subtype, content) in [
            (1, 0, "Text & <xml>"),
            (3, 0, "<msg><img aeskey='synthetic-key'/></msg>"),
            (34, 0, "<msg><voicemsg voiceformat='4'/></msg>"),
            (43, 0, "<msg><videomsg playlength='3'/></msg>"),
            (48, 0, "<msg><location x='12.5' y='-45.25' label='Example park'/></msg>"),
            (49, 3, "<msg><appmsg><type>3</type><title>Music</title></appmsg></msg>"),
            (49, 4, "<msg><appmsg><type>4</type><title>Shared video</title></appmsg></msg>"),
            (
                49,
                1,
                "<msg><appmsg><type>1</type><title>https://example.invalid/shared</title><url/></appmsg></msg>",
            ),
            (
                49,
                51,
                "<msg><appmsg><type>51</type><title>Channels post</title><finderFeed><desc>Post</desc></finderFeed></appmsg></msg>",
            ),
            (
                49,
                87,
                "<msg><appmsg><type>87</type><textannouncement>Announcement</textannouncement></appmsg></msg>",
            ),
            (
                49,
                5,
                "<msg><appmsg><type>5</type><title>Link</title></appmsg></msg>",
            ),
            (
                49,
                6,
                "<msg><appmsg><type>6</type><title>File</title></appmsg></msg>",
            ),
        ] {
            let prefixed = format!("sender:\n{content}");
            assert_eq!(
                source_content(&message(kind, subtype, &prefixed)).unwrap(),
                if kind == 1 {
                    content
                } else {
                    prefixed.as_str()
                }
            );
        }
        let mut own_text = message(1, 0, "sender:\nLiteral own prefix");
        own_text.outgoing = Some(true);
        assert_eq!(
            source_content(&own_text).unwrap(),
            "sender:\nLiteral own prefix"
        );
        let nested = "<msg><appmsg><type>57</type><title>Immediate &amp; reply</title><refermsg><type>1</type><svrid>999</svrid><content>Older private quote</content></refermsg></appmsg></msg>";
        let pruned = source_content(&message(49, 57, nested)).unwrap();
        assert!(pruned.contains("Immediate &amp; reply"));
        assert!(
            !pruned.contains("refermsg") && !pruned.contains("999") && !pruned.contains("Older")
        );
        for (kind, subtype, content) in [
            (42, 0, "<msg username='contact_user' nickname='Shared &amp; contact' unknown='preserved'/>"),
            (47, 0, "<msg><emoji md5='0123456789abcdef0123456789abcdef' expiretime='1' encrypturl='https://example.invalid/alternate'/></msg>"),
            (49, 8, "<msg><appmsg><type>8</type><title>Shared sticker</title><appattach><emoticonmd5>0123456789abcdef0123456789abcdef</emoticonmd5><unknown>preserved</unknown></appattach></appmsg></msg>"),
        ] {
            let prefixed = format!("sender:\n{content}");
            assert_eq!(source_content(&message(kind, subtype, &prefixed)).unwrap(), content);
            let mut own = message(kind, subtype, &prefixed);
            own.outgoing = Some(true);
            assert_eq!(source_content(&own).unwrap(), prefixed);
            let mut direct = message(kind, subtype, content);
            direct.peer = Some("sender".into());
            assert_eq!(source_content(&direct).unwrap(), content);
        }
        for (kind, subtype, body) in [
            (10002, 0, "system"),
            (47, 0, "<msg><emoji/></msg>"),
            (42, 0, "<msg nickname='Missing identity'/>"),
            (42, 0, "<msg username='contact_user'><appmsg><type>5</type></appmsg></msg>"),
            (47, 0, "<msg><emoji md5='0123456789abcdef0123456789abcdef'/><emoji md5='0123456789abcdef0123456789abcdef'/></msg>"),
            (49, 8, "<msg><appmsg><type>8</type><appattach><emoticonmd5>bad</emoticonmd5></appattach></appmsg></msg>"),
            (48, 0, "<msg><location x='91' y='0'/></msg>"),
            (48, 0, "<msg><location x='0' y='0'/><location x='1' y='1'/></msg>"),
            (49, 135, "<msg><appmsg><type>135</type><title>Special adapter required</title></appmsg></msg>"),
            (49, 19, "<msg><appmsg><type>19</type></appmsg></msg>"),
            (
                49,
                74,
                "<msg><appmsg><type>74</type><title>Upload notice</title></appmsg></msg>",
            ),
            (49, 1, "<msg><appmsg><type>1</type><title/></appmsg></msg>"),
            (
                49,
                1,
                "<msg><appmsg><type>5</type><title>Wrong stored subtype</title></appmsg></msg>",
            ),
            (49, 6, "<msg><appmsg><type>5</type></appmsg></msg>"),
            (3, 0, "<!DOCTYPE msg><msg><img/></msg>"),
            (3, 0, "<msg><videomsg/></msg>"),
        ] {
            assert!(source_content(&message(kind, subtype, body)).is_err());
        }
    }
    #[test]
    fn quote_reference_validates_either_or_both_ids_and_omits_absent_fields() {
        let id = crate::message_id(&message(1, 0, "Text").id).unwrap();
        let neither_err = QuoteSendReference {
            message_id: None,
            server_id: None,
            partial: None,
        }
        .validate()
        .unwrap_err();
        assert!(codes::INVALID_QUOTE_REFERENCE.is(&neither_err));
        for server in ["0", "01", "-1", "+1", "1e3", "18446744073709551616", ""] {
            for message_id in [Some(id.clone()), None] {
                let err = QuoteSendReference {
                    message_id,
                    server_id: Some(server.into()),
                    partial: None,
                }
                .validate()
                .unwrap_err();
                assert!(codes::INVALID_QUOTE_REFERENCE.is(&err), "{server:?}");
            }
        }
        for bad_id in ["", "not-a-source-id"] {
            for server_id in [Some("1".into()), None] {
                let err = QuoteSendReference {
                    message_id: Some(bad_id.into()),
                    server_id,
                    partial: None,
                }
                .validate()
                .unwrap_err();
                assert!(codes::INVALID_QUOTE_REFERENCE.is(&err), "{bad_id:?}");
            }
        }
        let both = QuoteSendReference {
            message_id: Some(id.clone()),
            server_id: Some(u64::MAX.to_string()),
            partial: None,
        };
        both.validate().unwrap();
        let msg_only = QuoteSendReference {
            message_id: Some(id.clone()),
            server_id: None,
            partial: None,
        };
        msg_only.validate().unwrap();
        let srv_only = QuoteSendReference {
            message_id: None,
            server_id: Some(u64::MAX.to_string()),
            partial: None,
        };
        srv_only.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&both).unwrap(),
            serde_json::json!({"messageId": id, "serverId": u64::MAX.to_string()})
        );
        assert_eq!(
            serde_json::to_value(&msg_only).unwrap(),
            serde_json::json!({"messageId": id})
        );
        assert_eq!(
            serde_json::to_value(&srv_only).unwrap(),
            serde_json::json!({"serverId": u64::MAX.to_string()})
        );
    }

    #[test]
    fn forwarded_references_copy_only_the_immediate_summary_into_a_fresh_carrier() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/synthetic-forwarded-quote.json"
        ))
        .unwrap();
        let content = fixture["source"].as_str().unwrap();
        for selected in [
            message(49, 19, content),
            message(49, 19, &format!("sender:\n{content}")),
        ] {
            let pruned = source_content(&selected).unwrap();
            assert_eq!(pruned, fixture["expected"]);
            assert!(!pruned.contains("Private") && !pruned.contains("Nested"));
            let app = crate::quotes::app_message(&pruned).unwrap();
            assert_eq!(app.subtype, 19);
            assert_eq!(app.title.as_deref(), Some("Forwarded & bundle"));
        }
        let no_outer_title = content.replace("Forwarded &amp; bundle", "");
        let pruned = source_content(&message(49, 19, &no_outer_title)).unwrap();
        let app = crate::quotes::app_message(&pruned).unwrap();
        assert_eq!(
            app.text.as_deref(),
            Some("Summary & title\nSummary description")
        );
        assert!(!app.text.as_deref().unwrap().contains("Nested"));
        let mut parent_xml = XmlWriter::new();
        parent_xml.element("msg", &[], |w| {
            w.element("appmsg", &[], |w| {
                w.text_element("type", "57");
                w.text_element("title", "Reply");
                w.element("refermsg", &[], |w| {
                    w.text_element("type", "49");
                    w.text_element("svrid", "123");
                    w.text_element("content", &pruned);
                });
            });
        });
        let parent = crate::quotes::app_message(&parent_xml.into_string()).unwrap();
        let embedded = crate::quotes::embedded_quote(&parent, None).unwrap();
        assert_eq!(embedded["state"], "embedded");
        assert_eq!(
            embedded["embeddedText"],
            "Summary & title\nSummary description"
        );
        for invalid in [
            content.replace("<recorditem>", "<recorditem/><recorditem>"),
            content.replace("Summary description", "<nested/>"),
            content.replace("&lt;recordinfo&gt;", "&lt;recordinfo xmlns='foreign'&gt;"),
            content
                .replace("&lt;datalist count='1'&gt;", "&lt;not-datalist&gt;")
                .replace("&lt;/datalist&gt;", "&lt;/not-datalist&gt;"),
        ] {
            assert!(source_content(&message(49, 19, &invalid)).is_err());
        }
    }

    #[test]
    fn expanded_large_forwarded_cards_over_128kib_can_be_quoted_and_reject_mismatched_subtypes() {
        let padding = "A".repeat(140 * 1024);
        let large_19 = format!(
            "<msg><appmsg><type>19</type><title>Large Chat History</title><des>Alice: summary</des><recorditem>&lt;recordinfo&gt;&lt;title&gt;Large Chat History&lt;/title&gt;&lt;desc&gt;Alice: summary&lt;/desc&gt;&lt;datalist count='1'&gt;&lt;dataitem datatype='1'&gt;&lt;datadesc&gt;{padding}&lt;/datadesc&gt;&lt;/dataitem&gt;&lt;/datalist&gt;&lt;/recordinfo&gt;</recorditem></appmsg></msg>"
        );
        let pruned = source_content(&message(49, 19, &large_19)).unwrap();
        assert!(pruned.contains("Large Chat History"));
        assert!(!pruned.contains(&padding));
        let wrong_subtype = large_19.replace("<type>19</type>", "<type>40</type>");
        assert!(source_content(&message(49, 19, &wrong_subtype)).is_err());
        assert!(source_content(&message(49, 40, &wrong_subtype)).is_err());
    }

    #[test]
    fn partial_selection_validates_occurrences_and_rejects_ambiguous_or_non_text() {
        let text_msg = message(1, 0, "sender:\nMeet Tuesday at 3pm or Tuesday at 5pm");
        // Unique substring resolves cleanly without occurrence.
        let unique = resolve_partial_selection(
            &text_msg,
            Some(&QuotePartialSelection {
                text: "5pm".into(),
                occurrence: None,
            }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(unique.start, '5');
        assert_eq!(unique.end, 'm');

        // Repeated substring without occurrence fails as ambiguous.
        let err = resolve_partial_selection(
            &text_msg,
            Some(&QuotePartialSelection {
                text: "Tuesday".into(),
                occurrence: None,
            }),
        )
        .unwrap_err();
        assert!(codes::QUOTE_PARTIAL_TEXT_AMBIGUOUS.is(&err));

        // Providing occurrence selects the exact 2nd match.
        let second = resolve_partial_selection(
            &text_msg,
            Some(&QuotePartialSelection {
                text: "Tuesday".into(),
                occurrence: Some(1),
            }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(second.start_index, 1);

        // Full message rejected as invalid_quote_partial_text.
        let full_err = resolve_partial_selection(
            &text_msg,
            Some(&QuotePartialSelection {
                text: "Meet Tuesday at 3pm or Tuesday at 5pm".into(),
                occurrence: None,
            }),
        )
        .unwrap_err();
        assert!(codes::INVALID_QUOTE_PARTIAL_TEXT.is(&full_err));

        // Missing substring or out-of-range occurrence fails as not found.
        let missing_err = resolve_partial_selection(
            &text_msg,
            Some(&QuotePartialSelection {
                text: "Wednesday".into(),
                occurrence: None,
            }),
        )
        .unwrap_err();
        assert!(codes::QUOTE_PARTIAL_TEXT_NOT_FOUND.is(&missing_err));

        // Non-text targets reject partial selections before text checks run.
        let img_msg = message(3, 0, "<msg><img md5='a'/></msg>");
        for text in ["img", "", "bad\u{0007}bell"] {
            let img_err = resolve_partial_selection(
                &img_msg,
                Some(&QuotePartialSelection {
                    text: text.into(),
                    occurrence: None,
                }),
            )
            .unwrap_err();
            assert!(codes::QUOTE_PARTIAL_TEXT_UNSUPPORTED.is(&img_err));
        }
    }

    #[test]
    fn resolve_partial_quote_text_handles_overlaps_utf8_and_validation() {
        let overlap = resolve_partial_quote_text("aaa", "aa", Some(1)).unwrap();
        assert_eq!(overlap.start, 'a');
        assert_eq!(overlap.start_index, 1);
        assert_eq!(overlap.end, 'a');
        assert_eq!(overlap.end_index, 2);

        let cjk =
            resolve_partial_quote_text("周二下午三点🚇见，或者五点见", "三点🚇", None).unwrap();
        assert_eq!(cjk.start, '三');
        assert_eq!(cjk.end, '🚇');

        let newline_ok =
            resolve_partial_quote_text("line one\nline two\nline three", "one\nline", None);
        assert!(newline_ok.is_ok());

        let too_long = "x".repeat(16 * 1024 + 1);
        for bad in [
            "",
            "full text",
            "bad\u{0007}bell",
            "bad\u{fffe}char",
            "bad\u{ffff}char",
            too_long.as_str(),
        ] {
            let err = resolve_partial_quote_text("full text", bad, None).unwrap_err();
            assert!(
                codes::INVALID_QUOTE_PARTIAL_TEXT.is(&err),
                "expected INVALID_QUOTE_PARTIAL_TEXT for len={}",
                bad.len()
            );
        }

        let missing = resolve_partial_quote_text("hello world", "absent", None).unwrap_err();
        assert!(codes::QUOTE_PARTIAL_TEXT_NOT_FOUND.is(&missing));

        let out_of_range = resolve_partial_quote_text("aaa", "aa", Some(2)).unwrap_err();
        assert!(codes::QUOTE_PARTIAL_TEXT_NOT_FOUND.is(&out_of_range));

        let ambiguous = resolve_partial_quote_text("aaa", "aa", None).unwrap_err();
        assert!(codes::QUOTE_PARTIAL_TEXT_AMBIGUOUS.is(&ambiguous));
    }
}
