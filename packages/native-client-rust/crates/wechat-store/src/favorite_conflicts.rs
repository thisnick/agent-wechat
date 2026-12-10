//! Operational deduplication and recovery records for Favorites note conflict
//! copies.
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
//! `favorite-note-conflict:{original_id}:{body_full_md5}` and stores only the
//! copy's local row ID and source ID. It is operational dedup and recovery
//! state for a request the caller may repeat, not settled Favorites state
//! (which remains in official `favorite.db`). Records are bounded in three
//! ways:
//! - removed once the copy has a server ID and has been returned on a repeat,
//!   or when the copy row is gone from `favorite.db`;
//! - capped at [`MAX_FAVORITE_NOTE_CONFLICTS`] records per account (oldest
//!   evicted when adding a new record beyond the cap);
//! - aged out by sidecar retention after 30 days (see [`crate::runtime_keys`]).
use super::*;

/// Key prefix in the account's `runtime` table for note conflict-copy dedup
/// records.
pub const FAVORITE_NOTE_CONFLICT_PREFIX: &str = "favorite-note-conflict:";
/// Exclusive upper bound for prefix range scans over conflict-copy keys
/// (`';'` immediately follows `':'` in ASCII).
const FAVORITE_NOTE_CONFLICT_END: &str = "favorite-note-conflict;";
/// Maximum conflict-copy dedup records kept per account.
pub const MAX_FAVORITE_NOTE_CONFLICTS: usize = 256;
/// Maximum length of a stored conflict-copy source ID.
const MAX_SOURCE_ID: usize = 256;

/// Operational dedup and recovery record linking `(account, original_id,
/// body_full_md5)` to the conflict-copy row created in `favorite.db`.
///
/// This is operational recovery state for a repeatable request, not settled
/// Favorites state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteNoteConflictRecord {
    /// Row ID (`fav_db_item.local_id`) of the conflict copy in `favorite.db`.
    pub local_id: i64,
    /// Random `source_id` assigned to the conflict copy.
    pub source_id: String,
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

impl Store {
    /// Look up the operational conflict-copy dedup record for `(account,
    /// original_id, body_full_md5)`, if one exists.
    pub fn favorite_note_conflict(
        &self,
        account: &str,
        original_id: u32,
        body_full_md5: &str,
    ) -> Result<Option<FavoriteNoteConflictRecord>> {
        let key = favorite_note_conflict_key(original_id, body_full_md5)?;
        let Some(raw) = self.runtime(account, &key)? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(&raw)?))
    }

    /// Store the operational conflict-copy dedup record for `(account,
    /// original_id, body_full_md5)`, keeping at most
    /// [`MAX_FAVORITE_NOTE_CONFLICTS`] newest records for the account.
    pub fn put_favorite_note_conflict(
        &self,
        account: &str,
        original_id: u32,
        body_full_md5: &str,
        record: &FavoriteNoteConflictRecord,
    ) -> Result<()> {
        self.put_favorite_note_conflict_capped(
            account,
            original_id,
            body_full_md5,
            record,
            MAX_FAVORITE_NOTE_CONFLICTS,
        )
    }

    fn put_favorite_note_conflict_capped(
        &self,
        account: &str,
        original_id: u32,
        body_full_md5: &str,
        record: &FavoriteNoteConflictRecord,
        cap: usize,
    ) -> Result<()> {
        let key = favorite_note_conflict_key(original_id, body_full_md5)?;
        anyhow::ensure!(
            record.local_id > 0
                && !record.source_id.is_empty()
                && record.source_id.len() <= MAX_SOURCE_ID
                && !record.source_id.chars().any(char::is_control)
                && cap > 0,
            codes::INVALID_RUNTIME_QUERY
        );
        let value = serde_json::to_vec(record)?;
        self.control(account, |db| {
            let tx = db.transaction()?;
            // Replace removes any prior rowid so the updated entry becomes the
            // newest both for cap eviction and for day-marker retention.
            tx.execute(
                "INSERT OR REPLACE INTO runtime(key,value) VALUES(?1,?2)",
                params![key, value],
            )?;
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM runtime WHERE key>=?1 AND key<?2",
                params![FAVORITE_NOTE_CONFLICT_PREFIX, FAVORITE_NOTE_CONFLICT_END],
                |row| row.get(0),
            )?;
            if count > cap as i64 {
                tx.execute(
                    "DELETE FROM runtime WHERE key>=?1 AND key<?2 AND rowid NOT IN (\
                     SELECT rowid FROM runtime WHERE key>=?1 AND key<?2 \
                     ORDER BY rowid DESC LIMIT ?3)",
                    params![
                        FAVORITE_NOTE_CONFLICT_PREFIX,
                        FAVORITE_NOTE_CONFLICT_END,
                        cap as i64
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Remove the operational conflict-copy dedup record for `(account,
    /// original_id, body_full_md5)` if present.
    pub fn clear_favorite_note_conflict(
        &self,
        account: &str,
        original_id: u32,
        body_full_md5: &str,
    ) -> Result<()> {
        let key = favorite_note_conflict_key(original_id, body_full_md5)?;
        self.clear_runtime(account, &key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_keys::{runtime_kind, RuntimeLookup};

    fn md5(n: u32) -> String {
        format!("{n:032x}")
    }

    fn fixture() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        (dir, store)
    }

    #[test]
    fn roundtrip_validation_clear_and_account_isolation() {
        let (_dir, store) = fixture();
        let digest = md5(0xabcdef);
        let record = FavoriteNoteConflictRecord {
            local_id: 14,
            source_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        };
        assert_eq!(
            store.favorite_note_conflict("one", 7, &digest).unwrap(),
            None
        );
        store
            .put_favorite_note_conflict("one", 7, &digest, &record)
            .unwrap();
        assert_eq!(
            store.favorite_note_conflict("one", 7, &digest).unwrap(),
            Some(record.clone())
        );
        // Distinct note ID, distinct digest, and distinct account stay separate.
        assert_eq!(
            store.favorite_note_conflict("one", 8, &digest).unwrap(),
            None
        );
        assert_eq!(
            store.favorite_note_conflict("one", 7, &md5(2)).unwrap(),
            None
        );
        assert_eq!(
            store.favorite_note_conflict("two", 7, &digest).unwrap(),
            None
        );

        store
            .clear_favorite_note_conflict("one", 7, &digest)
            .unwrap();
        assert_eq!(
            store.favorite_note_conflict("one", 7, &digest).unwrap(),
            None
        );

        // Invalid keys and values are refused.
        assert!(store.favorite_note_conflict("one", 0, &digest).is_err());
        assert!(store
            .favorite_note_conflict("one", 7, "not-an-md5")
            .is_err());
        assert!(store
            .favorite_note_conflict("one", 7, &digest.to_uppercase())
            .is_err());
        assert!(store
            .put_favorite_note_conflict(
                "one",
                7,
                &digest,
                &FavoriteNoteConflictRecord {
                    local_id: 0,
                    source_id: "abc".into(),
                }
            )
            .is_err());
        assert!(store
            .put_favorite_note_conflict(
                "one",
                7,
                &digest,
                &FavoriteNoteConflictRecord {
                    local_id: 1,
                    source_id: String::new(),
                }
            )
            .is_err());
    }

    #[test]
    fn per_account_cap_evicts_oldest_without_touching_other_runtime_keys() {
        let (_dir, store) = fixture();
        store.put_runtime("one", "desired", b"connected").unwrap();
        let total = MAX_FAVORITE_NOTE_CONFLICTS as u32 + 5;
        for index in 1..=total {
            let record = FavoriteNoteConflictRecord {
                local_id: i64::from(index),
                source_id: format!("src_{index:028}"),
            };
            store
                .put_favorite_note_conflict("one", 7, &md5(index), &record)
                .unwrap();
        }
        // The oldest 5 records were evicted; the newest MAX_FAVORITE_NOTE_CONFLICTS remain.
        for index in 1..=5 {
            assert_eq!(
                store.favorite_note_conflict("one", 7, &md5(index)).unwrap(),
                None,
                "oldest record {index} should have been evicted"
            );
        }
        for index in 6..=total {
            assert_eq!(
                store
                    .favorite_note_conflict("one", 7, &md5(index))
                    .unwrap()
                    .map(|r| r.local_id),
                Some(i64::from(index)),
                "recent record {index} should be kept"
            );
        }
        // Unrelated runtime notes were not touched.
        assert_eq!(
            store.runtime("one", "desired").unwrap().as_deref(),
            Some(b"connected".as_slice())
        );

        // Overwriting an existing key refreshes its recency under a small cap.
        let rec = |id: i64| FavoriteNoteConflictRecord {
            local_id: id,
            source_id: format!("s{id}"),
        };
        store
            .put_favorite_note_conflict_capped("two", 1, &md5(1), &rec(1), 2)
            .unwrap();
        store
            .put_favorite_note_conflict_capped("two", 1, &md5(2), &rec(2), 2)
            .unwrap();
        // Refresh key 1 so key 2 becomes the oldest.
        store
            .put_favorite_note_conflict_capped("two", 1, &md5(1), &rec(10), 2)
            .unwrap();
        store
            .put_favorite_note_conflict_capped("two", 1, &md5(3), &rec(3), 2)
            .unwrap();
        assert_eq!(
            store.favorite_note_conflict("two", 1, &md5(1)).unwrap(),
            Some(rec(10))
        );
        assert_eq!(
            store.favorite_note_conflict("two", 1, &md5(2)).unwrap(),
            None
        );
        assert_eq!(
            store.favorite_note_conflict("two", 1, &md5(3)).unwrap(),
            Some(rec(3))
        );
    }

    #[test]
    fn conflict_key_is_registered_audited_and_aged_by_retention() {
        let (_dir, store) = fixture();
        let digest = md5(42);
        let key = favorite_note_conflict_key(7, &digest).unwrap();
        assert!(matches!(
            runtime_kind(&key),
            RuntimeLookup::Kind(kind) if kind.prefix == FAVORITE_NOTE_CONFLICT_PREFIX
        ));
        store
            .put_favorite_note_conflict(
                "one",
                7,
                &digest,
                &FavoriteNoteConflictRecord {
                    local_id: 9,
                    source_id: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                },
            )
            .unwrap();
        let audit = store.control("one", |db| crate::audit_runtime(db)).unwrap();
        assert_eq!(audit.unknown_rows, 0);
        assert_eq!(audit.malformed_rows, 0);
        assert_eq!(audit.oversized_rows, 0);

        let settle = |now: i64| {
            let mut after = 0;
            for _ in 0..1000 {
                let step = store.retention_step("one", now, after).unwrap();
                after = step.runtime_after;
                if !step.more {
                    return;
                }
            }
            panic!("retention did not settle");
        };
        let day = 86_400;
        let now = crate::unix_seconds();
        settle(now);
        settle(now + 29 * day);
        assert!(store
            .favorite_note_conflict("one", 7, &digest)
            .unwrap()
            .is_some());
        settle(now + 32 * day);
        assert!(store
            .favorite_note_conflict("one", 7, &digest)
            .unwrap()
            .is_none());
    }
}
