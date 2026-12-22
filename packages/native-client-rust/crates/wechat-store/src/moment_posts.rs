//! Daemon-owned Moments posts and their idempotency keys.
//!
//! A post is an `operations` row of kind `moment_post` and a `moment_posts`
//! row with the hashed key, the request hash, the job's phase, its client ID
//! (fixed before anything is sent) and the sealed plan: the request, the
//! prepared media and each upload's result. `in_flight` is set, with the
//! account's authorization checked, right before an upload or the post
//! request is handed to transport, and cleared when its outcome is recorded.
//!
//! Nothing that may have reached WeChat is sent again. After a restart a job
//! with a request in flight, or in the posting phase, needs review; one that
//! sent nothing, or only finished uploads, fails as not posted.
//!
//! This is the pending record of a post: the official client keeps its own
//! in `SnsPublishTask`, which this daemon does not write, because a row there
//! would be work its composer picks up after a handoff.
use super::*;
use rusqlite::OptionalExtension;
use ts_rs::TS;
use wechat_error::codes;

/// The operation kind of a Moments post.
pub const MOMENT_POST_KIND: &str = "moment_post";

/// Where a Moments post job stands.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MomentPostPhase {
    /// Admitted; nothing has been sent.
    #[default]
    Pending,
    /// Uploading the photos or video.
    Uploading,
    /// The post request was handed to WeChat; the outcome is not known yet.
    Posting,
    /// WeChat accepted the post; `momentId` is its ID.
    Done,
    /// Nothing was posted: the job stopped before the post request, or WeChat
    /// refused it.
    Failed,
    /// WeChat may have the post or one of its uploads, but the outcome is
    /// unknown. Nothing is sent again; check the album before posting again.
    NeedsReview,
}

impl MomentPostPhase {
    /// The phase's stored name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Uploading => "uploading",
            Self::Posting => "posting",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::NeedsReview => "needs_review",
        }
    }

    /// The phase of a stored name.
    pub fn from_name(name: &str) -> Result<Self> {
        Ok(match name {
            "pending" => Self::Pending,
            "uploading" => Self::Uploading,
            "posting" => Self::Posting,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "needs_review" => Self::NeedsReview,
            _ => bail!(codes::INVALID_MOMENT_POST_TRANSITION),
        })
    }

    /// The operation state shown for this phase.
    pub fn state(self) -> MomentPostState {
        match self {
            Self::Pending => MomentPostState::Queued,
            Self::Uploading | Self::Posting => MomentPostState::Running,
            Self::Done => MomentPostState::Succeeded,
            Self::Failed => MomentPostState::Failed,
            Self::NeedsReview => MomentPostState::NeedsReview,
        }
    }

    /// Whether the job has ended.
    pub fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::NeedsReview)
    }

    fn allows(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Pending,
                Self::Uploading | Self::Posting | Self::Failed
            ) | (
                Self::Uploading,
                Self::Uploading | Self::Posting | Self::Failed | Self::NeedsReview
            ) | (Self::Posting, Self::Done | Self::Failed | Self::NeedsReview)
        )
    }
}

/// The operation state of a Moments post job (`state` of its operation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MomentPostState {
    /// Admitted, not started.
    Queued,
    /// Uploading or posting.
    Running,
    /// Posted.
    Succeeded,
    /// Not posted.
    Failed,
    /// The outcome is unknown.
    NeedsReview,
    /// An unknown outcome that was kept for review long enough; its sealed
    /// request was dropped.
    Expired,
}

impl MomentPostState {
    /// The state's stored name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::NeedsReview => "needs_review",
            Self::Expired => "expired",
        }
    }

    /// The state with this stored name.
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Queued,
            Self::Running,
            Self::Succeeded,
            Self::Failed,
            Self::NeedsReview,
            Self::Expired,
        ]
        .into_iter()
        .find(|state| state.name() == name)
    }
}

/// Whether WeChat may have the post.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MomentPostOutcome {
    /// The post request was not sent.
    #[default]
    NotAttempted,
    /// WeChat refused an upload or the post.
    Rejected,
    /// The post request, or an upload, was sent and its outcome is unknown.
    Unknown,
    /// WeChat accepted the post.
    Accepted,
}

/// What a Moments post job reports (`result` of its operation).
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct MomentPostResult {
    /// Where the job stands.
    pub phase: MomentPostPhase,
    /// The new post's ID, an unsigned 64-bit number in decimal, once WeChat
    /// accepted it.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moment_id: Option<String>,
    /// Photos or video uploaded so far.
    pub uploaded: u32,
    /// Photos or video the post holds.
    pub media: u32,
    /// Whether WeChat may have the post.
    pub remote_outcome: MomentPostOutcome,
    /// Why the job failed or needs review.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// WeChat's result code when it refused the post.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_code: Option<i32>,
    /// Why the profile could not be updated after WeChat accepted the post;
    /// the next feed read updates it.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_error: Option<String>,
    /// True once an unknown outcome expired from review.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_expired: Option<bool>,
}

/// A Moments post job as the API returns it: its operation, typed.
#[derive(Clone, Debug, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MomentPostJob {
    /// Operation ID; `GET /account-operations/{id}` reads the job again.
    pub id: String,
    /// The account posting.
    pub account_id: String,
    /// Always `moment_post`.
    pub kind: String,
    /// Where the job stands.
    pub state: MomentPostState,
    /// What it reports.
    pub result: MomentPostResult,
    /// When it was created, as an RFC 3339 time.
    pub created_at: String,
    /// When it last changed, as an RFC 3339 time.
    pub updated_at: String,
}

/// One stored Moments post job.
pub struct StoredMomentPost {
    /// The operation.
    pub operation: Operation,
    /// The operation's result, typed.
    pub result: MomentPostResult,
    /// Where it stands.
    pub phase: MomentPostPhase,
    /// Whether an upload or the post request was handed over and its outcome
    /// is not recorded yet.
    pub in_flight: bool,
    /// The post's client ID.
    pub client_id: String,
    /// The sealed plan; empty once retention dropped it.
    pub encrypted_request: Vec<u8>,
}

impl StoredMomentPost {
    /// The job as the API returns it.
    pub fn job(&self) -> Result<MomentPostJob> {
        // Retention marks an expired review on the operation only.
        let state = match MomentPostState::from_name(&self.operation.state) {
            Some(MomentPostState::Expired) => MomentPostState::Expired,
            _ => self.phase.state(),
        };
        Ok(MomentPostJob {
            id: self.operation.id.clone(),
            account_id: self.operation.account_id.clone(),
            kind: self.operation.kind.clone(),
            state,
            result: self.result.clone(),
            created_at: self.operation.created_at.clone(),
            updated_at: self.operation.updated_at.clone(),
        })
    }
}

fn read(db: &Connection, account: &str, id: &str) -> Result<StoredMomentPost> {
    let row = db.query_row(
        "SELECT o.kind,o.state,o.result_json,o.created_at,o.updated_at,m.phase,m.in_flight,m.client_id,m.encrypted_request \
         FROM operations o JOIN moment_posts m ON o.id=m.operation_id WHERE o.id=?1",
        [id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, Vec<u8>>(8)?,
            ))
        },
    );
    let (kind, state, result, created_at, updated_at, phase, in_flight, client_id, request) =
        crate::retention::expired_if_missing(
            db,
            crate::retention::OPERATION_ID,
            id,
            row.map_err(Into::into),
        )?;
    if kind != MOMENT_POST_KIND {
        bail!(codes::INVALID_MOMENT_POST_TRANSITION);
    }
    let typed: MomentPostResult = serde_json::from_str(&result)?;
    Ok(StoredMomentPost {
        operation: Operation {
            id: id.into(),
            account_id: account.into(),
            kind,
            state,
            result: serde_json::from_str(&result)?,
            created_at,
            updated_at,
        },
        result: typed,
        phase: MomentPostPhase::from_name(&phase)?,
        in_flight: in_flight != 0,
        client_id,
        encrypted_request: request,
    })
}

/// Write the job's phase, flight flag and result, and announce the change.
fn write(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    phase: MomentPostPhase,
    in_flight: bool,
    result: &MomentPostResult,
) -> Result<()> {
    let state = phase.state().name();
    let stamp = chrono::Utc::now().to_rfc3339();
    tx.execute(
        "UPDATE moment_posts SET phase=?2,in_flight=?3 WHERE operation_id=?1",
        params![id, phase.name(), i64::from(in_flight)],
    )?;
    tx.execute(
        "UPDATE operations SET state=?2,result_json=?3,updated_at=?4 WHERE id=?1 AND kind='moment_post'",
        params![id, state, serde_json::to_string(result)?, stamp],
    )?;
    let event = OperationUpdatedEvent::new(id, MOMENT_POST_KIND, state);
    crate::insert_event(tx, &event, &stamp)?;
    crate::trim_events(tx)?;
    Ok(())
}

fn key_hash(key: &str) -> Result<String> {
    if key.is_empty() || key.len() > 200 || key.chars().any(char::is_control) {
        bail!(codes::INVALID_IDEMPOTENCY_KEY);
    }
    Ok(format!("{:x}", Sha256::digest(key.as_bytes())))
}

/// The account's authorization is still the one the caller checked.
fn check_authorization(
    tx: &rusqlite::Transaction<'_>,
    expected: &[u8],
    epoch: Option<&[u8]>,
    owner: &str,
) -> Result<()> {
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
        || value("saved-login-accepted-state-generation")?.as_deref() != Some(generation.as_bytes())
        || value("logout-epoch")?.as_deref() != epoch
    {
        bail!(codes::AUTHORIZATION_GENERATION_CHANGED);
    }
    Ok(())
}

/// The account authorization a step is fenced on: the sealed account state,
/// the logout epoch and the daemon generation that checked them.
pub struct MomentPostFence<'a> {
    /// The sealed account state the caller read.
    pub expected: &'a [u8],
    /// The logout epoch the caller read.
    pub epoch: Option<&'a [u8]>,
    /// The daemon generation.
    pub owner: &'a str,
}

/// Validate and apply a terminal transition on `moment_posts` and `operations`
/// within `tx`, returning the updated record and whether this call performed
/// the initial transition into [`MomentPostPhase::Done`].
fn finish_moment_post_tx(
    tx: &rusqlite::Transaction<'_>,
    account: &str,
    id: &str,
    result: &MomentPostResult,
) -> Result<(StoredMomentPost, bool)> {
    let prior = read(tx, account, id)?;
    let note = prior.phase == MomentPostPhase::Done
        && result.phase == MomentPostPhase::Done
        && result.moment_id == prior.result.moment_id;
    if !result.phase.finished() || !(note || prior.phase.allows(result.phase)) {
        bail!(codes::INVALID_MOMENT_POST_TRANSITION);
    }
    write(tx, id, result.phase, false, result)?;
    let stored = read(tx, account, id)?;
    let transitioned_to_done =
        prior.phase != MomentPostPhase::Done && result.phase == MomentPostPhase::Done;
    Ok((stored, transitioned_to_done))
}

impl Store {
    /// One Moments post job by its operation ID.
    pub fn moment_post(&self, account: &str, id: &str) -> Result<StoredMomentPost> {
        self.control(account, |db| read(db, account, id))
    }

    /// The uploads each post job names, and whether they may be released: the
    /// job finished (done or failed) or its review expired at least
    /// `settled_seconds` ago. An expired review counts as finished, as it does
    /// for sends. An unfinished job, or one finished more recently, still
    /// needs them.
    pub fn moment_post_sources_for_release(
        &self,
        account: &str,
        settled_seconds: i64,
    ) -> Result<Vec<(String, bool)>> {
        anyhow::ensure!(settled_seconds >= 0, codes::INVALID_LIMIT);
        let before = (chrono::Utc::now() - chrono::Duration::seconds(settled_seconds)).to_rfc3339();
        let rows: Vec<(String, bool)> = self.control(account, |db| {
            let mut query = db.prepare(
                "SELECT m.source_ids,((m.phase IN ('done','failed') OR o.state='expired') \
                 AND o.updated_at<=?1) FROM moment_posts m JOIN operations o ON o.id=m.operation_id",
            )?;
            let rows = query.query_map([&before], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut out = Vec::new();
        for (ids, finished) in rows {
            let ids: Vec<String> = serde_json::from_str(&ids)?;
            out.extend(ids.into_iter().map(|id| (id, finished)));
        }
        Ok(out)
    }

    /// Whether a stored job already uses this CGI 209 client ID.
    pub fn moment_post_client_id_used(&self, account: &str, client_id: &str) -> Result<bool> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM moment_posts WHERE client_id=?1)",
                [client_id],
                |r| r.get(0),
            )?)
        })
    }

    /// The job stored under `key`, or `None`. The same key with another
    /// request hash is `idempotency_conflict`; a retired key is
    /// `idempotency_key_expired`.
    pub fn moment_post_by_key(
        &self,
        account: &str,
        key: &str,
        hash: &str,
    ) -> Result<Option<StoredMomentPost>> {
        let key = key_hash(key)?;
        self.control(account, |db| {
            let row: Option<(String, String)> = db
                .query_row(
                    "SELECT operation_id,request_hash FROM moment_posts WHERE key_hash=?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((id, saved)) = row else {
                crate::retention::ensure_key_live(db, crate::retention::MOMENT_POST_KEY, &key)?;
                return Ok(None);
            };
            if saved != hash {
                bail!(codes::IDEMPOTENCY_CONFLICT);
            }
            Ok(Some(read(db, account, &id)?))
        })
    }

    /// Persist a new pending Moments post with its key, request hash, client
    /// ID and sealed plan, or return the job already stored under the key
    /// (`false`). The same key with another request hash is
    /// `idempotency_conflict`; a retired key is `idempotency_key_expired`.
    pub fn create_moment_post(
        &self,
        op: &Operation,
        key: &str,
        hash: &str,
        client_id: &str,
        sources: &[String],
        request: &[u8],
    ) -> Result<(StoredMomentPost, bool)> {
        let key = key_hash(key)?;
        if op.kind != MOMENT_POST_KIND
            || op.state != MomentPostState::Queued.name()
            || hash.len() != 64
            || client_id.is_empty()
            || request.is_empty()
        {
            bail!(codes::INVALID_MOMENT_POST_TRANSITION);
        }
        self.control(&op.account_id, |db| {
            let tx = db.transaction()?;
            let prior: Option<(String, String)> = tx
                .query_row(
                    "SELECT operation_id,request_hash FROM moment_posts WHERE key_hash=?1",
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
            crate::retention::ensure_key_live(&tx, crate::retention::MOMENT_POST_KEY, &key)?;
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
                "INSERT INTO moment_posts(operation_id,key_hash,request_hash,phase,in_flight,client_id,source_ids,encrypted_request) \
                 VALUES(?1,?2,?3,'pending',0,?4,?5,?6)",
                params![op.id, key, hash, client_id, serde_json::to_string(sources)?, request],
            )?;
            crate::insert_event(&tx, &OperationUpdatedEvent::of(op), &op.updated_at)?;
            crate::trim_events(&tx)?;
            let stored = read(&tx, &op.account_id, &op.id)?;
            tx.commit()?;
            Ok((stored, true))
        })
    }

    /// Mark the next upload, or the post request, as handed to WeChat: the
    /// job moves to `phase` (uploading or posting) with a request in flight,
    /// only while the account's authorization is the one `fence` names.
    /// Returns `false`, and changes nothing, when the job has a request in
    /// flight or cannot move to `phase`.
    pub fn begin_moment_post_step(
        &self,
        account: &str,
        id: &str,
        phase: MomentPostPhase,
        fence: &MomentPostFence<'_>,
    ) -> Result<bool> {
        if !matches!(phase, MomentPostPhase::Uploading | MomentPostPhase::Posting) {
            bail!(codes::INVALID_MOMENT_POST_TRANSITION);
        }
        self.control(account, |db| {
            let tx = db.transaction()?;
            let record = read(&tx, account, id)?;
            if record.in_flight || !record.phase.allows(phase) {
                return Ok(false);
            }
            check_authorization(&tx, fence.expected, fence.epoch, fence.owner)?;
            let mut result = record.result;
            result.phase = phase;
            result.remote_outcome = MomentPostOutcome::Unknown;
            write(&tx, id, phase, true, &result)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Record a finished upload: the sealed plan with its result, and the
    /// count of uploads done. The job must be uploading with a request in
    /// flight.
    pub fn record_moment_post_upload(
        &self,
        account: &str,
        id: &str,
        request: &[u8],
        uploaded: u32,
    ) -> Result<()> {
        if request.is_empty() {
            bail!(codes::INVALID_MOMENT_POST_TRANSITION);
        }
        self.control(account, |db| {
            let tx = db.transaction()?;
            let record = read(&tx, account, id)?;
            if record.phase != MomentPostPhase::Uploading || !record.in_flight {
                bail!(codes::INVALID_MOMENT_POST_TRANSITION);
            }
            tx.execute(
                "UPDATE moment_posts SET encrypted_request=?2 WHERE operation_id=?1",
                params![id, request],
            )?;
            let mut result = record.result;
            result.uploaded = uploaded;
            result.remote_outcome = MomentPostOutcome::NotAttempted;
            write(&tx, id, MomentPostPhase::Uploading, false, &result)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// End a job: move it to `result.phase` (done, failed or needs review)
    /// with this result. Only forward moves are allowed; a done job may only
    /// gain a `profileError`.
    pub fn finish_moment_post(
        &self,
        account: &str,
        id: &str,
        result: &MomentPostResult,
    ) -> Result<MomentPostJob> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let (stored, _) = finish_moment_post_tx(&tx, account, id, result)?;
            tx.commit()?;
            stored.job()
        })
    }

    /// End a job and, when it transitions into [`MomentPostPhase::Done`] for
    /// the first time, atomically append a once-only event under
    /// `event:{event_key}` in the same transaction. Follow-up `Done -> Done`
    /// calls (such as recording `profileError`) do not emit the event.
    pub fn finish_moment_post_and_announce(
        &self,
        account: &str,
        id: &str,
        result: &MomentPostResult,
        event_key: &str,
        event: &impl EventData,
    ) -> Result<MomentPostJob> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let (stored, transitioned_to_done) = finish_moment_post_tx(&tx, account, id, result)?;
            if transitioned_to_done {
                crate::event_receipts::append_once(&tx, event_key, event)?;
            }
            tx.commit()?;
            stored.job()
        })
    }

    /// Unfinished jobs, oldest first.
    pub fn unfinished_moment_posts(&self, account: &str) -> Result<Vec<String>> {
        self.control(account, |db| {
            let mut query = db.prepare(
                "SELECT m.operation_id FROM moment_posts m JOIN operations o ON o.id=m.operation_id \
                 WHERE m.phase IN ('pending','uploading','posting') ORDER BY o.created_at,o.id",
            )?;
            let rows = query.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// After a restart, end every unfinished job without sending anything: a
    /// job with a request in flight, or in the posting phase, needs review
    /// (its outcome is unknown); any other was not posted and fails.
    pub fn recover_moment_posts(&self, account: &str) -> Result<usize> {
        let ids = self.unfinished_moment_posts(account)?;
        for id in &ids {
            let record = self.moment_post(account, id)?;
            let mut result = record.result.clone();
            let uncertain = record.in_flight || record.phase == MomentPostPhase::Posting;
            result.code = Some(codes::MOMENT_POST_INTERRUPTED.as_str().to_owned());
            if uncertain {
                result.phase = MomentPostPhase::NeedsReview;
                result.remote_outcome = MomentPostOutcome::Unknown;
            } else {
                result.phase = MomentPostPhase::Failed;
                result.remote_outcome = MomentPostOutcome::NotAttempted;
            }
            self.control(account, |db| {
                let tx = db.transaction()?;
                write(&tx, id, result.phase, false, &result)?;
                tx.commit()?;
                Ok(())
            })?;
        }
        Ok(ids.len())
    }
}

#[cfg(test)]
#[path = "moment_posts_tests.rs"]
mod tests;
