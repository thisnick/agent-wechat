//! Events appended at most once per key: the `event:{key}` runtime receipt
//! records each one. A caller can also write its own receipt in the same
//! transaction (#979).
use super::*;
use serde_json::Value;
use wechat_error::codes;

/// Appends the event unless `event:{key}` already records it.
fn append_once(
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    kind: &str,
    data: &Value,
) -> Result<Option<Event>> {
    let receipt = format!("event:{key}");
    let exists: i64 = tx.query_row(
        "SELECT count(*) FROM runtime WHERE key=?1",
        [&receipt],
        |r| r.get(0),
    )?;
    if exists != 0 {
        return Ok(None);
    }
    let seq: i64 = tx.query_row("SELECT COALESCE(MAX(sequence),0)+1 FROM events", [], |r| {
        r.get(0)
    })?;
    let now = chrono::Utc::now().to_rfc3339();
    tx.execute(
        "INSERT INTO events VALUES(?1,?2,?3,?4)",
        params![seq, kind, serde_json::to_string(data)?, now],
    )?;
    tx.execute(
        "INSERT INTO runtime VALUES(?1,?2)",
        params![receipt, seq.to_string().as_bytes()],
    )?;
    crate::trim_events(tx)?;
    Ok(Some(Event {
        cursor: seq.to_string(),
        kind: kind.into(),
        data: data.clone(),
        created_at: now,
    }))
}

impl Store {
    pub fn append_event_once(
        &self,
        id: &str,
        key: &str,
        kind: &str,
        data: &Value,
    ) -> Result<Option<Event>> {
        self.control(id, |db| {
            let tx = db.transaction()?;
            // An event already appended leaves the transaction to roll back.
            let Some(event) = append_once(&tx, key, kind, data)? else {
                return Ok(None);
            };
            tx.commit()?;
            Ok(Some(event))
        })
    }
    /// `append_event_once`, and in the same transaction sets the runtime key
    /// `receipt` to `value`, whether or not the event was new. A receipt that
    /// says the work an event announces is done is then never written
    /// without the event, and a replay still appends the event only once.
    pub fn append_event_once_and_put(
        &self,
        id: &str,
        key: &str,
        kind: &str,
        data: &Value,
        receipt: &str,
        value: &[u8],
    ) -> Result<Option<Event>> {
        anyhow::ensure!(
            receipt.len() <= crate::MAX_RUNTIME_KEY,
            codes::RUNTIME_KEY_TOO_LONG
        );
        self.control(id, |db| {
            let tx = db.transaction()?;
            let appended = append_once(&tx, key, kind, data)?;
            let sql = "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value";
            tx.execute(sql, params![receipt, value])?;
            tx.commit()?;
            Ok(appended)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn committed_events(store: &Store) -> usize {
        let events = store.events("a", 0, 100).unwrap();
        events.iter().filter(|e| e.kind == "test.committed").count()
    }

    #[test]
    fn an_event_and_its_receipt_are_written_together_or_not_at_all() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let data = serde_json::json!({"id": 1});
        let settle =
            || store.append_event_once_and_put("a", "k", "test.committed", &data, "done", b"1");
        // A failure after the event row is written, before the commit, as a
        // stop at that point would: neither the event nor the receipt stays.
        let fail = "CREATE TEMP TRIGGER fail_receipt BEFORE INSERT ON runtime \
             WHEN NEW.key='done' BEGIN SELECT RAISE(ABORT, 'stopped'); END;";
        store
            .control("a", |db| Ok(db.execute_batch(fail)?))
            .unwrap();
        assert!(settle().is_err());
        assert_eq!(committed_events(&store), 0);
        assert!(store.runtime("a", "done").unwrap().is_none());
        assert!(store.runtime("a", "event:k").unwrap().is_none());
        let unfail = "DROP TRIGGER fail_receipt";
        store
            .control("a", |db| Ok(db.execute_batch(unfail)?))
            .unwrap();
        // Committed: both are there.
        assert!(settle().unwrap().is_some());
        assert_eq!(committed_events(&store), 1);
        assert_eq!(
            store.runtime("a", "done").unwrap().as_deref(),
            Some(b"1".as_slice())
        );
        // A replay writes the receipt again but not the event.
        store.clear_runtime("a", "done").unwrap();
        assert!(settle().unwrap().is_none());
        assert_eq!(committed_events(&store), 1);
        assert_eq!(
            store.runtime("a", "done").unwrap().as_deref(),
            Some(b"1".as_slice())
        );
        // The plain form agrees on the key.
        let again = store.append_event_once("a", "k", "test.committed", &data);
        assert!(again.unwrap().is_none());
    }
}
