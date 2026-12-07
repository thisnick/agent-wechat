//! Per-step admission and sealed receipts for daemon-owned message-forward operations.
use super::*;
use rusqlite::OptionalExtension;
use wechat_error::codes;

/// One protected message-forward intent and its progress, separate from canonical message state.
pub struct StoredMessageForward {
    /// Public operation status and sanitized per-item outcomes.
    pub operation: Operation,
    /// Internal admission, receipt and projection phase.
    pub phase: String,
    /// Monotonic item submission step.
    pub step: usize,
    /// Sealed request plan and prepared per-item wire data.
    pub encrypted_request: Vec<u8>,
    /// Sealed receipts and per-item server/projection state.
    pub encrypted_receipts: Vec<u8>,
}

fn read(db: &Connection, account: &str, id: &str) -> Result<StoredMessageForward> {
    let (kind, state, result, created, updated, phase, step, request, receipts): (
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
        Vec<u8>,
        Vec<u8>,
    ) = db.query_row(
        "SELECT o.kind,o.state,o.result_json,o.created_at,o.updated_at,f.phase,f.step,f.encrypted_request,f.encrypted_receipts FROM operations o JOIN message_forwards f ON o.id=f.operation_id WHERE o.id=?1",
        [id],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        },
    )?;
    if kind != "message_forward" {
        bail!(codes::FORWARD_OPERATION_IDENTITY_CONFLICT);
    }
    Ok(StoredMessageForward {
        operation: Operation {
            id: id.into(),
            account_id: account.into(),
            kind,
            state,
            result: serde_json::from_str(&result)?,
            created_at: created,
            updated_at: updated,
        },
        phase,
        step: usize::try_from(step)?,
        encrypted_request: request,
        encrypted_receipts: receipts,
    })
}

fn write(tx: &rusqlite::Transaction<'_>, op: &Operation) -> Result<()> {
    tx.execute(
        "UPDATE operations SET state=?2,result_json=?3,updated_at=?4 WHERE id=?1 AND kind='message_forward'",
        params![
            op.id,
            op.state,
            serde_json::to_string(&op.result)?,
            op.updated_at
        ],
    )?;
    tx.execute(
        "INSERT INTO events(kind,data_json,created_at)VALUES('operation.updated',?1,?2)",
        params![
            serde_json::to_string(
                &serde_json::json!({"id":op.id,"kind":op.kind,"state":op.state})
            )?,
            op.updated_at
        ],
    )?;
    crate::trim_events(tx)?;
    Ok(())
}

fn key_hash(key: &str) -> Result<String> {
    if key.is_empty() || key.len() > 200 || key.chars().any(char::is_control) {
        bail!(codes::INVALID_IDEMPOTENCY_KEY);
    }
    Ok(format!("{:x}", Sha256::digest(key.as_bytes())))
}

impl Store {
    /// Read one exact message-forward operation on its owning account.
    pub fn message_forward(&self, account: &str, id: &str) -> Result<StoredMessageForward> {
        self.control(account, |db| read(db, account, id))
    }

    /// Resolve a message-forward operation by its original idempotency key,
    /// optionally enforcing an identical canonical request hash.
    pub fn message_forward_by_key(
        &self,
        account: &str,
        key: &str,
        hash: Option<&str>,
    ) -> Result<Option<StoredMessageForward>> {
        let key = key_hash(key)?;
        self.control(account, |db| {
            let row: Option<(String, String)> = db
                .query_row(
                    "SELECT operation_id,request_hash FROM message_forwards WHERE key_hash=?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((id, saved)) = row else {
                crate::retention::ensure_key_live(db, crate::retention::FORWARD_KEY, &key)?;
                return Ok(None);
            };
            if hash.is_some_and(|hash| hash != saved) {
                bail!(codes::IDEMPOTENCY_CONFLICT);
            }
            Ok(Some(read(db, account, &id)?))
        })
    }

    /// Atomically persist one new message-forward intent and its idempotency key,
    /// or return the prior operation if the key already exists with a matching hash.
    pub fn create_message_forward(
        &self,
        op: &Operation,
        key: &str,
        hash: &str,
        request: &[u8],
        receipts: &[u8],
    ) -> Result<(Operation, bool)> {
        let key = key_hash(key)?;
        if op.kind != "message_forward"
            || op.state != "queued"
            || hash.len() != 64
            || request.is_empty()
            || receipts.is_empty()
        {
            bail!(codes::INVALID_FORWARD_OPERATION);
        }
        self.control(&op.account_id, |db| {
            let tx = db.transaction()?;
            let prior: Option<(String, String)> = tx
                .query_row(
                    "SELECT operation_id,request_hash FROM message_forwards WHERE key_hash=?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((id, saved)) = prior {
                if saved != hash {
                    bail!(codes::IDEMPOTENCY_CONFLICT);
                }
                return Ok((read(&tx, &op.account_id, &id)?.operation, false));
            }
            crate::retention::ensure_key_live(&tx, crate::retention::FORWARD_KEY, &key)?;
            tx.execute(
                "INSERT INTO operations VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    op.id,
                    op.kind,
                    op.state,
                    serde_json::to_string(&op.result)?,
                    op.created_at,
                    op.updated_at
                ],
            )?;
            tx.execute(
                "INSERT INTO message_forwards VALUES(?1,?2,?3,'queued',0,?4,?5)",
                params![op.id, key, hash, request, receipts],
            )?;
            write(&tx, op)?;
            tx.commit()?;
            Ok((op.clone(), true))
        })
    }

    /// Fence account authorization and atomically mark one forward item as `submitting`
    /// immediately before handing it to transport.
    pub fn begin_forward_step(
        &self,
        account: &str,
        id: &str,
        step: usize,
        expected: &[u8],
        epoch: Option<&[u8]>,
        owner: &str,
    ) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let record = read(&tx, account, id)?;
            if record.phase != "queued" || record.step != step {
                return Ok(false);
            }
            let value = |k: &str| -> Result<Option<Vec<u8>>> {
                Ok(tx
                    .query_row("SELECT value FROM runtime WHERE key=?1", [k], |r| r.get(0))
                    .optional()?)
            };
            let generation = format!("{:x}", Sha256::digest(expected));
            if value("logged-out")?.is_some()
                || value("desired")?.as_deref() != Some(b"connected")
                || value("validated-generation")?.as_deref() != Some(owner.as_bytes())
                || value("account-state")?.as_deref() != Some(expected)
                || value("saved-login-accepted-state-generation")?.as_deref()
                    != Some(generation.as_bytes())
                || value("logout-epoch")?.as_deref() != epoch
            {
                bail!(codes::AUTHORIZATION_GENERATION_CHANGED);
            }
            let mut op = record.operation;
            op.state = "running".into();
            op.updated_at = chrono::Utc::now().to_rfc3339();
            op.result["remoteOutcome"] = serde_json::json!("unknown");
            if let Some(item) = op
                .result
                .get_mut("items")
                .and_then(|v| v.as_array_mut())
                .and_then(|arr| arr.get_mut(step))
            {
                item["state"] = serde_json::json!("submitting");
            }
            tx.execute(
                "UPDATE message_forwards SET phase='submitting' WHERE operation_id=?1",
                [id],
            )?;
            write(&tx, &op)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Persist sealed reply receipts immediately upon receiving a network reply,
    /// before strict decoding or official-profile writeback.
    pub fn receive_forward_step(
        &self,
        account: &str,
        id: &str,
        step: usize,
        receipts: &[u8],
    ) -> Result<()> {
        self.control(account, |db| {
            let n = db.execute(
                "UPDATE message_forwards SET phase='received',encrypted_receipts=?3 WHERE operation_id=?1 AND phase='submitting' AND step=?2",
                params![id, step, receipts],
            )?;
            if n != 1 {
                bail!(codes::FORWARD_STEP_CONFLICT);
            }
            Ok(())
        })
    }

    /// Replace the sealed plan while step `step` is still queued, before it is fenced for
    /// submission. A combined record with WeCom items gets its final XML only once their media
    /// is uploaded; saving it here means a later echo match, projection or repair reads the XML
    /// that was submitted. Returns false when the operation has moved on.
    pub fn update_forward_request(
        &self,
        account: &str,
        id: &str,
        step: usize,
        request: &[u8],
    ) -> Result<bool> {
        if request.is_empty() {
            bail!(codes::INVALID_FORWARD_OPERATION);
        }
        self.control(account, |db| {
            let n = db.execute(
                "UPDATE message_forwards SET encrypted_request=?3 \
                 WHERE operation_id=?1 AND phase='queued' AND step=?2",
                params![id, step, request],
            )?;
            Ok(n == 1)
        })
    }

    /// Update sealed receipts during local recovery or projection without starting network I/O.
    pub fn update_forward_receipts(&self, account: &str, id: &str, receipts: &[u8]) -> Result<()> {
        self.control(account, |db| {
            let n = db.execute(
                "UPDATE message_forwards SET encrypted_receipts=?2 WHERE operation_id=?1 AND phase IN ('queued','submitting','received','projecting','needs_review','failed','cancelled')",
                params![id, receipts],
            )?;
            if n != 1 {
                bail!(codes::FORWARD_STEP_CONFLICT);
            }
            Ok(())
        })
    }

    /// Advance only permitted phases and monotonic steps, and publish an `operation.updated` event.
    pub fn advance_message_forward(&self, op: &Operation, phase: &str, step: usize) -> Result<()> {
        self.control(&op.account_id, |db| {
            let tx = db.transaction()?;
            let prior = read(&tx, &op.account_id, &op.id)?;
            let allowed = match prior.phase.as_str() {
                "queued" => matches!(
                    phase,
                    "queued" | "projecting" | "failed" | "cancelled" | "needs_review"
                ),
                "submitting" => {
                    matches!(phase, "needs_review" | "failed" | "projecting" | "queued")
                }
                "received" => matches!(
                    phase,
                    "queued" | "projecting" | "succeeded" | "failed" | "needs_review" | "cancelled"
                ),
                "projecting" => matches!(
                    phase,
                    "succeeded" | "failed" | "projecting" | "needs_review" | "cancelled"
                ),
                "needs_review" => matches!(
                    phase,
                    "needs_review" | "projecting" | "succeeded" | "failed" | "cancelled"
                ),
                "succeeded" => phase == "succeeded",
                "failed" => phase == "failed",
                "cancelled" => phase == "cancelled",
                _ => false,
            };
            if !allowed
                || op.kind != prior.operation.kind
                || step < prior.step
                || step > prior.step + 1
            {
                bail!(codes::INVALID_FORWARD_TRANSITION);
            }
            tx.execute(
                "UPDATE message_forwards SET phase=?2,step=?3 WHERE operation_id=?1",
                params![op.id, phase, step],
            )?;
            write(&tx, op)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Cancel an unsubmitted queued forward intent. Submitted or running steps cannot be cancelled here.
    pub fn cancel_message_forward(&self, account: &str, id: &str) -> Result<Operation> {
        let mut record = self.message_forward(account, id)?;
        if record.phase != "queued" || record.step != 0 {
            bail!(codes::OPERATION_CANNOT_CANCEL);
        }
        record.operation.state = "cancelled".into();
        record.operation.result["remoteOutcome"] = serde_json::json!("not_attempted");
        record.operation.result["profileProjection"] = serde_json::json!("not_applicable");
        if let Some(items) = record
            .operation
            .result
            .get_mut("items")
            .and_then(|v| v.as_array_mut())
        {
            for item in items {
                if item["state"] == "queued" {
                    item["state"] = serde_json::json!("cancelled");
                }
            }
        }
        record.operation.updated_at = chrono::Utc::now().to_rfc3339();
        self.advance_message_forward(&record.operation, "cancelled", record.step)?;
        Ok(record.operation)
    }

    /// Fail unsubmitted work on startup recovery and hold any submitted or uncertain work
    /// as `needs_review` without resending.
    pub fn recover_message_forwards(&self, account: &str) -> Result<usize> {
        let ids = self.control(account, |db| {
            let mut q = db.prepare(
                "SELECT operation_id FROM message_forwards WHERE phase IN ('queued','submitting','received')",
            )?;
            let rows = q.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for id in &ids {
            let mut record = self.message_forward(account, id)?;
            let unstarted = record.phase == "queued" && record.step == 0;
            let next_phase = if unstarted { "failed" } else { "needs_review" };
            record.operation.state = next_phase.into();
            record.operation.result["remoteOutcome"] = serde_json::json!(if unstarted {
                "not_attempted"
            } else {
                "unknown"
            });
            if unstarted || (record.phase == "submitting" && record.step == 0) {
                record.operation.result["profileProjection"] = serde_json::json!("not_applicable");
            } else if record.phase == "received" {
                // Sealed receipts may contain an accepted reply not yet reflected in `operations`;
                // mark pending so `repair_message_forwards` reconciles and projects it locally.
                record.operation.result["profileProjection"] = serde_json::json!("pending");
            }
            record.operation.result["code"] = serde_json::json!("operation_interrupted");
            if let Some(items) = record
                .operation
                .result
                .get_mut("items")
                .and_then(|v| v.as_array_mut())
            {
                for item in items {
                    if item["state"] == "submitting" {
                        item["state"] = serde_json::json!("needs_review");
                        item["errorCode"] = serde_json::json!("operation_interrupted");
                    } else if item["state"] == "queued" {
                        item["state"] =
                            serde_json::json!(if unstarted { "failed" } else { "cancelled" });
                        item["errorCode"] = serde_json::json!("operation_interrupted");
                    }
                }
            }
            record.operation.updated_at = chrono::Utc::now().to_rfc3339();
            self.advance_message_forward(&record.operation, next_phase, record.step)?;
        }
        Ok(ids.len())
    }

    /// Find forward operations with owned receipts awaiting local profile projection
    /// or with a locally settled child media/sticker send job awaiting reconciliation,
    /// without starting any network retries.
    pub fn projecting_message_forwards(&self, account: &str) -> Result<Vec<StoredMessageForward>> {
        self.control(account, |db| {
            let ids = {
                let mut q = db.prepare(
                    "SELECT operation_id FROM message_forwards WHERE length(encrypted_receipts)>0 AND (\
                        phase='projecting' \
                        OR (phase IN ('succeeded','failed','cancelled','needs_review') \
                            AND json_extract((SELECT result_json FROM operations WHERE id=operation_id),'$.profileProjection') IN ('pending','partial')) \
                        OR (phase='needs_review' \
                            AND coalesce(json_extract((SELECT result_json FROM operations WHERE id=operation_id),'$.reviewExpired'),0)!=1 \
                            AND EXISTS(\
                                SELECT 1 FROM media_jobs mj \
                                WHERE mj.idempotency_key >= 'send:__fwd:'||operation_id||':' \
                                  AND mj.idempotency_key < 'send:__fwd:'||operation_id||';' \
                                  AND mj.state IN ('accepted','available','failed','cancelled') \
                                  AND json_extract((SELECT result_json FROM operations WHERE id=operation_id),'$.items['||substr(mj.idempotency_key,length('send:__fwd:'||operation_id||':')+1)||'].state')='needs_review'\
                            ))\
                    )",
                )?;
                let rows = q.query_map([], |r| r.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            ids.iter().map(|id| read(db, account, id)).collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unsubmitted_forwards_can_cancel_and_recovery_preserves_uncertainty() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        let op = Operation {
            id: "fwd-1".into(),
            account_id: "one".into(),
            kind: "message_forward".into(),
            state: "queued".into(),
            result: serde_json::json!({
                "destination": "wxid_dest",
                "mode": "separate",
                "items": [{"index": 0, "state": "queued"}]
            }),
            created_at: "2026-12-01T00:00:00Z".into(),
            updated_at: "2026-12-01T00:00:00Z".into(),
        };
        let hash = "a".repeat(64);
        let (created, is_new) = store
            .create_message_forward(&op, "fwd-key-1", &hash, b"req", b"rec")
            .unwrap();
        assert!(is_new);
        assert_eq!(created.id, "fwd-1");
        // Identical key + hash replays cleanly.
        let (replay, is_new) = store
            .create_message_forward(&op, "fwd-key-1", &hash, b"req", b"rec")
            .unwrap();
        assert!(!is_new);
        assert_eq!(replay.id, "fwd-1");
        // Different hash conflicts.
        assert_eq!(
            store
                .create_message_forward(&op, "fwd-key-1", &"b".repeat(64), b"req", b"rec")
                .unwrap_err()
                .to_string(),
            "idempotency_conflict"
        );
        // Unsubmitted intent can cancel.
        let cancelled = store.cancel_message_forward("one", "fwd-1").unwrap();
        assert_eq!(cancelled.state, "cancelled");
        assert_eq!(cancelled.result["remoteOutcome"], "not_attempted");

        // Submitted step cannot cancel and recovers to needs_review.
        let op2 = Operation {
            id: "fwd-2".into(),
            ..op
        };
        store
            .create_message_forward(&op2, "fwd-key-2", &hash, b"req", b"rec")
            .unwrap();
        store
            .control("one", |db| {
                db.execute(
                    "UPDATE message_forwards SET phase='submitting' WHERE operation_id='fwd-2'",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store
                .cancel_message_forward("one", "fwd-2")
                .unwrap_err()
                .to_string(),
            "operation_cannot_cancel"
        );
        assert_eq!(store.recover_message_forwards("one").unwrap(), 1);
        let recovered = store.message_forward("one", "fwd-2").unwrap();
        assert_eq!(recovered.phase, "needs_review");
        assert_eq!(recovered.operation.state, "needs_review");
        assert_eq!(recovered.operation.result["remoteOutcome"], "unknown");
    }
}
