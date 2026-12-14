//! The job of a batch send of images and videos. It only waits on its items' own send jobs,
//! which keep their own retry rules, so it is queued again, paused and resumed on its own terms.
use super::*;

/// Kind of the job that sends a batch.
const SEND_BATCH: &str = "send_batch";

impl Store {
    /// Queue an ended batch again with `data`, in which the core marked the items to send again.
    /// Only a batch that can be retried is queued: one that a logout cancelled never is.
    pub fn requeue_media_batch(
        &self,
        account: &str,
        id: &str,
        data: &Value,
    ) -> Result<MediaJobRecord> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let row = read_job(&tx, id)?;
            let ended = matches!(
                row.state.as_str(),
                "partial" | "failed" | "cancelled" | "needs_review"
            );
            if row.kind != SEND_BATCH || !ended || !row.retryable {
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
            tx.execute(
                "UPDATE media_jobs SET state='queued',phase='queued',cancel_requested=0,\
                 error_code=NULL,retryable=0,data_json=?2,updated_at=?3 WHERE id=?1",
                params![
                    id,
                    serde_json::to_string(data)?,
                    chrono::Utc::now().to_rfc3339()
                ],
            )?;
            let row = read_job(&tx, id)?;
            job_event(&tx, account, &row)?;
            tx.commit()?;
            Ok(row)
        })
    }

    /// Put a running batch back in the queue, as a single send waits queued while the account's
    /// network is suspended. False, leaving it running, when it was asked to stop: a queued job
    /// with a cancel request would never run again.
    pub fn pause_media_batch(&self, account: &str, id: &str) -> Result<bool> {
        self.control(account, |db| {
            let tx = db.transaction()?;
            let paused = tx.execute(
                "UPDATE media_jobs SET state='queued',updated_at=?2 \
                 WHERE id=?1 AND kind=?3 AND state='running' AND cancel_requested=0",
                params![id, chrono::Utc::now().to_rfc3339(), SEND_BATCH],
            )? == 1;
            if paused {
                job_event(&tx, account, &read_job(&tx, id)?)?;
            }
            tx.commit()?;
            Ok(paused)
        })
    }

    /// Batches that may still send an item: queued, running, or ended with items to retry.
    pub fn open_media_batches(&self, account: &str) -> Result<Vec<MediaJobRecord>> {
        self.control(account, |db| {
            let ids = {
                let mut query = db.prepare(
                    "SELECT id FROM media_jobs WHERE kind=?1 \
                     AND (state IN ('queued','running') OR retryable=1) ORDER BY id",
                )?;
                let rows = query.query_map([SEND_BATCH], |r| r.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            ids.iter().map(|id| read_job(db, id)).collect()
        })
    }
}
