//! Internal SQL keyset helpers and reusable Zstandard scratch buffer for
//! [`super::MessageScanner`].

use super::{MessageScanPosition, MessageScanQuery};
use crate::reader::messages::{order_sql, table_peer};
use crate::reader::{name_map, raw, require_message_columns, shard, validate_name};
use crate::schema::{message_table, quote_identifier};
use crate::{DatabaseState, Message, ProfileError, ProfileReader, Result, SourceMessageId};
use md5::{Digest as _, Md5};
use rusqlite::{params, types::ValueRef, Connection};
use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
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
    pub(super) indexed_sort_seq: bool,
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

/// Inspect a shard connection to determine whether `table_name` has a
/// non-partial B-tree index whose leading column is `sort_seq`, and verify in
/// `O(log N)` using two covering-index probes that no row stores `NULL` or
/// non-numeric (`TEXT`/`BLOB`) values in `sort_seq`.
fn table_has_indexed_integer_sort_seq(conn: &Connection, table_name: &str) -> Result<bool> {
    let quoted_table = quote_identifier(table_name);
    let mut index_names = Vec::new();
    {
        let mut stmt = conn.prepare(&format!("PRAGMA index_list({quoted_table})"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            let partial: i64 = row.get(4).unwrap_or(0);
            if partial == 0 {
                index_names.push(name);
            }
        }
    }
    let mut has_index = false;
    for index_name in index_names {
        let quoted_index = quote_identifier(&index_name);
        let mut stmt = conn.prepare(&format!("PRAGMA index_info({quoted_index})"))?;
        let mut rows = stmt.query([])?;
        if let Some(row) = rows.next()? {
            let col_name: Option<String> = row.get(2)?;
            if col_name
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case("sort_seq"))
            {
                has_index = true;
                break;
            }
        }
    }
    if !has_index {
        return Ok(false);
    }
    // Both probes execute as O(log N) covering-index seeks on the low and high
    // ends of SQLite's storage-class order (NULL < INTEGER/REAL < TEXT < BLOB).
    let has_null: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {quoted_table} WHERE sort_seq IS NULL)"),
        [],
        |row| row.get(0),
    )?;
    if has_null {
        return Ok(false);
    }
    let has_text_or_blob: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {quoted_table} WHERE sort_seq >= '')"),
        [],
        |row| row.get(0),
    )?;
    Ok(!has_text_or_blob)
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
        // Both single-chat and account-wide streaming scans use `sort_seq`
        // (milliseconds + collision sequence in WeChat 4.x); `probe_table_head`
        // enables direct covering-index seeks when a clean `sort_seq` index exists.
        cursors.push(TableCursor {
            shard_idx,
            table,
            peer,
            order_sql: order_sql(true, table),
            indexed_sort_seq: false,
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

pub(super) fn indexed_head_sql(table_name: &str, cmp: Option<Ordering>) -> String {
    let quoted = quote_identifier(table_name);
    match cmp {
        None => format!(
            "SELECT local_id,sort_seq FROM {quoted} ORDER BY sort_seq DESC,local_id DESC LIMIT 1"
        ),
        Some(Ordering::Less) => format!(
            "SELECT local_id,sort_seq FROM {quoted} \
             WHERE sort_seq<=?1 ORDER BY sort_seq DESC,local_id DESC LIMIT 1"
        ),
        Some(Ordering::Greater) => format!(
            "SELECT local_id,sort_seq FROM {quoted} \
             WHERE sort_seq<?1 ORDER BY sort_seq DESC,local_id DESC LIMIT 1"
        ),
        Some(Ordering::Equal) => format!(
            "SELECT local_id,sort_seq FROM {quoted} \
             WHERE (sort_seq,local_id)<(?1,?2) ORDER BY sort_seq DESC,local_id DESC LIMIT 1"
        ),
    }
}

pub(super) fn indexed_refill_sql(table_name: &str) -> String {
    let quoted = quote_identifier(table_name);
    format!(
        "SELECT local_id,sort_seq FROM {quoted} \
         WHERE (sort_seq,local_id)<(?1,?2) ORDER BY sort_seq DESC,local_id DESC LIMIT ?3"
    )
}

/// Single-pass bounded fallback for legacy or synthetic tables lacking a clean
/// integer `sort_seq` index: scans `(local_id, order_key)` once per request,
/// retains at most `max_keep` highest pairs passing `after`, populates
/// `cursor.pending`, and marks `cursor.exhausted = true` so the table is never
/// rescanned during key refills.
fn load_unindexed_table_keys(
    conn: &Connection,
    database: &str,
    cursor: &mut TableCursor<'_>,
    after: Option<&MessageScanPosition>,
    max_keep: usize,
) -> Result<Option<(i64, i64)>> {
    let quoted = quote_identifier(&cursor.table.name);
    let key = cursor.order_sql;
    let sql = format!("SELECT local_id,{key} FROM {quoted}");
    let cmp = after.map(|pos| {
        (database, cursor.table.name.as_str()).cmp(&(pos.database.as_str(), pos.table.as_str()))
    });
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut top: BinaryHeap<Reverse<(i64, i64)>> = BinaryHeap::new();
    while let Some(row) = rows.next()? {
        let local_id: i64 = row
            .get::<_, Option<i64>>(0)?
            .filter(|id| *id > 0)
            .ok_or(ProfileError::InvalidMetadata)?;
        let order_key: i64 = row
            .get::<_, Option<i64>>(1)?
            .ok_or(ProfileError::InvalidMetadata)?;
        let passes = match (after, cmp) {
            (None, _) => true,
            (Some(pos), Some(Ordering::Less)) => order_key <= pos.order_key,
            (Some(pos), Some(Ordering::Greater)) => order_key < pos.order_key,
            (Some(pos), Some(Ordering::Equal)) => {
                (order_key, local_id) < (pos.order_key, pos.local_id)
            }
            (Some(_), None) => true,
        };
        if !passes {
            continue;
        }
        let pair = (order_key, local_id);
        if top.len() < max_keep {
            top.push(Reverse(pair));
        } else if let Some(&Reverse(smallest)) = top.peek() {
            if pair > smallest {
                top.pop();
                top.push(Reverse(pair));
            }
        }
    }
    cursor.exhausted = true;
    let mut sorted: Vec<(i64, i64)> = top.into_iter().map(|Reverse(p)| p).collect();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    cursor.last_fetched = sorted.last().copied();
    let mut iter = sorted.into_iter();
    let first = iter.next();
    cursor.pending.extend(iter);
    Ok(first)
}

pub(super) fn probe_table_head(
    conn: &Connection,
    database: &str,
    cursor: &mut TableCursor<'_>,
    after: Option<&MessageScanPosition>,
    max_rows: usize,
) -> Result<Option<(i64, i64)>> {
    let indexed = cursor.table.columns.iter().any(|c| c.name == "sort_seq")
        && table_has_indexed_integer_sort_seq(conn, &cursor.table.name)?;
    cursor.indexed_sort_seq = indexed;
    if indexed {
        cursor.order_sql = "sort_seq";
    } else {
        let max_keep = max_rows.saturating_add(1);
        return load_unindexed_table_keys(conn, database, cursor, after, max_keep);
    }
    let row = match after {
        None => {
            let sql = indexed_head_sql(&cursor.table.name, None);
            conn.prepare(&sql)?
                .query_map([], read_key_row)?
                .next()
                .transpose()?
        }
        Some(pos) => {
            let cmp = (database, cursor.table.name.as_str())
                .cmp(&(pos.database.as_str(), pos.table.as_str()));
            let sql = indexed_head_sql(&cursor.table.name, Some(cmp));
            match cmp {
                Ordering::Less | Ordering::Greater => conn
                    .prepare(&sql)?
                    .query_map([pos.order_key], read_key_row)?
                    .next()
                    .transpose()?,
                Ordering::Equal => conn
                    .prepare(&sql)?
                    .query_map(params![pos.order_key, pos.local_id], read_key_row)?
                    .next()
                    .transpose()?,
            }
        }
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
    if !cursor.indexed_sort_seq {
        cursor.exhausted = true;
        return Ok(None);
    }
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
    let sql = indexed_refill_sql(&cursor.table.name);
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
