//! Metadata for WeChat notes with an independently uploaded HTML document.
//! An inline description or a chat attachment is not a note body.
use super::*;
use std::fmt::Write as _;
use zeroize::Zeroize;

const DOCUMENT_ROLE: &str = "WeNoteHtmlFile";
const MAX_NOTE_TEXT: usize = 64 * 1024;
const MAX_STRUCTURED_NOTE_TEXT: usize = 8192;
const MAX_DOCUMENT: usize = 512 * 1024;
const MAX_MIXED_OBJECTS: usize = 16;
const MAX_MEDIA: usize = 25 * 1024 * 1024;
const MAX_THUMBNAIL: usize = 2 * 1024 * 1024;
const MAX_PDF: usize = 24 * 1024 * 1024;

/// Check the exact display name of a reviewed PDF attachment. Never take a
/// basename from an untrusted path or silently normalize what was approved.
pub fn valid_favorite_pdf_name(value: &str) -> bool {
    value.len() <= 240
        && value == value.trim()
        && super::mutation::safe_xml_text(value)
        && value
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.trim().is_empty() && ext.eq_ignore_ascii_case("pdf"))
        && !value.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '/' | '\\' | ':' | '\u{061c}' | '\u{200e}' | '\u{200f}'
                        | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{206f}'
                )
        })
}

// The same bounded wire admission is used before storage and after its ACK.
// This is an envelope check, not a PDF safety claim or a renderer.
pub(crate) fn favorite_pdf_bytes(bytes: &[u8]) -> bool {
    favorite_pdf_size(bytes.len())
        && bytes.starts_with(b"%PDF-")
        && matches!(
            &bytes[5..9],
            [b'1', b'.', b'0'..=b'7', b'\r' | b'\n'] | [b'2', b'.', b'0', b'\r' | b'\n']
        )
        && bytes
            .iter()
            .rposition(|b| !b.is_ascii_whitespace())
            .is_some_and(|end| bytes[..=end].ends_with(b"%%EOF"))
}

pub(super) fn favorite_pdf_size(size: usize) -> bool {
    (256..=MAX_PDF).contains(&size)
}

pub(super) fn opaque_locator(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && !value.contains("://")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+=/%@".contains(&b))
}

fn validate_note_identity(
    client: &str,
    source: &str,
    body: &str,
    summary: Option<&str>,
    created: u32,
) -> Result<()> {
    ensure!(
        created > 0
            && !client.is_empty()
            && client.len() <= 32
            && client.bytes().all(|b| b.is_ascii_digit())
            && client.ends_with(&created.to_string())
            && [source, body].into_iter().all(is_hex_id)
            && source != body
            && summary.is_none_or(|id| is_hex_id(id) && id != source && id != body),
        "Invalid favorite note identity"
    );
    Ok(())
}

pub(super) fn validate_note_owner(own: &str) -> Result<()> {
    ensure!(
        !own.is_empty() && own.len() <= 256 && super::mutation::safe_xml_text(own),
        "Invalid favorite note owner"
    );
    Ok(())
}

pub(super) fn is_hex_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn digest(md5: [u8; 16]) -> String {
    hex::encode(md5)
}

pub(super) fn head256(bytes: &[u8]) -> [u8; 16] {
    let mut prefix = zeroize::Zeroizing::new([0u8; 256]);
    let count = bytes.len().min(prefix.len());
    prefix[..count].copy_from_slice(&bytes[..count]);
    crate::crypto::md5_array(prefix.as_slice())
}

/// The UTF-8 HTML attachment and text summary for a text-only note. Neither is
/// sent by constructing this object.
pub struct TextNoteDocument {
    html: Vec<u8>,
    summary: String,
}

impl TextNoteDocument {
    /// Encode text-only blocks as ordered HTML paragraphs. User text is never
    /// treated as HTML or a URL.
    pub fn new(title: &str, blocks: &[String]) -> Result<Self> {
        ensure!(
            title.len() <= 256 && blocks.len() <= 64 && super::mutation::safe_xml_text(title),
            "Invalid favorite note title or block count"
        );
        let mut bytes = title.len();
        let mut summary = title.to_owned();
        let mut html = String::from("<html><head><meta charset=\"utf-8\"></head><body>");
        if !title.trim().is_empty() {
            append_paragraph(&mut html, title);
        }
        for text in blocks {
            bytes = bytes
                .checked_add(text.len())
                .ok_or_else(|| anyhow::anyhow!("Favorite note too large"))?;
            ensure!(
                bytes <= MAX_NOTE_TEXT && super::mutation::safe_xml_text(text),
                "Invalid favorite note text"
            );
            if !summary.is_empty() {
                summary.push('\n');
            }
            summary.push_str(text);
            append_paragraph(&mut html, text);
        }
        ensure!(!summary.trim().is_empty(), "Empty favorite note");
        // Keep an ordinary description for the list; it is not a body fallback.
        let limit = summary
            .char_indices()
            .map(|(at, _)| at)
            .take_while(|at| *at <= 1024)
            .last()
            .unwrap_or(0);
        if summary.len() > 1024 {
            summary.truncate(limit);
        }
        html.push_str("</body></html>");
        ensure!(
            html.len() <= MAX_DOCUMENT,
            "Favorite note HTML exceeds limit"
        );
        Ok(Self {
            html: html.into_bytes(),
            summary,
        })
    }

    /// HTML bytes to upload as the note document, not as a chat attachment.
    pub fn html(&self) -> &[u8] {
        &self.html
    }
}
impl Drop for TextNoteDocument {
    fn drop(&mut self) {
        self.html.zeroize();
        self.summary.zeroize();
    }
}

fn append_paragraph(html: &mut String, text: &str) {
    html.push_str("<p>");
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            html.push_str("<br/>");
        }
        html.push_str(&super::mutation::escape(line));
    }
    html.push_str("</p>");
}

fn valid_note_link_label(text: &str) -> bool {
    (1..=256).contains(&text.len())
        && !text.trim().is_empty()
        && super::mutation::safe_xml_text(text)
        && !text.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{061c}'
                        | '\u{200b}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{2028}'..='\u{202e}'
                        | '\u{2066}'..='\u{206f}'
                        | '\u{feff}'
                )
        })
}

fn append_note_link(html: &mut String, text: &str, address: &str) {
    let href = zeroize::Zeroizing::new(
        super::mutation::escape(address)
            .replace('"', "&quot;")
            .replace('\'', "&#39;"),
    );
    html.push_str("<p><a href=\"");
    html.push_str(href.as_str());
    html.push_str("\">");
    html.push_str(&super::mutation::escape(text));
    html.push_str("</a></p>");
}

/// The unchanged native location descriptor from a selected type-6 favorite.
/// This is not a map URL, device location or coordinate-system conversion.
#[derive(Clone)]
pub struct FavoriteNoteLocation {
    coordinates: [zeroize::Zeroizing<String>; 3],
    labels: [Option<zeroize::Zeroizing<String>>; 3],
    title: Option<zeroize::Zeroizing<String>>,
}

const LOCATION_NUMBERS: [&str; 3] = ["lng", "lat", "scale"];
const LOCATION_LABELS: [&str; 3] = ["label", "poiname", "poiid"];
const LOCATION_LABEL_LIMITS: [usize; 3] = [4096, 4096, 1024];

impl FavoriteNoteLocation {
    /// Copy an exact standalone location declaration. The caller must have
    /// read this selected item with a guard for the same signed-in account.
    pub fn from_favorite_detail(detail: &Detail) -> Result<Self> {
        let invalid = || anyhow::anyhow!("Unsupported favorite location descriptor");
        ensure!(
            detail.id != 0 && !detail.deleted && (1..=MAX_DOCUMENT).contains(&detail.content.len()),
            "Invalid favorite location detail"
        );
        let doc = parse_readback(&detail.content, 1024).ok_or_else(invalid)?;
        let root = doc.root_element();
        ensure!(
            location_tag(root, "favitem")
                && root.attribute("type") == Some("6")
                && root.attributes().all(|attr| attr.namespace().is_none()),
            "Favorite is not a standalone location"
        );
        let record = unique_child(root, "locitem").ok_or_else(invalid)?;
        ensure!(
            root.descendants().all(|node| {
                (!node.has_tag_name("locitem") || node == record) && !node.has_tag_name("dataitem")
            }),
            "Ambiguous favorite location record"
        );
        Self::from_record(root, record).ok_or_else(invalid)
    }

    fn from_record(
        scope: roxmltree::Node<'_, '_>,
        record: roxmltree::Node<'_, '_>,
    ) -> Option<Self> {
        if !location_tag(record, "locitem")
            || record.attributes().len() != 0
            || !record.children().all(|node| {
                if node.is_element() {
                    let name = node.tag_name().name();
                    node.tag_name().namespace().is_none()
                        && (LOCATION_NUMBERS.contains(&name) || LOCATION_LABELS.contains(&name))
                } else {
                    location_whitespace(node)
                }
            })
        {
            return None;
        }
        let [lng, lat, scale] =
            LOCATION_NUMBERS.map(|name| location_scalar(unique_child(record, name)?, 32));
        let coordinates = [lng?, lat?, scale?];
        for (raw, bound) in coordinates.iter().zip([180.0, 90.0, f64::MAX]) {
            let value = raw.parse::<f64>().ok()?;
            if !(-bound..=bound).contains(&value) {
                return None;
            }
        }
        let [label, poi_name, poi_id] = std::array::from_fn::<_, 3, _>(|index| {
            optional_location_scalar(record, LOCATION_LABELS[index], LOCATION_LABEL_LIMITS[index])
        });
        Some(Self {
            coordinates: coordinates.map(|value| zeroize::Zeroizing::new(value.to_owned())),
            labels: [label?, poi_name?, poi_id?]
                .map(|value| value.map(|value| zeroize::Zeroizing::new(value.to_owned()))),
            title: optional_location_scalar(scope, "datatitle", 256)?
                .map(|value| zeroize::Zeroizing::new(value.to_owned())),
        })
    }

    pub(super) fn append_xml(
        &self,
        output: &mut String,
        html_id: &str,
        data_id: &str,
    ) -> Result<()> {
        write!(
            output,
            "<dataitem datatype=\"6\" dataid=\"{data_id}\" htmlid=\"{html_id}\">"
        )?;
        if let Some(title) = &self.title {
            append_location_field(output, "datatitle", title)?;
        }
        output.push_str("<locitem>");
        for (name, value) in LOCATION_NUMBERS.into_iter().zip(&self.coordinates) {
            append_location_field(output, name, value)?;
        }
        for (name, value) in LOCATION_LABELS.into_iter().zip(&self.labels) {
            if let Some(value) = value {
                append_location_field(output, name, value)?;
            }
        }
        output.push_str("</locitem></dataitem>");
        Ok(())
    }

    pub(super) fn from_note_row(
        row: roxmltree::Node<'_, '_>,
        html_id: &str,
        data_id: &str,
    ) -> Option<Self> {
        if !location_tag(row, "dataitem")
            || row.attributes().len() != 3
            || row.attribute("datatype") != Some("6")
            || row.attribute("htmlid") != Some(html_id)
            || row.attribute("dataid") != Some(data_id)
            || !row.children().all(|node| {
                location_tag(node, "datatitle")
                    || location_tag(node, "locitem")
                    || location_whitespace(node)
            })
        {
            return None;
        }
        Self::from_record(row, unique_child(row, "locitem")?)
    }

    fn matches_row(
        &self,
        row: roxmltree::Node<'_, '_>,
        html_id: &str,
        data_id: &str,
    ) -> Option<()> {
        let actual = Self::from_note_row(row, html_id, data_id)?;
        (self
            .coordinates
            .iter()
            .zip(&actual.coordinates)
            .all(|(a, b)| a.as_str() == b.as_str())
            && self
                .labels
                .iter()
                .zip(&actual.labels)
                .all(|(a, b)| location_optional_text(a) == location_optional_text(b))
            && location_optional_text(&self.title) == location_optional_text(&actual.title))
        .then_some(())
    }
}

fn location_optional_text(value: &Option<zeroize::Zeroizing<String>>) -> Option<&str> {
    value.as_deref().map(String::as_str)
}

fn append_location_field(output: &mut String, name: &str, value: &str) -> Result<()> {
    // Literal CR in an XML text node would be normalized to LF.
    let escaped = zeroize::Zeroizing::new(super::mutation::escape(value).replace('\r', "&#13;"));
    write!(output, "<{name}>{}</{name}>", escaped.as_str())?;
    Ok(())
}

fn location_tag(node: roxmltree::Node<'_, '_>, name: &str) -> bool {
    node.has_tag_name(name) && node.tag_name().namespace().is_none()
}

pub(super) fn note_location_scope(
    root: roxmltree::Node<'_, '_>,
    datalist: roxmltree::Node<'_, '_>,
    count: usize,
) -> bool {
    root.descendants()
        .filter(|node| node.has_tag_name("locitem"))
        .count()
        == count
        && (count == 0
            || (location_tag(root, "favitem")
                && location_tag(datalist, "datalist")
                && root.attributes().all(|attr| attr.namespace().is_none())
                && datalist.attributes().all(|attr| attr.namespace().is_none())
                && root.descendants().all(|node| {
                    !node.has_tag_name("dataitem")
                        || (location_tag(node, "dataitem") && node.parent() == Some(datalist))
                })))
}

fn location_whitespace(node: roxmltree::Node<'_, '_>) -> bool {
    node.is_text()
        && node.text().is_some_and(|text| {
            text.bytes()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        })
}

fn location_scalar<'a>(node: roxmltree::Node<'a, '_>, max: usize) -> Option<&'a str> {
    let mut children = node.children();
    let first = children.next()?;
    if node.tag_name().namespace().is_some()
        || node.attributes().len() != 0
        || !first.is_text()
        || children.next().is_some()
    {
        return None;
    }
    let value = first.text()?;
    (!value.is_empty() && value.len() <= max && super::mutation::safe_xml_text(value))
        .then_some(value)
}

fn optional_location_scalar<'a>(
    scope: roxmltree::Node<'a, '_>,
    name: &str,
    max: usize,
) -> Option<Option<&'a str>> {
    let mut children = scope.children().filter(|node| node.has_tag_name(name));
    let first = children.next();
    if children.next().is_some() {
        return None;
    }
    match first {
        Some(node) => Some(Some(location_scalar(node, max)?)),
        None => Some(None),
    }
}

/// One block of locally reviewed note content. Media bytes live separately.
pub enum MixedNoteBlock {
    /// Plain user text, encoded rather than interpreted.
    Text(String),
    /// A labeled inline HTTP(S) anchor, not a separate webpage favorite.
    Link {
        /// The visible plain-text label.
        text: String,
        /// The validated address, never fetched by constructing the note.
        address: String,
    },
    /// A single native checklist line, not raw HTML.
    Todo {
        /// The authored text of the task.
        text: String,
        /// Whether the task was marked complete in the reviewed draft.
        checked: bool,
    },
    /// A native separator with no text or external resource.
    Divider,
    /// Copy a typed location already selected from Favorites on this account.
    Location(FavoriteNoteLocation),
    /// Reference an image from the same reviewed draft.
    Image,
    /// Reference a video from the same reviewed draft.
    Video,
    /// Reference a PDF file from the same reviewed draft.
    File,
}

/// Reference that must be paired with this block's completed CDN receipt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MixedNoteMediaKind {
    /// Image attachment type 2.
    Image,
    /// Video attachment type 4.
    Video,
    /// Original-only file attachment type 8, distinct from the note body.
    File,
}

impl MixedNoteMediaKind {
    fn datatype(self) -> &'static str {
        match self {
            Self::Image => "2",
            Self::Video => "4",
            Self::File => "8",
        }
    }
}

/// One native HTML reference and its position in the approved block list.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MixedNoteMediaRef {
    /// Zero-based block index, not a CDN locator or remote item ID.
    pub block_index: usize,
    /// Element identifier written to both the HTML object and attachment row.
    pub html_id: String,
    /// Media kind that must be preserved by the attachment upload.
    pub kind: MixedNoteMediaKind,
}

/// A bounded description of the document's native mixed text/media layout.
/// This is only the HTML body, not a cloud item, locator or media receipt.
pub struct MixedNoteDocument {
    html: Vec<u8>,
    media: Vec<MixedNoteMediaRef>,
    objects: Vec<MixedNoteObject>,
    summary: Option<zeroize::Zeroizing<String>>,
    has_structured_blocks: bool,
}

enum MixedNoteObject {
    Transfer,
    Location {
        html_id: String,
        location: FavoriteNoteLocation,
    },
}

fn append_mixed_note_object(html: &mut String, previous: usize, datatype: &str) -> Result<String> {
    ensure!(
        previous < MAX_MIXED_OBJECTS,
        "Too many mixed favorite note objects"
    );
    let html_id = format!("WeNote_{}", previous + 1);
    write!(
        html,
        "<object data-type=\"{datatype}\" id=\"{html_id}\" name=\"{html_id}\" class=\"item item-\"></object>"
    )?;
    Ok(html_id)
}

impl MixedNoteDocument {
    /// Generate a body with sequential per-note HTML identifiers and no
    /// external URLs, executable markup or user-defined object attributes.
    pub fn new(title: &str, blocks: &[MixedNoteBlock]) -> Result<Self> {
        ensure!(
            title.len() <= 256 && blocks.len() <= 64 && super::mutation::safe_xml_text(title),
            "Invalid mixed favorite note title or block count"
        );
        let mut bytes = title.len();
        let mut has_text = !title.trim().is_empty();
        let has_structured_blocks = blocks.iter().any(|block| {
            matches!(
                block,
                MixedNoteBlock::Todo { .. }
                    | MixedNoteBlock::Divider
                    | MixedNoteBlock::Location(_)
                    | MixedNoteBlock::Link { .. }
            )
        });
        let text_limit = if has_structured_blocks {
            MAX_STRUCTURED_NOTE_TEXT
        } else {
            MAX_NOTE_TEXT
        };
        let mut html = String::from("<html><head><meta charset=\"utf-8\"></head><body>");
        let mut media = Vec::new();
        let mut objects = Vec::new();
        let mut summary = String::new();
        if has_text {
            append_paragraph(&mut html, title);
            summary.push_str(title);
        }
        for (index, block) in blocks.iter().enumerate() {
            match block {
                MixedNoteBlock::Text(text) | MixedNoteBlock::Todo { text, .. } => {
                    bytes = bytes
                        .checked_add(text.len())
                        .ok_or_else(|| anyhow::anyhow!("Mixed favorite note too large"))?;
                    ensure!(
                        bytes <= text_limit && super::mutation::safe_xml_text(text),
                        "Invalid mixed favorite note text"
                    );
                    has_text |= !text.trim().is_empty();
                    if !summary.is_empty() {
                        summary.push('\n');
                    }
                    summary.push_str(text);
                    if let MixedNoteBlock::Todo { checked, .. } = block {
                        ensure!(
                            !text.trim().is_empty()
                                && !text.contains(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}']),
                            "Favorite checklist items require nonblank single-line text"
                        );
                        html.push_str(if *checked {
                            "<wn-todo checked=\"1\">"
                        } else {
                            "<wn-todo checked=\"0\">"
                        });
                        html.push_str(&super::mutation::escape(text));
                        html.push_str("</wn-todo>");
                    } else {
                        append_paragraph(&mut html, text);
                    }
                }
                MixedNoteBlock::Link { text, address } => {
                    ensure!(
                        valid_note_link_label(text) && (1..=2048).contains(&address.len()),
                        "Invalid favorite note link label or address length"
                    );
                    bytes = bytes
                        .checked_add(text.len())
                        .and_then(|bytes| bytes.checked_add(address.len()))
                        .ok_or_else(|| anyhow::anyhow!("Mixed favorite note too large"))?;
                    ensure!(
                        bytes <= text_limit,
                        "Mixed favorite note text exceeds limit"
                    );
                    let address = zeroize::Zeroizing::new(super::favorite_web_address(address)?);
                    has_text = true;
                    if !summary.is_empty() {
                        summary.push('\n');
                    }
                    summary.push_str(text);
                    append_note_link(&mut html, text, &address);
                }
                MixedNoteBlock::Divider => html.push_str("<hr/>"),
                MixedNoteBlock::Location(location) => {
                    let html_id = append_mixed_note_object(&mut html, objects.len(), "6")?;
                    objects.push(MixedNoteObject::Location {
                        html_id,
                        location: location.clone(),
                    });
                }
                MixedNoteBlock::Image | MixedNoteBlock::Video | MixedNoteBlock::File => {
                    let kind = match block {
                        MixedNoteBlock::Image => MixedNoteMediaKind::Image,
                        MixedNoteBlock::Video => MixedNoteMediaKind::Video,
                        MixedNoteBlock::File => MixedNoteMediaKind::File,
                        _ => unreachable!(),
                    };
                    let html_id =
                        append_mixed_note_object(&mut html, objects.len(), kind.datatype())?;
                    media.push(MixedNoteMediaRef {
                        block_index: index,
                        html_id,
                        kind,
                    });
                    objects.push(MixedNoteObject::Transfer);
                }
            }
        }
        ensure!(
            has_text || has_structured_blocks || !media.is_empty(),
            "Empty mixed favorite note"
        );
        let mut summary = zeroize::Zeroizing::new(summary);
        let mut normalized =
            zeroize::Zeroizing::new(summary.replace("\r\n", "\n").replace('\r', "\n"));
        if has_text && normalized.len() > 1024 {
            let boundary = normalized.floor_char_boundary(1024);
            // A long leading blank block must not turn authored text into an
            // apparently media-only note merely because of the summary limit.
            if normalized[..boundary].trim().is_empty() {
                let leading = normalized.len() - normalized.trim_start().len();
                normalized.drain(..leading);
            }
            let boundary = normalized.floor_char_boundary(1024);
            normalized.truncate(boundary);
        }
        summary.zeroize();
        html.push_str("</body></html>");
        ensure!(
            html.len() <= MAX_DOCUMENT,
            "Mixed favorite note HTML exceeds limit"
        );
        Ok(Self {
            html: html.into_bytes(),
            media,
            objects,
            summary: has_text.then_some(normalized),
            has_structured_blocks,
        })
    }

    /// Native-shaped HTML, to be treated as a separate encrypted resource.
    pub fn html(&self) -> &[u8] {
        &self.html
    }

    /// Reconcile this exact list with the separately uploaded attachments.
    pub fn media(&self) -> &[MixedNoteMediaRef] {
        &self.media
    }

    /// True only when the reviewed draft includes a typed checklist,
    /// divider, link, or location block. Escaped text that looks like HTML is not a block.
    pub fn has_structured_blocks(&self) -> bool {
        self.has_structured_blocks
    }
}

impl Drop for MixedNoteDocument {
    fn drop(&mut self) {
        self.html.zeroize();
    }
}

/// Material obtained from a completed Favorites-specific document transfer. A
/// caller must obtain it from its authenticated upload, never from the editor.
pub struct NoteDocumentUpload {
    file_id: String,
    aes_key: [u8; 16],
    md5: [u8; 16],
    bytes: u32,
    storage_sha256: Option<[u8; 32]>,
}

pub(super) struct RevisionReceipt<'a> {
    pub file_id: &'a str,
    pub aes_key: &'a [u8; 16],
    pub md5: [u8; 16],
    pub bytes: u32,
    pub sha256: [u8; 32],
}

impl NoteDocumentUpload {
    /// Admit an opaque locator, exact uploaded plaintext size and checksum from
    /// the verified Favorites upload response. No request is made.
    pub fn from_completed_transfer(
        file_id: String,
        aes_key: [u8; 16],
        md5: [u8; 16],
        bytes: u32,
    ) -> Result<Self> {
        ensure!(
            (1..=MAX_DOCUMENT as u32).contains(&bytes) && opaque_locator(&file_id),
            "Invalid favorite note document receipt"
        );
        Ok(Self {
            file_id,
            aes_key,
            md5,
            bytes,
            storage_sha256: None,
        })
    }

    pub(super) fn from_verified_storage_reply(
        file_id: String,
        aes_key: [u8; 16],
        md5: [u8; 16],
        bytes: u32,
        sha256: [u8; 32],
    ) -> Result<Self> {
        let mut value = Self::from_completed_transfer(file_id, aes_key, md5, bytes)?;
        value.storage_sha256 = Some(sha256);
        Ok(value)
    }

    pub(super) fn revision_fields(&self) -> Option<RevisionReceipt<'_>> {
        Some(RevisionReceipt {
            file_id: &self.file_id,
            aes_key: &self.aes_key,
            md5: self.md5,
            bytes: self.bytes,
            sha256: self.storage_sha256?,
        })
    }
}

impl Drop for NoteDocumentUpload {
    fn drop(&mut self) {
        self.file_id.zeroize();
        self.aes_key.zeroize();
    }
}

/// Bounded original-file formats supported by the offline registration
/// profile. These are not transport capabilities or transcode requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MixedNoteMediaFormat {
    /// JPEG picture.
    Jpeg,
    /// PNG picture.
    Png,
    /// ISO BMFF MP4 video (not QuickTime or HEIF).
    Mp4,
    /// PDF attachment checked only as a bounded, opaque file.
    Pdf,
}

impl MixedNoteMediaFormat {
    fn kind(self) -> MixedNoteMediaKind {
        match self {
            Self::Jpeg | Self::Png => MixedNoteMediaKind::Image,
            Self::Mp4 => MixedNoteMediaKind::Video,
            Self::Pdf => MixedNoteMediaKind::File,
        }
    }

    fn datafmt(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Mp4 => "mp4",
            Self::Pdf => "pdf",
        }
    }

    fn matches_container(self, bytes: &[u8]) -> bool {
        match self {
            Self::Jpeg => {
                bytes.len() >= 4
                    && bytes.starts_with(&[0xff, 0xd8, 0xff])
                    && bytes.ends_with(&[0xff, 0xd9])
            }
            Self::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"),
            Self::Pdf => favorite_pdf_bytes(bytes),
            Self::Mp4 => {
                if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
                    return false;
                }
                let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
                if !(16..=4096).contains(&length)
                    || length > bytes.len()
                    || !length.is_multiple_of(4)
                {
                    return false;
                }
                let major = &bytes[8..12];
                matches!(
                    major,
                    b"isom"
                        | b"iso2"
                        | b"iso4"
                        | b"iso5"
                        | b"iso6"
                        | b"mp41"
                        | b"mp42"
                        | b"avc1"
                        | b"hvc1"
                        | b"M4V "
                        | b"MSNV"
                )
            }
        }
    }
}

struct MixedNoteFileReceipt {
    file_id: String,
    aes_key: [u8; 16],
    md5: [u8; 16],
    head256: [u8; 16],
    bytes: u32,
}

impl MixedNoteFileReceipt {
    fn bind(
        file_id: String,
        aes_key: [u8; 16],
        md5: [u8; 16],
        bytes: u32,
        plaintext: &[u8],
        format: MixedNoteMediaFormat,
        max_size: usize,
    ) -> Result<Self> {
        let aes_key = zeroize::Zeroizing::new(aes_key);
        ensure!(
            opaque_locator(&file_id) && !file_id.starts_with('/') && *aes_key != [0; 16],
            "Invalid mixed favorite note resource receipt"
        );
        ensure!(
            (1..=max_size).contains(&plaintext.len())
                && bytes as usize == plaintext.len()
                && format.matches_container(plaintext)
                && md5 == crate::crypto::md5_array(plaintext),
            "Mixed favorite note resource differs from the uploaded source"
        );
        Ok(Self {
            file_id,
            aes_key: *aes_key,
            md5,
            head256: head256(plaintext),
            bytes,
        })
    }
}

impl Drop for MixedNoteFileReceipt {
    fn drop(&mut self) {
        self.file_id.zeroize();
        self.aes_key.zeroize();
    }
}

/// A completed original-file receipt bound to its exact reviewed bytes.
pub struct MixedNoteOriginalUpload {
    format: MixedNoteMediaFormat,
    receipt: MixedNoteFileReceipt,
}

impl MixedNoteOriginalUpload {
    /// Construct from an independently acknowledged Favorites transfer. This
    /// checks the file container marker, digest and size, not playback.
    pub fn from_completed_transfer(
        format: MixedNoteMediaFormat,
        file_id: String,
        aes_key: [u8; 16],
        md5: [u8; 16],
        bytes: u32,
        plaintext: &[u8],
    ) -> Result<Self> {
        Ok(Self {
            format,
            receipt: MixedNoteFileReceipt::bind(
                file_id, aes_key, md5, bytes, plaintext, format, MAX_MEDIA,
            )?,
        })
    }
}

/// Completed JPEG thumbnail transfer. An original-file receipt cannot fill
/// this role even when the original is also JPEG.
pub struct MixedNoteThumbnailUpload(MixedNoteFileReceipt);

impl MixedNoteThumbnailUpload {
    /// Bind a separate Favorites thumbnail receipt to the reviewed thumbnail.
    pub fn from_completed_transfer(
        file_id: String,
        aes_key: [u8; 16],
        md5: [u8; 16],
        bytes: u32,
        plaintext: &[u8],
    ) -> Result<Self> {
        MixedNoteFileReceipt::bind(
            file_id,
            aes_key,
            md5,
            bytes,
            plaintext,
            MixedNoteMediaFormat::Jpeg,
            MAX_THUMBNAIL,
        )
        .map(Self)
    }
}

/// The actual sender/recipient and server message identity of a reviewed
/// one-to-one service message. The caller must derive these from the current
/// account's confirmed message, not from display labels or imported bytes.
pub struct FavoriteDirectChatMediaSource {
    peer: String,
    outgoing: bool,
    server_id: u64,
    created: u32,
}

impl FavoriteDirectChatMediaSource {
    /// Bind a verified direct-chat message and the creation time of this new
    /// Favorite. `created` is not the timestamp of the original message.
    pub fn new(peer: String, outgoing: bool, server_id: u64, created: u32) -> Result<Self> {
        ensure!(
            direct_chat_identity(&peer)
                && (1..=i64::MAX as u64).contains(&server_id)
                && created != 0,
            "Invalid direct-chat favorite source"
        );
        Ok(Self {
            peer,
            outgoing,
            server_id,
            created,
        })
    }

    /// Confirm this reviewed source can be bound to the signed-in owner,
    /// before any transfer is started.
    pub fn matches_owner(&self, owner: &str) -> bool {
        direct_chat_identity(owner) && owner != self.peer.as_str()
    }

    fn native_source<'a>(&'a self, owner: &'a str) -> Option<(&'a str, &'a str, &'a str, String)> {
        if !self.matches_owner(owner) {
            return None;
        }
        // This native profile stores the conversation peer in fromusr and
        // the original endpoints in tousr and realchatname. It is therefore
        // not the self-authored/source-6 Favorite envelope.
        let recipient = if self.outgoing {
            self.peer.as_str()
        } else {
            owner
        };
        let original_sender = if self.outgoing {
            owner
        } else {
            self.peer.as_str()
        };
        Some((
            &self.peer,
            recipient,
            original_sender,
            format!("{recipient}#{}", self.server_id),
        ))
    }
}

fn direct_chat_identity(identity: &str) -> bool {
    identity.strip_prefix("wxid_").is_some_and(|suffix| {
        (1..=64).contains(&suffix.len())
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

/// One standalone image or video declaration tied to separately confirmed
/// original and JPEG thumbnail transfers, never a note or raw XML payload.
pub struct UploadedFavoriteChatMedia {
    source: FavoriteDirectChatMediaSource,
    client_id: String,
    data_id: String,
    original: MixedNoteOriginalUpload,
    thumbnail: MixedNoteThumbnailUpload,
}

impl UploadedFavoriteChatMedia {
    /// Bind an approved direct-chat media source and its uploaded original/thumbnail receipts.
    pub fn bind(
        source: FavoriteDirectChatMediaSource,
        client_id: String,
        data_id: String,
        original: MixedNoteOriginalUpload,
        thumbnail: MixedNoteThumbnailUpload,
    ) -> Result<Self> {
        let created = source.created.to_string();
        ensure!(
            is_hex_id(&data_id)
                && client_id.len() <= 32
                && client_id
                    .strip_suffix(created.as_str())
                    .is_some_and(|nonce| {
                        !nonce.starts_with('0')
                            && nonce.bytes().all(|byte| byte.is_ascii_digit())
                            && nonce.parse::<u64>().is_ok_and(|value| value > 0)
                    })
                && matches!(
                    original.format,
                    MixedNoteMediaFormat::Jpeg
                        | MixedNoteMediaFormat::Png
                        | MixedNoteMediaFormat::Mp4
                )
                && original.receipt.file_id != thumbnail.0.file_id,
            "Invalid favorite chat-media contract or resource roles"
        );
        Ok(Self {
            source,
            client_id,
            data_id,
            original,
            thumbnail,
        })
    }

    pub(crate) fn encode_registration(&self, base: &[u8], own: &str) -> Result<Vec<u8>> {
        use super::mutation::escape;
        let (from, to, real, identity) = self.source.native_source(own).ok_or_else(|| {
            anyhow::anyhow!("Favorite chat source does not match signed-in account")
        })?;
        let kind = self.original.format.kind().datatype();
        let original = &self.original.receipt;
        let thumb = &self.thumbnail.0;
        let key = zeroize::Zeroizing::new(hex::encode(original.aes_key));
        let thumb_key = zeroize::Zeroizing::new(hex::encode(thumb.aes_key));
        let xml = zeroize::Zeroizing::new(format!(
            concat!(
                "<favitem type=\"{kind}\"><ctrlflag>0</ctrlflag><version>0</version>",
                "<source sourcetype=\"21\" sourceid=\"{source_id}\"><fromusr>{from}</fromusr>",
                "<tousr>{to}</tousr><realchatname>{real}</realchatname><msgid>{message}</msgid>",
                "<createtime>{created}</createtime></source>",
                "<datalist><dataitem datatype=\"{kind}\" dataid=\"{data_id}\" datasourceid=\"{source_id}\">",
                "<datafmt>{datafmt}</datafmt><thumbfullsize>{thumb_len}</thumbfullsize>",
                "<cdn_dataurl>{file_id}</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>",
                "<cdn_thumburl>{thumb_id}</cdn_thumburl><cdn_thumbkey>{thumb_key}</cdn_thumbkey>",
                "<head256md5>{head}</head256md5><fullmd5>{md5}</fullmd5>",
                "<thumbhead256md5>{thumb_head}</thumbhead256md5><thumbfullmd5>{thumb_md5}</thumbfullmd5>",
                "<fullsize>{len}</fullsize></dataitem></datalist></favitem>"
            ),
            kind = kind,
            source_id = escape(&identity),
            from = from,
            to = to,
            real = real,
            message = self.source.server_id,
            created = self.source.created,
            data_id = self.data_id,
            datafmt = self.original.format.datafmt(),
            thumb_len = thumb.bytes,
            file_id = escape(&original.file_id),
            key = key.as_str(),
            thumb_id = escape(&thumb.file_id),
            thumb_key = thumb_key.as_str(),
            head = digest(original.head256),
            md5 = digest(original.md5),
            thumb_head = digest(thumb.head256),
            thumb_md5 = digest(thumb.md5),
            len = original.bytes,
        ));
        super::p::message(&[
            super::p::bytes(1, base),
            super::p::bytes(2, self.client_id.as_bytes()),
            super::p::uint(3, if kind == "2" { 2 } else { 4 }),
            super::p::uint(4, 21),
            super::p::bytes(5, identity.as_bytes()),
            super::p::bytes(6, xml.as_bytes()),
        ])
    }

    /// Compare the exact acknowledged direct-chat original and thumbnail
    /// with a fresh detail from the same account. No transfer occurs.
    pub fn matches_readback(&self, detail: &Detail, id: u32, own: &str) -> bool {
        id > 0
            && detail.id == id
            && !detail.deleted
            && detail.sequence > 0
            && (1..=64 * 1024).contains(&detail.content.len())
            && self.valid_readback(&detail.content, own).is_some()
    }

    fn valid_readback(&self, raw: &[u8], own: &str) -> Option<()> {
        use super::mutation::{inline_child, inline_scalar, inline_source_id, scope_attribute};
        const ORIGINAL: [&str; 5] = [
            "cdn_dataurl",
            "cdn_datakey",
            "fullsize",
            "fullmd5",
            "head256md5",
        ];
        const THUMBNAIL: [&str; 5] = [
            "cdn_thumburl",
            "cdn_thumbkey",
            "thumbfullsize",
            "thumbfullmd5",
            "thumbhead256md5",
        ];
        let (from, to, real, identity) = self.source.native_source(own)?;
        let doc = parse_readback(raw, 1024)?;
        let root = doc.root_element();
        let kind = self.original.format.kind().datatype();
        if !root.has_tag_name("favitem")
            || root.tag_name().namespace().is_some()
            || scope_attribute(root, "type")? != kind
        {
            return None;
        }
        let source = inline_child(root, "source")?;
        if scope_attribute(source, "sourcetype")? != "21"
            || inline_source_id(source)? != identity.as_str()
            || inline_scalar(source, "fromusr")? != from
            || inline_scalar(source, "tousr")? != to
            || inline_scalar(source, "realchatname")? != real
            || inline_scalar(source, "msgid")? != self.source.server_id.to_string()
            || inline_scalar(source, "createtime")? != self.source.created.to_string()
        {
            return None;
        }
        let list = inline_child(root, "datalist")?;
        if !list
            .attributes()
            .all(|attr| attr.namespace().is_none() && attr.name() == "count" && attr.value() == "1")
        {
            return None;
        }
        let row = inline_child(list, "dataitem")?;
        if scope_attribute(row, "datatype")? != kind
            || scope_attribute(row, "dataid")? != self.data_id.as_str()
            || scope_attribute(row, "datasourceid")? != identity.as_str()
            || row.attributes().any(|attr| {
                attr.namespace().is_some() || (attr.name() == "htmlid" && !attr.value().is_empty())
            })
            || !list.children().all(|node| {
                node == row || (node.is_text() && node.text().is_some_and(|s| s.trim().is_empty()))
            })
        {
            return None;
        }
        let fmt = inline_scalar(row, "datafmt")?;
        if fmt.strip_prefix('.').unwrap_or(fmt) != self.original.format.datafmt()
            || root.descendants().any(|node| {
                let name = node.tag_name().name();
                node.is_element()
                    && (((name == "datalist" && node != list)
                        || (name == "dataitem" && node != row))
                        || matches!(
                            name,
                            "cdndataurl"
                                | "cdndatakey"
                                | "datasize"
                                | "cdnthumburl"
                                | "cdnthumbkey"
                        )
                        || ((ORIGINAL.contains(&name) || THUMBNAIL.contains(&name))
                            && (node.parent() != Some(row)
                                || node.tag_name().namespace().is_some()
                                || node.attributes().len() != 0)))
            })
            || (row.children().any(|n| n.has_tag_name("cdn_encryver"))
                && inline_scalar(row, "cdn_encryver")? != "0")
        {
            return None;
        }
        for field in ORIGINAL.into_iter().chain(THUMBNAIL) {
            inline_scalar(row, field)?;
        }
        if inline_scalar(row, "fullsize")? != self.original.receipt.bytes.to_string()
            || inline_scalar(row, "thumbfullsize")? != self.thumbnail.0.bytes.to_string()
        {
            return None;
        }
        check_resource(row, &self.original.receipt, ORIGINAL)?;
        check_resource(row, &self.thumbnail.0, THUMBNAIL)
    }
}

/// One attachment with its exact independently acknowledged resource roles.
pub struct UploadedMixedNoteAttachment {
    reference: MixedNoteMediaRef,
    data_id: String,
    original: MixedNoteOriginalUpload,
    metadata: MixedNoteAttachmentMetadata,
}

enum MixedNoteAttachmentMetadata {
    Visual(MixedNoteThumbnailUpload),
    File { title: String },
}

impl UploadedMixedNoteAttachment {
    /// Associate the exact HTML reference with its two transfer receipts.
    /// The final note binding also rejects reordered or missing references.
    pub fn bind(
        reference: &MixedNoteMediaRef,
        data_id: String,
        original: MixedNoteOriginalUpload,
        thumbnail: MixedNoteThumbnailUpload,
    ) -> Result<Self> {
        ensure!(
            is_hex_id(&data_id)
                && reference.kind == original.format.kind()
                && reference.kind != MixedNoteMediaKind::File
                && original.receipt.file_id != thumbnail.0.file_id,
            "Invalid mixed favorite note reference or receipt roles"
        );
        Ok(Self {
            reference: reference.clone(),
            data_id,
            original,
            metadata: MixedNoteAttachmentMetadata::Visual(thumbnail),
        })
    }

    /// Associate the approved filename and PDF original with a file object.
    /// This role has no thumbnail transfer or public URL.
    pub fn bind_file(
        reference: &MixedNoteMediaRef,
        data_id: String,
        title: String,
        original: MixedNoteOriginalUpload,
    ) -> Result<Self> {
        ensure!(
            is_hex_id(&data_id)
                && reference.kind == MixedNoteMediaKind::File
                && original.format == MixedNoteMediaFormat::Pdf
                && valid_favorite_pdf_name(&title),
            "Invalid mixed favorite note PDF reference or filename"
        );
        Ok(Self {
            reference: reference.clone(),
            data_id,
            original,
            metadata: MixedNoteAttachmentMetadata::File { title },
        })
    }

    pub(super) fn revision_identity(&self) -> (&MixedNoteMediaRef, &str, &str, Option<&str>) {
        let thumbnail = match &self.metadata {
            MixedNoteAttachmentMetadata::Visual(thumbnail) => Some(thumbnail.0.file_id.as_str()),
            MixedNoteAttachmentMetadata::File { .. } => None,
        };
        (
            &self.reference,
            &self.data_id,
            &self.original.receipt.file_id,
            thumbnail,
        )
    }

    pub(super) fn append_xml(&self, output: &mut String) -> Result<()> {
        use super::mutation::escape;
        let original = &self.original.receipt;
        let key = zeroize::Zeroizing::new(hex::encode(original.aes_key));
        let thumbnail = match &self.metadata {
            MixedNoteAttachmentMetadata::Visual(thumbnail) => &thumbnail.0,
            MixedNoteAttachmentMetadata::File { title } => {
                write!(
                    output,
                    concat!(
                        "<dataitem datatype=\"8\" dataid=\"{data_id}\" htmlid=\"{html_id}\">",
                        "<datatitle>{title}</datatitle><datafmt>pdf</datafmt>",
                        "<cdn_dataurl>{file_id}</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>",
                        "<head256md5>{head256}</head256md5><fullmd5>{md5}</fullmd5>",
                        "<fullsize>{len}</fullsize></dataitem>"
                    ),
                    data_id = self.data_id,
                    html_id = escape(&self.reference.html_id),
                    title = escape(title),
                    file_id = escape(&original.file_id),
                    key = key.as_str(),
                    head256 = digest(original.head256),
                    md5 = digest(original.md5),
                    len = original.bytes,
                )?;
                return Ok(());
            }
        };
        let thumb_key = zeroize::Zeroizing::new(hex::encode(thumbnail.aes_key));
        write!(
            output,
            concat!(
                "<dataitem datatype=\"{datatype}\" dataid=\"{data_id}\" htmlid=\"{html_id}\">",
                "<datafmt>{datafmt}</datafmt><thumbfullsize>{thumb_len}</thumbfullsize>",
                "<cdn_dataurl>{file_id}</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>",
                "<cdn_thumburl>{thumb_id}</cdn_thumburl><cdn_thumbkey>{thumb_key}</cdn_thumbkey>",
                "<head256md5>{head256}</head256md5><fullmd5>{md5}</fullmd5>",
                "<thumbhead256md5>{thumb_head}</thumbhead256md5><thumbfullmd5>{thumb_md5}</thumbfullmd5>",
                "<fullsize>{len}</fullsize></dataitem>"
            ),
            datatype = self.reference.kind.datatype(),
            data_id = self.data_id,
            html_id = escape(&self.reference.html_id),
            datafmt = self.original.format.datafmt(),
            thumb_len = thumbnail.bytes,
            file_id = escape(&original.file_id),
            key = key.as_str(),
            thumb_id = escape(&thumbnail.file_id),
            thumb_key = thumb_key.as_str(),
            head256 = digest(original.head256),
            md5 = digest(original.md5),
            thumb_head = digest(thumbnail.head256),
            thumb_md5 = digest(thumbnail.md5),
            len = original.bytes,
        )?;
        Ok(())
    }
}

#[path = "favorites_note_uploaded.rs"]
mod uploaded;
#[cfg(test)]
use uploaded::xml_value;
use uploaded::{check_resource, parse_readback, unique_child};
pub use uploaded::{MixedNoteIdentity, NoteRegistration, UploadedMixedNote, UploadedTextNote};

#[cfg(test)]
#[path = "favorites_note_tests.rs"]
mod tests;
