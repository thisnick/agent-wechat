//! Pictures, videos and files in a Favorites note (favorite type 18), as the
//! official note editor builds the HTML body and `<favitem>` XML.
//!
//! Each attachment lives in the HTML body as
//! `<div><object data-type="…" id="WeNote_N" name="WeNote_N" class="item item-"></object></div>`
//! (newly added attachments are numbered from `WeNote_1`, and a note whose last
//! block is an attachment ends with `<br/>`). In `<datalist>`, the body `.htm`
//! item comes first, followed by one text-abstract item (`datatype="1"`,
//! `htmlid="-1"`, omitted when the note has no non-empty text line), followed
//! by the media data items in body order.
//!
//! Each new file and thumbnail is checked with the fast-upload check (CGI 8756)
//! and uploaded to Favorites storage only on a miss: file type 10001 for
//! pictures, picture thumbnails and files, and 10002 for videos and video
//! thumbnails. Attachments carried over from an earlier saved version of a note
//! keep their stored `dataid`, `htmlid`, `datasourceid` and CDN fields and end
//! with `<dataitemsource/>`.
use super::super::{FavoriteSourceType, Writer, MAX_ID, MAX_XML};
use super::{
    FILE_DATA_TYPE, NOTE_BODY_FORMAT, NOTE_BODY_HTML_ID, NOTE_CONTROL_FLAGS, NOTE_TEXT_HTML_ID,
    NOTE_TYPE, TEXT_DATA_TYPE,
};
use crate::favorites::{FavoriteCdnFile, FavoriteFileType};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// `MM_FAV_DATA_TYPE` of a picture attachment in a note.
pub(super) const IMAGE_DATA_TYPE: u32 = 2;
/// `MM_FAV_DATA_TYPE` of a video attachment in a note.
pub(super) const VIDEO_DATA_TYPE: u32 = 4;

/// Most media attachments one note holds, as the official editor enforces.
pub const NOTE_MEDIA_LIMIT: usize = 30;
/// Most bytes of one attachment in a note, as the official editor enforces
/// (200 MiB). Files up to [`crate::favorites::FAVORITE_V4_THRESHOLD`] (25 MiB)
/// upload over `/uploadstorage`; larger files up to this limit stream over
/// `/uploadstoragev4` via [`crate::favorites::PreparedFavoriteSource`].
pub const NOTE_FILE_SIZE_LIMIT: u64 = 200 * 1024 * 1024;

/// An uploaded picture, video, recording or file in a note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteNoteMediaKind {
    /// A native Speex recording with its duration in milliseconds.
    Recording,
    /// A picture (`datatype="2"`, `data-type="2"`, CDN file type 10001).
    Image,
    /// A video (`datatype="4"`, `data-type="4"`, CDN file type 10002).
    Video,
    /// A file (`datatype="8"`, `data-type="8"`, CDN file type 10001).
    File,
}

impl FavoriteNoteMediaKind {
    /// The `MM_FAV_DATA_TYPE` number written in `<dataitem datatype>` and
    /// `<object data-type>`.
    pub fn data_type(self) -> u32 {
        match self {
            Self::Recording => 3,
            Self::Image => IMAGE_DATA_TYPE,
            Self::Video => VIDEO_DATA_TYPE,
            Self::File => FILE_DATA_TYPE,
        }
    }

    /// An attachment that the edit parser can reconstruct from a stored data item.
    pub fn from_data_type(code: u32) -> Option<Self> {
        match code {
            IMAGE_DATA_TYPE => Some(Self::Image),
            VIDEO_DATA_TYPE => Some(Self::Video),
            FILE_DATA_TYPE => Some(Self::File),
            _ => None,
        }
    }

    /// The Favorites CDN file type used to upload this kind's data and
    /// thumbnail files.
    pub fn file_type(self) -> FavoriteFileType {
        match self {
            Self::Recording | Self::Image | Self::File => FavoriteFileType::Image,
            Self::Video => FavoriteFileType::Video,
        }
    }
}

/// One picture, video or file attachment in a note, matching its `<dataitem>`
/// and `<object>` placeholder in the HTML body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteNoteMediaItem {
    /// Attachment kind (picture, video or file).
    pub kind: FavoriteNoteMediaKind,
    /// The data item's ID (`dataid`), from [`crate::favorites::favorite_data_id`],
    /// or the stored ID when carried over from an earlier saved version.
    pub data_id: String,
    /// The `htmlid` linking this data item to its `<object>` element in the
    /// HTML body (for example `WeNote_1`).
    pub html_id: String,
    /// The `datasourceid` attribute of the data item: the note's source ID for
    /// new items, or the stored value for carried-over items. When empty on a
    /// new item, the note's `source_id` is written; when empty on a
    /// carried-over item, the attribute is omitted.
    pub data_source_id: String,
    /// File extension without a leading dot (`<datafmt>`), such as `jpg`,
    /// `mp4` or `pdf`, or empty to leave `<datafmt>` out.
    pub format: String,
    /// Original file name (`<datatitle>`), or empty to leave it out.
    pub title: String,
    /// Human-readable file size (`<datadesc>`), such as `3.99KB`. When empty
    /// on a new item, [`favorite_note_size_desc`] of the main file's byte
    /// length is written; on a carried-over item, an empty value leaves
    /// `<datadesc>` out.
    pub desc: String,
    /// Video length in whole seconds (`<duration>`), or 0 to leave it out.
    /// Written only for videos.
    pub duration: u32,
    /// The main file on the Favorites CDN. Required to build the XML.
    pub data: Option<FavoriteCdnFile>,
    /// The thumbnail on the Favorites CDN, for a picture or video. Never
    /// written for a file attachment.
    pub thumb: Option<FavoriteCdnFile>,
    /// True when this item was carried over from an earlier saved version of
    /// the note, so `<dataitemsource/>` is written at the end of its
    /// `<dataitem>`, as the official editor does.
    pub carried_over: bool,
}

/// One ordered block in a note's body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FavoriteNotePart {
    /// One or more lines of text. Each non-empty line becomes `<p>{line}</p>`
    /// and each empty line becomes `<br/>`, as in [`super::favorite_note_html`].
    Text(String),
    /// Bold paragraphs.
    Bold {
        /// Plain text, with a new paragraph at each line break.
        text: String,
    },
    /// Highlighted paragraphs.
    Highlight {
        /// Plain text, with a new paragraph at each line break.
        text: String,
    },
    /// One list item per line.
    List {
        /// Newline-separated items, without list markers.
        text: String,
        /// Use numbers when true and bullets when false.
        ordered: bool,
    },
    /// A checkable task.
    Todo {
        /// Single-line task description.
        text: String,
        /// Initial completion state of the task.
        checked: bool,
    },
    /// A horizontal rule.
    Divider,
    /// A map pin. Coordinates are signed millionths of a degree.
    Location {
        /// Unique data item ID within the note.
        data_id: String,
        /// Anchor shared by the map object and its data item.
        html_id: String,
        /// Latitude from -90,000,000 through 90,000,000.
        latitude_e6: i32,
        /// Longitude from -180,000,000 through 180,000,000.
        longitude_e6: i32,
        /// Address displayed with the pin.
        label: String,
    },
    /// One picture, video or file attachment, rendered as
    /// `<div><object data-type="…" id="…" name="…" class="item item-"></object></div>`.
    Media(Box<FavoriteNoteMediaItem>),
}

/// Format a byte length as the official note editor writes `<datadesc>` on
/// media data items (`{n}B`, `{:.2}KB`, `{:.2}MB`, `{:.2}GB`).
pub fn favorite_note_size_desc(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;
    if bytes < KIB {
        format!("{bytes}B")
    } else if bytes < MIB {
        format!("{:.2}KB", bytes as f64 / KIB as f64)
    } else if bytes < GIB {
        format!("{:.2}MB", bytes as f64 / MIB as f64)
    } else {
        format!("{:.2}GB", bytes as f64 / GIB as f64)
    }
}

/// Choose the next unused `WeNote_N` HTML ID above every `WeNote_*` ID in
/// `used`, starting at `WeNote_1` when none exist yet (wrapping past `u64::MAX`
/// back to `WeNote_1`).
pub fn next_favorite_note_html_id<'a>(used: impl IntoIterator<Item = &'a str>) -> String {
    let mut existing = BTreeSet::new();
    let mut max_index: u64 = 0;
    for id in used {
        existing.insert(id);
        if let Some(index) = id
            .strip_prefix("WeNote_")
            .and_then(|suffix| suffix.parse::<u64>().ok())
        {
            max_index = max_index.max(index);
        }
    }
    let mut next = max_index.checked_add(1).unwrap_or(1);
    for _ in 0..=existing.len() {
        let candidate = format!("WeNote_{next}");
        if !existing.contains(candidate.as_str()) {
            return candidate;
        }
        next = next.checked_add(1).unwrap_or(1);
    }
    unreachable!("existing.len() + 1 distinct positive IDs cannot all be in existing")
}

/// Validate a media item's `html_id` so it cannot collide with the body or
/// text data items or break the `<object>` markup.
pub(super) fn check_media_html_id(html_id: &str) -> Result<()> {
    ensure!(
        !html_id.is_empty()
            && html_id.len() <= MAX_ID
            && !html_id.contains('\0')
            && html_id != NOTE_BODY_HTML_ID
            && html_id != NOTE_TEXT_HTML_ID,
        "Favorite note media HTML ID is invalid"
    );
    Ok(())
}

#[path = "favorites_note_render.rs"]
mod render;
pub use render::{favorite_note_parts_abstract, favorite_note_parts_html};

/// A note made in Favorites (favorite type 18) with text paragraphs and
/// optional picture, video or file attachments, as the official note editor
/// saves it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteRichNoteItem {
    /// Ordered text and media blocks that form the note's HTML body and
    /// `<datalist>`.
    pub parts: Vec<FavoriteNotePart>,
    /// The account's own ID (`<fromusr>`).
    pub own_username: String,
    /// The device ID, from [`super::favorite_note_device_id`] (`<deviceid>`),
    /// or empty to leave it out.
    pub device_id: String,
    /// The note's source ID, from [`super::favorite_note_source_id`]. New file
    /// data items carry it as their `datasourceid`.
    pub source_id: String,
    /// When the note was started, in Unix seconds (`<createtime>`).
    pub created_at: u32,
    /// The note's edit count (`<version>`): 1 when it is created.
    pub version: u32,
    /// The body file's data item ID, from [`crate::favorites::favorite_data_id`].
    pub body_data_id: String,
    /// The body file on the Favorites CDN. Required to build the XML.
    pub body: Option<FavoriteCdnFile>,
    /// The text abstract data item's ID, from
    /// [`crate::favorites::favorite_data_id`]. Required when the note has any
    /// non-empty text line.
    pub text_data_id: String,
}

impl FavoriteRichNoteItem {
    /// The favorite type (`MM_FAV_ITEM_TYPE`): note.
    pub fn item_type(&self) -> u32 {
        NOTE_TYPE
    }

    /// The source type: [`FavoriteSourceType::Note`].
    pub fn source_type(&self) -> FavoriteSourceType {
        FavoriteSourceType::Note
    }

    /// The note's HTML body fragment ([`favorite_note_parts_html`]).
    pub fn html(&self) -> Result<String> {
        favorite_note_parts_html(&self.parts)
    }

    /// Every media attachment in body order.
    pub fn media_items(&self) -> impl Iterator<Item = &FavoriteNoteMediaItem> {
        self.parts.iter().filter_map(|part| match part {
            FavoriteNotePart::Media(media) => Some(media.as_ref()),
            _ => None,
        })
    }

    /// Every media attachment in body order, mutably.
    pub fn media_items_mut(&mut self) -> impl Iterator<Item = &mut FavoriteNoteMediaItem> {
        self.parts.iter_mut().filter_map(|part| match part {
            FavoriteNotePart::Media(media) => Some(media.as_mut()),
            _ => None,
        })
    }

    /// The `<favitem>` XML the official editor sends when creating a note:
    /// control fields, device, source, body file, optional text abstract, and
    /// media data items in body order.
    pub fn xml(&self) -> Result<String> {
        self.xml_with_title_and_tags("", &[], &[])
    }

    /// The `<favitem>` XML with an optional `<title>` right after `<version>`
    /// and optional tag lists after `</datalist>`.
    pub(super) fn xml_with_title_and_tags(
        &self,
        title: &str,
        tags: &[String],
        tag_ids: &[u32],
    ) -> Result<String> {
        let (body, summary) = self.validate()?;
        let mut xml = Writer::default();
        xml.open("favitem", &[("type", &NOTE_TYPE.to_string())])?;
        xml.leaf("ctrlflag", NOTE_CONTROL_FLAGS)?;
        xml.leaf("version", &self.version.to_string())?;
        xml.optional("title", title)?;
        xml.optional("deviceid", &self.device_id)?;
        xml.open(
            "source",
            &[
                ("sourcetype", &self.source_type().code().to_string()),
                ("sourceid", &self.source_id),
            ],
        )?;
        xml.leaf("fromusr", &self.own_username)?;
        if self.created_at != 0 {
            xml.leaf("createtime", &self.created_at.to_string())?;
        }
        xml.close("source");
        xml.open("datalist", &[])?;
        write_body_item(&mut xml, &self.body_data_id, &self.source_id, body)?;
        if !summary.is_empty() {
            xml.open(
                "dataitem",
                &[
                    ("datatype", &TEXT_DATA_TYPE.to_string()),
                    ("dataid", &self.text_data_id),
                    ("htmlid", NOTE_TEXT_HTML_ID),
                ],
            )?;
            xml.leaf("datadesc", &summary)?;
            xml.close("dataitem");
        }
        for part in &self.parts {
            match part {
                FavoriteNotePart::Media(media) => {
                    write_media_item(&mut xml, media, &self.source_id)?
                }
                FavoriteNotePart::Location {
                    data_id,
                    html_id,
                    latitude_e6,
                    longitude_e6,
                    label,
                } => {
                    xml.open(
                        "dataitem",
                        &[("datatype", "6"), ("dataid", data_id), ("htmlid", html_id)],
                    )?;
                    super::super::location_xml(
                        &mut xml,
                        &crate::favorites::FavoriteLocationContent {
                            latitude: f64::from(*latitude_e6) / 1e6,
                            longitude: f64::from(*longitude_e6) / 1e6,
                            scale: 15,
                            label: label.clone(),
                            ..Default::default()
                        },
                    )?;
                    xml.close("dataitem");
                }
                _ => {}
            }
        }
        xml.close("datalist");
        write_tags(&mut xml, tags, tag_ids)?;
        xml.close("favitem");
        ensure!(xml.0.len() <= MAX_XML, "Favorite XML exceeds limit");
        Ok(xml.0)
    }

    fn validate(&self) -> Result<(&FavoriteCdnFile, String)> {
        for (value, what) in [
            (&self.own_username, "source user"),
            (&self.source_id, "source ID"),
            (&self.body_data_id, "body data ID"),
        ] {
            ensure!(
                !value.is_empty() && value.len() <= MAX_ID,
                "Favorite note {what} is empty or too long"
            );
        }
        ensure!(
            self.device_id.len() <= MAX_ID,
            "Favorite device ID is too long"
        );
        ensure!(self.version != 0, "Favorite note version is 0");
        let html = self.html()?;
        let body = self
            .body
            .as_ref()
            .context("Favorite note body is not uploaded")?;
        ensure!(
            body.digest.size as usize == html.len(),
            "Favorite note body does not match its parts"
        );
        let summary = favorite_note_parts_abstract(&self.parts);
        let mut data_ids = BTreeSet::from([self.body_data_id.as_str()]);
        if !summary.is_empty() {
            ensure!(
                !self.text_data_id.is_empty() && self.text_data_id.len() <= MAX_ID,
                "Favorite note text data ID is empty or too long"
            );
            ensure!(
                data_ids.insert(self.text_data_id.as_str()),
                "Favorite note data ID is repeated"
            );
        }
        let mut html_ids = BTreeSet::new();
        let mut media_count = 0usize;
        for part in &self.parts {
            match part {
                FavoriteNotePart::Media(media) => {
                    validate_media_item(media, &mut data_ids, &mut html_ids)?
                }
                FavoriteNotePart::Location {
                    data_id,
                    html_id,
                    latitude_e6,
                    longitude_e6,
                    ..
                } => {
                    check_media_html_id(html_id)?;
                    ensure!(
                        !data_id.is_empty()
                            && data_id.len() <= MAX_ID
                            && data_ids.insert(data_id)
                            && html_ids.insert(html_id),
                        "Invalid location IDs"
                    );
                    ensure!(
                        latitude_e6.unsigned_abs() <= 90_000_000
                            && longitude_e6.unsigned_abs() <= 180_000_000,
                        "Invalid note coordinates"
                    );
                }
                _ => continue,
            }
            media_count += 1;
            ensure!(
                media_count <= NOTE_MEDIA_LIMIT,
                "Favorite note exceeds {NOTE_MEDIA_LIMIT} attachments"
            );
        }
        ensure!(
            !summary.is_empty() || media_count > 0,
            "Favorite note has no text or attachments"
        );
        Ok((body, summary))
    }
}

fn validate_media_item<'a>(
    media: &'a FavoriteNoteMediaItem,
    data_ids: &mut BTreeSet<&'a str>,
    html_ids: &mut BTreeSet<&'a str>,
) -> Result<()> {
    ensure!(
        !media.data_id.is_empty() && media.data_id.len() <= MAX_ID,
        "Favorite note media data ID is empty or too long"
    );
    ensure!(
        data_ids.insert(media.data_id.as_str()),
        "Favorite note data ID is repeated"
    );
    check_media_html_id(&media.html_id)?;
    ensure!(
        html_ids.insert(media.html_id.as_str()),
        "Favorite note media HTML ID is repeated"
    );
    ensure!(
        media.data_source_id.len() <= MAX_ID,
        "Favorite note media source ID is too long"
    );
    let data = media
        .data
        .as_ref()
        .context("Favorite note media file is not uploaded")?;
    ensure!(
        !data.url.is_empty() && !data.key.is_empty() && data.digest.size != 0,
        "Favorite note media file is incomplete"
    );
    if media.kind == FavoriteNoteMediaKind::Recording {
        ensure!(
            media.format == "speex" && media.duration > 0 && media.thumb.is_none(),
            "Invalid note recording"
        );
    } else if media.kind == FavoriteNoteMediaKind::File {
        ensure!(
            media.thumb.is_none() && media.duration == 0,
            "Favorite note file cannot carry a thumbnail or duration"
        );
    } else if media.kind == FavoriteNoteMediaKind::Image {
        ensure!(
            media.duration == 0,
            "Favorite note image cannot carry a duration"
        );
    }
    if let Some(thumb) = &media.thumb {
        ensure!(
            !thumb.url.is_empty() && !thumb.key.is_empty() && thumb.digest.size != 0,
            "Favorite note media thumbnail is incomplete"
        );
    }
    Ok(())
}

fn write_body_item(
    xml: &mut Writer,
    body_data_id: &str,
    source_id: &str,
    body: &FavoriteCdnFile,
) -> Result<()> {
    xml.open(
        "dataitem",
        &[
            ("datatype", &FILE_DATA_TYPE.to_string()),
            ("dataid", body_data_id),
            ("datasourceid", source_id),
            ("htmlid", NOTE_BODY_HTML_ID),
        ],
    )?;
    let size = body.digest.size.to_string();
    xml.leaf("datafmt", NOTE_BODY_FORMAT)?;
    xml.leaf("datatitle", &format!("{body_data_id}{NOTE_BODY_FORMAT}"))?;
    xml.leaf("datadesc", &format!("{size}B"))?;
    xml.optional("cdn_dataurl", &body.url)?;
    xml.optional("cdn_datakey", &body.key)?;
    xml.optional("head256md5", &body.digest.head256md5)?;
    xml.optional("fullmd5", &body.digest.full_md5)?;
    xml.leaf("fullsize", &size)?;
    xml.close("dataitem");
    Ok(())
}

fn write_media_item(
    xml: &mut Writer,
    media: &FavoriteNoteMediaItem,
    source_id: &str,
) -> Result<()> {
    let data = media
        .data
        .as_ref()
        .context("Favorite note media file is not uploaded")?;
    let thumb = media.thumb.as_ref();
    let data_source_id = if !media.data_source_id.is_empty() {
        media.data_source_id.as_str()
    } else if media.carried_over {
        ""
    } else {
        source_id
    };
    let desc = if !media.desc.is_empty() {
        media.desc.clone()
    } else if media.carried_over {
        String::new()
    } else {
        favorite_note_size_desc(u64::from(data.digest.size))
    };
    let number = |value: u32| {
        if value == 0 {
            String::new()
        } else {
            value.to_string()
        }
    };
    let text = |value: Option<&str>| value.unwrap_or_default().to_owned();
    xml.open(
        "dataitem",
        &[
            ("datatype", &media.kind.data_type().to_string()),
            ("dataid", &media.data_id),
            ("datasourceid", data_source_id),
            ("htmlid", &media.html_id),
        ],
    )?;
    xml.optional("datafmt", &media.format)?;
    xml.optional("datatitle", &media.title)?;
    xml.optional("datadesc", &desc)?;
    xml.optional("thumbfullsize", &number(thumb.map_or(0, |t| t.digest.size)))?;
    xml.optional("cdn_dataurl", &data.url)?;
    xml.optional("cdn_datakey", &data.key)?;
    xml.optional("cdn_thumburl", &text(thumb.map(|t| t.url.as_str())))?;
    xml.optional("cdn_thumbkey", &text(thumb.map(|t| t.key.as_str())))?;
    xml.optional("head256md5", &data.digest.head256md5)?;
    xml.optional("fullmd5", &data.digest.full_md5)?;
    xml.optional(
        "thumbhead256md5",
        &text(thumb.map(|t| t.digest.head256md5.as_str())),
    )?;
    xml.optional(
        "thumbfullmd5",
        &text(thumb.map(|t| t.digest.full_md5.as_str())),
    )?;
    xml.optional("fullsize", &number(data.digest.size))?;
    if matches!(
        media.kind,
        FavoriteNoteMediaKind::Video | FavoriteNoteMediaKind::Recording
    ) {
        xml.optional("duration", &number(media.duration))?;
    }
    if media.carried_over {
        xml.empty("dataitemsource", &[])?;
    }
    xml.close("dataitem");
    Ok(())
}

fn write_tags(xml: &mut Writer, tags: &[String], tag_ids: &[u32]) -> Result<()> {
    if !tags.is_empty() {
        xml.open("taglist", &[])?;
        for tag in tags {
            xml.leaf("tag", tag)?;
        }
        xml.close("taglist");
    }
    if !tag_ids.is_empty() {
        xml.open("tagidlist", &[])?;
        for tag in tag_ids {
            xml.leaf("tagid", &tag.to_string())?;
        }
        xml.close("tagidlist");
    }
    Ok(())
}

/// Strictly parse one stored media `<dataitem>` (`datatype` 2, 4 or 8) that can
/// be carried over verbatim on edit. Returns `None` if any attribute or child
/// element is unmodeled, repeated, malformed, or incomplete so edits refuse
/// rather than silently dropping fields.
pub(super) fn parse_stored_media_item(
    item: roxmltree::Node<'_, '_>,
) -> Option<FavoriteNoteMediaItem> {
    for attr in item.attributes() {
        if !matches!(
            attr.name(),
            "datatype" | "dataid" | "datasourceid" | "htmlid"
        ) {
            return None;
        }
    }
    let kind = FavoriteNoteMediaKind::from_data_type(
        item.attribute("datatype")?.trim().parse::<u32>().ok()?,
    )?;
    let data_id = item.attribute("dataid").unwrap_or_default().to_owned();
    let html_id = item.attribute("htmlid").unwrap_or_default().to_owned();
    let data_source_id = item
        .attribute("datasourceid")
        .unwrap_or_default()
        .to_owned();
    if data_id.is_empty()
        || data_id.len() > MAX_ID
        || data_source_id.len() > MAX_ID
        || check_media_html_id(&html_id).is_err()
    {
        return None;
    }
    let mut fields = ParsedMediaFields::default();
    for child in item.children().filter(|node| node.is_element()) {
        fields.read_child(child, kind)?;
    }
    fields.finish(kind, data_id, html_id, data_source_id)
}

#[derive(Default)]
struct ParsedMediaFields {
    format: Option<String>,
    title: Option<String>,
    desc: Option<String>,
    data_url: Option<String>,
    data_key: Option<String>,
    head256md5: Option<String>,
    full_md5: Option<String>,
    full_size: Option<u32>,
    thumb_url: Option<String>,
    thumb_key: Option<String>,
    thumb_head256md5: Option<String>,
    thumb_full_md5: Option<String>,
    thumb_full_size: Option<u32>,
    duration: Option<u32>,
    saw_source: bool,
}

impl ParsedMediaFields {
    fn set_text(slot: &mut Option<String>, node: roxmltree::Node<'_, '_>) -> Option<()> {
        if slot.is_some() {
            return None;
        }
        let value = crate::xml_read::leaf(node)?;
        if value.len() > MAX_ID {
            return None;
        }
        *slot = Some(value);
        Some(())
    }

    fn set_u32(slot: &mut Option<u32>, node: roxmltree::Node<'_, '_>) -> Option<()> {
        if slot.is_some() {
            return None;
        }
        let value = crate::xml_read::leaf(node)?;
        *slot = Some(value.trim().parse::<u32>().ok()?);
        Some(())
    }

    fn read_child(
        &mut self,
        child: roxmltree::Node<'_, '_>,
        kind: FavoriteNoteMediaKind,
    ) -> Option<()> {
        if child.attributes().len() != 0 {
            return None;
        }
        match child.tag_name().name() {
            "datafmt" => Self::set_text(&mut self.format, child),
            "datatitle" => Self::set_text(&mut self.title, child),
            "datadesc" => Self::set_text(&mut self.desc, child),
            "cdn_dataurl" => Self::set_text(&mut self.data_url, child),
            "cdn_datakey" => Self::set_text(&mut self.data_key, child),
            "head256md5" => Self::set_text(&mut self.head256md5, child),
            "fullmd5" => Self::set_text(&mut self.full_md5, child),
            "fullsize" => Self::set_u32(&mut self.full_size, child),
            "cdn_thumburl" if kind != FavoriteNoteMediaKind::File => {
                Self::set_text(&mut self.thumb_url, child)
            }
            "cdn_thumbkey" if kind != FavoriteNoteMediaKind::File => {
                Self::set_text(&mut self.thumb_key, child)
            }
            "thumbhead256md5" if kind != FavoriteNoteMediaKind::File => {
                Self::set_text(&mut self.thumb_head256md5, child)
            }
            "thumbfullmd5" if kind != FavoriteNoteMediaKind::File => {
                Self::set_text(&mut self.thumb_full_md5, child)
            }
            "thumbfullsize" if kind != FavoriteNoteMediaKind::File => {
                Self::set_u32(&mut self.thumb_full_size, child)
            }
            "duration" if kind == FavoriteNoteMediaKind::Video => {
                Self::set_u32(&mut self.duration, child)
            }
            "dataitemsource" => {
                if self.saw_source
                    || child.children().any(|node| node.is_element())
                    || !child
                        .children()
                        .filter_map(|node| node.text())
                        .all(|text| text.trim().is_empty())
                {
                    return None;
                }
                self.saw_source = true;
                Some(())
            }
            _ => None,
        }
    }

    fn finish(
        self,
        kind: FavoriteNoteMediaKind,
        data_id: String,
        html_id: String,
        data_source_id: String,
    ) -> Option<FavoriteNoteMediaItem> {
        let data_url = self.data_url.filter(|s| !s.is_empty())?;
        let data_key = self.data_key.filter(|s| !s.is_empty())?;
        let full_size = self.full_size.filter(|&n| n > 0)?;
        let data = FavoriteCdnFile {
            url: data_url,
            key: data_key,
            digest: crate::favorites::FavoriteFileDigest {
                head256md5: self.head256md5.unwrap_or_default(),
                full_md5: self.full_md5.unwrap_or_default(),
                size: full_size,
            },
        };
        let has_any_thumb = self.thumb_url.is_some()
            || self.thumb_key.is_some()
            || self.thumb_head256md5.is_some()
            || self.thumb_full_md5.is_some()
            || self.thumb_full_size.is_some();
        let thumb = if has_any_thumb {
            Some(FavoriteCdnFile {
                url: self.thumb_url.filter(|s| !s.is_empty())?,
                key: self.thumb_key.filter(|s| !s.is_empty())?,
                digest: crate::favorites::FavoriteFileDigest {
                    head256md5: self.thumb_head256md5.unwrap_or_default(),
                    full_md5: self.thumb_full_md5.unwrap_or_default(),
                    size: self.thumb_full_size.filter(|&n| n > 0)?,
                },
            })
        } else {
            None
        };
        Some(FavoriteNoteMediaItem {
            kind,
            data_id,
            html_id,
            data_source_id,
            format: self.format.unwrap_or_default(),
            title: self.title.unwrap_or_default(),
            desc: self.desc.unwrap_or_default(),
            duration: self.duration.unwrap_or(0),
            data: Some(data),
            thumb,
            carried_over: true,
        })
    }
}

#[cfg(test)]
#[path = "favorites_note_media_tests.rs"]
mod tests;
