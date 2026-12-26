//! What WeChat's safety check says about a message. The official Linux client
//! saves it with the message in `packed_info_data` (field 8), next to a
//! transcript and a translation, and mirrors it into `message_resource.db`
//! `MessageResourceInfo.packed_info` (field 1) where the file/media manager
//! reads risk flags and warning URLs.
use crate::{
    message_results::{
        bytes_field, change_packed_info_with, embedded, number_field, packed_bytes, replace,
        PackedInfoUpdate,
    },
    projection::{check_known_table, identity, proto_chunks, proto_var, MAX_PROTO_BYTES},
    writer::{find_database_if_present, open_read, open_write},
    KeyFile, Message, ProfileError, ProfileLocation, Result, SourceMessageId, WriteOptions,
};
use md5::{Digest, Md5};
use rusqlite::{params, types::Value, OptionalExtension, TransactionBehavior};

/// The field of `Msg_*.packed_info_data` that holds the safety check.
pub(crate) const SECURITY: u64 = 8;
/// The field of `MessageResourceInfo.packed_info` that mirrors the safety check.
const RESOURCE_SECURITY: u64 = 1;
const RESOURCE_BASENAME_WRAPPER: u64 = 2;

const BUBBLE_TYPE: u64 = 1;
const PREVIEW_TYPE: u64 = 2;
const FR_TYPE: u64 = 3;
const RISK_FILE_FLAG: u64 = 4;
const RISK_FILE_MD5_LIST: u64 = 5;
const RISK_WARNING_URL: u64 = 6;
const FOLD_REDUCE: u64 = 7;
const BLOCK_RANGE: u64 = 8;
const UNREAD_MEDIA_EXPIRED: u64 = 9;

/// The result of WeChat's safety check of a message. Each value is WeChat's
/// own signed 32-bit integer or string, named after the element that carries
/// it; `None` when WeChat didn't send it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MessageSecurity {
    /// `bubble-type`.
    pub bubble_type: Option<i32>,
    /// `preview-type`.
    pub preview_type: Option<i32>,
    /// `fr-type`.
    pub fr_type: Option<i32>,
    /// `risk-file-flag`. Only 0 has been seen live.
    pub risk_file_flag: Option<i32>,
    /// `risk-file-md5-list`.
    pub risk_file_md5_list: Option<String>,
    /// `risk-warning-url`. Only empty values have been seen live.
    pub risk_warning_url: Option<String>,
    /// `fold-reduce`.
    pub fold_reduce: Option<i32>,
    /// `block-range`.
    pub block_range: Option<i32>,
    /// `unread-media-expired`.
    pub unread_media_expired: Option<i32>,
}

fn decode_security_message(saved: &[u8]) -> Result<MessageSecurity> {
    let mut found = MessageSecurity::default();
    for chunk in proto_chunks(saved)? {
        let number = || -> Result<Option<i32>> {
            if chunk.wire != 0 {
                return Err(ProfileError::InvalidMetadata);
            }
            let raw = proto_var(chunk.value, &mut 0)?;
            let value = i32::try_from(raw as i64).map_err(|_| ProfileError::InvalidMetadata)?;
            Ok(Some(value))
        };
        let text = || -> Result<Option<String>> {
            let value = (chunk.wire == 2).then(|| std::str::from_utf8(chunk.value).ok());
            let value = value.flatten().ok_or(ProfileError::InvalidMetadata)?;
            Ok(Some(value.into()))
        };
        match chunk.field {
            BUBBLE_TYPE => found.bubble_type = number()?,
            PREVIEW_TYPE => found.preview_type = number()?,
            FR_TYPE => found.fr_type = number()?,
            RISK_FILE_FLAG => found.risk_file_flag = number()?,
            RISK_FILE_MD5_LIST => found.risk_file_md5_list = text()?,
            RISK_WARNING_URL => found.risk_warning_url = text()?,
            FOLD_REDUCE => found.fold_reduce = number()?,
            BLOCK_RANGE => found.block_range = number()?,
            UNREAD_MEDIA_EXPIRED => found.unread_media_expired = number()?,
            _ => {}
        }
    }
    Ok(found)
}

fn security(packed: &[u8]) -> Result<Option<MessageSecurity>> {
    if !proto_chunks(packed)?
        .iter()
        .any(|chunk| chunk.field == SECURITY)
    {
        return Ok(None);
    }
    let saved = embedded(packed, SECURITY)?;
    Ok(Some(decode_security_message(&saved)?))
}

/// The column with the values of `change` saved in it. Values it doesn't have
/// stay, as when the official client merges a later check into an earlier one.
fn updated(packed: &[u8], change: &MessageSecurity) -> Result<Vec<u8>> {
    // Reject damaged field-8 subfields before mutating the column.
    let _ = security(packed)?;
    let mut saved = embedded(packed, SECURITY)?;
    if *change == MessageSecurity::default() {
        return Ok(packed.to_vec());
    }
    for (field, value) in [
        (BUBBLE_TYPE, change.bubble_type),
        (PREVIEW_TYPE, change.preview_type),
        (FR_TYPE, change.fr_type),
        (RISK_FILE_FLAG, change.risk_file_flag),
        (FOLD_REDUCE, change.fold_reduce),
        (BLOCK_RANGE, change.block_range),
        (UNREAD_MEDIA_EXPIRED, change.unread_media_expired),
    ] {
        if let Some(value) = value {
            let encoded = number_field(field, i64::from(value) as u64);
            saved = replace(&saved, field, &encoded)?;
        }
    }
    for (field, value) in [
        (RISK_FILE_MD5_LIST, &change.risk_file_md5_list),
        (RISK_WARNING_URL, &change.risk_warning_url),
    ] {
        if let Some(value) = value {
            saved = replace(&saved, field, &bytes_field(field, value.as_bytes()))?;
        }
    }
    let changed = replace(packed, SECURITY, &bytes_field(SECURITY, &saved))?;
    // A longer column couldn't be read again.
    if changed.len() > MAX_PROTO_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(changed)
}

/// Replace `MessageResourceInfo.packed_info` field 1 with `sec_bytes`, keeping
/// field 2 (media basename) and any unknown fields intact.
fn updated_resource_packed(resource_packed: &[u8], sec_bytes: &[u8]) -> Result<Vec<u8>> {
    if proto_chunks(resource_packed)?
        .iter()
        .any(|chunk| chunk.field == RESOURCE_SECURITY)
    {
        let existing = embedded(resource_packed, RESOURCE_SECURITY)?;
        let _ = decode_security_message(&existing)?;
    }
    let changed = replace(
        resource_packed,
        RESOURCE_SECURITY,
        &bytes_field(RESOURCE_SECURITY, sec_bytes),
    )?;
    if changed.len() > MAX_PROTO_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    Ok(changed)
}

/// Copy valid `MessageSecInfo` from a message row's `packed_info_data` (field 8)
/// into field 1 of a newly created `MessageResourceInfo.packed_info`, matching
/// the official client when a resource row is inserted after a safety check.
pub(crate) fn with_resource_security(
    resource_packed: &[u8],
    message_packed: &[u8],
) -> Result<Vec<u8>> {
    if security(message_packed).ok().flatten().is_none() {
        return Ok(resource_packed.to_vec());
    }
    let Ok(sec_bytes) = embedded(message_packed, SECURITY) else {
        return Ok(resource_packed.to_vec());
    };
    updated_resource_packed(resource_packed, &sec_bytes)
}

/// Validate a file row's `MessageResourceInfo.packed_info`: empty or containing
/// only a valid field-1 `MessageSecInfo`.
pub(crate) fn validate_file_resource_packed(packed: &[u8]) -> Result<()> {
    for chunk in proto_chunks(packed)? {
        if chunk.field != RESOURCE_SECURITY || chunk.wire != 2 {
            return Err(ProfileError::InvalidMetadata);
        }
        let _ = decode_security_message(chunk.value)?;
    }
    Ok(())
}

/// Extract the 32-hex image basename from `MessageResourceInfo.packed_info`
/// field 2 -> field 1, ignoring any other top-level or nested fields so
/// caching another image quality preserves unknown fields untouched.
pub(crate) fn extract_image_resource_basename(packed: &[u8]) -> Result<String> {
    let mut bases = Vec::new();
    for (field, wire, bytes) in crate::projection::proto_fields(packed)? {
        if field == RESOURCE_BASENAME_WRAPPER && wire == 2 {
            for (nested_field, nested_wire, nested_bytes) in crate::projection::proto_fields(bytes)?
            {
                if nested_field == 1 && nested_wire == 2 {
                    let base = std::str::from_utf8(nested_bytes)
                        .map_err(|_| ProfileError::InvalidMetadata)?
                        .to_owned();
                    if !crate::media::digest_hex(&base, 32) {
                        return Err(ProfileError::InvalidMetadata);
                    }
                    bases.push(base);
                }
            }
        }
    }
    if bases.len() != 1 {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(bases.remove(0))
}

/// Extract the 32-hex video basename from `MessageResourceInfo.packed_info`
/// field 2 -> field 1, validating field 1 (`MessageSecInfo`) when present.
pub(crate) fn extract_resource_basename(packed: &[u8]) -> Result<String> {
    let mut bases = Vec::new();
    for chunk in proto_chunks(packed)? {
        match (chunk.field, chunk.wire) {
            (RESOURCE_SECURITY, 2) => {
                let _ = decode_security_message(chunk.value)?;
            }
            (RESOURCE_BASENAME_WRAPPER, 2) => {
                let nested = crate::projection::proto_fields(chunk.value)?;
                if nested.len() != 1 || nested[0].0 != 1 || nested[0].1 != 2 {
                    return Err(ProfileError::InvalidMetadata);
                }
                let base = std::str::from_utf8(nested[0].2)
                    .map_err(|_| ProfileError::InvalidMetadata)?
                    .to_owned();
                if !crate::media::digest_hex(&base, 32) {
                    return Err(ProfileError::InvalidMetadata);
                }
                bases.push(base);
            }
            _ => return Err(ProfileError::InvalidMetadata),
        }
    }
    if bases.len() != 1 {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(bases.remove(0))
}

/// Whether an error opening or checking the optional `message_resource.db`
/// mirror means the database is unsupported, duplicated, or unavailable and
/// should be skipped without modifying it or blocking the message update.
fn is_unusable_resource_db(error: &ProfileError) -> bool {
    matches!(
        error,
        ProfileError::UnsupportedSchema(_)
            | ProfileError::KeyUnavailable(_)
            | ProfileError::KeyMismatch(_)
            | ProfileError::DatabaseOpen(_)
    )
}

/// Whether a SQLite error from reading optional `message_resource.db` is a
/// permanent page/file corruption code rather than a transient failure.
fn is_sqlite_corruption(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

struct PreparedResourceSync {
    connection: rusqlite::Connection,
    updates: Vec<(i64, Vec<u8>)>,
}

impl PreparedResourceSync {
    fn commit(mut self) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (message_id, changed) in self.updates {
            tx.execute(
                "UPDATE MessageResourceInfo SET packed_info=?2 WHERE message_id=?1",
                params![message_id, changed],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// Validate `message_resource.db` read-only and compute field-1
/// `MessageResourceInfo` updates before the message shard commits. Treats an
/// absent, duplicated, unknown-layout, or unopenable `message_resource.db` as
/// "no mirror" so it is never written and never blocks updating the message
/// row. Only opens `message_resource.db` read-write when at least one matching
/// row actually needs updating.
fn prepare_resource_security(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    update: &PackedInfoUpdate,
    options: &WriteOptions,
) -> Result<Option<PreparedResourceSync>> {
    let (Some(create_time), Some(server_id)) = (update.create_time, update.server_id) else {
        return Ok(None);
    };
    if !proto_chunks(&update.packed)?
        .iter()
        .any(|chunk| chunk.field == SECURITY)
    {
        return Ok(None);
    }
    let sec_bytes = embedded(&update.packed, SECURITY)?;
    let db = match find_database_if_present(location, "message_resource.db") {
        Ok(Some(db)) => db,
        Ok(None) => return Ok(None),
        Err(error) if is_unusable_resource_db(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let resources = match open_read(location, &db, keys, options.allow_plaintext) {
        Ok(db) => db,
        Err(error) if is_unusable_resource_db(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    if let Err(error) = check_known_table(&resources, "MessageResourceInfo")
        .and_then(|()| check_known_table(&resources, "ChatName2Id"))
    {
        return if is_unusable_resource_db(&error) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    let chat_id: Option<i64> = match resources
        .query_row(
            "SELECT rowid FROM ChatName2Id WHERE user_name=?1",
            [peer],
            |row| row.get(0),
        )
        .optional()
    {
        Ok(chat_id) => chat_id,
        Err(error) if is_sqlite_corruption(&error) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let Some(chat_id) = chat_id else {
        return Ok(None);
    };
    let rows: Vec<(i64, Value)> = match resources
        .prepare(
            "SELECT message_id,packed_info FROM MessageResourceInfo \
             WHERE chat_id=?1 AND message_create_time=?2 \
               AND message_local_id=?3 AND message_svr_id=?4 LIMIT 3",
        )
        .and_then(|mut stmt| {
            stmt.query_map(
                params![chat_id, create_time, update.local_id, server_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<std::result::Result<Vec<_>, _>>()
        }) {
        Ok(rows) => rows,
        Err(error) if is_sqlite_corruption(&error) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if rows.is_empty() {
        return Ok(None);
    }
    if rows.len() > 2 {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut updates = Vec::new();
    for (message_id, packed) in rows {
        let existing = packed_bytes(packed).ok_or(ProfileError::InvalidMetadata)?;
        let changed = updated_resource_packed(&existing, &sec_bytes)?;
        if changed != existing {
            updates.push((message_id, changed));
        }
    }
    if updates.is_empty() {
        return Ok(None);
    }
    drop(resources);
    let connection = match open_write(location, &db, keys, options.allow_plaintext) {
        Ok(db) => db,
        Err(error) if is_unusable_resource_db(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(Some(PreparedResourceSync {
        connection,
        updates,
    }))
}

impl Message {
    /// The result of WeChat's safety check saved with this message, by the
    /// official client or by [`apply_message_security`]. `None` when there is
    /// none or it can't be read.
    pub fn saved_security(&self) -> Option<MessageSecurity> {
        let packed = crate::media_groups::packed_info(&self.raw_fields)?;
        security(&packed).ok().flatten()
    }
}

/// Save the result of WeChat's safety check with the message `source` in chat
/// `peer`, and mirror it into any existing `MessageResourceInfo` row in
/// `message_resource.db`, as the official Linux client does. Values that
/// `change` doesn't have stay as they are.
///
/// Changes only `packed_info_data` on the message row (and `packed_info` field
/// 1 on matching `MessageResourceInfo` rows when present). When
/// `message_resource.db` is absent, duplicated, has an unknown layout, has a
/// damaged page, or cannot be opened with the supplied keys, it is left
/// untouched and only `source.database` is updated. When `message_resource.db` is usable, both
/// databases are validated before either commits, so a row-count or metadata
/// error leaves both untouched. `source.database` and `message_resource.db`
/// commit in separate transactions: if a crash interrupts between the two
/// commits, replaying the same call sees the message row already updated
/// (returning `Ok(false)`) while still mirroring any remaining
/// `MessageResourceInfo` rows.
///
/// Returns `true` when the message row's `packed_info_data` changed, and
/// `false` (writing nothing to the message row) when the row is gone, holds a
/// system or recall notice, or already carries the same values.
///
/// Caller obligations: hold exclusive profile ownership (checked via
/// `options`) and keep a durable operational receipt for crash replay.
pub fn apply_message_security(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    source: &SourceMessageId,
    change: &MessageSecurity,
    options: &WriteOptions,
) -> Result<bool> {
    identity(peer)?;
    if source.table != format!("Msg_{:x}", Md5::digest(peer.as_bytes())) {
        return Err(ProfileError::InvalidQuery);
    }
    let Some((outcome, prepared)) = change_packed_info_with(
        location,
        keys,
        source,
        options,
        |packed| updated(packed, change),
        |update| prepare_resource_security(location, keys, peer, update, options),
    )?
    else {
        return Ok(false);
    };
    if let Some(pending) = prepared {
        pending.commit()?;
    }
    Ok(outcome.wrote)
}

#[cfg(test)]
#[path = "message_security_tests.rs"]
mod tests;
