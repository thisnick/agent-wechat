//! Full unbounded sidecar retention, `VACUUM`, and strictly read-only trim
//! preview for `wx daemon doctor` / `wx daemon doctor --fix`.
//!
//! All three paths (`Store::retention_step`, `Store::trim_account_retention`,
//! and [`preview_account_trim_readonly`]) call the same single transaction
//! implementation ([`retention_step_on_db`]) so preview and `--fix` never
//! diverge from the daemon's own retention rules.
use super::*;
use std::path::Path;

/// Rows processed per transaction during offline trim (`wx daemon doctor --fix`)
/// and read-only preview when no live daemon is contending on `control.sqlite`.
const TRIM_STEP_ROWS: i64 = 2_000;
/// `runtime` rows scanned per transaction during offline trim and preview.
const TRIM_RUNTIME_SCAN: i64 = 20_000;
/// Maximum outer passes so cascading cleanups (e.g., removing deep download
/// renewal chains, then freeing their now-unreferenced `media_assets`, or
/// retiring a mutation then freeing its owned `runtime` keys) settle in one run.
const MAX_OUTER_PASSES: usize = 16;
/// Upper safety bound on steps per outer pass.
const MAX_STEPS_PER_PASS: usize = 100_000;
/// Batch size for expiring sticker preparation assets during offline trim.
const STICKER_EXPIRE_BATCH: u32 = 1_000;
/// Upper safety bound on sticker preparation expiry batches.
const MAX_STICKER_EXPIRE_BATCHES: usize = 1_000;
/// Below this database size, read-only preview runs `VACUUM` on its private
/// temp copy for a byte-exact post-vacuum size; larger databases estimate from
/// post-retention freelist pages so preview stays fast and needs only 1x temp space.
const PREVIEW_EXACT_VACUUM_MAX_BYTES: i64 = 16 * 1024 * 1024;
/// Message reported when `VACUUM` cannot run due to insufficient free disk space.
const VACUUM_NEEDS_SPACE_MESSAGE: &str =
    "insufficient free disk space for VACUUM (needs about 2x the account store size)";

/// Row and payload-byte delta for one table or `runtime` key family.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrimCount {
    /// Table name or `runtime` key family prefix.
    pub name: String,
    /// Row count before retention.
    pub rows_before: i64,
    /// Row count after retention.
    pub rows_after: i64,
    /// Rows removed (`rows_before - rows_after`, clamped at 0).
    pub rows_removed: i64,
    /// Stored payload bytes before retention.
    pub bytes_before: i64,
    /// Stored payload bytes after retention.
    pub bytes_after: i64,
    /// Stored payload bytes removed (`bytes_before - bytes_after`, clamped at 0).
    pub bytes_removed: i64,
}

/// Before/after measurements for trimming (or previewing a trim of) one
/// account's `control.sqlite`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountTrimReport {
    /// Account ID.
    pub account_id: String,
    /// Allocated database size (`page_count * page_size`) before trim.
    pub file_bytes_before: i64,
    /// Freelist size (`freelist_count * page_size`) before trim.
    pub free_bytes_before: i64,
    /// Allocated database size after trim and `VACUUM` (or estimated post-vacuum size for preview).
    pub file_bytes_after: i64,
    /// Freelist size after trim (0 after real `VACUUM`).
    pub free_bytes_after: i64,
    /// Reclaimed (or estimated reclaimable) bytes.
    pub reclaimed_bytes: i64,
    /// Per-table row and byte changes, largest `rows_removed` / `bytes_removed` first.
    pub tables: Vec<TrimCount>,
    /// Per-`runtime` key family row and byte changes, largest `rows_removed` / `bytes_removed` first.
    pub runtime_families: Vec<TrimCount>,
    /// Total rows removed across all tables.
    pub total_rows_removed: i64,
    /// Number of retention steps executed.
    pub steps: usize,
    /// Whether `VACUUM` ran on the real database.
    pub vacuumed: bool,
    /// Reason `VACUUM` was skipped (for example insufficient disk space), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vacuum_skipped_reason: Option<String>,
    /// Cached sidecar media payload files removed (or eligible for removal in preview).
    pub media_files_removed: usize,
}

impl AccountTrimReport {
    /// Build a report by diffing full `before` and `after` [`StorageUsage`] snapshots.
    pub fn from_diff(
        account_id: impl Into<String>,
        before: &StorageUsage,
        after: &StorageUsage,
        steps: usize,
        vacuumed: bool,
        vacuum_skipped_reason: Option<String>,
        media_files_removed: usize,
    ) -> Self {
        let tables = diff_counts(&before.tables, &after.tables);
        let runtime_families = diff_counts(&before.runtime_families, &after.runtime_families);
        let total_rows_removed = tables.iter().map(|t| t.rows_removed).sum();
        let reclaimed_bytes = before.file_bytes.saturating_sub(after.file_bytes).max(0);
        Self {
            account_id: account_id.into(),
            file_bytes_before: before.file_bytes,
            free_bytes_before: before.free_bytes,
            file_bytes_after: after.file_bytes,
            free_bytes_after: after.free_bytes,
            reclaimed_bytes,
            tables,
            runtime_families,
            total_rows_removed,
            steps,
            vacuumed,
            vacuum_skipped_reason,
            media_files_removed,
        }
    }
}

fn diff_counts(before: &[StorageCount], after: &[StorageCount]) -> Vec<TrimCount> {
    let mut before_map: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
    for item in before {
        before_map.insert(&item.name, (item.rows, item.bytes));
    }
    let mut after_map: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
    for item in after {
        after_map.insert(&item.name, (item.rows, item.bytes));
    }
    let mut names: BTreeSet<&str> = BTreeSet::new();
    names.extend(before_map.keys().copied());
    names.extend(after_map.keys().copied());

    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let (rows_before, bytes_before) = before_map.get(name).copied().unwrap_or((0, 0));
        let (rows_after, bytes_after) = after_map.get(name).copied().unwrap_or((0, 0));
        let rows_removed = rows_before.saturating_sub(rows_after).max(0);
        let bytes_removed = bytes_before.saturating_sub(bytes_after).max(0);
        out.push(TrimCount {
            name: name.to_owned(),
            rows_before,
            rows_after,
            rows_removed,
            bytes_before,
            bytes_after,
            bytes_removed,
        });
    }
    out.sort_by(|a, b| {
        b.rows_removed
            .cmp(&a.rows_removed)
            .then(b.bytes_removed.cmp(&a.bytes_removed))
            .then(b.bytes_before.cmp(&a.bytes_before))
            .then(a.name.cmp(&b.name))
    });
    out
}

fn step_changes(step: &RetentionStep) -> usize {
    step.expired_reviews
        + step.compacted
        + step.retired
        + step.runtime_removed
        + step.idle_assets
        + step.expired_previews
}

/// Shared outer/inner retention settling loop used by both
/// [`preview_account_trim_readonly`] and [`Store::trim_account_retention`].
fn run_retention_passes(
    mut run_step: impl FnMut(i64) -> Result<(RetentionStep, usize)>,
) -> Result<(RetentionStep, usize, usize)> {
    let mut total = RetentionStep::default();
    let mut steps = 0usize;
    let mut files_removed = 0usize;
    for _ in 0..MAX_OUTER_PASSES {
        let mut after = 0i64;
        let mut pass_changes = 0usize;
        for _ in 0..MAX_STEPS_PER_PASS {
            let (step, evicted) = run_step(after)?;
            total.add(&step);
            steps += 1;
            pass_changes += step_changes(&step);
            files_removed += evicted;
            after = step.runtime_after;
            if !step.more {
                break;
            }
        }
        if pass_changes == 0 {
            break;
        }
    }
    Ok((total, steps, files_removed))
}

/// Single transaction implementation shared by [`Store::retention_step`],
/// [`Store::trim_account_retention`], and [`preview_account_trim_readonly`].
pub(super) fn retention_step_on_db(
    db: &mut Connection,
    account: &str,
    now: i64,
    runtime_after: i64,
    step_rows: i64,
    runtime_scan: i64,
) -> Result<(RetentionStep, Vec<String>)> {
    let tx = db.transaction()?;
    mark_day(&tx, now)?;
    let mut budget = step_rows;
    let mut step = RetentionStep {
        expired_reviews: expire_reviews(&tx, account, now, &mut budget)?,
        ..Default::default()
    };
    step.compacted = compact(&tx, now, &mut budget)?;
    step.retired =
        retire_receipts(&tx, now, &mut budget)? + remove_download_jobs(&tx, now, &mut budget)?;
    step.idle_assets = remove_idle_assets(&tx, now, &mut budget)?;
    let (sidecar_removed, evicted_files) = prune_sidecar_media_assets(&tx, now, &mut budget)?;
    step.idle_assets += sidecar_removed;
    step.expired_previews = remove_expired_previews(&tx, now, &mut budget)?;
    let finished =
        remove_finished(&tx, now, &mut budget)? + prune_skipped_controls(&tx, &mut budget)?;
    let (removed, last, full) = age_runtime(&tx, now, runtime_after, runtime_scan)?;
    step.runtime_removed = removed + finished;
    step.runtime_after = last;
    step.more = budget <= 0 || full;
    tx.commit()?;
    Ok((step, evicted_files))
}

fn has_base_account_tables(db: &Connection) -> Result<bool> {
    for table in ["runtime", "apply_intents"] {
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
            [table],
            |r| r.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
    }
    Ok(true)
}

fn page_sizes(db: &Connection) -> Result<(i64, i64)> {
    let page: i64 = db.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let total: i64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let free: i64 = db.pragma_query_value(None, "freelist_count", |r| r.get(0))?;
    Ok((total.saturating_mul(page), free.saturating_mul(page)))
}

/// Preview what running full unbounded retention and `VACUUM` (`wx daemon doctor --fix`)
/// would trim on a stopped account's `control.sqlite`, without modifying the data folder.
///
/// Copies the database family into a private temporary directory via
/// [`admission::copy_family_readonly`] (re-validating the copied WAL before opening),
/// runs the exact same retention logic as the daemon on that copy, and diffs before/after
/// counts. Returns `Ok(None)` when the database has not been populated with account tables yet.
pub fn preview_account_trim_readonly(
    control_path: &Path,
    account_id: &str,
    now: i64,
) -> Result<Option<AccountTrimReport>> {
    let inspect = admission::inspect_readonly(control_path, ACCOUNT_SCHEMA_VERSION);
    anyhow::ensure!(
        inspect.exists && inspect.valid_sqlite_header,
        "control.sqlite is missing or has an invalid SQLite header"
    );
    anyhow::ensure!(
        matches!(
            inspect.wal,
            admission::WalInspection::Valid {
                retain_recovery: false
            }
        ),
        "control.sqlite has a WAL or recovery warning; skipping preview"
    );
    anyhow::ensure!(
        inspect
            .schema_version
            .is_some_and(|v| (1..=ACCOUNT_SCHEMA_VERSION).contains(&v)),
        "control.sqlite schema version is unsupported for preview"
    );
    anyhow::ensure!(
        inspect
            .members
            .iter()
            .all(|m| m.is_regular_file && m.private && m.read_error.is_none()),
        "control.sqlite family is not private regular files"
    );

    let temp = wechat_platform::private_tempdir("store-trim-preview-")?;
    let temp_db_path = temp.path().join("control.sqlite");
    admission::copy_family_readonly(control_path, &temp_db_path)?;

    let mut db = Connection::open_with_flags(
        &temp_db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    if !has_base_account_tables(&db)? {
        return Ok(None);
    }
    // Fold any copied WAL pages into the temp copy so pre-migration sizes
    // reflect the real stopped database before retention.
    crate::media::checkpoint(&db)?;
    let (file_bytes_before, free_bytes_before) = page_sizes(&db)?;
    Store::prepare_account(&mut db)?;
    let before = crate::storage_usage::read_all_storage_usage(&db)?;

    let (_, steps, media_files_removed) = run_retention_passes(|after| {
        let (step, evicted) = retention_step_on_db(
            &mut db,
            account_id,
            now,
            after,
            TRIM_STEP_ROWS,
            TRIM_RUNTIME_SCAN,
        )?;
        Ok((step, evicted.len()))
    })?;

    let after_retention = crate::storage_usage::read_all_storage_usage(&db)?;
    let tables = diff_counts(&before.tables, &after_retention.tables);
    let runtime_families = diff_counts(&before.runtime_families, &after_retention.runtime_families);
    let total_rows_removed: i64 = tables.iter().map(|t| t.rows_removed).sum();
    let total_bytes_removed: i64 = tables.iter().map(|t| t.bytes_removed).sum();
    let has_reclaimable_work = total_rows_removed > 0
        || total_bytes_removed > 0
        || free_bytes_before > 0
        || after_retention.free_bytes > 0;

    let (file_bytes_after, free_bytes_after) = if !has_reclaimable_work {
        // On an already-clean store, `mark_day` may append today's marker row;
        // do not report a synthetic 1-page growth as the post-trim expectation.
        (file_bytes_before, free_bytes_before)
    } else if file_bytes_before <= PREVIEW_EXACT_VACUUM_MAX_BYTES {
        db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL;VACUUM;")?;
        crate::media::checkpoint(&db)?;
        page_sizes(&db)?
    } else {
        // Estimate post-VACUUM size as allocated pages minus freelist pages
        // after all retention deletes, avoiding a second large copy in $TMPDIR.
        let used_after = after_retention
            .file_bytes
            .saturating_sub(after_retention.free_bytes)
            .max(0);
        (used_after.min(file_bytes_before), 0)
    };
    let reclaimed_bytes = file_bytes_before.saturating_sub(file_bytes_after).max(0);

    Ok(Some(AccountTrimReport {
        account_id: account_id.to_owned(),
        file_bytes_before,
        free_bytes_before,
        file_bytes_after,
        free_bytes_after,
        reclaimed_bytes,
        tables,
        runtime_families,
        total_rows_removed,
        steps,
        vacuumed: false,
        vacuum_skipped_reason: None,
        media_files_removed,
    }))
}

impl Store {
    /// Run one retention step with caller-chosen row and runtime-scan budgets.
    pub(super) fn retention_step_with_budget(
        &self,
        account: &str,
        now: i64,
        runtime_after: i64,
        step_rows: i64,
        runtime_scan: i64,
    ) -> Result<(RetentionStep, usize)> {
        if self.is_read_snapshot() {
            return Ok((RetentionStep::default(), 0));
        }
        let files_dir = self.media_directory(account)?;
        let (step, evicted_files) = self.control(account, |db| {
            retention_step_on_db(db, account, now, runtime_after, step_rows, runtime_scan)
        })?;
        let removed_files = evicted_files.len();
        for file in evicted_files {
            media_files::remove(&files_dir, &file);
        }
        Ok((step, removed_files))
    }

    /// Full storage usage including every `runtime` key family (untruncated).
    pub fn all_storage_usage(&self, account: &str) -> Result<StorageUsage> {
        self.control(account, |db| {
            crate::storage_usage::read_all_storage_usage(db)
        })
    }

    /// Expire every aged sticker preparation asset for `account` at `now`
    /// without an hourly batch limit, returning how many assets were expired.
    pub fn expire_all_sticker_preparation_assets(&self, account: &str, now: i64) -> Result<usize> {
        if self.is_read_snapshot() {
            return Ok(0);
        }
        let mut total = 0usize;
        for _ in 0..MAX_STICKER_EXPIRE_BATCHES {
            let expired =
                self.expire_sticker_preparation_assets(account, now, STICKER_EXPIRE_BATCH)?;
            total += expired;
            if expired < STICKER_EXPIRE_BATCH as usize {
                break;
            }
        }
        Ok(total)
    }

    /// Apply every store retention rule for `account` at `now` with no hourly
    /// step cap until no eligible rows remain. Returns `(totals, steps, media_files_removed)`.
    pub fn trim_account_retention(
        &self,
        account: &str,
        now: i64,
    ) -> Result<(RetentionStep, usize, usize)> {
        if self.is_read_snapshot() {
            return Ok((RetentionStep::default(), 0, 0));
        }
        run_retention_passes(|after| {
            self.retention_step_with_budget(account, now, after, TRIM_STEP_ROWS, TRIM_RUNTIME_SCAN)
        })
    }

    /// Rewrite `control.sqlite` with `PRAGMA auto_vacuum=INCREMENTAL; VACUUM;`
    /// and truncate its WAL so every freed page is returned to the filesystem.
    /// Requires `2 * file_bytes` of free disk space; otherwise leaves the file
    /// intact and returns `control_compaction_needs_space`.
    pub fn vacuum_control(&self, account: &str) -> Result<bool> {
        if self.is_read_snapshot() {
            return Ok(false);
        }
        let directory = self.account_dir(account)?.join("agent");
        self.control(account, |db| {
            let pages: i64 = db.pragma_query_value(None, "page_count", |r| r.get(0))?;
            let size: i64 = db.pragma_query_value(None, "page_size", |r| r.get(0))?;
            let needed =
                u64::try_from(pages.saturating_mul(size).saturating_mul(2)).unwrap_or(u64::MAX);
            if fs2::available_space(&directory)? < needed {
                anyhow::bail!(codes::CONTROL_COMPACTION_NEEDS_SPACE);
            }
            db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL;VACUUM;")?;
            crate::media::checkpoint(db)?;
            Ok(true)
        })
    }

    /// Run [`Self::vacuum_control`], turning `control_compaction_needs_space`
    /// into `(false, Some(reason))` so callers still return a full trim report.
    pub fn vacuum_control_or_note(&self, account: &str) -> Result<(bool, Option<String>)> {
        match self.vacuum_control(account) {
            Ok(done) => Ok((done, None)),
            Err(err) if codes::CONTROL_COMPACTION_NEEDS_SPACE.is_in(&err) => {
                Ok((false, Some(VACUUM_NEEDS_SPACE_MESSAGE.into())))
            }
            Err(err) => Err(err),
        }
    }

    /// Run full store-level retention (unbounded), sticker preparation expiry,
    /// orphan media-file sweep, and `VACUUM` for one stopped account, returning
    /// before/after counts and sizes.
    pub fn trim_account_store(&self, account: &str, now: i64) -> Result<AccountTrimReport> {
        let before = self.all_storage_usage(account)?;
        let swept = self.sweep_media_files(account)?;
        let expired_stickers = self.expire_all_sticker_preparation_assets(account, now)?;
        let (_, steps, evicted) = self.trim_account_retention(account, now)?;
        let (vacuumed, vacuum_skipped_reason) = self.vacuum_control_or_note(account)?;
        let after = self.all_storage_usage(account)?;
        Ok(AccountTrimReport::from_diff(
            account,
            &before,
            &after,
            steps,
            vacuumed,
            vacuum_skipped_reason,
            evicted + swept + expired_stickers,
        ))
    }
}
