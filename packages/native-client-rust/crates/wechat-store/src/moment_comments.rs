//! Daemon-owned Moments comments and their idempotency keys.
//!
//! A comment is an `operations` row of kind `moment_comment` and a
//! `moment_comments` row with the hashed key, the request hash, the comment's
//! phase, its client ID (kept before the comment is sent) and the sealed
//! request. A comment that may have reached WeChat is never sent again: an
//! interrupted submission becomes `needs_review`.
use super::*;
use rusqlite::OptionalExtension;
use wechat_error::codes;

/// The operation kind of a Moments comment.
pub const MOMENT_COMMENT_KIND: &str = "moment_comment";

/// Where a Moments comment stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MomentCommentPhase {
    /// Admitted, not yet handed to WeChat.
    Queued,
    /// Handed to WeChat; the outcome is not known yet.
    Submitting,
    /// WeChat accepted it.
    Succeeded,
    /// It was not sent, or WeChat refused it.
    Failed,
    /// It may have reached WeChat, but the outcome is unknown. It is never
    /// sent again.
    NeedsReview,
}

impl MomentCommentPhase {
    /// The phase's stored name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Submitting => "submitting",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::NeedsReview => "needs_review",
        }
    }
    /// The phase of a stored name.
    pub fn from_name(name: &str) -> Result<Self> {
        Ok(match name {
            "queued" => Self::Queued,
            "submitting" => Self::Submitting,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "needs_review" => Self::NeedsReview,
            _ => bail!(codes::INVALID_MOMENT_COMMENT_TRANSITION),
        })
    }
    /// The operation state shown for this phase.
    pub fn operation_state(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Submitting => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::NeedsReview => "needs_review",
        }
    }
    fn allows(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Queued, Self::Submitting | Self::Failed)
                | (
                    Self::Submitting,
                    Self::Succeeded | Self::Failed | Self::NeedsReview
                )
                | (Self::Succeeded, Self::Succeeded)
        )
    }
}

/// One stored Moments comment.
pub struct StoredMomentComment {
    /// The public operation.
    pub operation: Operation,
    /// Where it stands.
    pub phase: MomentCommentPhase,
    /// The client ID the comment is sent with.
    pub client_id: String,
    /// The sealed request; empty once retention dropped it.
    pub encrypted_request: Vec<u8>,
}

fn read(db: &Connection, account: &str, id: &str) -> Result<StoredMomentComment> {
    let row = db.query_row(
        "SELECT o.kind,o.state,o.result_json,o.created_at,o.updated_at,c.phase,c.client_id,c.encrypted_request \
         FROM operations o JOIN moment_comments c ON o.id=c.operation_id WHERE o.id=?1",
        [id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Vec<u8>>(7)?,
            ))
        },
    );
    let (kind, state, result, created_at, updated_at, phase, client_id, request) =
        crate::retention::expired_if_missing(
            db,
            crate::retention::OPERATION_ID,
            id,
            row.map_err(Into::into),
        )?;
    if kind != MOMENT_COMMENT_KIND {
        bail!(codes::INVALID_MOMENT_COMMENT_TRANSITION);
    }
    Ok(StoredMomentComment {
        operation: Operation {
            id: id.into(),
            account_id: account.into(),
            kind,
            state,
            result: serde_json::from_str(&result)?,
            created_at,
            updated_at,
        },
        phase: MomentCommentPhase::from_name(&phase)?,
        client_id,
        encrypted_request: request,
    })
}

fn write(tx: &rusqlite::Transaction<'_>, op: &Operation) -> Result<()> {
    tx.execute(
        "UPDATE operations SET state=?2,result_json=?3,updated_at=?4 WHERE id=?1 AND kind='moment_comment'",
        params![op.id, op.state, serde_json::to_string(&op.result)?, op.updated_at],
    )?;
    crate::insert_event(tx, &OperationUpdatedEvent::of(op), &op.updated_at)?;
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
    /// One Moments comment by its operation ID.
    pub fn moment_comment(&self, account: &str, id: &str) -> Result<StoredMomentComment> {
        self.control(account, |db| read(db, account, id))
    }

    /// The Moments comment stored under an idempotency key, or `None`. With
    /// `hash`, a comment stored with another request hash is
    /// `idempotency_conflict`; a retired key is `idempotency_key_expired`.
    pub fn moment_comment_by_key(
        &self,
        account: &str,
        key: &str,
        hash: Option<&str>,
    ) -> Result<Option<StoredMomentComment>> {
        let key = key_hash(key)?;
        self.control(account, |db| {
            let row: Option<(String, String)> = db
                .query_row(
                    "SELECT operation_id,request_hash FROM moment_comments WHERE key_hash=?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((id, saved)) = row else {
                return Ok(None);
            };
            if hash.is_some_and(|hash| hash != saved) {
                bail!(codes::IDEMPOTENCY_CONFLICT);
            }
            Ok(Some(read(db, account, &id)?))
        })
    }

    /// The comment IDs that comment jobs on post `moment_id`, other than
    /// `except`, recorded.
    pub fn recorded_moment_comment_ids(
        &self,
        account: &str,
        moment_id: &str,
        except: &str,
    ) -> Result<Vec<String>> {
        self.control(account, |db| {
            // CROSS JOIN forces SQLite to drive from the small `moment_comments`
            // table and seek `operations` by primary key instead of scanning
            // tens of thousands of unrelated `operations` rows.
            let mut query = db.prepare(
                "SELECT json_extract(o.result_json,'$.commentId') FROM moment_comments c \
                 CROSS JOIN operations o ON o.id=c.operation_id WHERE o.id!=?2 \
                 AND json_extract(o.result_json,'$.momentId')=?1 \
                 AND json_extract(o.result_json,'$.commentId') IS NOT NULL",
            )?;
            let rows = query.query_map(params![moment_id, except], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Persist a new queued Moments comment with its key, request hash, client
    /// ID and sealed request, or return the comment already stored under the
    /// key (`false`). The same key with another request hash is
    /// `idempotency_conflict`. Comments are removed 7 days after they were
    /// created, keys included, so a key reused after that starts a new one.
    pub fn create_moment_comment(
        &self,
        op: &Operation,
        key: &str,
        hash: &str,
        client_id: &str,
        request: &[u8],
    ) -> Result<(StoredMomentComment, bool)> {
        let key = key_hash(key)?;
        if op.kind != MOMENT_COMMENT_KIND
            || op.state != MomentCommentPhase::Queued.operation_state()
            || hash.len() != 64
            || client_id.is_empty()
            || request.is_empty()
        {
            bail!(codes::INVALID_MOMENT_COMMENT_TRANSITION);
        }
        self.control(&op.account_id, |db| {
            let tx = db.transaction()?;
            let prior: Option<(String, String)> = tx
                .query_row(
                    "SELECT operation_id,request_hash FROM moment_comments WHERE key_hash=?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((id, saved)) = prior {
                if saved != hash {
                    bail!(codes::IDEMPOTENCY_CONFLICT);
                }
                return Ok((read(&tx, &op.account_id, &id)?, false));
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
                "INSERT INTO moment_comments(operation_id,key_hash,request_hash,phase,client_id,encrypted_request) \
                 VALUES(?1,?2,?3,'queued',?4,?5)",
                params![op.id, key, hash, client_id, request],
            )?;
            write(&tx, op)?;
            let stored = read(&tx, &op.account_id, &op.id)?;
            tx.commit()?;
            Ok((stored, true))
        })
    }

    /// Mark a queued comment as handed to WeChat, only while the account's
    /// authorization is the one the caller checked (`expected` sealed state,
    /// `epoch` logout epoch, `owner` daemon generation). Returns `false` when
    /// the comment is no longer queued.
    pub fn begin_moment_comment(
        &self,
        account: &str,
        id: &str,
        expected: &[u8],
        epoch: Option<&[u8]>,
        owner: &str,
    ) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let record = read(&tx, account, id)?;
            if record.phase != MomentCommentPhase::Queued {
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
            op.state = MomentCommentPhase::Submitting.operation_state().into();
            op.result["remoteOutcome"] = serde_json::json!("unknown");
            op.updated_at = chrono::Utc::now().to_rfc3339();
            tx.execute(
                "UPDATE moment_comments SET phase='submitting' WHERE operation_id=?1",
                [id],
            )?;
            write(&tx, &op)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Move a comment to `phase` with the operation `op` (its state is set
    /// from the phase). Only forward moves are allowed: queued to submitting
    /// or failed, submitting to succeeded, failed or needs review. A succeeded
    /// comment may be written again as succeeded, to fill in its result.
    pub fn finish_moment_comment(
        &self,
        op: &Operation,
        phase: MomentCommentPhase,
    ) -> Result<Operation> {
        self.control(&op.account_id, |db| {
            let tx = db.transaction()?;
            let prior = read(&tx, &op.account_id, &op.id)?;
            if !prior.phase.allows(phase) {
                bail!(codes::INVALID_MOMENT_COMMENT_TRANSITION);
            }
            let mut op = op.clone();
            op.state = phase.operation_state().into();
            op.updated_at = chrono::Utc::now().to_rfc3339();
            tx.execute(
                "UPDATE moment_comments SET phase=?2 WHERE operation_id=?1",
                params![op.id, phase.name()],
            )?;
            write(&tx, &op)?;
            tx.commit()?;
            Ok(op)
        })
    }

    /// After a restart: a comment never handed to WeChat fails as not
    /// attempted, and one that was handed over needs review; neither is sent.
    pub fn recover_moment_comments(&self, account: &str) -> Result<usize> {
        let ids: Vec<String> = self.control(account, |db| {
            let mut q = db.prepare(
                "SELECT operation_id FROM moment_comments WHERE phase IN ('queued','submitting')",
            )?;
            let rows = q.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        for id in &ids {
            let record = self.moment_comment(account, id)?;
            let mut op = record.operation;
            let (phase, outcome) = match record.phase {
                MomentCommentPhase::Queued => (MomentCommentPhase::Failed, "not_attempted"),
                _ => (MomentCommentPhase::NeedsReview, "unknown"),
            };
            op.result["remoteOutcome"] = serde_json::json!(outcome);
            op.result["code"] = serde_json::json!(codes::OPERATION_INTERRUPTED.as_str());
            self.finish_moment_comment(&op, phase)?;
        }
        Ok(ids.len())
    }

    /// Move a comment still marked as handed to WeChat to needs review, with
    /// the outcome unknown and `code`. Used when its outcome could not be
    /// recorded; any other phase is left as it is. Returns whether it moved.
    pub fn interrupt_moment_comment(&self, account: &str, id: &str, code: &str) -> Result<bool> {
        let record = self.moment_comment(account, id)?;
        if record.phase != MomentCommentPhase::Submitting {
            return Ok(false);
        }
        let mut op = record.operation;
        op.result["remoteOutcome"] = serde_json::json!("unknown");
        op.result["code"] = serde_json::json!(code);
        self.finish_moment_comment(&op, MomentCommentPhase::NeedsReview)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(id: &str) -> Operation {
        Operation {
            id: id.into(),
            account_id: "one".into(),
            kind: MOMENT_COMMENT_KIND.into(),
            state: "queued".into(),
            result: serde_json::json!({"momentId":"1"}),
            created_at: "2026-12-08T00:00:00Z".into(),
            updated_at: "2026-12-08T00:00:00Z".into(),
        }
    }

    #[test]
    fn a_key_returns_its_comment_and_another_body_conflicts() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        let hash = "a".repeat(64);
        let (created, fresh) = store
            .create_moment_comment(&op("c1"), "key", &hash, "sns_comment:1_2_0", b"sealed")
            .unwrap();
        assert!(fresh);
        assert_eq!(created.client_id, "sns_comment:1_2_0");
        // The same key returns the same comment, with the client ID it was
        // given first.
        let (again, fresh) = store
            .create_moment_comment(&op("c2"), "key", &hash, "sns_comment:1_3_1", b"sealed")
            .unwrap();
        assert!(!fresh);
        assert_eq!(
            (again.operation.id.as_str(), again.client_id.as_str()),
            ("c1", "sns_comment:1_2_0")
        );
        let error = store
            .create_moment_comment(&op("c3"), "key", &"b".repeat(64), "sns_comment:1_4_2", b"x")
            .err()
            .unwrap();
        assert!(codes::IDEMPOTENCY_CONFLICT.is(&error));
        let found = store
            .moment_comment_by_key("one", "key", Some(&hash))
            .unwrap()
            .unwrap();
        assert_eq!(found.operation.id, "c1");
        let error = store
            .moment_comment_by_key("one", "key", Some(&"b".repeat(64)))
            .err()
            .unwrap();
        assert!(codes::IDEMPOTENCY_CONFLICT.is(&error));
        assert!(store
            .moment_comment_by_key("one", "other", None)
            .unwrap()
            .is_none());
    }

    #[test]
    fn an_interrupted_submission_needs_review_and_is_never_requeued() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("data")).unwrap();
        store.create_account("one").unwrap();
        let hash = "a".repeat(64);
        for (id, key) in [("queued", "k1"), ("sent", "k2")] {
            store
                .create_moment_comment(&op(id), key, &hash, "sns_comment:1_2_0", b"sealed")
                .unwrap();
        }
        // Submission without the account's authorization is refused.
        let error = store
            .begin_moment_comment("one", "sent", b"state", None, "owner")
            .unwrap_err();
        assert!(codes::AUTHORIZATION_GENERATION_CHANGED.is(&error));
        store
            .control("one", |db| {
                db.execute(
                    "UPDATE moment_comments SET phase='submitting' WHERE operation_id='sent'",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.recover_moment_comments("one").unwrap(), 2);
        let queued = store.moment_comment("one", "queued").unwrap();
        assert_eq!(queued.phase, MomentCommentPhase::Failed);
        assert_eq!(queued.operation.result["remoteOutcome"], "not_attempted");
        let sent = store.moment_comment("one", "sent").unwrap();
        assert_eq!(sent.phase, MomentCommentPhase::NeedsReview);
        assert_eq!(sent.operation.state, "needs_review");
        assert_eq!(sent.operation.result["remoteOutcome"], "unknown");
        // Neither can be submitted again.
        assert!(!store
            .begin_moment_comment("one", "sent", b"state", None, "owner")
            .unwrap());
        let error = store
            .finish_moment_comment(&sent.operation, MomentCommentPhase::Succeeded)
            .unwrap_err();
        assert!(codes::INVALID_MOMENT_COMMENT_TRANSITION.is(&error));
        assert_eq!(store.recover_moment_comments("one").unwrap(), 0);
        // Only a comment marked as handed over can be interrupted.
        assert!(!store
            .interrupt_moment_comment("one", "sent", "submission_outcome_unknown")
            .unwrap());
    }
}
