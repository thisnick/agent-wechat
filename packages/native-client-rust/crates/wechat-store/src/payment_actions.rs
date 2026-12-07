//! One-attempt actions on received transfers. Each action is submitted at most
//! once and never resent. A transfer has one claim at a time: it is released
//! only when the service refused the action or nothing was sent, so a lost
//! reply holds the transfer until someone reviews it.
use super::*;
use rusqlite::OptionalExtension;
use wechat_error::codes;

/// The operation kind of a transfer action.
pub const TRANSFER_ACTION: &str = "transfer_action";

/// Where a transfer action is in its single attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentPhase {
    /// Admitted, not yet sent.
    Queued,
    /// Claimed for its one submission; the outcome is unknown until a reply.
    Submitting,
    /// The service carried it out.
    Succeeded,
    /// The service refused it, or it was never sent.
    Failed,
    /// It may or may not have been carried out; it is never resent.
    NeedsReview,
}

impl PaymentPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Submitting => "submitting",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::NeedsReview => "needs_review",
        }
    }
    fn parse(value: &str) -> Result<Self> {
        Ok(match value {
            "queued" => Self::Queued,
            "submitting" => Self::Submitting,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "needs_review" => Self::NeedsReview,
            _ => bail!(codes::INVALID_TRANSFER_ACTION_TRANSITION),
        })
    }
    /// Whether moving from `self` to `next` is allowed. A needs-review action
    /// settles only from later evidence, such as a status query.
    fn allows(self, next: Self) -> bool {
        use PaymentPhase::*;
        match self {
            Queued => matches!(next, Failed | Succeeded),
            Submitting => matches!(next, Succeeded | Failed | NeedsReview),
            NeedsReview => matches!(next, NeedsReview | Succeeded | Failed),
            Succeeded => next == Succeeded,
            Failed => next == Failed,
        }
    }
}

/// One transfer action and its sealed request.
pub struct StoredPaymentAction {
    /// Public operation status and outcome.
    pub operation: Operation,
    /// Where the single attempt is.
    pub phase: PaymentPhase,
    /// The sealed attempt, emptied by retention once settled.
    pub encrypted_request: Vec<u8>,
}

fn read(db: &Connection, account: &str, id: &str) -> Result<StoredPaymentAction> {
    let (kind, state, result, created_at, updated_at, phase, encrypted_request): (
        String,
        String,
        String,
        String,
        String,
        String,
        Vec<u8>,
    ) = db.query_row(
        "SELECT o.kind,o.state,o.result_json,o.created_at,o.updated_at,p.phase,p.encrypted_request
         FROM operations o JOIN payment_actions p ON p.operation_id=o.id WHERE o.id=?1",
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
            ))
        },
    )?;
    if kind != TRANSFER_ACTION {
        bail!(codes::TRANSFER_OPERATION_IDENTITY_CONFLICT);
    }
    Ok(StoredPaymentAction {
        operation: Operation {
            id: id.into(),
            account_id: account.into(),
            kind,
            state,
            result: serde_json::from_str(&result)?,
            created_at,
            updated_at,
        },
        phase: PaymentPhase::parse(&phase)?,
        encrypted_request,
    })
}
fn event(tx: &rusqlite::Transaction<'_>, op: &Operation) -> Result<()> {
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
fn write(tx: &rusqlite::Transaction<'_>, op: &Operation) -> Result<()> {
    tx.execute(
        "UPDATE operations SET state=?2,result_json=?3,updated_at=?4 WHERE id=?1",
        params![
            op.id,
            op.state,
            serde_json::to_string(&op.result)?,
            op.updated_at
        ],
    )?;
    event(tx, op)
}
fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 200 && !key.chars().any(char::is_control)
}
/// The key's operation, or None. A key reused for another request conflicts.
fn by_key(
    db: &Connection,
    account: &str,
    key: &str,
    request_hash: &str,
) -> Result<Option<StoredPaymentAction>> {
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT operation_id,request_hash FROM payment_actions WHERE key_hash=?1",
            [digest(key)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, hash)) = row else {
        crate::retention::ensure_key_live(db, crate::retention::PAYMENT_KEY, &digest(key))?;
        return Ok(None);
    };
    if hash != request_hash {
        bail!(codes::IDEMPOTENCY_CONFLICT);
    }
    Ok(Some(read(db, account, &id)?))
}

impl Store {
    /// The operation an idempotency key started, if any.
    pub fn payment_action_by_key(
        &self,
        account: &str,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<StoredPaymentAction>> {
        if !valid_key(key) || !valid_hash(request_hash) {
            bail!(codes::INVALID_TRANSFER_ACTION_REQUEST);
        }
        self.control(account, |db| by_key(db, account, key, request_hash))
    }

    /// Admit an action. An action already holding the transfer conflicts; a
    /// replayed key returns its operation. Returns the record and whether it
    /// was created. An operation admitted already settled (`failed`) holds no
    /// claim.
    pub fn create_payment_action(
        &self,
        op: &Operation,
        key: &str,
        request_hash: &str,
        target_key: &str,
        encrypted: &[u8],
    ) -> Result<(StoredPaymentAction, bool)> {
        let phase = match op.state.as_str() {
            "queued" => PaymentPhase::Queued,
            "failed" => PaymentPhase::Failed,
            _ => bail!(codes::INVALID_TRANSFER_ACTION_REQUEST),
        };
        if op.kind != TRANSFER_ACTION
            || !valid_key(key)
            || ![request_hash, target_key].into_iter().all(valid_hash)
            || encrypted.is_empty()
            || encrypted.len() > 64 * 1024
        {
            bail!(codes::INVALID_TRANSFER_ACTION_REQUEST);
        }
        self.control(&op.account_id, |db| {
            let tx = db.transaction()?;
            if let Some(prior) = by_key(&tx, &op.account_id, key, request_hash)? {
                return Ok((prior, false));
            }
            let claim = (phase == PaymentPhase::Queued).then_some(target_key);
            if claim.is_some() {
                let held: Option<String> = tx
                    .query_row(
                        "SELECT operation_id FROM payment_actions WHERE target_key=?1",
                        [target_key],
                        |r| r.get(0),
                    )
                    .optional()?;
                if held.is_some() {
                    bail!(codes::TRANSFER_ACTION_CONFLICT);
                }
            }
            tx.execute(
                "INSERT INTO operations(id,kind,state,result_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6)",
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
                "INSERT INTO payment_actions(operation_id,key_hash,request_hash,target_key,phase,encrypted_request) VALUES(?1,?2,?3,?4,?5,?6)",
                params![op.id, digest(key), request_hash, claim, phase.as_str(), encrypted],
            )?;
            event(&tx, op)?;
            let record = read(&tx, &op.account_id, &op.id)?;
            tx.commit()?;
            Ok((record, true))
        })
    }

    /// Read one operation on its owning account.
    pub fn payment_action(&self, account: &str, id: &str) -> Result<StoredPaymentAction> {
        self.control(account, |db| read(db, account, id))
    }

    /// Claim a queued action for its one submission. This transaction is the
    /// network admission boundary; the caller holds the account mutation
    /// guard, and an independently committed logout still wins.
    pub fn claim_payment_action(
        &self,
        account: &str,
        id: &str,
        expected_state: &[u8],
        epoch: Option<&[u8]>,
        owner: &str,
    ) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let record = read(&tx, account, id)?;
            if record.phase != PaymentPhase::Queued {
                return Ok(false);
            }
            crate::outgoing_recall::authorization_current(&tx, expected_state, epoch, owner)?;
            let mut op = record.operation;
            op.state = "running".into();
            op.updated_at = chrono::Utc::now().to_rfc3339();
            op.result["remoteOutcome"] = serde_json::json!("unknown");
            tx.execute(
                "UPDATE payment_actions SET phase='submitting' WHERE operation_id=?1",
                [id],
            )?;
            write(&tx, &op)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Save progress. Moving to `failed` with `release` frees the transfer
    /// for another action; only a refusal or an unsent action may release it.
    pub fn save_payment_action_progress(
        &self,
        op: &Operation,
        phase: PaymentPhase,
        release: bool,
    ) -> Result<()> {
        if release && phase != PaymentPhase::Failed {
            bail!(codes::INVALID_TRANSFER_ACTION_TRANSITION);
        }
        self.control(&op.account_id, |db| {
            let tx = db.transaction()?;
            let prior = read(&tx, &op.account_id, &op.id)?;
            if op.kind != prior.operation.kind
                || ["messageId", "transferId", "action"]
                    .into_iter()
                    .any(|key| op.result[key] != prior.operation.result[key])
            {
                bail!(codes::TRANSFER_OPERATION_IDENTITY_CONFLICT);
            }
            if !prior.phase.allows(phase) {
                bail!(codes::INVALID_TRANSFER_ACTION_TRANSITION);
            }
            tx.execute(
                "UPDATE payment_actions SET phase=?2,target_key=CASE WHEN ?3 THEN NULL ELSE target_key END WHERE operation_id=?1",
                params![op.id, phase.as_str(), release],
            )?;
            write(&tx, op)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// After a restart, never resume a submission: an unsent action fails and
    /// frees its transfer, and one that may have been sent needs review.
    pub fn recover_payment_actions(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let ids = {
                let mut query = tx.prepare(
                    "SELECT operation_id FROM payment_actions WHERE phase IN ('queued','submitting')",
                )?;
                let rows = query.query_map([], |r| r.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for id in &ids {
                let record = read(&tx, account, id)?;
                let mut op = record.operation;
                let unsent = record.phase == PaymentPhase::Queued;
                let phase = if unsent {
                    op.state = "failed".into();
                    op.result["status"] = serde_json::json!("unavailable");
                    op.result["remoteOutcome"] = serde_json::json!("not_attempted");
                    PaymentPhase::Failed
                } else {
                    op.state = "needs_review".into();
                    op.result["status"] = serde_json::json!("needs_review");
                    op.result["remoteOutcome"] = serde_json::json!("unknown");
                    PaymentPhase::NeedsReview
                };
                op.result["code"] = serde_json::json!("operation_interrupted");
                op.updated_at = chrono::Utc::now().to_rfc3339();
                tx.execute(
                    "UPDATE payment_actions SET phase=?2,target_key=CASE WHEN ?3 THEN NULL ELSE target_key END WHERE operation_id=?1",
                    params![id, phase.as_str(), unsent],
                )?;
                write(&tx, &op)?;
            }
            tx.commit()?;
            Ok(ids.len())
        })
    }
}

#[cfg(test)]
#[path = "payment_actions_tests.rs"]
mod tests;
