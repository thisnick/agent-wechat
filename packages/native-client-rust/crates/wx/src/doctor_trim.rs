//! Read-only store trim preview (`wx daemon doctor`) and offline store trim
//! execution (`wx daemon doctor --fix`).
//!
//! Plain `wx daemon doctor` stays strictly read-only: it never takes `owner.lock`
//! and delegates stopped previews to [`wechat_core::preview_account_trim_offline`]
//! (which runs the exact same sidecar-only pipeline on a private copy in `$TMPDIR`).
//!
//! `wx daemon doctor --fix` requires the daemon to be stopped, acquires
//! `owner.lock` through [`wechat_store::Store::open_existing`], applies the
//! daemon's own retention and sidecar compaction code with no hourly step budget,
//! and runs `VACUUM`. It never deletes `.sqlite-recovery-*` backups, official
//! profile files, or damaged databases.
use super::*;
use wechat_store::{AccountTrimReport, Store};

const WARN_TRIM_RECLAIM_BYTES: i64 = 16 * 1024 * 1024;
const WARN_TRIM_REMOVED_ROWS: i64 = 1_000;
const HUMAN_RUNTIME_FAMILY_LIMIT: usize = 20;
const MEDIA_DIRECTORY_REPLACE_ACTION: &str = concat!(
    "copy any existing .bin files from agent/media into a new normal folder owned by ",
    "your user before replacing it"
);
const MEDIA_DIRECTORY_REPLACE_HINT: &str = concat!(
    "Copy any existing .bin files from agent/media into a new normal folder owned by ",
    "your user before replacing it, then run `wx daemon doctor --fix` while stopped."
);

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

/// Preserve the server config file path when discovery's best-effort config
/// resolution fails or is skipped, so [`resolve_other_folder_config`] detects
/// malformed or missing explicit config files and refuses to trim.
pub(crate) fn fallback_config_if_present(
    resolved: Option<&ServerConfig>,
    explicit: Option<PathBuf>,
    env: &config::Environment,
) -> Option<PathBuf> {
    if let Some(cfg) = resolved.filter(|c| c.config_present) {
        return Some(cfg.config_file.clone());
    }
    explicit.or_else(|| config::default_config_file(env).filter(|p| p.exists()))
}

/// Resolve the default folder's server config, preferring a matching systemd
/// unit's explicit config so `doctor --all --fix` honors its settings or refuses
/// trimming when that config is malformed or missing.
pub(crate) fn default_folder_config(
    unit_cfg: Option<PathBuf>,
    base_env: &config::Environment,
    cwd: &Path,
) -> (Option<ServerConfig>, Option<PathBuf>) {
    let resolved = config::resolve(
        &config::Overrides {
            server_config: unit_cfg.clone(),
            ..Default::default()
        },
        base_env,
        cwd,
    )
    .ok();
    let cfg_path = fallback_config_if_present(resolved.as_ref(), unit_cfg, base_env);
    (resolved, cfg_path)
}

/// Resolve another discovered folder's own server config so `doctor --all [--fix]`
/// respects its `allowUnsafeProtocol` and `storageKeyFile` settings, and refuses
/// offline trimming if its config file exists (or is named by a service) but fails
/// to parse.
pub(super) fn resolve_other_folder_config(
    item: &DiscoveredDaemon,
    item_dir: &Path,
    env: &config::Environment,
    cwd: &Path,
) -> (ServerConfig, Option<String>) {
    let fallback = |present: bool| {
        ServerConfig::fallback(
            item.server_config
                .clone()
                .unwrap_or_else(|| item_dir.join("server.toml")),
            present,
            item_dir.to_path_buf(),
            item.token_file
                .clone()
                .unwrap_or_else(|| item_dir.join("api-token")),
            false,
            item.listen
                .unwrap_or_else(|| "127.0.0.1:6174".parse().unwrap()),
        )
    };
    let Some(cfg_path) = item.server_config.as_ref() else {
        return (fallback(false), None);
    };
    let other_overrides = config::Overrides {
        server_config: Some(cfg_path.clone()),
        data_dir: Some(item_dir.to_path_buf()),
        token_file: item.token_file.clone(),
        listen: item.listen,
        ..Default::default()
    };
    match config::resolve_with_source(&other_overrides, env, cwd) {
        Ok((cfg, _)) => (cfg, None),
        Err(err) => (fallback(cfg_path.exists()), Some(err.to_string())),
    }
}

/// Run either read-only store trim preview (plain `wx daemon doctor`) or
/// offline store trimming (`wx daemon doctor --fix`) for one data folder.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_folder_trim(
    raw_data_dir: &Path,
    data_dir_exists: bool,
    config_ok: bool,
    data_dir_ok: bool,
    server_config: &config::ServerConfig,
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
    let storage_key_file = server_config.storage_key_file.as_deref();
    let allow_unsafe_protocol = server_config.allow_unsafe_protocol;
    let now = chrono::Utc::now().timestamp();
    if fix {
        if daemon_running {
            refuse_fix_while_running(daemon_pid, daemon_owner, checks);
        } else if !config_ok || (data_dir_exists && !data_dir_ok) {
            checks.push(Check::fail(
                "store.trim",
                "Refused to apply offline fixes because server_config or data_dir failed validation; existing files preserved",
                Some(
                    "Fix the server_config or data_dir error above before running `wx daemon doctor --fix`."
                        .into(),
                ),
            ));
        } else if data_dir_exists {
            apply_stopped_store_trims(
                raw_data_dir,
                storage_key_file,
                allow_unsafe_protocol,
                registry_ok,
                account_ids,
                registered_ids,
                healthy_account_ids,
                now,
                checks,
                store_trims,
            );
        }
    } else if data_dir_exists && data_dir_ok && registry_ok && !daemon_running {
        let default_key = raw_data_dir.join("storage-key");
        let key_path = storage_key_file.unwrap_or(&default_key);
        for account_id in healthy_account_ids {
            if !registered_ids.contains(account_id) {
                continue;
            }
            let agent_dir = raw_data_dir.join("accounts").join(account_id).join("agent");
            let control_path = agent_dir.join("control.sqlite");
            let media_dir = agent_dir.join("media");
            preview_stopped_account(
                &control_path,
                &media_dir,
                key_path,
                account_id,
                now,
                allow_unsafe_protocol,
                checks,
                store_trims,
            );
        }
    }
}

/// Preview what `--fix` would trim on one stopped, healthy registered account
/// without writing to the data folder or acquiring `owner.lock`.
#[allow(clippy::too_many_arguments)]
fn preview_stopped_account(
    control_path: &Path,
    media_dir: &Path,
    storage_key: &Path,
    account_id: &str,
    now: i64,
    allow_unsafe_protocol: bool,
    checks: &mut Vec<Check>,
    store_trims: &mut Vec<AccountTrimEntry>,
) {
    match wechat_core::preview_account_trim_offline(
        control_path,
        media_dir,
        storage_key,
        account_id,
        now,
        allow_unsafe_protocol,
    ) {
        Ok(Some(report)) => {
            let file_before = format_bytes(report.file_bytes_before.max(0) as u64);
            let free_before = format_bytes(report.free_bytes_before.max(0) as u64);
            let reclaim = format_bytes(report.reclaimed_bytes.max(0) as u64);
            if report.vault_warning.is_some() || report.media_warning.is_some() {
                let mut warnings = Vec::new();
                if let Some(warning) = &report.vault_warning {
                    warnings.push(warning.as_str());
                }
                if let Some(warning) = &report.media_warning {
                    warnings.push(warning.as_str());
                }
                let next = match (&report.vault_warning, &report.media_warning) {
                    (Some(_), Some(_)) => concat!(
                        "Check storage-key permissions/integrity, copy any existing .bin files ",
                        "from agent/media into a new normal folder owned by your user before ",
                        "replacing it, then run `wx daemon doctor --fix` while stopped."
                    ),
                    (Some(_), None) => {
                        "Check storage-key permissions and integrity, then run `wx daemon doctor --fix` while stopped."
                    }
                    (None, Some(_)) => MEDIA_DIRECTORY_REPLACE_HINT,
                    (None, None) => unreachable!(),
                };
                checks.push(Check::warn(
                    format!("account.{account_id}.trim"),
                    format!(
                        "Account {account_id} control.sqlite is {file_before} ({free_before} free); partial trim preview ({} row(s), about {reclaim}): {}",
                        report.total_rows_removed,
                        warnings.join("; ")
                    ),
                    Some(next.into()),
                ));
            } else if report.reclaimed_bytes >= WARN_TRIM_RECLAIM_BYTES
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
            } else if report.total_rows_removed > 0
                || report.reclaimed_bytes > 0
                || report.media_files_removed > 0
            {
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
            if wechat_error::codes::MEDIA_STORAGE_UNSAFE.is_in(&err) {
                checks.push(Check::warn(
                    format!("account.{account_id}.trim"),
                    format!(
                        "Account {account_id} agent/media is unsafe (symlink, non-directory, or owned by another user)"
                    ),
                    Some(MEDIA_DIRECTORY_REPLACE_HINT.into()),
                ));
            } else {
                checks.push(Check::warn(
                    format!("account.{account_id}.trim"),
                    format!("Could not preview store trim for account {account_id}: {err}"),
                    Some(
                        "Set TMPDIR to a drive with enough free space to preview, or run `wx daemon doctor --fix` while stopped."
                            .into(),
                    ),
                ));
            }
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
    allow_unsafe_protocol: bool,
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
        Ok(store) => {
            store.set_allow_unsafe_protocol(allow_unsafe_protocol);
            store
        }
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

    for account_id in &to_trim {
        let trimmed =
            wechat_core::trim_account_store_offline(&store, account_id, storage_key_file, now);
        match trimmed {
            Ok(report) => {
                let before = format_bytes(report.file_bytes_before.max(0) as u64);
                let free_before = format_bytes(report.free_bytes_before.max(0) as u64);
                let after = format_bytes(report.file_bytes_after.max(0) as u64);
                let free_after = format_bytes(report.free_bytes_after.max(0) as u64);
                let reclaimed = format_bytes(report.reclaimed_bytes.max(0) as u64);
                if report.vacuum_skipped_reason.is_some()
                    || report.vault_warning.is_some()
                    || report.media_warning.is_some()
                {
                    let mut notes = Vec::new();
                    let mut actions = Vec::new();
                    if let Some(reason) = &report.vacuum_skipped_reason {
                        notes.push(format!("VACUUM was skipped: {reason}"));
                        actions.push("free disk space");
                    }
                    if let Some(warning) = &report.vault_warning {
                        notes.push(warning.clone());
                        actions.push("check storage-key permissions and integrity");
                    }
                    if let Some(warning) = &report.media_warning {
                        notes.push(warning.clone());
                        actions.push(MEDIA_DIRECTORY_REPLACE_ACTION);
                    }
                    let next = format!(
                        "{}, then run `wx daemon doctor --fix` again.",
                        capitalize_first(&actions.join(", "))
                    );
                    checks.push(Check::warn(
                        format!("account.{account_id}.trim"),
                        format!(
                            "Trimmed account {account_id} control.sqlite ({} row(s) removed; {before} -> {after}), with warnings: {}",
                            report.total_rows_removed,
                            notes.join("; ")
                        ),
                        Some(next),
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
                if wechat_error::codes::MEDIA_STORAGE_UNSAFE.is_in(&err) {
                    checks.push(Check::fail(
                        format!("account.{account_id}.trim"),
                        format!(
                            "Account {account_id} agent/media is unsafe (symlink, non-directory, or owned by another user)"
                        ),
                        Some(MEDIA_DIRECTORY_REPLACE_HINT.into()),
                    ));
                } else {
                    checks.push(Check::fail(
                        format!("account.{account_id}.trim"),
                        format!("Failed to trim account {account_id} control.sqlite: {err}"),
                        None,
                    ));
                }
            }
        }
    }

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
                if let Some(warning) = &r.vault_warning {
                    let _ = writeln!(out, "  Warning: {warning}");
                }
                if let Some(warning) = &r.media_warning {
                    let _ = writeln!(out, "  Warning: {warning}");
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
                if let Some(warning) = &r.vault_warning {
                    let _ = writeln!(out, "  Warning: {warning}");
                }
                if let Some(warning) = &r.media_warning {
                    let _ = writeln!(out, "  Warning: {warning}");
                }
            }
        }

        let trimmed_tables: Vec<_> = r
            .tables
            .iter()
            .filter(|t| t.rows_removed > 0 || t.bytes_removed > 0)
            .collect();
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
            .filter(|f| f.rows_removed > 0 || f.bytes_removed > 0)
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

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
#[path = "doctor_trim_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "doctor_unsafe_tests.rs"]
mod unsafe_tests;
