//! Submission and cancellation compete in one transaction before network I/O.
use super::*;
use rusqlite::OptionalExtension;
use wechat_error::codes;
pub(super) fn event(tx: &rusqlite::Transaction<'_>, intent: &SendIntent) -> Result<()> {
    crate::insert_event_now(tx, &SendUpdatedEvent::Text(intent.clone()))?;
    crate::trim_events(tx)?;
    Ok(())
}
impl Store {
    /// Mark a send as refused by WeChat and keep the code WeChat gave.
    pub fn reject_send(&self, account: &str, id: &str, service_code: i32) -> Result<SendIntent> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let changed = tx.execute(
                "UPDATE outbox SET state='failed',error_code='service_rejected' \
                 WHERE id=?1 AND state!='cancelled'",
                [id],
            )?;
            // In a note, because the outbox has no column for it.
            if changed == 1 && service_code != 0 {
                tx.execute(
                    "INSERT INTO runtime(key,value) VALUES(?1,?2) \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![
                        format!("send-service-code:{id}"),
                        service_code.to_string().as_bytes()
                    ],
                )?;
            }
            let intent = read_send(&tx, account, id)?;
            event(&tx, &intent)?;
            tx.commit()?;
            Ok(intent)
        })
    }
    /// Admit one protected read notification while atomically checking logout.
    /// An existing receipt must never be replaced by a fresh submission.
    pub fn begin_read_notification(
        &self,
        account: &str,
        key: &str,
        encrypted: &[u8],
        expected_logout_epoch: Option<&[u8]>,
    ) -> Result<()> {
        let hash = key
            .strip_prefix("thread-read-notification:")
            .context("invalid read notification key")?;
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            bail!("invalid read notification key");
        }
        self.control(account, |db| {
            let tx = db.transaction()?;
            let logged_out: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime WHERE key='logged-out')",
                [],
                |row| row.get(0),
            )?;
            let epoch: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT value FROM runtime WHERE key='logout-epoch'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            if logged_out || epoch.as_deref() != expected_logout_epoch {
                bail!(codes::AUTH_REQUIRED);
            }
            // A retired receipt means this boundary was already notified.
            crate::retention::ensure_key_live(&tx, crate::retention::READ_NOTIFICATION, key)?;
            tx.execute(
                "INSERT INTO runtime(key,value)VALUES(?1,?2)",
                params![key, encrypted],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
    /// Forget the notification of an earlier read through the same message, so
    /// that reading a chat marked unread since is sent as a new one.
    pub fn forget_read_notification(&self, account: &str, key: &str) -> Result<()> {
        use crate::retention::{key_digest, READ_NOTIFICATION};
        self.control(account, |db| {
            let tx = db.transaction()?;
            tx.execute("DELETE FROM runtime WHERE key=?1", [key])?;
            tx.execute(
                "DELETE FROM retired_keys WHERE family=?1 AND digest=?2",
                params![READ_NOTIFICATION, key_digest(READ_NOTIFICATION, key)],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
    /// Retire the read recovery intent only together with its public event.
    pub fn finish_read_projection(
        &self,
        account: &str,
        thread: &str,
        next: &str,
        intent: &str,
        data: &ThreadReadStateEvent,
    ) -> Result<()> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let version_key = format!("read-version:{thread}");
            let pending_key = format!("read-pending:{thread}");
            let receipt = format!("event:{intent}");
            let old: Option<Vec<u8>> = tx.query_row("SELECT value FROM runtime WHERE key=?1",[&version_key],|r|r.get(0)).optional()?;
            let old = old.map(String::from_utf8).transpose()?.unwrap_or_else(||"0".into());
            let completed: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime WHERE key=?1)",[&receipt],|r|r.get(0))?;
            if completed && old == next {return Ok(());}
            let pending: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM runtime WHERE key=?1)",[&pending_key],|r|r.get(0))?;
            if !pending || old.parse::<u64>()?.checked_add(1).map(|v|v.to_string()).as_deref()!=Some(next) {bail!(codes::READ_STATE_CONFLICT);}
            tx.execute("INSERT INTO runtime VALUES(?1,?2)ON CONFLICT(key)DO UPDATE SET value=excluded.value",params![version_key,next.as_bytes()])?;
            let seq = crate::insert_event_now(&tx, data)?;
            tx.execute("INSERT INTO runtime VALUES(?1,?2)",params![receipt,seq.to_string().as_bytes()])?;
            tx.execute("DELETE FROM runtime WHERE key=?1",[pending_key])?;
            crate::trim_events(&tx)?;
            tx.commit()?;
            Ok(())
        })
    }
    pub fn pending_read_intents(&self, account: &str) -> Result<Vec<(String, serde_json::Value)>> {
        self.control(account, |db| {
            let mut statement = db.prepare(crate::prefix_sql::PENDING_READ_INTENTS)?;
            let rows = statement
                .query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter()
                .map(|(thread, bytes)| Ok((thread, serde_json::from_slice(&bytes)?)))
                .collect()
        })
    }
    pub fn pending_text_projections(&self, account: &str) -> Result<Vec<String>> {
        self.control(account,|db|{
            let mut statement=db.prepare("SELECT id FROM outbox WHERE state='accepted' AND server_id IS NOT NULL AND length(payload)>0 AND NOT EXISTS(SELECT 1 FROM runtime WHERE key='send-projected:'||outbox.id) ORDER BY created_at,id LIMIT 100")?;
            let rows=statement.query_map([],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }
    /// Sealed payloads of this account's sends to `destination` that may not have a row in the
    /// profile yet: queued, submitting, or accepted and not yet stored.
    pub fn unsettled_send_payloads(
        &self,
        account: &str,
        destination: &str,
    ) -> Result<Vec<Vec<u8>>> {
        self.control(account, |db| {
            let mut statement = db.prepare(concat!(
                "SELECT payload FROM outbox WHERE destination=?1 AND length(payload)>0 ",
                "AND (state IN ('queued','submitting') OR (state='accepted' ",
                "AND NOT EXISTS(SELECT 1 FROM runtime WHERE key='send-projected:'||outbox.id))) ",
                "ORDER BY created_at,id LIMIT 100"
            ))?;
            let rows = statement
                .query_map([destination], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }
    pub fn finish_text_projection(&self, account: &str, id: &str, message_id: &str) -> Result<()> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let changed = tx.execute(
                "INSERT OR IGNORE INTO runtime VALUES(?1,?2)",
                params![format!("send-projected:{id}"), message_id.as_bytes()],
            )?;
            if changed == 1 {
                event(&tx, &super::operations::read_send(&tx, account, id)?)?;
            }
            tx.commit()?;
            Ok(())
        })
    }
    /// Look up a text send by idempotency key. Returns `Ok(None)` only when no
    /// text send exists and the key was not retired; returns `Err` for retired
    /// keys (`idempotency_key_expired`), missing accounts, or store errors.
    pub fn find_send_by_key(&self, account: &str, key: &str) -> Result<Option<SendIntent>> {
        self.control(account, |db| {
            let id: Option<String> = db
                .query_row(
                    "SELECT id FROM outbox WHERE idempotency_key=?1",
                    [key],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(id) = id else {
                crate::retention::ensure_key_live(db, crate::retention::SEND_KEY, key)?;
                return Ok(None);
            };
            Ok(Some(super::operations::read_send(db, account, &id)?))
        })
    }
    pub fn send_by_key(&self, account: &str, key: &str) -> Result<SendIntent> {
        self.find_send_by_key(account, key)?
            .ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
    }
    pub fn claim_send(&self, account: &str, id: &str) -> Result<bool> {
        self.claim_send_as(account, id, None)
    }
    /// Claim a queued send for submission and, in the same transaction, replace its sealed
    /// payload with what is about to be submitted. Nothing changes if it can't be claimed.
    pub fn claim_send_with(&self, account: &str, id: &str, payload: &[u8]) -> Result<bool> {
        self.claim_send_as(account, id, Some(payload))
    }
    fn claim_send_as(&self, account: &str, id: &str, payload: Option<&[u8]>) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let changed = tx.execute(
                concat!(
                    "UPDATE outbox SET state='submitting',payload=COALESCE(?2,payload) ",
                    "WHERE id=?1 AND state='queued' ",
                    "AND EXISTS(SELECT 1 FROM runtime ",
                    "WHERE key='desired' AND value=CAST('connected' AS BLOB)) ",
                    "AND NOT EXISTS(SELECT 1 FROM runtime WHERE key='logged-out')"
                ),
                params![id, payload],
            )?;
            if changed == 1 {
                event(&tx, &super::operations::read_send(&tx, account, id)?)?;
            }
            tx.commit()?;
            Ok(changed == 1)
        })
    }
    pub fn cancel_send(&self, account: &str, id: &str) -> Result<SendIntent> {
        self.control(account,|db|{
            let tx=db.transaction()?;
            let changed=tx.execute("UPDATE outbox SET state='cancelled',error_code=NULL WHERE id=?1 AND state='queued'",[id])?;
            let intent=super::operations::read_send(&tx,account,id)?;
            if changed==1 {event(&tx,&intent)?;}
            tx.commit()?;Ok(intent)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_refused_send_keeps_the_service_code() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        let queue = |key: &str| {
            let (send, _) = store
                .create_send("one", key, "peer", "hash", b"sealed", "client")
                .unwrap();
            send.id
        };
        let refused = store.reject_send("one", &queue("a"), -24).unwrap();
        assert_eq!(refused.state, "failed");
        assert_eq!(refused.error_code.as_deref(), Some("service_rejected"));
        assert_eq!(refused.service_code, Some(-24));
        assert_eq!(store.send("one", &refused.id).unwrap(), refused);
        let events = store.events("one", 0, 100).unwrap();
        assert_eq!(events.last().unwrap().data["serviceCode"], -24);

        let other = store.reject_send("one", &queue("b"), 0).unwrap();
        assert_eq!((other.state.as_str(), other.service_code), ("failed", None));

        let cancelled = queue("c");
        store
            .update_send("one", &cancelled, "cancelled", None, None)
            .unwrap();
        let kept = store.reject_send("one", &cancelled, -24).unwrap();
        assert_eq!(
            (kept.state.as_str(), kept.service_code),
            ("cancelled", None)
        );

        let audit = store.control("one", |db| crate::audit_runtime(db)).unwrap();
        assert_eq!((audit.unknown_rows, audit.malformed_rows), (0, 0));

        // Retiring the refused send after 90 days removes its send-service-code note.
        let code_key = format!("send-service-code:{}", refused.id);
        assert!(store.runtime("one", &code_key).unwrap().is_some());
        store
            .retention_step("one", crate::unix_seconds() + 91 * 86_400, 1000)
            .unwrap();
        assert!(store.runtime("one", &code_key).unwrap().is_none());
    }
    #[test]
    fn read_notification_admission_preserves_existing_receipts_and_logout_fences() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let key = format!("thread-read-notification:{}", "a".repeat(64));
        store
            .begin_read_notification("a", &key, b"first", None)
            .unwrap();
        assert!(store
            .begin_read_notification("a", &key, b"duplicate", None)
            .is_err());
        assert_eq!(store.runtime("a", &key).unwrap().unwrap(), b"first");
        store.clear_runtime("a", &key).unwrap();
        store.put_runtime("a", "logout-epoch", b"newer").unwrap();
        assert!(store
            .begin_read_notification("a", &key, b"stale", None)
            .is_err());
        assert!(store.runtime("a", &key).unwrap().is_none());
        store.put_runtime("a", "logged-out", b"newer").unwrap();
        assert!(store
            .begin_read_notification("a", &key, b"late", Some(b"newer"))
            .is_err());
        assert!(store.runtime("a", &key).unwrap().is_none());
        store.clear_runtime("a", "logged-out").unwrap();
        store
            .begin_read_notification("a", &key, b"fresh", Some(b"newer"))
            .unwrap();
        assert_eq!(store.runtime("a", &key).unwrap().unwrap(), b"fresh");
    }
    #[test]
    fn read_completion_keeps_intent_until_event_commit_and_replay_is_exactly_once() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let intent =
            serde_json::json!({"messageIds":["message"],"expectedVersion":"source-version"});
        let next = store.begin_read("a", "peer", "0", &intent).unwrap();
        let event = ThreadReadStateEvent {
            complete_control: None,
            message_ids: Some(vec!["message".into()]),
            origin: None,
            projection: None,
            read_scope: None,
            through_time: None,
            thread_id: "peer".into(),
            version: None,
        };
        store.control("a",|db|{db.execute_batch("CREATE TRIGGER reject_read_event BEFORE INSERT ON events WHEN NEW.kind='thread.read-state' BEGIN SELECT RAISE(ABORT,'event unavailable');END;")?;Ok(())}).unwrap();
        assert!(store
            .finish_read_projection("a", "peer", &next, "read:test", &event)
            .is_err());
        assert_eq!(store.read_version("a", "peer").unwrap(), "0");
        assert_eq!(store.pending_read_intents("a").unwrap()[0].0, "peer");
        store
            .control("a", |db| {
                db.execute_batch("DROP TRIGGER reject_read_event;")?;
                Ok(())
            })
            .unwrap();
        store
            .finish_read_projection("a", "peer", &next, "read:test", &event)
            .unwrap();
        store
            .finish_read_projection("a", "peer", &next, "read:test", &event)
            .unwrap();
        assert_eq!(store.read_version("a", "peer").unwrap(), "1");
        assert!(store.pending_read_intents("a").unwrap().is_empty());
        assert_eq!(
            store
                .events("a", 0, 200)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "thread.read-state")
                .count(),
            1
        );
    }
    #[test]
    fn a_forgotten_read_notification_can_be_sent_again() {
        use crate::retention::{key_digest, READ_NOTIFICATION};
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let key = |digit: &str| format!("thread-read-notification:{}", digit.repeat(64));
        let begin = |key: &str| store.begin_read_notification("a", key, b"sealed", None);
        for sent in [key("a"), key("b")] {
            begin(&sent).unwrap();
            assert!(begin(&sent).is_err());
        }
        // Retention removes a receipt and keeps only its digest.
        store
            .control("a", |db| {
                db.execute("DELETE FROM runtime WHERE key=?1", [key("a")])?;
                db.execute(
                    "INSERT INTO retired_keys(family,digest,retired_at) VALUES(?1,?2,1)",
                    params![READ_NOTIFICATION, key_digest(READ_NOTIFICATION, &key("a"))],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(begin(&key("a")).is_err());
        store.forget_read_notification("a", &key("a")).unwrap();
        begin(&key("a")).unwrap();
        assert!(begin(&key("b")).is_err());
        store.forget_read_notification("a", &key("b")).unwrap();
        begin(&key("b")).unwrap();
    }
    #[test]
    fn cancellation_and_submission_are_exclusive_and_logout_fences_claim() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        store.put_runtime("a", "desired", b"connected").unwrap();
        let (a, _) = store
            .create_send("a", "first", "filehelper", "hash", b"sealed", "1")
            .unwrap();
        assert_eq!(store.cancel_send("a", &a.id).unwrap().state, "cancelled");
        assert!(!store.claim_send("a", &a.id).unwrap());
        let (b, _) = store
            .create_send("a", "second", "filehelper", "hash", b"sealed", "2")
            .unwrap();
        assert!(store.claim_send_with("a", &b.id, b"timed").unwrap());
        assert_eq!(store.send_payload("a", &b.id).unwrap(), b"timed");
        assert_eq!(store.cancel_send("a", &b.id).unwrap().state, "submitting");
        assert!(!store.claim_send_with("a", &b.id, b"late").unwrap());
        assert_eq!(store.send_payload("a", &b.id).unwrap(), b"timed");
        let (c, _) = store
            .create_send("a", "third", "filehelper", "hash", b"sealed", "3")
            .unwrap();
        store.put_runtime("a", "logged-out", b"1").unwrap();
        assert!(!store.claim_send("a", &c.id).unwrap());
        assert_eq!(store.send_by_key("a", "second").unwrap().id, b.id);
        assert!(store.send_by_key("a", "absent").is_err());
    }
}
