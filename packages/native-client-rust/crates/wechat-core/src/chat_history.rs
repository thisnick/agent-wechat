//! Combine and Forward chat histories: appmsg 49/19, and 49/40 stubs that carry one inline.
//!
//! One walker reads each history. The message's `body` text (`forwarded.rs`) and its
//! `chatHistory` field both come from it, so an item ID names the same `dataitem` wherever it
//! appears. Each XML layer is parsed once within the limits below; message text is never
//! searched for metadata.
use roxmltree::{Document, Node, ParsingOptions};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub(crate) const MAX_XML_BYTES: usize = 1024 * 1024;
const MAX_PARSED_BYTES: usize = 2 * MAX_XML_BYTES;
pub(crate) const MAX_XML_NODES: u32 = 20_000;
/// Most items read from one message, counting every nesting level.
pub(crate) const MAX_ITEMS: usize = 500;
/// Deepest nesting level whose items are read; deeper histories are marked `depth_limit`.
pub(crate) const MAX_DEPTH: usize = 4;
/// Longest text kept in one item field; longer text is cut at a character boundary.
const MAX_FIELD_BYTES: usize = 64 * 1024;
/// Total item text kept for one message; later items are left out and `truncated` is set.
const MAX_TEXT_BYTES: usize = 256 * 1024;
/// Send times outside 2000-01-01..2100-01-01 are not plausible Unix seconds and are dropped.
const SENT_AT_RANGE: std::ops::Range<i64> = 946_684_800..4_102_444_800;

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

    fn from_data_type(data_type: Option<u32>) -> Self {
        match data_type {
            Some(1) => Self::Text,
            Some(2) => Self::Image,
            Some(3) => Self::Voice,
            Some(4) => Self::Video,
            Some(5) => Self::Link,
            Some(6) => Self::Location,
            Some(7) => Self::Music,
            Some(8) => Self::File,
            Some(16) => Self::ContactCard,
            Some(17) => Self::ChatHistory,
            Some(19) => Self::MiniProgram,
            Some(21) => Self::Note,
            Some(22) => Self::Channels,
            Some(23) => Self::ChannelsLive,
            Some(37) => Self::Sticker,
            _ => Self::Other,
        }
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

pub(crate) fn parse(xml: &str) -> Option<Document<'_>> {
    if xml.len() > MAX_XML_BYTES {
        return None;
    }
    Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_XML_NODES,
            ..Default::default()
        },
    )
    .ok()
}

fn is(node: Node<'_, '_>, name: &str) -> bool {
    node.has_tag_name(name) && node.tag_name().namespace().is_none()
}

pub(crate) fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|node| is(*node, name))
}

/// Only direct text, including CDATA. XML entities have already been decoded
/// by roxmltree at this layer; do not unescape this string a second time.
pub(crate) fn text(node: Node<'_, '_>) -> Option<String> {
    let value: String = node
        .children()
        .filter(|node| node.is_text())
        .filter_map(|node| node.text())
        .collect();
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

pub(crate) fn field(node: Node<'_, '_>, name: &str) -> Option<String> {
    text(child(node, name)?)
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
    read_with(content, false)
}

/// The history with every item's title and text exactly as the XML has them: not cut, and not
/// hidden when they hold message XML. Only for telling two histories apart, never for display.
pub(crate) fn read_exact(content: &str) -> Option<ChatHistory> {
    read_with(content, true)?.history
}

/// Whether two messages carry the same history: the same title and, item by item, the same
/// sender, title, text and nesting, compared exactly. Other item fields are left out, as a sent
/// history's echo may differ in them.
pub(crate) fn same_history(a: &str, b: &str) -> bool {
    fn same(a: &[ChatHistoryItem], b: &[ChatHistoryItem]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| {
                a.sender_name == b.sender_name
                    && a.title == b.title
                    && a.text == b.text
                    && a.unavailable == b.unavailable
                    && match (&a.items, &b.items) {
                        (Some(a), Some(b)) => same(a, b),
                        (None, None) => true,
                        _ => false,
                    }
            })
    }
    match (read_exact(a), read_exact(b)) {
        (Some(a), Some(b)) => {
            a.title == b.title && a.truncated == b.truncated && same(&a.items, &b.items)
        }
        _ => false,
    }
}

fn read_with(content: &str, exact: bool) -> Option<Forwarded> {
    let document = parse(content)?;
    let root = document.root_element();
    if !is(root, "msg") {
        return None;
    }
    let app = child(root, "appmsg")?;
    let subtype = field(app, "type")?.parse::<i32>().ok()?;
    let record = child(app, "recorditem");
    if subtype == 40 {
        let real_inner_type = field(app, "realinnertype").and_then(|v| v.parse::<i32>().ok());
        match real_inner_type {
            Some(19) => {}
            None if record.is_some() => {}
            _ => return None,
        }
    } else if subtype != 19 {
        return None;
    }
    let title = field(app, "title").unwrap_or_default();
    let history = record.and_then(|record| {
        let mut walker = Walker {
            parsed_bytes: content.len(),
            exact,
            ..Walker::default()
        };
        let items = walker.embedded(record, "", 0);
        let items = match items {
            Some(items) if walker.truncated || !items.is_empty() => items,
            None if walker.truncated => Vec::new(),
            _ => return None,
        };
        Some(ChatHistory {
            title: (!title.is_empty()).then(|| clip(&title)),
            items,
            truncated: walker.truncated,
        })
    });
    Some(Forwarded {
        subtype,
        description: (subtype == 40).then(|| field(app, "des")).flatten(),
        title,
        history,
    })
}

/// The download fields of one chat-history item, read from its `<dataitem>`. Never serialized:
/// CDN addresses and keys stay inside the daemon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ItemMedia {
    /// `cdndataurl` and `cdndatakey`: the full copy.
    pub data_url: Option<String>,
    pub data_key: Option<String>,
    /// `cdnthumburl` and `cdnthumbkey`: the thumbnail.
    pub thumb_url: Option<String>,
    pub thumb_key: Option<String>,
    /// `thumbfiletype`: the CDN file type the thumbnail was stored with, when the item says.
    pub thumb_file_type: Option<u32>,
    /// `datasize` and `thumbsize`.
    pub data_size: Option<u64>,
    pub thumb_size: Option<u64>,
    /// `tpdataurl`, `tpaeskey`, `tpthumburl` and `tpthumbaeskey`: WeCom (Enterprise WeChat) HTTPS
    /// copies, for an item from a WeCom sender that has no CDN reference.
    pub tp_data_url: Option<String>,
    pub tp_data_key: Option<String>,
    pub tp_thumb_url: Option<String>,
    pub tp_thumb_key: Option<String>,
    /// `tpauthkey`: sent in the `authkey` header of WeCom downloads.
    pub tp_auth_key: Option<String>,
}

/// One listed item and its download fields. None when `id` names no item `read` lists, so an
/// item ID can only reach a `<dataitem>` the history shows.
pub(crate) fn item_media(content: &str, id: &str) -> Option<(ChatHistoryItem, ItemMedia)> {
    let item = find(&read(content)?.history?.items, id)?.clone();
    let path = id
        .split('_')
        .map(|part| part.parse::<usize>().ok())
        .collect::<Option<Vec<_>>>()?;
    let document = parse(content)?;
    // `read` has checked the outer `<msg><appmsg>` shape.
    let app = child(document.root_element(), "appmsg")?;
    let mut budget = content.len();
    let media = locate(child(app, "recorditem")?, &path, &mut budget)?;
    Some((item, media))
}

fn find<'a>(items: &'a [ChatHistoryItem], id: &str) -> Option<&'a ChatHistoryItem> {
    items.iter().find_map(|item| {
        if item.id == id {
            Some(item)
        } else {
            find(item.items.as_deref()?, id)
        }
    })
}

/// Follows `path` from a `<recorditem>` or `<recordxml>` container, under the same parse limits
/// as the walker.
fn locate(container: Node<'_, '_>, path: &[usize], budget: &mut usize) -> Option<ItemMedia> {
    if let Some(record) = child(container, "recordinfo") {
        return locate_in(record, path, budget);
    }
    let xml = text(container)?;
    *budget += xml.len();
    if xml.len() > MAX_XML_BYTES || *budget > MAX_PARSED_BYTES {
        return None;
    }
    let document = parse(&xml)?;
    locate_in(document.root_element(), path, budget)
}

fn locate_in(record: Node<'_, '_>, path: &[usize], budget: &mut usize) -> Option<ItemMedia> {
    let (index, rest) = path.split_first()?;
    if !is(record, "recordinfo") {
        return None;
    }
    let node = child(record, "datalist")?
        .children()
        .filter(|n| is(*n, "dataitem"))
        .nth(*index)?;
    if !rest.is_empty() {
        return locate(child(node, "recordxml")?, rest, budget);
    }
    let size = |name: &str| field(node, name).and_then(|v| v.parse::<u64>().ok());
    Some(ItemMedia {
        data_url: field(node, "cdndataurl"),
        data_key: field(node, "cdndatakey"),
        thumb_url: field(node, "cdnthumburl"),
        thumb_key: field(node, "cdnthumbkey"),
        thumb_file_type: field(node, "thumbfiletype")
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v != 0),
        data_size: size("datasize"),
        thumb_size: size("thumbsize"),
        tp_data_url: field(node, "tpdataurl"),
        tp_data_key: field(node, "tpaeskey"),
        tp_thumb_url: field(node, "tpthumburl"),
        tp_thumb_key: field(node, "tpthumbaeskey"),
        tp_auth_key: field(node, "tpauthkey"),
    })
}

fn clip(value: &str) -> String {
    utf8_prefix(value, MAX_FIELD_BYTES).to_owned()
}

#[derive(Default)]
struct Walker {
    items: usize,
    parsed_bytes: usize,
    text_bytes: usize,
    truncated: bool,
    /// Keep titles and text exactly as the XML has them (see `read_exact`).
    exact: bool,
}

impl Walker {
    /// Item text worth showing, cut to the field limit. Some items carry their own XML, such as a
    /// contact card's `<msg …>`, in `datatitle` or `datadesc`; that is never shown as text. A text
    /// item keeps whatever its sender typed.
    fn readable(&self, kind: ChatHistoryItemKind, value: Option<String>) -> Option<String> {
        let value = value?;
        if self.exact {
            return Some(value);
        }
        let trimmed = value.trim();
        let markup = trimmed.ends_with('>')
            && trimmed
                .strip_prefix('<')
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c == '?' || c.is_ascii_alphabetic());
        (kind == ChatHistoryItemKind::Text || !markup).then(|| clip(&value))
    }

    /// `<recorditem>` and `<recordxml>` hold either escaped or CDATA XML or an actual
    /// `<recordinfo>` element; both forms occur without changing message semantics. None when
    /// the container holds no readable history.
    fn embedded(
        &mut self,
        container: Node<'_, '_>,
        path: &str,
        depth: usize,
    ) -> Option<Vec<ChatHistoryItem>> {
        if let Some(record) = child(container, "recordinfo") {
            return self.record(record, path, depth);
        }
        let xml = text(container)?;
        if xml.len() > MAX_XML_BYTES || self.parsed_bytes + xml.len() > MAX_PARSED_BYTES {
            self.truncated = true;
            return Some(Vec::new());
        }
        self.parsed_bytes += xml.len();
        let document = parse(&xml)?;
        self.record(document.root_element(), path, depth)
    }

    fn record(
        &mut self,
        record: Node<'_, '_>,
        path: &str,
        depth: usize,
    ) -> Option<Vec<ChatHistoryItem>> {
        if !is(record, "recordinfo") {
            return None;
        }
        let list = child(record, "datalist")?;
        let mut items = Vec::new();
        for (index, node) in list.children().filter(|n| is(*n, "dataitem")).enumerate() {
            if self.truncated {
                break;
            }
            if self.items == MAX_ITEMS || self.text_bytes >= MAX_TEXT_BYTES {
                self.truncated = true;
                break;
            }
            self.items += 1;
            let id = if path.is_empty() {
                index.to_string()
            } else {
                format!("{path}_{index}")
            };
            items.push(self.item(node, id, depth));
        }
        Some(items)
    }

    fn item(&mut self, node: Node<'_, '_>, id: String, depth: usize) -> ChatHistoryItem {
        let data_type = node
            .attribute("datatype")
            .and_then(|v| v.trim().parse::<u32>().ok());
        let source = child(node, "dataitemsource");
        let in_source = |name: &str| source.and_then(|source| field(source, name));
        let nested = child(node, "recordxml");
        let kind = if nested.is_some() {
            ChatHistoryItemKind::ChatHistory
        } else {
            ChatHistoryItemKind::from_data_type(data_type)
        };
        let mut item = ChatHistoryItem {
            id,
            kind,
            data_type,
            sender_name: field(node, "sourcename")
                .or_else(|| field(node, "displayname"))
                .or_else(|| in_source("sourcename"))
                .or_else(|| in_source("displayname"))
                .map(|v| clip(&v)),
            sender_id: in_source("fromusr").filter(|v| plain_id(v)),
            sent_at: field(node, "srcMsgCreateTime")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|v| SENT_AT_RANGE.contains(v))
                .and_then(|v| chrono::DateTime::from_timestamp(v, 0))
                .map(|v| v.to_rfc3339()),
            sent_at_text: field(node, "sourcetime").map(|v| clip(&v)),
            title: self.readable(kind, field(node, "datatitle")),
            text: self.readable(kind, field(node, "datadesc")),
            file_extension: field(node, "datafmt").filter(|v| plain_id(v) && v.len() <= 32),
            advertised_byte_length: field(node, "datasize").and_then(|v| v.parse().ok()),
            duration_seconds: (kind == ChatHistoryItemKind::Video)
                .then(|| field(node, "duration").and_then(|v| v.parse().ok()))
                .flatten(),
            url: field(node, "link")
                .or_else(|| child(node, "weburlitem").and_then(|w| field(w, "clean_url")))
                .filter(|v| web_url(v)),
            items: None,
            unavailable: None,
        };
        self.text_bytes += [
            &item.sender_name,
            &item.sent_at_text,
            &item.title,
            &item.text,
            &item.url,
        ]
        .into_iter()
        .flatten()
        .map(String::len)
        .sum::<usize>();
        if kind == ChatHistoryItemKind::ChatHistory {
            match nested {
                Some(_) if depth == MAX_DEPTH => {
                    item.unavailable = Some(ChatHistoryUnavailable::DepthLimit);
                }
                Some(nested) => match self.embedded(nested, &item.id, depth + 1) {
                    Some(children) => item.items = Some(children),
                    None => item.unavailable = Some(ChatHistoryUnavailable::Unreadable),
                },
                None => item.unavailable = Some(ChatHistoryUnavailable::Unreadable),
            }
        }
        item
    }
}

/// A short identifier without spaces or control characters, such as a username or extension.
fn plain_id(value: &str) -> bool {
    value.len() <= 256 && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn web_url(value: &str) -> bool {
    let lower = value.get(..8).unwrap_or(value).to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && value.len() <= 8192
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
#[path = "chat_history_tests.rs"]
mod tests;
