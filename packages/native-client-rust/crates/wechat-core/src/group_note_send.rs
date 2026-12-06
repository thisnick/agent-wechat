//! Sending a Group Note (接龙, `49/53`): starting a note or adding an entry to one.
//!
//! The official client builds the whole note itself and sends it as one CGI 222 app message
//! with a constant msgsource in AppMsg field 12; nothing note-specific is requested first.
//! Every entry posts a new message that repeats the whole list with the same note ID (`sid`),
//! built from the newest copy of that note in the chat. The `<title>` text and the
//! `solitaire_info` ranges follow [`crate::group_notes`]. The sender gets no sync echo, so its
//! own row is stored from the reply.
use crate::group_notes::{StoredEntry, StoredNote};
use crate::Core;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use wechat_error::codes;

/// AppMsg field 12 the official client sends with every Group Note.
pub(crate) const MSG_SOURCE: &str = "<msgsource><alnode><fr>1</fr></alnode></msgsource>";
const MAX_TITLE_CHARS: usize = 200;
const MAX_TEXT_CHARS: usize = 2000;
/// How many of a chat's newest app messages a join looks through for a newer copy.
const MAX_SCANNED_MESSAGES: usize = 5000;

/// Start a Group Note (接龙) or add your entry to one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum GroupNoteSendRequest {
    /// Start a Group Note, or add your entry to one with `joinMessageId`.
    GroupNote {
        /// ID of the group.
        #[serde(rename = "threadId")]
        thread_id: String,
        /// Group Note to add your entry to. The newest copy with the same note ID is used.
        /// Leave out to start a new note.
        #[serde(rename = "joinMessageId")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        join_message_id: Option<String>,
        /// Title of a new note. Required when starting one; refused when joining.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        title: Option<String>,
        /// Example line for entries of a new note. Refused when joining.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        format: Option<String>,
        /// Additional text shown after the entries of a new note. Refused when joining: the
        /// note's existing text is kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        extra: Option<String>,
        /// Your entry. One line.
        text: String,
    },
}

impl GroupNoteSendRequest {
    /// The group this note goes to.
    pub fn destination(&self) -> &str {
        let Self::GroupNote { thread_id, .. } = self;
        thread_id
    }

    /// Check the request's shape before any profile read.
    pub fn validate(&self) -> Result<()> {
        let Self::GroupNote {
            thread_id,
            join_message_id,
            title,
            format,
            extra,
            text,
        } = self;
        ensure!(
            !thread_id.is_empty()
                && thread_id.len() <= 256
                && thread_id.ends_with("@chatroom")
                && !thread_id
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace()),
            codes::INVALID_GROUP_NOTE_REQUEST
        );
        ensure!(
            line(text, MAX_TEXT_CHARS, false),
            codes::INVALID_GROUP_NOTE_REQUEST
        );
        match join_message_id {
            Some(id) => ensure!(
                !id.is_empty()
                    && id.len() <= 1024
                    && title.is_none()
                    && format.is_none()
                    && extra.is_none(),
                codes::INVALID_GROUP_NOTE_REQUEST
            ),
            None => ensure!(
                title
                    .as_deref()
                    .is_some_and(|title| line(title, MAX_TITLE_CHARS, false))
                    && format
                        .as_deref()
                        .is_none_or(|format| line(format, MAX_TITLE_CHARS, false))
                    && extra
                        .as_deref()
                        .is_none_or(|extra| line(extra, MAX_TEXT_CHARS, true)),
                codes::INVALID_GROUP_NOTE_REQUEST
            ),
        }
        Ok(())
    }
}

/// Text that is not blank, within `max` characters and free of control characters (a newline
/// only where `multiline`). `]]>` is refused until the official client's handling of it inside
/// `solitaire_info` has been checked.
fn line(text: &str, max: usize, multiline: bool) -> bool {
    !text.trim().is_empty()
        && text.chars().nth(max).is_none()
        && !text.contains("]]>")
        && !text
            .chars()
            .any(|c| c.is_control() && !(multiline && c == '\n'))
}

/// A Group Note send sealed in its intent before submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResolvedGroupNoteSend {
    pub(crate) request: GroupNoteSendRequest,
    /// `<appmsg …>…</appmsg><fromusername>…</fromusername>`, AppMsg field 6.
    pub(crate) xml: String,
    /// The note's text, at most [`MAX_SUMMARY_BYTES`], the chat-list summary of our own row.
    pub(crate) summary: String,
    /// The note's `sid`, shared by every copy. Empty in an intent sealed before it was kept.
    #[serde(default)]
    pub(crate) note_id: String,
}

/// The longest chat-list summary stored for our own copy of a note.
const MAX_SUMMARY_BYTES: usize = 16 * 1024;

/// `text` cut to at most `max` bytes at a character boundary.
fn prefix(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// One copy of a note to send.
pub(crate) struct NoteDraft<'a> {
    pub(crate) title: &'a str,
    pub(crate) format: Option<&'a str>,
    pub(crate) extra: Option<&'a str>,
    /// The note's creator (`au`).
    pub(crate) author: &'a str,
    pub(crate) note_id: &'a str,
    /// The copy that starts the note (`loss` 1).
    pub(crate) starts: bool,
    /// Each entry's member (`u`), Unix time it was added (`t`) and text (`c`).
    pub(crate) entries: &'a [StoredEntry],
}

fn utf16(text: &str) -> usize {
    text.encode_utf16().count()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The app message content official clients send for a note: the compact `<appmsg>` with the
/// rendered `<title>` and the `solitaire_info` ranges in UTF-16 code units, then
/// `<fromusername>`, without a `<msg>` wrapper.
pub(crate) fn note_xml(sender: &str, draft: &NoteDraft<'_>) -> (String, String) {
    let format = draft.format.filter(|value| !value.is_empty());
    let extra = draft.extra.filter(|value| !value.is_empty());
    let title_text = crate::group_notes::render(
        draft.title,
        format,
        draft.entries.iter().map(|entry| entry.text.as_str()),
        extra,
    );
    let range = |offset: usize, text: &str| format!("{offset}-{}", utf16(text));
    let mut offset = utf16(draft.title);
    let ex = match format {
        Some(format) => {
            let ex = range(offset + 1, format);
            offset += 1 + utf16(format);
            ex
        }
        None => "0-0".to_owned(),
    };
    offset += 2;
    let mut items = String::new();
    for (index, entry) in draft.entries.iter().enumerate() {
        if index > 0 {
            offset += 1;
        }
        offset += utf16(&format!("{}. ", index + 1));
        items.push_str(&format!(
            "<i><u>{}</u><h>0</h><s>.</s><t>{}</t><r>{}</r><c>{}</c></i>",
            escape(&entry.user),
            escape(&entry.time),
            range(offset, &entry.text),
            escape(&entry.text)
        ));
        offset += utf16(&entry.text);
    }
    let tl = extra.map_or_else(|| "0-0".to_owned(), |extra| range(offset + 2, extra));
    let solitaire = format!(
        "<solitaire><tt>0-{}</tt><ex>{ex}</ex><tl>{tl}</tl><s>.</s><au>{}</au><hrt>1</hrt><loss>{}</loss><sid>{}</sid><content><s>{}</s>{items}</content></solitaire>",
        utf16(draft.title),
        escape(draft.author),
        u8::from(draft.starts),
        escape(draft.note_id),
        draft.entries.len(),
    );
    let xml = format!(
        concat!(
            "<appmsg appid=\"\" sdkver=\"0\"><title>{}</title><des></des><action></action>",
            "<type>53</type><showtype>0</showtype><soundtype>0</soundtype><mediatagname></mediatagname>",
            "<messageext></messageext><messageaction></messageaction><content></content>",
            "<contentattr>0</contentattr><url></url><lowurl></lowurl><dataurl></dataurl>",
            "<lowdataurl></lowdataurl><songalbumurl></songalbumurl><songlyric></songlyric>",
            "<template_id></template_id><appattach><totallen>0</totallen><attachid></attachid>",
            "<emoticonmd5></emoticonmd5><fileext></fileext><aeskey></aeskey></appattach>",
            "<extinfo><solitaire_info><![CDATA[{}]]></solitaire_info></extinfo>",
            "<sourceusername></sourceusername><sourcedisplayname></sourcedisplayname>",
            "<thumburl></thumburl><md5></md5><statextstr></statextstr></appmsg>",
            "<fromusername>{}</fromusername>"
        ),
        escape(&title_text),
        solitaire,
        escape(sender)
    );
    (xml, title_text)
}

/// A new note ID: the time in milliseconds, an underscore and a random number, as the official
/// client writes it.
fn new_note_id(now_ms: i64) -> String {
    format!("{now_ms}_{}", uuid::Uuid::new_v4().as_u128() % 10_000)
}

/// The stored note of a saved Group Note message, with the group sender prefix removed.
pub(crate) fn stored_note(msg: &wechat_profile::Message) -> Option<StoredNote> {
    if msg.local_type.parse::<u64>().ok()? >> 32
        != u64::try_from(crate::group_notes::SUBTYPE).ok()?
    {
        return None;
    }
    let content = crate::quotes::forwarded_content(msg)?.trim_start();
    let upper = content.to_ascii_uppercase();
    if content.len() > 256 * 1024 || upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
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
    let app = crate::quotes::child(doc.root_element(), "appmsg")?;
    let title = crate::quotes::child(app, "title").and_then(crate::quotes::leaf);
    crate::group_notes::read(app, title.as_deref())
}

impl Core {
    /// Build the note a Group Note send carries. A join builds on the newest copy of the note
    /// in the chat, keeping every earlier entry as written, and adds ours at the end.
    pub(crate) fn resolve_group_note(
        &self,
        account: &str,
        request: &GroupNoteSendRequest,
    ) -> Result<ResolvedGroupNoteSend> {
        let GroupNoteSendRequest::GroupNote {
            thread_id,
            join_message_id,
            title,
            format,
            extra,
            text,
        } = request;
        let own = self.account_state(account)?.own_username.clone();
        let now = chrono::Utc::now();
        let ours = StoredEntry {
            user: own.clone(),
            time: now.timestamp().to_string(),
            text: text.clone(),
        };
        let (xml, summary, note_id) = match join_message_id {
            None => {
                let note_id = new_note_id(now.timestamp_millis());
                let (xml, summary) = note_xml(
                    &own,
                    &NoteDraft {
                        title: title.as_deref().unwrap_or_default(),
                        format: format.as_deref(),
                        extra: extra.as_deref(),
                        author: &own,
                        note_id: &note_id,
                        starts: true,
                        entries: &[ours],
                    },
                );
                (xml, summary, note_id)
            }
            Some(id) => {
                let mut note = self.newest_group_note(account, thread_id, id)?;
                // Joining repeats every earlier entry, so it needs all of them.
                ensure!(
                    note.complete && note.entries.len() < crate::group_notes::MAX_ENTRIES,
                    codes::GROUP_NOTE_UNAVAILABLE
                );
                note.entries.push(ours);
                let (xml, summary) = note_xml(
                    &own,
                    &NoteDraft {
                        title: note.title.as_deref().unwrap_or_default(),
                        format: note.format.as_deref(),
                        extra: note.extra.as_deref(),
                        author: note.author.as_deref().unwrap_or_default(),
                        note_id: &note.note_id,
                        starts: false,
                        entries: &note.entries,
                    },
                );
                (xml, summary, note.note_id)
            }
        };
        Ok(ResolvedGroupNoteSend {
            request: request.clone(),
            xml,
            summary: prefix(&summary, MAX_SUMMARY_BYTES).to_owned(),
            note_id,
        })
    }

    /// The newest unrecalled copy in `thread` of the note saved as `message_id`.
    fn newest_group_note(
        &self,
        account: &str,
        thread: &str,
        message_id: &str,
    ) -> Result<StoredNote> {
        let reader = self.profile_reader_owned(account)?;
        let own = self.profile_username(account)?;
        let source = crate::source_message_id(message_id)?;
        let clicked = reader.message(&source, own.as_deref())?;
        ensure!(
            clicked.peer.as_deref() == Some(thread),
            codes::GROUP_NOTE_UNAVAILABLE
        );
        let note = stored_note(&clicked).context(codes::GROUP_NOTE_UNAVAILABLE)?;
        let mut query = wechat_profile::MessageQuery {
            chat: Some(thread.to_owned()),
            own_username: own.clone(),
            limit: Some(200),
            cursor: None,
            message_type: Some(49),
        };
        let mut scanned = 0;
        loop {
            let page = reader.messages(&query)?;
            for msg in page.items {
                if msg.id == source {
                    // The copy named in the request is the newest; it must not be recalled.
                    self.ensure_message_not_recalled_with_reader(account, message_id, &reader)?;
                    return Ok(note);
                }
                scanned += 1;
                if let Some(copy) = stored_note(&msg).filter(|copy| copy.note_id == note.note_id) {
                    if self.observe_profile_recall(account, &msg)?.is_none() {
                        return Ok(copy);
                    }
                }
            }
            if scanned >= MAX_SCANNED_MESSAGES {
                bail!(codes::GROUP_NOTE_UNAVAILABLE);
            }
            match page.next_cursor {
                Some(cursor) => query.cursor = Some(cursor),
                None => {
                    self.ensure_message_not_recalled_with_reader(account, message_id, &reader)?;
                    return Ok(note);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "group_note_send_tests.rs"]
mod tests;
