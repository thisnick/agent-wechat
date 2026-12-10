//! Temporary operational deduplication and recovery notes for Favorites note
//! edit conflict copies, stored in each account's existing `runtime` table
//! through [`wechat_store::Store::put_runtime`], [`wechat_store::Store::runtime`],
//! [`wechat_store::Store::runtime_prefix`] and
//! [`wechat_store::Store::clear_runtime`].
//!
//! No sidecar table or migration is used. Each note lives under
//! `favorite-note-conflict:{original_id}:{body_full_md5}` (registered in
//! `wechat-store/src/runtime_keys.rs` as `Growth::PerJob` with 24-hour max
//! retention) and holds only operational IDs and timestamps — never the note
//! text. It is never read to show or list a note; official `favorite.db` stays
//! the only place notes live.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use wechat_error::codes;
use wechat_store::Store;

/// Key prefix in the account's `runtime` table for temporary note conflict-copy
/// dedup notes.
pub(in super::super) const FAVORITE_NOTE_CONFLICT_PREFIX: &str = "favorite-note-conflict:";
/// Maximum temporary conflict-copy dedup notes kept per account.
pub(in super::super) const MAX_FAVORITE_NOTE_CONFLICTS: usize = 64;
/// How long a confirmed conflict-copy dedup note is kept after the copy gets a
/// server ID (1 hour): the retry window for a caller repeating after a lost
/// response.
pub(in super::super) const FAVORITE_NOTE_CONFLICT_CONFIRMED_TTL_SECS: i64 = 60 * 60;
/// Maximum lifetime of a conflict-copy dedup note from creation (24 hours),
/// whatever its state.
pub(in super::super) const FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS: i64 = 24 * 60 * 60;
/// Maximum forward clock skew tolerated on a record's `created_at` (5 minutes).
pub(in super::super) const FAVORITE_NOTE_CONFLICT_CLOCK_SKEW_SECS: i64 = 5 * 60;
/// Page size for [`Store::runtime_prefix`] (the store's maximum page size, well
/// above [`MAX_FAVORITE_NOTE_CONFLICTS`]).
const RUNTIME_PREFIX_LIMIT: usize = 100;
/// Maximum length of a stored operational ID (`client_id` or `source_id`).
const MAX_OPERATIONAL_ID: usize = 256;

/// Temporary operational dedup and recovery record for a single Favorites note
/// edit conflict copy, stored in the account's `runtime` table under
/// `favorite-note-conflict:{original_id}:{body_full_md5}`.
///
/// Why it is needed: every note edit runs a pre-edit CGI 402 refresh before
/// sending CGI 426. When a caller repeats an edit that previously hit `-435`,
/// that refresh advances the original note to the newer server version; without
/// this note, the repeated edit's CGI 426 would succeed and overwrite the other
/// device's edit while orphaning a pending copy row.
///
/// This record holds only operational IDs and timestamps — never the note text.
/// It exists solely for deduplicating and recovering a repeated edit request
/// and is never read to show or list a note; official `favorite.db` stays the
/// only place notes live.
///
/// Lifetime:
/// - Expires 1 hour after the conflict copy is confirmed with a server ID (the
///   retry window for a lost response), and never later than 24 hours after
///   creation whatever its state.
/// - Deleted immediately if the copy's row disappears from `favorite.db` or if
///   WeChat refuses the copy for good.
/// - Capped at [`MAX_FAVORITE_NOTE_CONFLICTS`] (64) records per account,
///   removing the oldest first.
/// - Swept on daemon start-up, at the start of every note edit, and at the end
///   of each Favorites sync run, and removed by sidecar retention once expired
///   or 24 hours old.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in super::super) struct FavoriteNoteConflictRecord {
    /// Row ID (`fav_db_item.local_id`) of the conflict copy in `favorite.db`.
    pub(in super::super) local_id: i64,
    /// CGI 401 `ClientId` (`{local_id}{update_time}`) sent for the copy.
    pub(in super::super) client_id: String,
    /// Random `source_id` assigned to the conflict copy, used to look up the
    /// copy row in `favorite.db` once sync replaces the pending row.
    pub(in super::super) source_id: String,
    /// Server favorite ID of the conflict copy once confirmed, or `None` while
    /// still pending.
    pub(in super::super) copy_id: Option<u32>,
    /// Unix timestamp (seconds) when the record was created.
    pub(in super::super) created_at: i64,
    /// Unix timestamp (seconds) when the record expires and must be removed.
    pub(in super::super) expires_at: i64,
}

impl crate::Core {
    /// Current time in Unix seconds from this core's clock, which tests inject
    /// to move these records' lifetimes without sleeping.
    pub(crate) fn now_unix(&self) -> i64 {
        (self.clock)()
    }
}

impl FavoriteNoteConflictRecord {
    /// Build a new pending conflict-copy dedup record created at `now` (Unix
    /// seconds), expiring at `now + 24h`.
    pub(in super::super) fn pending(
        local_id: i64,
        client_id: impl Into<String>,
        source_id: impl Into<String>,
        now: i64,
    ) -> Self {
        Self {
            local_id,
            client_id: client_id.into(),
            source_id: source_id.into(),
            copy_id: None,
            created_at: now,
            expires_at: now.saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS),
        }
    }

    /// True when the record has reached or passed its expiry timestamp or the
    /// 24-hour cap from creation at `now`, or has timestamps outside the
    /// allowed clock-skew and 24-hour bounds (`created_at > now + 5 min`,
    /// `expires_at > now + 24 h`, or `expires_at < created_at`).
    pub(in super::super) fn is_expired(&self, now: i64) -> bool {
        self.expires_at < self.created_at
            || self.created_at > now.saturating_add(FAVORITE_NOTE_CONFLICT_CLOCK_SKEW_SECS)
            || self.expires_at > now.saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS)
            || now >= self.expires_at
            || now
                >= self
                    .created_at
                    .saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS)
    }

    fn validate(&self) -> Result<()> {
        let max_expiry = self
            .created_at
            .saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS);
        anyhow::ensure!(
            self.local_id > 0
                && valid_id(&self.client_id)
                && valid_id(&self.source_id)
                && self.copy_id != Some(0)
                && self.expires_at >= self.created_at
                && self.expires_at <= max_expiry,
            codes::INVALID_RUNTIME_QUERY
        );
        Ok(())
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_OPERATIONAL_ID && !value.chars().any(char::is_control)
}

fn decode_valid(raw: &[u8]) -> Option<FavoriteNoteConflictRecord> {
    let record = serde_json::from_slice::<FavoriteNoteConflictRecord>(raw).ok()?;
    record.validate().ok()?;
    Some(record)
}

/// Build and validate the `runtime` key for one note conflict-copy dedup note:
/// `favorite-note-conflict:{original_id}:{body_full_md5}`.
pub(in super::super) fn key(original_id: u32, body_full_md5: &str) -> Result<String> {
    anyhow::ensure!(
        original_id != 0
            && body_full_md5.len() == 32
            && body_full_md5
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        codes::INVALID_RUNTIME_QUERY
    );
    Ok(format!(
        "{FAVORITE_NOTE_CONFLICT_PREFIX}{original_id}:{body_full_md5}"
    ))
}

/// Look up the temporary conflict-copy dedup note for `(account, original_id,
/// body_full_md5)` at `now` (Unix seconds). Removes and omits the note if it
/// is expired, unreadable or fails validation.
pub(in super::super) fn get(
    store: &Store,
    account: &str,
    original_id: u32,
    body_full_md5: &str,
    now: i64,
) -> Result<Option<FavoriteNoteConflictRecord>> {
    let entry_key = key(original_id, body_full_md5)?;
    let Some(raw) = store.runtime(account, &entry_key)? else {
        return Ok(None);
    };
    let Some(record) = decode_valid(&raw) else {
        store.clear_runtime(account, &entry_key)?;
        return Ok(None);
    };
    if record.is_expired(now) {
        store.clear_runtime(account, &entry_key)?;
        return Ok(None);
    }
    Ok(Some(record))
}

/// Store a temporary conflict-copy dedup note under `runtime`, removing any
/// expired, unreadable or invalid notes and keeping at most
/// [`MAX_FAVORITE_NOTE_CONFLICTS`] (64) newest notes for the account (evicting
/// oldest existing entries first and never evicting the entry just written).
pub(in super::super) fn put(
    store: &Store,
    account: &str,
    original_id: u32,
    body_full_md5: &str,
    record: &FavoriteNoteConflictRecord,
    now: i64,
) -> Result<()> {
    let entry_key = key(original_id, body_full_md5)?;
    record.validate()?;
    store.put_runtime(account, &entry_key, &serde_json::to_vec(record)?)?;

    let (_, mut live) = sweep_expired(store, account, now)?;
    if live.len() > MAX_FAVORITE_NOTE_CONFLICTS {
        // Evict oldest existing entries first; order by is-new first so the
        // just-written entry always comes last even after a backward clock step.
        live.sort_by(|left, right| {
            (left.0 == entry_key)
                .cmp(&(right.0 == entry_key))
                .then_with(|| left.1.created_at.cmp(&right.1.created_at))
                .then_with(|| left.0.cmp(&right.0))
        });
        let excess = live.len() - MAX_FAVORITE_NOTE_CONFLICTS;
        for (old_key, _) in live.into_iter().take(excess) {
            store.clear_runtime(account, &old_key)?;
        }
    }
    Ok(())
}

/// Record that the conflict copy was confirmed with server favorite ID
/// `copy_id` at `now` (Unix seconds), tightening its expiry to 1 hour after
/// confirmation (within `[created_at, min(created_at + 24h, now + 24h)]` and
/// never extending an earlier expiry). Returns whether a live note existed to
/// confirm.
pub(in super::super) fn confirm(
    store: &Store,
    account: &str,
    original_id: u32,
    body_full_md5: &str,
    copy_id: u32,
    now: i64,
) -> Result<bool> {
    let entry_key = key(original_id, body_full_md5)?;
    confirm_key(store, account, &entry_key, copy_id, now)
}

/// Same as [`confirm`], addressed by an already-validated runtime key.
pub(in super::super) fn confirm_key(
    store: &Store,
    account: &str,
    entry_key: &str,
    copy_id: u32,
    now: i64,
) -> Result<bool> {
    anyhow::ensure!(copy_id != 0, codes::INVALID_RUNTIME_QUERY);
    let Some(raw) = store.runtime(account, entry_key)? else {
        return Ok(false);
    };
    let Some(mut record) = decode_valid(&raw) else {
        store.clear_runtime(account, entry_key)?;
        return Ok(false);
    };
    if record.is_expired(now) {
        store.clear_runtime(account, entry_key)?;
        return Ok(false);
    }
    let hard_cap = record
        .created_at
        .saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS)
        .min(now.saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS))
        .max(record.created_at);
    let confirmed_expiry = now
        .saturating_add(FAVORITE_NOTE_CONFLICT_CONFIRMED_TTL_SECS)
        .min(hard_cap)
        .max(record.created_at);
    let next_expiry = record
        .expires_at
        .min(confirmed_expiry)
        .max(record.created_at);
    if record.copy_id == Some(copy_id) && record.expires_at == next_expiry {
        return Ok(true);
    }
    record.copy_id = Some(copy_id);
    record.expires_at = next_expiry;
    store.put_runtime(account, entry_key, &serde_json::to_vec(&record)?)?;
    Ok(true)
}

/// Remove the temporary conflict-copy dedup note for `(account, original_id,
/// body_full_md5)` immediately if present.
pub(in super::super) fn clear(
    store: &Store,
    account: &str,
    original_id: u32,
    body_full_md5: &str,
) -> Result<()> {
    let entry_key = key(original_id, body_full_md5)?;
    store.clear_runtime(account, &entry_key)
}

/// Remove every conflict-copy dedup note of the note `original_id`, after an
/// edit of that note was applied. Takes no write lock when there is none.
pub(in super::super) fn clear_for_note(
    store: &Store,
    account: &str,
    original_id: u32,
) -> Result<()> {
    let prefix = format!("{FAVORITE_NOTE_CONFLICT_PREFIX}{original_id}:");
    for (entry_key, _) in store.runtime_prefix(account, &prefix, RUNTIME_PREFIX_LIMIT)? {
        store.clear_runtime(account, &entry_key)?;
    }
    Ok(())
}

/// Remove every conflict-copy dedup note for `account` that is expired,
/// unreadable or fails validation at `now` (Unix seconds), and return
/// `(removed_count, live_records)`. Takes no write lock when nothing is
/// removed.
pub(in super::super) fn sweep_expired(
    store: &Store,
    account: &str,
    now: i64,
) -> Result<(usize, Vec<(String, FavoriteNoteConflictRecord)>)> {
    let mut removed = 0usize;
    loop {
        let entries =
            store.runtime_prefix(account, FAVORITE_NOTE_CONFLICT_PREFIX, RUNTIME_PREFIX_LIMIT)?;
        let full = entries.len() == RUNTIME_PREFIX_LIMIT;
        let mut removed_here = 0usize;
        let mut live = Vec::with_capacity(entries.len());
        for (entry_key, raw) in entries {
            match decode_valid(&raw) {
                Some(record) if !record.is_expired(now) => live.push((entry_key, record)),
                _ => {
                    store.clear_runtime(account, &entry_key)?;
                    removed_here += 1;
                }
            }
        }
        removed += removed_here;
        if !full || removed_here == 0 {
            return Ok((removed, live));
        }
    }
}

/// Number of conflict-copy dedup notes currently stored for `account`
/// (reads only; test helper).
#[cfg(test)]
pub(in super::super) fn count(store: &Store, account: &str) -> Result<usize> {
    Ok(store
        .runtime_prefix(account, FAVORITE_NOTE_CONFLICT_PREFIX, RUNTIME_PREFIX_LIMIT)?
        .len())
}

#[cfg(test)]
#[path = "favorites_note_conflict_record_tests.rs"]
mod tests;
