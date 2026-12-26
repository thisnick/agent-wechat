//! Sidecar-only offline store trim (`wx daemon doctor --fix`) and read-only
//! store trim preview (`wx daemon doctor`).
//!
//! Both entry points execute the exact same retention, sticker-preparation
//! expiry, upload-release, sticker-plan compaction, blocked-batch slimming,
//! and recreatable-plan pruning steps ([`trim_account_steps`]). Neither ever
//! constructs [`Core`], opens `cursor-key`, acquires profile leases, runs
//! startup recovery on sibling accounts, or touches official WeChat profiles.
use super::*;
use std::path::Path;
use wechat_store::{AccountTrimReport, PreviewAccountStore, Store, TrimOutcome};

const UNSAFE_MEDIA_DIRECTORY_WARNING: &str = concat!(
    "skipped agent/media cleanup because agent/media is a symlink, not a directory, ",
    "or owned by another user; copy any existing .bin files from it into a new normal ",
    "folder owned by this user before replacing it"
);

/// Open an existing `storage-key` file strictly read-only (`create = false`).
///
/// Missing `storage-key` (`NotFound`) is silent (vault-less store). Any other
/// inspection or open error (wrong mode, wrong owner, symlink, truncated file)
/// returns a human-readable warning so callers never silently report a partial
/// trim as complete.
fn open_offline_vault(key_path: &Path) -> (Option<wechat_store::vault::Vault>, Option<String>) {
    match std::fs::symlink_metadata(key_path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (None, None),
        Err(err) => (
            None,
            Some(format!(
                "skipped sealed-plan and upload cleanup because storage-key could not be read: {err}"
            )),
        ),
        Ok(_) => match wechat_store::vault::Vault::open(key_path, false) {
            Ok(vault) => (Some(vault), None),
            Err(err) => (
                None,
                Some(format!(
                    "skipped sealed-plan and upload cleanup because storage-key could not be opened: {err}"
                )),
            ),
        },
    }
}

/// Shared sidecar-only trim pipeline executed identically by
/// [`trim_account_store_offline`] (on the real store) and
/// [`preview_account_trim_offline`] (on a private temporary copy).
///
/// Returns `(steps, media_directory_unsafe)`. When `agent/media` is unsafe,
/// disk sweeping is skipped while database retention continues safely.
fn trim_account_steps(
    store: &Store,
    vault: Option<&wechat_store::vault::Vault>,
    account: &str,
    now: i64,
    apply_disk_sweep: bool,
) -> Result<(usize, bool)> {
    let mut media_unsafe = false;
    if apply_disk_sweep {
        match store.sweep_media_files(account) {
            Ok(_) => {}
            Err(err) if codes::MEDIA_STORAGE_UNSAFE.is_in(&err) => media_unsafe = true,
            Err(err) => return Err(err),
        }
    }
    let _ = store.expire_all_sticker_preparation_assets(account, now)?;
    if let Some(vault) = vault {
        let _ = storage::release_finished_uploads_with(store, vault, account)?;
        let mut after = String::new();
        for _ in 0..plan_compaction::PLAN_STEPS {
            let step = plan_compaction::compact_sticker_plans_with(
                store,
                vault,
                account,
                now,
                &after,
                plan_compaction::PLAN_STEP,
            )?;
            let Some(next) = step.next else { break };
            after = next;
        }
        after.clear();
        for _ in 0..plan_compaction::PLAN_STEPS {
            let step = plan_compaction::slim_blocked_batches_with(
                store,
                vault,
                account,
                &after,
                plan_compaction::PLAN_STEP,
            )?;
            let Some(next) = step.next else { break };
            after = next;
        }
    }

    let mut total_steps = 0usize;
    for _ in 0..16 {
        let (_, steps, _) = store.trim_account_retention(account, now)?;
        total_steps += steps;
        let plan_pruned = if let Some(vault) = vault {
            plan_compaction::run_recreatable_plan_pruning_with(store, vault, account, now)?
        } else {
            0
        };
        if plan_pruned == 0 {
            break;
        }
    }

    if apply_disk_sweep && !media_unsafe {
        match store.sweep_media_files(account) {
            Ok(_) => {}
            Err(err) if codes::MEDIA_STORAGE_UNSAFE.is_in(&err) => media_unsafe = true,
            Err(err) => return Err(err),
        }
    }
    Ok((total_steps, media_unsafe))
}

/// Offline sidecar-only store trim entry point for `wx daemon doctor --fix`.
///
/// Opens only `storage-key` (never creating key files, never opening
/// `cursor-key`, never acquiring profile leases, never running startup crash
/// recovery across other registered accounts, and never opening or writing
/// official WeChat profiles). Runs the exact same sidecar retention,
/// sticker-preparation expiry, upload release, sticker-plan compaction,
/// blocked-batch slimming, recreatable-plan pruning, and `VACUUM` code as the
/// daemon on `account` alone.
pub fn trim_account_store_offline(
    store: &Store,
    account: &str,
    storage_key: Option<&Path>,
    now: i64,
) -> Result<AccountTrimReport> {
    let default = store.root.join("storage-key");
    let key_path = storage_key.unwrap_or(&default);
    let (vault, vault_warning) = open_offline_vault(key_path);
    let before = store.all_storage_usage(account)?;
    let mut media_unsafe = false;
    let media_before = match store.count_media_files(account) {
        Ok(count) => count,
        Err(err) if codes::MEDIA_STORAGE_UNSAFE.is_in(&err) => {
            media_unsafe = true;
            0
        }
        Err(err) => return Err(err),
    };
    let (steps, sweep_unsafe) =
        trim_account_steps(store, vault.as_ref(), account, now, !media_unsafe)?;
    media_unsafe |= sweep_unsafe;
    let media_files_removed = if media_unsafe {
        0
    } else {
        match store.count_media_files(account) {
            Ok(media_after) => media_before.saturating_sub(media_after),
            Err(err) if codes::MEDIA_STORAGE_UNSAFE.is_in(&err) => {
                media_unsafe = true;
                0
            }
            Err(err) => return Err(err),
        }
    };
    let (vacuumed, vacuum_skipped_reason) = store.vacuum_control_or_note(account)?;
    let after = store.all_storage_usage(account)?;
    Ok(AccountTrimReport::from_diff(
        account,
        &before,
        &after,
        TrimOutcome {
            steps,
            vacuumed,
            vacuum_skipped_reason,
            media_files_removed,
            vault_warning,
            media_warning: media_unsafe.then(|| UNSAFE_MEDIA_DIRECTORY_WARNING.into()),
        },
    ))
}

/// Strictly read-only store trim preview entry point for plain `wx daemon doctor`.
///
/// Copies one stopped account's sidecar database family into a private temp
/// store in `$TMPDIR`, opens `storage-key` read-only if present, and runs the
/// exact same [`trim_account_steps`] pipeline on that copy so preview counts
/// match [`trim_account_store_offline`] without touching the real data folder
/// or acquiring its `owner.lock`. Returns `Ok(None)` when the database has not
/// been populated with account tables yet.
pub fn preview_account_trim_offline(
    control_path: &Path,
    media_dir: &Path,
    storage_key: &Path,
    account: &str,
    now: i64,
    allow_unsafe_protocol: bool,
) -> Result<Option<AccountTrimReport>> {
    let Some(preview) = PreviewAccountStore::open(control_path, account)? else {
        return Ok(None);
    };
    preview
        .store()
        .set_allow_unsafe_protocol(allow_unsafe_protocol);
    let (vault, vault_warning) = open_offline_vault(storage_key);
    let before = preview.store().all_storage_usage(account)?;
    let (steps, _) = trim_account_steps(preview.store(), vault.as_ref(), account, now, false)?;
    let (media_files_removed, media_warning) = match preview
        .store()
        .count_sweepable_media_files_in(account, media_dir)
    {
        Ok(count) => (count, None),
        Err(err) if codes::MEDIA_STORAGE_UNSAFE.is_in(&err) => {
            (0, Some(UNSAFE_MEDIA_DIRECTORY_WARNING.into()))
        }
        Err(err) => return Err(err),
    };
    let after = preview.store().all_storage_usage(account)?;
    let report = preview.finish_preview(
        account,
        &before,
        &after,
        TrimOutcome {
            steps,
            vacuumed: false,
            vacuum_skipped_reason: None,
            media_files_removed,
            vault_warning,
            media_warning,
        },
    )?;
    Ok(Some(report))
}
