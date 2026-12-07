//! Display-only rendering of appmsg subtype 19 (Combine and Forward).
//! Parse each XML layer once; message text is never searched for metadata.
use roxmltree::{Document, Node, ParsingOptions};
use serde::Serialize;

const MAX_XML_BYTES: usize = 1024 * 1024;
const MAX_PARSED_BYTES: usize = 2 * MAX_XML_BYTES;
const MAX_XML_NODES: u32 = 20_000;
const MAX_ITEMS: usize = 500;
const MAX_DEPTH: usize = 4;
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const TRUNCATED: &str = "\n[Chat History truncated]";
const UNAVAILABLE: &str = "[Chat History unavailable]";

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

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|node| node.has_tag_name(name) && node.tag_name().namespace().is_none())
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

/// Keep the legacy title-only fallback, but never return unbounded XML.
fn fallback_title(title: &str) -> String {
    if title.is_empty() {
        return "[Chat History unavailable]".into();
    }
    if title.len() <= MAX_OUTPUT_BYTES {
        return title.to_owned();
    }
    format!(
        "{}{TRUNCATED}",
        utf8_prefix(title, MAX_OUTPUT_BYTES - TRUNCATED.len())
    )
}

#[derive(Default)]
struct Renderer {
    output: String,
    items: usize,
    parsed_bytes: usize,
    truncated: bool,
}

impl Renderer {
    fn line(&mut self, depth: usize, value: &str) {
        if self.truncated {
            return;
        }
        let line = format!(
            "{}{}{value}",
            if self.output.is_empty() { "" } else { "\n" },
            "  ".repeat(depth)
        );
        let available = (MAX_OUTPUT_BYTES - TRUNCATED.len()).saturating_sub(self.output.len());
        if line.len() > available {
            self.output.push_str(utf8_prefix(&line, available));
            self.truncate();
        } else {
            self.output.push_str(&line);
        }
    }

    fn truncate(&mut self) {
        if !self.truncated {
            self.output.push_str(TRUNCATED);
            self.truncated = true;
        }
    }

    /// recorditem and recordxml can contain escaped/CDATA XML or an actual
    /// recordinfo element. Both forms occur without changing message semantics.
    fn embedded_record(&mut self, container: Node<'_, '_>, depth: usize) -> bool {
        if let Some(record) = child(container, "recordinfo") {
            return self.record(record, depth);
        }
        let Some(xml) = text(container) else {
            return false;
        };
        if xml.len() > MAX_XML_BYTES || self.parsed_bytes + xml.len() > MAX_PARSED_BYTES {
            self.truncate();
            return true;
        }
        self.parsed_bytes += xml.len();
        let Some(document) = parse(&xml) else {
            return false;
        };
        self.record(document.root_element(), depth)
    }

    fn record(&mut self, record: Node<'_, '_>, depth: usize) -> bool {
        if !record.has_tag_name("recordinfo") || record.tag_name().namespace().is_some() {
            return false;
        }
        let Some(list) = child(record, "datalist") else {
            return false;
        };
        for item in list
            .children()
            .filter(|node| node.has_tag_name("dataitem") && node.tag_name().namespace().is_none())
        {
            if self.truncated {
                break;
            }
            if self.items == MAX_ITEMS {
                self.truncate();
                break;
            }
            self.items += 1;
            let sender = field(item, "sourcename")
                .or_else(|| field(item, "displayname"))
                .or_else(|| {
                    child(item, "dataitemsource").and_then(|source| {
                        field(source, "sourcename").or_else(|| field(source, "displayname"))
                    })
                })
                .unwrap_or_default();
            let body = field(item, "datatitle")
                .or_else(|| field(item, "datadesc"))
                .unwrap_or_else(|| "[media]".into());
            let nested = child(item, "recordxml");
            let body = if nested.is_some() || item.attribute("datatype") == Some("17") {
                format!("[Chat History] {body}")
            } else {
                body
            };
            self.line(
                depth,
                &if sender.is_empty() {
                    body
                } else {
                    format!("{sender}: {body}")
                },
            );
            if self.truncated {
                break;
            }
            if let Some(nested) = nested {
                if depth == MAX_DEPTH {
                    self.line(depth + 1, "[Nested chat history omitted: depth limit]");
                } else if !self.embedded_record(nested, depth + 1) {
                    self.line(depth + 1, "[Nested chat history unavailable]");
                }
            } else if item.attribute("datatype") == Some("17") {
                self.line(depth + 1, "[Nested chat history unavailable]");
            }
        }
        true
    }
}

/// None means this is not a well-formed outer subtype-19 message. Other appmsg
/// types retain their existing formatting. Missing/invalid records use a title
/// fallback, not raw XML; missing nested records are labeled explicitly.
pub fn render(content: &str) -> Option<String> {
    let document = parse(content)?;
    let root = document.root_element();
    if !root.has_tag_name("msg") || root.tag_name().namespace().is_some() {
        return None;
    }
    let app = child(root, "appmsg")?;
    if field(app, "type")?.parse::<i32>().ok()? != 19 {
        return None;
    }
    let title = field(app, "title").unwrap_or_default();
    let Some(record) = child(app, "recorditem") else {
        return Some(fallback_title(&title));
    };
    let mut renderer = Renderer {
        parsed_bytes: content.len(),
        ..Default::default()
    };
    renderer.line(
        0,
        &if title.is_empty() {
            "[Chat History]".into()
        } else {
            format!("[Chat History] {title}")
        },
    );
    let valid = renderer.embedded_record(record, 0);
    if !renderer.truncated && (!valid || renderer.items == 0) {
        return Some(fallback_title(&title));
    }
    Some(renderer.output)
}

fn unavailable_stub_body(title: &str, description: Option<&str>) -> String {
    let title = title.trim();
    let description = description
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != title);
    if title.is_empty() && description.is_none() {
        return UNAVAILABLE.into();
    }
    let mut prefix = if title.is_empty() {
        "[Chat History]".to_owned()
    } else {
        format!("[Chat History] {title}")
    };
    if let Some(des) = description {
        prefix.push('\n');
        prefix.push_str(des);
    }
    let trailer = format!("\n{UNAVAILABLE}");
    let budget = MAX_OUTPUT_BYTES.saturating_sub(trailer.len());
    if prefix.len() > budget {
        prefix = utf8_prefix(&prefix, budget).to_owned();
    }
    format!("{prefix}{trailer}")
}

/// Render an unexpanded subtype-40 ("BigXml") forwarded chat-history stub.
///
/// Only handles subtype-40 messages whose `<realinnertype>` is `19` (or that
/// carry an inline `<recorditem>` without a conflicting `<realinnertype>`).
/// When an inline `<recorditem>` is present and valid, its entries are rendered
/// identically to subtype 19; otherwise an explicit unavailable marker is
/// returned so callers can distinguish an unexpanded card from empty content.
pub fn render_big_xml(content: &str) -> Option<String> {
    let document = parse(content)?;
    let root = document.root_element();
    if !root.has_tag_name("msg") || root.tag_name().namespace().is_some() {
        return None;
    }
    let app = child(root, "appmsg")?;
    if field(app, "type")?.parse::<i32>().ok()? != 40 {
        return None;
    }
    let real_inner_type = field(app, "realinnertype").and_then(|v| v.parse::<i32>().ok());
    let record = child(app, "recorditem");
    match real_inner_type {
        Some(19) => {}
        None if record.is_some() => {}
        _ => return None,
    }
    let title = field(app, "title").unwrap_or_default();
    let description = field(app, "des");
    if let Some(record) = record {
        let mut renderer = Renderer {
            parsed_bytes: content.len(),
            ..Default::default()
        };
        renderer.line(
            0,
            &if title.is_empty() {
                "[Chat History]".into()
            } else {
                format!("[Chat History] {title}")
            },
        );
        let valid = renderer.embedded_record(record, 0);
        if renderer.truncated || (valid && renderer.items > 0) {
            return Some(renderer.output);
        }
    }
    Some(unavailable_stub_body(&title, description.as_deref()))
}

/// Maximum expanded payload supported by the direct attachment protocol.
pub const MAX_FORWARDED_XML_BYTES: usize = MAX_XML_BYTES;

/// Structured item decoded from `<recordinfo><datalist><dataitem>` for rich UI rendering.
/// One structured item decoded from a forwarded chat-history bundle (`49/19`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardedItem {
    /// Dot-separated item path inside the forwarded tree (for example `"0"` or `"0.1"`).
    pub path: String,
    /// Nesting depth (`0` for top-level items).
    pub depth: u8,
    /// Protocol `<dataitem datatype="...">` code.
    pub data_type: u32,
    /// Display name of the original sender.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    /// Original sender username or identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_id: Option<String>,
    /// Optional sender avatar URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_avatar_url: Option<String>,
    /// Formatted timestamp string from the record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp_text: Option<String>,
    /// Unix timestamp in seconds, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp_epoch: Option<u64>,
    /// Item title or filename.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Text body or description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    /// File extension (for file items).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_ext: Option<String>,
    /// Declared payload size in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size: Option<u64>,
    /// Validated HTTP/HTTPS link URL, if applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_url: Option<String>,
    /// Whether this item carries downloadable full-media metadata.
    pub has_media: bool,
    /// Whether this item carries downloadable thumbnail metadata.
    pub has_thumb: bool,
    /// Child items for nested forwarded-record bundles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested_items: Vec<ForwardedItem>,
}

/// Rust-internal media locator for one `<dataitem>` inside an authenticated forwarded message.
#[derive(Clone, Debug)]
pub struct ForwardedMediaLocator {
    /// Protocol `<dataitem datatype="...">` code.
    pub data_type: u32,
    /// CDN file identifier.
    pub file_id: Option<String>,
    /// Hex-encoded AES-128 key for CDN decryption.
    pub aes_key: Option<String>,
    /// TP media URL, if supplied.
    pub tp_url: Option<String>,
    /// TP media authorization key, if supplied.
    pub tp_auth_key: Option<String>,
    /// Expected plaintext byte size, if declared.
    pub expected_bytes: Option<u64>,
    /// File extension hint.
    pub file_ext: Option<String>,
    /// Display title or filename.
    pub title: Option<String>,
    /// Whether this locator refers to the thumbnail rather than the primary payload.
    pub is_thumb: bool,
}

/// Metadata from a recognized forwarding record. No nested attachment locator
/// or link is emitted for display.
pub struct ForwardedPreview {
    /// Title of the forwarded bundle.
    pub title: Option<String>,
    /// Sender-supplied summary, kept distinct from decoded record entries.
    pub summary: Option<String>,
    /// Entries rendered as plain text in original order.
    pub transcript: Option<String>,
    /// Structured items with sender, timestamp, and media availability flags.
    pub items: Vec<ForwardedItem>,
    /// Whether entries were clipped to the portable renderer's resource limits.
    pub truncated: bool,
    /// Present only on an unambiguous subtype-40 stub with subtype-19 content.
    pub download: Option<ForwardedStub>,
}

/// Locator fields only; the authenticated message supplies peer and server ID.
pub struct ForwardedStub {
    /// App ID, empty when omitted by the stub.
    pub app_id: String,
    /// SDK version, zero when omitted by the stub.
    pub sdk_version: u32,
    /// Attachment ID, empty when omitted by the stub.
    pub media_id: String,
    /// Nonzero length hint when the stub provides it.
    pub total_length: u32,
}

fn strict_child<'a, 'i>(parent: Node<'a, 'i>, name: &str) -> Option<Option<Node<'a, 'i>>> {
    let mut matches = parent
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let Some(first) = matches.next() else {
        return Some(None);
    };
    (first.tag_name().namespace().is_none() && matches.next().is_none()).then_some(Some(first))
}

fn strict_field(parent: Node<'_, '_>, name: &str) -> Option<Option<String>> {
    let Some(node) = strict_child(parent, name)? else {
        return Some(None);
    };
    if node.children().any(|n| n.is_element()) {
        return None;
    }
    Some(text(node))
}

fn strict_stub(app: Node<'_, '_>) -> Option<ForwardedStub> {
    let safe = |value: &str, max| value.len() <= max && !value.chars().any(char::is_control);
    let app_id = app.attribute("appid").unwrap_or_default();
    if !safe(app_id, 512) || strict_field(app, "realinnertype")?? != "19" {
        return None;
    }
    let sdk_version = match app.attribute("sdkver") {
        Some(value) => value.trim().parse::<u32>().ok()?,
        None => 0,
    };
    let attach = strict_child(app, "appattach")?;
    let (media_id, total_length) = match attach {
        Some(node) => {
            let media_id = strict_field(node, "attachid")?.unwrap_or_default();
            if !safe(&media_id, 2048) {
                return None;
            }
            let len = match strict_field(node, "totallen")? {
                Some(value) => value.parse::<u32>().ok()?,
                None => 0,
            };
            if len as usize > MAX_XML_BYTES {
                return None;
            }
            (media_id, len)
        }
        None => (String::new(), 0),
    };
    Some(ForwardedStub {
        app_id: app_id.into(),
        sdk_version,
        media_id,
        total_length,
    })
}

fn bounded_metadata(app: Node<'_, '_>, name: &str) -> Option<String> {
    let value = strict_field(app, name)??;
    Some(utf8_prefix(&value, 4096).to_owned())
}

fn inspect(content: &str, direct_only: bool) -> Option<ForwardedPreview> {
    let document = parse(content)?;
    if document
        .descendants()
        .any(|n| n.ancestors().take(34).count() > 32)
    {
        return None;
    }
    let root = document.root_element();
    if root.tag_name().namespace().is_some() {
        return None;
    }
    let app = match root.tag_name().name() {
        "msg" => strict_child(root, "appmsg")??,
        "appmsg" => root,
        _ => return None,
    };
    let subtype = strict_field(app, "type")??.parse::<u32>().ok()?;
    let record = strict_child(app, "recorditem")?;
    let mut download = None;
    match subtype {
        19 => {}
        40 if !direct_only => match strict_field(app, "realinnertype")?.as_deref() {
            Some("19") => download = strict_stub(app),
            None if record.is_some() => {}
            _ => return None,
        },
        _ => return None,
    }
    let mut renderer = Renderer {
        parsed_bytes: content.len(),
        ..Default::default()
    };
    let valid = record.is_some_and(|node| renderer.embedded_record(node, 0));
    let mut items = Vec::new();
    if let Some(node) = record {
        let mut collector = ItemCollector {
            total_items: 0,
            parsed_bytes: content.len(),
        };
        collector.collect_embedded(node, 0, "", &mut items);
    }
    let has_entries = renderer.truncated || (valid && renderer.items > 0);
    let transcript = has_entries
        .then(|| {
            let bytes = renderer
                .output
                .strip_suffix(TRUNCATED)
                .unwrap_or(&renderer.output);
            bytes.trim_end().to_owned()
        })
        .filter(|value| !value.is_empty());
    let download = if transcript.is_none() && !renderer.truncated {
        download
    } else {
        None
    };
    Some(ForwardedPreview {
        title: bounded_metadata(app, "title"),
        summary: bounded_metadata(app, "des"),
        transcript,
        items,
        truncated: renderer.truncated,
        download,
    })
}

struct ItemCollector {
    total_items: usize,
    parsed_bytes: usize,
}

fn safe_https_url(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let trimmed = raw.trim();
    if trimmed.len() <= 2048
        && !trimmed.chars().any(char::is_control)
        && (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn clean_sender_id(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()
        && trimmed.len() <= 256
        && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then(|| trimmed.to_owned())
}

fn parse_u64_field(node: Node<'_, '_>, name: &str) -> Option<u64> {
    field(node, name)?.parse::<u64>().ok().filter(|&v| v > 0)
}

impl ItemCollector {
    fn collect_embedded(
        &mut self,
        container: Node<'_, '_>,
        depth: usize,
        prefix: &str,
        out: &mut Vec<ForwardedItem>,
    ) {
        if let Some(record) = child(container, "recordinfo") {
            self.collect_record(record, depth, prefix, out);
            return;
        }
        let Some(xml) = text(container) else {
            return;
        };
        if xml.len() > MAX_XML_BYTES || self.parsed_bytes + xml.len() > MAX_PARSED_BYTES {
            return;
        }
        self.parsed_bytes += xml.len();
        if let Some(doc) = parse(&xml) {
            self.collect_record(doc.root_element(), depth, prefix, out);
        }
    }

    fn collect_record(
        &mut self,
        record: Node<'_, '_>,
        depth: usize,
        prefix: &str,
        out: &mut Vec<ForwardedItem>,
    ) {
        if !record.has_tag_name("recordinfo") || record.tag_name().namespace().is_some() {
            return;
        }
        let Some(list) = child(record, "datalist") else {
            return;
        };
        for (idx, item) in list
            .children()
            .filter(|n| n.has_tag_name("dataitem") && n.tag_name().namespace().is_none())
            .enumerate()
        {
            if self.total_items >= MAX_ITEMS {
                break;
            }
            self.total_items += 1;
            let path = if prefix.is_empty() {
                idx.to_string()
            } else {
                format!("{prefix}.{idx}")
            };
            let data_type = item
                .attribute("datatype")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(1);
            let source_node = child(item, "dataitemsource");
            let sender_name = field(item, "sourcename")
                .or_else(|| field(item, "displayname"))
                .or_else(|| {
                    source_node
                        .and_then(|s| field(s, "sourcename").or_else(|| field(s, "displayname")))
                });
            let sender_id = clean_sender_id(source_node.and_then(|s| {
                field(s, "realchatname")
                    .or_else(|| field(s, "fromusr"))
                    .or_else(|| field(s, "username"))
            }));
            let sender_avatar_url = safe_https_url(
                field(item, "sourceheadurl")
                    .or_else(|| source_node.and_then(|s| field(s, "sourceheadurl")))
                    .filter(|u| u.starts_with("https://")),
            );
            let timestamp_text = field(item, "sourcetime");
            let timestamp_epoch = parse_u64_field(item, "srcMsgCreateTime")
                .or_else(|| source_node.and_then(|s| parse_u64_field(s, "createTime")))
                .map(|v| if v > 10_000_000_000 { v / 1000 } else { v });
            let title = field(item, "datatitle").map(|v| utf8_prefix(&v, 4096).to_owned());
            let desc = field(item, "datadesc").map(|v| utf8_prefix(&v, 8192).to_owned());
            let file_ext = field(item, "datafmt");
            let file_size = parse_u64_field(item, "datasize");
            let link_url = safe_https_url(
                child(item, "weburlitem")
                    .and_then(|w| field(w, "link"))
                    .or_else(|| field(item, "streamweburl")),
            );
            let has_media = (field(item, "cdndataurl").is_some()
                && field(item, "cdndatakey").is_some())
                || (field(item, "tpdataurl").is_some() && field(item, "tpaeskey").is_some());
            let has_thumb = (field(item, "cdnthumburl").is_some()
                && (field(item, "cdnthumbkey").is_some() || field(item, "cdndatakey").is_some()))
                || (field(item, "tpthumburl").is_some()
                    && (field(item, "tpthumbaeskey").is_some()
                        || field(item, "tpaeskey").is_some()));

            let mut nested_items = Vec::new();
            if depth < MAX_DEPTH {
                if let Some(nested) = child(item, "recordxml") {
                    self.collect_embedded(nested, depth + 1, &path, &mut nested_items);
                }
            }
            out.push(ForwardedItem {
                path,
                depth: depth as u8,
                data_type,
                sender_name,
                sender_id,
                sender_avatar_url,
                timestamp_text,
                timestamp_epoch,
                title,
                desc,
                file_ext,
                file_size,
                link_url,
                has_media,
                has_thumb,
                nested_items,
            });
        }
    }
}

/// Extract a media locator for the item at `item_path` (e.g. `"0"` or `"2.1"`).
pub fn media_locator(
    content: &str,
    item_path: &str,
    thumbnail: bool,
) -> Option<ForwardedMediaLocator> {
    let indices: Vec<usize> = item_path
        .split('.')
        .map(|part| part.parse::<usize>().ok())
        .collect::<Option<Vec<_>>>()?;
    if indices.is_empty() || indices.len() > MAX_DEPTH + 1 {
        return None;
    }
    let mut trimmed = content.trim_start_matches('\u{feff}').trim_start();
    if let Some(rest) = trimmed
        .strip_prefix("<?xml")
        .filter(|v| v.starts_with(char::is_whitespace))
    {
        trimmed = rest.get(rest.find("?>")? + 2..)?.trim_start();
    }
    while let Some(rest) = trimmed.strip_prefix("<!--") {
        trimmed = rest.get(rest.find("-->")? + 3..)?.trim_start();
    }
    let doc = parse(trimmed)?;
    let root = doc.root_element();
    if root.tag_name().name() == "recordinfo" {
        return find_locator_in_record(root, &indices, thumbnail, trimmed.len());
    }
    let app = match root.tag_name().name() {
        "msg" => strict_child(root, "appmsg")??,
        "appmsg" => root,
        _ => return None,
    };
    let record = strict_child(app, "recorditem")??;
    find_locator_in_container(record, &indices, thumbnail, trimmed.len())
}

/// Extract both thumbnail and full media locators (deduplicated) for `item_path`.
pub fn media_locators(content: &str, item_path: &str) -> Vec<ForwardedMediaLocator> {
    let mut out = Vec::new();
    if let Some(thumb) = media_locator(content, item_path, true) {
        out.push(thumb);
    }
    if let Some(full) = media_locator(content, item_path, false) {
        out.push(full);
    }
    out
}

fn find_locator_in_container(
    container: Node<'_, '_>,
    indices: &[usize],
    thumbnail: bool,
    parsed_bytes: usize,
) -> Option<ForwardedMediaLocator> {
    if let Some(record) = child(container, "recordinfo") {
        return find_locator_in_record(record, indices, thumbnail, parsed_bytes);
    }
    let xml = text(container)?;
    if xml.len() > MAX_XML_BYTES || parsed_bytes + xml.len() > MAX_PARSED_BYTES {
        return None;
    }
    let doc = parse(&xml)?;
    find_locator_in_record(
        doc.root_element(),
        indices,
        thumbnail,
        parsed_bytes + xml.len(),
    )
}

fn find_locator_in_record(
    record: Node<'_, '_>,
    indices: &[usize],
    thumbnail: bool,
    parsed_bytes: usize,
) -> Option<ForwardedMediaLocator> {
    if !record.has_tag_name("recordinfo") || record.tag_name().namespace().is_some() {
        return None;
    }
    let list = child(record, "datalist")?;
    let target_idx = *indices.first()?;
    let item = list
        .children()
        .filter(|n| n.has_tag_name("dataitem") && n.tag_name().namespace().is_none())
        .nth(target_idx)?;
    if indices.len() > 1 {
        let nested = child(item, "recordxml")?;
        return find_locator_in_container(nested, &indices[1..], thumbnail, parsed_bytes);
    }
    let data_type = item
        .attribute("datatype")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(1);
    let (file_id, aes_key, tp_url, tp_auth_key, expected_bytes) = if thumbnail {
        (
            field(item, "cdnthumburl"),
            field(item, "cdnthumbkey").or_else(|| field(item, "cdndatakey")),
            field(item, "tpthumburl"),
            field(item, "tpauthkey"),
            parse_u64_field(item, "thumbsize"),
        )
    } else {
        (
            field(item, "cdndataurl"),
            field(item, "cdndatakey"),
            field(item, "tpdataurl"),
            field(item, "tpauthkey"),
            parse_u64_field(item, "datasize"),
        )
    };
    let aes_key = aes_key.or_else(|| {
        if thumbnail {
            field(item, "tpthumbaeskey").or_else(|| field(item, "tpaeskey"))
        } else {
            field(item, "tpaeskey")
        }
    });
    if file_id.is_none() && tp_url.is_none() {
        return None;
    }
    Some(ForwardedMediaLocator {
        data_type,
        file_id,
        aes_key,
        tp_url,
        tp_auth_key,
        expected_bytes,
        file_ext: field(item, "datafmt"),
        title: field(item, "datatitle"),
        is_thumb: thumbnail,
    })
}

/// Inspect a full received message after the caller strips its verified group
/// envelope, if any. Unknown and conflicting message types are not recognized.
pub fn preview(content: &str) -> Option<ForwardedPreview> {
    inspect(content, false)
}

/// Decode the completed subtype-19 payload of a direct attachment fetch.
/// The native operation may return an app fragment followed by sender metadata.
pub fn expanded(raw: &[u8]) -> Option<ForwardedPreview> {
    if raw.is_empty() || raw.len() > MAX_XML_BYTES {
        return None;
    }
    let text = std::str::from_utf8(raw).ok()?;
    let mut content = text.trim_start_matches('\u{feff}').trim_start();
    if let Some(rest) = content
        .strip_prefix("<?xml")
        .filter(|v| v.starts_with(char::is_whitespace))
    {
        content = rest.get(rest.find("?>")? + 2..)?.trim_start();
    }
    while let Some(rest) = content.strip_prefix("<!--") {
        content = rest.get(rest.find("-->")? + 3..)?.trim_start();
    }
    let full_message = content
        .strip_prefix("<msg")
        .is_some_and(|rest| rest.starts_with('>') || rest.starts_with(char::is_whitespace));
    let standalone = content
        .strip_prefix("<appmsg")
        .is_some_and(|rest| rest.starts_with('>') || rest.starts_with(char::is_whitespace));
    let preview = if full_message {
        inspect(content, true)?
    } else if standalone {
        // Use the real envelope even when the bytes contain trailing sibling metadata.
        inspect(&format!("<msg>{content}</msg>"), true)?
    } else {
        return None;
    };
    preview.transcript.as_ref()?;
    Some(preview)
}

#[cfg(test)]
#[path = "forwarded_tests.rs"]
mod tests;
