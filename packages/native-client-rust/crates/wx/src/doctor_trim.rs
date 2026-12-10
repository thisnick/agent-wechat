//! Read-only store trim preview (`wx daemon doctor`) and offline store trim
//! execution (`wx daemon doctor --fix`).
//!
//! Plain `wx daemon doctor` stays strictly read-only: it never takes `owner.lock`
//! and delegates stopped previews to [`wechat_store::preview_account_trim_readonly`]
//! (which operates on a private copy in `$TMPDIR`).
//!
//! `wx daemon doctor --fix` requires the daemon to be stopped, acquires
//! `owner.lock` through [`wechat_store::Store::open_existing`], applies the
//! daemon's own retention code with no hourly step budget, and runs `VACUUM`.
//! It never deletes `.sqlite-recovery-*` backups, official profile files, or
//! damaged databases.
use super::*;
use std::sync::Arc;
use wechat_store::{AccountTrimReport, Store};

const WARN_TRIM_RECLAIM_BYTES: i64 = 16 * 1024 * 1024;
const WARN_TRIM_REMOVED_ROWS: i64 = 1_000;
const HUMAN_RUNTIME_FAMILY_LIMIT: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TrimMode {
    Preview,
    Applied,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountTrimEntry {
    pub(crate) mode: TrimMode,
    #[serde(flatten)]
    pub(crate) report: AccountTrimReport,
}

/// Run either read-only store trim preview (plain `wx daemon doctor`) or
/// offline store trimming (`wx daemon doctor --fix`) for one data folder.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_folder_trim(
    data_dir: &Path,
    data_dir_exists: bool,
    storage_key_file: Option<&Path>,
    daemon_running: bool,
    daemon_pid: Option<u32>,
    daemon_owner: Option<DaemonOwner>,
    fix: bool,
    registry_ok: bool,
    account_ids: &BTreeSet<String>,
    registered_ids: &BTreeSet<String>,
    healthy_account_ids: &BTreeSet<String>,
    checks: &mut Vec<Check>,
    store_trims: &mut Vec<AccountTrimEntry>,
) {
    let now = chrono::Utc::now().timestamp();
    if fix {
        if daemon_running {
            refuse_fix_while_running(daemon_pid, daemon_owner, checks);
        } else if data_dir_exists {
            apply_stopped_store_trims(
                data_dir,
                storage_key_file,
                registry_ok,
                account_ids,
                registered_ids,
                healthy_account_ids,
                now,
                checks,
                store_trims,
            );
        }
    } else if data_dir_exists && !daemon_running {
        for account_id in healthy_account_ids {
            let control_path = data_dir
                .join("accounts")
                .join(account_id)
                .join("agent/control.sqlite");
            preview_stopped_account(&control_path, account_id, now, checks, store_trims);
        }
    }
}

/// Preview what `--fix` would trim on one stopped, healthy account without
/// writing to the data folder or acquiring `owner.lock`.
fn preview_stopped_account(
    control_path: &Path,
    account_id: &str,
    now: i64,
    checks: &mut Vec<Check>,
    store_trims: &mut Vec<AccountTrimEntry>,
) {
    match wechat_store::preview_account_trim_readonly(control_path, account_id, now) {
        Ok(Some(report)) => {
            let file_before = format_bytes(report.file_bytes_before.max(0) as u64);
            let free_before = format_bytes(report.free_bytes_before.max(0) as u64);
            let reclaim = format_bytes(report.reclaimed_bytes.max(0) as u64);
            if report.reclaimed_bytes >= WARN_TRIM_RECLAIM_BYTES
                || report.total_rows_removed >= WARN_TRIM_REMOVED_ROWS
            {
                checks.push(Check::warn(
                    format!("account.{account_id}.trim"),
                    format!(
                        "Account {account_id} control.sqlite is {file_before} ({free_before} free); --fix would trim {} row(s) and reclaim about {reclaim}",
                        report.total_rows_removed
                    ),
                    Some(
                        "Run `wx daemon doctor --fix` while the daemon is stopped to apply retention and VACUUM."
                            .into(),
                    ),
                ));
            } else if report.total_rows_removed > 0 || report.reclaimed_bytes > 0 {
                checks.push(Check::ok(
                    format!("account.{account_id}.trim"),
                    format!(
                        "Account {account_id} control.sqlite is {file_before} ({free_before} free); --fix would trim {} row(s) and reclaim about {reclaim}",
                        report.total_rows_removed
                    ),
                ));
            } else {
                checks.push(Check::ok(
                    format!("account.{account_id}.trim"),
                    format!(
                        "Account {account_id} control.sqlite is {file_before} ({free_before} free); nothing to trim"
                    ),
                ));
            }
            store_trims.push(AccountTrimEntry {
                mode: TrimMode::Preview,
                report,
            });
        }
        Ok(None) => {}
        Err(err) => {
            checks.push(Check::warn(
                format!("account.{account_id}.trim"),
                format!("Could not preview store trim for account {account_id}: {err}"),
                Some(
                    "Ensure temporary disk space is available, or run `wx daemon doctor --fix` while stopped."
                        .into(),
                ),
            ));
        }
    }
}

/// Refuse `wx daemon doctor --fix` store trimming when the daemon is running.
pub(super) fn refuse_fix_while_running(
    daemon_pid: Option<u32>,
    daemon_owner: Option<DaemonOwner>,
    checks: &mut Vec<Check>,
) {
    let owner = daemon_owner.map_or("daemon", DaemonOwner::as_str);
    let pid_note = daemon_pid.map_or(String::new(), |p| format!(" (PID {p})"));
    checks.push(Check::fail(
        "store.trim",
        format!("Cannot trim account stores while {owner} is running{pid_note}"),
        Some(
            "Stop the daemon first (for example `wx daemon stop`), then run `wx daemon doctor --fix`."
                .into(),
        ),
    ));
}

/// Apply unbounded retention and `VACUUM` to every healthy registered account
/// store while the daemon is stopped, holding `owner.lock` via `Store::open_existing`.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_stopped_store_trims(
    data_dir: &Path,
    storage_key_file: Option<&Path>,
    registry_ok: bool,
    account_ids: &BTreeSet<String>,
    registered_ids: &BTreeSet<String>,
    healthy_account_ids: &BTreeSet<String>,
    now: i64,
    checks: &mut Vec<Check>,
    store_trims: &mut Vec<AccountTrimEntry>,
) {
    if account_ids.is_empty() {
        return;
    }
    if !registry_ok {
        checks.push(Check::warn(
            "store.trim",
            "Skipped store trim because registry.sqlite needs attention; existing files and .sqlite-recovery-* backups preserved",
            Some(
                "Resolve the registry.sqlite issue above before running `wx daemon doctor --fix`."
                    .into(),
            ),
        ));
        return;
    }

    let mut to_trim = Vec::new();
    for account_id in account_ids {
        if !healthy_account_ids.contains(account_id) {
            checks.push(Check::warn(
                format!("account.{account_id}.trim"),
                format!(
                    "Skipped trimming account {account_id}: control.sqlite needs attention; existing files and .sqlite-recovery-* backups preserved"
                ),
                None,
            ));
            continue;
        }
        if !registered_ids.contains(account_id) {
            checks.push(Check::warn(
                format!("account.{account_id}.trim"),
                format!("Skipped trimming unregistered account folder {account_id}"),
                None,
            ));
            continue;
        }
        to_trim.push(account_id.clone());
    }
    if to_trim.is_empty() {
        return;
    }

    let store = match Store::open_existing(data_dir) {
        Ok(store) => Arc::new(store),
        Err(err) => {
            checks.push(Check::fail(
                "store.trim",
                format!(
                    "Cannot trim account stores because owner.lock or the data folder could not be opened: {err}"
                ),
                Some(
                    "Stop any daemon or `wx store` process using this data folder, then run `wx daemon doctor --fix`."
                        .into(),
                ),
            ));
            return;
        }
    };

    // Use `Core::trim_account_store` (which also runs sealed-plan compaction,
    // upload release, and verified recreatable-plan pruning) when the folder's
    // existing vault keys are present, without creating new key files.
    let default_storage_key = data_dir.join("storage-key");
    let key_path = storage_key_file.unwrap_or(&default_storage_key);
    let cursor_key_path = data_dir.join("cursor-key");
    let core = if key_path.is_file() && cursor_key_path.is_file() {
        wechat_core::Core::new(store.clone(), storage_key_file).ok()
    } else {
        None
    };

    for account_id in &to_trim {
        let trimmed = if let Some(core) = &core {
            core.trim_account_store(account_id, now)
        } else {
            store.trim_account_store(account_id, now)
        };
        match trimmed {
            Ok(report) => {
                let before = format_bytes(report.file_bytes_before.max(0) as u64);
                let free_before = format_bytes(report.free_bytes_before.max(0) as u64);
                let after = format_bytes(report.file_bytes_after.max(0) as u64);
                let free_after = format_bytes(report.free_bytes_after.max(0) as u64);
                let reclaimed = format_bytes(report.reclaimed_bytes.max(0) as u64);
                if let Some(reason) = &report.vacuum_skipped_reason {
                    checks.push(Check::warn(
                        format!("account.{account_id}.trim"),
                        format!(
                            "Trimmed account {account_id} control.sqlite ({} row(s) removed; {before} -> {after}), but VACUUM was skipped: {reason}",
                            report.total_rows_removed
                        ),
                        Some(
                            "Free disk space and run `wx daemon doctor --fix` again to run VACUUM."
                                .into(),
                        ),
                    ));
                } else {
                    checks.push(Check::ok(
                        format!("account.{account_id}.trim"),
                        format!(
                            "Trimmed account {account_id} control.sqlite: {before} ({free_before} free) -> {after} ({free_after} free), reclaimed {reclaimed}, removed {} row(s), VACUUM complete",
                            report.total_rows_removed
                        ),
                    ));
                }
                store_trims.push(AccountTrimEntry {
                    mode: TrimMode::Applied,
                    report,
                });
            }
            Err(err) => {
                checks.push(Check::fail(
                    format!("account.{account_id}.trim"),
                    format!("Failed to trim account {account_id} control.sqlite: {err}"),
                    None,
                ));
            }
        }
    }

    drop(core);
    let _ = store.close();
}

/// Render per-account store trim previews or applied results in human output.
pub(super) fn render_store_trims(out: &mut String, trims: &[AccountTrimEntry]) {
    use std::fmt::Write;
    for entry in trims {
        let r = &entry.report;
        let before = format_bytes(r.file_bytes_before.max(0) as u64);
        let free_before = format_bytes(r.free_bytes_before.max(0) as u64);
        let after = format_bytes(r.file_bytes_after.max(0) as u64);
        let free_after = format_bytes(r.free_bytes_after.max(0) as u64);
        let reclaimed = format_bytes(r.reclaimed_bytes.max(0) as u64);
        let _ = writeln!(out);
        match entry.mode {
            TrimMode::Preview => {
                let _ = writeln!(
                    out,
                    "Store trim preview for account {} (read-only; run `wx daemon doctor --fix` while stopped to apply):",
                    r.account_id
                );
                let _ = writeln!(
                    out,
                    "  Current size: {before} ({free_before} free)  Expected after --fix: {after}  Expected reclaim: {reclaimed} ({} row(s))",
                    r.total_rows_removed
                );
                if r.media_files_removed > 0 {
                    let _ = writeln!(
                        out,
                        "  Cached media files eligible for removal: {}",
                        r.media_files_removed
                    );
                }
            }
            TrimMode::Applied => {
                let vacuum_label = if r.vacuumed { "complete" } else { "skipped" };
                let _ = writeln!(out, "Store trim applied for account {}:", r.account_id);
                let _ = writeln!(
                    out,
                    "  Size: {before} ({free_before} free) -> {after} ({free_after} free)  Reclaimed: {reclaimed} ({} row(s), VACUUM: {vacuum_label})",
                    r.total_rows_removed
                );
                if r.media_files_removed > 0 {
                    let _ = writeln!(
                        out,
                        "  Cached media files removed: {}",
                        r.media_files_removed
                    );
                }
            }
        }

        let trimmed_tables: Vec<_> = r.tables.iter().filter(|t| t.rows_removed > 0).collect();
        if !trimmed_tables.is_empty() {
            let _ = writeln!(out);
            render_table(
                out,
                ["Table", "Before", "After", "Removed", "Bytes"],
                trimmed_tables.iter().map(|t| {
                    [
                        t.name.clone(),
                        t.rows_before.to_string(),
                        t.rows_after.to_string(),
                        t.rows_removed.to_string(),
                        format_bytes(t.bytes_removed.max(0) as u64),
                    ]
                }),
            );
        }

        let trimmed_families: Vec<_> = r
            .runtime_families
            .iter()
            .filter(|f| f.rows_removed > 0)
            .collect();
        if !trimmed_families.is_empty() {
            let _ = writeln!(out);
            let shown = trimmed_families.iter().take(HUMAN_RUNTIME_FAMILY_LIMIT);
            render_table(
                out,
                ["Runtime family", "Before", "After", "Removed", "Bytes"],
                shown.map(|f| {
                    [
                        f.name.clone(),
                        f.rows_before.to_string(),
                        f.rows_after.to_string(),
                        f.rows_removed.to_string(),
                        format_bytes(f.bytes_removed.max(0) as u64),
                    ]
                }),
            );
            if trimmed_families.len() > HUMAN_RUNTIME_FAMILY_LIMIT {
                let _ = writeln!(
                    out,
                    "  (+{} more runtime families; pass --json for the full breakdown)",
                    trimmed_families.len() - HUMAN_RUNTIME_FAMILY_LIMIT
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "doctor_trim_tests.rs"]
mod tests;
