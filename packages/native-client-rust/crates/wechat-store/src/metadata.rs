//! Recoverable encrypted metadata receipts and post-projection cursor commits.
use crate::*;
use rusqlite::OptionalExtension;
use wechat_error::codes;
impl Store {
    pub fn stage_metadata(&self, account: &str, id: &str, sealed: &[u8]) -> Result<()> {
        self.control(account, |db| {
            if id.is_empty()
                || id.len() > 100
                || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                bail!("invalid metadata receipt")
            };
            let tx = db.transaction()?;
            let key = format!("metadata-receipt:{id}");
            let old: Option<Vec<u8>> = tx
                .query_row("SELECT value FROM runtime WHERE key=?1", [&key], |r| {
                    r.get(0)
                })
                .optional()?;
            if let Some(old) = old {
                if old != sealed {
                    bail!("metadata receipt conflict");
                }
                return Ok(());
            }
            tx.execute(
                "INSERT OR IGNORE INTO runtime VALUES(?1,?2)",
                params![key, sealed],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO runtime VALUES(?1,?2)",
                params![format!("metadata-pending:{id}"), b"1".as_slice()],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
    /// Queued contact lookups, oldest first: exact lookups for versioned
    /// personal remarks (`contact-remark-refresh:`) and WeCom lookups and
    /// label fetches (`openim-refresh:`, `openim-labels:`). One read serves
    /// both queues, so an idle worker pass costs no extra statement.
    pub fn queued_lookups(&self, account: &str) -> Result<Vec<(String, Vec<u8>)>> {
        self.control(account, |db| {
            // Each queue gets its own share of the one read, so neither can
            // keep the other out.
            let mut q = db.prepare(concat!(
                "SELECT key,value FROM (SELECT key,value FROM runtime ",
                "WHERE key GLOB 'contact-remark-refresh:*' ORDER BY rowid LIMIT 8) ",
                "UNION ALL SELECT key,value FROM (SELECT key,value FROM runtime ",
                "WHERE key GLOB 'openim-refresh:*' OR key GLOB 'openim-labels:*' ",
                "ORDER BY rowid LIMIT 16)",
            ))?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
    /// Keys of every queued remark lookup, for pending checks without unsealing.
    pub fn contact_remark_refresh_keys(&self, account: &str) -> Result<Vec<String>> {
        self.control(account, |db| {
            let mut q =
                db.prepare("SELECT key FROM runtime WHERE key GLOB 'contact-remark-refresh:*'")?;
            let rows = q.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
    pub fn pending_metadata(&self, account: &str) -> Result<Vec<(String, Vec<u8>)>> {
        self.control(account,|db|{let mut q=db.prepare("SELECT substr(p.key,18),r.value FROM runtime p JOIN runtime r ON r.key='metadata-receipt:'||substr(p.key,18) WHERE p.key LIKE 'metadata-pending:%' ORDER BY p.key LIMIT 1000")?;let rows=q.query_map([],|r|Ok((r.get(0)?,r.get(1)?)))?;Ok(rows.collect::<rusqlite::Result<_>>()?)})
    }
    pub fn finish_metadata(
        &self,
        account: &str,
        id: &str,
        cursor: Option<(&str, &[u8])>,
        summary: &serde_json::Value,
    ) -> Result<()> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let pending = format!("metadata-pending:{id}");
            let n = tx.execute("DELETE FROM runtime WHERE key=?1", [&pending])?;
            if n == 0 {
                return Ok(());
            }
            delete_page_progress(&tx, id)?;
            if let Some((key, sealed)) = cursor {
                if !matches!(key, "metadata-contacts-cursor" | "metadata-groups-cursor") {
                    bail!("invalid metadata cursor key")
                };
                tx.execute(
                    "INSERT INTO runtime VALUES(?1,?2)ON CONFLICT(key)DO UPDATE SET value=excluded.value",
                    params![key, sealed],
                )?;
            }
            let seq: i64 = tx.query_row(
                "SELECT COALESCE(MAX(sequence),0)+1 FROM events",
                [],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO events VALUES(?1,'metadata.changed',?2,?3)",
                params![seq, serde_json::to_string(summary)?, chrono::Utc::now().to_rfc3339()],
            )?;
            crate::trim_events(&tx)?;
            tx.commit()?;
            Ok(())
        })
    }
    /// Retire a pending metadata receipt that can never apply (for example,
    /// because a newer revision superseded it) without advancing any cursor or
    /// emitting `metadata.changed`. Retention removes its `metadata-receipt:`.
    pub fn discard_metadata(&self, account: &str, id: &str) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let removed = tx.execute(
                "DELETE FROM runtime WHERE key=?1",
                [format!("metadata-pending:{id}")],
            )?;
            delete_page_progress(&tx, id)?;
            tx.commit()?;
            Ok(removed > 0)
        })
    }
}

/// Delete a metadata receipt's catalog progress: its hydration checkpoint and
/// the pass counts of records that couldn't be read.
fn delete_page_progress(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<()> {
    for prefix in ["metadata-hydrated:", "metadata-unreadable:"] {
        tx.execute(
            "DELETE FROM runtime WHERE key=?1",
            [format!("{prefix}{id}")],
        )?;
    }
    Ok(())
}

impl Store {
    /// Stage a sticker profile write and supersede older unapplied snapshots in
    /// one transaction. Payloads are encrypted by Core before admission.
    pub fn stage_sticker_projection(&self, account: &str, id: &str, payload: &[u8]) -> Result<()> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let old: Option<Vec<u8>> = tx.query_row("SELECT payload FROM apply_intents WHERE id=?1", [id], |r| r.get(0)).optional()?;
            if let Some(old) = old {
                // Retention empties the payload of a batch already applied.
                if !old.is_empty() && old != payload { bail!(codes::STICKER_PROJECTION_CONFLICT); }
                return Ok(());
            }
            tx.execute("INSERT INTO apply_intents(id,payload,state,created_at,stream) VALUES(?1,?2,'pending',?3,'stickers')", params![id,payload,chrono::Utc::now().to_rfc3339()])?;
            tx.execute("INSERT INTO runtime VALUES('sticker-projection-latest',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [id.as_bytes()])?;
            tx.commit()?;
            Ok(())
        })
    }
    /// Read retained sticker write intents without initiating any network work.
    pub fn pending_sticker_projections(&self, account: &str) -> Result<Vec<(String, Vec<u8>)>> {
        self.control(account, |db| {
            let mut query = db.prepare("SELECT id,payload FROM apply_intents WHERE stream='stickers' AND state!='projected' ORDER BY created_at,id LIMIT 1000")?;
            let rows = query.query_map([], |r| Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }
    /// Retire an applied or superseded write intent and emit its collection
    /// revision atomically. Replays do not emit duplicate events.
    pub fn finish_sticker_projection(&self, account: &str, id: &str, revision: &str) -> Result<()> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let changed = tx.execute("UPDATE apply_intents SET state='projected' WHERE id=?1 AND stream='stickers' AND state!='projected'", [id])?;
            if changed != 0 {
                tx.execute("INSERT INTO events(kind,data_json,created_at) VALUES('sticker-collections.changed',?1,?2)", params![serde_json::json!({"collectionId":"saved","revision":revision}).to_string(),chrono::Utc::now().to_rfc3339()])?;
                crate::trim_events(&tx)?;
            }
            tx.commit()?;
            Ok(())
        })
    }
}

impl Store {
    /// Stage a complete pack reconciliation without superseding pending Saved
    /// writes. The payload is encrypted by Core; no account request occurs here.
    pub fn stage_sticker_pack_projection(
        &self,
        account: &str,
        id: &str,
        payload: &[u8],
    ) -> Result<()> {
        self.control(account,|db| {
            let tx=db.transaction()?;
            let old: Option<Vec<u8>>=tx.query_row("SELECT payload FROM apply_intents WHERE id=?1",[id],|r|r.get(0)).optional()?;
            if let Some(old)=old {if !old.is_empty() && old!=payload {bail!(codes::STICKER_PROJECTION_CONFLICT);}return Ok(());}
            tx.execute("INSERT INTO apply_intents(id,payload,state,created_at,stream) VALUES(?1,?2,'pending',?3,'sticker_packs')",params![id,payload,chrono::Utc::now().to_rfc3339()])?;
            tx.execute("INSERT INTO runtime VALUES('sticker-pack-projection-latest',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[id.as_bytes()])?;
            tx.commit()?;Ok(())
        })
    }
    /// Read retained local pack write intents, without acquiring media or resubmitting membership.
    pub fn pending_sticker_pack_projections(
        &self,
        account: &str,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        self.control(account,|db| {
            let mut query=db.prepare("SELECT id,payload FROM apply_intents WHERE stream='sticker_packs' AND state!='projected' ORDER BY created_at,id LIMIT 1000")?;
            let rows=query.query_map([],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;Ok(rows)
        })
    }
    /// Retire a pack receipt and emit one collection event in the same transaction.
    pub fn finish_sticker_pack_projection(
        &self,
        account: &str,
        id: &str,
        revision: &str,
    ) -> Result<()> {
        self.control(account,|db| {
            let tx=db.transaction()?;
            if tx.execute("UPDATE apply_intents SET state='projected' WHERE id=?1 AND stream='sticker_packs' AND state!='projected'",[id])? != 0 {
                tx.execute("INSERT INTO events(kind,data_json,created_at) VALUES('sticker-collections.changed',?1,?2)",params![serde_json::json!({"collectionId":"packs","revision":revision}).to_string(),chrono::Utc::now().to_rfc3339()])?;
                crate::trim_events(&tx)?;
            }tx.commit()?;Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_metadata_and_applied_cursor_are_separate_atomic_and_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        store
            .stage_metadata("one", "receipt-test", b"ciphertext")
            .unwrap();
        assert_eq!(store.pending_metadata("one").unwrap().len(), 1);
        assert!(store
            .runtime("one", "metadata-groups-cursor")
            .unwrap()
            .is_none());
        store.control("one",|db|{db.execute_batch("CREATE TRIGGER fail_event BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;")?;Ok(())}).unwrap();
        assert!(store
            .finish_metadata(
                "one",
                "receipt-test",
                Some(("metadata-groups-cursor", b"sealed-cursor")),
                &serde_json::json!({"recordCount":0})
            )
            .is_err());
        assert_eq!(store.pending_metadata("one").unwrap().len(), 1);
        assert!(store
            .runtime("one", "metadata-groups-cursor")
            .unwrap()
            .is_none());
        store
            .control("one", |db| {
                db.execute_batch("DROP TRIGGER fail_event")?;
                Ok(())
            })
            .unwrap();
        for _ in 0..2 {
            store
                .finish_metadata(
                    "one",
                    "receipt-test",
                    Some(("metadata-groups-cursor", b"sealed-cursor")),
                    &serde_json::json!({"recordCount":0}),
                )
                .unwrap();
        }
        assert!(store.pending_metadata("one").unwrap().is_empty());
        assert_eq!(
            store.runtime("one", "metadata-groups-cursor").unwrap(),
            Some(b"sealed-cursor".to_vec())
        );
        store
            .stage_metadata("one", "receipt-test", b"ciphertext")
            .unwrap();
        assert!(store.pending_metadata("one").unwrap().is_empty());
        assert_eq!(store.events("one", 0, 100).unwrap().len(), 1);
    }

    #[test]
    fn finish_and_discard_metadata_clear_pending_and_hydration_markers() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("one").unwrap();

        store
            .stage_metadata("one", "finished-id", b"ciphertext")
            .unwrap();
        store
            .put_runtime("one", "metadata-hydrated:finished-id", b"progress")
            .unwrap();
        store
            .put_runtime("one", "metadata-unreadable:finished-id", b"passes")
            .unwrap();
        store
            .finish_metadata("one", "finished-id", None, &serde_json::json!({}))
            .unwrap();
        for prefix in ["metadata-hydrated:", "metadata-unreadable:"] {
            let key = format!("{prefix}finished-id");
            assert!(store.runtime("one", &key).unwrap().is_none());
        }
        assert_eq!(store.events("one", 0, 100).unwrap().len(), 1);

        store
            .stage_metadata("one", "superseded-id", b"ciphertext")
            .unwrap();
        store
            .put_runtime("one", "metadata-hydrated:superseded-id", b"progress")
            .unwrap();
        store
            .put_runtime("one", "metadata-unreadable:superseded-id", b"passes")
            .unwrap();
        assert!(store.discard_metadata("one", "superseded-id").unwrap());
        assert!(!store.discard_metadata("one", "superseded-id").unwrap());
        assert!(store.pending_metadata("one").unwrap().is_empty());
        for prefix in ["metadata-hydrated:", "metadata-unreadable:"] {
            let key = format!("{prefix}superseded-id");
            assert!(store.runtime("one", &key).unwrap().is_none());
        }
        // Discarding never emits metadata.changed.
        assert_eq!(store.events("one", 0, 100).unwrap().len(), 1);
    }
}
