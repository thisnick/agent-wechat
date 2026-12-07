//! Combine and Forward chat histories: appmsg 49/19, and 49/40 stubs that carry one inline.
//!
//! One walker reads each history, so an item ID names the same `dataitem` wherever a caller
//! shows it. Each XML layer is parsed once within the limits below; message text is never
//! searched for metadata. Display text, such as bracketed kind labels, is left to the caller.
use roxmltree::{Document, Node, ParsingOptions};

/// Largest XML read at one nesting level.
pub const MAX_XML_BYTES: usize = 1024 * 1024;
const MAX_PARSED_BYTES: usize = 2 * MAX_XML_BYTES;
/// Most XML nodes parsed at one nesting level.
pub const MAX_XML_NODES: u32 = 20_000;
/// Most items read from one message, counting every nesting level.
pub const MAX_ITEMS: usize = 500;
/// Deepest nesting level whose items are read; deeper histories are marked
/// `ChatHistoryUnavailable::DepthLimit`.
pub const MAX_DEPTH: usize = 4;
/// Longest text kept in one item field; longer text is cut at a character boundary.
const MAX_FIELD_BYTES: usize = 64 * 1024;
/// Total item text kept for one message; later items are left out and `truncated` is set.
const MAX_TEXT_BYTES: usize = 256 * 1024;
/// Send times outside 2000-01-01..2100-01-01 are not plausible Unix seconds and are dropped.
const SENT_AT_RANGE: std::ops::Range<i64> = 946_684_800..4_102_444_800;

/// A forwarded chat history, the messages a Combine and Forward message carries.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChatHistory {
    /// Title the sender's client gave the history, such as `Chat history of Alice and Bob`. None
    /// when it has none.
    pub title: Option<String>,
    /// The forwarded messages in order. A nested history's messages are inside its item.
    pub items: Vec<ChatHistoryItem>,
    /// True when limits left items out: at most 500 items are read across all levels, at most
    /// 256 KiB of item text, and at most 1 MiB of XML per level and 2 MiB in all.
    pub truncated: bool,
}

/// One forwarded message inside a chat history.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChatHistoryItem {
    /// Item ID within this message: the item's position at each level, counted from 0 and joined
    /// with underscores, so `3_0` is the first item of the history nested as item `3`. The official
    /// client numbers items the same way. It stays the same for the message. Pass it back
    /// unchanged to routes that take an item ID.
    pub id: String,
    /// What the item is, read from `dataType`.
    pub kind: ChatHistoryItemKind,
    /// WeChat's numeric item type, such as 1 text, 2 image, 4 video, 8 file and 17 chat history.
    /// None when the item has none.
    pub data_type: Option<u32>,
    /// Display name of the original sender, as saved in the history. None when there is none.
    pub sender_name: Option<String>,
    /// ID of the original sender, when the history saved one. None otherwise.
    pub sender_id: Option<String>,
    /// When the original message was sent, in Unix seconds (`srcMsgCreateTime`), when the
    /// history saved a plausible time (2000 to 2100).
    pub sent_at_unix: Option<i64>,
    /// The send time as the sender's client wrote it, such as `2026-01-01 12:00`, in that
    /// client's time zone. None when there is none.
    pub sent_at_text: Option<String>,
    /// Item title, such as a file's name or a link's or nested history's title. None when there
    /// is none. Text over 64 KiB is cut.
    pub title: Option<String>,
    /// Item text: a text message's content, or a description for other items. None when there
    /// is none. Text over 64 KiB is cut.
    pub text: Option<String>,
    /// File extension the sender gave, such as `pdf` or `mp4`. None when there is none.
    pub file_extension: Option<String>,
    /// Size in bytes the sender advertised for the item's file. None when there is none, which
    /// does not mean the file is empty.
    pub advertised_byte_length: Option<u64>,
    /// Length of a video item in seconds. None for other items and when there is none.
    pub duration_seconds: Option<u32>,
    /// Address a link item opens, when it is an http or https address. None otherwise.
    pub url: Option<String>,
    /// Items of a nested chat history, in order. None for other items and when the nested
    /// history could not be read; `unavailable` then says why.
    pub items: Option<Vec<ChatHistoryItem>>,
    /// Why a nested history has no `items`. None otherwise.
    pub unavailable: Option<ChatHistoryUnavailable>,
}

/// What a chat-history item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChatHistoryUnavailable {
    /// It is nested more than four levels deep.
    DepthLimit,
    /// Its content is missing or is not a valid history.
    Unreadable,
}

/// A Combine and Forward message as read once from its XML.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ForwardedChatHistory {
    /// 19 for a chat history, 40 for a stub standing in for an oversized one.
    pub subtype: i32,
    /// Outer `<title>`, empty when absent.
    pub title: String,
    /// Outer `<des>` of a stub.
    pub description: Option<String>,
    /// The items, or None when the message carries no readable history.
    pub history: Option<ChatHistory>,
}

fn parse(xml: &str) -> Option<Document<'_>> {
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

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|node| is(*node, name))
}

/// Only direct text, including CDATA. XML entities have already been decoded
/// by roxmltree at this layer; do not unescape this string a second time.
fn text(node: Node<'_, '_>) -> Option<String> {
    let value: String = node
        .children()
        .filter(|node| node.is_text())
        .filter_map(|node| node.text())
        .collect();
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn field(node: Node<'_, '_>, name: &str) -> Option<String> {
    text(child(node, name)?)
}

fn utf8_prefix(value: &str, max_bytes: usize) -> &str {
    let mut end = max_bytes.min(value.len());
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// Reads a subtype-19 message, or a subtype-40 stub whose real type is 19 (or that carries an
/// inline `<recorditem>` without a conflicting `<realinnertype>`), after any group sender
/// prefix has been removed. None for anything else.
pub fn read(content: &str) -> Option<ForwardedChatHistory> {
    read_with(content, false)
}

/// The history with every item's title and text exactly as the XML has them: not cut, and not
/// hidden when they hold message XML. Only for telling two histories apart, never for display.
fn read_exact(content: &str) -> Option<ChatHistory> {
    read_with(content, true)?.history
}

/// Whether two messages carry the same history: the same title and, item by item, the same
/// sender, title, text and nesting, compared exactly. Other item fields are left out, as a sent
/// history's echo may differ in them.
pub fn same_history(a: &str, b: &str) -> bool {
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

fn read_with(content: &str, exact: bool) -> Option<ForwardedChatHistory> {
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
    Some(ForwardedChatHistory {
        subtype,
        description: (subtype == 40).then(|| field(app, "des")).flatten(),
        title,
        history,
    })
}

/// The download fields of one chat-history item, read from its `<dataitem>`. CDN addresses and
/// keys are credential material: `Debug` output leaves them out.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ItemMedia {
    /// `cdndataurl`: CDN file ID of the full copy.
    pub data_url: Option<String>,
    /// `cdndatakey`: AES key of the full copy.
    pub data_key: Option<String>,
    /// `cdnthumburl`: CDN file ID of the thumbnail.
    pub thumb_url: Option<String>,
    /// `cdnthumbkey`: AES key of the thumbnail.
    pub thumb_key: Option<String>,
    /// `thumbfiletype`: the CDN file type the thumbnail was stored with, when the item says.
    pub thumb_file_type: Option<u32>,
    /// `datasize`: advertised size of the full copy in bytes.
    pub data_size: Option<u64>,
    /// `thumbsize`: advertised size of the thumbnail in bytes.
    pub thumb_size: Option<u64>,
    /// `tpdataurl`: WeCom (Enterprise WeChat) HTTPS copy, for an item from a WeCom sender that
    /// has no CDN reference.
    pub tp_data_url: Option<String>,
    /// `tpaeskey`: key of the WeCom copy.
    pub tp_data_key: Option<String>,
    /// `tpthumburl`: WeCom HTTPS thumbnail.
    pub tp_thumb_url: Option<String>,
    /// `tpthumbaeskey`: key of the WeCom thumbnail.
    pub tp_thumb_key: Option<String>,
    /// `tpauthkey`: sent in the `authkey` header of WeCom downloads.
    pub tp_auth_key: Option<String>,
}

/// One listed item and its download fields. None when `id` names no item `read` lists, so an
/// item ID can only reach a `<dataitem>` the history shows.
pub fn item_media(content: &str, id: &str) -> Option<(ChatHistoryItem, ItemMedia)> {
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
            sent_at_unix: field(node, "srcMsgCreateTime")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|v| SENT_AT_RANGE.contains(v)),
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

impl std::fmt::Debug for ItemMedia {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let present = |value: &Option<String>| value.as_ref().map(|_| "[redacted]");
        f.debug_struct("ItemMedia")
            .field("data_url", &present(&self.data_url))
            .field("data_key", &present(&self.data_key))
            .field("thumb_url", &present(&self.thumb_url))
            .field("thumb_key", &present(&self.thumb_key))
            .field("thumb_file_type", &self.thumb_file_type)
            .field("data_size", &self.data_size)
            .field("thumb_size", &self.thumb_size)
            .field("tp_data_url", &present(&self.tp_data_url))
            .field("tp_data_key", &present(&self.tp_data_key))
            .field("tp_thumb_url", &present(&self.tp_thumb_url))
            .field("tp_thumb_key", &present(&self.tp_thumb_key))
            .field("tp_auth_key", &present(&self.tp_auth_key))
            .finish()
    }
}

#[cfg(test)]
#[path = "chat_history_tests.rs"]
mod tests;
