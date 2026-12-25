//! Cross-shard lookup, legacy replay reconciliation and sort-sequence
//! selection across `message/message_0.db` and `message/biz_message_0.db`.
use super::{identity, ownership, row_values, var_out};
use crate::{schema::quote_identifier, writer::open_read, *};
use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};
use rusqlite::{params, types::Value, OptionalExtension};

/// Look up `sid` in a legacy `message_0.db` row for a business peer so a
/// replay of an older misplaced row reconciles in place instead of inserting a
/// duplicate into `biz_message_0.db`.
pub(super) fn check_legacy_business_replay(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &MessageProjection,
    table: &str,
    sid: i64,
    options: &WriteOptions,
) -> Result<Option<AppliedMessage>> {
    let Some(legacy_db) = crate::writer::legacy_ordinary_message_database(location, &input.peer)?
    else {
        return Ok(None);
    };
    let legacy = open_read(location, &legacy_db, keys, options.allow_plaintext)?;
    let present: i64 = legacy.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |r| r.get(0),
    )?;
    if present == 0 {
        return Ok(None);
    }
    crate::writer::exact_columns(&legacy, &legacy_db, table, crate::writer::MESSAGE_COLUMNS)?;
    let ids = legacy
        .prepare(&format!(
            "SELECT local_id FROM {} WHERE server_id=?1 LIMIT 2",
            quote_identifier(table)
        ))?
        .query_map([sid], |r| r.get::<_, i64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if ids.len() > 1 {
        return Err(ProfileError::InvalidMetadata);
    }
    let Some(&local) = ids.first() else {
        return Ok(None);
    };
    let lookup_id = |name: &str| -> Result<i64> {
        legacy
            .query_row(
                "SELECT rowid FROM Name2Id WHERE user_name=?1",
                [name],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(ProfileError::InvalidMetadata)
    };
    let sender = lookup_id(&input.sender)?;
    let from = lookup_id(&input.from)?;
    let to = lookup_id(&input.to)?;
    let mut fields = input.fields.clone();
    for name in [
        "local_id",
        "server_id",
        "real_sender_id",
        "packed_info_data",
    ] {
        if fields.contains_key(name) {
            return Err(ProfileError::InvalidMetadata);
        }
    }
    let mut packed = vec![8];
    var_out(from as u64, &mut packed);
    packed.push(16);
    var_out(to as u64, &mut packed);
    packed.extend(&input.packed_other_fields);
    fields.insert("server_id".into(), SqlValue::Integer(sid.to_string()));
    fields.insert(
        "real_sender_id".into(),
        SqlValue::Integer(sender.to_string()),
    );
    fields.insert(
        "packed_info_data".into(),
        SqlValue::Blob(STANDARD.encode(packed)),
    );
    let cols = fields.keys().cloned().collect::<Vec<_>>();
    let stored = row_values(&legacy, table, &cols, "local_id", &Value::Integer(local))?;
    if !stored.is_some_and(|stored| crate::compression::same_message_fields(&stored, &fields)) {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(Some(AppliedMessage {
        source_id: SourceMessageId {
            database: legacy_db,
            table: table.into(),
            local_id: local.to_string(),
        },
        inserted: false,
    }))
}

/// Whether `sort` is already occupied in a business peer's legacy `message_0.db`
/// table, preventing cross-shard `sort_seq` collisions in split chats.
pub(crate) fn legacy_sort_seq_exists(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    table: &str,
    sort: i64,
    options: &WriteOptions,
) -> Result<bool> {
    let Some(legacy_db) = crate::writer::legacy_ordinary_message_database(location, peer)? else {
        return Ok(false);
    };
    let legacy = open_read(location, &legacy_db, keys, options.allow_plaintext)?;
    let present: i64 = legacy.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |r| r.get(0),
    )?;
    if present == 0 {
        return Ok(false);
    }
    crate::writer::exact_columns(&legacy, &legacy_db, table, crate::writer::MESSAGE_COLUMNS)?;
    let count: i64 = legacy.query_row(
        &format!(
            "SELECT count(*) FROM {} WHERE sort_seq=?1",
            quote_identifier(table)
        ),
        [sort],
        |r| r.get(0),
    )?;
    Ok(count != 0)
}

/// Find exact rows matching `server_id` across the peer's supported message
/// shard(s), canonical shard first (`biz_message_0.db` then `message_0.db` for
/// business peers). Any single shard holding more than one matching row fails
/// with `InvalidMetadata`.
pub(crate) fn find_projected_messages(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    server_id: &str,
    options: &WriteOptions,
) -> Result<Vec<SourceMessageId>> {
    ownership(location, keys, options)?;
    identity(peer)?;
    let sid = server_id
        .parse::<u64>()
        .map_err(|_| ProfileError::InvalidMetadata)?;
    if sid == 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let table = format!("Msg_{:x}", Md5::digest(peer.as_bytes()));
    let databases = crate::writer::message_lookup_databases(location, peer)?;
    let mut found = Vec::new();
    for db in databases {
        let c = open_read(location, &db, keys, options.allow_plaintext)?;
        let present = c.query_row(
            "SELECT count(*)FROM sqlite_master WHERE type='table' AND name=?1",
            [&table],
            |r| r.get::<_, i64>(0),
        )?;
        if present == 0 {
            continue;
        }
        crate::writer::exact_columns(&c, &db, &table, crate::writer::MESSAGE_COLUMNS)?;
        let ids = c
            .prepare(&format!(
                "SELECT local_id FROM {} WHERE server_id=?1 LIMIT 2",
                quote_identifier(&table)
            ))?
            .query_map([sid as i64], |r| r.get::<_, i64>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if ids.len() > 1 {
            return Err(ProfileError::InvalidMetadata);
        }
        if let Some(id) = ids.into_iter().next() {
            found.push(SourceMessageId {
                database: db,
                table: table.clone(),
                local_id: id.to_string(),
            });
        }
    }
    Ok(found)
}

/// Find one exact server identity in the peer's supported message shard(s).
/// Business peers search `biz_message_0.db` first and then legacy rows in
/// `message_0.db`. Duplicate server IDs within any single shard fail; if a
/// taken-over profile holds one copy in each file (e.g. an official-client row
/// in `biz_message_0.db` alongside an older daemon row in `message_0.db`), the
/// canonical `biz_message_0.db` row is preferred. This never adopts a first
/// match from a rotated shard family.
pub fn find_projected_message(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    server_id: &str,
    options: &WriteOptions,
) -> Result<Option<SourceMessageId>> {
    Ok(
        find_projected_messages(location, keys, peer, server_id, options)?
            .into_iter()
            .next(),
    )
}

/// Choose the first unused millisecond slot in this message's second, or retain
/// the already stored slot for a replay. This is an independent collision policy
/// within the observed native 1000-slots/second representation, not a recovered
/// native rollover algorithm. As in the official client, a second in which a
/// group of photos and videos in the same chat started belongs to that group,
/// so the message moves to the next second in which no group started. Caller
/// holds the lease through insertion.
pub fn choose_message_sort_sequence(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    server_id: &str,
    time: i64,
    options: &WriteOptions,
) -> Result<i64> {
    ownership(location, keys, options)?;
    identity(peer)?;
    if time < 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut base = time.checked_mul(1000).ok_or(ProfileError::ResourceLimit)?;
    let _ = base.checked_add(999).ok_or(ProfileError::ResourceLimit)?;
    let table = format!("Msg_{:x}", Md5::digest(peer.as_bytes()));
    if let Some(id) = find_projected_message(location, keys, peer, server_id, options)? {
        let c = open_read(location, &id.database, keys, options.allow_plaintext)?;
        let value = c.query_row(
            &format!(
                "SELECT create_time,sort_seq FROM {} WHERE local_id=?1",
                quote_identifier(&table)
            ),
            [id.local_id
                .parse::<i64>()
                .map_err(|_| ProfileError::InvalidMetadata)?],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )?;
        if value.0 != time {
            return Err(ProfileError::InvalidMetadata);
        }
        return Ok(value.1);
    }
    let databases = crate::writer::message_lookup_databases(location, peer)?;
    let mut connections = Vec::with_capacity(databases.len());
    for db in &databases {
        let c = open_read(location, db, keys, options.allow_plaintext)?;
        let present = c.query_row(
            "SELECT count(*)FROM sqlite_master WHERE type='table' AND name=?1",
            [&table],
            |r| r.get::<_, i64>(0),
        )? > 0;
        connections.push((c, present));
    }
    // Past 64 seconds in a row that each started a group, the message takes
    // the 65th second anyway rather than fail the sync that brought it.
    for _ in 0..64 {
        let mut reserved = false;
        for (c, _) in &connections {
            if crate::media_groups::group_reserved_second(c, peer, base)? {
                reserved = true;
                break;
            }
        }
        if !reserved {
            break;
        }
        base = base.checked_add(1000).ok_or(ProfileError::ResourceLimit)?;
    }
    let end = base.checked_add(999).ok_or(ProfileError::ResourceLimit)?;
    let mut used = std::collections::BTreeSet::new();
    for (c, present) in &connections {
        if !present {
            continue;
        }
        let mut statement = c.prepare(&format!(
            "SELECT sort_seq FROM {} WHERE sort_seq BETWEEN ?1 AND ?2",
            quote_identifier(&table)
        ))?;
        for slot in statement.query_map(params![base, end], |r| r.get::<_, i64>(0))? {
            used.insert(slot?);
        }
    }
    (base..=end)
        .find(|n| !used.contains(n))
        .ok_or(ProfileError::ResourceLimit)
}

/// For a business peer, return the paired message shard (`message_0.db` when
/// `current_database` is `biz_message_0.db`, or `biz_message_0.db` when
/// `current_database` is `message_0.db`), if present on disk. Returns `None`
/// for non-business peers.
pub(crate) fn paired_message_database(
    location: &ProfileLocation,
    peer: &str,
    current_database: &str,
) -> Result<Option<String>> {
    if !crate::message_routing::is_business_message_peer(peer) {
        return Ok(None);
    }
    let other_basename = match current_database.rsplit('/').next() {
        Some(crate::message_routing::BIZ_SHARD_BASENAME) => {
            crate::message_routing::ORDINARY_SHARD_BASENAME
        }
        Some(crate::message_routing::ORDINARY_SHARD_BASENAME) => {
            crate::message_routing::BIZ_SHARD_BASENAME
        }
        _ => return Ok(None),
    };
    crate::writer::find_database_if_present(location, other_basename)
}

/// Whether a split business chat holds a strictly newer row (`sort_seq > sort`)
/// at the same `(local_id, create_time)` in the paired message shard. Callers
/// updating `SessionTable` by `(username, last_msg_locald_id, last_timestamp)`
/// skip the update when `true` so an older row cannot overwrite a newer preview.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paired_shard_has_newer_row(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    source: &SourceMessageId,
    local: i64,
    created: i64,
    sort: i64,
    options: &WriteOptions,
) -> Result<bool> {
    let Some(other_db) = paired_message_database(location, peer, &source.database)? else {
        return Ok(false);
    };
    let other = open_read(location, &other_db, keys, options.allow_plaintext)?;
    let present: i64 = other.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [&source.table],
        |r| r.get(0),
    )?;
    if present == 0 {
        return Ok(false);
    }
    crate::writer::exact_columns(
        &other,
        &other_db,
        &source.table,
        crate::writer::MESSAGE_COLUMNS,
    )?;
    let count: i64 = other.query_row(
        &format!(
            "SELECT count(*) FROM {} WHERE local_id=?1 AND create_time=?2 AND sort_seq>?3",
            quote_identifier(&source.table)
        ),
        params![local, created, sort],
        |r| r.get(0),
    )?;
    Ok(count != 0)
}

/// Whether the paired message shard of a split business chat holds a row with
/// the exact `(local_id, server_id, create_time)` tuple. Used to accept an
/// existing `SessionUnreadListTable_1` entry written for the other shard's copy
/// of the same `server_id` when a redelivery resolves to the canonical shard.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paired_shard_has_server_row(
    location: &ProfileLocation,
    keys: &KeyFile,
    peer: &str,
    current_database: &str,
    table: &str,
    local: i64,
    server: i64,
    created: i64,
    options: &WriteOptions,
) -> Result<bool> {
    let Some(other_db) = paired_message_database(location, peer, current_database)? else {
        return Ok(false);
    };
    let other = open_read(location, &other_db, keys, options.allow_plaintext)?;
    let present: i64 = other.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |r| r.get(0),
    )?;
    if present == 0 {
        return Ok(false);
    }
    crate::writer::exact_columns(&other, &other_db, table, crate::writer::MESSAGE_COLUMNS)?;
    let count: i64 = other.query_row(
        &format!(
            "SELECT count(*) FROM {} WHERE local_id=?1 AND server_id=?2 AND create_time=?3",
            quote_identifier(table)
        ),
        params![local, server, created],
        |r| r.get(0),
    )?;
    Ok(count != 0)
}
