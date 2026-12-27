//! The job of a batch send of images and videos. It only waits on its items' own send jobs,
//! which keep their own retry rules, so it is queued again, paused, cancelled and resumed on its
//! own terms.
use super::*;

/// Kind of the job that sends a batch.
const SEND_BATCH: &str = "send_batch";
const MEDIA_CANCELLED: &str = "media_cancelled";
const LOGOUT_BEFORE_SUBMISSION: &str = "logout_before_submission";
const SUBMISSION_OUTCOME_UNKNOWN: &str = "submission_outcome_unknown";

/// Whether `row` already carries any final-submission receipt or malformed payload
/// shape that disqualifies it from an automatic pre-submission retry.
fn has_final_submission_receipt(row: &MediaJobRecord) -> bool {
    !row.data.is_object()
        || !(row.data["result"].is_null() || row.data["result"].is_object())
        || !row.data["serverMessageId"].is_null()
        || !row.data["result"]["nativeReceipt"].is_null()
        || !row.data["result"]["messageId"].is_null()
        || !(row.data["result"]["messageIds"].is_null()
            || row.data["result"]["messageIds"]
                .as_array()
                .is_some_and(Vec::is_empty))
}

/// Durable lifecycle state of a media job row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Available,
    Accepted,
    Partial,
    NeedsReview,
    Cancelled,
    Expired,
    Unsupported,
    Failed,
}

impl JobState {
    /// Parse a stored media job state string into its enum variant.
    pub fn of(state: &str) -> Option<Self> {
        serde_json::from_value(Value::String(state.into())).ok()
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Available => "available",
            Self::Accepted => "accepted",
            Self::Partial => "partial",
            Self::NeedsReview => "needs_review",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
            Self::Unsupported => "unsupported",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ItemState {
    Pending,
    Sending,
    Accepted,
    Failed,
    Cancelled,
    NeedsReview,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchJobData {
    #[serde(default)]
    result: Option<BatchResultData>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchResultData {
    #[serde(default)]
    message_ids: Vec<String>,
    items: Vec<BatchItemData>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchItemData {
    job_id: Option<String>,
    state: ItemState,
    server_message_id: Option<String>,
    message_id: Option<String>,
    reason: Option<String>,
    retryable: bool,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChildJobData {
    server_message_id: Option<String>,
    result: Option<ChildJobResult>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChildJobResult {
    server_message_id: Option<String>,
    message_id: Option<String>,
    #[serde(default)]
    message_ids: Vec<String>,
}

/// Whether the account is logged out or has logged out since `expected_epoch`.
fn logout_fenced(tx: &Connection, expected_epoch: Option<&[u8]>) -> Result<bool> {
    let logged_out: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime WHERE key='logged-out')",
        [],
        |r| r.get(0),
    )?;
    let epoch: Option<Vec<u8>> = tx
        .query_row(
            "SELECT value FROM runtime WHERE key='logout-epoch'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(logged_out || epoch.as_deref() != expected_epoch)
}

/// Inclusive lower bound and exclusive upper bound for a batch's child idempotency keys
/// (`send:__batch:{id}:{index}`). `';'` is `':' + 1` in ASCII/UTF-8.
fn batch_child_key_bounds(id: &str) -> (String, String) {
    (format!("send:__batch:{id}:"), format!("send:__batch:{id};"))
}

/// Cancel any `queued` or `running` child `send` jobs of `batch_id` in the caller's transaction.
fn cancel_batch_children(
    tx: &Connection,
    account: &str,
    batch_id: &str,
    now: &str,
    for_logout: bool,
    skip_events: &[String],
) -> Result<()> {
    let (lower, upper) = batch_child_key_bounds(batch_id);
    let mut rows = {
        let mut query = tx.prepare(
            "SELECT id,updated_at FROM media_jobs \
             WHERE idempotency_key >= ?1 AND idempotency_key < ?2 \
               AND state IN ('queued','running')",
        )?;
        let rows = query.query_map(params![lower, upper], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if rows.is_empty() {
        return Ok(());
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let child_now = projection::monotonic_now_after(
        rows.iter()
            .map(|(_, updated_at)| updated_at.as_str())
            .chain(std::iter::once(now)),
    );
    if for_logout {
        tx.execute(
            "UPDATE media_jobs \
             SET cancel_requested=1,\
                 state=CASE WHEN state='queued' THEN 'cancelled' ELSE state END,\
                 error_code=CASE WHEN state='queued' THEN ?4 ELSE error_code END,\
                 retryable=CASE WHEN state='queued' THEN 0 ELSE retryable END,\
                 updated_at=?3 \
             WHERE idempotency_key >= ?1 AND idempotency_key < ?2 \
               AND state IN ('queued','running')",
            params![lower, upper, child_now, LOGOUT_BEFORE_SUBMISSION],
        )?;
    } else {
        tx.execute(
            "UPDATE media_jobs \
             SET cancel_requested=1,\
                 state=CASE WHEN state='queued' THEN 'cancelled' ELSE state END,\
                 error_code=CASE WHEN state='queued' THEN ?4 ELSE error_code END,\
                 retryable=CASE \
                   WHEN state='queued' AND attempts<3 \
                     AND phase NOT IN ('reserving','uploading','submitting','rejected') \
                   THEN 1 ELSE retryable END,\
                 updated_at=?3 \
             WHERE idempotency_key >= ?1 AND idempotency_key < ?2 \
               AND state IN ('queued','running')",
            params![lower, upper, child_now, MEDIA_CANCELLED],
        )?;
    }
    for (id, _) in &rows {
        if !skip_events.iter().any(|skip| skip == id) {
            job_event(tx, account, &read_job(tx, id)?)?;
        }
    }
    Ok(())
}

/// Apply an existing child `send` job's state to its batch item record.
fn apply_child_to_item(item: &mut BatchItemData, child: &MediaJobRecord) {
    let (state, retryable) = match JobState::of(&child.state) {
        Some(JobState::Accepted) => (ItemState::Accepted, false),
        Some(JobState::Queued | JobState::Running) => (ItemState::Sending, false),
        Some(JobState::Failed | JobState::Expired | JobState::Unsupported) => {
            (ItemState::Failed, child.retryable)
        }
        Some(JobState::Cancelled) => (ItemState::Cancelled, child.retryable),
        _ => (ItemState::NeedsReview, false),
    };
    item.job_id = Some(child.id.clone());
    item.state = state;
    item.retryable = retryable;
    if let Ok(child_data) = serde_json::from_value::<ChildJobData>(child.data.clone()) {
        let server_id = child_data
            .server_message_id
            .filter(|s| !s.is_empty())
            .or_else(|| {
                child_data
                    .result
                    .as_ref()
                    .and_then(|r| r.server_message_id.clone())
                    .filter(|s| !s.is_empty())
            });
        let message_id = child_data.result.as_ref().and_then(|r| {
            r.message_ids
                .first()
                .filter(|s| !s.is_empty())
                .cloned()
                .or_else(|| r.message_id.clone().filter(|s| !s.is_empty()))
        });
        if server_id.is_some() {
            item.server_message_id = server_id;
        }
        if message_id.is_some() {
            item.message_id = message_id;
        }
    }
    item.reason = match state {
        ItemState::Accepted | ItemState::Sending | ItemState::Pending => None,
        ItemState::Cancelled => Some(
            child
                .error_code
                .clone()
                .unwrap_or_else(|| MEDIA_CANCELLED.into()),
        ),
        ItemState::Failed | ItemState::NeedsReview => Some(
            child
                .error_code
                .clone()
                .unwrap_or_else(|| SUBMISSION_OUTCOME_UNKNOWN.into()),
        ),
    };
}

/// Sync a cancelled batch's `data_json`, state, error code and retryability against its children.
fn finalize_cancelled_batch(tx: &Connection, batch: &MediaJobRecord, now: &str) -> Result<()> {
    let parsed = serde_json::from_value::<BatchJobData>(batch.data.clone()).ok();
    let (state, error_code, retryable, data_value) = match parsed {
        Some(mut data) if data.result.is_some() => {
            let (state, error_code, retryable) = sync_cancelled_batch_result(
                tx,
                &batch.id,
                data.result.as_mut().expect("checked above"),
            )?;
            (state, error_code, retryable, serde_json::to_value(&data)?)
        }
        _ => (
            JobState::Cancelled,
            Some(MEDIA_CANCELLED.into()),
            true,
            batch.data.clone(),
        ),
    };
    tx.execute(
        "UPDATE media_jobs \
         SET cancel_requested=1,state=?2,phase='completed',error_code=?3,\
             retryable=?4,data_json=?5,updated_at=?6 \
         WHERE id=?1",
        params![
            batch.id,
            state.as_str(),
            error_code,
            retryable,
            serde_json::to_string(&data_value)?,
            now
        ],
    )?;
    Ok(())
}

/// Update each item in `result` from its child `send` job (or mark it cancelled if none exists)
/// and return the resulting batch state, error code and retryability.
fn sync_cancelled_batch_result(
    tx: &Connection,
    batch_id: &str,
    result: &mut BatchResultData,
) -> Result<(JobState, Option<String>, bool)> {
    for (index, item) in result.items.iter_mut().enumerate() {
        let key = format!("send:__batch:{batch_id}:{index}");
        let child_id: Option<String> = tx
            .query_row(
                "SELECT id FROM media_jobs WHERE idempotency_key=?1",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(child_id) = child_id {
            let child = read_job(tx, &child_id)?;
            apply_child_to_item(item, &child);
        } else if matches!(item.state, ItemState::Pending | ItemState::Sending) {
            item.state = ItemState::Cancelled;
            item.reason = Some(MEDIA_CANCELLED.into());
            item.retryable = true;
        }
    }
    result.message_ids = result
        .items
        .iter()
        .filter_map(|item| item.message_id.clone())
        .collect();
    let any_needs_review = result
        .items
        .iter()
        .find(|item| item.state == ItemState::NeedsReview);
    let all_accepted = !result.items.is_empty()
        && result
            .items
            .iter()
            .all(|item| item.state == ItemState::Accepted);
    let any_retryable = result.items.iter().any(|item| item.retryable);
    let (state, error_code) = if let Some(review) = any_needs_review {
        (
            JobState::NeedsReview,
            Some(
                review
                    .reason
                    .clone()
                    .unwrap_or_else(|| SUBMISSION_OUTCOME_UNKNOWN.into()),
            ),
        )
    } else if all_accepted {
        (JobState::Accepted, None)
    } else {
        (JobState::Cancelled, Some(MEDIA_CANCELLED.into()))
    };
    Ok((state, error_code, any_retryable))
}

/// Cancel a `send_batch` job and any existing `queued` or `running` child `send` jobs in one
/// transaction. Already-ended batches are left untouched so a logout-cancelled or failed batch
/// never becomes retryable again.
pub(super) fn cancel_media_batch(
    tx: &Connection,
    account: &str,
    old: &MediaJobRecord,
) -> Result<MediaJobRecord> {
    let Some(state) = JobState::of(&old.state) else {
        return Ok(old.clone());
    };
    if !matches!(state, JobState::Queued | JobState::Running) {
        return Ok(old.clone());
    }
    let now = projection::monotonic_now(&old.updated_at);
    cancel_batch_children(tx, account, &old.id, &now, false, &[])?;
    if state == JobState::Running {
        tx.execute(
            "UPDATE media_jobs SET cancel_requested=1,updated_at=?2 WHERE id=?1",
            params![old.id, now],
        )?;
    } else {
        finalize_cancelled_batch(tx, old, &now)?;
    }
    let row = read_job(tx, &old.id)?;
    if job_changed(old, &row) {
        job_event(tx, account, &row)?;
    }
    Ok(row)
}

/// Clear `retryable` on ended `send_batch` rows (and their items) when the account logs out,
/// so the reported `retryable` flag and upload pinning agree with the logout-epoch fence.
pub(super) fn clear_retryable_batches_for_logout(
    tx: &Connection,
    account: &str,
    now: &str,
) -> Result<()> {
    let mut ids = {
        let mut query = tx.prepare(
            "SELECT id FROM media_jobs \
             WHERE state IN ('partial','failed','cancelled','needs_review') \
               AND kind=?1 AND retryable=1",
        )?;
        let rows = query.query_map([SEND_BATCH], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if ids.is_empty() {
        return Ok(());
    }
    ids.sort();
    for id in &ids {
        let old = read_job(tx, id)?;
        let data_value =
            if let Ok(mut data) = serde_json::from_value::<BatchJobData>(old.data.clone()) {
                if let Some(ref mut result) = data.result {
                    for item in &mut result.items {
                        item.retryable = false;
                    }
                }
                serde_json::to_value(&data)?
            } else {
                old.data.clone()
            };
        let updated_at = projection::monotonic_now_after([old.updated_at.as_str(), now]);
        tx.execute(
            "UPDATE media_jobs SET retryable=0,data_json=?2,updated_at=?3 WHERE id=?1",
            params![id, serde_json::to_string(&data_value)?, updated_at],
        )?;
        let row = read_job(tx, id)?;
        if job_changed(&old, &row) {
            job_event(tx, account, &row)?;
        }
    }
    Ok(())
}

/// After `recover_media_jobs` transitions interrupted `running` jobs, ensure any `send_batch`
/// that ended `cancelled` also cancels its recovered `queued` children and syncs its items.
pub(super) fn cancel_recovered_batch_children(
    tx: &Connection,
    account: &str,
    recovered_ids: &[String],
    now: &str,
) -> Result<()> {
    for id in recovered_ids {
        let row = read_job(tx, id)?;
        if row.kind == SEND_BATCH && JobState::of(&row.state) == Some(JobState::Cancelled) {
            cancel_batch_children(tx, account, id, now, false, recovered_ids)?;
            finalize_cancelled_batch(tx, &row, now)?;
        }
    }
    Ok(())
}

impl Store {
    /// Queue an ended batch again with `data`, in which the core marked the items to send again.
    /// Only a batch that can be retried and whose logout epoch is still current is queued: one
    /// that a logout fenced never is.
    pub fn requeue_media_batch(
        &self,
        account: &str,
        id: &str,
        data: &Value,
        expected_logout_epoch: Option<&[u8]>,
    ) -> Result<MediaJobRecord> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let row = read_job(&tx, id)?;
            let ended = matches!(
                JobState::of(&row.state),
                Some(
                    JobState::Partial
                        | JobState::Failed
                        | JobState::Cancelled
                        | JobState::NeedsReview
                )
            );
            if row.kind != SEND_BATCH
                || !ended
                || !row.retryable
                || logout_fenced(&tx, expected_logout_epoch)?
            {
                bail!(codes::MEDIA_JOB_NOT_RETRYABLE);
            }
            let queued: u32 = tx.query_row(
                "SELECT count(*) FROM media_jobs WHERE state IN ('queued','running')",
                [],
                |r| r.get(0),
            )?;
            if queued >= 100 {
                return Err(crate::MediaQueueFullError.into());
            }
            let now = projection::monotonic_now(&row.updated_at);
            tx.execute(
                "UPDATE media_jobs SET state='queued',phase='queued',cancel_requested=0,\
                 error_code=NULL,retryable=0,data_json=?2,updated_at=?3 WHERE id=?1",
                params![id, serde_json::to_string(data)?, now],
            )?;
            let row = read_job(&tx, id)?;
            job_event(&tx, account, &row)?;
            tx.commit()?;
            Ok(row)
        })
    }

    /// Put a running batch back in the queue, as a single send waits queued while the account's
    /// network is suspended. False, leaving it running, when it was asked to stop or fenced by a
    /// logout: a queued job with a cancel request would never run again, and a logged-out batch
    /// must finish as cancelled instead of resuming on the next login.
    pub fn pause_media_batch(
        &self,
        account: &str,
        id: &str,
        expected_logout_epoch: Option<&[u8]>,
    ) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            if logout_fenced(&tx, expected_logout_epoch)? {
                return Ok(false);
            }
            let prev: Option<String> = tx
                .query_row(
                    "SELECT updated_at FROM media_jobs \
                     WHERE id=?1 AND kind=?2 AND state='running' AND cancel_requested=0",
                    params![id, SEND_BATCH],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(prev) = prev else {
                return Ok(false);
            };
            let now = projection::monotonic_now(&prev);
            let paused = tx.execute(
                "UPDATE media_jobs SET state='queued',updated_at=?2 \
                 WHERE id=?1 AND kind=?3 AND state='running' AND cancel_requested=0",
                params![id, now, SEND_BATCH],
            )? == 1;
            if paused {
                job_event(&tx, account, &read_job(&tx, id)?)?;
            }
            tx.commit()?;
            Ok(paused)
        })
    }

    /// Queue a batch item's failed `send` job for an automatic retry after a pre-submission
    /// transport drop, without consuming one of its manual attempts. Verifies inside one
    /// transaction that the account is not logout-fenced, the parent batch is still running
    /// and uncancelled, and the child job failed before WeChat could have accepted the message.
    pub fn requeue_batch_item_auto_retry(
        &self,
        account: &str,
        batch_id: &str,
        child_id: &str,
        expected_logout_epoch: Option<&[u8]>,
        max_auto_retries: u32,
    ) -> Result<MediaJobRecord> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            if logout_fenced(&tx, expected_logout_epoch)? {
                bail!(codes::AUTH_REQUIRED);
            }
            let batch = read_job(&tx, batch_id)?;
            if batch.kind != SEND_BATCH {
                bail!(codes::MEDIA_JOB_NOT_RETRYABLE);
            }
            if batch.cancel_requested {
                bail!(codes::MEDIA_CANCELLED);
            }
            if JobState::of(&batch.state) != Some(JobState::Running) {
                bail!(codes::MEDIA_JOB_NOT_RETRYABLE);
            }
            let child_key: String = tx.query_row(
                "SELECT idempotency_key FROM media_jobs WHERE id=?1",
                [child_id],
                |r| r.get(0),
            )?;
            let expected_prefix = format!("send:__batch:{batch_id}:");
            if !child_key.starts_with(&expected_prefix) {
                bail!(codes::MEDIA_JOB_NOT_RETRYABLE);
            }
            let old = read_job(&tx, child_id)?;
            let pre_submission =
                JobPhase::of(&old.phase).is_some_and(JobPhase::is_before_submission);
            if old.cancel_requested
                || JobKind::of(&old.kind) != Some(JobKind::Send)
                || JobState::of(&old.state) != Some(JobState::Failed)
                || !old.retryable
                || old.attempts >= 3
                || old.run_automatic_retries() >= max_auto_retries
                || old.error_code.as_deref() != Some(codes::TRANSPORT_UNAVAILABLE.as_str())
                || !pre_submission
                || has_final_submission_receipt(&old)
            {
                bail!(codes::MEDIA_JOB_NOT_RETRYABLE);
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
            projection::clear_profile_projection(&mut data);
            data[projection::PENDING_AUTO_RETRY_KEY] = Value::Bool(true);
            let now = projection::monotonic_now(&old.updated_at);
            tx.execute(
                "UPDATE media_jobs \
                 SET state='queued',cancel_requested=0,error_code=NULL,retryable=0,\
                     data_json=?2,updated_at=?3 \
                 WHERE id=?1",
                params![child_id, serde_json::to_string(&data)?, now],
            )?;
            let row = read_job(&tx, child_id)?;
            job_event(&tx, account, &row)?;
            tx.commit()?;
            Ok(row)
        })
    }

    /// Cancel any still-queued or running child `send` jobs of a batch fenced by logout.
    pub fn cancel_batch_children_for_logout(&self, account: &str, id: &str) -> Result<()> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let now = chrono::Utc::now().to_rfc3339();
            cancel_batch_children(&tx, account, id, &now, true, &[])?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Batches that may still send an item: queued, running, or ended with items to retry.
    pub fn open_media_batches(&self, account: &str) -> Result<Vec<MediaJobRecord>> {
        self.control(account, |db| {
            let mut ids = {
                let mut query = db.prepare(
                    "SELECT id FROM media_jobs \
                     WHERE state IN ('queued','running','partial','failed','cancelled','needs_review') \
                       AND kind=?1 \
                       AND (state IN ('queued','running') OR retryable=1)",
                )?;
                let rows = query.query_map([SEND_BATCH], |r| r.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            ids.sort();
            ids.iter().map(|id| read_job(db, id)).collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_plan_guard::{check_query_plans, ObservedQuery};

    #[test]
    fn batch_store_queries_pass_query_plan_guard() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let hash = "0".repeat(64);
        let data = json!({
            "result": {
                "messageIds": [],
                "items": [
                    {
                        "index": 0,
                        "kind": "image",
                        "sourceId": "s0",
                        "jobId": null,
                        "state": "pending",
                        "serverMessageId": null,
                        "messageId": null,
                        "reason": null,
                        "retryable": false
                    }
                ]
            }
        });
        store
            .create_media_job("a", "job_batch", "send:b", &hash, SEND_BATCH, &data, b"p")
            .unwrap();
        store
            .create_media_job(
                "a",
                "job_child",
                "send:__batch:job_batch:0",
                &hash,
                "send",
                &json!({}),
                b"p",
            )
            .unwrap();
        assert_eq!(store.open_media_batches("a").unwrap().len(), 1);
        assert!(store.claim_media_job("a", "job_batch").unwrap());
        assert!(store.claim_media_job("a", "job_child").unwrap());
        let mut child = store.media_job("a", "job_child").unwrap();
        child.state = "failed".into();
        child.phase = "preparing".into();
        child.retryable = true;
        child.error_code = Some(codes::TRANSPORT_UNAVAILABLE.as_str().into());
        store.save_media_job("a", &child).unwrap();
        let queued = store
            .requeue_batch_item_auto_retry("a", "job_batch", "job_child", None, 2)
            .unwrap();
        assert_eq!(queued.state, "queued");
        assert_eq!(queued.attempts, 1);
        assert!(store.claim_media_job("a", "job_child").unwrap());
        let claimed = store.media_job("a", "job_child").unwrap();
        assert_eq!(claimed.attempts, 1);
        assert_eq!(claimed.automatic_retries(), 1);
        assert_eq!(claimed.run_automatic_retries(), 1);
        // Reset child back to queued for the cancel/recover path below.
        let mut reset = claimed;
        reset.state = "queued".into();
        store.save_media_job("a", &reset).unwrap();
        assert!(store.pause_media_batch("a", "job_batch", None).unwrap());
        let cancelled = store.cancel_media_job("a", "job_batch").unwrap();
        assert_eq!(cancelled.state, "cancelled");
        assert_eq!(
            store.media_job("a", "job_child").unwrap().state,
            "cancelled"
        );
        store
            .requeue_media_batch("a", "job_batch", &data, None)
            .unwrap();
        store
            .cancel_batch_children_for_logout("a", "job_batch")
            .unwrap();
        assert!(store.claim_media_job("a", "job_batch").unwrap());
        store.cancel_media_job("a", "job_batch").unwrap();
        store.recover_media_jobs("a").unwrap();
        let stamp = chrono::Utc::now().to_rfc3339();
        store
            .control("a", |db| {
                let tx = db.transaction()?;
                clear_retryable_batches_for_logout(&tx, "a", &stamp)?;
                tx.commit()?;
                Ok(())
            })
            .unwrap();
        assert!(!store.media_job("a", "job_batch").unwrap().retryable);
        assert!(store.open_media_batches("a").unwrap().is_empty());
        let queries: Vec<_> = store
            .executed_sql()
            .iter()
            .map(ObservedQuery::from)
            .collect();
        let findings = check_query_plans(&queries).unwrap();
        assert!(findings.is_empty(), "disallowed query plans: {findings:?}");
    }

    #[test]
    fn auto_retry_store_enforces_pre_submission_guards_and_preserves_manual_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let hash = "0".repeat(64);
        store
            .create_media_job("a", "batch", "send:b", &hash, SEND_BATCH, &json!({}), b"p")
            .unwrap();
        store
            .create_media_job(
                "a",
                "child",
                "send:__batch:batch:0",
                &hash,
                "send",
                &json!({}),
                b"p",
            )
            .unwrap();
        store
            .create_media_job("a", "other", "send:other", &hash, "send", &json!({}), b"p")
            .unwrap();
        assert!(store.claim_media_job("a", "batch").unwrap());
        assert!(store.claim_media_job("a", "child").unwrap());

        let fail_child = |phase: &str, code: &str, data: Value| {
            let mut row = store.media_job("a", "child").unwrap();
            row.state = "failed".into();
            row.phase = phase.into();
            row.retryable = true;
            row.error_code = Some(code.into());
            row.data = data;
            store.save_media_job("a", &row).unwrap();
        };

        // Uncertain or non-transport failures and receipts are refused.
        for phase in [
            "reserving",
            "uploading",
            "submitting",
            "rejected",
            "completed",
        ] {
            fail_child(phase, "transport_unavailable", json!({}));
            let err = store
                .requeue_batch_item_auto_retry("a", "batch", "child", None, 2)
                .err()
                .unwrap();
            assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&err), "{phase}: {err:#}");
        }
        fail_child("preparing", "media_disconnected", json!({}));
        assert!(store
            .requeue_batch_item_auto_retry("a", "batch", "child", None, 2)
            .is_err());
        for receipt in [
            json!({"serverMessageId": "123"}),
            json!({"result": {"nativeReceipt": {"status": "needs_review"}}}),
            json!({"result": {"messageIds": ["m1"]}}),
            json!({"result": {"messageId": "m1"}}),
        ] {
            fail_child("readback", "transport_unavailable", receipt);
            assert!(store
                .requeue_batch_item_auto_retry("a", "batch", "child", None, 2)
                .is_err());
        }
        // Unrelated send job cannot be requeued under this batch.
        assert!(store
            .requeue_batch_item_auto_retry("a", "batch", "other", None, 2)
            .is_err());

        // Preparing and readback both succeed up to max_auto_retries without incrementing attempts.
        fail_child("preparing", "transport_unavailable", json!({}));
        store
            .requeue_batch_item_auto_retry("a", "batch", "child", None, 2)
            .unwrap();
        assert!(store.claim_media_job("a", "child").unwrap());
        let after_first = store.media_job("a", "child").unwrap();
        assert_eq!(after_first.attempts, 1);
        assert_eq!(after_first.automatic_retries(), 1);
        assert_eq!(after_first.run_automatic_retries(), 1);

        fail_child("readback", "transport_unavailable", after_first.data);
        store
            .requeue_batch_item_auto_retry("a", "batch", "child", None, 2)
            .unwrap();
        assert!(store.claim_media_job("a", "child").unwrap());
        let after_second = store.media_job("a", "child").unwrap();
        assert_eq!(after_second.attempts, 1);
        assert_eq!(after_second.automatic_retries(), 2);
        assert_eq!(after_second.run_automatic_retries(), 2);

        // Exhausted auto retries refuse a 3rd auto retry, but manual retry still succeeds.
        fail_child("readback", "transport_unavailable", after_second.data);
        let err = store
            .requeue_batch_item_auto_retry("a", "batch", "child", None, 2)
            .err()
            .unwrap();
        assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&err));

        let manual = store.retry_media_job("a", "child").unwrap();
        assert_eq!(manual.state, "queued");
        assert_eq!(manual.run_automatic_retries(), 0);
        assert!(store.claim_media_job("a", "child").unwrap());
        let after_manual = store.media_job("a", "child").unwrap();
        assert_eq!(after_manual.attempts, 2);
        assert_eq!(after_manual.automatic_retries(), 2);
        assert_eq!(after_manual.run_automatic_retries(), 0);

        // Logout fence and batch cancel refuse auto-retry with specific codes.
        fail_child("preparing", "transport_unavailable", after_manual.data);
        let err = store
            .requeue_batch_item_auto_retry("a", "batch", "child", Some(b"old-epoch"), 2)
            .err()
            .unwrap();
        assert!(codes::AUTH_REQUIRED.is(&err));

        // Direct child cancel returns MEDIA_JOB_NOT_RETRYABLE (not batch-wide MEDIA_CANCELLED).
        let mut child_cancelled = store.media_job("a", "child").unwrap();
        child_cancelled.cancel_requested = true;
        store.save_media_job("a", &child_cancelled).unwrap();
        let err = store
            .requeue_batch_item_auto_retry("a", "batch", "child", None, 2)
            .err()
            .unwrap();
        assert!(codes::MEDIA_JOB_NOT_RETRYABLE.is(&err));

        store.cancel_media_job("a", "batch").unwrap();
        let err = store
            .requeue_batch_item_auto_retry("a", "batch", "child", None, 2)
            .err()
            .unwrap();
        assert!(codes::MEDIA_CANCELLED.is(&err));
    }
}
