//! Narrow incoming plain-text projection into an initialized official profile.
//! Callers must persist an application intent before entry and recover it before
//! advancing a native sync checkpoint. Message/session transactions are separate;
//! retries reconcile the same server identity rather than resend anything.
use crate::{
    keys::verify_first_page,
    schema::{inspect, inspect_named_table, message_table, quote_identifier},
    snapshot::configure_cipher,
    KeyFile, ProfileError, ProfileLocation, Result, SourceMessageId,
};
use md5::{Digest, Md5};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path, time::Duration};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IncomingText {
    pub peer: String,
    pub own_username: String,
    pub server_message_id: String,
    pub server_sequence: i64,
    pub create_time: i64,
    pub content: String,
    pub source_xml: String,
    pub unread: bool,
}
#[derive(Clone, Debug)]
pub struct WriteOptions {
    pub exclusive_ownership_confirmed: bool,
    pub allow_plaintext: bool,
    /// Reference to the caller's already durable apply intent, never a SyncKey.
    pub durable_intent_id: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedText {
    pub source_id: SourceMessageId,
    pub message_inserted: bool,
    pub session_projected: bool,
    pub cross_database_atomic: bool,
}

pub(crate) fn open_write(
    location: &ProfileLocation,
    rel: &str,
    keys: &KeyFile,
    allow_plaintext: bool,
) -> Result<Connection> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
    let c = open_keyed(location, rel, keys, allow_plaintext, flags)?;
    c.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY;",
    )?;
    Ok(c)
}
/// Open one profile database read-only, as [`open_write`] checks it, for a
/// lookup that writes nothing.
pub(crate) fn open_read(
    location: &ProfileLocation,
    rel: &str,
    keys: &KeyFile,
    allow_plaintext: bool,
) -> Result<Connection> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let c = open_keyed(location, rel, keys, allow_plaintext, flags)?;
    c.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(c)
}
fn open_keyed(
    location: &ProfileLocation,
    rel: &str,
    keys: &KeyFile,
    allow_plaintext: bool,
    flags: rusqlite::OpenFlags,
) -> Result<Connection> {
    if !crate::keys::valid_relative_path(rel) {
        return Err(ProfileError::InvalidQuery);
    }
    let path = location.storage.join(rel);
    let canonical = fs::canonicalize(&path)?;
    if !canonical.starts_with(&location.storage) || canonical != path {
        return Err(ProfileError::UnsupportedFile);
    }
    let m = fs::symlink_metadata(&path)?;
    if !m.is_file() || wechat_platform::is_link(&m) {
        return Err(ProfileError::UnsupportedFile);
    }
    let mut page = [0u8; 4096];
    fs::File::open(&path)?.read_exact(&mut page)?;
    let c = Connection::open_with_flags(&path, flags | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    c.busy_timeout(Duration::from_secs(2))?;
    if &page[..16] == b"SQLite format 3\0" {
        if !allow_plaintext {
            return Err(ProfileError::KeyUnavailable(rel.into()));
        }
    } else {
        let k = keys
            .databases
            .get(rel)
            .ok_or_else(|| ProfileError::KeyUnavailable(rel.into()))?;
        if !verify_first_page(&page, k.raw_page_key.expose(), &k.salt) {
            return Err(ProfileError::KeyMismatch(rel.into()));
        }
        configure_cipher(&c, &k.raw_page_key, rel)?;
    }
    c.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })
    .map_err(|_| ProfileError::KeyMismatch(rel.into()))?;
    Ok(c)
}
pub(crate) const MESSAGE_COLUMNS: &[&str] = &[
    "local_id",
    "server_id",
    "local_type",
    "sort_seq",
    "real_sender_id",
    "create_time",
    "status",
    "upload_status",
    "download_status",
    "server_seq",
    "origin_source",
    "source",
    "message_content",
    "compress_content",
    "packed_info_data",
    "WCDB_CT_message_content",
    "WCDB_CT_source",
];
const SESSION_COLUMNS: &[&str] = &[
    "username",
    "type",
    "unread_count",
    "unread_first_msg_srv_id",
    "unread_first_pat_msg_local_id",
    "unread_first_pat_msg_sort_seq",
    "is_hidden",
    "summary",
    "draft",
    "status",
    "last_timestamp",
    "sort_timestamp",
    "last_clear_unread_timestamp",
    "last_msg_locald_id",
    "last_msg_type",
    "last_msg_sub_type",
    "last_msg_sender",
    "last_sender_display_name",
    "last_msg_ext_type",
];
pub(crate) fn exact_columns(
    c: &Connection,
    db: &str,
    table: &str,
    expected: &[&str],
) -> Result<crate::TableSchema> {
    // A message shard may have one table per conversation. Validate the
    // target table without rebuilding the schema report for every conversation.
    let t = if message_table(table) {
        inspect_named_table(c, table)?
    } else {
        inspect(c, db)?.tables.into_iter().find(|t| t.name == table)
    }
    .ok_or_else(|| ProfileError::UnsupportedSchema(db.into()))?;
    if !t.triggers.is_empty() || !expected_columns(table, &t.columns, expected) {
        return Err(ProfileError::UnsupportedSchema(db.into()));
    }
    Ok(t)
}
/// Whether `table` has the `expected` columns, declared as the official client
/// declares them.
pub(crate) fn expected_columns(
    table: &str,
    columns: &[crate::ColumnSchema],
    expected: &[&str],
) -> bool {
    if columns.len() != expected.len()
        || !columns
            .iter()
            .all(|col| expected.contains(&col.name.as_str()))
    {
        return false;
    }
    for col in columns {
        let ty = if [
            "username",
            "user_name",
            "source",
            "message_content",
            "compress_content",
            "summary",
            "draft",
            "last_msg_sender",
            "last_sender_display_name",
        ]
        .contains(&col.name.as_str())
        {
            "TEXT"
        } else if col.name == "packed_info_data" {
            "BLOB"
        } else {
            "INTEGER"
        };
        let pk = if col.name == "local_id" && crate::schema::message_table(table)
            || col.name == "user_name" && table == "Name2Id"
            || col.name == "username" && table == "SessionTable"
            || col.name == "username_id" && table == "SessionUnreadListTable_1"
        {
            1
        } else if col.name == "server_id" && table == "SessionUnreadListTable_1" {
            2
        } else {
            0
        };
        let default = if col.name.starts_with("WCDB_CT_") {
            Some("NULL")
        } else {
            None
        };
        if !col.declared_type.eq_ignore_ascii_case(ty)
            || col.primary_key_position != pk
            || col.not_null
            || col.hidden != 0
            || col
                .default_sql
                .as_deref()
                .map(str::to_ascii_uppercase)
                .as_deref()
                != default
        {
            return false;
        }
    }
    true
}
fn var(mut n: u64, out: &mut Vec<u8>) {
    while n >= 128 {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn packed(from: i64, to: i64) -> Result<Vec<u8>> {
    if from <= 0 || to <= 0 {
        return Err(ProfileError::InvalidMetadata);
    }
    let mut v = vec![8];
    var(from as u64, &mut v);
    v.push(16);
    var(to as u64, &mut v);
    v.extend([88, 0]);
    Ok(v)
}
pub(crate) fn find_database(location: &ProfileLocation, basename: &str) -> Result<String> {
    find_database_if_present(location, basename)?
        .ok_or_else(|| ProfileError::UnsupportedSchema(basename.into()))
}
/// The one database named `basename`, or `None` when the profile has none.
/// More than one is still an error.
pub(crate) fn find_database_if_present(
    location: &ProfileLocation,
    basename: &str,
) -> Result<Option<String>> {
    fn walk(
        root: &Path,
        here: &Path,
        name: &str,
        out: &mut Vec<String>,
        depth: usize,
    ) -> Result<()> {
        if depth > 16 {
            return Err(ProfileError::ResourceLimit);
        }
        for e in fs::read_dir(here)? {
            let e = e?;
            let m = fs::symlink_metadata(e.path())?;
            if wechat_platform::is_link(&m) {
                return Err(ProfileError::UnsupportedFile);
            }
            if m.is_dir() {
                walk(root, &e.path(), name, out, depth + 1)?;
            } else if e.file_name() == name {
                out.push(
                    e.path()
                        .strip_prefix(root)
                        .map_err(|_| ProfileError::InvalidProfile)?
                        .to_str()
                        .ok_or(ProfileError::InvalidProfile)?
                        .replace('\\', "/"),
                );
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(
        &location.storage,
        &location.storage,
        basename,
        &mut found,
        0,
    )?;
    if found.len() > 1 {
        return Err(ProfileError::UnsupportedSchema(basename.into()));
    }
    Ok(found.pop())
}
/// Count numbered shard files with `prefix` (`<prefix><digits>.db`) under `db_storage`.
pub(crate) fn count_message_shards(location: &ProfileLocation, prefix: &str) -> Result<usize> {
    fn visit(
        path: &Path,
        prefix: &str,
        depth: usize,
        count: &mut usize,
        entries: &mut usize,
    ) -> Result<()> {
        if depth > 16 {
            return Err(ProfileError::ResourceLimit);
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            *entries += 1;
            if *entries > 16384 {
                return Err(ProfileError::ResourceLimit);
            }
            let metadata = fs::symlink_metadata(entry.path())?;
            if wechat_platform::is_link(&metadata) {
                return Err(ProfileError::UnsupportedFile);
            }
            if metadata.is_dir() {
                visit(&entry.path(), prefix, depth + 1, count, entries)?;
            } else if let Some(name) = entry.file_name().to_str() {
                if crate::message_routing::is_numbered_shard(name, prefix) {
                    *count += 1;
                }
            }
        }
        Ok(())
    }
    let (mut count, mut entries) = (0, 0);
    visit(&location.storage, prefix, 0, &mut count, &mut entries)?;
    Ok(count)
}

/// Refuse implicit rotation/routing when another shard exists in `prefix`'s family.
pub(crate) fn require_single_shard_family(location: &ProfileLocation, prefix: &str) -> Result<()> {
    if count_message_shards(location, prefix)? == 1 {
        Ok(())
    } else {
        Err(ProfileError::WritesUnsupported)
    }
}

/// Refuse writes when `prefix`'s shard family has rotated past one shard.
pub(crate) fn require_unrotated_shard_family(
    location: &ProfileLocation,
    prefix: &str,
) -> Result<()> {
    if count_message_shards(location, prefix)? <= 1 {
        Ok(())
    } else {
        Err(ProfileError::WritesUnsupported)
    }
}

/// The single writable message database for `peer`, refusing writes if its
/// shard family has rotated past ordinal zero (or, for a business peer, if the
/// ordinary shard family it may also read legacy rows from has rotated).
pub(crate) fn require_writable_message_shard(
    location: &ProfileLocation,
    peer: &str,
) -> Result<String> {
    let prefix = crate::message_routing::message_shard_prefix(peer);
    require_single_shard_family(location, prefix)?;
    if crate::message_routing::is_business_message_peer(peer) {
        require_unrotated_shard_family(location, crate::message_routing::ORDINARY_SHARD_PREFIX)?;
    }
    find_database(
        location,
        crate::message_routing::primary_message_basename(peer),
    )
}

/// Every readable primary shard that may hold rows for `peer`, with `peer`'s
/// canonical shard first. Business peers also include `message_0.db` when
/// present so older rows written there remain visible to lookups, recalls,
/// expansions and replay reconciliation without being rewritten.
pub(crate) fn message_lookup_databases(
    location: &ProfileLocation,
    peer: &str,
) -> Result<Vec<String>> {
    if crate::message_routing::is_business_message_peer(peer) {
        require_unrotated_shard_family(location, crate::message_routing::BIZ_SHARD_PREFIX)?;
        require_unrotated_shard_family(location, crate::message_routing::ORDINARY_SHARD_PREFIX)?;
        let mut dbs = Vec::with_capacity(2);
        if let Some(biz) =
            find_database_if_present(location, crate::message_routing::BIZ_SHARD_BASENAME)?
        {
            dbs.push(biz);
        }
        if let Some(ordinary) =
            find_database_if_present(location, crate::message_routing::ORDINARY_SHARD_BASENAME)?
        {
            dbs.push(ordinary);
        }
        if dbs.is_empty() {
            return Err(ProfileError::UnsupportedSchema(
                crate::message_routing::BIZ_SHARD_BASENAME.into(),
            ));
        }
        Ok(dbs)
    } else {
        require_single_shard_family(location, crate::message_routing::ORDINARY_SHARD_PREFIX)?;
        Ok(vec![find_database(
            location,
            crate::message_routing::ORDINARY_SHARD_BASENAME,
        )?])
    }
}

/// The legacy ordinary message database for a business peer when present, so
/// writers can check for older rows without moving them.
pub(crate) fn legacy_ordinary_message_database(
    location: &ProfileLocation,
    peer: &str,
) -> Result<Option<String>> {
    if !crate::message_routing::is_business_message_peer(peer) {
        return Ok(None);
    }
    require_unrotated_shard_family(location, crate::message_routing::ORDINARY_SHARD_PREFIX)?;
    find_database_if_present(location, crate::message_routing::ORDINARY_SHARD_BASENAME)
}
/// Supports only the verified existing direct-chat incoming text family. It does
/// not allocate new chats/maps, infer sort collisions, update FTS or project
/// unknown media/system commands. A partial error may follow a committed message
/// transaction; recover by retrying the same durable input.
#[expect(clippy::too_many_lines)]
pub fn apply_incoming_text(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &IncomingText,
    options: &WriteOptions,
) -> Result<AppliedText> {
    if !options.exclusive_ownership_confirmed {
        return Err(ProfileError::SnapshotRequired);
    }
    if options.durable_intent_id.is_empty() || options.durable_intent_id.len() > 256 {
        return Err(ProfileError::InvalidQuery);
    }
    if keys.account_binding != location.account {
        return Err(ProfileError::AccountMismatch);
    }
    if input.peer.is_empty()
        || input.peer == input.own_username
        || input.peer.ends_with("@chatroom")
        || input.peer.len() > 512
        || input.own_username.is_empty()
        || input.own_username.len() > 512
        || input.content.len() > 1024 * 1024
        || input.source_xml.len() > 1024 * 1024
        || input.content.contains('\0')
        || input.source_xml.contains('\0')
        || input.create_time <= 0
        || input.server_sequence < 0
    {
        return Err(ProfileError::WritesUnsupported);
    }
    let sid = input
        .server_message_id
        .parse::<u64>()
        .map_err(|_| ProfileError::InvalidQuery)?;
    if sid == 0 {
        return Err(ProfileError::InvalidQuery);
    }
    let signed = sid as i64;
    let sort = input
        .create_time
        .checked_mul(1000)
        .ok_or(ProfileError::InvalidQuery)?;
    let message_db = require_writable_message_shard(location, &input.peer)?;
    let session_db = find_database(location, "session.db")?;
    let mut messages = open_write(location, &message_db, keys, options.allow_plaintext)?;
    let mut sessions = open_write(location, &session_db, keys, options.allow_plaintext)?;
    let table = format!("Msg_{:x}", Md5::digest(input.peer.as_bytes()));
    let table_schema = exact_columns(&messages, &message_db, &table, MESSAGE_COLUMNS)?;
    let expected_indexes = [
        ("_SERVERID", vec!["server_id"]),
        ("_SORTSEQ", vec!["sort_seq"]),
        ("_TYPE_SEQ", vec!["local_type", "sort_seq"]),
        ("_SENDERID", vec!["real_sender_id"]),
    ];
    if table_schema.indexes.len() != 4
        || !expected_indexes.iter().all(|(suffix, columns)| {
            table_schema.indexes.iter().any(|i| {
                i.name == format!("{table}{suffix}")
                    && !i.unique
                    && !i.partial
                    && i.columns.iter().map(|s| s.as_deref()).collect::<Vec<_>>()
                        == columns.iter().map(|s| Some(*s)).collect::<Vec<_>>()
            })
        })
    {
        return Err(ProfileError::UnsupportedSchema(message_db));
    }
    let local_id = table_schema
        .columns
        .iter()
        .find(|column| column.name == "local_id")
        .ok_or_else(|| ProfileError::UnsupportedSchema(message_db.clone()))?;
    if local_id.declared_type.to_uppercase() != "INTEGER"
        || local_id.primary_key_position != 1
        || !table_schema
            .definition
            .as_ref()
            .is_some_and(|s| s.to_uppercase().contains("AUTOINCREMENT"))
    {
        return Err(ProfileError::UnsupportedSchema(message_db));
    }
    exact_columns(&sessions, &session_db, "SessionTable", SESSION_COLUMNS)?;
    exact_columns(
        &sessions,
        &session_db,
        "SessionUnreadListTable_1",
        &["username_id", "server_id", "local_id", "create_time"],
    )?;
    exact_columns(
        &messages,
        &message_db,
        "Name2Id",
        &["user_name", "is_session"],
    )?;
    exact_columns(&sessions, &session_db, "Name2Id", &["user_name"])?;
    let sender = messages
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [&input.peer],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .ok_or(ProfileError::WritesUnsupported)?;
    let recipient = messages
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [&input.own_username],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .ok_or(ProfileError::WritesUnsupported)?;
    let session_name = sessions
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [&input.peer],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .ok_or(ProfileError::WritesUnsupported)?;
    let current=sessions.query_row("SELECT unread_count,last_msg_sender,last_sender_display_name,last_timestamp,sort_timestamp FROM SessionTable WHERE username=?1",[&input.peer],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))).optional()?.ok_or(ProfileError::WritesUnsupported)?;
    if current.0 < 0 || !current.1.is_empty() || !current.2.is_empty() {
        return Err(ProfileError::WritesUnsupported);
    }
    let packed = packed(sender, recipient)?;
    let source = crate::compression::compress(input.source_xml.as_bytes())?;
    let q = quote_identifier(&table);
    let primary_has_sid: i64 = messages.query_row(
        &format!("SELECT count(*) FROM {q} WHERE server_id=?1"),
        [signed],
        |r| r.get(0),
    )?;
    let legacy = if primary_has_sid == 0 {
        check_legacy_incoming_text(location, keys, input, &table, signed, sort, options)?
    } else {
        None
    };
    let (result_db, local, inserted) = if let Some((legacy_db, legacy_local)) = legacy {
        (legacy_db, legacy_local, false)
    } else {
        let tx = messages.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing=tx.query_row(&format!("SELECT local_id,local_type,sort_seq,real_sender_id,create_time,status,upload_status,download_status,server_seq,origin_source,source,message_content,compress_content,packed_info_data,WCDB_CT_message_content,WCDB_CT_source FROM {q} WHERE server_id=?1"),[signed],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,i64>(6)?,r.get::<_,i64>(7)?,r.get::<_,i64>(8)?,r.get::<_,i64>(9)?,r.get::<_,Vec<u8>>(10)?,r.get::<_,String>(11)?,r.get::<_,String>(12)?,r.get::<_,Vec<u8>>(13)?,r.get::<_,i64>(14)?,r.get::<_,i64>(15)?))).optional()?;
        let (local, inserted) = if let Some(r) = existing {
            let duplicates: i64 = tx.query_row(
                &format!("SELECT count(*) FROM {q} WHERE server_id=?1"),
                [signed],
                |r| r.get(0),
            )?;
            if duplicates != 1
                || (r.1, r.2, r.3, r.4, r.5, r.6, r.7, r.8, r.9)
                    != (
                        1,
                        sort,
                        sender,
                        input.create_time,
                        3,
                        0,
                        0,
                        input.server_sequence,
                        2,
                    )
                || crate::compression::decompress(&r.10).as_deref()
                    != Some(input.source_xml.as_bytes())
                || r.11 != input.content
                || !r.12.is_empty()
                || r.13 != packed
                || r.14 != 0
                || r.15 != 4
            {
                return Err(ProfileError::InvalidMetadata);
            }
            (r.0, false)
        } else {
            let collisions: i64 = tx.query_row(
                &format!("SELECT count(*) FROM {q} WHERE sort_seq=?1"),
                [sort],
                |r| r.get(0),
            )?;
            if collisions != 0
                || crate::projection::shards::legacy_sort_seq_exists(
                    location,
                    keys,
                    &input.peer,
                    &table,
                    sort,
                    options,
                )?
            {
                return Err(ProfileError::WritesUnsupported);
            }
            tx.execute(&format!("INSERT INTO {q}(server_id,local_type,sort_seq,real_sender_id,create_time,status,upload_status,download_status,server_seq,origin_source,source,message_content,compress_content,packed_info_data,WCDB_CT_message_content,WCDB_CT_source)VALUES(?1,1,?2,?3,?4,3,0,0,?5,2,?6,?7,'',?8,0,4)"),params![signed,sort,sender,input.create_time,input.server_sequence,source,input.content,packed])?;
            (tx.last_insert_rowid(), true)
        };
        tx.commit()?;
        (message_db, local, inserted)
    };
    let tx = sessions.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let unread_existing=tx.query_row("SELECT local_id,create_time FROM SessionUnreadListTable_1 WHERE username_id=?1 AND server_id=?2",params![session_name,signed],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;
    if let Some((unread_local, unread_created)) = unread_existing {
        if unread_created != input.create_time
            || (unread_local != local
                && !crate::projection::shards::paired_shard_has_server_row(
                    location,
                    keys,
                    &input.peer,
                    &result_db,
                    &table,
                    unread_local,
                    signed,
                    input.create_time,
                    options,
                )?)
        {
            return Err(ProfileError::InvalidMetadata);
        }
    }
    // Never resurrect an unread entry already consumed by a later official read.
    // The summary ID is the durable evidence that this exact projection completed.
    let already_projected=tx.query_row("SELECT last_msg_locald_id,last_timestamp,last_clear_unread_timestamp,summary FROM SessionTable WHERE username=?1",[&input.peer],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?)))?;
    let mut done = already_projected.0 == local && already_projected.1 == input.create_time;
    if done {
        if let Some(other_db) =
            crate::projection::shards::paired_message_database(location, &input.peer, &result_db)?
        {
            if paired_shard_competes_for_text(
                location,
                keys,
                &tx,
                &other_db,
                &table,
                (session_name, local, input.create_time, signed, sort),
                already_projected.3 != input.content,
                options,
            )? {
                done = false;
            }
        }
    }
    if input.unread && unread_existing.is_none() && !done {
        if already_projected.1 > input.create_time || already_projected.2 >= input.create_time {
            return Err(ProfileError::WritesUnsupported);
        }
        tx.execute("INSERT INTO SessionUnreadListTable_1(username_id,server_id,local_id,create_time)VALUES(?1,?2,?3,?4)",params![session_name,signed,local,input.create_time])?;
        tx.execute("UPDATE SessionTable SET unread_first_msg_srv_id=CASE WHEN unread_count=0 THEN ?1 ELSE unread_first_msg_srv_id END,unread_count=unread_count+1 WHERE username=?2",params![signed,input.peer])?;
    }
    if current.3 <= input.create_time && current.4 <= input.create_time {
        tx.execute("UPDATE SessionTable SET summary=?1,last_timestamp=?2,sort_timestamp=?2,last_msg_locald_id=?3,last_msg_type=1,last_msg_sub_type=0,last_msg_ext_type=0 WHERE username=?4",params![input.content,input.create_time,local,input.peer])?;
    }
    tx.commit()?;
    Ok(AppliedText {
        source_id: SourceMessageId {
            database: result_db,
            table,
            local_id: local.to_string(),
        },
        message_inserted: inserted,
        session_projected: true,
        cross_database_atomic: false,
    })
}

fn check_legacy_incoming_text(
    location: &ProfileLocation,
    keys: &KeyFile,
    input: &IncomingText,
    table: &str,
    signed: i64,
    sort: i64,
    options: &WriteOptions,
) -> Result<Option<(String, i64)>> {
    let Some(legacy_db) = legacy_ordinary_message_database(location, &input.peer)? else {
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
    exact_columns(&legacy, &legacy_db, table, MESSAGE_COLUMNS)?;
    let q = quote_identifier(table);
    let existing = legacy
        .query_row(
            &format!(
                "SELECT local_id,local_type,sort_seq,real_sender_id,create_time,status,\
                 upload_status,download_status,server_seq,origin_source,source,message_content,\
                 compress_content,packed_info_data,WCDB_CT_message_content,WCDB_CT_source \
                 FROM {q} WHERE server_id=?1"
            ),
            [signed],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, Vec<u8>>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, String>(12)?,
                    r.get::<_, Vec<u8>>(13)?,
                    r.get::<_, i64>(14)?,
                    r.get::<_, i64>(15)?,
                ))
            },
        )
        .optional()?;
    let Some(r) = existing else {
        return Ok(None);
    };
    let duplicates: i64 = legacy.query_row(
        &format!("SELECT count(*) FROM {q} WHERE server_id=?1"),
        [signed],
        |r| r.get(0),
    )?;
    let sender: i64 = legacy
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [&input.peer],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(ProfileError::InvalidMetadata)?;
    let recipient: i64 = legacy
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [&input.own_username],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(ProfileError::InvalidMetadata)?;
    let legacy_packed = packed(sender, recipient)?;
    if duplicates != 1
        || (r.1, r.2, r.3, r.4, r.5, r.6, r.7, r.8, r.9)
            != (
                1,
                sort,
                sender,
                input.create_time,
                3,
                0,
                0,
                input.server_sequence,
                2,
            )
        || crate::compression::decompress(&r.10).as_deref() != Some(input.source_xml.as_bytes())
        || r.11 != input.content
        || !r.12.is_empty()
        || r.13 != legacy_packed
        || r.14 != 0
        || r.15 != 4
    {
        return Err(ProfileError::InvalidMetadata);
    }
    Ok(Some((legacy_db, r.0)))
}

#[allow(clippy::too_many_arguments)]
fn paired_shard_competes_for_text(
    location: &ProfileLocation,
    keys: &KeyFile,
    tx: &rusqlite::Transaction<'_>,
    other_db: &str,
    table: &str,
    ids: (i64, i64, i64, i64, i64),
    summary_differs: bool,
    options: &WriteOptions,
) -> Result<bool> {
    let (session_name, local, time, signed, sort) = ids;
    let other = open_read(location, other_db, keys, options.allow_plaintext)?;
    let present: i64 = other.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [table],
        |r| r.get(0),
    )?;
    if present == 0 {
        return Ok(false);
    }
    exact_columns(&other, other_db, table, MESSAGE_COLUMNS)?;
    let row: Option<(i64, i64)> = other
        .query_row(
            &format!(
                "SELECT server_id,sort_seq FROM {} WHERE local_id=?1 AND create_time=?2",
                quote_identifier(table)
            ),
            params![local, time],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((other_sid, other_sort)) = row.filter(|(sid, _)| *sid != signed) else {
        return Ok(false);
    };
    if other_sort >= sort {
        return Ok(false);
    }
    if summary_differs {
        return Ok(true);
    }
    let other_in_unread: i64 = tx.query_row(
        "SELECT count(*) FROM SessionUnreadListTable_1 WHERE username_id=?1 AND server_id=?2",
        params![session_name, other_sid],
        |r| r.get(0),
    )?;
    Ok(other_in_unread > 0)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadProjection {
    pub removed_unread_rows: usize,
    pub unread_count_before: i64,
    pub unread_count_after: i64,
    pub exact_ids_only: bool,
}
/// Project only the selected source-qualified incoming observations. This is
/// desktop-local state: it neither acknowledges consumer events nor sends a read
/// receipt to the phone. Counter/list discrepancies already present are retained
/// by subtracting only removed rows rather than rebuilding from list cardinality.
pub fn mark_read_messages(
    location: &ProfileLocation,
    keys: &KeyFile,
    thread: &str,
    ids: &[SourceMessageId],
    options: &WriteOptions,
) -> Result<ReadProjection> {
    if !options.exclusive_ownership_confirmed {
        return Err(ProfileError::SnapshotRequired);
    }
    if options.durable_intent_id.is_empty()
        || ids.is_empty()
        || ids.len() > 200
        || thread.is_empty()
        || thread.len() > 512
    {
        return Err(ProfileError::InvalidQuery);
    }
    if keys.account_binding != location.account {
        return Err(ProfileError::AccountMismatch);
    }
    let target = format!("Msg_{:x}", Md5::digest(thread.as_bytes()));
    let mut identities = std::collections::BTreeSet::new();
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        if id.table != target {
            return Err(ProfileError::InvalidQuery);
        }
        let local = id
            .local_id
            .parse::<i64>()
            .map_err(|_| ProfileError::InvalidQuery)?;
        let c = open_write(location, &id.database, keys, options.allow_plaintext)?;
        exact_columns(&c, &id.database, &target, MESSAGE_COLUMNS)?;
        let row = c
            .query_row(
                &format!(
                    "SELECT server_id,create_time FROM {} WHERE local_id=?1",
                    quote_identifier(&target)
                ),
                [local],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .ok_or(ProfileError::InvalidQuery)?;
        if row.0 == 0 {
            return Err(ProfileError::WritesUnsupported);
        }
        identities.insert((row.0, local, row.1));
    }
    let rel = find_database(location, "session.db")?;
    let mut c = open_write(location, &rel, keys, options.allow_plaintext)?;
    exact_columns(&c, &rel, "SessionTable", SESSION_COLUMNS)?;
    exact_columns(
        &c,
        &rel,
        "SessionUnreadListTable_1",
        &["username_id", "server_id", "local_id", "create_time"],
    )?;
    exact_columns(&c, &rel, "Name2Id", &["user_name"])?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let nameid = tx
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [thread],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .ok_or(ProfileError::WritesUnsupported)?;
    let (before, first) = tx
        .query_row(
            "SELECT unread_count,unread_first_msg_srv_id FROM SessionTable WHERE username=?1",
            [thread],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
        .ok_or(ProfileError::WritesUnsupported)?;
    if before < 0 {
        return Err(ProfileError::WritesUnsupported);
    }
    let mut removed = 0;
    let mut removed_first = false;
    for (server, local, time) in identities {
        let existing=tx.query_row("SELECT local_id,create_time FROM SessionUnreadListTable_1 WHERE username_id=?1 AND server_id=?2",params![nameid,server],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;
        if let Some((l, t)) = existing {
            if (l, t) != (local, time) {
                return Err(ProfileError::WritesUnsupported);
            }
            removed+=tx.execute("DELETE FROM SessionUnreadListTable_1 WHERE username_id=?1 AND server_id=?2 AND local_id=?3 AND create_time=?4",params![nameid,server,local,time])?;
            removed_first |= server == first;
        }
    }
    let after = before.saturating_sub(removed as i64).max(0);
    if removed > 0 {
        let next = if removed_first {
            if after == 0 {
                0
            } else {
                tx.query_row("SELECT server_id FROM SessionUnreadListTable_1 WHERE username_id=?1 ORDER BY create_time,local_id,server_id LIMIT 1",[nameid],|r|r.get::<_,i64>(0)).optional()?.unwrap_or(0)
            }
        } else {
            first
        };
        tx.execute(
            "UPDATE SessionTable SET unread_count=?1,unread_first_msg_srv_id=?2 WHERE username=?3",
            params![after, next, thread],
        )?;
    }
    tx.commit()?;
    Ok(ReadProjection {
        removed_unread_rows: removed,
        unread_count_before: before,
        unread_count_after: after,
        exact_ids_only: true,
    })
}

#[cfg(test)]
mod database_path_tests {
    use super::*;
    #[test]
    fn discovered_databases_use_the_key_manifests_portable_names() {
        let temporary = tempfile::tempdir().unwrap();
        let account = temporary.path().join("account");
        let database = account.join("db_storage/nested/session.db");
        fs::create_dir_all(database.parent().unwrap()).unwrap();
        fs::write(&database, b"fixture").unwrap();
        let location = ProfileLocation::new(account).unwrap();
        assert_eq!(
            find_database(&location, "session.db").unwrap(),
            "nested/session.db"
        );
    }
}
