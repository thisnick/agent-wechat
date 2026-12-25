//! Reconciling a committed message into its desktop session, and into the
//! folded-chats holder row when its chat is folded.
//!
//! The holder row (`SessionTable` `@placeholder_foldgroup`, shown as
//! "Minimized Groups") is merged as Linux 4.1.13.26's `CoCheckMsgBoxMessage`
//! merges it on the message-merge path, for every message saved into a folded
//! chat: incoming, own, synced, system messages and pats. Session repairs of
//! an existing message don't merge it. Each merge:
//!
//! - creates the row on demand (`type` 0, empty `draft`, zero unread markers,
//!   `last_clear_unread_timestamp` 0) and clears any `SessionDeleteTable`
//!   entry for it;
//! - adds the unread the chat got for this message to `unread_count` (pats
//!   and own messages add 0), floored at 0, never recounting other rows;
//! - forces `is_hidden` to 0 and clears the send-failed bits of `status`
//!   (this writer saves only accepted messages, so it never sets them);
//! - when the message is not older than the row's (or the row has no
//!   summary), sets `summary` to the chat's own summary, `last_timestamp` and
//!   `sort_timestamp` to the message time, the last-message type columns, and
//!   `last_msg_sender` to the sender (a group member's ID, not the group's)
//!   with `last_sender_display_name` its remark, nickname or ID ("" for an own
//!   message).
//!
//! Recalls: a later recall rewrites only the chat's own row
//! (`apply_recall_projection`), so the holder keeps the original summary, as
//! on Linux, where `revokemsg` never touches it. A message this profile only
//! ever saved already recalled, whose session shows just the recall notice,
//! goes through [`apply_recalled_message_session_projection`] and doesn't
//! update the holder: on Linux only the original message would have.
//!
//! Linux keeps, within one batch spanning several folded chats, the first
//! chat in username order as the holder's source; this merges each message
//! in turn, so the newest wins. `last_msg_ext_type` stays 0 here, as for the
//! chat's own row. Folding, unfolding, reading or removing a chat never
//! touches the holder row.
use crate::projection::{check_known_table, identity, map_id, ownership, MessageSessionProjection};
use crate::schema::quote_identifier;
use crate::writer::{find_database, find_database_if_present, open_read, open_write};
use crate::*;
use md5::{Digest, Md5};
use rusqlite::{params, OptionalExtension, Transaction};

/// The session row the official client keeps for its folded chats.
const FOLD_HOLDER: &str = "@placeholder_foldgroup";
/// `status` bits a merge clears: the send-failed flags.
const SEND_FAILED: i64 = 0xc00;

/// Reconcile a committed message into a desktop session, preserving drafts,
/// unrelated unread rows and preexisting counter/list discrepancies. It makes no
/// server/phone read request and is retryable after a message-only commit.
/// When the chat is folded and this intent saved the message, the folded-chats
/// holder row (`@placeholder_foldgroup`) is merged in the same transaction.
pub fn apply_message_session_projection(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &MessageSessionProjection,
    options: &WriteOptions,
) -> Result<()> {
    project_message_session(location, keys, input, None, options, true)
}

/// Reconcile a committed message into its desktop session like
/// [`apply_message_session_projection`], also considering `unread_time` (the
/// message's original creation time before media-group normalization) alongside
/// the saved `create_time` and `sort_seq / 1000` when deciding whether the
/// message is newer than `SessionTable.last_clear_unread_timestamp`.
///
/// **Files and records changed:** writes the same `session/session.db` tables
/// as [`apply_message_session_projection`]; `SessionUnreadListTable_1` and
/// `SessionTable.last_timestamp` still record the row's stored `create_time`.
/// Replay and caller obligations are identical to
/// [`apply_message_session_projection`].
pub fn apply_message_session_projection_with_unread_time(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &MessageSessionProjection,
    unread_time: i64,
    options: &WriteOptions,
) -> Result<()> {
    if unread_time < 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    project_message_session(location, keys, input, Some(unread_time), options, true)
}

/// Reconcile a message saved already recalled, whose `summary` is the recall
/// notice, into its desktop session as [`apply_message_session_projection`]
/// does, without merging the folded-chats holder row: only the original
/// message would have reached it, and this profile never held that message.
pub fn apply_recalled_message_session_projection(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &MessageSessionProjection,
    options: &WriteOptions,
) -> Result<()> {
    project_message_session(location, keys, input, None, options, false)
}

fn project_message_session(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &MessageSessionProjection,
    unread_time: Option<i64>,
    options: &WriteOptions,
    merge_holder: bool,
) -> Result<()> {
    ownership(location, keys, options)?;
    identity(&input.peer)?;
    if input.summary.len() > 4 * 1024 * 1024
        || input.source.table != format!("Msg_{:x}", Md5::digest(input.peer.as_bytes()))
    {
        return Err(ProfileError::InvalidMetadata);
    }
    let local = input
        .source
        .local_id
        .parse::<i64>()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    let current = saved_message(location, keys, input, local, options)?;
    let (server, time, kind, sort) = (current.server, current.time, current.kind, current.sort);
    // The official client never counts a pat as unread (`IsUnreadCountable`).
    let pat = kind as u64 == crate::PAT_LOCAL_TYPE;
    // Only the official merge path writes the holder row, so only a message
    // this intent saved is merged into it, never an adopted or repaired one.
    let holder = if merge_holder && input.created_by_this_intent {
        holder_sender(location, keys, input, options)?
    } else {
        None
    };
    let db = find_database(location, "session.db")?;
    let mut c = open_write(location, &db, keys, options.allow_plaintext)?;
    for t in [
        "SessionTable",
        "SessionUnreadListTable_1",
        "SessionUnreadStatTable_1",
    ] {
        check_known_table(&c, t)?;
    }
    let tx = c.transaction()?;
    let session = map_id(&tx, "Name2Id", "user_name", &input.peer)?;
    let old = read_or_create_session(&tx, &input.peer)?;
    if old.0 < 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let unread = tx
        .query_row(
            "SELECT local_id,create_time FROM SessionUnreadListTable_1 \
             WHERE username_id=?1 AND server_id=?2",
            params![session, server],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    if let Some((unread_local, unread_created)) = unread {
        if unread_created != time
            || (unread_local != local
                && !crate::projection::shards::paired_shard_has_server_row(
                    location,
                    keys,
                    &input.peer,
                    &input.source.database,
                    &input.source.table,
                    unread_local,
                    server,
                    time,
                    options,
                )?)
        {
            return Err(ProfileError::InvalidMetadata);
        }
    }
    let old_session = OldSession {
        local: old.1,
        time: old.2,
        summary: &old.4,
        msg_type: old.5,
        msg_sub: old.6,
        first_unread_srv: old.7,
        current_in_unread: unread.is_some(),
        session_name_id: session,
    };
    let (done, replace_last) =
        session_order(location, keys, &tx, input, &old_session, current, options)?;
    if pat && input.created_by_this_intent && !done {
        crate::pats::mark_first_unread_pat(&tx, &input.peer, local, sort)?;
    }
    let effective_unread_time = time.max(sort / 1000).max(unread_time.unwrap_or(time));
    let counted = !input.outgoing
        && input.unread
        && !pat
        && input.created_by_this_intent
        && unread.is_none()
        && !done
        && old.3 < effective_unread_time;
    if counted {
        // A newer sidebar summary is not a read marker: sync may arrive out of
        // order. Only an intent-owned new row and the explicit local clear cutoff
        // permit this addition; imported/adopted rows never regain unread.
        tx.execute(
            "INSERT INTO SessionUnreadListTable_1(username_id,server_id,local_id,create_time)\
             VALUES(?1,?2,?3,?4)",
            params![session, server, local, time],
        )?;
        tx.execute(
            "UPDATE SessionTable SET unread_first_msg_srv_id=CASE WHEN unread_count=0 THEN ?1 \
             ELSE unread_first_msg_srv_id END,unread_count=unread_count+1 WHERE username=?2",
            params![server, input.peer],
        )?;
    }
    if replace_last {
        let sender = if input.peer.ends_with("@chatroom") {
            input.sender.as_deref().unwrap_or("")
        } else {
            ""
        };
        let display = if input.peer.ends_with("@chatroom") {
            input.sender_display.as_deref().unwrap_or("")
        } else {
            ""
        };
        tx.execute(
            "UPDATE SessionTable SET summary=?1,last_timestamp=?2,sort_timestamp=?2,\
             last_msg_locald_id=?3,last_msg_type=?4,last_msg_sub_type=?5,last_msg_sender=?6,\
             last_sender_display_name=?7,last_msg_ext_type=0 WHERE username=?8",
            params![
                input.summary,
                time,
                local,
                kind & 0x7fffffff,
                kind >> 32,
                sender,
                display,
                input.peer
            ],
        )?;
    }
    // The holder's unread follows the chat's. A retry after this transaction
    // committed finds the message as the chat's last message or in its unread
    // list, and skips the holder. An older own, read or pat message arriving
    // out of order has neither marker and merges again: it adds no unread and
    // is older than the holder's columns, so only is_hidden = 0 and the
    // cleared send-failed bits are applied again.
    if let Some(sender) = holder.filter(|_| !done && unread.is_none()) {
        let message = HolderMessage {
            summary: &input.summary,
            time,
            local,
            kind,
            unread: i64::from(counted),
        };
        merge_fold_holder(&tx, &sender, &message)?;
    }
    tx.commit()?;
    Ok(())
}

type SessionSnapshot = (i64, i64, i64, i64, String, i64, i64, i64);

fn read_or_create_session(tx: &rusqlite::Transaction<'_>, peer: &str) -> Result<SessionSnapshot> {
    let old = tx
        .query_row(
            "SELECT unread_count,last_msg_locald_id,last_timestamp,last_clear_unread_timestamp,\
             summary,last_msg_type,last_msg_sub_type,unread_first_msg_srv_id \
             FROM SessionTable WHERE username=?1",
            [peer],
            |r| {
                let number = |i: usize| r.get::<_, Option<i64>>(i).map(Option::unwrap_or_default);
                Ok((
                    number(0)?,
                    number(1)?,
                    number(2)?,
                    number(3)?,
                    r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    number(5)?,
                    number(6)?,
                    number(7)?,
                ))
            },
        )
        .optional()?;
    if old.is_none() {
        tx.execute(
            "INSERT INTO SessionTable(username,type,unread_count,unread_first_msg_srv_id,\
             unread_first_pat_msg_local_id,unread_first_pat_msg_sort_seq,is_hidden,summary,draft,\
             status,last_timestamp,sort_timestamp,last_clear_unread_timestamp,last_msg_locald_id,\
             last_msg_type,last_msg_sub_type,last_msg_sender,last_sender_display_name,\
             last_msg_ext_type)VALUES(?1,0,0,0,0,0,0,'','',0,0,0,0,0,0,0,'','',0)",
            [peer],
        )?;
    }
    Ok(old.unwrap_or_else(|| (0, 0, 0, 0, String::new(), 0, 0, 0)))
}

#[derive(Clone, Copy)]
struct CurrentMessage {
    local: i64,
    server: i64,
    time: i64,
    kind: i64,
    sort: i64,
    origin: i64,
}

struct OldSession<'a> {
    local: i64,
    time: i64,
    summary: &'a str,
    msg_type: i64,
    msg_sub: i64,
    first_unread_srv: i64,
    current_in_unread: bool,
    session_name_id: i64,
}

type ShardRow = (i64, i64, i64, i64);

fn read_shard_row_at(
    location: &ProfileLocation,
    keys: &KeyFile,
    database: &str,
    table: &str,
    local: i64,
    time: i64,
    options: &WriteOptions,
) -> Result<Option<ShardRow>> {
    let conn = open_read(location, database, keys, options.allow_plaintext)?;
    let present: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |r| r.get(0),
    )?;
    if present == 0 {
        return Ok(None);
    }
    crate::writer::exact_columns(&conn, database, table, crate::writer::MESSAGE_COLUMNS)?;
    Ok(conn
        .query_row(
            &format!(
                "SELECT server_id,sort_seq,local_type,origin_source FROM {} \
                 WHERE local_id=?1 AND create_time=?2",
                quote_identifier(table)
            ),
            params![local, time],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?)
}

/// Decide whether `SessionTable` already points at this exact row (`done`) and
/// whether this row should update the session's last-message preview
/// (`replace_last`). Handles split business chats where a newer row in
/// `biz_message_0.db` shares the same second (and possibly the same `local_id`)
/// as an older row in `message_0.db`.
fn session_order(
    location: &ProfileLocation,
    keys: &KeyFile,
    tx: &rusqlite::Transaction<'_>,
    input: &MessageSessionProjection,
    old: &OldSession<'_>,
    current: CurrentMessage,
    options: &WriteOptions,
) -> Result<(bool, bool)> {
    let default_done = old.local == current.local && old.time == current.time;
    let default_replace =
        old.time <= current.time && (old.time < current.time || old.local <= current.local);
    if old.time != current.time {
        return Ok((default_done, default_replace));
    }
    let Some(other_db) = crate::projection::shards::paired_message_database(
        location,
        &input.peer,
        &input.source.database,
    )?
    else {
        return Ok((default_done, default_replace));
    };
    let Some(other_row) = read_shard_row_at(
        location,
        keys,
        &other_db,
        &input.source.table,
        old.local,
        old.time,
        options,
    )?
    else {
        return Ok((default_done, default_replace));
    };
    let same_row = if old.local == current.local {
        Some((current.server, current.sort, current.kind, current.origin))
    } else {
        read_shard_row_at(
            location,
            keys,
            &input.source.database,
            &input.source.table,
            old.local,
            old.time,
            options,
        )?
    };
    let competing: Vec<ShardRow> = [same_row, Some(other_row)]
        .into_iter()
        .flatten()
        .filter(|(sid, _, _, _)| *sid != current.server)
        .collect();
    if competing.is_empty() {
        return Ok((default_done, default_replace));
    }
    let matches_old_type = |(_, _, kind, _): &&ShardRow| {
        (kind & 0x7fff_ffff, kind >> 32) == (old.msg_type, old.msg_sub)
    };
    let typed: Vec<ShardRow> = competing.iter().filter(matches_old_type).copied().collect();
    let active = if typed.is_empty() { &competing } else { &typed };
    let replace_last = active
        .iter()
        .all(|(_, cand_sort, _, _)| *cand_sort <= current.sort);
    if old.local != current.local {
        return Ok((false, replace_last));
    }
    let (other_sid, other_sort, other_kind, other_origin) = other_row;
    if other_sid == current.server {
        return Ok((true, replace_last));
    }
    if other_sort > current.sort {
        return Ok((false, false));
    }
    if old.current_in_unread {
        return Ok((true, replace_last));
    }
    let same_preview = old.summary == input.summary
        && old.msg_type == (current.kind & 0x7fff_ffff)
        && old.msg_sub == (current.kind >> 32);
    if !same_preview {
        return Ok((false, replace_last));
    }
    let other_in_unread: i64 = tx.query_row(
        "SELECT count(*) FROM SessionUnreadListTable_1 WHERE username_id=?1 AND server_id=?2",
        params![old.session_name_id, other_sid],
        |r| r.get(0),
    )?;
    let other_matches_type =
        (other_kind & 0x7fff_ffff, other_kind >> 32) == (old.msg_type, old.msg_sub);
    let done = other_in_unread == 0
        && old.first_unread_srv != other_sid
        && !(other_matches_type && other_origin != current.origin);
    Ok((done, replace_last))
}

/// The saved message's server ID, create time, local type, sort sequence and origin.
fn saved_message(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &MessageSessionProjection,
    local: i64,
    options: &WriteOptions,
) -> Result<CurrentMessage> {
    let database = &input.source.database;
    let messages = open_write(location, database, keys, options.allow_plaintext)?;
    let table = &input.source.table;
    crate::writer::exact_columns(&messages, database, table, crate::writer::MESSAGE_COLUMNS)?;
    let row = messages.query_row(
        &format!(
            "SELECT server_id,create_time,local_type,sort_seq,origin_source FROM {} WHERE local_id=?1",
            quote_identifier(table)
        ),
        [local],
        |r| {
            Ok(CurrentMessage {
                local,
                server: r.get(0)?,
                time: r.get(1)?,
                kind: r.get(2)?,
                sort: r.get(3)?,
                origin: r.get(4)?,
            })
        },
    )?;
    Ok(row)
}

/// The holder row's sender columns for a message in a folded chat.
struct HolderSender {
    sender: String,
    display: String,
}

/// The message a holder merge records.
struct HolderMessage<'a> {
    summary: &'a str,
    time: i64,
    local: i64,
    kind: i64,
    /// The unread the chat got for this message: 0 or 1.
    unread: i64,
}

/// The sender columns for the holder row when the message's chat is folded,
/// read from `contact.db` with the fold rule of
/// [`ProfileReader::thread_folded`]. The lookup is read-only and never fails
/// the session write: a missing `contact.db` or contact row, a database that
/// won't open (no key), or a table it can't read gives `None`, and the
/// holder is skipped. Only an error locating the database is returned.
fn holder_sender(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &MessageSessionProjection,
    options: &WriteOptions,
) -> Result<Option<HolderSender>> {
    let Some(db) = find_database_if_present(location, "contact.db")? else {
        return Ok(None);
    };
    let Ok(c) = open_read(location, &db, keys, options.allow_plaintext) else {
        return Ok(None);
    };
    let row = c
        .query_row(
            "SELECT username,flag,local_type,delete_flag,is_in_chat_room,extra_buffer \
             FROM contact WHERE username=?1",
            [&input.peer],
            crate::reader::raw,
        )
        .optional();
    let Ok(row) = row else {
        return Ok(None);
    };
    let folded = row.is_some_and(|fields| {
        crate::reader::thread_previews::row_folded(&input.peer, &fields) == Some(true)
    });
    if !folded {
        return Ok(None);
    }
    let sender = match &input.sender {
        Some(sender) => sender.clone(),
        // An incoming direct message's sender is the chat.
        None if !input.outgoing && !input.peer.ends_with("@chatroom") => input.peer.clone(),
        None => String::new(),
    };
    let display = if input.outgoing || sender.is_empty() {
        String::new()
    } else {
        let names = c
            .query_row(
                "SELECT remark,nick_name FROM contact WHERE username=?1",
                [&sender],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten();
        let (remark, nick) = names.unwrap_or_default();
        [remark, nick]
            .into_iter()
            .flatten()
            .find(|name| !name.is_empty())
            .unwrap_or_else(|| sender.clone())
    };
    Ok(Some(HolderSender { sender, display }))
}

/// Merge one message into the holder row inside the session transaction.
fn merge_fold_holder(
    tx: &Transaction<'_>,
    sender: &HolderSender,
    message: &HolderMessage<'_>,
) -> Result<()> {
    let existing = tx
        .query_row(
            "SELECT last_timestamp,summary FROM SessionTable WHERE username=?1",
            [FOLD_HOLDER],
            |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let kind = (message.kind & 0x7fff_ffff, message.kind >> 32);
    let Some((last, summary)) = existing else {
        tx.execute(
            "INSERT INTO SessionTable(username,type,unread_count,unread_first_msg_srv_id,\
             unread_first_pat_msg_local_id,unread_first_pat_msg_sort_seq,is_hidden,summary,draft,\
             status,last_timestamp,sort_timestamp,last_clear_unread_timestamp,last_msg_locald_id,\
             last_msg_type,last_msg_sub_type,last_msg_sender,last_sender_display_name,\
             last_msg_ext_type)VALUES(?1,0,?2,0,0,0,0,?3,'',0,?4,?4,0,?5,?6,?7,?8,?9,0)",
            params![
                FOLD_HOLDER,
                message.unread.max(0),
                message.summary,
                message.time,
                message.local,
                kind.0,
                kind.1,
                sender.sender,
                sender.display
            ],
        )?;
        // Linux clears a deletion record for the row it creates. A deletion
        // table of an unknown layout is left alone.
        if check_known_table(tx, "SessionDeleteTable").is_ok() {
            tx.execute(
                "DELETE FROM SessionDeleteTable WHERE username=?1",
                [FOLD_HOLDER],
            )?;
        }
        return Ok(());
    };
    tx.execute(
        "UPDATE SessionTable SET unread_count=MAX(0,coalesce(unread_count,0)+?2),is_hidden=0,\
         status=coalesce(status,0)&~?3 WHERE username=?1",
        params![FOLD_HOLDER, message.unread, SEND_FAILED],
    )?;
    if last.unwrap_or(0) <= message.time || summary.unwrap_or_default().is_empty() {
        tx.execute(
            "UPDATE SessionTable SET summary=?2,last_timestamp=?3,sort_timestamp=?3,\
             last_msg_locald_id=?4,last_msg_type=?5,last_msg_sub_type=?6,last_msg_sender=?7,\
             last_sender_display_name=?8,last_msg_ext_type=0 WHERE username=?1",
            params![
                FOLD_HOLDER,
                message.summary,
                message.time,
                message.local,
                kind.0,
                kind.1,
                sender.sender,
                sender.display
            ],
        )?;
    }
    Ok(())
}
