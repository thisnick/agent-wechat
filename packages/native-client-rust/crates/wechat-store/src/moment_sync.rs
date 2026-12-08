//! Staged Moments sync replies.
//!
//! A Moments sync reply is staged with the account's merged sync key in one
//! transaction, as a NewSync batch is: the reply (sealed by Core) is an
//! `apply_intents` row of stream `moments`, the key replaces the received
//! cursor, and the profile checkpoint is marked as needed. Until the reply
//! is applied, the row counts in [`Store::pending_sync_count`], so the
//! checkpoint never publishes a key whose Moments commands are not in the
//! profile. The key is replaced only when the stored one is still the one
//! the merge read, so a key staged meanwhile is never overwritten.
use super::*;
use rusqlite::OptionalExtension;
use wechat_error::codes;

/// The `apply_intents` stream of staged Moments sync replies.
const STREAM: &str = "moments";

impl Store {
    /// Stage a Moments sync reply and the merged sync key. `expected` is the
    /// sealed received cursor the merge read (`None` when there was none);
    /// when the stored one differs, nothing is written and the error is
    /// `moments_sync_key_changed`. An empty `received_cursor` (no key stored
    /// and none returned) leaves the key alone. Returns whether the reply was
    /// new: a reply already staged keeps its row and state, and the key is
    /// still written.
    pub fn stage_moments_sync(
        &self,
        account: &str,
        id: &str,
        payload: &[u8],
        expected: Option<&[u8]>,
        received_cursor: &[u8],
    ) -> Result<bool> {
        if id.is_empty() || payload.is_empty() {
            bail!("invalid Moments sync stage");
        }
        self.control(account, |db| {
            let tx = db.transaction()?;
            let current: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT value FROM runtime WHERE key='received-cursor'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            if current.as_deref() != expected {
                bail!(codes::MOMENTS_SYNC_KEY_CHANGED);
            }
            let fresh = tx.execute(
                "INSERT OR IGNORE INTO apply_intents(id,payload,state,created_at,stream) VALUES(?1,?2,'pending',?3,?4)",
                params![id, payload, chrono::Utc::now().to_rfc3339(), STREAM],
            )? == 1;
            if !received_cursor.is_empty() && current.as_deref() != Some(received_cursor) {
                tx.execute(
                    "INSERT INTO runtime(key,value) VALUES('received-cursor',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    [received_cursor],
                )?;
                tx.execute(
                    "INSERT INTO runtime(key,value) VALUES('cursor-projection-needed',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    [b"1".as_slice()],
                )?;
            }
            tx.commit()?;
            Ok(fresh)
        })
    }

    /// Staged Moments sync replies not yet applied, oldest first: their IDs
    /// and sealed payloads. Retire each with [`Store::finish_sync`].
    pub fn pending_moments_sync(&self, account: &str) -> Result<Vec<(String, Vec<u8>)>> {
        self.pending_sync_stream(account, STREAM)
    }

    /// Whether a staged Moments sync reply waits to be applied, without
    /// reading any payload.
    pub fn has_pending_moments_sync(&self, account: &str) -> Result<bool> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM apply_intents WHERE stream=?1 AND state='pending')",
                [STREAM],
                |r| r.get(0),
            )?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_staged_with_its_key_only_over_the_key_it_read() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        // Cold start: no key yet.
        assert!(store
            .stage_moments_sync("one", "m1", b"sealed", None, b"key-1")
            .unwrap());
        assert_eq!(
            store.runtime("one", "received-cursor").unwrap().unwrap(),
            b"key-1"
        );
        assert!(store.pending_cursor_projection("one").unwrap());
        assert_eq!(store.pending_sync_count("one").unwrap(), 1);
        // NewSync's message projection does not take Moments replies.
        assert!(store.pending_sync("one").unwrap().is_empty());
        // A stale read is refused and writes nothing.
        let error = store
            .stage_moments_sync("one", "m2", b"sealed", None, b"key-2")
            .unwrap_err();
        assert!(codes::MOMENTS_SYNC_KEY_CHANGED.is(&error));
        assert_eq!(
            store.runtime("one", "received-cursor").unwrap().unwrap(),
            b"key-1"
        );
        assert_eq!(store.pending_moments_sync("one").unwrap().len(), 1);
        assert!(store.has_pending_moments_sync("one").unwrap());
        // A repeat keeps the staged row and is not fresh.
        assert!(!store
            .stage_moments_sync("one", "m1", b"sealed", Some(b"key-1"), b"key-1")
            .unwrap());
        store.finish_sync("one", "m1").unwrap();
        assert_eq!(store.pending_sync_count("one").unwrap(), 0);
        assert!(store.pending_moments_sync("one").unwrap().is_empty());
        assert!(!store.has_pending_moments_sync("one").unwrap());
    }
}
