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
    writer::{find_database, open_read, open_write},
    *,
};
use md5::{Digest, Md5};
use rusqlite::{params, Connection, OptionalExtension};

/// The stored `local_type` of a pat line: `(62 << 32) | 49`.
pub const PAT_LOCAL_TYPE: u64 = (62 << 32) | 49;
/// The stored `local_type` of a system notice (recalls, pins, templates,
/// payment and plain notices).
pub(crate) const SYSTEM_NOTICE_LOCAL_TYPE: u64 = 10000;

/// Whether a message's stored fields have the pat line type.
pub(crate) fn is_pat_row(fields: &RawFields) -> bool {
    matches!(fields.get("local_type"), Some(SqlValue::Integer(kind)) if *kind == PAT_LOCAL_TYPE.to_string())
}

/// Whether a message's stored fields have the system-notice type.
pub(crate) fn is_system_notice_row(fields: &RawFields) -> bool {
    matches!(fields.get("local_type"), Some(SqlValue::Integer(kind)) if *kind == SYSTEM_NOTICE_LOCAL_TYPE.to_string())
}

/// A group pat line or system notice has no sender: the official client stores
/// `real_sender_id = Name2Id("")`. Only those rows may name the empty username
/// as their sender.
pub(crate) fn check_sender(sender: &str, fields: &RawFields) -> Result<()> {
    if sender.is_empty() && (is_pat_row(fields) || is_system_notice_row(fields)) {
        Ok(())
    } else {
        crate::projection::identity(sender)
    }
}

/// The `Name2Id` row of a message's sender. The empty username, which only a
/// pat line or system notice may have ([`check_sender`]), maps to the row
/// recall notices use.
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
    let peers = matching_session_peers(&sessions, &source.table, local)?;
    let paired = match peers
        .iter()
        .map(|p| p.username.as_str())
        .find(|p| crate::message_routing::is_business_message_peer(p))
    {
        Some(peer) => inspect_paired_shard(location, keys, peer, source, &table, local, options)?,
        None => PairedShardInfo::default(),
    };
    let tx = messages.transaction()?;
    let row = tx
        .query_row(
            &format!("SELECT local_type,create_time,sort_seq FROM {table} WHERE local_id=?1"),
            [local],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()?;
    let (deleted, deleted_time, deleted_sort) = match row {
        Some((kind, _, _)) if kind != expected => return Err(ProfileError::InvalidMetadata),
        Some((_, time, sort)) => (
            tx.execute(
                &format!("DELETE FROM {table} WHERE local_id=?1 AND local_type=?2"),
                params![local, expected],
            )? == 1,
            time,
            sort,
        ),
        None => (false, None, None),
    };
    let mut previous = latest_row_in_table(&tx, &table)?;
    tx.commit()?;
    if let Some(candidate) = paired.latest {
        if previous.is_none_or(|cur| (candidate.0, candidate.1) > (cur.0, cur.1)) {
            previous = Some(candidate);
        }
    }
    let previous = previous.map(|(_, id, time, kind)| (id, time, kind));
    let expected_type = expected & 0x7fff_ffff;
    let expected_sub = expected >> 32;
    let tx = sessions.transaction()?;
    for peer in peers {
        let clear_pat = peer.unread_pat_local == Some(local)
            && match deleted_sort {
                Some(sort) => peer.unread_pat_sort == Some(sort),
                None => !paired.matching_local.is_some_and(|(other_sort, _, kind)| {
                    kind == expected && peer.unread_pat_sort == Some(other_sort)
                }),
            };
        if clear_pat {
            tx.execute(
                "UPDATE SessionTable SET unread_first_pat_msg_local_id=0,unread_first_pat_msg_sort_seq=0 \
                 WHERE username=?1 AND unread_first_pat_msg_local_id=?2",
                params![peer.username, local],
            )?;
        }
        // In a split chat, another shard can hold a newer live row with the
        // same local_id; leave SessionTable alone when it points there.
        let paired_owns_session =
            paired
                .matching_local
                .is_some_and(|(other_sort, other_time, other_kind)| {
                    peer.last_time == Some(other_time)
                        && (other_kind & 0x7fff_ffff, other_kind >> 32)
                            == (expected_type, expected_sub)
                        && deleted_sort.is_none_or(|sort| other_sort > sort)
                });
        let session_matches_deleted = peer.last_local == Some(local)
            && peer.last_type == Some(expected_type)
            && peer.last_sub == Some(expected_sub)
            && deleted_time.is_none_or(|t| peer.last_time == Some(t))
            && !paired_owns_session;
        if !session_matches_deleted {
            continue;
        }
        match previous {
            Some((id, time, kind)) => tx.execute(
                "UPDATE SessionTable SET summary='',last_timestamp=?3,sort_timestamp=?3,last_msg_locald_id=?4,\
                 last_msg_type=?5,last_msg_sub_type=?6,last_msg_sender='',last_sender_display_name='',last_msg_ext_type=0 \
                 WHERE username=?1 AND last_msg_locald_id=?2",
                params![peer.username, local, time, id, kind & 0x7fff_ffff, kind >> 32],
            )?,
            None => tx.execute(
                "UPDATE SessionTable SET summary='',last_msg_locald_id=0,last_msg_type=0,last_msg_sub_type=0,\
                 last_msg_sender='',last_sender_display_name='',last_msg_ext_type=0 \
                 WHERE username=?1 AND last_msg_locald_id=?2",
                params![peer.username, local],
            )?,
        };
    }
    tx.commit()?;
    Ok(deleted)
}

type PreviousRow = (i64, i64, i64, i64);

struct MatchedSession {
    username: String,
    last_local: Option<i64>,
    last_time: Option<i64>,
    last_type: Option<i64>,
    last_sub: Option<i64>,
    unread_pat_local: Option<i64>,
    unread_pat_sort: Option<i64>,
}

#[derive(Default)]
struct PairedShardInfo {
    latest: Option<PreviousRow>,
    matching_local: Option<(i64, i64, i64)>,
}

fn matching_session_peers(
    sessions: &rusqlite::Connection,
    expected_table: &str,
    local: i64,
) -> Result<Vec<MatchedSession>> {
    let mut statement = sessions.prepare(
        "SELECT username,last_msg_locald_id,last_timestamp,last_msg_type,last_msg_sub_type,\
         unread_first_pat_msg_local_id,unread_first_pat_msg_sort_seq \
         FROM SessionTable WHERE last_msg_locald_id=?1 OR unread_first_pat_msg_local_id=?1",
    )?;
    let rows = statement
        .query_map([local], |r| {
            Ok(MatchedSession {
                username: r.get(0)?,
                last_local: r.get(1)?,
                last_time: r.get(2)?,
                last_type: r.get(3)?,
                last_sub: r.get(4)?,
                unread_pat_local: r.get(5)?,
                unread_pat_sort: r.get(6)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .filter(|row| format!("Msg_{:x}", Md5::digest(row.username.as_bytes())) == expected_table)
        .collect())
}

fn latest_row_in_table(c: &rusqlite::Connection, table: &str) -> Result<Option<PreviousRow>> {
    Ok(c.query_row(
        &format!(
            "SELECT sort_seq,local_id,create_time,local_type FROM {table} \
             WHERE sort_seq IS NOT NULL AND create_time IS NOT NULL AND local_type IS NOT NULL \
             ORDER BY sort_seq DESC,local_id DESC LIMIT 1"
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()?)
}

fn inspect_paired_shard(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    source: &SourceMessageId,
    table: &str,
    local: i64,
    options: &WriteOptions,
) -> Result<PairedShardInfo> {
    let Some(other_db) =
        crate::projection::shards::paired_message_database(location, peer, &source.database)?
    else {
        return Ok(PairedShardInfo::default());
    };
    let other = open_read(location, &other_db, keys, options.allow_plaintext)?;
    let has_table: i64 = other.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [&source.table],
        |r| r.get(0),
    )?;
    if has_table == 0 {
        return Ok(PairedShardInfo::default());
    }
    crate::writer::exact_columns(
        &other,
        &other_db,
        &source.table,
        crate::writer::MESSAGE_COLUMNS,
    )?;
    let latest = latest_row_in_table(&other, table)?;
    let matching_local: Option<(Option<i64>, Option<i64>, Option<i64>)> = other
        .query_row(
            &format!("SELECT sort_seq,create_time,local_type FROM {table} WHERE local_id=?1"),
            [local],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let matching_local = matching_local.and_then(|(s, t, k)| Some((s?, t?, k?)));
    Ok(PairedShardInfo {
        latest,
        matching_local,
    })
}

#[cfg(test)]
mod sender_tests {
    use super::*;

    #[test]
    fn empty_sender_is_allowed_for_pats_and_system_notices_only() {
        let with_type = |kind: u64| {
            let mut fields = RawFields::new();
            fields.insert("local_type".into(), SqlValue::Integer(kind.to_string()));
            fields
        };
        assert!(check_sender("", &with_type(PAT_LOCAL_TYPE)).is_ok());
        assert!(check_sender("", &with_type(SYSTEM_NOTICE_LOCAL_TYPE)).is_ok());
        assert!(matches!(
            check_sender("", &with_type(1)),
            Err(ProfileError::InvalidQuery)
        ));
        assert!(check_sender("peer", &with_type(1)).is_ok());
    }
}
