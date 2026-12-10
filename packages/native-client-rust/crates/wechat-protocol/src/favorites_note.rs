//! A note made in Favorites (favorite type 18), as the official client's
//! note editor saves a note of plain text when it is created.
//!
//! The note's text lives in an HTML body file on the Favorites CDN; the
//! `<favitem>` names that file in its first data item and repeats the text,
//! without markup, in a text data item that lists and search show. The body
//! is checked with the fast-upload check (CGI 8756) and uploaded like a
//! picture's file (file type 10001) before the add (CGI 401) is sent.
//!
//! Each note gets a random source ID ([`favorite_note_source_id`]), so a
//! note has no source ID by which a repeat could be recognised: adding the
//! same text again makes another note, as writing it again in the official
//! editor does.
use super::{FavoriteSourceType, Writer, MAX_ID, MAX_XML};
use crate::favorites::{FavoriteCdnFile, FavoriteFileDigest};
use anyhow::{ensure, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// `MM_FAV_ITEM_TYPE` of a note.
const NOTE_TYPE: u32 = 18;
/// The note's `<ctrlflag>`, as the official editor sets it on a new note.
const NOTE_CONTROL_FLAGS: &str = "127";
/// `MM_FAV_DATA_TYPE` of the body file's data item.
const FILE_DATA_TYPE: u32 = 8;
/// `MM_FAV_DATA_TYPE` of the text data item.
const TEXT_DATA_TYPE: u32 = 1;
/// The `htmlid` of a note's body file data item.
pub const NOTE_BODY_HTML_ID: &str = "WeNoteHtmlFile";
/// The `htmlid` of a note's text data item.
const NOTE_TEXT_HTML_ID: &str = "-1";
/// The body file's format (`datafmt`) as the editor writes it, with its dot.
const NOTE_BODY_FORMAT: &str = ".htm";
/// Most characters of a note's text the official editor holds.
pub const NOTE_TEXT_LIMIT: usize = 100_000;
/// Most characters of one line (paragraph) the official editor accepts.
pub const NOTE_LINE_LIMIT: usize = 10_000;
/// Most characters of one text data item: the official editor cuts the text
/// it repeats there to this length.
pub const NOTE_ABSTRACT_LIMIT: usize = 800;
/// The object replacement character, which the editor writes as a space in
/// the text data item.
const OBJECT_REPLACEMENT: char = '\u{fffc}';

/// The lines of a note's text, split at `\r\n`, `\n` and `\r`. Text that
/// ends with a line break has an empty last line.
fn note_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = vec![];
    let (mut start, mut at) = (0, 0);
    while at < bytes.len() {
        match bytes[at] {
            b'\r' => {
                lines.push(&text[start..at]);
                at += if bytes.get(at + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = at;
            }
            b'\n' => {
                lines.push(&text[start..at]);
                at += 1;
                start = at;
            }
            _ => at += 1,
        }
    }
    lines.push(&text[start..]);
    lines
}

/// Append the HTML fragments of one plain-text block (`<p>…</p>` per non-empty
/// line and `<br/>` per empty line) to `html`.
fn append_note_text_html(html: &mut String, text: &str) {
    for line in note_lines(text) {
        if line.is_empty() {
            html.push_str("<br/>");
            continue;
        }
        html.push_str("<p>");
        append_html_escaped(html, line);
        html.push_str("</p>");
    }
}

/// Escape `&`, `'`, `<`, `>` and `"` for note HTML text or double-quoted
/// attributes.
fn append_html_escaped(html: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => html.push_str("&amp;"),
            '\'' => html.push_str("&apos;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            c => html.push(c),
        }
    }
}

/// The note body the official editor saves for plain text: a bare HTML
/// fragment of `<p>{line}</p>` for each line that has text and `<br/>` for
/// each empty line, with `&`, `'`, `<`, `>` and `"` escaped and no line
/// breaks. Its UTF-8 bytes are the body file, with no byte order mark.
pub fn favorite_note_html(text: &str) -> String {
    let mut html = String::with_capacity(text.len() + 16);
    append_note_text_html(&mut html, text);
    html
}

/// The text the official editor repeats in a note's text data item: each
/// line that has text followed by a line feed, empty lines left out, the
/// object replacement character written as a space, and cut to
/// [`NOTE_ABSTRACT_LIMIT`] characters. Empty when no line has text.
pub fn favorite_note_abstract(text: &str) -> String {
    let mut summary = String::new();
    for line in note_lines(text).into_iter().filter(|line| !line.is_empty()) {
        summary.push_str(line);
        summary.push('\n');
    }
    summary
        .chars()
        .map(|c| if c == OBJECT_REPLACEMENT { ' ' } else { c })
        .take(NOTE_ABSTRACT_LIMIT)
        .collect()
}

/// A note's source ID as the official client makes one: the lowercase hex
/// MD5 of a random number below 2^31 followed by the time in milliseconds,
/// both in decimal. The official client takes the number from C's `rand()`
/// seeded with the time; any random number gives the same form.
pub fn favorite_note_source_id(now_ms: u64, random: u32) -> String {
    let random = random & 0x7fff_ffff;
    hex::encode(crate::crypto::md5(format!("{random}{now_ms}").as_bytes()))
}

/// A note's `<deviceid>` as the official client writes it: the standard
/// Base64 of the first 16 bytes of the device ID, the bytes every request
/// carries in its BaseRequest ([`crate::DeviceProfile::device_id`]).
pub fn favorite_note_device_id(device_id: &[u8]) -> Result<String> {
    let bytes = device_id
        .get(..16)
        .context("Device ID is shorter than 16 bytes")?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// The digests of a note's body file, as its data item and the fast-upload
/// check name them.
pub fn favorite_note_body_digest(body: &[u8]) -> Result<FavoriteFileDigest> {
    let mut digest = FavoriteFileDigest::of(body)?;
    digest.head256md5 = note_body_head256md5(body);
    Ok(digest)
}

/// The `head256md5` of a note's body file: the lowercase hex MD5 of its
/// first 256 bytes, or of the whole body when it is shorter, without
/// padding. A short body's value therefore equals its full MD5.
///
/// This follows the official client's programmatic note builder
/// (`favorites::create_rich_note`). The official note editor hashes a
/// 256-byte buffer it does not clear first, so for a body under 256 bytes
/// its value includes leftover memory and cannot be reproduced; the server
/// accepted such values in adds and edits, so it does not check this one.
/// For bodies of 256 bytes or more both give the same value.
fn note_body_head256md5(body: &[u8]) -> String {
    hex::encode(crate::crypto::md5(&body[..body.len().min(256)]))
}

/// A note of plain text, as the official editor sends it when the note is
/// created.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteNoteItem {
    /// The note's text. Its body file is [`favorite_note_html`] of it.
    pub text: String,
    /// The account's own ID (`<fromusr>`).
    pub own_username: String,
    /// The device ID, from [`favorite_note_device_id`] (`<deviceid>`), or
    /// empty to leave it out.
    pub device_id: String,
    /// The note's source ID, from [`favorite_note_source_id`]. Every data
    /// item that names a file carries it as its `datasourceid`.
    pub source_id: String,
    /// When the note was started, in Unix seconds (`<createtime>`).
    pub created_at: u32,
    /// The note's edit count (`<version>`): 1 when it is created.
    pub version: u32,
    /// The body file's data item ID, from [`super::favorite_data_id`].
    pub body_data_id: String,
    /// The body file on the Favorites CDN. Required to build the XML.
    pub body: Option<FavoriteCdnFile>,
    /// The text data item's ID, from [`super::favorite_data_id`].
    pub text_data_id: String,
}

impl FavoriteNoteItem {
    /// The favorite type (`MM_FAV_ITEM_TYPE`): note.
    pub fn item_type(&self) -> u32 {
        NOTE_TYPE
    }

    /// The source type: [`FavoriteSourceType::Note`].
    pub fn source_type(&self) -> FavoriteSourceType {
        FavoriteSourceType::Note
    }

    /// The note's body file: [`favorite_note_html`] of its text.
    pub fn html(&self) -> String {
        favorite_note_html(&self.text)
    }

    /// The `<favitem>` XML the official editor sends: control fields, the
    /// device, a source naming only the account and the time, the body
    /// file's data item and, when the text has a line with text, one text
    /// data item. There is no `<title>` or `<desc>`.
    pub fn xml(&self) -> Result<String> {
        self.xml_with_title_and_tags("", &[], &[])
    }

    /// The `<favitem>` XML the official client writes, with an optional
    /// `<title>` right after `<version>` and optional tag lists after
    /// `</datalist>`.
    pub(super) fn xml_with_title_and_tags(
        &self,
        title: &str,
        tags: &[String],
        tag_ids: &[u32],
    ) -> Result<String> {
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
        let body = self
            .body
            .as_ref()
            .context("Favorite note body is not uploaded")?;
        ensure!(
            body.digest.size as usize == self.html().len(),
            "Favorite note body does not match its text"
        );
        let summary = favorite_note_abstract(&self.text);
        ensure!(
            summary.is_empty() || !self.text_data_id.is_empty(),
            "Favorite note text data ID is empty"
        );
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
        xml.open(
            "dataitem",
            &[
                ("datatype", &FILE_DATA_TYPE.to_string()),
                ("dataid", &self.body_data_id),
                ("datasourceid", &self.source_id),
                ("htmlid", NOTE_BODY_HTML_ID),
            ],
        )?;
        let size = body.digest.size.to_string();
        xml.leaf("datafmt", NOTE_BODY_FORMAT)?;
        xml.leaf(
            "datatitle",
            &format!("{}{NOTE_BODY_FORMAT}", self.body_data_id),
        )?;
        xml.leaf("datadesc", &format!("{size}B"))?;
        xml.optional("cdn_dataurl", &body.url)?;
        xml.optional("cdn_datakey", &body.key)?;
        xml.optional("head256md5", &body.digest.head256md5)?;
        xml.optional("fullmd5", &body.digest.full_md5)?;
        xml.leaf("fullsize", &size)?;
        xml.close("dataitem");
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
        xml.close("datalist");
        // The official client writes the tag lists after the data items, and
        // leaves each out when it is empty.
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
        xml.close("favitem");
        ensure!(xml.0.len() <= MAX_XML, "Favorite XML exceeds limit");
        Ok(xml.0)
    }
}

#[path = "favorites_note_media.rs"]
mod media;
pub use media::*;

#[path = "favorites_note_edit.rs"]
mod edit;
pub use edit::*;

#[cfg(test)]
#[path = "favorites_note_tests.rs"]
mod tests;
