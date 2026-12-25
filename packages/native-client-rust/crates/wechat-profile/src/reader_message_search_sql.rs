//! Internal SQL keyset helpers and reusable Zstandard scratch buffer for
//! [`super::MessageScanner`].

use super::{MessageScanPosition, MessageScanQuery};
use crate::reader::messages::{order_sql, table_peer};
use crate::reader::{name_map, raw, require_message_columns, shard, validate_name};
use crate::schema::{message_table, quote_identifier};
use crate::{DatabaseState, Message, ProfileError, ProfileReader, Result, SourceMessageId};
use md5::{Digest as _, Md5};
use rusqlite::{params, types::ValueRef, Connection};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use zstd::stream::raw::Operation;

pub(super) const MAX_SHARDS: usize = 128;
pub(super) const MAX_SCAN_ROWS_LIMIT: usize = 1_000_000;
pub(super) const MAX_CANDIDATES_PER_BATCH: usize = 200;
const INITIAL_KEY_REFILL: usize = 16;
const MEDIUM_KEY_REFILL: usize = 64;
const FULL_KEY_REFILL: usize = 200;
pub(super) const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];
const ZSTD_CHUNK_BYTES: usize = 16 * 1024;
const ZSTD_RETAIN_CAP: usize = 64 * 1024;

/// Reusable Zstandard decompression context and scratch buffers so scanning
/// many compressed messages does not reallocate a `ZSTD_DStream` per row.
pub(super) struct ZstdScratch {
    decoder: zstd::stream::raw::Decoder<'static>,
    chunk: Vec<u8>,
    pub(super) out: Vec<u8>,
}

impl ZstdScratch {
    pub(super) fn new() -> Result<Self> {
        let decoder = zstd::stream::raw::Decoder::new().map_err(|_| ProfileError::Database)?;
        Ok(Self {
            decoder,
            chunk: vec![0u8; ZSTD_CHUNK_BYTES],
            out: Vec::with_capacity(4096),
        })
    }

    pub(super) fn decompress(&mut self, input: &[u8], max_bytes: usize) -> (Option<&[u8]>, usize) {
        if input.len() > max_bytes || !input.starts_with(&ZSTD_MAGIC) {
            return (None, input.len());
        }
        if self.out.capacity() > ZSTD_RETAIN_CAP {
            self.out = Vec::with_capacity(4096);
        } else {
            self.out.clear();
        }
        if self.decoder.reinit().is_err() {
            return (None, input.len());
        }
        let mut in_pos = 0usize;
        let mut last_status = 1usize;
        while in_pos < input.len() || last_status != 0 {
            let mut in_buf = zstd::stream::raw::InBuffer::around(&input[in_pos..]);
            let mut out_buf = zstd::stream::raw::OutBuffer::around(self.chunk.as_mut_slice());
            let Ok(status) = self.decoder.run(&mut in_buf, &mut out_buf) else {
                return (None, self.out.len().max(input.len()));
            };
            let produced = out_buf.as_slice();
            let next_len = self.out.len().saturating_add(produced.len());
            if next_len > max_bytes {
                return (None, next_len.max(input.len()));
            }
            self.out.extend_from_slice(produced);
            let consumed = in_buf.pos();
            in_pos += consumed;
            last_status = status;
            if consumed == 0 && produced.is_empty() {
                if status == 0 && in_pos == input.len() {
                    break;
                }
                return (None, self.out.len().max(input.len()));
            }
        }
        let charged = self.out.len();
        (Some(&self.out), charged)
    }
}

pub(super) struct ShardMeta<'a> {
    pub(super) database: &'a str,
    pub(super) names: BTreeMap<i64, String>,
}

pub(super) struct TableCursor<'a> {
    pub(super) shard_idx: usize,
    pub(super) table: &'a crate::TableSchema,
    pub(super) peer: Option<String>,
    pub(super) order_sql: &'static str,
    pub(super) has_status: bool,
    pub(super) pending: VecDeque<(i64, i64)>,
    pub(super) last_fetched: Option<(i64, i64)>,
    pub(super) exhausted: bool,
    pub(super) refills: u8,
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct HeapEntry {
    pub(super) order_key: i64,
    pub(super) cursor_idx: usize,
    pub(super) local_id: i64,
}

pub(super) struct LightRow {
    pub(super) server_id: Option<i64>,
    pub(super) local_type: i64,
    pub(super) create_time: i64,
    pub(super) real_sender_id: Option<i64>,
    pub(super) raw_content: Option<Vec<u8>>,
    pub(super) compression_flag: Option<i64>,
    pub(super) status: Option<i64>,
}

pub(super) fn validate_scan_query(query: &MessageScanQuery) -> Result<()> {
    if query.max_rows == 0 || query.max_rows > MAX_SCAN_ROWS_LIMIT || query.max_bytes == 0 {
        return Err(ProfileError::InvalidQuery);
    }
    if let Some(chat) = query.chat.as_deref() {
        validate_name(chat)?;
    }
    if let Some(own) = query.own_username.as_deref() {
        validate_name(own)?;
    }
    if let Some(after) = query.after.as_ref() {
        if after.local_id <= 0 || !shard(&after.database) || !message_table(&after.table) {
            return Err(ProfileError::InvalidCursor);
        }
        if let Some(chat) = query.chat.as_deref() {
            let expected = format!("Msg_{:x}", Md5::digest(chat.as_bytes()));
            if !after.table.eq_ignore_ascii_case(&expected) {
                return Err(ProfileError::InvalidCursor);
            }
        }
    }
    Ok(())
}

pub(super) fn discover_shards_and_cursors<'a>(
    reader: &'a ProfileReader,
    chat: Option<&str>,
    include_peer: impl Fn(Option<&str>) -> bool,
) -> Result<(Vec<ShardMeta<'a>>, Vec<TableCursor<'a>>)> {
    let in_chat = chat.is_some();
    let target_table = chat.map(|s| format!("Msg_{:x}", Md5::digest(s.as_bytes())));
    let readable_dbs: Vec<_> = reader
        .snapshot
        .inventory
        .iter()
        .filter(|v| shard(&v.relative_path) && v.state == DatabaseState::Readable)
        .collect();
    if readable_dbs.len() > MAX_SHARDS {
        return Err(ProfileError::InvalidQuery);
    }
    let mut shards = Vec::with_capacity(readable_dbs.len());
    let mut raw_tables = Vec::new();
    let mut any_shard_table = false;
    for db in &readable_dbs {
        let schema = reader
            .schemas
            .iter()
            .find(|s| s.database == db.relative_path)
            .ok_or(ProfileError::InvalidMetadata)?;
        let tables: Vec<_> = schema
            .tables
            .iter()
            .filter(|t| {
                message_table(&t.name)
                    && target_table
                        .as_ref()
                        .is_none_or(|wanted| wanted.eq_ignore_ascii_case(&t.name))
            })
            .collect();
        if !tables.is_empty() {
            any_shard_table = true;
        } else if in_chat {
            continue;
        }
        let conn = reader.snapshot.open(&db.relative_path)?;
        let names = name_map(&conn)?;
        let shard_idx = shards.len();
        shards.push(ShardMeta {
            database: &db.relative_path,
            names,
        });
        for table in tables {
            raw_tables.push((shard_idx, table));
        }
    }
    if !any_shard_table
        && reader
            .snapshot
            .inventory
            .iter()
            .any(|d| shard(&d.relative_path) && d.state != DatabaseState::Readable)
    {
        return Err(ProfileError::KeyUnavailable("message shards".into()));
    }
    let hashes = if in_chat {
        BTreeMap::new()
    } else {
        let mut names: BTreeSet<String> = reader.labels()?.into_keys().collect();
        names.extend(shards.iter().flat_map(|s| s.names.values().cloned()));
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for name in names {
            map.entry(format!("{:x}", Md5::digest(name.as_bytes())))
                .or_default()
                .push(name);
        }
        map
    };
    let mut cursors = Vec::new();
    for (shard_idx, table) in raw_tables {
        let peer = if let Some(chat_name) = chat {
            Some(chat_name.to_owned())
        } else {
            table_peer(&hashes, &table.name)
        };
        if !include_peer(peer.as_deref()) {
            continue;
        }
        require_message_columns(table, shards[shard_idx].database)?;
        let has_status = table.columns.iter().any(|c| c.name == "status");
        cursors.push(TableCursor {
            shard_idx,
            table,
            peer,
            order_sql: order_sql(in_chat, table),
            has_status,
            pending: VecDeque::new(),
            last_fetched: None,
            exhausted: false,
            refills: 0,
        });
    }
    cursors.sort_by(|a, b| {
        (shards[a.shard_idx].database, a.table.name.as_str())
            .cmp(&(shards[b.shard_idx].database, b.table.name.as_str()))
    });
    Ok((shards, cursors))
}

fn read_key_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Option<i64>, Option<i64>)> {
    Ok((row.get(0)?, row.get(1)?))
}

pub(super) fn probe_table_head(
    conn: &Connection,
    database: &str,
    cursor: &TableCursor<'_>,
    after: Option<&MessageScanPosition>,
) -> Result<Option<(i64, i64)>> {
    let quoted = quote_identifier(&cursor.table.name);
    let key = cursor.order_sql;
    let row = match after {
        None => {
            let sql = format!(
                "SELECT local_id,{key} FROM {quoted} ORDER BY {key} DESC,local_id DESC LIMIT 1"
            );
            conn.prepare(&sql)?
                .query_map([], read_key_row)?
                .next()
                .transpose()?
        }
        Some(pos) => match (database, cursor.table.name.as_str())
            .cmp(&(pos.database.as_str(), pos.table.as_str()))
        {
            Ordering::Less => {
                let sql = format!(
                    "SELECT local_id,{key} FROM {quoted} WHERE {key}<=?1 \
                     ORDER BY {key} DESC,local_id DESC LIMIT 1"
                );
                conn.prepare(&sql)?
                    .query_map([pos.order_key], read_key_row)?
                    .next()
                    .transpose()?
            }
            Ordering::Greater => {
                let sql = format!(
                    "SELECT local_id,{key} FROM {quoted} WHERE {key}<?1 \
                     ORDER BY {key} DESC,local_id DESC LIMIT 1"
                );
                conn.prepare(&sql)?
                    .query_map([pos.order_key], read_key_row)?
                    .next()
                    .transpose()?
            }
            Ordering::Equal => {
                let sql = format!(
                    "SELECT local_id,{key} FROM {quoted} \
                     WHERE {key}<=?1 AND ({key}<?1 OR local_id<?2) \
                     ORDER BY {key} DESC,local_id DESC LIMIT 1"
                );
                conn.prepare(&sql)?
                    .query_map(params![pos.order_key, pos.local_id], read_key_row)?
                    .next()
                    .transpose()?
            }
        },
    };
    let Some((local_id, order_key)) = row else {
        return Ok(None);
    };
    let local_id = local_id
        .filter(|id| *id > 0)
        .ok_or(ProfileError::InvalidMetadata)?;
    let order_key = order_key.ok_or(ProfileError::InvalidMetadata)?;
    Ok(Some((order_key, local_id)))
}

pub(super) fn refill_table_keys(
    conn: &Connection,
    cursor: &mut TableCursor<'_>,
) -> Result<Option<(i64, i64)>> {
    let Some((last_key, last_local)) = cursor.last_fetched else {
        cursor.exhausted = true;
        return Ok(None);
    };
    let chunk_size = match cursor.refills {
        0 => INITIAL_KEY_REFILL,
        1 => MEDIUM_KEY_REFILL,
        _ => FULL_KEY_REFILL,
    };
    cursor.refills = cursor.refills.saturating_add(1);
    let quoted = quote_identifier(&cursor.table.name);
    let key = cursor.order_sql;
    let sql = format!(
        "SELECT local_id,{key} FROM {quoted} \
         WHERE {key}<=?1 AND ({key}<?1 OR local_id<?2) \
         ORDER BY {key} DESC,local_id DESC LIMIT ?3"
    );
    let mut stmt = conn.prepare(&sql)?;
    let raw_rows = stmt
        .query_map(
            params![last_key, last_local, chunk_size as i64],
            read_key_row,
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if raw_rows.len() < chunk_size {
        cursor.exhausted = true;
    }
    let mut keys = Vec::with_capacity(raw_rows.len());
    for (local_id, order_key) in raw_rows {
        let local_id = local_id
            .filter(|id| *id > 0)
            .ok_or(ProfileError::InvalidMetadata)?;
        let order_key = order_key.ok_or(ProfileError::InvalidMetadata)?;
        keys.push((order_key, local_id));
    }
    let Some(last) = keys.last().copied() else {
        cursor.exhausted = true;
        return Ok(None);
    };
    cursor.last_fetched = Some(last);
    let mut iter = keys.into_iter();
    let first = iter.next();
    cursor.pending.extend(iter);
    Ok(first)
}

pub(super) fn fetch_light_rows(
    conn: &Connection,
    cursor: &TableCursor<'_>,
    local_ids: &[i64],
) -> Result<BTreeMap<i64, LightRow>> {
    if local_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let quoted = quote_identifier(&cursor.table.name);
    let status_expr = if cursor.has_status { "status" } else { "NULL" };
    let placeholders = vec!["?"; local_ids.len()].join(",");
    let sql = format!(
        "SELECT local_id,server_id,local_type,create_time,real_sender_id,\
         message_content,WCDB_CT_message_content,{status_expr} \
         FROM {quoted} WHERE local_id IN ({placeholders})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(local_ids.iter().copied()))?;
    let mut out = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let local_id: i64 = row
            .get::<_, Option<i64>>(0)?
            .filter(|id| *id > 0)
            .ok_or(ProfileError::InvalidMetadata)?;
        let local_type: i64 = row
            .get::<_, Option<i64>>(2)?
            .ok_or(ProfileError::InvalidMetadata)?;
        let create_time: i64 = row
            .get::<_, Option<i64>>(3)?
            .ok_or(ProfileError::InvalidMetadata)?;
        let raw_content = match row.get_ref(5)? {
            ValueRef::Blob(b) | ValueRef::Text(b) => Some(b.to_vec()),
            ValueRef::Null => None,
            _ => None,
        };
        let opt_i64 = |idx: usize| -> rusqlite::Result<Option<i64>> {
            Ok(match row.get_ref(idx)? {
                ValueRef::Integer(n) => Some(n),
                _ => None,
            })
        };
        out.insert(
            local_id,
            LightRow {
                server_id: opt_i64(1)?,
                local_type,
                create_time,
                real_sender_id: opt_i64(4)?,
                raw_content,
                compression_flag: opt_i64(6)?,
                status: opt_i64(7)?,
            },
        );
    }
    Ok(out)
}

pub(super) fn hydrate_table_messages(
    reader: &ProfileReader,
    conn: &Connection,
    database: &str,
    names: &BTreeMap<i64, String>,
    cursor: &TableCursor<'_>,
    own: Option<&str>,
    local_ids: &[i64],
) -> Result<BTreeMap<i64, Message>> {
    if local_ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let quoted = quote_identifier(&cursor.table.name);
    let placeholders = vec!["?"; local_ids.len()].join(",");
    let sql = format!("SELECT * FROM {quoted} WHERE local_id IN ({placeholders})");
    let mut stmt = conn.prepare(&sql)?;
    let raw_rows = stmt
        .query_map(rusqlite::params_from_iter(local_ids.iter().copied()), raw)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut out = BTreeMap::new();
    for fields in raw_rows {
        let local = crate::reader::num(&fields, "local_id")
            .filter(|id| *id > 0)
            .ok_or(ProfileError::InvalidMetadata)?;
        let id = SourceMessageId {
            database: database.to_owned(),
            table: cursor.table.name.clone(),
            local_id: local.to_string(),
        };
        let msg = reader.message_record(fields, &id, cursor.peer.clone(), own, names)?;
        out.insert(local, msg);
    }
    Ok(out)
}
