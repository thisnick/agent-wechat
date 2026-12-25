//! Send an item of a batch again when the connection dropped before its upload began.
use super::*;

/// Wait before the item is sent again. It is short because a dropped connection is mostly noticed by
/// a timeout, and the network is often back by then. It happens once: a send job allows three attempts in all,
/// and the last one is left for retrying the batch by hand after a longer outage.
const RESEND_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(1)
};
/// How often the wait looks for a cancel request or a stopping daemon.
const WAIT_STEP: Duration = Duration::from_millis(100);

/// Whether `job` ended because the connection was gone before anything was submitted. A send whose
/// outcome is unknown ends as `needs_review`, never as `failed`, so it is not sent again.
fn dropped_before_upload(job: &MediaJob) -> bool {
    JobState::of(&job.state) == Some(JobState::Failed)
        && job.retryable
        && job.reason.as_deref() == Some(codes::TRANSPORT_UNAVAILABLE.as_str())
}

impl Core {
    /// The ended job of item `index`, sent again if the connection dropped before its upload. The
    /// next item waits meanwhile, so a set keeps its order.
    pub(super) async fn resend_dropped_item(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
        index: usize,
        job: MediaJob,
        cancel: &AtomicBool,
    ) -> Result<MediaJob> {
        if !dropped_before_upload(&job) || !self.wait_to_resend(cancel).await {
            return Ok(job);
        }
        let (core, owned, batch_id, batch) = (
            self.clone(),
            account.to_owned(),
            id.to_owned(),
            plan.clone(),
        );
        match blocking(move || core.start_batch_item(&owned, &batch_id, &batch, index)).await {
            Ok(again) => {
                self.wait_media_job_for(account, &again.id, cancel, Duration::ZERO)
                    .await
            }
            // Refused after a logout: the batch then ends its items itself.
            Err(_) => Ok(job),
        }
    }

    /// False when the batch was asked to stop meanwhile; the item then stays failed and can be
    /// retried by hand. A stopping daemon ends the wait early, and the queued job resumes after
    /// the restart.
    async fn wait_to_resend(&self, cancel: &AtomicBool) -> bool {
        let until = Instant::now() + RESEND_WAIT;
        while !cancel.load(Ordering::SeqCst) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || self.stopping.load(Ordering::Acquire) {
                return true;
            }
            tokio::time::sleep(left.min(WAIT_STEP)).await;
        }
        false
    }
}
