//! Group Notes (接龙, type 49 subtype 53).
//!
//! A note's visible text is its app message's `<title>`: the title, the example line, the
//! numbered entries and any additional text. `<extinfo><solitaire_info>` carries the same note
//! as escaped XML. Its ranges (`tt` title, `ex` example, `tl` additional text and each entry's
//! `r`) are `offset-length` spans of the `<title>` text in UTF-16 code units, and `0-0` means
//! the part is absent. `sid` is shared by every copy of one note: each new entry posts a new
//! message that repeats the whole list. A part or entry that can't be read is left out rather
//! than losing the whole note.
use crate::quotes::{child, leaf};
use crate::{GroupNoteEntry, MessageSummary};

/// App-message subtype of a Group Note.
pub(crate) const SUBTYPE: i32 = 53;
/// The most entries a summary carries.
pub const MAX_ENTRIES: usize = 200;
/// The longest `<title>` read for a note: it holds the whole list.
pub(crate) const MAX_TITLE_BYTES: usize = 128 * 1024;
const MAX_SOLITAIRE_BYTES: usize = 256 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024;

/// The `<title>` text official clients write for a note.
pub(crate) fn render<'a>(
    title: &str,
    format: Option<&str>,
    entries: impl IntoIterator<Item = &'a str>,
    extra: Option<&str>,
) -> String {
    let mut text = title.to_owned();
    if let Some(format) = format.filter(|value| !value.is_empty()) {
        text.push('\n');
        text.push_str(format);
    }
    text.push_str("\n\n");
    for (index, entry) in entries.into_iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&format!("{}. {entry}", index + 1));
    }
    if let Some(extra) = extra.filter(|value| !value.is_empty()) {
        text.push_str("\n\n");
        text.push_str(extra);
    }
    text
}

/// A note as its message stores it: the parts of `<title>` its ranges select, and its creator
/// and each entry's member, time and text exactly as written, so a join can repeat them.
pub(crate) struct StoredNote {
    pub(crate) note_id: String,
    pub(crate) author: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) format: Option<String>,
    pub(crate) extra: Option<String>,
    /// The first [`MAX_ENTRIES`] entries.
    pub(crate) entries: Vec<StoredEntry>,
    /// Every part and entry was read, the creator is named, and there are no more entries than
    /// `entries` holds. A join repeats the whole list, so it needs a complete note.
    pub(crate) complete: bool,
}

/// One entry: `<u>`, `<t>` and `<c>` as written (`c` falls back to the text `r` selects).
pub(crate) struct StoredEntry {
    pub(crate) user: String,
    pub(crate) time: String,
    pub(crate) text: String,
}

/// The note in an app message, or `None` when its `solitaire_info` is missing or malformed.
/// The message body is the `<title>` either way.
pub(crate) fn parse(app: roxmltree::Node<'_, '_>, title: Option<&str>) -> Option<MessageSummary> {
    let note = read(app, title)?;
    let entries = note
        .entries
        .into_iter()
        .map(|entry| GroupNoteEntry {
            sender_id: account_id(&entry.user),
            created_at: entry
                .time
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|seconds| *seconds > 0)
                .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
                .map(|time| time.to_rfc3339()),
            text: entry.text,
        })
        .collect();
    Some(MessageSummary::GroupNote {
        note_id: note.note_id,
        title: note.title,
        format: note.format,
        extra: note.extra,
        author_id: note.author.as_deref().and_then(account_id),
        entries,
    })
}

/// The stored note in an app message (`<appmsg>`) whose `<title>` text is `title`.
pub(crate) fn read(app: roxmltree::Node<'_, '_>, title: Option<&str>) -> Option<StoredNote> {
    let xml = leaf(child(child(app, "extinfo")?, "solitaire_info")?)?;
    let xml = xml.trim();
    if xml.len() > MAX_SOLITAIRE_BYTES {
        return None;
    }
    let upper = xml.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 65536,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "solitaire" || root.tag_name().namespace().is_some() {
        return None;
    }
    let units: Vec<u16> = title.unwrap_or_default().encode_utf16().collect();
    // A missing range leaves its part out, and so does an unreadable one.
    let mut complete = true;
    let mut part = |name: &str| match child(root, name) {
        None => None,
        Some(node) => {
            let text = leaf(node).and_then(|range| span(&units, &range));
            complete &= text.is_some();
            text.flatten()
        }
    };
    let (title, format, extra) = (part("tt"), part("ex"), part("tl"));
    let note_id = account_id(&leaf(child(root, "sid")?)?)?;
    let items: Vec<_> = child(root, "content")
        .into_iter()
        .flat_map(|content| content.children())
        .filter(|node| node.is_element() && node.tag_name().name() == "i")
        .collect();
    let entries: Vec<_> = items
        .iter()
        .filter_map(|item| entry(*item, &units))
        .take(MAX_ENTRIES)
        .collect();
    let author = child(root, "au").and_then(leaf);
    complete &=
        author.is_some() && child(root, "content").is_some() && entries.len() == items.len();
    Some(StoredNote {
        note_id,
        author,
        title,
        format,
        extra,
        entries,
        complete,
    })
}

fn entry(item: roxmltree::Node<'_, '_>, units: &[u16]) -> Option<StoredEntry> {
    let text = match child(item, "c") {
        Some(node) => display(&leaf(node)?)?,
        None => span(units, &leaf(child(item, "r")?)?)??,
    };
    let field = |name: &str| child(item, name).and_then(leaf).unwrap_or_default();
    Some(StoredEntry {
        user: field("u"),
        time: field("t"),
        text,
    })
}

/// The text an `offset-length` range selects, `Some(None)` for an absent part, or `None` when
/// the range is malformed or falls outside the text or inside a surrogate pair.
fn span(units: &[u16], range: &str) -> Option<Option<String>> {
    let (offset, length) = range.trim().split_once('-')?;
    let (offset, length) = (offset.parse::<usize>().ok()?, length.parse::<usize>().ok()?);
    if length == 0 {
        return (offset == 0).then_some(None);
    }
    let text = String::from_utf16(units.get(offset..offset.checked_add(length)?)?).ok()?;
    Some(Some(display(&text)?))
}

fn display(text: &str) -> Option<String> {
    (text.len() <= MAX_TEXT_BYTES
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')))
    .then(|| text.to_owned())
}

fn account_id(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= 256
        && !value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>')))
    .then(|| value.to_owned())
}

#[cfg(test)]
#[path = "group_notes_tests.rs"]
mod tests;
