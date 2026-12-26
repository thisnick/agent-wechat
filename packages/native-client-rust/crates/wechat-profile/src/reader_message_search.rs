//! Streaming, keyset-bounded message scanner across profile message shards.
//!
//! Performs a k-way merge across selected `Msg_*` tables in strict newest-first
//! `sort_seq` order (`sort_seq DESC, database DESC, table DESC, local_id DESC`,
//! falling back to `create_time * 1000` when a table lacks integer `sort_seq`),
//! served directly by the production `Msg_*_SORTSEQ` covering index without
//! adding any index to WeChat's databases. Legacy or synthetic tables lacking a
//! clean integer `sort_seq` index are read in a single bounded pass per request.
//! Each request enforces explicit deterministic row and decoded-byte budgets.

#[path = "reader_message_search_sql.rs"]
mod sql;

use crate::snapshot::ReadConnection;
use crate::{Message, ProfileError, ProfileReader, Result, SourceMessageId};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sql::{
    discover_shards_and_cursors, fetch_light_rows, hydrate_table_messages, probe_table_head,
    refill_table_keys, validate_scan_query, HeapEntry, LightRow, ShardMeta, TableCursor,
    ZstdScratch, MAX_CANDIDATES_PER_BATCH, ZSTD_MAGIC,
};
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

#[cfg(test)]
use md5::{Digest as _, Md5};

/// Keyset position for streaming message scans across shards and tables.
///
/// `order_key` is the row's `sort_seq` (or `create_time * 1000` when `sort_seq`
/// is absent or non-integer) for both single-chat and account-wide scans, so
/// head probes and key refills use the production `Msg_*_SORTSEQ` index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageScanPosition {
    /// Ordering sort sequence (or millisecond timestamp fallback) of the boundary row.
    pub order_key: i64,
    /// Relative message database path (for example `message/message_0.db`).
    pub database: String,
    /// Message table name (`Msg_<md5>`).
    pub table: String,
    /// Positive `local_id` of the boundary row.
    pub local_id: i64,
}

/// Deterministic scan-budget and scope parameters for
/// [`ProfileReader::message_scanner`].
#[derive(Clone, Debug)]
pub struct MessageScanQuery {
    /// Restrict the scan to this single chat. When `None`, scans readable
    /// message tables across shards. Both modes order newest-first by
    /// `sort_seq` (falling back to `create_time * 1000`).
    pub chat: Option<String>,
    /// Own WeChat username, used to populate `Message::outgoing` on rows.
    pub own_username: Option<String>,
    /// Exclusive upper-bound keyset position; only rows strictly older than
    /// this position in scan order are visited.
    pub after: Option<MessageScanPosition>,
    /// Maximum number of message rows to inspect in one scan (1 to 1,000,000).
    pub max_rows: usize,
    /// Maximum number of decoded `message_content` bytes to inspect in one
    /// scan (at least 1). At least one row is always visited for forward
    /// progress.
    pub max_bytes: usize,
}

/// One batch of hydrated candidate messages and cumulative scan progress from
/// [`MessageScanner::next_batch`].
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct MessageScanBatch {
    /// Hydrated candidate messages accepted by the pre-filter, in strict
    /// newest-first scan order paired with their keyset positions.
    pub candidates: Vec<(MessageScanPosition, Message)>,
    /// Cumulative number of rows inspected by this scanner so far.
    pub scanned_rows: usize,
    /// Cumulative number of raw `message_content` bytes decoded so far.
    pub scanned_bytes: usize,
    /// Keyset position of the last row inspected by this scanner, if any.
    pub last_position: Option<MessageScanPosition>,
    /// `true` when at least one older row remains after `last_position`.
    pub has_more: bool,
    /// `true` when scanning stopped because `max_rows` or `max_bytes` was
    /// reached while older rows remained.
    pub budget_exhausted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodedContentState {
    NotDecoded,
    None,
    InRaw,
    InScratch,
}

/// Lightweight metadata and lazy payload decoder for one message row visited by
/// [`MessageScanner::next_batch`].
pub struct MessageScanRow<'a> {
    position: MessageScanPosition,
    peer: Option<&'a str>,
    sender: Option<&'a str>,
    outgoing: Option<bool>,
    server_id: Option<i64>,
    local_type: i64,
    create_time: i64,
    status: Option<i64>,
    raw_content: Option<Vec<u8>>,
    compression_flag: Option<i64>,
    max_blob_bytes: usize,
    decoded_state: DecodedContentState,
    zstd: &'a mut ZstdScratch,
    scanned_bytes: &'a mut usize,
}

impl<'a> MessageScanRow<'a> {
    /// Keyset position of this row in the current scan order.
    pub fn position(&self) -> MessageScanPosition {
        self.position.clone()
    }

    /// Source-qualified message ID (`database`, `table`, `local_id`).
    pub fn id(&self) -> SourceMessageId {
        SourceMessageId {
            database: self.position.database.clone(),
            table: self.position.table.clone(),
            local_id: self.position.local_id.to_string(),
        }
    }

    /// Resolved conversation username for this table, when uniquely known.
    pub fn peer(&self) -> Option<&str> {
        self.peer
    }

    /// Resolved sender username from this shard's `Name2Id` table, when known.
    pub fn sender(&self) -> Option<&str> {
        self.sender
    }

    /// Whether this row was sent by `own_username`, when both are known.
    pub fn outgoing(&self) -> Option<bool> {
        self.outgoing
    }

    /// Masked WeChat message type (`local_type & 0x7fff_ffff`).
    pub fn message_type(&self) -> i64 {
        self.local_type & 0x7fff_ffff
    }

    /// Full stored `local_type` integer (including upper 32-bit app subtype).
    pub fn local_type(&self) -> i64 {
        self.local_type
    }

    /// Unix creation timestamp in seconds (`create_time`).
    pub fn create_time(&self) -> i64 {
        self.create_time
    }

    /// Unsigned decimal server message ID when non-zero.
    pub fn server_message_id(&self) -> Option<String> {
        self.server_id
            .filter(|v| *v != 0)
            .map(|v| (v as u64).to_string())
    }

    /// Optional `status` column value when present on this table.
    pub fn status(&self) -> Option<i64> {
        self.status
    }

    /// Lazily decode `message_content` as UTF-8 (decompressing Zstandard when
    /// needed using the scanner's shared decompressor) and charge its raw
    /// decoded byte length to the scanner's byte budget.
    pub fn decode_content(&mut self) -> Result<Option<&str>> {
        if self.decoded_state == DecodedContentState::NotDecoded {
            let Some(raw) = self.raw_content.as_deref() else {
                self.decoded_state = DecodedContentState::None;
                return Ok(None);
            };
            if raw.len() > self.max_blob_bytes {
                return Err(ProfileError::ResourceLimit);
            }
            if self.compression_flag.is_some_and(|f| f != 0 && f != 4) {
                self.decoded_state = DecodedContentState::None;
                return Ok(None);
            }
            if raw.starts_with(&ZSTD_MAGIC) {
                let (decoded, charged) = self.zstd.decompress(raw, self.max_blob_bytes);
                *self.scanned_bytes = self.scanned_bytes.saturating_add(charged);
                if decoded.is_some_and(|bytes| std::str::from_utf8(bytes).is_ok()) {
                    self.decoded_state = DecodedContentState::InScratch;
                } else {
                    self.decoded_state = DecodedContentState::None;
                }
            } else {
                *self.scanned_bytes = self.scanned_bytes.saturating_add(raw.len());
                if std::str::from_utf8(raw).is_ok() {
                    self.decoded_state = DecodedContentState::InRaw;
                } else {
                    self.decoded_state = DecodedContentState::None;
                }
            }
        }
        Ok(match self.decoded_state {
            DecodedContentState::InRaw => self
                .raw_content
                .as_deref()
                .and_then(|bytes| std::str::from_utf8(bytes).ok()),
            DecodedContentState::InScratch => std::str::from_utf8(&self.zstd.out).ok(),
            DecodedContentState::None | DecodedContentState::NotDecoded => None,
        })
    }
}

struct FilteredBatch {
    accepted: Vec<(HeapEntry, MessageScanPosition)>,
    budget_hit: bool,
    consumed: usize,
}

/// Stateful k-way streaming message scanner over a [`ProfileReader`] snapshot.
///
/// Holds no SQLite connections between [`Self::next_batch`] calls so callers
/// can safely invoke other [`ProfileReader`] queries (such as recall or quote
/// checks) between batches, including in parallel WAL read mode.
pub struct MessageScanner<'a> {
    reader: &'a ProfileReader,
    own_username: Option<String>,
    max_rows: usize,
    max_bytes: usize,
    shards: Vec<ShardMeta<'a>>,
    cursors: Vec<TableCursor<'a>>,
    heap: BinaryHeap<HeapEntry>,
    staged: VecDeque<HeapEntry>,
    zstd: ZstdScratch,
    scanned_rows: usize,
    scanned_bytes: usize,
    batches_run: u8,
    last_position: Option<MessageScanPosition>,
}

impl ProfileReader {
    /// Open a streaming newest-first scanner over readable message tables
    /// matching `query` and `include_peer`.
    ///
    /// Both single-chat and account-wide scans order rows newest-first by
    /// `sort_seq` (`sort_seq DESC, database DESC, table DESC, local_id DESC`,
    /// falling back to `create_time * 1000` when a table lacks integer
    /// `sort_seq`), using the production `Msg_*_SORTSEQ` covering index when
    /// present and a single bounded pass per request otherwise.
    ///
    /// `include_peer` receives each table's resolved peer username (or `None`
    /// when a table's peer cannot be resolved) before any message rows are
    /// queried, allowing callers to skip entire chat tables up front.
    pub fn message_scanner(
        &self,
        query: &MessageScanQuery,
        include_peer: impl Fn(Option<&str>) -> bool,
    ) -> Result<MessageScanner<'_>> {
        validate_scan_query(query)?;
        let (shards, mut cursors) =
            discover_shards_and_cursors(self, query.chat.as_deref(), include_peer)?;
        let mut heap = BinaryHeap::with_capacity(cursors.len());
        let mut by_shard: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (idx, cursor) in cursors.iter().enumerate() {
            by_shard.entry(cursor.shard_idx).or_default().push(idx);
        }
        for (shard_idx, indices) in by_shard {
            let database = shards[shard_idx].database;
            let conn = self.snapshot.open(database)?;
            for cursor_idx in indices {
                match probe_table_head(
                    &conn,
                    database,
                    &mut cursors[cursor_idx],
                    query.after.as_ref(),
                    query.max_rows,
                )? {
                    Some((order_key, local_id)) => {
                        if cursors[cursor_idx].indexed_sort_seq {
                            cursors[cursor_idx].last_fetched = Some((order_key, local_id));
                        }
                        heap.push(HeapEntry {
                            order_key,
                            cursor_idx,
                            local_id,
                        });
                    }
                    None => {
                        cursors[cursor_idx].exhausted = true;
                    }
                }
            }
        }
        Ok(MessageScanner {
            reader: self,
            own_username: query.own_username.clone(),
            max_rows: query.max_rows,
            max_bytes: query.max_bytes,
            shards,
            cursors,
            heap,
            staged: VecDeque::new(),
            zstd: ZstdScratch::new()?,
            scanned_rows: 0,
            scanned_bytes: 0,
            batches_run: 0,
            last_position: None,
        })
    }
}

impl<'a> MessageScanner<'a> {
    fn open_shard<'c>(
        reader: &'a ProfileReader,
        shards: &[ShardMeta<'a>],
        connections: &'c mut BTreeMap<usize, ReadConnection<'a>>,
        shard_idx: usize,
    ) -> Result<&'c Connection> {
        if let std::collections::btree_map::Entry::Vacant(slot) = connections.entry(shard_idx) {
            slot.insert(reader.snapshot.open(shards[shard_idx].database)?);
        }
        Ok(connections
            .get(&shard_idx)
            .expect("shard connection inserted"))
    }

    fn pop_next_entry(
        &mut self,
        connections: &mut BTreeMap<usize, ReadConnection<'a>>,
    ) -> Result<Option<HeapEntry>> {
        if let Some(entry) = self.staged.pop_front() {
            return Ok(Some(entry));
        }
        let Some(entry) = self.heap.pop() else {
            return Ok(None);
        };
        let cursor = &mut self.cursors[entry.cursor_idx];
        let next = if let Some(pair) = cursor.pending.pop_front() {
            Some(pair)
        } else if !cursor.exhausted {
            let conn = Self::open_shard(self.reader, &self.shards, connections, cursor.shard_idx)?;
            refill_table_keys(conn, cursor)?
        } else {
            None
        };
        if let Some((order_key, local_id)) = next {
            self.heap.push(HeapEntry {
                order_key,
                cursor_idx: entry.cursor_idx,
                local_id,
            });
        }
        Ok(Some(entry))
    }

    fn position_of(&self, entry: HeapEntry) -> MessageScanPosition {
        let cursor = &self.cursors[entry.cursor_idx];
        MessageScanPosition {
            order_key: entry.order_key,
            database: self.shards[cursor.shard_idx].database.to_owned(),
            table: cursor.table.name.clone(),
            local_id: entry.local_id,
        }
    }

    /// Whether older rows remain after the last inspected row.
    pub fn has_more(&self) -> bool {
        !self.staged.is_empty() || !self.heap.is_empty()
    }

    /// Cumulative number of message rows inspected by this scanner so far.
    pub fn scanned_rows(&self) -> usize {
        self.scanned_rows
    }

    /// Cumulative number of decoded `message_content` bytes inspected so far.
    pub fn scanned_bytes(&self) -> usize {
        self.scanned_bytes
    }

    /// Scan the next bounded batch of rows in newest-first order, invoke
    /// `prefilter` on each row, and hydrate full [`Message`] records only for
    /// accepted candidates (at most `max_candidates`, 1 to 200).
    ///
    /// Releases all database connections before returning.
    pub fn next_batch(
        &mut self,
        max_candidates: usize,
        mut prefilter: impl FnMut(&mut MessageScanRow<'_>) -> Result<bool>,
    ) -> Result<MessageScanBatch> {
        if max_candidates == 0 || max_candidates > MAX_CANDIDATES_PER_BATCH {
            return Err(ProfileError::InvalidQuery);
        }
        if !self.has_more()
            || self.scanned_rows >= self.max_rows
            || self.scanned_bytes >= self.max_bytes
        {
            let has_more = self.has_more();
            return Ok(MessageScanBatch {
                candidates: Vec::new(),
                scanned_rows: self.scanned_rows,
                scanned_bytes: self.scanned_bytes,
                last_position: self.last_position.clone(),
                has_more,
                budget_exhausted: has_more
                    && (self.scanned_rows >= self.max_rows || self.scanned_bytes >= self.max_bytes),
            });
        }
        let remaining_rows = self.max_rows - self.scanned_rows;
        let target = match self.batches_run {
            0 => max_candidates.clamp(16, 64),
            1 => 128,
            _ => 200,
        }
        .min(remaining_rows);
        self.batches_run = self.batches_run.saturating_add(1);

        let mut connections: BTreeMap<usize, ReadConnection<'a>> = BTreeMap::new();
        let mut entries = Vec::with_capacity(target);
        while entries.len() < target {
            let Some(entry) = self.pop_next_entry(&mut connections)? else {
                break;
            };
            entries.push(entry);
        }

        let mut light_rows = self.fetch_batch_light_rows(&mut connections, &entries)?;
        let FilteredBatch {
            accepted,
            budget_hit,
            consumed,
        } = self.filter_batch_entries(&entries, &mut light_rows, max_candidates, &mut prefilter)?;
        for unvisited in entries[consumed..].iter().rev() {
            self.staged.push_front(*unvisited);
        }

        let candidates = self.hydrate_candidates(&mut connections, accepted)?;
        drop(connections);

        let has_more = self.has_more();
        Ok(MessageScanBatch {
            candidates,
            scanned_rows: self.scanned_rows,
            scanned_bytes: self.scanned_bytes,
            last_position: self.last_position.clone(),
            has_more,
            budget_exhausted: budget_hit && has_more,
        })
    }

    fn fetch_batch_light_rows(
        &self,
        connections: &mut BTreeMap<usize, ReadConnection<'a>>,
        entries: &[HeapEntry],
    ) -> Result<BTreeMap<(usize, i64), LightRow>> {
        let mut by_cursor: BTreeMap<usize, Vec<i64>> = BTreeMap::new();
        for entry in entries {
            by_cursor
                .entry(entry.cursor_idx)
                .or_default()
                .push(entry.local_id);
        }
        let mut light_rows = BTreeMap::new();
        for (cursor_idx, ids) in by_cursor {
            let shard_idx = self.cursors[cursor_idx].shard_idx;
            let conn = Self::open_shard(self.reader, &self.shards, connections, shard_idx)?;
            for (local_id, row) in fetch_light_rows(conn, &self.cursors[cursor_idx], &ids)? {
                light_rows.insert((cursor_idx, local_id), row);
            }
        }
        Ok(light_rows)
    }

    fn filter_batch_entries(
        &mut self,
        entries: &[HeapEntry],
        light_rows: &mut BTreeMap<(usize, i64), LightRow>,
        max_candidates: usize,
        prefilter: &mut impl FnMut(&mut MessageScanRow<'_>) -> Result<bool>,
    ) -> Result<FilteredBatch> {
        let mut accepted = Vec::new();
        let mut budget_hit = false;
        let mut consumed = 0usize;
        let max_blob_bytes = self.reader.snapshot.options.max_blob_bytes;
        for entry in entries {
            consumed += 1;
            let pos = self.position_of(*entry);
            self.scanned_rows += 1;
            self.last_position = Some(pos.clone());
            if let Some(light) = light_rows.remove(&(entry.cursor_idx, entry.local_id)) {
                let cursor = &self.cursors[entry.cursor_idx];
                let shard = &self.shards[cursor.shard_idx];
                let sender = light
                    .real_sender_id
                    .and_then(|id| shard.names.get(&id).map(String::as_str));
                let outgoing = self
                    .own_username
                    .as_deref()
                    .and_then(|own| sender.map(|s| s == own));
                let mut scan_row = MessageScanRow {
                    position: pos.clone(),
                    peer: cursor.peer.as_deref(),
                    sender,
                    outgoing,
                    server_id: light.server_id,
                    local_type: light.local_type,
                    create_time: light.create_time,
                    status: light.status,
                    raw_content: light.raw_content,
                    compression_flag: light.compression_flag,
                    max_blob_bytes,
                    decoded_state: DecodedContentState::NotDecoded,
                    zstd: &mut self.zstd,
                    scanned_bytes: &mut self.scanned_bytes,
                };
                if prefilter(&mut scan_row)? {
                    accepted.push((*entry, pos));
                }
            }
            if self.scanned_rows >= self.max_rows || self.scanned_bytes >= self.max_bytes {
                budget_hit = true;
                break;
            }
            if accepted.len() >= max_candidates {
                break;
            }
        }
        Ok(FilteredBatch {
            accepted,
            budget_hit,
            consumed,
        })
    }

    fn hydrate_candidates(
        &self,
        connections: &mut BTreeMap<usize, ReadConnection<'a>>,
        accepted: Vec<(HeapEntry, MessageScanPosition)>,
    ) -> Result<Vec<(MessageScanPosition, Message)>> {
        let mut accepted_by_cursor: BTreeMap<usize, Vec<i64>> = BTreeMap::new();
        for (entry, _) in &accepted {
            accepted_by_cursor
                .entry(entry.cursor_idx)
                .or_default()
                .push(entry.local_id);
        }
        let mut hydrated: BTreeMap<(usize, i64), Message> = BTreeMap::new();
        for (cursor_idx, ids) in accepted_by_cursor {
            let cursor = &self.cursors[cursor_idx];
            let shard = &self.shards[cursor.shard_idx];
            let conn = Self::open_shard(self.reader, &self.shards, connections, cursor.shard_idx)?;
            for (local_id, msg) in hydrate_table_messages(
                self.reader,
                conn,
                shard.database,
                &shard.names,
                cursor,
                self.own_username.as_deref(),
                &ids,
            )? {
                hydrated.insert((cursor_idx, local_id), msg);
            }
        }
        Ok(accepted
            .into_iter()
            .filter_map(|(entry, pos)| {
                hydrated
                    .remove(&(entry.cursor_idx, entry.local_id))
                    .map(|msg| (pos, msg))
            })
            .collect())
    }
}

#[cfg(test)]
#[path = "reader_message_search_tests.rs"]
mod tests;
