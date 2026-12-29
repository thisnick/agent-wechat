//! XML parsing, attachment discovery and note-body validation for Favorites media.
use super::super::*;
use crate::runtime::favorite_data_type as data_type;
use std::io::Read;
use wechat_error::codes;
use wechat_profile::FavoriteMediaSlot;
use wechat_protocol::{
    favorites::{
        favorite_file_key, favorite_note_body_file_key, FavoriteDownloadDescriptor,
        FavoriteDownloadKind, NOTE_BODY_HTML_ID,
    },
    media::MAX_NATIVE_UPLOAD_BYTES,
};

const MAX_FAV_XML: usize = 4 * 1024 * 1024;
const MAX_FAV_NODES: u32 = 200_000;
const MAX_FAV_DEPTH: usize = 64;
/// Largest Favorites picture or thumbnail accepted in memory and by
/// `wechat_media::inspect_image` (25 MiB minus 17 bytes, matching JPEG's bound).
pub(super) const MAX_FAVORITE_IMAGE_BYTES: usize = MAX_NATIVE_UPLOAD_BYTES;
const NOTE_BODY_CHUNK_BYTES: usize = 8192;
const MAX_NOTE_BODY_PROLOG_BYTES: usize = 4096;

/// Encode a Favorites official cache reference stored in `media_assets.profile_key`.
pub(in crate::media) fn favorite_profile_key(slot: FavoriteMediaSlot, file_key: &str) -> String {
    let kind = match slot {
        FavoriteMediaSlot::Data => "data",
        FavoriteMediaSlot::Thumb => "thumb",
        _ => "data",
    };
    format!("favorite:{kind}:{file_key}")
}

/// Decode a `profile_key` written by [`favorite_profile_key`].
pub(in crate::media) fn parse_favorite_profile_key(key: &str) -> Option<(FavoriteMediaSlot, &str)> {
    let rest = key.strip_prefix("favorite:")?;
    let (slot, file_key) = rest.split_once(':')?;
    let slot = match slot {
        "data" => FavoriteMediaSlot::Data,
        "thumb" => FavoriteMediaSlot::Thumb,
        _ => return None,
    };
    (file_key.len() == 32
        && file_key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some((slot, file_key))
}

#[derive(Clone, Debug)]
pub(super) struct ParsedFavoriteDataItem {
    pub(super) data_id: String,
    pub(super) data_type: Option<i32>,
    pub(super) html_id: Option<String>,
    pub(super) format: Option<String>,
    pub(super) title: Option<String>,
    pub(super) data_url: Option<String>,
    pub(super) data_key: Option<String>,
    pub(super) full_md5: Option<String>,
    pub(super) full_size: Option<u64>,
    pub(super) thumb_url: Option<String>,
    pub(super) thumb_key: Option<String>,
    pub(super) thumb_full_md5: Option<String>,
    pub(super) thumb_full_size: Option<u64>,
}

impl ParsedFavoriteDataItem {
    pub(super) fn identity_hash(&self, favorite_id: u32) -> Result<String> {
        Ok(digest(&serde_json::to_vec(&(
            "favorite-item-identity-v1",
            favorite_id,
            &self.data_id,
            self.data_type,
            &self.html_id,
            &self.format,
            &self.data_url,
            &self.data_key,
            &self.full_md5,
            self.full_size,
            &self.thumb_url,
            &self.thumb_key,
            &self.thumb_full_md5,
            self.thumb_full_size,
        ))?))
    }

    pub(super) fn is_note_body(&self) -> bool {
        self.data_type == Some(data_type::FILE)
            && self.html_id.as_deref() == Some(NOTE_BODY_HTML_ID)
    }

    pub(super) fn is_markdown_note(&self) -> bool {
        self.is_note_body()
            && self
                .format
                .as_deref()
                .is_some_and(|fmt| fmt.eq_ignore_ascii_case("md"))
    }

    fn has_any_cdn_data(&self) -> bool {
        self.data_url.is_some()
            || self.data_key.is_some()
            || self.thumb_url.is_some()
            || self.thumb_key.is_some()
    }

    fn filename(&self, thumbnail: bool) -> Option<String> {
        if thumbnail {
            return None;
        }
        if let Some(title) = self.title.as_deref().and_then(safe_filename) {
            return Some(title);
        }
        if self.is_note_body() {
            let ext = if self.is_markdown_note() { "md" } else { "htm" };
            return safe_filename(&format!("{}.{ext}", self.data_id));
        }
        self.format
            .as_deref()
            .filter(|f| {
                !f.is_empty() && f.len() <= 16 && f.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            .and_then(|fmt| safe_filename(&format!("{}.{fmt}", self.data_id)))
    }
}

fn safe_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 255
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains(['/', '\\'])
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn parse_fav_doc(xml: &str) -> Option<roxmltree::Document<'_>> {
    if xml.is_empty() || xml.len() > MAX_FAV_XML {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_FAV_NODES,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if !root.has_tag_name("favitem")
        || doc
            .descendants()
            .any(|node| node.ancestors().nth(MAX_FAV_DEPTH).is_some())
    {
        return None;
    }
    Some(doc)
}

fn child_text(node: roxmltree::Node<'_, '_>, names: &[&str]) -> Option<String> {
    for name in names {
        if let Some(child) = node
            .children()
            .find(|c| c.is_element() && c.has_tag_name(*name))
        {
            let value: String = child.children().filter_map(|n| n.text()).collect();
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn child_u64(node: roxmltree::Node<'_, '_>, names: &[&str]) -> Option<u64> {
    child_text(node, names)?
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
}

fn parse_data_item(node: roxmltree::Node<'_, '_>) -> Option<ParsedFavoriteDataItem> {
    let data_id = node
        .attribute("dataid")
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let data_type = node
        .attribute("datatype")
        .and_then(|v| v.trim().parse::<i32>().ok());
    let html_id = node
        .attribute("htmlid")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(ParsedFavoriteDataItem {
        data_id: data_id.to_owned(),
        data_type,
        html_id,
        format: child_text(node, &["datafmt"]),
        title: child_text(node, &["datatitle"]),
        data_url: child_text(node, &["cdn_dataurl", "cdndataurl"]),
        data_key: child_text(node, &["cdn_datakey", "cdndatakey"]),
        full_md5: child_text(node, &["fullmd5"]),
        full_size: child_u64(node, &["fullsize", "datasize"]),
        thumb_url: child_text(node, &["cdn_thumburl", "cdnthumburl"]),
        thumb_key: child_text(node, &["cdn_thumbkey", "cdnthumbkey"]),
        thumb_full_md5: child_text(node, &["thumbfullmd5"]),
        thumb_full_size: child_u64(node, &["thumbfullsize", "thumbsize"]),
    })
}

/// Walk `<datalist>` `<dataitem>` nodes (including nested `<datalist>` inside
/// embedded notes or records) in document order.
fn visit_data_items<'a, 'input>(
    parent: roxmltree::Node<'a, 'input>,
    out: &mut Vec<roxmltree::Node<'a, 'input>>,
) {
    for list in parent
        .children()
        .filter(|n| n.is_element() && n.has_tag_name("datalist"))
    {
        for item in list
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("dataitem"))
        {
            out.push(item);
            if let Some(record) = item
                .children()
                .find(|n| n.is_element() && n.has_tag_name("recorditem"))
            {
                visit_data_items(record, out);
            }
            visit_data_items(item, out);
        }
    }
}

pub(super) fn find_data_item(xml: &str, data_id: &str) -> Option<ParsedFavoriteDataItem> {
    let doc = parse_fav_doc(xml)?;
    let mut nodes = Vec::new();
    visit_data_items(doc.root_element(), &mut nodes);
    nodes
        .into_iter()
        .find(|n| n.attribute("dataid").map(str::trim) == Some(data_id))
        .and_then(parse_data_item)
}

/// Return the `dataid` of every `WeNoteHtmlFile` body entry inside `xml`.
pub(super) fn note_body_data_ids(xml: &str) -> Vec<String> {
    let Some(doc) = parse_fav_doc(xml) else {
        return Vec::new();
    };
    let mut nodes = Vec::new();
    visit_data_items(doc.root_element(), &mut nodes);
    nodes
        .into_iter()
        .filter_map(parse_data_item)
        .filter(|item| item.is_note_body() && item.data_url.is_some() && item.data_key.is_some())
        .map(|item| item.data_id)
        .collect()
}

pub(super) struct PlannedFavoriteCopy {
    pub(super) kind: MediaKind,
    pub(super) variant: MediaVariant,
    pub(super) plan: DownloadPlan,
    pub(super) filename: Option<String>,
    pub(super) file_key: String,
    pub(super) slot: FavoriteMediaSlot,
    pub(super) expected_bytes: Option<u64>,
    pub(super) expected_md5: Option<String>,
    pub(super) note_body: bool,
    pub(super) markdown: bool,
    pub(super) unsupported_reason: Option<wechat_error::ErrorCode>,
}

/// An MD5 tag, which must be 32 hex digits whenever it is present (matching
/// `media_discovery::md5_attr`).
fn parse_md5_tag(
    raw: Option<&str>,
) -> std::result::Result<Option<String>, wechat_error::ErrorCode> {
    match raw.filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Some(s.to_ascii_lowercase()))
        }
        Some(_) => Err(codes::MEDIA_METADATA_INVALID),
    }
}

fn build_copy(
    item: &ParsedFavoriteDataItem,
    kind: MediaKind,
    variant: MediaVariant,
    dl_kind: FavoriteDownloadKind,
    thumbnail: bool,
) -> Option<PlannedFavoriteCopy> {
    let (url, key_hex, md5, size) = if thumbnail {
        (
            item.thumb_url.as_deref(),
            item.thumb_key.as_deref(),
            item.thumb_full_md5.as_deref(),
            item.thumb_full_size,
        )
    } else {
        (
            item.data_url.as_deref(),
            item.data_key.as_deref(),
            item.full_md5.as_deref(),
            item.full_size,
        )
    };
    if url.is_none() && key_hex.is_none() {
        return None;
    }
    let note_body = !thumbnail && item.is_note_body();
    let markdown = !thumbnail && item.is_markdown_note();
    let file_key = if thumbnail {
        favorite_file_key(&item.data_id, md5.unwrap_or(""), true)
    } else if note_body {
        favorite_note_body_file_key(&item.data_id, md5.unwrap_or(""), markdown)
    } else {
        favorite_file_key(&item.data_id, md5.unwrap_or(""), false)
    };
    let slot = if thumbnail {
        FavoriteMediaSlot::Thumb
    } else {
        FavoriteMediaSlot::Data
    };
    let parsed_md5 = parse_md5_tag(md5);
    let expected_md5 = parsed_md5.as_ref().ok().cloned().flatten();
    let filename = item.filename(thumbnail);
    let is_image_copy = thumbnail || kind == MediaKind::Image;

    let (plan, unsupported_reason) = if let Err(code) = parsed_md5 {
        (DownloadPlan::CachedOnly, Some(code))
    } else if is_image_copy && size.is_some_and(|n| n > MAX_FAVORITE_IMAGE_BYTES as u64) {
        // Refuse pictures/thumbnails above `inspect_image`'s ceiling before downloading.
        (DownloadPlan::CachedOnly, Some(codes::IMAGE_SIZE_LIMIT))
    } else {
        match (url, key_hex) {
            (None, _) => (
                DownloadPlan::CachedOnly,
                Some(codes::MEDIA_METADATA_UNAVAILABLE),
            ),
            (Some(_), None) => (DownloadPlan::CachedOnly, Some(codes::MEDIA_KEY_MISSING)),
            (Some(file_id), Some(key_str)) => match hex_decode(key_str) {
                Ok(aes_key) => {
                    let descriptor = FavoriteDownloadDescriptor {
                        file_id: file_id.to_owned(),
                        aes_key,
                        file_key: file_key.clone(),
                        kind: dl_kind,
                        thumbnail,
                        expected_bytes: size,
                        expected_md5: expected_md5.clone(),
                    };
                    if descriptor.validate().is_ok() {
                        (
                            DownloadPlan::FavoriteCdn {
                                descriptor,
                                note_body,
                                markdown,
                            },
                            None,
                        )
                    } else {
                        (
                            DownloadPlan::CachedOnly,
                            Some(codes::MEDIA_METADATA_INVALID),
                        )
                    }
                }
                Err(_) => (
                    DownloadPlan::CachedOnly,
                    Some(codes::MEDIA_METADATA_INVALID),
                ),
            },
        }
    };

    Some(PlannedFavoriteCopy {
        kind,
        variant,
        plan,
        filename,
        file_key,
        slot,
        expected_bytes: size,
        expected_md5,
        note_body,
        markdown,
        unsupported_reason,
    })
}

fn build_unsupported_copy(
    item: &ParsedFavoriteDataItem,
    kind: MediaKind,
    variant: MediaVariant,
    thumbnail: bool,
) -> Option<PlannedFavoriteCopy> {
    let (url, key_hex, md5, size) = if thumbnail {
        (
            item.thumb_url.as_deref(),
            item.thumb_key.as_deref(),
            item.thumb_full_md5.as_deref(),
            item.thumb_full_size,
        )
    } else {
        (
            item.data_url.as_deref(),
            item.data_key.as_deref(),
            item.full_md5.as_deref(),
            item.full_size,
        )
    };
    if url.is_none() && key_hex.is_none() {
        return None;
    }
    let file_key = favorite_file_key(&item.data_id, md5.unwrap_or(""), thumbnail);
    let slot = if thumbnail {
        FavoriteMediaSlot::Thumb
    } else {
        FavoriteMediaSlot::Data
    };
    Some(PlannedFavoriteCopy {
        kind,
        variant,
        plan: DownloadPlan::CachedOnly,
        filename: item.filename(thumbnail),
        file_key,
        slot,
        expected_bytes: size,
        expected_md5: None,
        note_body: false,
        markdown: false,
        unsupported_reason: Some(codes::UNSUPPORTED_MEDIA),
    })
}

pub(super) fn discover_favorite_copies(item: &ParsedFavoriteDataItem) -> Vec<PlannedFavoriteCopy> {
    if !item.has_any_cdn_data() {
        return Vec::new();
    }
    let mut copies = Vec::new();
    match item.data_type {
        Some(data_type::IMAGE) => {
            if let Some(thumb) = build_copy(
                item,
                MediaKind::Image,
                MediaVariant::Thumbnail,
                FavoriteDownloadKind::Image,
                true,
            ) {
                copies.push(thumb);
            }
            if let Some(orig) = build_copy(
                item,
                MediaKind::Image,
                MediaVariant::Original,
                FavoriteDownloadKind::Image,
                false,
            ) {
                copies.push(orig);
            }
        }
        Some(data_type::VIDEO) => {
            if let Some(thumb) = build_copy(
                item,
                MediaKind::Video,
                MediaVariant::Thumbnail,
                FavoriteDownloadKind::Video,
                true,
            ) {
                copies.push(thumb);
            }
            if let Some(orig) = build_copy(
                item,
                MediaKind::Video,
                MediaVariant::Original,
                FavoriteDownloadKind::Video,
                false,
            ) {
                copies.push(orig);
            }
        }
        Some(data_type::SIGHT) => {
            if let Some(thumb) = build_copy(
                item,
                MediaKind::Video,
                MediaVariant::Thumbnail,
                FavoriteDownloadKind::Sight,
                true,
            ) {
                copies.push(thumb);
            }
            if let Some(orig) = build_copy(
                item,
                MediaKind::Video,
                MediaVariant::Original,
                FavoriteDownloadKind::Sight,
                false,
            ) {
                copies.push(orig);
            }
        }
        Some(data_type::VOICE)
            if item.format.as_deref() == Some("speex")
                && item
                    .html_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("WeNote_")) =>
        {
            if let Some(copy) = build_copy(
                item,
                MediaKind::File,
                MediaVariant::Original,
                FavoriteDownloadKind::File,
                false,
            ) {
                copies.push(copy);
            }
        }
        Some(data_type::FILE) => {
            let dl_kind = if item.is_note_body() {
                FavoriteDownloadKind::NoteBody
            } else {
                FavoriteDownloadKind::File
            };
            if let Some(orig) = build_copy(
                item,
                MediaKind::File,
                MediaVariant::Original,
                dl_kind,
                false,
            ) {
                copies.push(orig);
            }
        }
        _ => {
            // Missing, zero (`datatype="0"`), or other unsupported `datatype`
            // values that carry CDN attachment fields stay visible as
            // `unsupported` (`unsupported_media`) instead of returning an empty
            // list. The official client's download builder does not fall back
            // to `<favitem type>` when `datatype` is missing or zero.
            let kind = match item.data_type {
                Some(data_type::VOICE | data_type::NOTE_VOICE) => MediaKind::Voice,
                _ => MediaKind::File,
            };
            if let Some(thumb) = build_unsupported_copy(item, kind, MediaVariant::Thumbnail, true) {
                copies.push(thumb);
            }
            if let Some(orig) = build_unsupported_copy(item, kind, MediaVariant::Original, false) {
                copies.push(orig);
            }
        }
    }
    copies
}

#[derive(Default)]
struct NoteBodyPrefixChecker {
    bom_checked: bool,
    decided_ok: bool,
    prefix: String,
}

impl NoteBodyPrefixChecker {
    fn feed(&mut self, mut text: &str) -> Result<()> {
        if self.decided_ok || text.is_empty() {
            return Ok(());
        }
        if !self.bom_checked {
            self.bom_checked = true;
            text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        }
        while !text.is_empty() && !self.decided_ok {
            if self.prefix.is_empty() {
                text = text.trim_start();
                if text.is_empty() {
                    break;
                }
            }
            let room = (MAX_NOTE_BODY_PROLOG_BYTES + 16).saturating_sub(self.prefix.len());
            let mut cut = room.min(text.len());
            while cut > 0 && !text.is_char_boundary(cut) {
                cut -= 1;
            }
            ensure!(cut > 0, codes::MEDIA_INTEGRITY_FAILED);
            self.prefix.push_str(&text[..cut]);
            text = &text[cut..];
            self.advance(false)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.decided_ok {
            return Ok(());
        }
        self.advance(true)
    }

    fn advance(&mut self, eof: bool) -> Result<()> {
        const XML_PI: &str = "<?xml";
        const FAVITEM: &str = "<favitem";
        loop {
            let trimmed = self.prefix.trim_start();
            if trimmed.len() != self.prefix.len() {
                self.prefix = trimmed.to_owned();
            }
            if self.prefix.is_empty() {
                return Ok(());
            }
            if self.prefix.len() < XML_PI.len() {
                if XML_PI[..self.prefix.len()].eq_ignore_ascii_case(&self.prefix) {
                    if eof {
                        self.decided_ok = true;
                    }
                    return Ok(());
                }
            } else if self.prefix.as_bytes()[..XML_PI.len()].eq_ignore_ascii_case(XML_PI.as_bytes())
            {
                let after_pi = self.prefix.as_bytes().get(XML_PI.len()).copied();
                if after_pi.is_none()
                    || matches!(after_pi, Some(b' ' | b'\t' | b'\r' | b'\n' | b'?'))
                {
                    if let Some(end) = self.prefix.find("?>") {
                        self.prefix.drain(..end + 2);
                        continue;
                    }
                    if eof || self.prefix.len() >= MAX_NOTE_BODY_PROLOG_BYTES {
                        bail!(codes::MEDIA_INTEGRITY_FAILED);
                    }
                    return Ok(());
                }
            }
            if self.prefix.len() < FAVITEM.len() {
                if FAVITEM[..self.prefix.len()].eq_ignore_ascii_case(&self.prefix) && !eof {
                    return Ok(());
                }
                self.decided_ok = true;
                self.prefix.clear();
                return Ok(());
            }
            if self.prefix.as_bytes()[..FAVITEM.len()].eq_ignore_ascii_case(FAVITEM.as_bytes()) {
                bail!(codes::MEDIA_INTEGRITY_FAILED);
            }
            self.decided_ok = true;
            self.prefix.clear();
            return Ok(());
        }
    }
}

/// Validate a streamed note body in fixed-size chunks: must be non-empty valid
/// UTF-8 throughout (carrying up to 3 trailing bytes across chunk boundaries),
/// stripping an optional BOM, leading whitespace and `<?xml ...?>` prolog(s),
/// and rejecting any raw `<favitem` envelope.
pub(super) fn validate_note_body_reader(
    reader: &mut dyn Read,
    markdown: bool,
) -> Result<(String, Option<u32>)> {
    validate_note_body_reader_chunked(reader, markdown, NOTE_BODY_CHUNK_BYTES)
}

pub(super) fn validate_note_body_reader_chunked(
    reader: &mut dyn Read,
    markdown: bool,
    chunk_bytes: usize,
) -> Result<(String, Option<u32>)> {
    let step = chunk_bytes.max(4);
    let mut buf = vec![0u8; step + 3];
    let mut pending = 0usize;
    let mut total_bytes = 0u64;
    let mut prefix = NoteBodyPrefixChecker::default();
    loop {
        let read = match reader.read(&mut buf[pending..pending + step]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        total_bytes += read as u64;
        let len = pending + read;
        match std::str::from_utf8(&buf[..len]) {
            Ok(valid) => {
                prefix.feed(valid)?;
                pending = 0;
            }
            Err(error) => {
                if error.error_len().is_some() {
                    bail!(codes::MEDIA_INTEGRITY_FAILED);
                }
                let valid_up_to = error.valid_up_to();
                let valid = std::str::from_utf8(&buf[..valid_up_to])
                    .map_err(|_| anyhow::anyhow!(codes::MEDIA_INTEGRITY_FAILED))?;
                prefix.feed(valid)?;
                let rem = len - valid_up_to;
                ensure!(rem <= 3, codes::MEDIA_INTEGRITY_FAILED);
                buf.copy_within(valid_up_to..len, 0);
                pending = rem;
            }
        }
    }
    ensure!(
        total_bytes > 0 && pending == 0,
        codes::MEDIA_INTEGRITY_FAILED
    );
    prefix.finish()?;
    let mime = if markdown {
        "text/markdown"
    } else {
        "text/html"
    };
    Ok((mime.into(), None))
}

/// Validate a streamed note body file in fixed-size steps.
pub(super) fn validate_note_body_file(
    file: &PlainFile,
    markdown: bool,
) -> Result<(String, Option<u32>)> {
    ensure!(file.byte_length > 0, codes::MEDIA_INTEGRITY_FAILED);
    let mut reader = file.open()?;
    validate_note_body_reader(&mut reader, markdown)
}

pub(super) fn unsupported_code_for_reason(reason: Option<&str>) -> wechat_error::ErrorCode {
    match reason {
        Some("image_size_limit") => codes::IMAGE_SIZE_LIMIT,
        Some("media_key_missing") => codes::MEDIA_KEY_MISSING,
        Some("media_metadata_invalid") => codes::MEDIA_METADATA_INVALID,
        Some("media_metadata_unavailable") => codes::MEDIA_METADATA_UNAVAILABLE,
        _ => codes::UNSUPPORTED_MEDIA,
    }
}
