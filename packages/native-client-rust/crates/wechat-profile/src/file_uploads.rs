//! An incoming file replacing its upload notice. While a sender's client
//! uploads a file it posts an upload notice (application message 49/74, or
//! 49/131); the file that follows (49/6, or 49/130) names the notice's server
//! ID in `overwrite_newmsgid`, and the official client then overwrites the
//! notice's row with the file instead of adding a second row.
use crate::{
    projection::{check_known_table, identity, ownership},
    schema::quote_identifier,
    writer::{find_database, open_write},
    *,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};
use rusqlite::{params, Connection, OptionalExtension};

const APP_MESSAGE: i64 = 49;
const NOTICE_SUBTYPES: [i64; 2] = [74, 131];
const FILE_SUBTYPES: [u32; 2] = [6, 130];

/// The final file that replaces an incoming upload notice in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileUploadCompletion {
    /// Chat the notice and the file belong to.
    pub peer: String,
    /// Server ID of the notice, which the file carries as `overwrite_newmsgid`.
    pub notice_server_id: String,
    /// Server ID of the file.
    pub file_server_id: String,
    /// The file's application-message subtype: 6, or 130.
    pub file_subtype: u32,
    /// The file's complete `message_content`, starting with `<sender>:\n` in a group.
    pub content: String,
    /// The file's `msgsource` XML, or an empty string when it carried none.
    pub source: String,
}

/// A row of the chat's message table, found by server ID.
struct StoredRow {
    local_id: i64,
    local_type: i64,
    create_time: i64,
}

fn local_type(subtype: i64) -> i64 {
    (subtype << 32) | APP_MESSAGE
}

fn is_notice(row: &StoredRow) -> bool {
    NOTICE_SUBTYPES
        .iter()
        .any(|subtype| row.local_type == local_type(*subtype))
}

fn server_id(value: &str) -> Result<i64> {
    match value.parse::<u64>() {
        Ok(id) if id != 0 && id.to_string() == value => Ok(id as i64),
        _ => Err(ProfileError::InvalidMetadata),
    }
}

fn compressed(bytes: &[u8]) -> Result<Vec<u8>> {
    match compressed_profile_field(bytes)? {
        SqlValue::Blob(encoded) => STANDARD
            .decode(encoded)
            .map_err(|_| ProfileError::InvalidMetadata),
        _ => Err(ProfileError::InvalidMetadata),
    }
}

/// The chat's message database, table name and an open connection, after
/// checking the table has the supported columns. `None` when the chat has no
/// table yet.
fn message_table(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    options: &WriteOptions,
) -> Result<Option<(String, String, Connection)>> {
    crate::writer::require_single_message_shard(location)?;
    let database = find_database(location, "message_0.db")?;
    let connection = open_write(location, &database, keys, options.allow_plaintext)?;
    let table = format!("Msg_{:x}", Md5::digest(peer.as_bytes()));
    let present = connection.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [&table],
        |r| r.get::<_, i64>(0),
    )?;
    if present == 0 {
        return Ok(None);
    }
    crate::writer::exact_columns(
        &connection,
        &database,
        &table,
        crate::writer::MESSAGE_COLUMNS,
    )?;
    Ok(Some((database, table, connection)))
}

fn row_by_server_id(
    connection: &Connection,
    table: &str,
    server: i64,
) -> Result<Option<StoredRow>> {
    let mut statement = connection.prepare(&format!(
        "SELECT local_id,local_type,create_time FROM {} WHERE server_id=?1 LIMIT 2",
        quote_identifier(table)
    ))?;
    let rows = statement
        .query_map([server], |r| {
            Ok(StoredRow {
                local_id: r.get(0)?,
                local_type: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                create_time: r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if rows.len() > 1 {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(rows.into_iter().next())
}

/// Whether the row already holds exactly this file, as after an earlier
/// replacement with the same input.
fn holds_file(
    connection: &Connection,
    table: &str,
    row: &StoredRow,
    input: &FileUploadCompletion,
) -> Result<bool> {
    if row.local_type != local_type(i64::from(input.file_subtype)) {
        return Ok(false);
    }
    let stored: Option<Vec<u8>> = connection.query_row(
        &format!(
            "SELECT message_content FROM {} WHERE local_id=?1",
            quote_identifier(table)
        ),
        [row.local_id],
        |r| r.get(0),
    )?;
    let content = stored
        .as_deref()
        .map(zstd::stream::decode_all)
        .transpose()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    Ok(content.as_deref() == Some(input.content.as_bytes()))
}

/// Move the notice's unread entry to another server ID (the file's), or
/// remove it when `replacement` is `None`. The unread count changes only when
/// an entry is removed.
fn update_unread_entry(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    notice: i64,
    row: &StoredRow,
    replacement: Option<i64>,
    options: &WriteOptions,
) -> Result<()> {
    let database = find_database(location, "session.db")?;
    let mut sessions = open_write(location, &database, keys, options.allow_plaintext)?;
    for table in ["SessionTable", "SessionUnreadListTable_1"] {
        check_known_table(&sessions, table)?;
    }
    let tx = sessions.transaction()?;
    let session: Option<i64> = tx
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [peer],
            |r| r.get(0),
        )
        .optional()?;
    let Some(session) = session else {
        return Ok(());
    };
    let entry = "username_id=?1 AND server_id=?2 AND local_id=?3 AND create_time=?4";
    let changed = match replacement {
        Some(file) => tx.execute(
            &format!("UPDATE SessionUnreadListTable_1 SET server_id=?5 WHERE {entry}"),
            params![session, notice, row.local_id, row.create_time, file],
        )?,
        None => tx.execute(
            &format!("DELETE FROM SessionUnreadListTable_1 WHERE {entry}"),
            params![session, notice, row.local_id, row.create_time],
        )?,
    };
    if changed > 0 {
        match replacement {
            Some(file) => tx.execute(
                concat!(
                    "UPDATE SessionTable SET unread_first_msg_srv_id=?2 ",
                    "WHERE username=?1 AND unread_first_msg_srv_id=?3"
                ),
                params![peer, file, notice],
            )?,
            None => tx.execute(
                concat!(
                    "UPDATE SessionTable SET unread_count=max(unread_count-1,0),",
                    "unread_first_msg_srv_id=CASE WHEN unread_first_msg_srv_id=?3 THEN coalesce(",
                    "(SELECT server_id FROM SessionUnreadListTable_1 WHERE username_id=?2 ",
                    "ORDER BY create_time,local_id,server_id LIMIT 1),0) ",
                    "ELSE unread_first_msg_srv_id END WHERE username=?1"
                ),
                params![peer, session, notice],
            )?,
        };
    }
    tx.commit()?;
    Ok(())
}

/// Overwrite an incoming upload-notice row (49/74 or 49/131) in place with
/// its final file (49/6 or 49/130), as the official client does. Server ID,
/// type, content and source change; position, time and status stay.
///
/// In `message_0.db` the notice's row takes the file's `server_id`,
/// `local_type`, `message_content` and `source`, compressed like a new row
/// (`WCDB_CT_message_content` and `WCDB_CT_source` 4). Every other column,
/// including `download_status`, keeps the notice's value. In `session.db` the
/// notice's `SessionUnreadListTable_1` entry, and `unread_first_msg_srv_id`
/// when it named the notice, move to the file's server ID, so the unread count
/// stays the same and the entry still names a stored row. The session's
/// summary, time and order are not touched.
///
/// Returns the row once it holds the file: after replacing the notice, or on a
/// replay that finds this file already in place, which repeats the session
/// step. Returns `None` and changes nothing when no row in the chat holds the
/// notice's server ID or that row is not an upload notice. Fails when another
/// row already holds the file's server ID. The two databases commit in
/// separate transactions, so callers must hold exclusive profile ownership and
/// keep a durable receipt to replay with the same input.
pub fn apply_file_upload_completion(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &FileUploadCompletion,
    options: &WriteOptions,
) -> Result<Option<SourceMessageId>> {
    ownership(location, keys, options)?;
    identity(&input.peer)?;
    let notice = server_id(&input.notice_server_id)?;
    let file = server_id(&input.file_server_id)?;
    if notice == file
        || !FILE_SUBTYPES.contains(&input.file_subtype)
        || input.content.is_empty()
        || input.content.len() > 4 * 1024 * 1024
        || input.content.contains('\0')
        || input.source.len() > 4 * 1024 * 1024
        || input.source.contains('\0')
    {
        return Err(ProfileError::InvalidMetadata);
    }
    let Some((database, table, mut connection)) =
        message_table(location, keys, &input.peer, options)?
    else {
        return Ok(None);
    };
    let row = match (
        row_by_server_id(&connection, &table, notice)?,
        row_by_server_id(&connection, &table, file)?,
    ) {
        (Some(_), Some(_)) => return Err(ProfileError::InvalidMetadata),
        (Some(row), None) if is_notice(&row) => {
            let tx = connection.transaction()?;
            let updated = tx.execute(
                &format!(
                    concat!(
                        "UPDATE {} SET server_id=?3,local_type=?4,message_content=?5,",
                        "WCDB_CT_message_content=4,source=?6,WCDB_CT_source=4 ",
                        "WHERE local_id=?1 AND server_id=?2"
                    ),
                    quote_identifier(&table)
                ),
                params![
                    row.local_id,
                    notice,
                    file,
                    local_type(i64::from(input.file_subtype)),
                    compressed(input.content.as_bytes())?,
                    compressed(input.source.as_bytes())?,
                ],
            )?;
            tx.commit()?;
            if updated != 1 {
                return Err(ProfileError::InvalidMetadata);
            }
            row
        }
        (None, Some(row)) if holds_file(&connection, &table, &row, input)? => row,
        _ => return Ok(None),
    };
    drop(connection);
    update_unread_entry(
        location,
        keys,
        &input.peer,
        notice,
        &row,
        Some(file),
        options,
    )?;
    Ok(Some(SourceMessageId {
        database,
        table,
        local_id: row.local_id.to_string(),
    }))
}

/// Delete an incoming upload-notice row (49/74 or 49/131), as the official
/// client does when the notice's file is already saved, or was recalled before
/// it arrived.
///
/// In `message_0.db` this deletes the one row; no other table is touched, and
/// search data is left alone. In `session.db` it removes the notice's
/// `SessionUnreadListTable_1` entry, if any, and lowers `unread_count` by one
/// for it. The session's summary and last-message fields are left as they
/// are. Returns the deleted row's ID, or `None` and changes nothing when no
/// row in the chat holds that server ID or the row is not an upload notice.
/// The two databases commit in separate transactions, the unread entry first,
/// so a replay after a crash between them finds the notice and finishes; a
/// replay after both finds no notice and changes nothing.
pub fn apply_file_upload_notice_removal(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    notice_server_id: &str,
    options: &WriteOptions,
) -> Result<Option<SourceMessageId>> {
    ownership(location, keys, options)?;
    identity(peer)?;
    let notice = server_id(notice_server_id)?;
    let Some((database, table, mut connection)) = message_table(location, keys, peer, options)?
    else {
        return Ok(None);
    };
    let Some(row) = row_by_server_id(&connection, &table, notice)?.filter(is_notice) else {
        return Ok(None);
    };
    // The unread entry goes first: a replay after a crash between the two
    // still finds the notice and finishes, and removes no second entry.
    update_unread_entry(location, keys, peer, notice, &row, None, options)?;
    let tx = connection.transaction()?;
    let deleted = tx.execute(
        &format!(
            "DELETE FROM {} WHERE local_id=?1 AND server_id=?2 AND local_type=?3",
            quote_identifier(&table)
        ),
        params![row.local_id, notice, row.local_type],
    )?;
    tx.commit()?;
    if deleted != 1 {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(Some(SourceMessageId {
        database,
        table,
        local_id: row.local_id.to_string(),
    }))
}

#[cfg(test)]
#[path = "file_uploads_tests.rs"]
mod tests;
