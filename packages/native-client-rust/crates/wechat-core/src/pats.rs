//! Pats (拍一拍; "Tickle" in the English desktop client).
//!
//! A pat arrives as a type-10002 `<sysmsg type="pat">`, in a direct chat or a
//! group. The official Linux 4.1.13.26 client doesn't store that record. It
//! stores one new 49/62 row whose content it builds around the received
//! `<patinfo>`, with `<title>` set to the server's template filled in with
//! display names, and it fills the template in again with current names on
//! every read. A pat never counts as unread, and a recall deletes its row
//! instead of leaving a "recalled a message" notice. The account's own pat is
//! stored the same way from the send reply (`pat_send.rs`).
use crate::{message_id, Core, MessageSummary};
use anyhow::{ensure, Context, Result};
use md5::Digest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use ts_rs::TS;
use wechat_error::codes;
use wechat_profile::{
    ContactProjection, ListQuery, MessageProjection, MessageSessionProjection, ProfileLocation,
    ProfileReader, RawFields, SourceMessageId, SqlValue, WriteOptions, PAT_LOCAL_TYPE,
};
use wechat_protocol::wire::AddMessage;

/// The stored app subtype of a pat line.
pub(crate) const PAT_APP_SUBTYPE: i32 = 62;
/// The AddMsg type of a system control, which carries a pat's sysmsg.
pub(crate) const SYSTEM_CONTROL_TYPE: i32 = 10002;
/// The `status` of the account's own pat row, built from its send reply.
pub(crate) const OWN_PAT_STATUS: i64 = 4;
/// Stored message types at or above this are system lines with no avatar.
pub(crate) const SYSTEM_TYPE_MIN: i64 = 10000;
const TEXT_TYPE: i64 = 1;
const APP_TYPE: i64 = 49;
const CONTACT_CARD_TYPES: [i64; 3] = [42, 66, 67];

/// Pat a member of a chat (拍一拍).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum PatSendRequest {
    /// Pat a member of a chat (拍一拍).
    Pat {
        /// ID of the chat.
        #[serde(rename = "threadId")]
        thread_id: String,
        /// Account ID of the member to pat. Your own ID pats yourself.
        #[serde(rename = "userId")]
        user_id: String,
        /// Saved message whose sender you are patting, as when you right-click
        /// its avatar. Defaults to that member's latest message in the chat.
        #[serde(rename = "referenceMessageId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reference_message_id: Option<String>,
    },
}

impl PatSendRequest {
    /// The chat the pat is sent in.
    pub fn thread_id(&self) -> &str {
        let Self::Pat { thread_id, .. } = self;
        thread_id
    }

    /// Check the chat, member and reference message IDs.
    pub fn validate(&self) -> Result<()> {
        let Self::Pat {
            thread_id,
            user_id,
            reference_message_id,
        } = self;
        ensure!(
            identity(thread_id)
                && identity(user_id)
                && !is_group(user_id)
                && reference_message_id
                    .as_deref()
                    .is_none_or(|id| !id.is_empty() && id.len() <= 8192),
            codes::INVALID_PAT_REQUEST
        );
        Ok(())
    }
}

/// A pat send sealed in its send intent before submission: the request and
/// the exact CGI 849 fields, so a replay never builds a second client ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResolvedPatSend {
    pub(crate) request: PatSendRequest,
    pub(crate) chat: String,
    pub(crate) patted: String,
    pub(crate) client_id: String,
}

/// The `<patinfo>` of a pat: who patted whom in which chat, and the server's
/// sentence with `${username}` placeholders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PatInfo {
    pub from: String,
    pub chat: String,
    pub patted: String,
    pub suffix: String,
    pub suffix_version: String,
    pub template: String,
}

/// Whether a chat ID names a group (`@chatroom` or `@im.chatroom`).
pub(crate) fn is_group(id: &str) -> bool {
    id.ends_with("@chatroom") || id.ends_with("@im.chatroom")
}

fn identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// One leaf's text. A missing leaf reads as empty; a repeated or nested one
/// makes the whole element unreadable.
fn leaf_text(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    let mut found = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let Some(first) = found.next() else {
        return Some(String::new());
    };
    if found.next().is_some() || first.tag_name().namespace().is_some() {
        return None;
    }
    crate::quotes::leaf(first)
}

/// Read a `<pat>` (in the sysmsg) or `<patinfo>` (in a stored row) element.
pub(crate) fn parse_patinfo(node: roxmltree::Node<'_, '_>) -> Option<PatInfo> {
    let info = PatInfo {
        from: leaf_text(node, "fromusername")?,
        chat: leaf_text(node, "chatusername")?,
        patted: leaf_text(node, "pattedusername")?,
        suffix: leaf_text(node, "patsuffix")?,
        suffix_version: leaf_text(node, "patsuffixversion")?,
        template: leaf_text(node, "template")?,
    };
    let version = info.suffix_version.trim();
    let suffix_version = if version.is_empty() {
        "0".to_owned()
    } else {
        version.parse::<i64>().ok()?.to_string()
    };
    (identity(&info.from)
        && identity(&info.patted)
        && (info.chat.is_empty() || identity(&info.chat))
        && info.suffix.len() <= 4096
        && info.template.len() <= 16 * 1024
        && !info.template.contains('\0')
        && !info.suffix.contains('\0'))
    .then_some(PatInfo {
        suffix_version,
        ..info
    })
}

/// Parse a received `<sysmsg type="pat">`. As in the official client's XML
/// loader, text before the root element (a group's `sender:\n` prefix) is
/// skipped rather than read as a sender.
pub(crate) fn parse_sysmsg(text: &str) -> Option<PatInfo> {
    let start = text.find('<')?;
    let xml = &text[start..];
    let upper = xml.to_ascii_uppercase();
    if start > 514
        || xml.len() > 64 * 1024
        || upper.contains("<!DOCTYPE")
        || upper.contains("<!ENTITY")
    {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 1024,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "sysmsg"
        || root.tag_name().namespace().is_some()
        || root.attribute("type") != Some("pat")
    {
        return None;
    }
    parse_patinfo(crate::quotes::child(root, "pat")?)
}

/// A received pat and the row it becomes.
pub(crate) struct IncomingPat {
    pub info: PatInfo,
    /// The chat whose table holds the row: the sender (the room in a group),
    /// or `chatusername` (else the recipient) for the account's own pat.
    pub thread: String,
    pub from: String,
    /// `chatusername`, or the AddMsg recipient when it is empty.
    pub to: String,
    /// Empty for another member's pat in a group: that row has no sender.
    pub sender: String,
    pub server_id: String,
}

/// A type-10002 pat this build stores, with the row's identities derived as
/// the official client derives them. Anything else stays an unsupported
/// control.
pub(crate) fn incoming_pat(message: &AddMessage, own: &str) -> Option<IncomingPat> {
    if message.message_type != SYSTEM_CONTROL_TYPE {
        return None;
    }
    let info = parse_sysmsg(std::str::from_utf8(&message.content).ok()?)?;
    let server_id = message.server_message_id.clone()?;
    message.server_sequence?;
    let to = if info.chat.is_empty() {
        message.to.clone()
    } else {
        info.chat.clone()
    };
    let from_self = message.from == own;
    let thread = if from_self {
        to.clone()
    } else {
        message.from.clone()
    };
    let sender = if from_self {
        own.to_owned()
    } else if is_group(&message.from) || is_group(&to) {
        String::new()
    } else {
        message.from.clone()
    };
    identity(&thread).then_some(IncomingPat {
        info,
        thread,
        from: message.from.clone(),
        to,
        sender,
        server_id,
    })
}

/// Fill in `${username}` placeholders, as the official client's
/// `\$\{(.+?)\}` does: the shortest non-empty name on one line.
pub(crate) fn render(template: &str, mut name: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .char_indices()
            .skip(1)
            .take_while(|(_, c)| *c != '\n')
            .find(|(_, c)| *c == '}')
            .map(|(i, _)| i);
        match end {
            Some(end) => {
                out.push_str(&name(&after[..end]));
                rest = &after[end + 1..];
            }
            None => {
                out.push_str("${");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A member's display name in a chat: the remark or nickname of the contact,
/// or in a group the member's label (remark, group nickname, nickname).
pub(crate) fn display_name(reader: &ProfileReader, chat: &str, username: &str) -> Option<String> {
    let mut name = reader.contact(username).ok().map(|contact| contact.label);
    if is_group(chat) {
        let query = ListQuery {
            limit: Some(100),
            search: Some(username.into()),
            ..Default::default()
        };
        if let Ok(page) = reader.group_members(chat, &query) {
            if let Some(member) = page.items.into_iter().find(|m| m.username == username) {
                name = Some(member.label);
            }
        }
    }
    name.filter(|name| !name.trim().is_empty())
}

/// The sentence with names from the profile, or IDs where none is known.
pub(crate) fn render_with(reader: &ProfileReader, info: &PatInfo, thread: &str) -> String {
    let chat = if info.chat.is_empty() {
        thread
    } else {
        &info.chat
    };
    render(&info.template, |id| {
        display_name(reader, chat, id).unwrap_or_else(|| id.to_owned())
    })
}

/// XML text as the official client's writer escapes it: `&`, `<`, `>` and
/// control characters other than tab and line breaks.
fn escape_into(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if (c as u32) < 32 && !matches!(c, '\t' | '\n' | '\r') => {
                out.push_str(&format!("&#{};", c as u32));
            }
            c => out.push(c),
        }
    }
}

fn push_leaf(out: &mut String, name: &str, value: &str) {
    out.push('<');
    out.push_str(name);
    out.push('>');
    escape_into(out, value);
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

/// The `message_content` of a pat row, as the official client writes it: an
/// app message of type 62 with every standard leaf, the `<patinfo>` copied from
/// the sysmsg (empty usernames, suffix and template left out), an empty outer
/// `<fromusername>` and no XML declaration.
pub(crate) fn content_document(title: &str, info: &PatInfo) -> String {
    let mut out = String::with_capacity(1200 + title.len() + info.template.len());
    out.push_str("<msg><appmsg appid=\"\" sdkver=\"0\">");
    push_leaf(&mut out, "title", title);
    out.push_str(
        "<des></des><action></action><type>62</type><showtype>0</showtype>\
         <soundtype>0</soundtype><mediatagname></mediatagname><messageext></messageext>\
         <messageaction></messageaction><content></content><contentattr>0</contentattr>\
         <url></url><lowurl></lowurl><dataurl></dataurl><lowdataurl></lowdataurl>\
         <songalbumurl></songalbumurl><songlyric></songlyric><template_id></template_id>\
         <appattach><totallen>0</totallen><attachid></attachid><emoticonmd5></emoticonmd5>\
         <fileext></fileext><aeskey></aeskey></appattach><extinfo></extinfo>\
         <sourceusername></sourceusername><sourcedisplayname></sourcedisplayname>\
         <thumburl></thumburl><md5></md5><statextstr></statextstr><patinfo>",
    );
    for (name, value) in [
        ("fromusername", &info.from),
        ("chatusername", &info.chat),
        ("pattedusername", &info.patted),
        ("patsuffix", &info.suffix),
    ] {
        if !value.is_empty() {
            push_leaf(&mut out, name, value);
        }
    }
    push_leaf(&mut out, "patsuffixversion", &info.suffix_version);
    if !info.template.is_empty() {
        push_leaf(&mut out, "template", &info.template);
    }
    out.push_str(
        "</patinfo></appmsg><fromusername></fromusername>\
         <appinfo><version>0</version><appname></appname><isforceupdate>0</isforceupdate></appinfo></msg>",
    );
    out
}

/// The parts of a pat row that differ between a received pat and the
/// account's own.
pub(crate) struct PatRow<'a> {
    pub created_at: i64,
    pub status: i64,
    pub server_seq: i64,
    pub content: &'a str,
    /// AddMsg MsgSource, stored verbatim; empty for the account's own pat.
    pub source: &'a [u8],
}

/// The stored columns of a pat row other than its identities.
pub(crate) fn row_fields(row: &PatRow<'_>, sort: i64) -> Result<RawFields> {
    let mut fields = RawFields::new();
    let (source, source_flag) = match std::str::from_utf8(row.source) {
        Ok(text) => (SqlValue::Text(text.to_owned()), 0),
        Err(_) => (wechat_profile::compressed_profile_field(row.source)?, 4),
    };
    for (key, value) in [
        ("local_type", PAT_LOCAL_TYPE as i64),
        ("sort_seq", sort),
        ("create_time", row.created_at),
        ("status", row.status),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", row.server_seq),
        ("origin_source", 0),
        ("WCDB_CT_message_content", 4),
        ("WCDB_CT_source", source_flag),
    ] {
        fields.insert(key.into(), SqlValue::Integer(value.to_string()));
    }
    fields.insert(
        "message_content".into(),
        wechat_profile::compressed_profile_field(row.content.as_bytes())?,
    );
    fields.insert("source".into(), source);
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    Ok(fields)
}

/// Where a pat row goes.
pub(crate) struct PatTarget<'a> {
    pub thread: &'a str,
    pub from: &'a str,
    pub to: &'a str,
    pub sender: &'a str,
    pub server_id: &'a str,
}

/// The pat's summary for a read: who patted whom and the server's sentence.
pub(crate) fn summary(
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
    own: Option<&str>,
) -> Option<MessageSummary> {
    if subtype != PAT_APP_SUBTYPE {
        return None;
    }
    let info = parse_patinfo(crate::quotes::child(app, "patinfo")?)?;
    Some(MessageSummary::Pat {
        targets_self: own == Some(info.patted.as_str()),
        from_id: info.from,
        patted_id: info.patted,
        template: info.template,
        suffix: (!info.suffix.is_empty()).then_some(info.suffix),
    })
}

/// The `<patinfo>` of a stored pat row's content.
pub(crate) fn stored_patinfo(content: &str) -> Option<PatInfo> {
    if content.len() > 256 * 1024 || content.to_ascii_uppercase().contains("<!DOCTYPE") {
        return None;
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 4096,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(content.trim_start(), options).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "msg" {
        return None;
    }
    let app = crate::quotes::child(root, "appmsg")?;
    parse_patinfo(crate::quotes::child(app, "patinfo")?)
}

/// Whether a stored message is a pat line.
pub(crate) fn is_pat(msg: &wechat_profile::Message) -> bool {
    msg.local_type.parse::<u64>().ok() == Some(PAT_LOCAL_TYPE)
}

/// Fill a read pat's sentence in with current names, as the official client
/// does on every load. Where a name is unknown the stored sentence, written
/// with the names at receipt, is kept. A group pat has no sender.
pub(crate) fn render_for_read(
    reader: &ProfileReader,
    msg: &wechat_profile::Message,
    value: &mut Value,
) {
    let Some(info) = msg.content.text.as_deref().and_then(stored_patinfo) else {
        return;
    };
    let thread = msg.peer.as_deref().unwrap_or_default();
    let chat = if info.chat.is_empty() {
        thread
    } else {
        &info.chat
    };
    let mut complete = true;
    let rendered = render(&info.template, |id| {
        display_name(reader, chat, id).unwrap_or_else(|| {
            complete = false;
            id.to_owned()
        })
    });
    let stored = value["body"].as_str().filter(|body| !body.is_empty());
    if complete || stored.is_none() {
        value["body"] = json!(rendered);
    }
    if value["senderId"] == "" {
        value["senderId"] = Value::Null;
    }
}

/// The chat-list summary our writer stores for a saved message, as for an
/// incoming one: its text, notice, card label, app title or call kind.
fn stored_session_summary(msg: &wechat_profile::Message, own: Option<&str>) -> String {
    let content = msg.content.text.as_deref().unwrap_or_default();
    match msg.message_type {
        TEXT_TYPE => crate::message_summary::strip_group_sender_prefix(
            msg.peer.as_deref(),
            msg.sender.as_deref(),
            content,
        )
        .to_owned(),
        SYSTEM_TYPE_MIN => crate::profile::plain_system_notice(content)
            .map(str::to_owned)
            .or_else(|| crate::payments::stored_notice(content))
            .or_else(|| crate::group_pin_notices::stored_notice(content, own))
            .unwrap_or_default(),
        kind if CONTACT_CARD_TYPES.contains(&kind) => {
            crate::contact_cards::session_summary_for_card(
                msg.message_type,
                crate::contact_cards::strip_card_sender_prefix(
                    msg.peer.as_deref(),
                    msg.sender.as_deref(),
                    content,
                ),
            )
        }
        APP_TYPE => crate::quotes::message_app_for(msg, own)
            .and_then(|app| app.title)
            .unwrap_or_default(),
        kind if kind == i64::from(crate::call_records::CALL_RECORD_TYPE) => {
            crate::call_records::stored_session_summary(content)
        }
        _ => String::new(),
    }
}

impl Core {
    /// Store a received pat as its official 49/62 row, update the chat list
    /// without raising unread, announce it and finish the command. A pat
    /// already stored under its server ID (a replay, or the echo of the
    /// account's own pat) changes nothing, and one recalled before it arrived
    /// is not stored.
    pub(crate) fn apply_incoming_pat(
        &self,
        account: &str,
        receipt: &str,
        origin: &str,
        message: &AddMessage,
        pat: &IncomingPat,
    ) -> Result<()> {
        if self
            .store
            .recall_marker(account, &pat.thread, &pat.server_id)?
            .is_some()
        {
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(());
        }
        let reader = self.profile_reader(account)?;
        let title = render_with(&reader, &pat.info, &pat.thread);
        let content = content_document(&title, &pat.info);
        let row = PatRow {
            created_at: i64::from(message.created_at),
            status: i64::from(message.numbered6),
            server_seq: i64::from(
                message
                    .server_sequence
                    .context(wechat_error::codes::MISSING_VERIFIED_MESSAGE_SEQUENCE)?,
            ),
            content: &content,
            source: message.msgsource.as_deref().unwrap_or_default(),
        };
        let target = PatTarget {
            thread: &pat.thread,
            from: &pat.from,
            to: &pat.to,
            sender: &pat.sender,
            server_id: &pat.server_id,
        };
        let Some(source) = self.store_pat_row(account, receipt, &target, &row, &title)? else {
            self.store.put_runtime(account, receipt, b"1")?;
            return Ok(());
        };
        let id = message_id(&source)?;
        let direction = crate::MessageDirection::of(message.outgoing);
        self.store.append_event_once_and_put(
            account,
            &format!("message:{id}"),
            &crate::MessageCommittedEvent {
                direction,
                message_id: id.to_owned(),
                origin: origin.to_owned(),
                thread_id: pat.thread.clone(),
            },
            receipt,
            b"1",
        )?;
        Ok(())
    }

    /// Write a pat row and its chat-list update under `intent`. Returns
    /// `None` when a row with the same server ID that this intent didn't write
    /// already exists, which is left unchanged.
    pub(crate) fn store_pat_row(
        &self,
        account: &str,
        intent: &str,
        target: &PatTarget<'_>,
        row: &PatRow<'_>,
        summary: &str,
    ) -> Result<Option<SourceMessageId>> {
        let options = self.write_options(account, intent)?;
        self.ensure_biz_message_database_for_peer(account, intent, target.thread)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let own = self.profile_username(account)?;
        let superseded = self.prepare_supersede_unsafe_projection(
            account,
            intent,
            (&location, &keys, &options),
            target.thread,
            target.server_id,
            own.as_deref(),
        )?;
        let phase = format!("{intent}:message-started");
        let existing = wechat_profile::find_projected_message(
            &location,
            &keys,
            target.thread,
            target.server_id,
            &options,
        )?;
        let started = self.store.runtime(account, &phase)?.is_some();
        let source = match existing {
            // A row this intent didn't write is left as it is.
            Some(_) if !started => return Ok(None),
            // This intent wrote the row and stopped before finishing. The row keeps the names
            // it was written with; writing it again with today's names wouldn't match it.
            Some(source) => source,
            None => {
                self.store.put_runtime(account, &phase, b"1")?;
                let sort = wechat_profile::choose_message_sort_sequence(
                    &location,
                    &keys,
                    target.thread,
                    target.server_id,
                    row.created_at,
                    &options,
                )?;
                wechat_profile::apply_message_projection(
                    &location,
                    &keys,
                    &MessageProjection {
                        peer: target.thread.into(),
                        sender: target.sender.into(),
                        from: target.from.into(),
                        to: target.to.into(),
                        server_message_id: target.server_id.into(),
                        fields: row_fields(row, sort)?,
                        packed_other_fields: vec![],
                    },
                    &options,
                )?
                .source_id
            }
        };
        let mut names = vec![target.thread, target.from, target.to];
        names.sort_unstable();
        names.dedup();
        for name in names {
            wechat_profile::apply_contact_patch(
                &location,
                &keys,
                &ContactProjection {
                    username: name.into(),
                    fields: RawFields::new(),
                },
                &options,
            )?;
        }
        wechat_profile::apply_message_session_projection(
            &location,
            &keys,
            &MessageSessionProjection {
                source: source.clone(),
                peer: target.thread.into(),
                summary: summary.into(),
                outgoing: own.as_deref() == Some(target.sender),
                unread: false,
                sender: (!target.sender.is_empty()).then(|| target.sender.to_owned()),
                sender_display: None,
                created_by_this_intent: true,
            },
            &options,
        )?;
        if let Some(record) = superseded.as_ref() {
            let id = crate::message_id(&source)?;
            self.finish_supersede_unsafe_projection(
                account,
                intent,
                "live",
                record,
                Some(&id),
                own.as_deref() == Some(target.sender),
            )?;
        }
        Ok(Some(source))
    }

    /// Whether the saved message with this ID is a pat line.
    pub(crate) fn is_pat_message(&self, account: &str, id: &str) -> bool {
        crate::source_message_id(id)
            .ok()
            .and_then(|source| {
                self.profile_reader_owned(account)
                    .ok()?
                    .message(&source, None)
                    .ok()
            })
            .is_some_and(|msg| is_pat(&msg))
    }

    /// Apply a recall whose target is a pat line by deleting the row, as the
    /// official client does on both sides, move the chat list back to the
    /// previous message and announce the chat. Returns `false` when the target
    /// isn't a stored pat. When the marker's row is already gone (a retry
    /// after a delete whose chat-list update didn't finish), the chat list is
    /// still repaired and announced, and `false` lets the ordinary recall
    /// finish.
    pub(crate) fn project_pat_recall(
        &self,
        account: &str,
        marker: &wechat_store::RecallMarker,
        receipt: &str,
    ) -> Result<bool> {
        let (thread, server) = (marker.thread_id.as_str(), marker.server_id.as_str());
        let own = self.profile_username(account)?;
        let reader = self.profile_reader_owned(account)?;
        let targets = reader.messages_by_server_id(thread, server, own.as_deref())?;
        let (source, deleting) = match targets.as_slice() {
            [target] if is_pat(target) => (target.id.clone(), true),
            [] => {
                let Some(Ok(source)) = marker.message_id.as_deref().map(crate::source_message_id)
                else {
                    return Ok(false);
                };
                // The marker's row can survive as another message, such as an upload notice
                // its file replaced: that is an ordinary recall. A row that is gone is a pat
                // delete to finish only while the chat list still shows that delete
                // unfinished: still naming the pat, or moved back without its summary.
                match reader
                    .messages_by_ids(std::slice::from_ref(&source), own.as_deref())?
                    .as_slice()
                {
                    [row] if is_pat(row) => (source, true),
                    [_] => return Ok(false),
                    _ if session_names_pat(&reader, thread, &source)?
                        || session_awaiting_summary(&reader, thread, own.as_deref())?.is_some() =>
                    {
                        (source, false)
                    }
                    _ => return Ok(false),
                }
            }
            _ => return Ok(false),
        };
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        if source.table != format!("Msg_{:x}", md5::Md5::digest(thread.as_bytes())) {
            return Ok(false);
        }
        wechat_profile::delete_projected_message(
            &location,
            &keys,
            &source,
            PAT_LOCAL_TYPE,
            &options,
        )?;
        self.restore_session_after_delete(account, thread, own.as_deref(), &location, &options)?;
        // `message.recalled` is written before the row goes; this tells clients the chat list
        // changed once it has, also when a retry only finishes the chat list.
        self.store.append_event_once(
            account,
            &format!("pat-recall:{receipt}"),
            &crate::ThreadUpdatedEvent {
                source: Some("pat_recall".into()),
                ..crate::ThreadUpdatedEvent::of(thread)
            },
        )?;
        Ok(deleting)
    }

    /// Give the chat list the summary of the chat's newest remaining message
    /// when a delete moved the session back to it and left the summary empty.
    /// A session pointing anywhere else, or already summarised, is left alone,
    /// so this can be repeated.
    pub(crate) fn restore_session_after_delete(
        &self,
        account: &str,
        thread: &str,
        own: Option<&str>,
        location: &ProfileLocation,
        options: &WriteOptions,
    ) -> Result<()> {
        let reader = self.profile_reader_owned(account)?;
        let Some(latest) = session_awaiting_summary(&reader, thread, own)? else {
            return Ok(());
        };
        let (_, keys) = self.profile_location_keys(account)?;
        let summary = stored_session_summary(&latest, own);
        wechat_profile::apply_message_session_projection(
            location,
            &keys,
            &MessageSessionProjection {
                source: latest.id.clone(),
                peer: thread.into(),
                summary,
                outgoing: latest.outgoing == Some(true),
                unread: false,
                sender: latest.sender.clone().filter(|sender| !sender.is_empty()),
                sender_display: None,
                created_by_this_intent: false,
            },
            options,
        )?;
        Ok(())
    }
}

/// Whether the chat's session still names `source` as its last message, a pat, or as its first
/// unread pat: what a pat delete leaves behind when its chat-list update didn't finish.
fn session_names_pat(
    reader: &ProfileReader,
    thread: &str,
    source: &SourceMessageId,
) -> Result<bool> {
    let query = ListQuery {
        limit: Some(50),
        search: Some(thread.into()),
        ..Default::default()
    };
    let text = |fields: &RawFields, name: &str| match fields.get(name) {
        Some(SqlValue::Text(value) | SqlValue::Integer(value)) => value.clone(),
        _ => String::new(),
    };
    Ok(reader.threads(&query)?.items.iter().any(|session| {
        let fields = &session.raw_fields;
        session.username == thread
            && ((text(fields, "last_msg_locald_id") == source.local_id
                && text(fields, "last_msg_sub_type") == PAT_APP_SUBTYPE.to_string())
                || text(fields, "unread_first_pat_msg_local_id") == source.local_id)
    }))
}

/// The chat's newest remaining message, when its session points at it with an empty summary:
/// what a delete leaves until the summary is restored.
fn session_awaiting_summary(
    reader: &ProfileReader,
    thread: &str,
    own: Option<&str>,
) -> Result<Option<wechat_profile::Message>> {
    let Some(latest) = reader
        .latest_messages(&[thread.to_owned()], own)?
        .remove(thread)
    else {
        return Ok(None);
    };
    let query = ListQuery {
        limit: Some(50),
        search: Some(thread.into()),
        ..Default::default()
    };
    let text = |fields: &RawFields, name: &str| match fields.get(name) {
        Some(SqlValue::Text(value) | SqlValue::Integer(value)) => value.clone(),
        _ => String::new(),
    };
    let waiting = reader.threads(&query)?.items.iter().any(|session| {
        session.username == thread
            && text(&session.raw_fields, "last_msg_locald_id") == latest.id.local_id
            && text(&session.raw_fields, "summary").is_empty()
    });
    Ok(waiting.then_some(latest))
}

#[cfg(test)]
#[path = "pats_tests.rs"]
mod tests;
