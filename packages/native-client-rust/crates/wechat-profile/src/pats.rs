//! Pat lines (拍一拍, type 49 subtype 62).
//!
//! The official Linux 4.1.13.26 client stores each pat it receives or sends as
//! one client-built 49/62 row. In a group that row's sender is the empty
//! username, as for recall notices. A pat never counts as unread, and the
//! session remembers the first unread pat. A recall deletes the row instead of
//! writing a "recalled a message" notice.
use crate::{
    projection::{check_known_table, ownership},
    schema::quote_identifier,
    writer::{find_database, open_write},
    *,
};
use md5::{Digest, Md5};
use rusqlite::{params, Connection, OptionalExtension};

/// The stored `local_type` of a pat line: `(62 << 32) | 49`.
pub const PAT_LOCAL_TYPE: u64 = (62 << 32) | 49;

/// Whether a message's stored fields have the pat line type.
pub(crate) fn is_pat_row(fields: &RawFields) -> bool {
    matches!(fields.get("local_type"), Some(SqlValue::Integer(kind)) if *kind == PAT_LOCAL_TYPE.to_string())
}

/// A group pat line has no sender: the patter is kept only inside its
/// `<patinfo>`. Only that row may name the empty username as its sender.
pub(crate) fn check_sender(sender: &str, fields: &RawFields) -> Result<()> {
    if sender.is_empty() && is_pat_row(fields) {
        Ok(())
    } else {
        crate::projection::identity(sender)
    }
}

/// The `Name2Id` row of a message's sender. The empty username, which only a
/// pat line may have ([`check_sender`]), maps to the row recall notices use.
pub(crate) fn sender_id(tx: &Connection, sender: &str) -> Result<i64> {
    if !sender.is_empty() {
        return crate::projection::map_id(tx, "Name2Id", "user_name", sender);
    }
    tx.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('',0) ON CONFLICT(user_name) DO NOTHING",
        [],
    )?;
    Ok(
        tx.query_row("SELECT rowid FROM Name2Id WHERE user_name=''", [], |r| {
            r.get(0)
        })?,
    )
}

/// Record a pat as the session's first unread pat when none is recorded. The
/// official client does this for every pat, received or sent; clearing the
/// chat's unread state resets both columns.
pub(crate) fn mark_first_unread_pat(
    tx: &Connection,
    peer: &str,
    local: i64,
    sort: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE SessionTable SET unread_first_pat_msg_local_id=?2,unread_first_pat_msg_sort_seq=?3 \
         WHERE username=?1 AND COALESCE(unread_first_pat_msg_local_id,0)=0",
        params![peer, local, sort],
    )?;
    Ok(())
}

/// Delete one message row whose stored type is `expected_local_type`, as the
/// official client does for a recalled pat. Returns `false` when the row is
/// already gone, so a replay succeeds; a row of another type is refused.
///
/// When the chat's session points at the row, the session is moved back to the
/// chat's previous row with an empty summary, or to no message when none is
/// left; the caller then supplies that row's summary with
/// [`apply_message_session_projection`]. A first-unread-pat marker naming the
/// row is cleared. Search data and the resource index are left alone: neither
/// holds pat rows written by this crate.
///
/// The message database and the session database are changed in separate
/// transactions. A retry after a failure between them deletes nothing and
/// still updates the session.
pub fn delete_projected_message(
    location: &ProfileLocation,
    keys: &KeyFile,
    source: &SourceMessageId,
    expected_local_type: u64,
    options: &WriteOptions,
) -> Result<bool> {
    ownership(location, keys, options)?;
    let local = source
        .local_id
        .parse::<i64>()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    let expected = i64::try_from(expected_local_type).map_err(|_| ProfileError::InvalidMetadata)?;
    let mut messages = open_write(location, &source.database, keys, options.allow_plaintext)?;
    crate::writer::exact_columns(
        &messages,
        &source.database,
        &source.table,
        crate::writer::MESSAGE_COLUMNS,
    )?;
    let table = quote_identifier(&source.table);
    let session_db = find_database(location, "session.db")?;
    let mut sessions = open_write(location, &session_db, keys, options.allow_plaintext)?;
    check_known_table(&sessions, "SessionTable")?;
    let tx = messages.transaction()?;
    let row = tx
        .query_row(
            &format!("SELECT local_type FROM {table} WHERE local_id=?1"),
            [local],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    let deleted = match row {
        Some(kind) if kind != expected => return Err(ProfileError::InvalidMetadata),
        Some(_) => {
            tx.execute(
                &format!("DELETE FROM {table} WHERE local_id=?1 AND local_type=?2"),
                params![local, expected],
            )? == 1
        }
        None => false,
    };
    let previous = tx
        .query_row(
            &format!(
                "SELECT local_id,create_time,local_type FROM {table} ORDER BY sort_seq DESC,local_id DESC LIMIT 1"
            ),
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
        )
        .optional()?;
    tx.commit()?;
    let tx = sessions.transaction()?;
    let peers = {
        let mut statement = tx.prepare(
            "SELECT username FROM SessionTable WHERE last_msg_locald_id=?1 OR unread_first_pat_msg_local_id=?1",
        )?;
        let names = statement
            .query_map([local], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        names
            .into_iter()
            .filter(|name| format!("Msg_{:x}", Md5::digest(name.as_bytes())) == source.table)
            .collect::<Vec<_>>()
    };
    for peer in peers {
        tx.execute(
            "UPDATE SessionTable SET unread_first_pat_msg_local_id=0,unread_first_pat_msg_sort_seq=0 \
             WHERE username=?1 AND unread_first_pat_msg_local_id=?2",
            params![peer, local],
        )?;
        match previous {
            Some((id, time, kind)) => tx.execute(
                "UPDATE SessionTable SET summary='',last_timestamp=?3,sort_timestamp=?3,last_msg_locald_id=?4,\
                 last_msg_type=?5,last_msg_sub_type=?6,last_msg_sender='',last_sender_display_name='',last_msg_ext_type=0 \
                 WHERE username=?1 AND last_msg_locald_id=?2",
                params![peer, local, time, id, kind & 0x7fff_ffff, kind >> 32],
            )?,
            None => tx.execute(
                "UPDATE SessionTable SET summary='',last_msg_locald_id=0,last_msg_type=0,last_msg_sub_type=0,\
                 last_msg_sender='',last_sender_display_name='',last_msg_ext_type=0 \
                 WHERE username=?1 AND last_msg_locald_id=?2",
                params![peer, local],
            )?,
        };
    }
    tx.commit()?;
    Ok(deleted)
}
