//! Sidecar-only inbox storage and retention for opt-in unsafe unrecognized pushes.
//!
//! Raw push bytes stay sealed in `agent/control.sqlite` (`unsafe-push-raw:*`)
//! and are never written to the official profile. All queries use primary-key
//! index range scans over zero-padded 20-digit sequence numbers (no full-table
//! `SCAN`, no `USE TEMP B-TREE`).

use crate::retention::{SKIPPED_CONTROL_PER_FORM, SKIPPED_CONTROL_TOTAL};
use crate::Store;
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const SEQ_KEY: &str = "unsafe-push-seq";
const EVICTED_KEY: &str = "unsafe-push-evicted";
const META_PREFIX: &str = "unsafe-push-meta:";
const META_END: &str = "unsafe-push-meta;";
const PENDING_PREFIX: &str = "unsafe-push-pending:";
const PENDING_END: &str = "unsafe-push-pending;";
const RAW_PREFIX: &str = "unsafe-push-raw:";
const DEDUP_PREFIX: &str = "unsafe-push-dedup:";

/// Public ID prefix for live unsafe push inbox entries.
pub const UNSAFE_PUSH_ID_PREFIX: &str = "push_";

/// Filter for listing live unsafe pushes in [`Store::list_unsafe_pushes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafePushStateFilter {
    Pending,
    Handled,
    All,
}

/// One scanned page of live unsafe pushes from [`Store::list_unsafe_pushes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsafePushPage {
    pub items: Vec<UnsafePushStoredMeta>,
    pub last_scanned_seq: Option<u64>,
    pub has_more: bool,
}

/// Format a zero-padded 20-digit sequence key under `prefix`.
pub fn unsafe_push_seq_key(prefix: &str, seq: u64) -> String {
    format!("{prefix}{seq:020}")
}

/// Format a live unsafe push ID from its monotonic sequence number.
pub fn format_unsafe_push_id(seq: u64) -> String {
    format!("{UNSAFE_PUSH_ID_PREFIX}{seq:020}")
}

/// Parse a live unsafe push ID (`push_<20 digits>`) back into its sequence number.
pub fn parse_unsafe_push_id(id: &str) -> Option<u64> {
    let digits = id.strip_prefix(UNSAFE_PUSH_ID_PREFIX)?;
    if digits.len() != 20 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seq = digits.parse::<u64>().ok()?;
    (seq > 0).then_some(seq)
}

/// Metadata stored in `unsafe-push-meta:{seq:020}` (never contains raw bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnsafePushStoredMeta {
    pub id: String,
    pub seq: u64,
    pub source: String,
    pub stream: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_type: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_message_type: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operation_ids: Vec<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    pub received_at: i64,
    pub payload_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

type FormKey = (
    String,
    Option<i64>,
    Option<i64>,
    Option<u64>,
    Option<String>,
    Vec<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
);

impl UnsafePushStoredMeta {
    fn form_key(&self) -> FormKey {
        (
            self.source.clone(),
            self.command_id,
            self.message_type,
            self.app_message_type,
            self.classification.clone(),
            self.operation_ids.clone(),
            self.system_kind.clone(),
            self.peer_kind.clone(),
            self.reason.clone(),
        )
    }
}

fn read_u64_key(tx: &rusqlite::Connection, key: &str) -> Result<u64> {
    let raw: Option<Vec<u8>> = tx
        .query_row("SELECT value FROM runtime WHERE key=?1", [key], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(raw
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0))
}

fn write_u64_key(tx: &Transaction, key: &str, value: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO runtime(key,value) VALUES(?1,?2) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value.to_string().as_bytes()],
    )?;
    Ok(())
}

pub(crate) fn increment_unsafe_push_evicted(tx: &Transaction, delta: u64) -> Result<()> {
    if delta == 0 {
        return Ok(());
    }
    let next = read_u64_key(tx, EVICTED_KEY)?.saturating_add(delta);
    write_u64_key(tx, EVICTED_KEY, next)
}

/// Cascade deletion when `age_runtime` expires a `skipped-control:` or
/// `unsafe-push-*` row at 30 days.
pub(crate) fn cascade_expired_runtime(
    tx: &Transaction,
    expired_key: &str,
    keep_sync_control: impl FnOnce(&str) -> Result<bool>,
) -> Result<usize> {
    if let Some(receipt) = expired_key.strip_prefix("skipped-control:") {
        if !keep_sync_control(receipt)? {
            return Ok(tx.execute(
                "DELETE FROM runtime WHERE key=?1",
                [format!("sync-control:{receipt}")],
            )?);
        }
        return Ok(0);
    }
    cascade_expired_unsafe_push(tx, expired_key)
}

/// Cascade deletion when `age_runtime` expires an `unsafe-push-meta:{seq}` or
/// standalone `unsafe-push-pending:{seq}` row at 30 days.
pub(crate) fn cascade_expired_unsafe_push(tx: &Transaction, expired_key: &str) -> Result<usize> {
    if let Some(seq_str) = expired_key.strip_prefix(META_PREFIX) {
        let pending_deleted = tx.execute(
            "DELETE FROM runtime WHERE key=?1",
            [format!("{PENDING_PREFIX}{seq_str}")],
        )?;
        if pending_deleted > 0 {
            increment_unsafe_push_evicted(tx, pending_deleted as u64)?;
        }
        let raw_deleted = tx.execute(
            "DELETE FROM runtime WHERE key=?1",
            [format!("{RAW_PREFIX}{seq_str}")],
        )?;
        return Ok(pending_deleted + raw_deleted);
    }
    if expired_key.starts_with(PENDING_PREFIX) {
        increment_unsafe_push_evicted(tx, 1)?;
    }
    Ok(0)
}

/// Trim `unsafe-push-*` rows according to owner decision 2026-12-25:
/// - While `allow_unsafe_protocol` is true, unacknowledged pushes keep up to
///   [`SKIPPED_CONTROL_TOTAL`] (512) newest entries without the
///   [`SKIPPED_CONTROL_PER_FORM`] (32) per-form cap; acknowledged rows still
///   observe the per-form and total caps.
/// - While `allow_unsafe_protocol` is false, all rows observe both
///   [`SKIPPED_CONTROL_PER_FORM`] and [`SKIPPED_CONTROL_TOTAL`].
///
/// Uses only primary-key range scans (no `SCAN`, no `USE TEMP B-TREE`).
pub(crate) fn prune_unsafe_pushes(
    tx: &Transaction,
    budget: &mut i64,
    allow_unsafe_protocol: bool,
) -> Result<usize> {
    if *budget <= 0 {
        return Ok(0);
    }
    let pending: BTreeSet<String> = {
        let mut q = tx.prepare(
            "SELECT key FROM runtime \
             WHERE key>=?1 AND key<?2 ORDER BY key ASC",
        )?;
        let rows = q.query_map(params![PENDING_PREFIX, PENDING_END], |r| {
            r.get::<_, String>(0)
        })?;
        rows.filter_map(|row| {
            row.ok()
                .and_then(|k| k.strip_prefix(PENDING_PREFIX).map(str::to_owned))
        })
        .collect()
    };

    let entries: Vec<(String, Option<UnsafePushStoredMeta>)> = {
        let mut q = tx.prepare(
            "SELECT key, value FROM runtime \
             WHERE key>=?1 AND key<?2 ORDER BY key ASC",
        )?;
        let rows = q.query_map(params![META_PREFIX, META_END], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (key, value) = row?;
            if let Some(seq_str) = key.strip_prefix(META_PREFIX) {
                let parsed = serde_json::from_slice::<UnsafePushStoredMeta>(&value).ok();
                out.push((seq_str.to_owned(), parsed));
            }
        }
        out
    };
    if entries.is_empty() {
        return Ok(0);
    }

    let total_cap = SKIPPED_CONTROL_TOTAL.max(0) as usize;
    let per_form_cap = SKIPPED_CONTROL_PER_FORM.max(0) as usize;
    let mut to_remove: BTreeSet<String> = BTreeSet::new();

    // Pass 1: corrupt metadata rows are always removed; apply per-form cap to
    // handled rows (and all rows when switch is off), newest first.
    let mut form_counts: BTreeMap<FormKey, usize> = BTreeMap::new();
    for (seq_str, meta) in entries.iter().rev() {
        let Some(meta) = meta else {
            to_remove.insert(seq_str.clone());
            continue;
        };
        let is_pending = pending.contains(seq_str);
        if allow_unsafe_protocol && is_pending {
            continue;
        }
        let count = form_counts.entry(meta.form_key()).or_insert(0);
        *count += 1;
        if *count > per_form_cap {
            to_remove.insert(seq_str.clone());
        }
    }

    // Pass 2: enforce total cap (512). When switch is on, keep newest pending
    // entries ahead of handled entries so handled history never evicts pending work.
    let remaining_total = entries.len().saturating_sub(to_remove.len());
    if remaining_total > total_cap {
        let mut excess = remaining_total - total_cap;
        if allow_unsafe_protocol {
            // Trim oldest handled rows first.
            for (seq_str, _) in &entries {
                if excess == 0 {
                    break;
                }
                if !to_remove.contains(seq_str) && !pending.contains(seq_str) {
                    to_remove.insert(seq_str.clone());
                    excess -= 1;
                }
            }
        }
        // Trim oldest remaining rows (including pending if >512 pending exist).
        for (seq_str, _) in &entries {
            if excess == 0 {
                break;
            }
            if to_remove.insert(seq_str.clone()) {
                excess -= 1;
            }
        }
    }

    let mut removed = 0usize;
    let mut evicted_pending = 0u64;
    for seq_str in to_remove {
        if *budget <= 0 {
            break;
        }
        removed += tx.execute(
            "DELETE FROM runtime WHERE key=?1",
            [format!("{META_PREFIX}{seq_str}")],
        )?;
        let pending_del = tx.execute(
            "DELETE FROM runtime WHERE key=?1",
            [format!("{PENDING_PREFIX}{seq_str}")],
        )?;
        if pending_del > 0 {
            evicted_pending += pending_del as u64;
            removed += pending_del;
        }
        removed += tx.execute(
            "DELETE FROM runtime WHERE key=?1",
            [format!("{RAW_PREFIX}{seq_str}")],
        )?;
        *budget = (*budget - 1).max(0);
    }
    if evicted_pending > 0 {
        increment_unsafe_push_evicted(tx, evicted_pending)?;
    }
    Ok(removed)
}

impl Store {
    /// Atomically enqueue one unrecognized push into the account's sidecar inbox.
    /// Returns `Ok(None)` if `dedup_digest` was already enqueued.
    ///
    /// Writes `unsafe-push-meta:` before `unsafe-push-pending:` and
    /// `unsafe-push-raw:` so 30-day age expiry encounters metadata first and
    /// cascades cleanly.
    pub fn enqueue_unsafe_push<FMeta, FSeal>(
        &self,
        account: &str,
        dedup_digest: &str,
        build_meta: FMeta,
        seal_raw: FSeal,
    ) -> Result<Option<UnsafePushStoredMeta>>
    where
        FMeta: FnOnce(u64, String) -> UnsafePushStoredMeta,
        FSeal: FnOnce(&str) -> Result<Vec<u8>>,
    {
        let dedup_key = format!("{DEDUP_PREFIX}{dedup_digest}");
        self.control(account, |db| {
            let tx = db.transaction()?;
            let existing: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT value FROM runtime WHERE key=?1",
                    [&dedup_key],
                    |r| r.get(0),
                )
                .optional()?;
            if existing.is_some() {
                return Ok(None);
            }
            let seq = read_u64_key(&tx, SEQ_KEY)?.saturating_add(1);
            let seq_str = format!("{seq:020}");
            let id = format_unsafe_push_id(seq);
            let meta = build_meta(seq, id);
            let meta_bytes = serde_json::to_vec(&meta)?;
            let meta_key = format!("{META_PREFIX}{seq_str}");
            let pending_key = format!("{PENDING_PREFIX}{seq_str}");
            let raw_key = format!("{RAW_PREFIX}{seq_str}");
            let sealed_raw = seal_raw(&raw_key)?;

            tx.execute(
                "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![&meta_key, &meta_bytes],
            )?;
            tx.execute(
                "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![&pending_key, b"1".as_slice()],
            )?;
            tx.execute(
                "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![&raw_key, &sealed_raw],
            )?;
            tx.execute(
                "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![&dedup_key, seq_str.as_bytes()],
            )?;
            write_u64_key(&tx, SEQ_KEY, seq)?;
            tx.commit()?;
            Ok(Some(meta))
        })
    }

    /// Check whether a dedup digest was already enqueued into the live inbox.
    pub fn has_unsafe_push_dedup(&self, account: &str, dedup_digest: &str) -> Result<bool> {
        let key = format!("{DEDUP_PREFIX}{dedup_digest}");
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime WHERE key=?1)",
                [&key],
                |r| r.get::<_, bool>(0),
            )?)
        })
    }

    /// List live unsafe pushes in arrival order using PK range scans.
    /// Returns the matching page alongside the last scanned sequence and whether
    /// additional rows may remain after it.
    pub fn list_unsafe_pushes(
        &self,
        account: &str,
        state: UnsafePushStateFilter,
        after_seq: Option<u64>,
        limit: usize,
    ) -> Result<UnsafePushPage> {
        let limit = limit.clamp(1, 512);
        self.control(account, |db| match state {
            UnsafePushStateFilter::Pending => {
                let lower = match after_seq {
                    Some(seq) => unsafe_push_seq_key(PENDING_PREFIX, seq),
                    None => PENDING_PREFIX.to_owned(),
                };
                let mut q = db.prepare(
                    "SELECT key FROM runtime \
                     WHERE key>?1 AND key<?2 ORDER BY key ASC LIMIT ?3",
                )?;
                let keys: Vec<String> = q
                    .query_map(params![lower, PENDING_END, (limit + 1) as i64], |r| {
                        r.get(0)
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let has_more = keys.len() > limit;
                let mut out = Vec::with_capacity(limit.min(keys.len()));
                let mut last_scanned_seq = None;
                for key in keys.into_iter().take(limit) {
                    if let Some(seq_str) = key.strip_prefix(PENDING_PREFIX) {
                        if let Ok(seq) = seq_str.parse::<u64>() {
                            last_scanned_seq = Some(seq);
                        }
                        let meta_key = format!("{META_PREFIX}{seq_str}");
                        if let Some(raw) = db
                            .query_row("SELECT value FROM runtime WHERE key=?1", [&meta_key], |r| {
                                r.get::<_, Vec<u8>>(0)
                            })
                            .optional()?
                        {
                            if let Ok(meta) = serde_json::from_slice::<UnsafePushStoredMeta>(&raw) {
                                out.push(meta);
                            }
                        }
                    }
                }
                Ok(UnsafePushPage {
                    items: out,
                    last_scanned_seq,
                    has_more,
                })
            }
            UnsafePushStateFilter::All => {
                let lower = match after_seq {
                    Some(seq) => unsafe_push_seq_key(META_PREFIX, seq),
                    None => META_PREFIX.to_owned(),
                };
                let mut q = db.prepare(
                    "SELECT key, value FROM runtime \
                     WHERE key>?1 AND key<?2 ORDER BY key ASC LIMIT ?3",
                )?;
                let rows: Vec<(String, Vec<u8>)> = q
                    .query_map(params![lower, META_END, (limit + 1) as i64], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let has_more = rows.len() > limit;
                let mut out = Vec::with_capacity(limit.min(rows.len()));
                let mut last_scanned_seq = None;
                for (key, raw) in rows.into_iter().take(limit) {
                    if let Some(seq) = key
                        .strip_prefix(META_PREFIX)
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        last_scanned_seq = Some(seq);
                    }
                    if let Ok(meta) = serde_json::from_slice::<UnsafePushStoredMeta>(&raw) {
                        out.push(meta);
                    }
                }
                Ok(UnsafePushPage {
                    items: out,
                    last_scanned_seq,
                    has_more,
                })
            }
            UnsafePushStateFilter::Handled => {
                // Iterate bounded PK range chunks so >512 pending rows before
                // periodic retention never hide later handled pushes.
                let mut lower = match after_seq {
                    Some(seq) => unsafe_push_seq_key(META_PREFIX, seq),
                    None => META_PREFIX.to_owned(),
                };
                let mut out = Vec::new();
                let mut last_scanned_seq = None;
                let mut has_more = false;
                let chunk_size = 256i64;
                let mut q = db.prepare(
                    "SELECT key, value FROM runtime \
                     WHERE key>?1 AND key<?2 ORDER BY key ASC LIMIT ?3",
                )?;
                loop {
                    let rows: Vec<(String, Vec<u8>)> = q
                        .query_map(params![&lower, META_END, chunk_size], |r| {
                            Ok((r.get(0)?, r.get(1)?))
                        })?
                        .collect::<rusqlite::Result<_>>()?;
                    if rows.is_empty() {
                        break;
                    }
                    let exhausted_chunk = (rows.len() as i64) < chunk_size;
                    for (key, raw) in rows {
                        lower = key.clone();
                        if let Some(seq) = key
                            .strip_prefix(META_PREFIX)
                            .and_then(|s| s.parse::<u64>().ok())
                        {
                            last_scanned_seq = Some(seq);
                        }
                        if let Ok(meta) = serde_json::from_slice::<UnsafePushStoredMeta>(&raw) {
                            if meta.acknowledged_at.is_some() {
                                if out.len() >= limit {
                                    has_more = true;
                                    break;
                                }
                                out.push(meta);
                            }
                        }
                    }
                    if has_more || exhausted_chunk {
                        break;
                    }
                }
                Ok(UnsafePushPage {
                    items: out,
                    last_scanned_seq,
                    has_more,
                })
            }
        })
    }

    /// Read one live unsafe push's metadata (without raw bytes) by sequence.
    pub fn get_unsafe_push_meta(
        &self,
        account: &str,
        seq: u64,
    ) -> Result<Option<UnsafePushStoredMeta>> {
        let meta_key = unsafe_push_seq_key(META_PREFIX, seq);
        self.control(account, |db| {
            let Some(meta_bytes) = db
                .query_row("SELECT value FROM runtime WHERE key=?1", [&meta_key], |r| {
                    r.get::<_, Vec<u8>>(0)
                })
                .optional()?
            else {
                return Ok(None);
            };
            Ok(Some(serde_json::from_slice(&meta_bytes)?))
        })
    }

    /// Scrub raw payload bytes and remove pending index for a recalled push,
    /// retaining only the non-sensitive handled metadata tombstone.
    pub fn scrub_unsafe_push_raw(&self, account: &str, seq: u64, now: i64) -> Result<bool> {
        let seq_str = format!("{seq:020}");
        self.control(account, |db| {
            let tx = db.transaction()?;
            let scrubbed = scrub_unsafe_push_tx(&tx, &seq_str, now)?;
            tx.commit()?;
            Ok(scrubbed)
        })
    }

    /// O(1) scrub of a live unsafe push's raw bytes and pending index by its dedup digest
    /// (for example when the underlying saved message is recalled).
    pub fn scrub_unsafe_push_by_dedup(
        &self,
        account: &str,
        dedup_digest: &str,
        now: i64,
    ) -> Result<bool> {
        let dedup_key = format!("{DEDUP_PREFIX}{dedup_digest}");
        self.control(account, |db| {
            let tx = db.transaction()?;
            let Some(seq_bytes) = tx
                .query_row(
                    "SELECT value FROM runtime WHERE key=?1",
                    [&dedup_key],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?
            else {
                return Ok(false);
            };
            let Ok(seq_str) = std::str::from_utf8(&seq_bytes) else {
                return Ok(false);
            };
            let scrubbed = scrub_unsafe_push_tx(&tx, seq_str, now)?;
            tx.commit()?;
            Ok(scrubbed)
        })
    }

    /// Read one live unsafe push's metadata and vault-sealed raw bytes by sequence.
    pub fn get_unsafe_push(
        &self,
        account: &str,
        seq: u64,
    ) -> Result<Option<(UnsafePushStoredMeta, String, Vec<u8>)>> {
        let meta_key = unsafe_push_seq_key(META_PREFIX, seq);
        let raw_key = unsafe_push_seq_key(RAW_PREFIX, seq);
        self.control(account, |db| {
            let Some(meta_bytes) = db
                .query_row("SELECT value FROM runtime WHERE key=?1", [&meta_key], |r| {
                    r.get::<_, Vec<u8>>(0)
                })
                .optional()?
            else {
                return Ok(None);
            };
            let Some(sealed_raw) = db
                .query_row("SELECT value FROM runtime WHERE key=?1", [&raw_key], |r| {
                    r.get::<_, Vec<u8>>(0)
                })
                .optional()?
            else {
                return Ok(None);
            };
            let meta: UnsafePushStoredMeta = serde_json::from_slice(&meta_bytes)?;
            Ok(Some((meta, raw_key, sealed_raw)))
        })
    }

    /// Return whether `seq` was ever issued for this account (so callers can
    /// distinguish `410 unsafe_push_expired` from `404 unsafe_push_not_found`).
    pub fn unsafe_push_seq_was_issued(&self, account: &str, seq: u64) -> Result<bool> {
        if seq == 0 {
            return Ok(false);
        }
        self.control(account, |db| {
            let max_seq = read_u64_key(db, SEQ_KEY)?;
            Ok(seq <= max_seq)
        })
    }

    /// Explicitly mark a live unsafe push acknowledged (idempotent).
    /// Returns `Ok(None)` if the push does not exist (expired or unknown).
    pub fn ack_unsafe_push(
        &self,
        account: &str,
        seq: u64,
        outcome: &str,
        now: i64,
    ) -> Result<Option<UnsafePushStoredMeta>> {
        let meta_key = unsafe_push_seq_key(META_PREFIX, seq);
        let pending_key = unsafe_push_seq_key(PENDING_PREFIX, seq);
        self.control(account, |db| {
            let tx = db.transaction()?;
            let Some(meta_bytes) = tx
                .query_row("SELECT value FROM runtime WHERE key=?1", [&meta_key], |r| {
                    r.get::<_, Vec<u8>>(0)
                })
                .optional()?
            else {
                return Ok(None);
            };
            let mut meta: UnsafePushStoredMeta = serde_json::from_slice(&meta_bytes)?;
            if meta.acknowledged_at.is_none() {
                meta.acknowledged_at = Some(now);
                meta.outcome = Some(outcome.to_owned());
                let updated = serde_json::to_vec(&meta)?;
                tx.execute(
                    "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![&meta_key, &updated],
                )?;
            }
            tx.execute("DELETE FROM runtime WHERE key=?1", [&pending_key])?;
            tx.commit()?;
            Ok(Some(meta))
        })
    }

    /// Return `(pending_count, evicted_count)` for an account's unsafe push inbox.
    pub fn unsafe_push_counts(&self, account: &str) -> Result<(u64, u64)> {
        self.control(account, |db| {
            let pending: i64 = db.query_row(
                "SELECT count(*) FROM runtime WHERE key>=?1 AND key<?2",
                params![PENDING_PREFIX, PENDING_END],
                |r| r.get(0),
            )?;
            let evicted = read_u64_key(db, EVICTED_KEY)?;
            Ok((pending.max(0) as u64, evicted))
        })
    }

    /// List retained `skipped-control:` rows (receipt suffix + metadata JSON) via PK scan.
    pub fn list_retained_skipped_controls(
        &self,
        account: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let limit = limit.clamp(1, 513) as i64;
        self.control(account, |db| {
            let mut q = db.prepare(
                "SELECT key, value FROM runtime \
                 WHERE key>='skipped-control:' AND key<'skipped-control;' \
                 ORDER BY key ASC LIMIT ?1",
            )?;
            let rows = q.query_map([limit], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (key, val) = row?;
                if let Some(receipt) = key.strip_prefix("skipped-control:") {
                    out.push((receipt.to_owned(), val));
                }
            }
            Ok(out)
        })
    }

    /// List retained `favorite-skipped:` keys (hash suffix + sealed bytes) via PK scan.
    pub fn list_retained_favorite_skips(
        &self,
        account: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let limit = limit.clamp(1, 513) as i64;
        self.control(account, |db| {
            let mut q = db.prepare(
                "SELECT key, value FROM runtime \
                 WHERE key>='favorite-skipped:' AND key<'favorite-skipped;' \
                 ORDER BY key ASC LIMIT ?1",
            )?;
            let rows = q.query_map([limit], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (key, val) = row?;
                if let Some(hash) = key.strip_prefix("favorite-skipped:") {
                    out.push((hash.to_owned(), val));
                }
            }
            Ok(out)
        })
    }
}

fn scrub_unsafe_push_tx(tx: &Transaction, seq_str: &str, now: i64) -> Result<bool> {
    let meta_key = format!("{META_PREFIX}{seq_str}");
    let pending_key = format!("{PENDING_PREFIX}{seq_str}");
    let raw_key = format!("{RAW_PREFIX}{seq_str}");
    let pending_del = tx.execute("DELETE FROM runtime WHERE key=?1", [&pending_key])?;
    let raw_del = tx.execute("DELETE FROM runtime WHERE key=?1", [&raw_key])?;
    if let Some(meta_bytes) = tx
        .query_row("SELECT value FROM runtime WHERE key=?1", [&meta_key], |r| {
            r.get::<_, Vec<u8>>(0)
        })
        .optional()?
    {
        if let Ok(mut meta) = serde_json::from_slice::<UnsafePushStoredMeta>(&meta_bytes) {
            if meta.acknowledged_at.is_none() {
                meta.acknowledged_at = Some(now);
                meta.outcome = Some("ignored".to_owned());
                let updated = serde_json::to_vec(&meta)?;
                tx.execute(
                    "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![&meta_key, &updated],
                )?;
            }
        }
    }
    Ok(pending_del > 0 || raw_del > 0)
}

#[cfg(test)]
#[path = "unsafe_pushes_tests.rs"]
mod tests;
