//! Temporary operational deduplication and recovery records for Favorites note
//! conflict copies.
//!
//! When a plain-text note edit hits a true `-435` version conflict (the note
//! changed elsewhere), the daemon saves the caller's version as a separate
//! conflict-copy note via CGI 401. If the caller repeats that edit (to retry a
//! lost, refused or unsent CGI 401, or after losing the HTTP response), the
//! pre-edit CGI 402 refresh moves the original note to the newer server
//! version; without this record, the repeated edit's CGI 426 would succeed and
//! overwrite the other device's edit while leaving a pending copy row orphaned.
//!
//! Each record lives in the account's `runtime` table under
//! `favorite-note-conflict:{original_id}:{body_full_md5}` and holds only
//! operational IDs, the body digest and timestamps — never the note text. It
//! is purely temporary dedup and recovery state for a repeated request, never
//! read to display or list a note; official `favorite.db` stays the only place
//! notes live.
//!
//! Lifetime and bounds:
//! - Created with an expiry [`FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS`] (24 hours)
//!   after creation, the hard upper bound whatever its state.
//! - Once the copy is confirmed with a server favorite ID, its expiry is
//!   tightened to [`FAVORITE_NOTE_CONFLICT_CONFIRMED_TTL_SECS`] (1 hour) after
//!   confirmation (capped at the 24-hour creation limit), forming the bounded
//!   retry window for a caller repeating after a lost HTTP response.
//! - Removed immediately if the copy's row disappears from `favorite.db`, or
//!   if WeChat refuses the copy for good.
//! - Capped at [`MAX_FAVORITE_NOTE_CONFLICTS`] (64) records per account,
//!   evicting the oldest records first.
//! - Swept on daemon start-up, at the start of every note edit, and at the end
//!   of each Favorites sync run, with sidecar retention as a fallback (see
//!   [`crate::runtime_keys`] and [`crate::retention`]).
use super::*;

/// Key prefix in the account's `runtime` table for temporary note conflict-copy
/// dedup records.
pub const FAVORITE_NOTE_CONFLICT_PREFIX: &str = "favorite-note-conflict:";
/// Exclusive upper bound for prefix range scans over conflict-copy keys
/// (`';'` immediately follows `':'` in ASCII).
const FAVORITE_NOTE_CONFLICT_END: &str = "favorite-note-conflict;";
/// Maximum temporary conflict-copy dedup records kept per account.
pub const MAX_FAVORITE_NOTE_CONFLICTS: usize = 64;
/// How long a confirmed conflict-copy dedup record is kept after the copy gets
/// a server ID (1 hour): the retry window for a caller repeating after a lost
/// response.
pub const FAVORITE_NOTE_CONFLICT_CONFIRMED_TTL_SECS: i64 = 60 * 60;
/// Maximum lifetime of a conflict-copy dedup record from creation (24 hours),
/// whatever its state.
pub const FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS: i64 = 24 * 60 * 60;
/// Maximum length of a stored operational ID (`client_id` or `source_id`).
const MAX_OPERATIONAL_ID: usize = 256;

/// Temporary operational dedup and recovery record for a single Favorites note
/// edit conflict copy.
///
/// Why it is needed: every note edit runs a pre-edit CGI 402 refresh before
/// sending CGI 426. When a caller repeats an edit that previously hit `-435`,
/// that refresh advances the original note to the newer server version; without
/// this record, the repeated edit's CGI 426 would succeed and overwrite the
/// other device's edit while orphaning a pending copy row.
///
/// This record holds only operational identifiers, the body digest and
/// timestamps — never the note text. It exists solely for deduplicating and
/// recovering a repeated edit request and is never read to show or list a note;
/// official `favorite.db` stays the only place notes live.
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
///   of each Favorites sync run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteNoteConflictRecord {
    /// Local account ID owning this record.
    pub account: String,
    /// Server ID of the original note whose edit conflicted.
    pub original_id: u32,
    /// Lowercase hex MD5 (`fullmd5`) of the edited note body HTML.
    pub body_full_md5: String,
    /// Row ID (`fav_db_item.local_id`) of the conflict copy in `favorite.db`.
    pub local_id: i64,
    /// CGI 401 `ClientId` (`{local_id}{update_time}`) sent for the copy.
    pub client_id: String,
    /// Random `source_id` assigned to the conflict copy, used to look up the
    /// copy row in `favorite.db` once sync replaces the pending row.
    pub source_id: String,
    /// Server favorite ID of the conflict copy once confirmed, or `None` while
    /// still pending.
    pub copy_id: Option<u32>,
    /// Unix timestamp (seconds) when the record was created.
    pub created_at: i64,
    /// Unix timestamp (seconds) when the record expires and must be removed.
    pub expires_at: i64,
}

impl FavoriteNoteConflictRecord {
    /// Build a new pending conflict-copy dedup record created at `now` (Unix
    /// seconds), expiring at `now + 24h`.
    pub fn pending(
        account: impl Into<String>,
        original_id: u32,
        body_full_md5: impl Into<String>,
        local_id: i64,
        client_id: impl Into<String>,
        source_id: impl Into<String>,
        now: i64,
    ) -> Self {
        Self {
            account: account.into(),
            original_id,
            body_full_md5: body_full_md5.into(),
            local_id,
            client_id: client_id.into(),
            source_id: source_id.into(),
            copy_id: None,
            created_at: now,
            expires_at: now.saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS),
        }
    }

    /// True when the record has reached or passed its expiry timestamp at `now`.
    pub fn is_expired(&self, now: i64) -> bool {
        now >= self.expires_at
    }
}

/// Build and validate the `runtime` key for one note conflict-copy dedup
/// record: `favorite-note-conflict:{original_id}:{body_full_md5}`.
pub fn favorite_note_conflict_key(original_id: u32, body_full_md5: &str) -> Result<String> {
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

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_OPERATIONAL_ID && !value.chars().any(char::is_control)
}

fn validate_record(
    account: &str,
    original_id: u32,
    body_full_md5: &str,
    record: &FavoriteNoteConflictRecord,
) -> Result<()> {
    let max_expiry = record
        .created_at
        .saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS);
    anyhow::ensure!(
        record.account == account
            && record.original_id == original_id
            && record.body_full_md5 == body_full_md5
            && record.local_id > 0
            && valid_id(&record.client_id)
            && valid_id(&record.source_id)
            && record.copy_id != Some(0)
            && record.expires_at >= record.created_at
            && record.expires_at <= max_expiry,
        codes::INVALID_RUNTIME_QUERY
    );
    Ok(())
}

impl Store {
    /// Look up the temporary conflict-copy dedup record for `(account,
    /// original_id, body_full_md5)` at `now` (Unix seconds). Removes and omits
    /// the record if it has already expired.
    pub fn favorite_note_conflict(
        &self,
        account: &str,
        original_id: u32,
        body_full_md5: &str,
        now: i64,
    ) -> Result<Option<FavoriteNoteConflictRecord>> {
        let key = favorite_note_conflict_key(original_id, body_full_md5)?;
        let Some(raw) = self.runtime(account, &key)? else {
            return Ok(None);
        };
        let record: FavoriteNoteConflictRecord = serde_json::from_slice(&raw)?;
        if record.is_expired(now) {
            self.clear_runtime(account, &key)?;
            return Ok(None);
        }
        Ok(Some(record))
    }

    /// Store a temporary conflict-copy dedup record for `(account, original_id,
    /// body_full_md5)`, removing expired records and keeping at most
    /// [`MAX_FAVORITE_NOTE_CONFLICTS`] (64) newest records for the account
    /// (evicting oldest first).
    pub fn put_favorite_note_conflict(
        &self,
        account: &str,
        record: &FavoriteNoteConflictRecord,
        now: i64,
    ) -> Result<()> {
        self.put_favorite_note_conflict_capped(account, record, now, MAX_FAVORITE_NOTE_CONFLICTS)
    }

    fn put_favorite_note_conflict_capped(
        &self,
        account: &str,
        record: &FavoriteNoteConflictRecord,
        now: i64,
        cap: usize,
    ) -> Result<()> {
        let key = favorite_note_conflict_key(record.original_id, &record.body_full_md5)?;
        validate_record(account, record.original_id, &record.body_full_md5, record)?;
        anyhow::ensure!(cap > 0, codes::INVALID_RUNTIME_QUERY);
        let value = serde_json::to_vec(record)?;
        self.control(account, |db| {
            let tx = db.transaction()?;
            tx.execute(
                "INSERT OR REPLACE INTO runtime(key,value) VALUES(?1,?2)",
                params![key, value],
            )?;
            let mut rows = {
                let mut query =
                    tx.prepare("SELECT rowid,key,value FROM runtime WHERE key>=?1 AND key<?2")?;
                let mapped = query.query_map(
                    params![FAVORITE_NOTE_CONFLICT_PREFIX, FAVORITE_NOTE_CONFLICT_END],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, Vec<u8>>(2)?,
                        ))
                    },
                )?;
                mapped.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut to_delete = Vec::new();
            rows.retain(|(_, existing_key, raw)| {
                match serde_json::from_slice::<FavoriteNoteConflictRecord>(raw) {
                    Ok(existing) if !existing.is_expired(now) => true,
                    _ => {
                        to_delete.push(existing_key.clone());
                        false
                    }
                }
            });
            if rows.len() > cap {
                let mut ordered: Vec<(i64, i64, String)> = rows
                    .into_iter()
                    .map(|(rowid, existing_key, raw)| {
                        let created = serde_json::from_slice::<FavoriteNoteConflictRecord>(&raw)
                            .map_or(i64::MIN, |r| r.created_at);
                        (created, rowid, existing_key)
                    })
                    .collect();
                ordered.sort_by_key(|(created, rowid, _)| (*created, *rowid));
                let excess = ordered.len() - cap;
                for (_, _, old_key) in ordered.into_iter().take(excess) {
                    to_delete.push(old_key);
                }
            }
            for old_key in to_delete {
                tx.execute("DELETE FROM runtime WHERE key=?1", [old_key])?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Record that the conflict copy was confirmed with server favorite ID
    /// `copy_id` at `now` (Unix seconds), tightening its expiry to 1 hour after
    /// confirmation (and never past 24 hours from creation or an earlier
    /// confirmation expiry). Returns whether a live record existed to confirm.
    pub fn confirm_favorite_note_conflict(
        &self,
        account: &str,
        original_id: u32,
        body_full_md5: &str,
        copy_id: u32,
        now: i64,
    ) -> Result<bool> {
        let key = favorite_note_conflict_key(original_id, body_full_md5)?;
        anyhow::ensure!(copy_id != 0, codes::INVALID_RUNTIME_QUERY);
        let Some(raw) = self.runtime(account, &key)? else {
            return Ok(false);
        };
        let mut record: FavoriteNoteConflictRecord = serde_json::from_slice(&raw)?;
        if record.is_expired(now) {
            self.clear_runtime(account, &key)?;
            return Ok(false);
        }
        let hard_cap = record
            .created_at
            .saturating_add(FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS);
        let confirmed_expiry = now
            .saturating_add(FAVORITE_NOTE_CONFLICT_CONFIRMED_TTL_SECS)
            .min(hard_cap);
        let next_expiry = record.expires_at.min(confirmed_expiry);
        if record.copy_id == Some(copy_id) && record.expires_at == next_expiry {
            return Ok(true);
        }
        record.copy_id = Some(copy_id);
        record.expires_at = next_expiry;
        let value = serde_json::to_vec(&record)?;
        self.control(account, |db| {
            db.execute(
                "UPDATE runtime SET value=?2 WHERE key=?1",
                params![key, value],
            )?;
            Ok(())
        })?;
        Ok(true)
    }

    /// Remove the temporary conflict-copy dedup record for `(account,
    /// original_id, body_full_md5)` immediately if present.
    pub fn clear_favorite_note_conflict(
        &self,
        account: &str,
        original_id: u32,
        body_full_md5: &str,
    ) -> Result<()> {
        let key = favorite_note_conflict_key(original_id, body_full_md5)?;
        self.clear_runtime(account, &key)
    }

    /// List all stored conflict-copy dedup records for `account` (reads only).
    pub fn list_favorite_note_conflicts(
        &self,
        account: &str,
    ) -> Result<Vec<FavoriteNoteConflictRecord>> {
        self.control(account, |db| {
            let mut query =
                db.prepare("SELECT value FROM runtime WHERE key>=?1 AND key<?2 ORDER BY rowid")?;
            let rows = query.query_map(
                params![FAVORITE_NOTE_CONFLICT_PREFIX, FAVORITE_NOTE_CONFLICT_END],
                |row| row.get::<_, Vec<u8>>(0),
            )?;
            let mut records = Vec::new();
            for raw in rows {
                let raw = raw?;
                if let Ok(record) = serde_json::from_slice::<FavoriteNoteConflictRecord>(&raw) {
                    records.push(record);
                }
            }
            Ok(records)
        })
    }

    /// Number of conflict-copy dedup records currently stored for `account`
    /// (reads only).
    pub fn favorite_note_conflict_count(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            let count: i64 = db.query_row(
                "SELECT COUNT(*) FROM runtime WHERE key>=?1 AND key<?2",
                params![FAVORITE_NOTE_CONFLICT_PREFIX, FAVORITE_NOTE_CONFLICT_END],
                |row| row.get(0),
            )?;
            Ok(usize::try_from(count).unwrap_or(0))
        })
    }

    /// Remove every conflict-copy dedup record for `account` whose expiry is
    /// at or before `now` (Unix seconds), plus any unreadable entry under this
    /// prefix. Takes no write lock when nothing is expired. Returns the number
    /// of records removed.
    pub fn sweep_expired_favorite_note_conflicts(&self, account: &str, now: i64) -> Result<usize> {
        self.control(account, |db| {
            let expired: Vec<String> = {
                let mut query =
                    db.prepare("SELECT key,value FROM runtime WHERE key>=?1 AND key<?2")?;
                let rows = query.query_map(
                    params![FAVORITE_NOTE_CONFLICT_PREFIX, FAVORITE_NOTE_CONFLICT_END],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
                )?;
                let mut keys = Vec::new();
                for entry in rows {
                    let (key, raw) = entry?;
                    let expired = match serde_json::from_slice::<FavoriteNoteConflictRecord>(&raw) {
                        Ok(record) => record.is_expired(now),
                        Err(_) => true,
                    };
                    if expired {
                        keys.push(key);
                    }
                }
                keys
            };
            if expired.is_empty() {
                return Ok(0);
            }
            let tx = db.transaction()?;
            let mut removed = 0;
            for key in expired {
                removed += tx.execute("DELETE FROM runtime WHERE key=?1", [key])?;
            }
            tx.commit()?;
            Ok(removed)
        })
    }
}

#[cfg(test)]
#[path = "favorite_conflicts_tests.rs"]
mod tests;
