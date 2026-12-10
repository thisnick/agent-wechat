//! Editing a note's text, as the official client's note editor saves an
//! edit: the whole `<favitem>` XML of the edited note is sent with the
//! modify request (CGI 426 `modfavitem`) in its replace-object form.
//!
//! The edited note keeps the stored note's source (source ID, account and
//! creation time) and tags, names this device in `<deviceid>`, counts one
//! more `<version>`, and gets a new body file and a new text data item, each
//! with a new data ID, as every save in the official editor does. Read the
//! stored note with [`parse_favorite_note`] and build the edit with
//! [`FavoriteStoredNote::edit`]; the body file goes to the Favorites CDN
//! like a new note's before the request is sent through
//! [`crate::NativeClient::favorites_edit`].
//!
//! The server keeps a version per favorite: an edit whose `<version>` is not
//! one more than the server's is refused with [`EDIT_VERSION_CONFLICT`], and
//! the reply carries the server's copy and the device that saved it. When
//! that copy is this edit (the same device, version and body file, after a
//! reply to the same edit was lost), the official client counts the edit as
//! applied; see [`FavoriteEditReply::is_own_edit`].
use super::super::{bits32, MAX_ID, MAX_XML};
use super::{
    FavoriteNoteItem, FavoriteNoteMediaItem, FavoriteNotePart, FavoriteRichNoteItem,
    NOTE_BODY_FORMAT, NOTE_BODY_HTML_ID,
};
use crate::{protobuf as p, wire, AccountState};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Service code of an edit the server refused because the favorite changed
/// since the version the edit was made from: its `<version>` is not one more
/// than the server's. The reply carries the server's copy
/// ([`FavoriteEditReply::xml`]) and the device that saved it.
pub const EDIT_VERSION_CONFLICT: i32 = -435;
/// English prefix the official client writes on a conflict-copy note's
/// `<title>`, directly before `({year}-{month}-{day})` and any existing
/// `<title>`.
pub const CONFLICT_NOTE_TITLE_PREFIX: &str = "Conflicting edit";

/// `ModFavIndex` key of the whole-object replacement.
const OBJECT_INDEX: u64 = 1;
/// `MM_FAV_DATA_TYPE` of a note's body file and text data items.
const FILE_DATA_TYPE: &str = "8";
const TEXT_DATA_TYPE: &str = "1";
/// The `htmlid` of a note's text data item.
const TEXT_HTML_ID: &str = "-1";
/// Most CDN file IDs one reply may name.
const MAX_FAILED_FILES: usize = 1024;
/// Most tags one stored note may carry.
const MAX_TAGS: usize = 1024;

/// Format a conflict-copy note's `<title>`, as the official client builds it:
/// [`CONFLICT_NOTE_TITLE_PREFIX`] followed immediately by `({year}-{month}-{day})`
/// with unpadded month and day, followed immediately by `original_title`.
pub fn favorite_note_conflict_title(
    original_title: &str,
    year: i32,
    month: u32,
    day: u32,
) -> Result<String> {
    ensure!(
        year > 0 && (1..=12).contains(&month) && (1..=31).contains(&day),
        "Invalid date for conflict note title"
    );
    let title = format!("{CONFLICT_NOTE_TITLE_PREFIX}({year}-{month}-{day}){original_title}");
    ensure!(
        title.len() <= MAX_XML,
        "Favorite conflict title is too long"
    );
    Ok(title)
}

/// The reply to an edit (CGI 426 with the replace-object index).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteEditReply {
    /// The server's result: 0 when it stored the edit.
    pub ret: i32,
    /// The favorite's XML as the server holds it: the edit when it was
    /// stored, the server's copy after [`EDIT_VERSION_CONFLICT`]. Empty when
    /// the reply has none.
    pub xml: String,
    /// New server sequence of the favorite, or 0.
    pub update_seq: u32,
    /// The favorite's time as the server stored it, or 0.
    pub update_time: u32,
    /// The device ID of the device that saved the server's copy, in the form
    /// of `<deviceid>`, or empty.
    pub device_id: String,
    /// CDN file IDs the server did not find, when it refused the edit for
    /// that reason (-399); empty means all of them.
    pub failed_file_ids: Vec<String>,
    /// The complete reply.
    pub raw: Vec<u8>,
}

impl FavoriteEditReply {
    /// True when the server stored the edit.
    pub fn applied(&self) -> bool {
        self.ret == 0
    }

    /// True when the server refused the edit with [`EDIT_VERSION_CONFLICT`]
    /// but its copy is this edit: saved by `device_id` with `version`, the
    /// body data item's `body_data_id`, and `body_full_md5` where `<fullmd5>`
    /// is present on the server copy's body data item. The official client
    /// counts such a reply as applied (an earlier attempt of the same edit
    /// whose reply was lost).
    pub fn is_own_edit(
        &self,
        device_id: &str,
        version: u32,
        body_data_id: &str,
        body_full_md5: &str,
    ) -> bool {
        self.ret == EDIT_VERSION_CONFLICT
            && !device_id.is_empty()
            && self.device_id == device_id
            && parse_favorite_note(&self.xml).is_ok_and(|note| {
                note.matches_edit(device_id, version, body_data_id, body_full_md5)
            })
    }
}

/// An edited note of plain text ready to upload its body and send: the new
/// note together with the tags carried over from the stored note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteNoteEdit {
    /// The edited note: its source, device, incremented version, new text,
    /// new data IDs and uploaded body file.
    pub item: FavoriteNoteItem,
    /// Names of the note's tags (`<taglist>`), carried over from the stored
    /// note.
    pub tags: Vec<String>,
    /// IDs of the note's tags (`<tagidlist>`), carried over with
    /// [`Self::tags`].
    pub tag_ids: Vec<u32>,
}

impl FavoriteNoteEdit {
    /// The `<favitem>` XML the official editor sends for an edit: the note's
    /// elements followed by its tag lists when non-empty. There is no
    /// `<title>` or `<desc>`, and none of the elements the server adds to its
    /// copy.
    pub fn xml(&self) -> Result<String> {
        self.item
            .xml_with_title_and_tags("", &self.tags, &self.tag_ids)
    }

    /// Build a conflict copy of this edit, as the official client does after a
    /// true [`EDIT_VERSION_CONFLICT`]: keeps the edited text, uploaded body
    /// file, data IDs, device ID, creation time and tags, rolls `<version>`
    /// back by one (at least 1), sets the fresh `source_id`, and sets
    /// `<title>` to `title` (from [`favorite_note_conflict_title`]). Refuses a
    /// `source_id` that is empty, too long, or equal to the edited note's own
    /// `source_id`.
    pub fn conflict_copy(&self, source_id: &str, title: &str) -> Result<FavoriteNoteConflictCopy> {
        ensure!(
            !source_id.is_empty() && source_id.len() <= MAX_ID,
            "Favorite conflict copy source ID is empty or too long"
        );
        ensure!(
            source_id != self.item.source_id,
            "Favorite conflict copy source ID must differ from the original note"
        );
        ensure!(
            !title.is_empty() && title.len() <= MAX_XML,
            "Favorite conflict copy title is empty or too long"
        );
        let mut item = self.item.clone();
        item.source_id = source_id.to_owned();
        item.version = item.version.saturating_sub(1).max(1);
        Ok(FavoriteNoteConflictCopy {
            item,
            title: title.to_owned(),
            tags: self.tags.clone(),
            tag_ids: self.tag_ids.clone(),
        })
    }
}

/// A conflict copy of an edited plain-text note, ready to be sent with CGI 401
/// as a new note after a true [`EDIT_VERSION_CONFLICT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteNoteConflictCopy {
    /// The conflict copy's note fields: edited text, uploaded body file,
    /// data IDs, device ID, fresh random source ID, original creation time,
    /// and rolled-back pre-edit version.
    pub item: FavoriteNoteItem,
    /// The conflict copy's `<title>`, from [`favorite_note_conflict_title`].
    pub title: String,
    /// Names of the note's tags (`<taglist>`), kept from the edited note.
    pub tags: Vec<String>,
    /// IDs of the note's tags (`<tagidlist>`), kept with [`Self::tags`].
    pub tag_ids: Vec<u32>,
}

impl FavoriteNoteConflictCopy {
    /// The `<favitem>` XML the official client writes for a conflict copy:
    /// `<ctrlflag>`, `<version>`, `<title>`, `<deviceid>`, `<source>`,
    /// `<datalist>` and optional tag lists.
    pub fn xml(&self) -> Result<String> {
        ensure!(
            !self.title.is_empty(),
            "Favorite conflict copy title is empty"
        );
        self.item
            .xml_with_title_and_tags(&self.title, &self.tags, &self.tag_ids)
    }
}

/// An edited note with text and optional media attachments ready to upload its
/// body and new files and send with CGI 426.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteRichNoteEdit {
    /// The edited note: its source, device, incremented version, ordered text
    /// and media parts, new body/text data IDs and uploaded files.
    pub item: FavoriteRichNoteItem,
    /// Names of the note's tags (`<taglist>`), carried over from the stored
    /// note.
    pub tags: Vec<String>,
    /// IDs of the note's tags (`<tagidlist>`), carried over with
    /// [`Self::tags`].
    pub tag_ids: Vec<u32>,
}

impl FavoriteRichNoteEdit {
    /// The `<favitem>` XML the official editor sends for an edit: the note's
    /// elements and data items followed by its tag lists when non-empty.
    pub fn xml(&self) -> Result<String> {
        self.item
            .xml_with_title_and_tags("", &self.tags, &self.tag_ids)
    }

    /// Build a conflict copy of this edit, as the official client does after a
    /// true [`EDIT_VERSION_CONFLICT`]: keeps the edited parts, uploaded body
    /// and media CDN files (including carried-over items), data IDs, device ID,
    /// creation time and tags, rolls `<version>` back by one (at least 1),
    /// assigns the fresh `source_id`, and sets `<title>` to `title` (from
    /// [`favorite_note_conflict_title`]).
    pub fn conflict_copy(
        &self,
        source_id: &str,
        title: &str,
    ) -> Result<FavoriteRichNoteConflictCopy> {
        ensure!(
            !source_id.is_empty() && source_id.len() <= MAX_ID,
            "Favorite conflict copy source ID is empty or too long"
        );
        ensure!(
            source_id != self.item.source_id,
            "Favorite conflict copy source ID must differ from the original note"
        );
        ensure!(
            !title.is_empty() && title.len() <= MAX_XML,
            "Favorite conflict copy title is empty or too long"
        );
        let mut item = self.item.clone();
        item.source_id = source_id.to_owned();
        for media in item.media_items_mut() {
            if !media.carried_over {
                media.data_source_id = source_id.to_owned();
            }
        }
        item.version = item.version.saturating_sub(1).max(1);
        Ok(FavoriteRichNoteConflictCopy {
            item,
            title: title.to_owned(),
            tags: self.tags.clone(),
            tag_ids: self.tag_ids.clone(),
        })
    }
}

/// A conflict copy of an edited rich note, ready to be sent with CGI 401 as a
/// new note after a true [`EDIT_VERSION_CONFLICT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteRichNoteConflictCopy {
    /// The conflict copy's note fields: ordered text and media parts, uploaded
    /// files, device ID, fresh random source ID, original creation time and
    /// rolled-back pre-edit version.
    pub item: FavoriteRichNoteItem,
    /// The conflict copy's `<title>`, from [`favorite_note_conflict_title`].
    pub title: String,
    /// Names of the note's tags (`<taglist>`), kept from the edited note.
    pub tags: Vec<String>,
    /// IDs of the note's tags (`<tagidlist>`), kept with [`Self::tags`].
    pub tag_ids: Vec<u32>,
}

impl FavoriteRichNoteConflictCopy {
    /// The `<favitem>` XML the official client writes for a conflict copy:
    /// `<ctrlflag>`, `<version>`, `<title>`, `<deviceid>`, `<source>`,
    /// `<datalist>` and optional tag lists.
    pub fn xml(&self) -> Result<String> {
        ensure!(
            !self.title.is_empty(),
            "Favorite conflict copy title is empty"
        );
        self.item
            .xml_with_title_and_tags(&self.title, &self.tags, &self.tag_ids)
    }
}

/// The fields of a stored note an edit keeps or checks, from
/// [`parse_favorite_note`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FavoriteStoredNote {
    /// `<ctrlflag>`.
    pub control_flags: String,
    /// `<version>`: how many times the note was saved.
    pub version: u32,
    /// `<title>`, or empty.
    pub title: String,
    /// `<deviceid>` of the device that saved it last, or empty.
    pub device_id: String,
    /// `<source sourceid>`.
    pub source_id: String,
    /// `<source sourcetype>` as written, or empty.
    pub source_type: String,
    /// `<source><fromusr>`.
    pub own_username: String,
    /// `<source><createtime>`, or 0.
    pub created_at: u32,
    /// Body file data items (`datatype="8" htmlid="WeNoteHtmlFile"`).
    pub body_items: usize,
    /// `<datafmt>` of the body file data item when there is one (such as
    /// `.htm`), or empty.
    pub body_format: String,
    /// `dataid` of the body file data item when there is exactly one, or
    /// empty.
    pub body_data_id: String,
    /// `<fullmd5>` of the body file data item when there is exactly one and
    /// it carries one, or empty.
    pub body_full_md5: String,
    /// Text data items (`datatype="1" htmlid="-1"`).
    pub text_items: usize,
    /// Every other data item: a picture, video, file or other attachment.
    pub media_items: usize,
    /// Rebuildable picture, video and file attachments in `<datalist>` order,
    /// each marked `carried_over = true` with its stored IDs and CDN fields.
    pub media: Vec<FavoriteNoteMediaItem>,
    /// Count of non-body, non-text data items that cannot be rebuilt verbatim
    /// (for example voice notes, locations, incomplete CDN fields, or
    /// unmodeled elements such as a non-empty `<dataitemsource>`).
    pub unsupported_media_items: usize,
    /// `<taglist><tag>` names, in order.
    pub tags: Vec<String>,
    /// `<tagidlist><tagid>` values, in order.
    pub tag_ids: Vec<u32>,
    /// Elements and source fields an edit of plain text would not carry
    /// over, such as `<desc>`, by name.
    pub other_fields: Vec<String>,
}

impl FavoriteStoredNote {
    /// True when the note holds plain text only: one body file, at most one
    /// text data item, no attachment, no `<title>`, and nothing [`Self::edit`]
    /// would drop.
    pub fn is_plain_text(&self) -> bool {
        self.body_items == 1
            && (self.body_format.is_empty()
                || self.body_format.eq_ignore_ascii_case(NOTE_BODY_FORMAT))
            && self.text_items <= 1
            && self.media_items == 0
            && self.title.is_empty()
            && self.other_fields.is_empty()
            && self.control_flags == super::NOTE_CONTROL_FLAGS
            && self.source_type == "6"
            && !self.source_id.is_empty()
            && !self.own_username.is_empty()
    }

    /// True when this stored note can be edited verbatim without dropping
    /// fields: plain text or rebuildable pictures, videos and files with
    /// complete CDN metadata, one `.htm` body file, at most one text abstract,
    /// no `<title>`, and no unmodeled fields or attachments.
    pub fn is_editable(&self) -> bool {
        self.body_items == 1
            && (self.body_format.is_empty()
                || self.body_format.eq_ignore_ascii_case(NOTE_BODY_FORMAT))
            && self.text_items <= 1
            && self.unsupported_media_items == 0
            && self.title.is_empty()
            && self.other_fields.is_empty()
            && self.control_flags == super::NOTE_CONTROL_FLAGS
            && self.source_type == "6"
            && !self.source_id.is_empty()
            && !self.own_username.is_empty()
    }

    /// True when this stored note is the edit identified by `device_id`,
    /// `version`, `body_data_id` and `body_full_md5`: saved by that device at
    /// that version with one body data item having `body_data_id`, and
    /// matching `body_full_md5` whenever `<fullmd5>` is present on that body
    /// data item.
    pub fn matches_edit(
        &self,
        device_id: &str,
        version: u32,
        body_data_id: &str,
        body_full_md5: &str,
    ) -> bool {
        !device_id.is_empty()
            && !body_data_id.is_empty()
            && self.device_id == device_id
            && self.version == version
            && self.body_items == 1
            && self.body_data_id == body_data_id
            && (self.body_full_md5.is_empty() || self.body_full_md5 == body_full_md5)
    }

    /// The edited note: this note's source and tags, `device_id` (from
    /// [`super::favorite_note_device_id`]), one more version, and the new
    /// text with the new data IDs of its body file and text data item (from
    /// [`crate::favorites::favorite_data_id`]). Its body file must be uploaded before
    /// its XML can be built.
    pub fn edit(
        &self,
        text: &str,
        device_id: &str,
        body_data_id: &str,
        text_data_id: &str,
    ) -> Result<FavoriteNoteEdit> {
        ensure!(self.is_plain_text(), "Favorite note is not plain text");
        Ok(FavoriteNoteEdit {
            item: FavoriteNoteItem {
                text: text.to_owned(),
                own_username: self.own_username.clone(),
                device_id: device_id.to_owned(),
                source_id: self.source_id.clone(),
                created_at: self.created_at,
                version: self
                    .version
                    .checked_add(1)
                    .context("Favorite note version overflows")?,
                body_data_id: body_data_id.to_owned(),
                body: None,
                text_data_id: text_data_id.to_owned(),
            },
            tags: self.tags.clone(),
            tag_ids: self.tag_ids.clone(),
        })
    }

    /// Build an edit with arbitrary ordered `parts` (text, carried-over items
    /// from [`Self::media`], and newly added media items), keeping this note's
    /// source and tags and incrementing `<version>`.
    pub fn edit_parts(
        &self,
        parts: Vec<FavoriteNotePart>,
        device_id: &str,
        body_data_id: &str,
        text_data_id: &str,
    ) -> Result<FavoriteRichNoteEdit> {
        ensure!(self.is_editable(), "Favorite note cannot be edited");
        Ok(FavoriteRichNoteEdit {
            item: FavoriteRichNoteItem {
                parts,
                own_username: self.own_username.clone(),
                device_id: device_id.to_owned(),
                source_id: self.source_id.clone(),
                created_at: self.created_at,
                version: self
                    .version
                    .checked_add(1)
                    .context("Favorite note version overflows")?,
                body_data_id: body_data_id.to_owned(),
                body: None,
                text_data_id: text_data_id.to_owned(),
            },
            tags: self.tags.clone(),
            tag_ids: self.tag_ids.clone(),
        })
    }

    /// Build an edit that replaces the note's text with `text` and keeps every
    /// rebuildable stored media attachment after the text with
    /// `carried_over = true` (`<dataitemsource/>`).
    pub fn edit_text_keeping_media(
        &self,
        text: &str,
        device_id: &str,
        body_data_id: &str,
        text_data_id: &str,
    ) -> Result<FavoriteRichNoteEdit> {
        let mut parts = Vec::with_capacity(1 + self.media.len());
        parts.push(FavoriteNotePart::Text(text.to_owned()));
        for item in &self.media {
            let mut carried = item.clone();
            carried.carried_over = true;
            parts.push(FavoriteNotePart::Media(Box::new(carried)));
        }
        self.edit_parts(parts, device_id, body_data_id, text_data_id)
    }
}

/// Read the fields of a note's `<favitem>` XML that an edit keeps or checks.
/// The server's copy and the client's are both read: the elements the server
/// adds (`<startype>`, `<starbizkey>`, `<recommendtaglist>` and empty tag
/// lists) are ignored. Fails when the XML does not parse or is not a note
/// (`type="18"`).
pub fn parse_favorite_note(xml: &str) -> Result<FavoriteStoredNote> {
    ensure!(xml.len() <= MAX_XML, "Favorite XML exceeds limit");
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100_000,
            ..Default::default()
        },
    )
    .context("Favorite XML does not parse")?;
    let root = doc.root_element();
    ensure!(
        root.has_tag_name("favitem") && root.attribute("type") == Some("18"),
        "Favorite is not a note"
    );
    let mut note = FavoriteStoredNote::default();
    let text = |node: roxmltree::Node<'_, '_>| -> Result<String> {
        crate::xml_read::leaf(node).context("Favorite XML element has children")
    };
    for child in root.children().filter(|node| node.is_element()) {
        let name = child.tag_name().name();
        match name {
            "ctrlflag" => note.control_flags = text(child)?,
            "version" => {
                note.version = text(child)?
                    .trim()
                    .parse()
                    .context("Favorite version is not a number")?;
            }
            "title" => note.title = text(child)?,
            "deviceid" => note.device_id = text(child)?,
            "source" => read_source(child, &mut note)?,
            "datalist" => read_data_items(child, &mut note)?,
            "taglist" => {
                for tag in child.children().filter(|node| node.has_tag_name("tag")) {
                    ensure!(
                        note.tags.len() < MAX_TAGS,
                        "Favorite tag count exceeds limit"
                    );
                    note.tags.push(text(tag)?);
                }
            }
            "tagidlist" => {
                for tag in child.children().filter(|node| node.has_tag_name("tagid")) {
                    ensure!(
                        note.tag_ids.len() < MAX_TAGS,
                        "Favorite tag count exceeds limit"
                    );
                    note.tag_ids.push(
                        text(tag)?
                            .trim()
                            .parse()
                            .context("Favorite tag ID is not a number")?,
                    );
                }
            }
            // Added by the server to its copy; the client's form leaves them out.
            "recommendtaglist" | "startype" | "starbizkey" => {}
            other => note.other_fields.push(other.to_owned()),
        }
    }
    Ok(note)
}

fn read_source(source: roxmltree::Node<'_, '_>, note: &mut FavoriteStoredNote) -> Result<()> {
    note.source_id = source.attribute("sourceid").unwrap_or_default().to_owned();
    note.source_type = source
        .attribute("sourcetype")
        .unwrap_or_default()
        .to_owned();
    ensure!(
        note.source_id.len() <= MAX_ID,
        "Favorite source ID is too long"
    );
    for child in source.children().filter(|node| node.is_element()) {
        let value = crate::xml_read::leaf(child).context("Favorite source field has children");
        match child.tag_name().name() {
            "fromusr" => note.own_username = value?,
            "createtime" => {
                note.created_at = value?
                    .trim()
                    .parse()
                    .context("Favorite create time is not a number")?;
            }
            other => note.other_fields.push(format!("source/{other}")),
        }
    }
    Ok(())
}

fn read_data_items(list: roxmltree::Node<'_, '_>, note: &mut FavoriteStoredNote) -> Result<()> {
    let mut media_data_ids = BTreeSet::new();
    let mut media_html_ids = BTreeSet::new();
    for item in list.children().filter(|node| node.is_element()) {
        if !item.has_tag_name("dataitem") {
            note.media_items += 1;
            note.unsupported_media_items += 1;
            continue;
        }
        let kind = (item.attribute("datatype"), item.attribute("htmlid"));
        match kind {
            (Some(FILE_DATA_TYPE), Some(NOTE_BODY_HTML_ID)) => {
                note.body_items += 1;
                if note.body_items == 1 {
                    read_body_item(item, note)?;
                } else {
                    note.body_format.clear();
                    note.body_data_id.clear();
                    note.body_full_md5.clear();
                }
            }
            (Some(TEXT_DATA_TYPE), Some(TEXT_HTML_ID)) => note.text_items += 1,
            _ => {
                note.media_items += 1;
                match super::media::parse_stored_media_item(item) {
                    Some(parsed)
                        if media_data_ids.insert(parsed.data_id.clone())
                            && media_html_ids.insert(parsed.html_id.clone()) =>
                    {
                        note.media.push(parsed);
                    }
                    _ => note.unsupported_media_items += 1,
                }
            }
        }
    }
    if !note.body_data_id.is_empty() && media_data_ids.contains(&note.body_data_id) {
        note.unsupported_media_items += 1;
    }
    Ok(())
}

fn read_body_item(item: roxmltree::Node<'_, '_>, note: &mut FavoriteStoredNote) -> Result<()> {
    note.body_data_id = item.attribute("dataid").unwrap_or_default().to_owned();
    ensure!(
        note.body_data_id.len() <= MAX_ID,
        "Favorite body data ID is too long"
    );
    let mut md5s = item
        .children()
        .filter(|child| child.is_element() && child.has_tag_name("fullmd5"));
    if let Some(md5) = md5s.next() {
        ensure!(
            md5s.next().is_none(),
            "Favorite body has multiple fullmd5 elements"
        );
        note.body_full_md5 = crate::xml_read::leaf(md5)
            .context("Favorite XML element has children")?
            .trim()
            .to_owned();
        ensure!(
            note.body_full_md5.len() <= MAX_ID,
            "Favorite body fullmd5 is too long"
        );
    }
    let mut fmts = item
        .children()
        .filter(|child| child.is_element() && child.has_tag_name("datafmt"));
    if let Some(fmt) = fmts.next() {
        ensure!(
            fmts.next().is_none(),
            "Favorite body has multiple datafmt elements"
        );
        note.body_format = crate::xml_read::leaf(fmt)
            .context("Favorite XML element has children")?
            .trim()
            .to_owned();
    }
    Ok(())
}

fn base(state: &AccountState) -> Result<Vec<u8>> {
    wire::base_request(&state.device, state.uin, 0)
}

pub(crate) fn edit_request(state: &AccountState, id: u32, xml: &str) -> Result<Vec<u8>> {
    edit_body(base(state)?, id, xml)
}

/// BaseRequest, the favorite ID, one index entry (replace the whole object),
/// no objects, and the whole XML. Scene and the reupload flag are left out,
/// as the official client leaves them out for a note.
fn edit_body(base: Vec<u8>, id: u32, xml: &str) -> Result<Vec<u8>> {
    ensure!(id != 0, "Favorite ID is 0");
    ensure!(
        !xml.is_empty() && xml.len() <= MAX_XML,
        "Favorite XML is empty or too long"
    );
    let index = p::message(&[p::uint(1, OBJECT_INDEX), p::uint(2, 0)])?;
    p::message(&[
        p::bytes(1, &base),
        p::uint(2, u64::from(id)),
        p::uint(3, 1),
        p::bytes(4, &index),
        p::uint(5, 0),
        p::bytes(7, xml.as_bytes()),
    ])
}

/// An optional string field.
fn string(fields: &[p::Field], number: u32) -> Result<String> {
    let data = p::optional_data(fields, number)?.unwrap_or_default();
    String::from_utf8(data.to_vec()).context("Invalid Favorites string")
}

pub(crate) fn decode_edit(raw: &[u8]) -> Result<FavoriteEditReply> {
    let fields = p::decode(raw)?;
    let ret = p::base_code(&fields)?;
    let xml = string(&fields, 2)?;
    ensure!(xml.len() <= MAX_XML, "Favorite XML exceeds limit");
    let mut failed_file_ids = vec![];
    for field in fields.iter().filter(|field| field.number == 7) {
        ensure!(
            failed_file_ids.len() < MAX_FAILED_FILES,
            "Favorite failed file count exceeds limit"
        );
        let p::Value::Bytes(record) = &field.value else {
            bail!("Invalid Favorite failed file");
        };
        // SKBuiltinString_t: field 1 holds the string.
        failed_file_ids.push(string(&p::decode(record)?, 1)?);
    }
    // FavDeviceInfo: field 1 is the device ID.
    let device_id = match p::optional_data(&fields, 8)? {
        Some(info) => string(&p::decode(info)?, 1)?,
        None => String::new(),
    };
    Ok(FavoriteEditReply {
        ret,
        xml,
        update_seq: bits32(&fields, 3)?,
        update_time: bits32(&fields, 5)?,
        device_id,
        failed_file_ids,
        raw: raw.to_vec(),
    })
}

#[cfg(test)]
#[path = "favorites_note_edit_tests.rs"]
mod tests;
