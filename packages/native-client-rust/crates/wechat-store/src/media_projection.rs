//! Projection-only updates and monotonic lifecycle timestamps for media jobs.
//!
//! Projection writes run in one transaction, check that the job's lifecycle
//! fields and timestamp have not changed since projection began, and update
//! only `data_json` (`result.profileProjection`, `result.messageIds`,
//! `result.officialMediaWriteback`) plus `updated_at`. They never overwrite
//! `state`, `phase`, `attempts`, `retryable`, `error_code`, `cancel_requested`,
//! or `payload`.
use super::batch::JobState;
use super::*;
use wechat_error::codes;

/// Error code stored on media jobs automatically re-queued after a daemon stop
/// or crash, cleared by manual retries (`Store::retry_media_job`).
pub const WORKER_INTERRUPTED_ERROR_CODE: &str = "worker_interrupted";

/// Kind of a durable media job stored in `media_jobs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    /// One outgoing attachment or voice send.
    Send,
    /// Multi-item batch send coordinating per-item `send` jobs.
    SendBatch,
    /// Incoming or favorite attachment download.
    Download,
    /// Local sticker preparation before sending.
    StickerPrepare,
    /// Saved-sticker collection mutation.
    StickerSaved,
    /// Sticker-pack membership mutation.
    StickerPack,
    /// Sticker-pack archive acquisition.
    StickerAcquire,
    /// Outgoing sticker send.
    StickerSend,
}

impl JobKind {
    /// Parse a stored `media_jobs.kind` value, or return `None` if unrecognized.
    pub fn of(kind: &str) -> Option<Self> {
        serde_json::from_value(Value::String(kind.to_owned())).ok()
    }
}

/// Processing phase of a durable media job stored in `media_jobs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobPhase {
    /// Waiting to be claimed for the first time.
    Queued,
    /// Preparing sources or resolving CDN routes before upload.
    Preparing,
    /// Downloading an incoming attachment.
    Downloading,
    /// Reserving a large-file upload on WeChat.
    Reserving,
    /// Uploading encrypted bytes to the CDN.
    Uploading,
    /// Submitting the final message to WeChat.
    Submitting,
    /// Verifying uploaded CDN objects before submitting the message.
    Readback,
    /// Projecting an accepted send into the official profile.
    Projecting,
    /// Reconciling accepted sticker state against the official profile.
    Reconciling,
    /// Explicitly rejected by WeChat.
    Rejected,
    /// Terminal completed phase.
    Completed,
}

/// Outcome of attempting to pause a running media job during daemon shutdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseOnStop {
    /// Transitioned `running` -> `queued` so the next daemon start resumes it.
    Paused,
    /// Already settled (not `running`); no state change was needed.
    AlreadySettled,
    /// Could not safely pause to `queued`; settle via `fail_media_job` with this code.
    Settle(wechat_error::ErrorCode),
}

fn is_safe_to_pause_on_stop(kind: JobKind, phase: JobPhase) -> bool {
    match kind {
        JobKind::Send => phase.is_before_submission(),
        JobKind::Download => matches!(
            phase,
            JobPhase::Queued | JobPhase::Preparing | JobPhase::Downloading
        ),
        JobKind::StickerPrepare => matches!(phase, JobPhase::Queued | JobPhase::Preparing),
        JobKind::StickerSend | JobKind::StickerAcquire => matches!(
            phase,
            JobPhase::Queued | JobPhase::Preparing | JobPhase::Downloading | JobPhase::Projecting
        ),
        JobKind::StickerSaved | JobKind::StickerPack => matches!(
            phase,
            JobPhase::Queued | JobPhase::Preparing | JobPhase::Reconciling
        ),
        JobKind::SendBatch => true,
    }
}

impl JobPhase {
    /// Parse a stored `media_jobs.phase` value, or return `None` if unrecognized.
    pub fn of(phase: &str) -> Option<Self> {
        serde_json::from_value(Value::String(phase.to_owned())).ok()
    }

    /// Whether a `send` job in this phase is known to be before WeChat could
    /// have accepted the message (`queued`, `preparing`, or post-upload
    /// `readback` prior to `submitting`).
    pub fn is_before_submission(self) -> bool {
        matches!(self, Self::Queued | Self::Preparing | Self::Readback)
    }
}

/// Internal `data_json` keys tracking automatic batch retries without adding a
/// schema migration or altering the public `MediaJob.result` payload.
pub(super) const PENDING_AUTO_RETRY_KEY: &str = "pendingAutoRetry";
pub(super) const AUTOMATIC_RETRIES_KEY: &str = "automaticRetries";
pub(super) const RUN_AUTO_RETRIES_KEY: &str = "runAutoRetries";

impl MediaJobRecord {
    /// Total automatic retries started for this job across all runs.
    pub fn automatic_retries(&self) -> u32 {
        self.data[AUTOMATIC_RETRIES_KEY]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0)
    }

    /// Automatic retries started since the initial try or last manual retry.
    pub fn run_automatic_retries(&self) -> u32 {
        self.data[RUN_AUTO_RETRIES_KEY]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0)
            .min(self.automatic_retries())
    }
}

/// Projection outcome fields written onto a `send` media job after projection.
pub struct MediaJobProjection<'a> {
    pub profile_projection: &'a str,
    pub message_ids: &'a [String],
    pub official_media_writeback: &'a str,
}

/// Return an RFC 3339 UTC timestamp strictly greater than `previous` when
/// `previous` parses as RFC 3339, so rapid transitions on the same row never
/// reuse the same `updated_at` token within one clock tick.
pub(crate) fn monotonic_now(previous: &str) -> String {
    monotonic_now_after([previous])
}

/// Return an RFC 3339 UTC timestamp strictly greater than every parseable RFC
/// 3339 timestamp in `previous`.
pub(crate) fn monotonic_now_after<'a>(previous: impl IntoIterator<Item = &'a str>) -> String {
    let now = chrono::Utc::now();
    let latest = previous
        .into_iter()
        .filter_map(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
        .map(|stamp| stamp.with_timezone(&chrono::Utc))
        .max();
    let next = match latest {
        Some(prev) if now <= prev => prev + chrono::Duration::nanoseconds(1),
        _ => now,
    };
    next.to_rfc3339()
}

/// Clear stale projection markers when a `send` job is queued for another
/// attempt so a subsequent recovery or export cannot treat the new attempt as
/// already projected (`not_applicable` / `complete`) from an earlier attempt.
pub(crate) fn clear_profile_projection(data: &mut Value) {
    if let Some(result) = data.get_mut("result").and_then(Value::as_object_mut) {
        result.remove("profileProjection");
        result.remove("officialMediaWriteback");
    }
}

fn same_job_lifecycle(current: &MediaJobRecord, expected: &MediaJobRecord) -> bool {
    current.kind == expected.kind
        && current.state == expected.state
        && current.phase == expected.phase
        && current.attempts == expected.attempts
        && current.cancel_requested == expected.cancel_requested
        && current.retryable == expected.retryable
        && current.error_code == expected.error_code
        && current.updated_at == expected.updated_at
}

fn ensure_result_object(data: &mut Value) -> Result<&mut serde_json::Map<String, Value>> {
    if data.is_null() {
        *data = json!({});
    }
    let root = data
        .as_object_mut()
        .context("media job data must be a JSON object")?;
    let entry = root.entry("result").or_insert_with(|| json!({}));
    if entry.is_null() {
        *entry = json!({});
    }
    entry
        .as_object_mut()
        .context("media job result must be a JSON object")
}

pub(crate) fn cancel_queued_media_for_logout(tx: &Connection, account: &str) -> Result<usize> {
    let rows = {
        let mut q = tx.prepare("SELECT id,updated_at FROM media_jobs WHERE state='queued'")?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let now = monotonic_now_after(rows.iter().map(|(_, u)| u.as_str()));
    tx.execute(
        "UPDATE media_jobs \
         SET state='cancelled',error_code='logout_before_submission',\
             retryable=0,cancel_requested=1,updated_at=?1 \
         WHERE state='queued'",
        [&now],
    )?;
    for (id, _) in &rows {
        job_event(tx, account, &read_job(tx, id)?)?;
    }
    batch::clear_retryable_batches_for_logout(tx, account, &now)?;
    Ok(rows.len())
}

/// Fence any `running` `send` job in `uploading` or `readback`, and any
/// `failed` retryable `send` job in `uploading`, started before a sign-out so
/// a subsequent sign-in clearing `logged-out` cannot let the stale pre-logout
/// upload continue after a crash, graceful stop, manual retry, or in-flight
/// progress check. Failed retryable `readback` sends keep their manual retry
/// behavior after a new sign-in, and other job kinds (`send_batch`, stickers,
/// downloads, pre-upload `send`) keep their own durable fences and recovery
/// rules untouched.
pub(crate) fn fence_running_media_after_logout(tx: &Connection, account: &str) -> Result<usize> {
    let running_rows = {
        let mut q = tx.prepare(
            "SELECT id,updated_at FROM media_jobs \
             WHERE state='running' \
               AND kind='send' \
               AND phase IN ('uploading','readback') \
             ORDER BY created_at,id",
        )?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let failed_uploading_rows = {
        let mut q = tx.prepare(
            "SELECT id,updated_at FROM media_jobs \
             WHERE state='failed' \
               AND retryable=1 \
               AND kind='send' \
               AND phase='uploading' \
             ORDER BY created_at,id",
        )?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if running_rows.is_empty() && failed_uploading_rows.is_empty() {
        return Ok(0);
    }
    let now = monotonic_now_after(
        running_rows
            .iter()
            .chain(failed_uploading_rows.iter())
            .map(|(_, u)| u.as_str()),
    );
    for (id, _) in &running_rows {
        tx.execute(
            "UPDATE media_jobs \
             SET state='needs_review',error_code='media_authorization_changed',\
                 retryable=0,updated_at=?2 \
             WHERE id=?1 AND state='running'",
            params![id, now],
        )?;
        job_event(tx, account, &read_job(tx, id)?)?;
    }
    for (id, _) in &failed_uploading_rows {
        tx.execute(
            "UPDATE media_jobs \
             SET error_code='media_authorization_changed',retryable=0,updated_at=?2 \
             WHERE id=?1 AND state='failed' AND retryable=1",
            params![id, now],
        )?;
        job_event(tx, account, &read_job(tx, id)?)?;
    }
    Ok(running_rows.len() + failed_uploading_rows.len())
}

impl Store {
    pub fn claim_media_job(&self, account: &str, id: &str) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let prev: Option<(String, String)> = tx
                .query_row(
                    "SELECT updated_at,data_json FROM media_jobs \
                     WHERE id=?1 AND state='queued' AND cancel_requested=0",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((prev, raw_data)) = prev else {
                return Ok(false);
            };
            let mut data: Value = serde_json::from_str(&raw_data)?;
            let auto_retry = data
                .get(PENDING_AUTO_RETRY_KEY)
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let now = monotonic_now(&prev);
            let changed = if auto_retry {
                if let Some(map) = data.as_object_mut() {
                    map.remove(PENDING_AUTO_RETRY_KEY);
                    let total = map
                        .get(AUTOMATIC_RETRIES_KEY)
                        .and_then(Value::as_u64)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0)
                        .saturating_add(1);
                    let run = map
                        .get(RUN_AUTO_RETRIES_KEY)
                        .and_then(Value::as_u64)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0)
                        .saturating_add(1);
                    map.insert(AUTOMATIC_RETRIES_KEY.into(), json!(total));
                    map.insert(RUN_AUTO_RETRIES_KEY.into(), json!(run));
                }
                tx.execute(
                    "UPDATE media_jobs \
                     SET state='running',\
                         phase=CASE WHEN phase='queued' THEN 'preparing' ELSE phase END,\
                         data_json=?3,updated_at=?2 \
                     WHERE id=?1 AND state='queued' AND cancel_requested=0",
                    params![id, now, serde_json::to_string(&data)?],
                )? == 1
            } else {
                tx.execute(
                    "UPDATE media_jobs \
                     SET state='running',\
                         phase=CASE WHEN phase='queued' THEN 'preparing' ELSE phase END,\
                         attempts=attempts+1,updated_at=?2 \
                     WHERE id=?1 AND state='queued' AND cancel_requested=0",
                    params![id, now],
                )? == 1
            };
            if changed {
                job_event(&tx, account, &read_job(&tx, id)?)?;
            }
            tx.commit()?;
            Ok(changed)
        })
    }

    pub fn save_media_job(&self, account: &str, row: &MediaJobRecord) -> Result<MediaJobRecord> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let old = read_job(&tx, &row.id)?;
            let now = monotonic_now(&old.updated_at);
            tx.execute(
                "UPDATE media_jobs \
                 SET state=?2,phase=?3,retryable=?4,error_code=?5,data_json=?6,\
                     payload=?7,cancel_requested=MAX(cancel_requested,?8),updated_at=?9 \
                 WHERE id=?1",
                params![
                    row.id,
                    row.state,
                    row.phase,
                    row.retryable,
                    row.error_code,
                    serde_json::to_string(&row.data)?,
                    row.payload,
                    row.cancel_requested,
                    now
                ],
            )?;
            let saved = read_job(&tx, &row.id)?;
            if job_changed(&old, &saved) {
                job_event(&tx, account, &saved)?;
            }
            tx.commit()?;
            Ok(saved)
        })
    }

    pub fn cancel_media_job(&self, account: &str, id: &str) -> Result<MediaJobRecord> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let old = read_job(&tx, id)?;
            if JobKind::of(&old.kind) == Some(JobKind::SendBatch) {
                let row = batch::cancel_media_batch(&tx, account, &old)?;
                tx.commit()?;
                return Ok(row);
            }
            if !matches!(
                JobState::of(&old.state),
                Some(
                    JobState::Available
                        | JobState::Accepted
                        | JobState::Partial
                        | JobState::Expired
                        | JobState::Unsupported
                        | JobState::NeedsReview
                )
            ) {
                let now = monotonic_now(&old.updated_at);
                tx.execute(
                    "UPDATE media_jobs \
                     SET cancel_requested=1,\
                         state=CASE WHEN state='queued' THEN 'cancelled' ELSE state END,\
                         retryable=CASE WHEN kind IN ('download','sticker_prepare') \
                           THEN 1 ELSE retryable END,\
                         updated_at=?2 \
                     WHERE id=?1",
                    params![id, now],
                )?;
            }
            let row = read_job(&tx, id)?;
            if job_changed(&old, &row) {
                job_event(&tx, account, &row)?;
            }
            tx.commit()?;
            Ok(row)
        })
    }

    pub fn retry_media_job(&self, account: &str, id: &str) -> Result<MediaJobRecord> {
        self.retry_media_job_inner(account, id, false)
    }

    /// Retry a `failed`, `retryable` reserved large-file `send` job in
    /// `uploading` after the caller verified its saved reservation and confirmed
    /// final submission never started. Refuses while the account is signed out.
    pub fn retry_reserved_uploading_media_job(
        &self,
        account: &str,
        id: &str,
    ) -> Result<MediaJobRecord> {
        self.retry_media_job_inner(account, id, true)
    }

    fn retry_media_job_inner(
        &self,
        account: &str,
        id: &str,
        allow_reserved_uploading: bool,
    ) -> Result<MediaJobRecord> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let old = read_job(&tx, id)?;
            let phase = JobPhase::of(&old.phase);
            let allowed_reserved_uploading = allow_reserved_uploading
                && JobState::of(&old.state) == Some(JobState::Failed)
                && JobKind::of(&old.kind) == Some(JobKind::Send)
                && phase == Some(JobPhase::Uploading);
            if !old.retryable
                || !matches!(
                    JobState::of(&old.state),
                    Some(JobState::Failed | JobState::Cancelled)
                )
                || old.attempts >= 3
                || (matches!(
                    phase,
                    Some(
                        JobPhase::Reserving
                            | JobPhase::Uploading
                            | JobPhase::Submitting
                            | JobPhase::Completed
                            | JobPhase::Rejected
                    )
                ) && !allowed_reserved_uploading)
            {
                bail!(codes::MEDIA_JOB_NOT_RETRYABLE);
            }
            if allowed_reserved_uploading {
                let signed_out: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime WHERE key='logged-out') \
                         OR NOT EXISTS(SELECT 1 FROM runtime WHERE key='account-state')",
                    [],
                    |r| r.get(0),
                )?;
                if signed_out {
                    bail!(codes::AUTH_REQUIRED);
                }
            }
            let queued: u32 = tx.query_row(
                "SELECT count(*) FROM media_jobs WHERE state IN ('queued','running')",
                [],
                |r| r.get(0),
            )?;
            if queued >= 100 {
                return Err(crate::MediaQueueFullError.into());
            }
            let mut data = old.data.clone();
            if JobKind::of(&old.kind) == Some(JobKind::Send) {
                clear_profile_projection(&mut data);
            }
            if let Some(map) = data.as_object_mut() {
                map.remove(PENDING_AUTO_RETRY_KEY);
                map.remove(RUN_AUTO_RETRIES_KEY);
            }
            let now = monotonic_now(&old.updated_at);
            tx.execute(
                "UPDATE media_jobs \
                 SET state='queued',cancel_requested=0,error_code=NULL,retryable=0,\
                     data_json=?2,updated_at=?3 \
                 WHERE id=?1",
                params![id, serde_json::to_string(&data)?, now],
            )?;
            let row = read_job(&tx, id)?;
            job_event(&tx, account, &row)?;
            tx.commit()?;
            Ok(row)
        })
    }

    /// Sticker sends WeChat accepted that aren't in the profile yet, oldest
    /// first. A job a worker still holds or will pick up isn't listed, and one
    /// that is `available` is already saved. With
    /// `expiring_at`, only those whose record cleanup at that time would drop.
    pub fn unsaved_sticker_sends(
        &self,
        account: &str,
        expiring_at: Option<i64>,
    ) -> Result<Vec<String>> {
        let before = expiring_at.map(|now| crate::retention::cutoff(now, crate::REVIEW_DAYS));
        self.control(account, |db| {
            let mut query = db.prepare(
                "SELECT id FROM media_jobs \
                 WHERE kind='sticker_send' \
                   AND state IN ('needs_review','failed','cancelled','expired','unsupported') \
                   AND length(payload)>0 \
                   AND json_extract(data_json,'$.serverAcceptance')='accepted' \
                   AND coalesce(json_extract(data_json,'$.profileWriteback'),'')!='complete' \
                   AND (?1 IS NULL OR updated_at<=?1) \
                 ORDER BY created_at,id LIMIT 100",
            )?;
            let rows = query.query_map([before], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn recover_media_jobs(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let rows = {
                let mut q =
                    tx.prepare("SELECT id,updated_at FROM media_jobs WHERE state='running'")?;
                let rows =
                    q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            // With no running job, the transaction only reads (#988).
            let running = !rows.is_empty();
            let now = monotonic_now_after(rows.iter().map(|(_, u)| u.as_str()));
            let ids: Vec<String> = rows.into_iter().map(|(id, _)| id).collect();
            if running {
                tx.execute(
                    "UPDATE media_jobs \
                     SET state='needs_review',\
                         error_code=CASE WHEN phase='reserving' \
                           THEN 'restart_during_reservation' \
                           ELSE 'restart_after_submission' END,\
                         retryable=0,updated_at=?1 \
                     WHERE state='running' \
                       AND kind IN ('send','sticker_saved','sticker_pack',\
                                    'sticker_acquire','sticker_send') \
                       AND phase IN ('reserving','uploading','submitting')",
                    [&now],
                )?;
            }
            // A batch only waits on its items' own jobs, so it always resumes.
            if running {
                tx.execute(
                    "UPDATE media_jobs \
                     SET state=CASE WHEN cancel_requested=1 THEN 'cancelled' \
                           WHEN attempts<3 OR kind='send_batch' THEN 'queued' ELSE 'failed' END,\
                         retryable=CASE WHEN attempts<3 OR kind='send_batch' THEN 1 ELSE 0 END,\
                         error_code='worker_interrupted',updated_at=?1 \
                     WHERE state='running'",
                    [&now],
                )?;
                batch::cancel_recovered_batch_children(&tx, account, &ids, &now)?;
            }
            for id in &ids {
                job_event(&tx, account, &read_job(&tx, id)?)?;
            }
            tx.commit()?;
            Ok(ids.len())
        })
    }

    /// Stored request hash binding a durable media job to its original inputs.
    pub fn media_job_request_hash(&self, account: &str, id: &str) -> Result<String> {
        self.control(account, |db| {
            crate::retention::expired_if_missing(
                db,
                crate::retention::MEDIA_ID,
                id,
                db.query_row(
                    "SELECT request_hash FROM media_jobs WHERE id=?1",
                    [id],
                    |r| r.get(0),
                )
                .map_err(Into::into),
            )
        })
    }

    /// Running `send` jobs still in `uploading` or `readback`, inspected during
    /// start-up recovery so `wechat-core` can verify whether a reserved large
    /// file may safely continue with its saved reservation.
    pub fn running_continuable_send_jobs(&self, account: &str) -> Result<Vec<MediaJobRecord>> {
        self.control(account, |db| {
            let mut q = db.prepare(
                "SELECT id FROM media_jobs \
                 WHERE state='running' AND kind='send' AND phase IN ('uploading','readback') \
                 ORDER BY created_at,id",
            )?;
            let ids = q
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ids.into_iter().map(|id| read_job(db, &id)).collect()
        })
    }

    /// Settle or re-queue one crashed `running` `send` job in `uploading` or
    /// `readback` after `wechat-core` verified its sealed plan.
    ///
    /// - When `needs_review` is `Some(code)`, settles directly to `needs_review`
    ///   with `code` and `retryable = 0`.
    /// - When `needs_review` is `None`, re-queues to `state = 'queued'` only if
    ///   the account is not logged out, cancellation was not requested, and
    ///   `attempts < 3`; otherwise settles directly to `needs_review` with
    ///   `auth_required`, `media_cancelled`, or `restart_after_submission`.
    pub fn recover_reserved_file_send_job(
        &self,
        account: &str,
        id: &str,
        needs_review: Option<wechat_error::ErrorCode>,
    ) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let old = read_job(&tx, id)?;
            if JobState::of(&old.state) != Some(JobState::Running)
                || JobKind::of(&old.kind) != Some(JobKind::Send)
                || !matches!(
                    JobPhase::of(&old.phase),
                    Some(JobPhase::Uploading | JobPhase::Readback)
                )
            {
                return Ok(false);
            }
            let now = monotonic_now(&old.updated_at);
            let signed_out: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime WHERE key='logged-out') \
                     OR NOT EXISTS(SELECT 1 FROM runtime WHERE key='account-state')",
                [],
                |r| r.get(0),
            )?;
            let settle_code = if signed_out {
                Some(codes::AUTH_REQUIRED.as_str())
            } else if old.cancel_requested {
                Some(codes::MEDIA_CANCELLED.as_str())
            } else if let Some(code) = needs_review {
                Some(code.as_str())
            } else if old.attempts >= 3 {
                Some("restart_after_submission")
            } else {
                None
            };
            let changed = if let Some(code) = settle_code {
                tx.execute(
                    "UPDATE media_jobs \
                     SET state='needs_review',error_code=?2,retryable=0,updated_at=?3 \
                     WHERE id=?1 AND state='running'",
                    params![id, code, now],
                )? == 1
            } else {
                tx.execute(
                    "UPDATE media_jobs \
                     SET state='queued',retryable=0,error_code=?2,updated_at=?3 \
                     WHERE id=?1 AND state='running' AND cancel_requested=0",
                    params![id, WORKER_INTERRUPTED_ERROR_CODE, now],
                )? == 1
            };
            if changed {
                job_event(&tx, account, &read_job(&tx, id)?)?;
            }
            tx.commit()?;
            Ok(changed)
        })
    }

    /// Put a `running` media job back in `queued` when the daemon is stopping,
    /// only if it is in a phase that certainly sent nothing (or already saved
    /// its accepted receipt), is not cancelled or logged out, and still has
    /// attempts remaining.
    pub fn pause_media_job_on_stop(&self, account: &str, id: &str) -> Result<PauseOnStop> {
        self.pause_media_job_on_stop_inner(account, id, false)
    }

    /// Same as [`Self::pause_media_job_on_stop`], allowing a reserved large-file
    /// `send` job in `uploading` or `readback` once the caller has verified
    /// final submission never started and the reservation is still fresh. Marks
    /// `error_code = 'worker_interrupted'` so preflight applies the automatic
    /// continuation window without affecting manual retries (which clear it).
    pub fn pause_reserved_file_send_on_stop(&self, account: &str, id: &str) -> Result<PauseOnStop> {
        self.pause_media_job_on_stop_inner(account, id, true)
    }

    fn pause_media_job_on_stop_inner(
        &self,
        account: &str,
        id: &str,
        reserved_file_send: bool,
    ) -> Result<PauseOnStop> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let old = read_job(&tx, id)?;
            if JobState::of(&old.state) != Some(JobState::Running) {
                return Ok(PauseOnStop::AlreadySettled);
            }
            let kind = JobKind::of(&old.kind);
            let phase = JobPhase::of(&old.phase);
            let allowed = kind.zip(phase).is_some_and(|(k, p)| {
                if reserved_file_send {
                    k == JobKind::Send && matches!(p, JobPhase::Uploading | JobPhase::Readback)
                } else {
                    is_safe_to_pause_on_stop(k, p)
                }
            });
            if !allowed {
                return Ok(PauseOnStop::Settle(codes::MEDIA_WORKER_STOPPING));
            }
            let logged_out: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime WHERE key='logged-out')",
                [],
                |r| r.get(0),
            )?;
            let missing_state = reserved_file_send
                && !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime WHERE key='account-state')",
                    [],
                    |r| r.get::<_, bool>(0),
                )?;
            if logged_out || missing_state {
                return Ok(PauseOnStop::Settle(codes::AUTH_REQUIRED));
            }
            if old.cancel_requested {
                return Ok(PauseOnStop::Settle(codes::MEDIA_CANCELLED));
            }
            if old.attempts >= 3 && kind != Some(JobKind::SendBatch) {
                return Ok(PauseOnStop::Settle(codes::MEDIA_WORKER_STOPPING));
            }
            let now = monotonic_now(&old.updated_at);
            let error_code = reserved_file_send.then_some(WORKER_INTERRUPTED_ERROR_CODE);
            let changed = tx.execute(
                "UPDATE media_jobs \
                 SET state='queued',retryable=0,error_code=?2,updated_at=?3 \
                 WHERE id=?1 AND state='running' AND cancel_requested=0",
                params![id, error_code, now],
            )? == 1;
            if !changed {
                return Ok(PauseOnStop::AlreadySettled);
            }
            let saved = read_job(&tx, id)?;
            if job_changed(&old, &saved) {
                job_event(&tx, account, &saved)?;
            }
            tx.commit()?;
            Ok(PauseOnStop::Paused)
        })
    }

    /// Save only projection result fields onto `expected.id` in one
    /// transaction. Returns `Ok(false)` without modifying the row if the job's
    /// lifecycle or `updated_at` changed since `expected` was read.
    pub fn save_media_job_projection(
        &self,
        account: &str,
        expected: &MediaJobRecord,
        projection: MediaJobProjection<'_>,
    ) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let old = read_job(&tx, &expected.id)?;
            if !same_job_lifecycle(&old, expected) {
                return Ok(false);
            }
            let mut data = old.data.clone();
            let result = ensure_result_object(&mut data)?;
            result.insert(
                "profileProjection".into(),
                Value::String(projection.profile_projection.into()),
            );
            result.insert(
                "messageIds".into(),
                serde_json::to_value(projection.message_ids)?,
            );
            result.insert(
                "officialMediaWriteback".into(),
                Value::String(projection.official_media_writeback.into()),
            );
            if data == old.data {
                return Ok(true);
            }
            let now = monotonic_now(&old.updated_at);
            tx.execute(
                "UPDATE media_jobs SET data_json=?2,updated_at=?3 WHERE id=?1",
                params![expected.id, serde_json::to_string(&data)?, now],
            )?;
            let saved = read_job(&tx, &expected.id)?;
            if job_changed(&old, &saved) {
                job_event(&tx, account, &saved)?;
            }
            tx.commit()?;
            Ok(true)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_plan_guard::{check_query_plans, ObservedQuery};

    #[test]
    fn monotonic_now_strictly_advances_same_or_future_timestamp() {
        let future = "2099-01-01T00:00:00+00:00";
        let first = monotonic_now(future);
        let second = monotonic_now(&first);
        assert!(first.as_str() > future);
        assert!(second > first);
        let after = monotonic_now_after([future, second.as_str()]);
        assert!(after > second);
    }

    #[test]
    fn save_media_job_projection_writes_only_projection_fields_and_discards_stale_writes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let hash = "1".repeat(64);
        store
            .create_media_job(
                "a",
                "job_send",
                "send:proj-1",
                &hash,
                "send",
                &json!({"sourceId": "src_1", "result": {"existing": true}}),
                b"sealed-plan",
            )
            .unwrap();
        assert!(store.claim_media_job("a", "job_send").unwrap());
        let mut row = store.media_job("a", "job_send").unwrap();
        row.state = "cancelled".into();
        row.retryable = true;
        row.cancel_requested = true;
        row.error_code = Some("media_cancelled".into());
        let snapshot = store.save_media_job("a", &row).unwrap();

        // Retry changes lifecycle and advances updated_at; stale projection must be discarded.
        let retried = store.retry_media_job("a", "job_send").unwrap();
        assert_eq!(retried.state, "queued");
        assert!(!retried.cancel_requested);
        assert_ne!(retried.updated_at, snapshot.updated_at);
        let applied = store
            .save_media_job_projection(
                "a",
                &snapshot,
                MediaJobProjection {
                    profile_projection: "not_applicable",
                    message_ids: &[],
                    official_media_writeback: "unsupported",
                },
            )
            .unwrap();
        assert!(!applied);
        let current = store.media_job("a", "job_send").unwrap();
        assert_eq!(current.state, "queued");
        assert!(!current.cancel_requested);
        assert_eq!(current.payload, b"sealed-plan");
        assert!(current.data["result"].get("profileProjection").is_none());

        // Matching snapshot writes only projection fields and preserves existing keys & payload.
        let accepted_row = {
            let mut r = current;
            r.state = "accepted".into();
            r.phase = "completed".into();
            store.save_media_job("a", &r).unwrap()
        };
        let ids = vec!["msg_1".to_owned()];
        assert!(store
            .save_media_job_projection(
                "a",
                &accepted_row,
                MediaJobProjection {
                    profile_projection: "complete",
                    message_ids: &ids,
                    official_media_writeback: "complete",
                },
            )
            .unwrap());
        let projected = store.media_job("a", "job_send").unwrap();
        assert_eq!(projected.state, "accepted");
        assert_eq!(projected.phase, "completed");
        assert_eq!(projected.payload, b"sealed-plan");
        assert_eq!(projected.data["sourceId"], "src_1");
        assert_eq!(projected.data["result"]["existing"], true);
        assert_eq!(projected.data["result"]["profileProjection"], "complete");
        assert_eq!(projected.data["result"]["messageIds"], json!(["msg_1"]));
        assert_eq!(
            projected.data["result"]["officialMediaWriteback"],
            "complete"
        );
        // Replaying identical projection fields is a read-only no-op that does not bump updated_at.
        assert!(store
            .save_media_job_projection(
                "a",
                &projected,
                MediaJobProjection {
                    profile_projection: "complete",
                    message_ids: &ids,
                    official_media_writeback: "complete",
                },
            )
            .unwrap());
        assert_eq!(
            store.media_job("a", "job_send").unwrap().updated_at,
            projected.updated_at
        );
    }

    #[test]
    fn projection_store_queries_pass_query_plan_guard() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let hash = "2".repeat(64);
        store
            .create_media_job("a", "j1", "send:qpg-1", &hash, "send", &json!({}), b"p")
            .unwrap();
        assert!(store.claim_media_job("a", "j1").unwrap());
        let _ = store.running_continuable_send_jobs("a").unwrap();
        store
            .create_media_job("a", "j_up", "send:qpg-up", &hash, "send", &json!({}), b"p")
            .unwrap();
        assert!(store.claim_media_job("a", "j_up").unwrap());
        let mut j_up = store.media_job("a", "j_up").unwrap();
        j_up.phase = "uploading".into();
        store.save_media_job("a", &j_up).unwrap();
        store
            .create_media_job(
                "a",
                "j_fail_up",
                "send:qpg-fail-up",
                &hash,
                "send",
                &json!({}),
                b"p",
            )
            .unwrap();
        assert!(store.claim_media_job("a", "j_fail_up").unwrap());
        let mut j_fail_up = store.media_job("a", "j_fail_up").unwrap();
        j_fail_up.state = "failed".into();
        j_fail_up.phase = "uploading".into();
        j_fail_up.retryable = true;
        j_fail_up.error_code = Some("media_storage_full".into());
        store.save_media_job("a", &j_fail_up).unwrap();
        store
            .create_media_job(
                "a",
                "j_fail_rb",
                "send:qpg-fail-rb",
                &hash,
                "send",
                &json!({}),
                b"p",
            )
            .unwrap();
        assert!(store.claim_media_job("a", "j_fail_rb").unwrap());
        let mut j_fail_rb = store.media_job("a", "j_fail_rb").unwrap();
        j_fail_rb.state = "failed".into();
        j_fail_rb.phase = "readback".into();
        j_fail_rb.retryable = true;
        j_fail_rb.error_code = Some("transport_unavailable".into());
        store.save_media_job("a", &j_fail_rb).unwrap();
        store.put_runtime("a", "logged-out", b"epoch-qpg").unwrap();
        store
            .put_runtime("a", "logout-epoch", b"epoch-qpg")
            .unwrap();
        store
            .commit_login_authorization("a", b"new-state", Some(b"epoch-qpg"), "gen-qpg")
            .unwrap();
        assert_eq!(store.media_job("a", "j_up").unwrap().state, "needs_review");
        let fenced_fail = store.media_job("a", "j_fail_up").unwrap();
        assert_eq!(fenced_fail.state, "failed");
        assert!(!fenced_fail.retryable);
        assert_eq!(
            fenced_fail.error_code.as_deref(),
            Some("media_authorization_changed")
        );
        let kept_rb = store.media_job("a", "j_fail_rb").unwrap();
        assert_eq!(kept_rb.state, "failed");
        assert!(kept_rb.retryable);
        assert_eq!(kept_rb.error_code.as_deref(), Some("transport_unavailable"));
        assert_eq!(store.media_job("a", "j1").unwrap().state, "running");
        store
            .create_media_job(
                "a",
                "j_retry_up",
                "send:qpg-retry-up",
                &hash,
                "send",
                &json!({}),
                b"p",
            )
            .unwrap();
        assert!(store.claim_media_job("a", "j_retry_up").unwrap());
        let mut j_retry_up = store.media_job("a", "j_retry_up").unwrap();
        j_retry_up.phase = "uploading".into();
        store.save_media_job("a", &j_retry_up).unwrap();
        assert_eq!(
            store
                .pause_reserved_file_send_on_stop("a", "j_retry_up")
                .unwrap(),
            PauseOnStop::Paused
        );
        assert!(store.claim_media_job("a", "j_retry_up").unwrap());
        let mut j_retry_up = store.media_job("a", "j_retry_up").unwrap();
        j_retry_up.state = "failed".into();
        j_retry_up.retryable = true;
        j_retry_up.error_code = Some("media_storage_full".into());
        store.save_media_job("a", &j_retry_up).unwrap();
        let retried_up = store
            .retry_reserved_uploading_media_job("a", "j_retry_up")
            .unwrap();
        assert_eq!(retried_up.state, "queued");
        assert!(retried_up.error_code.is_none());
        store.cancel_media_job("a", "j1").unwrap();
        store.recover_media_jobs("a").unwrap();
        let cancelled = store.media_job("a", "j1").unwrap();
        assert!(store
            .save_media_job_projection(
                "a",
                &cancelled,
                MediaJobProjection {
                    profile_projection: "not_applicable",
                    message_ids: &[],
                    official_media_writeback: "unsupported",
                },
            )
            .unwrap());
        assert!(store.unsaved_sticker_sends("a", None).unwrap().is_empty());
        let retried = store.retry_media_job("a", "j1").unwrap();
        assert_eq!(retried.state, "queued");
        assert!(retried.data["result"].get("profileProjection").is_none());
        assert!(store.claim_media_job("a", "j1").unwrap());
        assert_eq!(
            store.pause_media_job_on_stop("a", "j1").unwrap(),
            PauseOnStop::Paused
        );
        let queries: Vec<_> = store
            .executed_sql()
            .iter()
            .map(ObservedQuery::from)
            .collect();
        let findings = check_query_plans(&queries).unwrap();
        assert!(findings.is_empty(), "disallowed query plans: {findings:?}");
    }

    #[test]
    fn pause_media_job_on_stop_pauses_only_safe_resumable_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let hash = "3".repeat(64);
        let seed = |id: &str, kind: &str, phase: &str| {
            let key = if kind == "download" {
                format!("download:{id}")
            } else {
                format!("send:{id}")
            };
            store
                .create_media_job("a", id, &key, &hash, kind, &json!({}), b"sealed")
                .unwrap();
            assert!(store.claim_media_job("a", id).unwrap());
            let mut row = store.media_job("a", id).unwrap();
            row.phase = phase.into();
            store.save_media_job("a", &row).unwrap();
        };

        // Safe pre-submission / download / post-acceptance phases pause back to `queued`.
        for (id, kind, phase) in [
            ("send-prep", "send", "preparing"),
            ("send-readback", "send", "readback"),
            ("dl-active", "download", "downloading"),
            ("sticker-dl", "sticker_send", "downloading"),
            ("sticker-proj", "sticker_send", "projecting"),
            ("sticker-rec", "sticker_saved", "reconciling"),
        ] {
            seed(id, kind, phase);
            assert_eq!(
                store.pause_media_job_on_stop("a", id).unwrap(),
                PauseOnStop::Paused,
                "{id}"
            );
            let row = store.media_job("a", id).unwrap();
            assert_eq!(row.state, "queued", "{id}");
            assert_eq!(row.phase, phase, "{id}");
            assert!(!row.retryable, "{id}");
            assert!(row.error_code.is_none(), "{id}");
        }

        // Uncertain server-mutating phases never pause back to `queued`.
        for (id, kind, phase) in [
            ("send-res", "send", "reserving"),
            ("send-up", "send", "uploading"),
            ("send-sub", "send", "submitting"),
            ("sticker-sub", "sticker_send", "submitting"),
            ("sticker-up", "sticker_saved", "uploading"),
            ("pack-sub", "sticker_pack", "submitting"),
            ("acq-sub", "sticker_acquire", "submitting"),
        ] {
            seed(id, kind, phase);
            assert_eq!(
                store.pause_media_job_on_stop("a", id).unwrap(),
                PauseOnStop::Settle(codes::MEDIA_WORKER_STOPPING),
                "{id}"
            );
            assert_eq!(store.media_job("a", id).unwrap().state, "running", "{id}");
        }

        // Cancelled job settles as `media_cancelled`, never `queued`.
        seed("send-cancel", "send", "preparing");
        store.cancel_media_job("a", "send-cancel").unwrap();
        assert_eq!(
            store.pause_media_job_on_stop("a", "send-cancel").unwrap(),
            PauseOnStop::Settle(codes::MEDIA_CANCELLED)
        );

        // Attempt budget exhaustion (attempts >= 3) stops automatic re-queuing.
        seed("send-budget", "send", "preparing");
        assert_eq!(
            store.pause_media_job_on_stop("a", "send-budget").unwrap(),
            PauseOnStop::Paused
        );
        assert!(store.claim_media_job("a", "send-budget").unwrap());
        assert_eq!(
            store.pause_media_job_on_stop("a", "send-budget").unwrap(),
            PauseOnStop::Paused
        );
        assert!(store.claim_media_job("a", "send-budget").unwrap());
        assert_eq!(store.media_job("a", "send-budget").unwrap().attempts, 3);
        assert_eq!(
            store.pause_media_job_on_stop("a", "send-budget").unwrap(),
            PauseOnStop::Settle(codes::MEDIA_WORKER_STOPPING)
        );

        // Already-settled job returns AlreadySettled without modifying the row.
        assert_eq!(
            store.pause_media_job_on_stop("a", "send-prep").unwrap(),
            PauseOnStop::AlreadySettled
        );

        // Logged-out account settles with `auth_required`, never re-queuing.
        seed("send-logout", "send", "preparing");
        store.put_runtime("a", "logged-out", b"1").unwrap();
        assert_eq!(
            store.pause_media_job_on_stop("a", "send-logout").unwrap(),
            PauseOnStop::Settle(codes::AUTH_REQUIRED)
        );

        // Reserved file pause marks `worker_interrupted` on `uploading` and `readback`.
        store.clear_runtime("a", "logged-out").unwrap();
        store.put_runtime("a", "account-state", b"state").unwrap();
        for (id, phase) in [("res-up", "uploading"), ("res-rb", "readback")] {
            seed(id, "send", phase);
            assert_eq!(
                store.pause_reserved_file_send_on_stop("a", id).unwrap(),
                PauseOnStop::Paused,
                "{id}"
            );
            let row = store.media_job("a", id).unwrap();
            assert_eq!(row.state, "queued", "{id}");
            assert_eq!(row.phase, phase, "{id}");
            assert_eq!(
                row.error_code.as_deref(),
                Some(WORKER_INTERRUPTED_ERROR_CODE),
                "{id}"
            );
            assert!(!row.retryable, "{id}");
        }
    }

    #[test]
    fn control_db_uses_full_synchronous_mode() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let sync_mode: i64 = store
            .control("a", |db| {
                Ok(db.query_row("PRAGMA synchronous", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(sync_mode, 2, "control.sqlite must use synchronous = FULL");
    }
}
