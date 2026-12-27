//! Reading a WeCom contact's saved details: the `OpenIMContactExtData` fields
//! in its `extra_buffer`, and the custom profile lines in field 4, parsed as
//! Linux 4.1.13.26's `openim_custom_info.cc::ParseFromProto` parses them.
use super::{OpenImContactDetails, OpenImCustomLine, MAX_KEY_BYTES};
use crate::projection::{identity, proto_chunks, proto_var};
use crate::{ProfileError, ProfileReader, Result};
use rusqlite::{params, types::ValueRef, Connection, OptionalExtension};
use serde_json::Value;

/// Custom-info JSON larger than this is not parsed.
const MAX_CUSTOM_INFO_BYTES: usize = 256 * 1024;
const MAX_CUSTOM_LINES: usize = 64;
const MAX_IMAGE_URLS: usize = 16;
/// A `desc` with this suffix and `desc_type` 1 names an `openim_wording` row.
const WORDING_ID_SUFFIX: &str = "@im.wxwork";
/// Company labels are fetched and read in Simplified Chinese (`lang_id` 1)
/// only (maintainer decision).
const WORDING_LANGUAGE: u32 = 1;

/// The `OpenIMContactExtData` fields the details need.
#[derive(Default)]
struct StoredExt {
    app_id: String,
    antispam_ticket: String,
    custom_info_json: Option<Vec<u8>>,
    sex: u32,
    finder_username: String,
}

impl ProfileReader {
    /// The WeCom details of one `local_type` 5 or 6 contact, or `None` when the
    /// row is missing or not a WeCom contact. A custom-info line whose
    /// `desc_type` is 1 and whose `desc` ends in `@im.wxwork` shows the saved
    /// Simplified Chinese `openim_wording` text for that ID, when there is
    /// one. Malformed custom-info JSON gives no lines; a malformed
    /// `extra_buffer` is an error. No network access.
    pub fn openim_details(&self, username: &str) -> Result<Option<OpenImContactDetails>> {
        identity(username)?;
        let relative = self.role("contact.db", "contacts")?;
        let connection = self.snapshot.open(relative)?;
        let lookup = self.contact_lookup(relative, &connection);
        let sql = format!(
            "SELECT c.local_type,c.extra_buffer FROM {} WHERE {}=?1 LIMIT 2",
            lookup.from, lookup.username
        );
        let rows = connection
            .prepare(&sql)?
            .query_map([username], |row| {
                let local_type = match row.get_ref(0)? {
                    ValueRef::Integer(value) => Some(value),
                    _ => None,
                };
                let extra = match row.get_ref(1)? {
                    ValueRef::Blob(bytes) | ValueRef::Text(bytes) => bytes.to_vec(),
                    _ => Vec::new(),
                };
                Ok((local_type, extra))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let [(local_type, extra)] = rows.as_slice() else {
            return if rows.is_empty() {
                Ok(None)
            } else {
                Err(ProfileError::InvalidMetadata)
            };
        };
        let local_type = match local_type {
            Some(5) => 5,
            Some(6) => 6,
            _ => return Ok(None),
        };
        let ext = decode_ext(extra)?;
        let mut custom_lines = ext
            .custom_info_json
            .as_deref()
            .map(parse_custom_info)
            .unwrap_or_default();
        if custom_lines.iter().any(names_wording) && self.has_wordings(relative, "wording")? {
            resolve_wordings(&connection, &ext.app_id, &mut custom_lines)?;
        }
        Ok(Some(OpenImContactDetails {
            local_type,
            sex: ext.sex,
            channels_username: ext.finder_username,
            antispam_ticket: ext.antispam_ticket,
            custom_lines,
        }))
    }

    /// `update_time` (Unix seconds) of one saved company label, or `None` when
    /// it is not saved or has no time.
    pub fn openim_wording_update_time(
        &self,
        app_id: &str,
        lang_id: u32,
        wording_id: &str,
    ) -> Result<Option<i64>> {
        if app_id.len() > MAX_KEY_BYTES || wording_id.len() > MAX_KEY_BYTES {
            return Err(ProfileError::InvalidQuery);
        }
        let relative = self.role("contact.db", "contacts")?;
        if !self.has_wordings(relative, "update_time")? {
            return Ok(None);
        }
        let time = self
            .snapshot
            .open(relative)?
            .query_row(
                "SELECT update_time FROM openim_wording \
                 WHERE app_id=?1 AND lang_id=?2 AND wording_id=?3",
                params![app_id, lang_id, wording_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?;
        Ok(time.flatten())
    }

    /// Whether `relative` has an `openim_wording` table with its key columns
    /// and `column`.
    fn has_wordings(&self, relative: &str, column: &str) -> Result<bool> {
        let Some(schema) = self.schemas.iter().find(|s| s.database == relative) else {
            return Ok(false);
        };
        crate::peer_metadata::has_table(
            schema,
            "openim_wording",
            &["lang_id", "app_id", "wording_id", column],
        )
    }
}

fn names_wording(line: &OpenImCustomLine) -> bool {
    line.desc_type == Some(1) && line.text.ends_with(WORDING_ID_SUFFIX)
}

/// Replace each wording ID with its saved Simplified Chinese text, when saved.
fn resolve_wordings(
    connection: &Connection,
    app_id: &str,
    lines: &mut [OpenImCustomLine],
) -> Result<()> {
    let mut statement = connection.prepare(
        "SELECT wording FROM openim_wording WHERE lang_id=?1 AND app_id=?2 AND wording_id=?3",
    )?;
    for line in lines.iter_mut().filter(|line| names_wording(line)) {
        let wording = statement
            .query_row(params![WORDING_LANGUAGE, app_id, line.text], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()?;
        if let Some(Some(wording)) = wording {
            line.text = wording;
        }
    }
    Ok(())
}

/// Decode the `OpenIMContactExtData` fields the details use. Other fields,
/// including 2, 6, 7 and 8, are skipped. A repeated field keeps its last
/// value, and a repeated field 4 merges, as protobuf parsing does.
fn decode_ext(bytes: &[u8]) -> Result<StoredExt> {
    let mut ext = StoredExt::default();
    for chunk in proto_chunks(bytes)? {
        match (chunk.field, chunk.wire) {
            (1, 2) => ext.app_id = utf8(chunk.value)?,
            (3, 2) => ext.antispam_ticket = utf8(chunk.value)?,
            (4, 2) => {
                if let Some(json) = custom_info_detail(chunk.value)? {
                    ext.custom_info_json = Some(json);
                }
            }
            // `uint32`: protobuf keeps the low 32 bits of a wider varint.
            (5, 0) => ext.sex = varint(chunk.value)? as u32,
            (9, 2) => ext.finder_username = utf8(chunk.value)?,
            (1 | 3 | 4 | 5 | 9, _) => return Err(ProfileError::InvalidMetadata),
            _ => {}
        }
    }
    Ok(ext)
}

/// Field 2 (the JSON text) of `OpenIMContactCustomInfo`, kept as bytes so a
/// non-UTF-8 value reads as malformed JSON rather than a broken row.
fn custom_info_detail(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut detail = None;
    for chunk in proto_chunks(bytes)? {
        match (chunk.field, chunk.wire) {
            (1, 0) => {}
            (2, 2) => detail = Some(chunk.value.to_vec()),
            (1 | 2, _) => return Err(ProfileError::InvalidMetadata),
            _ => {}
        }
    }
    Ok(detail)
}

fn utf8(bytes: &[u8]) -> Result<String> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| ProfileError::InvalidMetadata)
}

fn varint(bytes: &[u8]) -> Result<u64> {
    proto_var(bytes, &mut 0)
}

/// Parse custom-info JSON as Linux does: only the root key `custom_info` (an
/// array); in each element a string `title` (the element is skipped without
/// one) and only `detail[0]`. Linux reads each key with one expected type and
/// ignores the key when the type differs, while the rest of the element still
/// counts, so this walks a `serde_json::Value` instead of deserializing into a
/// struct. Malformed or oversized JSON gives no lines.
pub(super) fn parse_custom_info(json: &[u8]) -> Vec<OpenImCustomLine> {
    if json.len() > MAX_CUSTOM_INFO_BYTES {
        return Vec::new();
    }
    let Ok(root) = serde_json::from_slice::<Value>(json) else {
        return Vec::new();
    };
    let Some(items) = root.get("custom_info").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(custom_line)
        .take(MAX_CUSTOM_LINES)
        .collect()
}

fn custom_line(item: &Value) -> Option<OpenImCustomLine> {
    let mut line = OpenImCustomLine {
        title: item.get("title")?.as_str()?.to_owned(),
        ..OpenImCustomLine::default()
    };
    let Some(detail) = item
        .get("detail")
        .and_then(Value::as_array)
        .and_then(|details| details.first())
        .and_then(Value::as_object)
    else {
        return Some(line);
    };
    line.action = detail.get("action").and_then(Value::as_i64);
    line.desc_type = detail.get("desc_type").and_then(Value::as_i64);
    line.text = string(detail.get("desc"));
    line.icon = string(detail.get("icon"));
    match detail.get("action_param") {
        Some(Value::String(url)) => line.url.clone_from(url),
        Some(Value::Object(param)) => {
            line.tel = string(param.get("tel"));
            line.url = string(param.get("url"));
            line.mail_to = string(param.get("mail_to"));
            line.name = string(param.get("name"));
            line.page_path = string(param.get("pagepath"));
        }
        _ => {}
    }
    if let Some(urls) = detail.get("image_url").and_then(Value::as_array) {
        line.image_urls = urls
            .iter()
            .filter_map(Value::as_str)
            .take(MAX_IMAGE_URLS)
            .map(str::to_owned)
            .collect();
    }
    Some(line)
}

fn string(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().to_owned()
}
