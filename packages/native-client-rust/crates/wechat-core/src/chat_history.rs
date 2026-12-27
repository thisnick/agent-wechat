//! Combine and Forward chat histories: appmsg 49/19, and 49/40 stubs that carry one inline.
//!
//! `wechat_protocol::chat_history` reads each history once. This module holds the API types
//! built from it; the message's `body` text (`forwarded.rs`) and its `chatHistory` field both
//! come from the same read, so an item ID names the same `dataitem` wherever it appears.
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use wechat_protocol::chat_history as protocol;

pub(crate) use protocol::ItemMedia;
#[cfg(test)]
pub(crate) use protocol::{MAX_DEPTH, MAX_ITEMS, MAX_XML_NODES};

/// A forwarded chat history, the messages a Combine and Forward message carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatHistory {
    /// Title the sender's client gave the history, such as `Chat history of Alice and Bob`. Null
    /// when it has none.
    pub title: Option<String>,
    /// The forwarded messages in order. A nested history's messages are inside its item.
    pub items: Vec<ChatHistoryItem>,
    /// True when limits left items out: at most 500 items are read across all levels, at most
    /// 256 KiB of item text, and at most 1 MiB of XML per level and 2 MiB in all.
    pub truncated: bool,
}

/// One forwarded message inside a chat history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatHistoryItem {
    /// Item ID within this message: the item's position at each level, counted from 0 and joined
    /// with underscores, so `3_0` is the first item of the history nested as item `3`. The official
    /// client numbers items the same way. It stays the same for the message. Pass it back
    /// unchanged to routes that take an item ID.
    pub id: String,
    /// What the item is, read from `dataType`.
    pub kind: ChatHistoryItemKind,
    /// WeChat's numeric item type, such as 1 text, 2 image, 4 video, 8 file and 17 chat history.
    /// Omitted when the item has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub data_type: Option<u32>,
    /// Display name of the original sender, as saved in the history. Omitted when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_name: Option<String>,
    /// ID of the original sender, when the history saved one. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sender_id: Option<String>,
    /// When the original message was sent, as an RFC 3339 time. Omitted when the history did not
    /// save it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sent_at: Option<String>,
    /// The send time as the sender's client wrote it, such as `2026-01-01 12:00`, in that
    /// client's time zone. Omitted when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sent_at_text: Option<String>,
    /// Item title, such as a file's name or a link's or nested history's title. Omitted when there
    /// is none. Text over 64 KiB is cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// Item text: a text message's content, or a description for other items. Omitted when there
    /// is none. Text over 64 KiB is cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// File extension the sender gave, such as `pdf` or `mp4`. Omitted when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file_extension: Option<String>,
    /// Size in bytes the sender advertised for the item's file. Omitted when there is none, which
    /// does not mean the file is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub advertised_byte_length: Option<u64>,
    /// Length of a video item in seconds. Omitted for other items and when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_seconds: Option<u32>,
    /// Address a link item opens, when it is an http or https address. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// Items of a nested chat history, in order. Omitted for other items and when the nested
    /// history could not be read; `unavailable` then says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub items: Option<Vec<ChatHistoryItem>>,
    /// Why a nested history has no `items`. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable: Option<ChatHistoryUnavailable>,
}

/// What a chat-history item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChatHistoryItemKind {
    /// Text message (`dataType` 1).
    Text,
    /// Image (2).
    Image,
    /// Voice message (3).
    Voice,
    /// Video (4).
    Video,
    /// Link or article (5).
    Link,
    /// Location (6).
    Location,
    /// Music card (7).
    Music,
    /// File (8).
    File,
    /// Contact or Official Account card (16). Its card XML is never returned as text.
    ContactCard,
    /// Nested chat history (17).
    ChatHistory,
    /// Mini Program card (19).
    MiniProgram,
    /// WeChat Favorites note (21).
    Note,
    /// Channels post (22).
    Channels,
    /// Channels live stream (23).
    ChannelsLive,
    /// Sticker (37).
    Sticker,
    /// Any other or missing `dataType`.
    Other,
}

impl ChatHistoryItemKind {
    /// The bracketed label for an item of this kind, such as `[Image]`. None for text and other
    /// items, which have no label of their own.
    pub fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::Text | Self::Other => return None,
            Self::Image => "[Image]",
            Self::Voice => "[Voice]",
            Self::Video => "[Video]",
            Self::Link => "[Link]",
            Self::Location => "[Location]",
            Self::Music => "[Music]",
            Self::File => "[File]",
            Self::ContactCard => "[Contact Card]",
            Self::ChatHistory => "[Chat History]",
            Self::MiniProgram => "[Mini Program]",
            Self::Note => "[Note]",
            Self::Channels => "[Channels]",
            Self::ChannelsLive => "[Channels Live]",
            Self::Sticker => "[Sticker]",
        })
    }
}

/// Why a nested chat history's items could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChatHistoryUnavailable {
    /// It is nested more than four levels deep.
    DepthLimit,
    /// Its content is missing or is not a valid history.
    Unreadable,
}

/// A Combine and Forward message as read once from its XML.
pub(crate) struct Forwarded {
    /// 19 for a chat history, 40 for a stub standing in for an oversized one.
    pub subtype: i32,
    /// Outer `<title>`, empty when absent.
    pub title: String,
    /// Outer `<des>` of a stub.
    pub description: Option<String>,
    /// The items, or None when the message carries no readable history.
    pub history: Option<ChatHistory>,
}

impl From<protocol::ChatHistoryItemKind> for ChatHistoryItemKind {
    fn from(kind: protocol::ChatHistoryItemKind) -> Self {
        use protocol::ChatHistoryItemKind as P;
        match kind {
            P::Text => Self::Text,
            P::Image => Self::Image,
            P::Voice => Self::Voice,
            P::Video => Self::Video,
            P::Link => Self::Link,
            P::Location => Self::Location,
            P::Music => Self::Music,
            P::File => Self::File,
            P::ContactCard => Self::ContactCard,
            P::ChatHistory => Self::ChatHistory,
            P::MiniProgram => Self::MiniProgram,
            P::Note => Self::Note,
            P::Channels => Self::Channels,
            P::ChannelsLive => Self::ChannelsLive,
            P::Sticker => Self::Sticker,
            _ => Self::Other,
        }
    }
}

impl From<protocol::ChatHistoryUnavailable> for ChatHistoryUnavailable {
    fn from(reason: protocol::ChatHistoryUnavailable) -> Self {
        match reason {
            protocol::ChatHistoryUnavailable::DepthLimit => Self::DepthLimit,
            _ => Self::Unreadable,
        }
    }
}

impl From<protocol::ChatHistoryItem> for ChatHistoryItem {
    fn from(item: protocol::ChatHistoryItem) -> Self {
        Self {
            id: item.id,
            kind: item.kind.into(),
            data_type: item.data_type,
            sender_name: item.sender_name,
            sender_id: item.sender_id,
            sent_at: item
                .sent_at_unix
                .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
                .map(|time| time.to_rfc3339()),
            sent_at_text: item.sent_at_text,
            title: item.title,
            text: item.text,
            file_extension: item.file_extension,
            advertised_byte_length: item.advertised_byte_length,
            duration_seconds: item.duration_seconds,
            url: item.url,
            items: item
                .items
                .map(|items| items.into_iter().map(Into::into).collect()),
            unavailable: item.unavailable.map(Into::into),
        }
    }
}

impl From<protocol::ChatHistory> for ChatHistory {
    fn from(history: protocol::ChatHistory) -> Self {
        Self {
            title: history.title,
            items: history.items.into_iter().map(Into::into).collect(),
            truncated: history.truncated,
        }
    }
}

/// `value` with every character that could end a line replaced by a space. Text output gives a
/// received name, title or address one line, so it can't look like another field or message.
pub(crate) fn one_line(value: &str) -> String {
    value.replace(
        |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
        " ",
    )
}

pub(crate) fn utf8_prefix(value: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// Reads a subtype-19 message, or a subtype-40 stub whose real type is 19 (or that carries an
/// inline `<recorditem>` without a conflicting `<realinnertype>`). None for anything else.
pub(crate) fn read(content: &str) -> Option<Forwarded> {
    let forwarded = protocol::read(content)?;
    Some(Forwarded {
        subtype: forwarded.subtype,
        title: forwarded.title,
        description: forwarded.description,
        history: forwarded.history.map(Into::into),
    })
}

/// Whether two messages carry the same history; see `wechat_protocol::chat_history::same_history`.
pub(crate) fn same_history(a: &str, b: &str) -> bool {
    protocol::same_history(a, b)
}

/// One listed item and its download fields. None when `id` names no item `read` lists, so an
/// item ID can only reach a `<dataitem>` the history shows.
pub(crate) fn item_media(content: &str, id: &str) -> Option<(ChatHistoryItem, ItemMedia)> {
    protocol::item_media(content, id).map(|(item, media)| (item.into(), media))
}

#[cfg(test)]
#[path = "chat_history_tests.rs"]
mod tests;
