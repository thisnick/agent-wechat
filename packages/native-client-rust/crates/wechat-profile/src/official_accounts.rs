//! Official Accounts read queries, targeted multi-shard message paging, and
//! `bizattrsync` attribute writeback against the official `contact.db` (`contact`
//! and `biz_info` tables).

use crate::known_tables::check_known_table;
use crate::peer_metadata::has_table;
use crate::projection::{identity, ownership, proto_chunks, proto_var, var_out};
use crate::reader::{name_map, raw, shard};
use crate::schema::quote_identifier;
use crate::writer::{find_database, open_write};
use crate::{
    DatabaseState, KeyFile, Message, ProfileError, ProfileLocation, ProfileReader, Result,
    SourceMessageId, TableSchema, WriteOptions,
};
use md5::{Digest as _, Md5};
use rusqlite::{params, types::ValueRef, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

const MAX_OFFICIAL_ACCOUNTS: usize = 10_000;
const MAX_FIELD_TEXT_BYTES: usize = 256 * 1024;
const MAX_EXTRA_BYTES: usize = 1024 * 1024;
const MAX_MESSAGE_PAGE: usize = 500;

/// `extra_buffer` field numbers read/written for Official Accounts.
const SIGNATURE_FIELD: u32 = 4;
const VERIFY_INFO_FIELD: u32 = 9;
const SERVICE_TYPE_FIELD: u32 = 13;

const REQUIRED_MESSAGE_COLUMNS: &[&str] = &[
    "local_id",
    "server_id",
    "local_type",
    "create_time",
    "real_sender_id",
    "message_content",
    "source",
    "WCDB_CT_message_content",
    "WCDB_CT_source",
];

/// One Official Account row read from `contact` joined with `biz_info` in `contact.db`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountRow {
    /// WeChat username (for example `gh_…`, or a verified system account ID).
    pub username: String,
    /// Numeric primary key from `contact.id`.
    pub local_id: String,
    /// Display name from `contact.nick_name`.
    pub nickname: Option<String>,
    /// Local remark from `contact.remark`.
    pub remark: Option<String>,
    /// Public WeChat alias from `contact.alias`.
    pub alias: Option<String>,
    /// Small avatar URL from `contact.small_head_url`.
    pub small_head_url: Option<String>,
    /// Full-size avatar URL from `contact.big_head_url`.
    pub big_head_url: Option<String>,
    /// Bitmask from `contact.flag` (`0x1` followed, `0x40` starred, `0x200` muted, `0x800` pinned).
    pub flag: i64,
    /// Verification bitmask from `contact.verify_flag` (`& 8 != 0` for Official Accounts).
    pub verify_flag: i64,
    /// Deletion flag from `contact.delete_flag` (`0` for active rows).
    pub delete_flag: i64,
    /// Account introduction / signature from `contact.extra_buffer` field 4.
    pub signature: Option<String>,
    /// Verification description from `contact.extra_buffer` field 9.
    pub verify_info: Option<String>,
    /// Service type (`0` Subscription Account, `1` Service Account) from `biz_info.type` or `extra_buffer` field 13.
    pub service_type: i32,
    /// Connector message acceptance flags from `biz_info.accept_type`.
    pub accept_type: i32,
    /// Enterprise child type from `biz_info.child_type`.
    pub child_type: i32,
    /// Brand flags from `biz_info.brand_flag`.
    pub brand_flag: u32,
    /// Home URL from `biz_info.home_url`.
    pub home_url: Option<String>,
    /// Last attribute sync version stored in `biz_info.sync_version`.
    pub sync_version: Option<String>,
    /// JSON external metadata (including `MMBizMenu` and `VerifySource`) from `biz_info.external_info`.
    pub external_info: Option<String>,
    /// Brand info JSON from `biz_info.brand_info`.
    pub brand_info: Option<String>,
    /// Brand icon URL from `biz_info.brand_icon_url`.
    pub brand_icon_url: Option<String>,
    /// Brand list metadata from `biz_info.brand_list`.
    pub brand_list: Option<String>,
    /// Parent enterprise username from `biz_info.belong`.
    pub belong: Option<String>,
}

/// Keyset position for paginating messages across Official Account chats without
/// coupling the cursor to the reader's snapshot generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountMessageCursor {
    /// Unix timestamp in seconds (`create_time`) of the boundary message.
    pub create_time: i64,
    /// Relative message database path (for example `message/biz_message_0.db`).
    pub database: String,
    /// Message table name (`Msg_<md5>`).
    pub table: String,
    /// Positive `local_id` of the boundary message.
    pub local_id: i64,
}

/// Attribute updates produced by `bizattrsync` to persist into `contact` and `biz_info`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialAccountAttributeUpdate {
    /// Target Official Account username.
    pub username: String,
    /// Updated display name (`contact.nick_name`).
    pub nickname: Option<String>,
    /// Updated public alias (`contact.alias`).
    pub alias: Option<String>,
    /// Updated small avatar URL (`contact.small_head_url`).
    pub small_head_url: Option<String>,
    /// Updated large avatar URL (`contact.big_head_url`).
    pub big_head_url: Option<String>,
    /// Updated introduction / signature (`contact.extra_buffer` field 4).
    pub signature: Option<String>,
    /// Updated verification description (`contact.extra_buffer` field 9).
    pub verify_info: Option<String>,
    /// Updated service type (`biz_info.type` and `contact.extra_buffer` field 13).
    pub service_type: Option<i32>,
    /// Updated brand flag (`biz_info.brand_flag`).
    pub brand_flag: Option<u32>,
    /// Updated external JSON (`biz_info.external_info`).
    pub external_info: Option<String>,
    /// Updated brand info (`biz_info.brand_info`).
    pub brand_info: Option<String>,
    /// Updated brand icon URL (`biz_info.brand_icon_url`).
    pub brand_icon_url: Option<String>,
    /// Updated sync version token (`biz_info.sync_version`).
    pub sync_version: Option<String>,
}

fn non_empty_text(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<String>> {
    Ok(match row.get_ref(index)? {
        ValueRef::Text(bytes) if bytes.len() <= MAX_FIELD_TEXT_BYTES => std::str::from_utf8(bytes)
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        _ => None,
    })
}

fn opt_i64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<i64>> {
    Ok(match row.get_ref(index)? {
        ValueRef::Integer(v) => Some(v),
        _ => None,
    })
}

struct ExtraSummary {
    signature: Option<String>,
    verify_info: Option<String>,
    service_type: Option<i32>,
}

fn decode_extra(bytes: &[u8]) -> ExtraSummary {
    let mut out = ExtraSummary {
        signature: None,
        verify_info: None,
        service_type: None,
    };
    let Ok(chunks) = proto_chunks(bytes) else {
        return out;
    };
    for chunk in chunks {
        match (chunk.field, chunk.wire) {
            (4, 2) => {
                if chunk.value.len() <= MAX_FIELD_TEXT_BYTES {
                    if let Ok(s) = std::str::from_utf8(chunk.value) {
                        if !s.is_empty() {
                            out.signature = Some(s.to_owned());
                        }
                    }
                }
            }
            (9, 2) => {
                if chunk.value.len() <= MAX_FIELD_TEXT_BYTES {
                    if let Ok(s) = std::str::from_utf8(chunk.value) {
                        if !s.is_empty() {
                            out.verify_info = Some(s.to_owned());
                        }
                    }
                }
            }
            (13, 0) => {
                let mut pos = 0;
                if let Ok(v) = proto_var(chunk.value, &mut pos) {
                    out.service_type = Some(v as u32 as i32);
                }
            }
            _ => {}
        }
    }
    out
}

/// Official Account usernames never carry an `@` domain suffix (groups use `@chatroom`,
/// Mini Programs use `@app`, WeCom uses `@openim` / `@kefu.openim`, etc.).
fn is_non_official_domain(username: &str) -> bool {
    username.contains('@')
}

fn has_required_message_columns(table: &TableSchema) -> bool {
    REQUIRED_MESSAGE_COLUMNS
        .iter()
        .all(|name| table.columns.iter().any(|c| c.name == *name))
}

fn validate_cursor(cursor: &OfficialAccountMessageCursor) -> Result<()> {
    if cursor.local_id <= 0
        || !shard(&cursor.database)
        || cursor.table.len() != 36
        || !cursor.table.starts_with("Msg_")
        || !cursor.table[4..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(ProfileError::InvalidCursor);
    }
    Ok(())
}

struct MessageCandidate {
    create_time: i64,
    database: String,
    table: String,
    local_id: i64,
    chat: String,
}

fn candidate_order_desc(a: &MessageCandidate, b: &MessageCandidate) -> Ordering {
    b.create_time
        .cmp(&a.create_time)
        .then_with(|| b.database.cmp(&a.database))
        .then_with(|| b.table.cmp(&a.table))
        .then_with(|| b.local_id.cmp(&a.local_id))
}

fn scan_table_candidates(
    connection: &Connection,
    database: &str,
    table_name: &str,
    chat: &str,
    message_type: Option<i64>,
    before: Option<&OfficialAccountMessageCursor>,
    limit: usize,
) -> Result<Vec<MessageCandidate>> {
    let quoted = quote_identifier(table_name);
    let mut out = Vec::new();
    let collect_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, i64)> {
        Ok((row.get(0)?, row.get(1)?))
    };
    let rows: Vec<(i64, i64)> = match before {
        None => {
            let sql = format!(
                "SELECT local_id,create_time FROM {quoted} \
                 WHERE (?1 IS NULL OR (local_type & 2147483647) = ?1) \
                 ORDER BY create_time DESC, local_id DESC LIMIT ?2"
            );
            connection
                .prepare(&sql)?
                .query_map(params![message_type, limit as i64], collect_row)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        }
        Some(cursor) => {
            match (database, table_name).cmp(&(cursor.database.as_str(), cursor.table.as_str())) {
                Ordering::Less => {
                    let sql = format!(
                        "SELECT local_id,create_time FROM {quoted} \
                         WHERE (?1 IS NULL OR (local_type & 2147483647) = ?1) \
                         AND create_time <= ?2 \
                         ORDER BY create_time DESC, local_id DESC LIMIT ?3"
                    );
                    connection
                        .prepare(&sql)?
                        .query_map(
                            params![message_type, cursor.create_time, limit as i64],
                            collect_row,
                        )?
                        .collect::<std::result::Result<Vec<_>, _>>()?
                }
                Ordering::Greater => {
                    let sql = format!(
                        "SELECT local_id,create_time FROM {quoted} \
                         WHERE (?1 IS NULL OR (local_type & 2147483647) = ?1) \
                         AND create_time < ?2 \
                         ORDER BY create_time DESC, local_id DESC LIMIT ?3"
                    );
                    connection
                        .prepare(&sql)?
                        .query_map(
                            params![message_type, cursor.create_time, limit as i64],
                            collect_row,
                        )?
                        .collect::<std::result::Result<Vec<_>, _>>()?
                }
                Ordering::Equal => {
                    let sql = format!(
                        "SELECT local_id,create_time FROM {quoted} \
                         WHERE (?1 IS NULL OR (local_type & 2147483647) = ?1) \
                         AND (create_time < ?2 OR (create_time = ?2 AND local_id < ?3)) \
                         ORDER BY create_time DESC, local_id DESC LIMIT ?4"
                    );
                    connection
                        .prepare(&sql)?
                        .query_map(
                            params![
                                message_type,
                                cursor.create_time,
                                cursor.local_id,
                                limit as i64
                            ],
                            collect_row,
                        )?
                        .collect::<std::result::Result<Vec<_>, _>>()?
                }
            }
        }
    };
    for (local_id, create_time) in rows {
        if local_id <= 0 {
            return Err(ProfileError::InvalidMetadata);
        }
        out.push(MessageCandidate {
            create_time,
            database: database.to_owned(),
            table: table_name.to_owned(),
            local_id,
            chat: chat.to_owned(),
        });
    }
    Ok(out)
}

fn read_contact_and_biz(
    connection: &Connection,
    has_biz: bool,
    max_blob_bytes: usize,
    username_filter: Option<&str>,
) -> Result<Vec<OfficialAccountRow>> {
    let biz_select = if has_biz {
        "b.type,b.accept_type,b.child_type,b.brand_flag,b.home_url,b.sync_version,\
         b.external_info,b.brand_info,b.brand_icon_url,b.brand_list,b.belong"
    } else {
        "NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL"
    };
    let biz_join = if has_biz {
        "LEFT JOIN biz_info b ON b.username = c.username"
    } else {
        ""
    };
    let where_clause = if username_filter.is_some() {
        "c.username = ?1 AND (coalesce(c.verify_flag, 0) & 8) != 0 \
         AND (c.delete_flag IS NULL OR c.delete_flag = 0)"
    } else {
        "(coalesce(c.verify_flag, 0) & 8) != 0 AND (coalesce(c.flag, 0) & 1) != 0 \
         AND (c.delete_flag IS NULL OR c.delete_flag = 0)"
    };
    let sql = format!(
        "SELECT c.id,c.username,c.nick_name,c.remark,c.alias,c.small_head_url,c.big_head_url,\
         coalesce(c.flag,0),coalesce(c.verify_flag,0),coalesce(c.delete_flag,0),\
         CASE WHEN length(c.extra_buffer)<={max_blob_bytes} THEN c.extra_buffer END,\
         {biz_select} \
         FROM contact c {biz_join} \
         WHERE {where_clause} \
         ORDER BY c.username ASC, c.id ASC \
         LIMIT {}",
        MAX_OFFICIAL_ACCOUNTS + 1
    );
    let mut statement = connection.prepare(&sql)?;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Option<OfficialAccountRow>> {
        let Some(username) = non_empty_text(row, 1)? else {
            return Ok(None);
        };
        if is_non_official_domain(&username) {
            return Ok(None);
        }
        let id = row.get::<_, i64>(0)?;
        let extra_bytes = match row.get_ref(10)? {
            ValueRef::Blob(b) | ValueRef::Text(b) => Some(b),
            _ => None,
        };
        let extra = extra_bytes.map(decode_extra).unwrap_or(ExtraSummary {
            signature: None,
            verify_info: None,
            service_type: None,
        });
        let biz_type = opt_i64(row, 11)?.and_then(|v| i32::try_from(v).ok());
        let service_type = biz_type.or(extra.service_type).unwrap_or(0);
        let accept_type = opt_i64(row, 12)?
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(0);
        let child_type = opt_i64(row, 13)?
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(0);
        let brand_flag = opt_i64(row, 14)?
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        Ok(Some(OfficialAccountRow {
            username,
            local_id: id.to_string(),
            nickname: non_empty_text(row, 2)?,
            remark: non_empty_text(row, 3)?,
            alias: non_empty_text(row, 4)?,
            small_head_url: non_empty_text(row, 5)?,
            big_head_url: non_empty_text(row, 6)?,
            flag: row.get(7)?,
            verify_flag: row.get(8)?,
            delete_flag: row.get(9)?,
            signature: extra.signature,
            verify_info: extra.verify_info,
            service_type,
            accept_type,
            child_type,
            brand_flag,
            home_url: non_empty_text(row, 15)?,
            sync_version: non_empty_text(row, 16)?,
            external_info: non_empty_text(row, 17)?,
            brand_info: non_empty_text(row, 18)?,
            brand_icon_url: non_empty_text(row, 19)?,
            brand_list: non_empty_text(row, 20)?,
            belong: non_empty_text(row, 21)?,
        }))
    };
    let mut rows = Vec::new();
    let mut seen_usernames = BTreeSet::new();
    let mut raw_count = 0usize;
    let iter = if let Some(username) = username_filter {
        statement.query_map([username], map_row)?
    } else {
        statement.query_map([], map_row)?
    };
    for item in iter {
        raw_count += 1;
        if raw_count > MAX_OFFICIAL_ACCOUNTS {
            return Err(ProfileError::ResourceLimit);
        }
        if let Some(row) = item? {
            if seen_usernames.insert(row.username.clone()) {
                rows.push(row);
            }
        }
    }
    Ok(rows)
}

impl ProfileReader {
    fn open_official_contact_db(&self) -> Result<(crate::snapshot::ReadConnection<'_>, bool)> {
        let mut candidates = self
            .snapshot
            .inventory
            .iter()
            .filter(|item| item.relative_path.rsplit('/').next() == Some("contact.db"));
        let database = candidates
            .next()
            .ok_or_else(|| ProfileError::UnsupportedSchema("contact.db".into()))?;
        if candidates.next().is_some() {
            return Err(ProfileError::UnsupportedSchema("contact.db".into()));
        }
        match database.state {
            DatabaseState::KeyUnavailable => {
                return Err(ProfileError::KeyUnavailable(database.relative_path.clone()));
            }
            DatabaseState::KeyMismatch => {
                return Err(ProfileError::KeyMismatch(database.relative_path.clone()));
            }
            _ => {}
        }
        let schema = self
            .schemas
            .iter()
            .find(|schema| schema.database == database.relative_path)
            .ok_or_else(|| ProfileError::UnsupportedSchema(database.relative_path.clone()))?;
        if !has_table(
            schema,
            "contact",
            &[
                "id",
                "username",
                "nick_name",
                "remark",
                "alias",
                "small_head_url",
                "big_head_url",
                "flag",
                "delete_flag",
                "verify_flag",
                "extra_buffer",
            ],
        )? {
            return Err(ProfileError::UnsupportedSchema(
                database.relative_path.clone(),
            ));
        }
        let has_biz = has_table(
            schema,
            "biz_info",
            &[
                "username",
                "type",
                "accept_type",
                "child_type",
                "brand_flag",
                "home_url",
                "sync_version",
                "external_info",
                "brand_info",
                "brand_icon_url",
                "brand_list",
                "belong",
            ],
        )?;
        let connection = self.snapshot.open(&database.relative_path)?;
        Ok((connection, has_biz))
    }

    /// List every followed Official Account in `contact.db` (`verify_flag & 8 != 0`,
    /// `flag & 1 != 0`, non-deleted), joined with `biz_info`. Includes verified
    /// system Official Accounts whose usernames do not start with `gh_`.
    pub fn official_accounts(&self) -> Result<Vec<OfficialAccountRow>> {
        let (connection, has_biz) = self.open_official_contact_db()?;
        let transaction = connection
            .is_autocommit()
            .then(|| connection.unchecked_transaction())
            .transpose()?;
        let result = read_contact_and_biz(
            &connection,
            has_biz,
            self.snapshot.options.max_blob_bytes,
            None,
        );
        if let Some(transaction) = transaction {
            transaction.rollback()?;
        }
        result
    }

    /// Read one Official Account row from `contact.db` by exact `username`.
    /// Returns `Ok(None)` when the row does not exist, is deleted, or does not
    /// carry the Official Account verification flag (`verify_flag & 8`).
    pub fn official_account(&self, username: &str) -> Result<Option<OfficialAccountRow>> {
        if username.is_empty()
            || username.len() > 256
            || username.contains('\0')
            || is_non_official_domain(username)
        {
            return Err(ProfileError::InvalidQuery);
        }
        let (connection, has_biz) = self.open_official_contact_db()?;
        let transaction = connection
            .is_autocommit()
            .then(|| connection.unchecked_transaction())
            .transpose()?;
        let result = read_contact_and_biz(
            &connection,
            has_biz,
            self.snapshot.options.max_blob_bytes,
            Some(username),
        )
        .map(|rows| rows.into_iter().next());
        if let Some(transaction) = transaction {
            transaction.rollback()?;
        }
        result
    }

    /// Read messages belonging only to `chats` (optionally filtered by `message_type`)
    /// across all readable message shards (`biz_message_*.db` and `message_*.db`),
    /// ordered newest-first by `(create_time DESC, database DESC, table DESC, local_id DESC)`
    /// and continuing strictly after `before`.
    ///
    /// Queries only the `Msg_<md5(chat)>` tables for `chats` without scanning unrelated
    /// direct or group chat tables, and decodes message payloads only for the top `limit` rows.
    pub fn official_account_messages(
        &self,
        chats: &[String],
        own_username: Option<&str>,
        message_type: Option<i64>,
        before: Option<&OfficialAccountMessageCursor>,
        limit: usize,
    ) -> Result<Vec<Message>> {
        if limit == 0 || limit > MAX_MESSAGE_PAGE || chats.len() > MAX_OFFICIAL_ACCOUNTS {
            return Err(ProfileError::InvalidQuery);
        }
        if let Some(cursor) = before {
            validate_cursor(cursor)?;
        }
        if let Some(own) = own_username {
            if own.is_empty() || own.len() > 4096 || own.contains('\0') {
                return Err(ProfileError::InvalidQuery);
            }
        }
        if chats.is_empty() {
            return Ok(Vec::new());
        }
        let mut table_to_chat: BTreeMap<String, &str> = BTreeMap::new();
        for chat in chats {
            if chat.is_empty()
                || chat.len() > 256
                || chat.contains('\0')
                || is_non_official_domain(chat)
            {
                return Err(ProfileError::InvalidQuery);
            }
            let hash = format!("msg_{:x}", Md5::digest(chat.as_bytes()));
            table_to_chat.insert(hash, chat.as_str());
        }
        let shards: Vec<_> = self
            .snapshot
            .inventory
            .iter()
            .filter(|db| shard(&db.relative_path))
            .collect();
        if shards.iter().any(|db| db.state != DatabaseState::Readable) {
            return Err(ProfileError::KeyUnavailable("message shards".into()));
        }
        if shards.len() > 128 {
            return Err(ProfileError::InvalidQuery);
        }
        let mut candidates: Vec<MessageCandidate> = Vec::new();
        for db in &shards {
            let schema = self
                .schemas
                .iter()
                .find(|s| s.database == db.relative_path)
                .ok_or(ProfileError::InvalidMetadata)?;
            let matched: Vec<(&str, &TableSchema)> = schema
                .tables
                .iter()
                .filter_map(|table| {
                    let chat = table_to_chat.get(&table.name.to_ascii_lowercase())?;
                    Some((*chat, table))
                })
                .collect();
            if matched.is_empty() {
                continue;
            }
            let connection = self.snapshot.open(&db.relative_path)?;
            for (chat, table) in matched {
                if !has_required_message_columns(table) {
                    return Err(ProfileError::UnsupportedSchema(db.relative_path.clone()));
                }
                let mut batch = scan_table_candidates(
                    &connection,
                    &db.relative_path,
                    &table.name,
                    chat,
                    message_type,
                    before,
                    limit,
                )?;
                candidates.append(&mut batch);
            }
        }
        candidates.sort_by(candidate_order_desc);
        candidates.truncate(limit);
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let mut by_db: BTreeMap<&str, Vec<(usize, &MessageCandidate)>> = BTreeMap::new();
        for (idx, item) in candidates.iter().enumerate() {
            by_db
                .entry(item.database.as_str())
                .or_default()
                .push((idx, item));
        }
        let mut hydrated: Vec<Option<Message>> = (0..candidates.len()).map(|_| None).collect();
        for (database, items) in by_db {
            let connection = self.snapshot.open(database)?;
            let names = name_map(&connection)?;
            for (idx, item) in items {
                let sql = format!(
                    "SELECT * FROM {} WHERE local_id=?1",
                    quote_identifier(&item.table)
                );
                let fields = connection
                    .query_row(&sql, [item.local_id], raw)
                    .optional()?
                    .ok_or(ProfileError::NotCached)?;
                let id = SourceMessageId {
                    database: item.database.clone(),
                    table: item.table.clone(),
                    local_id: item.local_id.to_string(),
                };
                let msg = self.message_record(
                    fields,
                    &id,
                    Some(item.chat.clone()),
                    own_username,
                    &names,
                )?;
                hydrated[idx] = Some(msg);
            }
        }
        Ok(hydrated.into_iter().flatten().collect())
    }
}

fn merge_extra_buffer(
    existing: Option<&[u8]>,
    signature: Option<&str>,
    verify_info: Option<&str>,
    service_type: Option<i32>,
) -> Result<Option<Vec<u8>>> {
    let mut fields: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    if let Some(raw_bytes) = existing {
        if !raw_bytes.is_empty() {
            for chunk in proto_chunks(raw_bytes)? {
                let number =
                    u32::try_from(chunk.field).map_err(|_| ProfileError::InvalidMetadata)?;
                fields
                    .entry(number)
                    .or_default()
                    .extend_from_slice(chunk.raw);
            }
        }
    }
    let encode_bytes = |number: u32, text: &str| {
        let mut out = Vec::new();
        var_out((u64::from(number) << 3) | 2, &mut out);
        var_out(text.len() as u64, &mut out);
        out.extend_from_slice(text.as_bytes());
        out
    };
    if let Some(value) = signature {
        if value.is_empty() {
            fields.remove(&SIGNATURE_FIELD);
        } else {
            fields.insert(SIGNATURE_FIELD, encode_bytes(SIGNATURE_FIELD, value));
        }
    }
    if let Some(value) = verify_info {
        if value.is_empty() {
            fields.remove(&VERIFY_INFO_FIELD);
        } else {
            fields.insert(VERIFY_INFO_FIELD, encode_bytes(VERIFY_INFO_FIELD, value));
        }
    }
    if let Some(value) = service_type {
        let mut out = Vec::new();
        var_out(u64::from(SERVICE_TYPE_FIELD) << 3, &mut out);
        var_out(value as i64 as u64, &mut out);
        fields.insert(SERVICE_TYPE_FIELD, out);
    }
    let merged: Vec<u8> = fields.into_values().flatten().collect();
    if merged.len() > MAX_EXTRA_BYTES {
        return Err(ProfileError::ResourceLimit);
    }
    if merged.is_empty() && existing.is_none() {
        return Ok(None);
    }
    Ok(Some(merged))
}

/// Persist refreshed Official Account attributes into `contact` and `biz_info`
/// inside a single immediate SQLite transaction on `contact.db`.
///
/// Returns `Ok(true)` if an active Official Account row (`verify_flag & 8 != 0`,
/// not deleted) existed in `contact` and was updated, or `Ok(false)` when no such
/// row exists (never creates an unfollowed phantom contact row). Replaying the
/// same update is idempotent. Unmodified `extra_buffer` blobs (including SQL
/// `NULL`) are left untouched; non-empty unparseable blobs fail with
/// [`ProfileError::InvalidMetadata`] when an `extra_buffer` field is updated.
///
/// The caller owns exclusive profile access (`WriteOptions::exclusive_ownership_confirmed`)
/// and any durable recovery intent (`WriteOptions::durable_intent_id`).
pub fn apply_official_account_attributes(
    location: &ProfileLocation,
    keys: &KeyFile,
    update: &OfficialAccountAttributeUpdate,
    options: &WriteOptions,
) -> Result<bool> {
    ownership(location, keys, options)?;
    identity(&update.username)?;
    if is_non_official_domain(&update.username) {
        return Err(ProfileError::InvalidQuery);
    }
    let database = find_database(location, "contact.db")?;
    let mut connection = open_write(location, &database, keys, options.allow_plaintext)?;
    check_known_table(&connection, "contact")?;
    check_known_table(&connection, "biz_info")?;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let matches = tx
        .prepare(
            "SELECT id,coalesce(verify_flag,0),delete_flag,extra_buffer,nick_name \
             FROM contact WHERE username=?1 LIMIT 2",
        )?
        .query_map([&update.username], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<Vec<u8>>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let (id, verify_flag, delete_flag, extra_buffer, stored_nickname) = match matches.as_slice() {
        [] => return Ok(false),
        [row] => row.clone(),
        _ => return Err(ProfileError::InvalidMetadata),
    };
    if (verify_flag & 8) == 0 || !matches!(delete_flag, None | Some(0)) {
        return Ok(false);
    }
    let clear_pinyin = i64::from(
        update
            .nickname
            .as_deref()
            .is_some_and(|next| stored_nickname.as_deref() != Some(next)),
    );
    let touch_extra =
        update.signature.is_some() || update.verify_info.is_some() || update.service_type.is_some();
    if touch_extra {
        let merged_extra = merge_extra_buffer(
            extra_buffer.as_deref(),
            update.signature.as_deref(),
            update.verify_info.as_deref(),
            update.service_type,
        )?;
        tx.execute(
            "UPDATE contact SET \
             nick_name = coalesce(?1, nick_name), \
             quan_pin = CASE WHEN ?2 != 0 THEN '' ELSE quan_pin END, \
             pin_yin_initial = CASE WHEN ?2 != 0 THEN '' ELSE pin_yin_initial END, \
             alias = coalesce(?3, alias), \
             small_head_url = coalesce(?4, small_head_url), \
             big_head_url = coalesce(?5, big_head_url), \
             extra_buffer = ?6 \
             WHERE id = ?7 AND username = ?8",
            params![
                update.nickname,
                clear_pinyin,
                update.alias,
                update.small_head_url,
                update.big_head_url,
                merged_extra,
                id,
                update.username,
            ],
        )?;
    } else {
        tx.execute(
            "UPDATE contact SET \
             nick_name = coalesce(?1, nick_name), \
             quan_pin = CASE WHEN ?2 != 0 THEN '' ELSE quan_pin END, \
             pin_yin_initial = CASE WHEN ?2 != 0 THEN '' ELSE pin_yin_initial END, \
             alias = coalesce(?3, alias), \
             small_head_url = coalesce(?4, small_head_url), \
             big_head_url = coalesce(?5, big_head_url) \
             WHERE id = ?6 AND username = ?7",
            params![
                update.nickname,
                clear_pinyin,
                update.alias,
                update.small_head_url,
                update.big_head_url,
                id,
                update.username,
            ],
        )?;
    }
    let biz_exists = crate::projection::checked_identity(&tx, "biz_info", id, &update.username)?;
    if biz_exists {
        tx.execute(
            "UPDATE biz_info SET \
             type = coalesce(?1, type), \
             brand_flag = coalesce(?2, brand_flag), \
             external_info = coalesce(?3, external_info), \
             brand_info = coalesce(?4, brand_info), \
             brand_icon_url = coalesce(?5, brand_icon_url), \
             sync_version = coalesce(?6, sync_version) \
             WHERE id = ?7 AND username = ?8",
            params![
                update.service_type.map(i64::from),
                update.brand_flag.map(i64::from),
                update.external_info,
                update.brand_info,
                update.brand_icon_url,
                update.sync_version,
                id,
                update.username,
            ],
        )?;
    } else {
        let fallback_service_type = update
            .service_type
            .or_else(|| {
                extra_buffer
                    .as_deref()
                    .and_then(|b| decode_extra(b).service_type)
            })
            .unwrap_or(0);
        tx.execute(
            "INSERT INTO biz_info(id,username,type,accept_type,child_type,home_url,version,\
             sync_version,external_info,brand_info,brand_icon_url,brand_list,brand_flag,\
             belong,ext_buffer) VALUES(?1,?2,?3,0,0,'',0,?4,?5,?6,?7,'',?8,'',X'')",
            params![
                id,
                update.username,
                i64::from(fallback_service_type),
                update.sync_version.as_deref().unwrap_or(""),
                update.external_info.as_deref().unwrap_or(""),
                update.brand_info.as_deref().unwrap_or(""),
                update.brand_icon_url.as_deref().unwrap_or(""),
                i64::from(update.brand_flag.unwrap_or(0)),
            ],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
#[path = "official_accounts_tests.rs"]
mod tests;
