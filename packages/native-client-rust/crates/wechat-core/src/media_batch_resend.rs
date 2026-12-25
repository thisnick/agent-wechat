//! Automatic pre-submission retry with bounded exponential backoff for batch items.
//!
//! When an item's send job ends with `transport_unavailable` before WeChat could have accepted the
//! message (`queued`, `preparing`, or post-upload `readback` prior to `submitting`), the batch
//! waits with exponential backoff (`2 s`, then `8 s`) and retries that item in place so the set
//! keeps its order. Automatic retries do not consume the item's manual retry budget, and any
//! uncertain outcome (`uploading`, `submitting`, `needs_review`) is never retried automatically.
use super::*;
use wechat_store::JobPhase;

/// Exponential backoff delays before each automatic retry of a dropped batch item.
///
/// Two automatic retries (2 s, then 8 s — 10 s total) cover a transient drop or push reconnect
/// (`push.rs` backs off 1 s -> 2 s -> 4 s -> 8 s) without stalling a large photo set during a
/// longer outage. Manual `wx media-jobs retry` remains available if both automatic retries fail.
pub(super) const RESEND_BACKOFF: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(8)];
/// Maximum automatic retries per batch run for one item.
pub(super) const MAX_AUTO_RETRIES: u32 = RESEND_BACKOFF.len() as u32;
/// How often the backoff wait checks for cancel, logout, network suspension, or shutdown.
pub(super) const WAIT_STEP: Duration = Duration::from_millis(100);

/// Outcome of attempting automatic resends for a batch item whose child job just ended.
pub(super) enum ResendOutcome {
    /// Apply `job` to the item and continue the batch normally.
    Settled(MediaJob),
    /// The user cancelled the batch during the backoff wait; apply `job` and cancel the rest.
    Cancelled(MediaJob),
    /// The daemon is stopping or media networking was suspended; pause without starting more work.
    Paused,
    /// The account logged out during the wait; fence the remaining items.
    LogoutFenced,
}

/// Action taken after observing `media_network_suspended` on a running batch.
pub(super) enum SuspendAction {
    Paused,
    LogoutFenced,
    Cancelled,
}

/// How one backoff wait ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WaitOutcome {
    Ready,
    Cancelled,
    LogoutFenced,
    Suspended,
    Stopping,
}

/// Whether `job` failed retryably with `transport_unavailable` before WeChat could accept it.
fn dropped_before_submission(job: &MediaJob) -> bool {
    JobState::of(&job.state) == Some(JobState::Failed)
        && job.retryable
        && !job.cancel_requested
        && job.server_message_id.is_none()
        && job.result["nativeReceipt"].is_null()
        && job.reason.as_deref() == Some(codes::TRANSPORT_UNAVAILABLE.as_str())
        && JobPhase::of(&job.phase).is_some_and(JobPhase::is_before_submission)
}

/// Same pre-submission check on a stored child row (used when resuming a paused batch).
pub(super) fn dropped_before_submission_record(row: &MediaJobRecord) -> bool {
    JobState::of(&row.state) == Some(JobState::Failed)
        && row.retryable
        && !row.cancel_requested
        && row.data["serverMessageId"].is_null()
        && row.data["result"]["nativeReceipt"].is_null()
        && row.error_code.as_deref() == Some(codes::TRANSPORT_UNAVAILABLE.as_str())
        && JobPhase::of(&row.phase).is_some_and(JobPhase::is_before_submission)
}

/// Whether a paused batch resuming at an `Item::Sending` child can run another automatic retry.
pub(super) fn can_resume_auto_retry(row: &MediaJobRecord) -> bool {
    dropped_before_submission_record(row)
        && row.attempts < 3
        && row.run_automatic_retries() < MAX_AUTO_RETRIES
}

impl Core {
    /// Check `media_network_suspended` on the blocking pool so async batch tasks never block
    /// Tokio workers on SQLite.
    pub(super) async fn is_media_network_suspended(
        self: &Arc<Self>,
        account: &str,
    ) -> Result<bool> {
        let (core, owned) = (self.clone(), account.to_owned());
        blocking(move || core.media_network_suspended(&owned)).await
    }

    /// Pause a running batch when media networking is suspended, or resolve a racing logout/cancel.
    pub(super) async fn pause_or_finish_suspended_batch(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
        cancel: &AtomicBool,
    ) -> Result<SuspendAction> {
        let (core, owned, job, epoch) = (
            self.clone(),
            account.to_owned(),
            id.to_owned(),
            plan.logout_epoch.clone(),
        );
        if blocking(move || core.store.pause_media_batch(&owned, &job, epoch.as_deref())).await? {
            return Ok(SuspendAction::Paused);
        }
        if self.is_batch_logout_fenced(account, plan).await? {
            return Ok(SuspendAction::LogoutFenced);
        }
        cancel.store(true, Ordering::SeqCst);
        Ok(SuspendAction::Cancelled)
    }

    /// Best-effort pause of a running batch on daemon shutdown so it stays queued/resumable
    /// without starting any new child work.
    pub(super) async fn pause_batch_on_stop(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
    ) {
        let (core, owned, job, epoch) = (
            self.clone(),
            account.to_owned(),
            id.to_owned(),
            plan.logout_epoch.clone(),
        );
        let _ =
            blocking(move || core.store.pause_media_batch(&owned, &job, epoch.as_deref())).await;
    }

    /// Apply the existing child's state when a batch cancel raced with starting item `index`, or
    /// mark item `index` cancelled if no child job exists yet.
    pub(super) async fn apply_existing_or_cancelled_item(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        index: usize,
        result: &mut MediaBatchResult,
    ) -> Result<()> {
        let (core, owned, batch_id) = (self.clone(), account.to_owned(), id.to_owned());
        let existing = blocking(move || {
            let key = format!("send:__batch:{batch_id}:{index}");
            Ok(core
                .store
                .media_job_by_key(&owned, &key)
                .ok()
                .map(|row| public_job(&owned, &row)))
        })
        .await?;
        if let Some(existing) = existing {
            apply_item_job(&mut result.items[index], &existing);
        } else {
            let item = &mut result.items[index];
            item.state = Item::Cancelled;
            item.reason = Some(codes::MEDIA_CANCELLED.as_str().into());
            item.retryable = true;
        }
        Ok(())
    }

    /// Automatically retry item `index` with exponential backoff while its child job failed before
    /// WeChat could accept the message. The next item waits meanwhile so a set keeps its order.
    pub(super) async fn resend_dropped_item(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
        index: usize,
        mut job: MediaJob,
        cancel: &AtomicBool,
    ) -> Result<ResendOutcome> {
        loop {
            if !dropped_before_submission(&job) {
                return Ok(ResendOutcome::Settled(job));
            }
            let used = self.child_run_auto_retries(account, &job.id).await?;
            let Some(&delay) = RESEND_BACKOFF.get(used as usize) else {
                return Ok(ResendOutcome::Settled(job));
            };
            match self
                .wait_for_resend_backoff(account, id, plan, delay, cancel)
                .await?
            {
                WaitOutcome::Ready => {}
                WaitOutcome::Cancelled => {
                    cancel.store(true, Ordering::SeqCst);
                    return Ok(ResendOutcome::Cancelled(job));
                }
                WaitOutcome::LogoutFenced => return Ok(ResendOutcome::LogoutFenced),
                WaitOutcome::Suspended => {
                    return match self
                        .pause_or_finish_suspended_batch(account, id, plan, cancel)
                        .await?
                    {
                        SuspendAction::Paused => Ok(ResendOutcome::Paused),
                        SuspendAction::LogoutFenced => Ok(ResendOutcome::LogoutFenced),
                        SuspendAction::Cancelled => Ok(ResendOutcome::Cancelled(job)),
                    };
                }
                WaitOutcome::Stopping => {
                    self.pause_batch_on_stop(account, id, plan).await;
                    return Ok(ResendOutcome::Paused);
                }
            }
            let (core, owned, batch_id, batch) = (
                self.clone(),
                account.to_owned(),
                id.to_owned(),
                plan.clone(),
            );
            let started = blocking(move || {
                core.start_batch_item_auto_retry(&owned, &batch_id, &batch, index)
            })
            .await;
            let again = match started {
                Ok(again) => again,
                Err(error) if codes::MEDIA_WORKER_STOPPING.is(&error) => {
                    self.pause_batch_on_stop(account, id, plan).await;
                    return Ok(ResendOutcome::Paused);
                }
                Err(error) if codes::AUTH_REQUIRED.is(&error) => {
                    return Ok(ResendOutcome::LogoutFenced);
                }
                Err(error) if codes::MEDIA_CANCELLED.is(&error) => {
                    cancel.store(true, Ordering::SeqCst);
                    return Ok(ResendOutcome::Cancelled(job));
                }
                Err(error) if codes::MEDIA_DISCONNECTED.is(&error) => {
                    return match self
                        .pause_or_finish_suspended_batch(account, id, plan, cancel)
                        .await?
                    {
                        SuspendAction::Paused => Ok(ResendOutcome::Paused),
                        SuspendAction::LogoutFenced => Ok(ResendOutcome::LogoutFenced),
                        SuspendAction::Cancelled => Ok(ResendOutcome::Cancelled(job)),
                    };
                }
                Err(error) if codes::MEDIA_JOB_NOT_RETRYABLE.is(&error) => {
                    // The child may have been retried or cancelled directly during the wait;
                    // re-read it so we wait if active or record its current settled state.
                    let (core, owned, child_id) =
                        (self.clone(), account.to_owned(), job.id.clone());
                    let current = blocking(move || core.media_job(&owned, &child_id)).await?;
                    if matches!(
                        JobState::of(&current.state),
                        Some(JobState::Queued | JobState::Running)
                    ) {
                        current
                    } else {
                        return Ok(ResendOutcome::Settled(current));
                    }
                }
                Err(error) if codes::MEDIA_QUEUE_FULL.is_in(&error) => {
                    return Ok(ResendOutcome::Settled(job));
                }
                Err(error) => return Err(error),
            };
            job = self
                .wait_media_job_for(account, &again.id, cancel, Duration::ZERO)
                .await?;
            if matches!(
                JobState::of(&job.state),
                Some(JobState::Queued | JobState::Running)
            ) {
                return Ok(ResendOutcome::Settled(job));
            }
        }
    }

    async fn child_run_auto_retries(self: &Arc<Self>, account: &str, job_id: &str) -> Result<u32> {
        let (core, owned, id) = (self.clone(), account.to_owned(), job_id.to_owned());
        blocking(move || Ok(core.store.media_job(&owned, &id)?.run_automatic_retries())).await
    }

    fn start_batch_item_auto_retry(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &BatchPlan,
        index: usize,
    ) -> Result<MediaJob> {
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            codes::MEDIA_WORKER_STOPPING
        );
        ensure!(
            !self.batch_fenced_by_logout(account, plan)?,
            codes::AUTH_REQUIRED
        );
        ensure!(
            !self.media_network_suspended(account)?,
            codes::MEDIA_DISCONNECTED
        );
        let key = format!("send:__batch:{id}:{index}");
        let existing = self.store.media_job_by_key(account, &key)?;
        let row = self.store.requeue_batch_item_auto_retry(
            account,
            id,
            &existing.id,
            plan.logout_epoch.as_deref(),
            MAX_AUTO_RETRIES,
        )?;
        self.spawn_media_worker(account, &row.id);
        Ok(public_job(account, &row))
    }

    async fn resend_wait_interrupt(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
        cancel: &AtomicBool,
    ) -> Result<Option<WaitOutcome>> {
        if self.stopping.load(Ordering::Acquire) {
            return Ok(Some(WaitOutcome::Stopping));
        }
        if cancel.load(Ordering::SeqCst) {
            return Ok(Some(WaitOutcome::Cancelled));
        }
        let (core, owned, job_id, batch) = (
            self.clone(),
            account.to_owned(),
            id.to_owned(),
            plan.clone(),
        );
        blocking(move || {
            if core.batch_fenced_by_logout(&owned, &batch)? {
                return Ok(Some(WaitOutcome::LogoutFenced));
            }
            if core.store.media_job(&owned, &job_id)?.cancel_requested {
                return Ok(Some(WaitOutcome::Cancelled));
            }
            if core.media_network_suspended(&owned)? {
                return Ok(Some(WaitOutcome::Suspended));
            }
            Ok(None)
        })
        .await
    }

    async fn wait_for_resend_backoff(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
        delay: Duration,
        cancel: &AtomicBool,
    ) -> Result<WaitOutcome> {
        if let Some(interrupt) = self
            .resend_wait_interrupt(account, id, plan, cancel)
            .await?
        {
            return Ok(interrupt);
        }
        #[cfg(test)]
        {
            if let Some(clock) = self.media_projection_hooks.batch_resend.clock() {
                return self
                    .wait_with_manual_clock(account, id, plan, delay, cancel, clock)
                    .await;
            }
            let mut elapsed = Duration::ZERO;
            while elapsed < delay {
                tokio::task::yield_now().await;
                elapsed = (elapsed + WAIT_STEP).min(delay);
                if let Some(interrupt) = self
                    .resend_wait_interrupt(account, id, plan, cancel)
                    .await?
                {
                    return Ok(interrupt);
                }
            }
            Ok(WaitOutcome::Ready)
        }
        #[cfg(not(test))]
        {
            let deadline = tokio::time::Instant::now() + delay;
            loop {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() {
                    return Ok(WaitOutcome::Ready);
                }
                tokio::time::sleep(left.min(WAIT_STEP)).await;
                if let Some(interrupt) = self
                    .resend_wait_interrupt(account, id, plan, cancel)
                    .await?
                {
                    return Ok(interrupt);
                }
            }
        }
    }

    #[cfg(test)]
    async fn wait_with_manual_clock(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
        delay: Duration,
        cancel: &AtomicBool,
        clock: ControlledWaitHandle,
    ) -> Result<WaitOutcome> {
        let deadline = clock.now() + delay;
        clock.begin_wait(delay);
        loop {
            let now = clock.now();
            if now >= deadline {
                clock.end_wait();
                return Ok(WaitOutcome::Ready);
            }
            let target = (now + WAIT_STEP).min(deadline);
            if !clock.wait_until(target).await {
                clock.end_wait();
                return Ok(WaitOutcome::Stopping);
            }
            if let Some(interrupt) = self
                .resend_wait_interrupt(account, id, plan, cancel)
                .await?
            {
                clock.end_wait();
                return Ok(interrupt);
            }
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct ResendTestHooks {
    clock: std::sync::Mutex<Option<ControlledWaitHandle>>,
}

#[cfg(test)]
#[derive(Clone)]
struct ControlledWaitHandle {
    now_rx: tokio::sync::watch::Receiver<Duration>,
    wait_tx: tokio::sync::mpsc::UnboundedSender<Duration>,
    sleeping_tx: tokio::sync::watch::Sender<Option<Duration>>,
}

#[cfg(test)]
impl ControlledWaitHandle {
    fn now(&self) -> Duration {
        *self.now_rx.borrow()
    }

    fn begin_wait(&self, delay: Duration) {
        let _ = self.wait_tx.send(delay);
    }

    fn end_wait(&self) {
        self.sleeping_tx.send_replace(None);
    }

    async fn wait_until(&self, target: Duration) -> bool {
        self.sleeping_tx.send_replace(Some(target));
        let mut rx = self.now_rx.clone();
        let ready = rx.wait_for(|now| *now >= target).await.is_ok();
        ready
    }
}

/// Controllable virtual clock for testing batch resend backoff without wall-clock sleeps.
#[cfg(test)]
pub(crate) struct ManualResendClock {
    now_tx: tokio::sync::watch::Sender<Duration>,
    wait_rx: tokio::sync::mpsc::UnboundedReceiver<Duration>,
    sleeping_rx: tokio::sync::watch::Receiver<Option<Duration>>,
}

#[cfg(test)]
impl ResendTestHooks {
    pub(crate) fn install_clock(&self) -> ManualResendClock {
        let (now_tx, now_rx) = tokio::sync::watch::channel(Duration::ZERO);
        let (wait_tx, wait_rx) = tokio::sync::mpsc::unbounded_channel();
        let (sleeping_tx, sleeping_rx) = tokio::sync::watch::channel(None);
        *self.clock.lock().unwrap() = Some(ControlledWaitHandle {
            now_rx,
            wait_tx,
            sleeping_tx,
        });
        ManualResendClock {
            now_tx,
            wait_rx,
            sleeping_rx,
        }
    }

    fn clock(&self) -> Option<ControlledWaitHandle> {
        self.clock.lock().unwrap().clone()
    }
}

#[cfg(test)]
impl ManualResendClock {
    /// Wait until the batch enters the next backoff wait and parks on its first step.
    pub(crate) async fn next_wait(&mut self) -> Duration {
        let delay = tokio::time::timeout(Duration::from_secs(10), self.wait_rx.recv())
            .await
            .expect("batch did not enter backoff wait")
            .expect("backoff wait channel closed");
        let now = *self.now_tx.borrow();
        tokio::time::timeout(
            Duration::from_secs(10),
            self.sleeping_rx
                .wait_for(|target| target.is_some_and(|t| t > now)),
        )
        .await
        .expect("backoff wait did not park on virtual clock")
        .unwrap();
        delay
    }

    /// Advance virtual time by `delta`.
    pub(crate) fn advance(&self, delta: Duration) {
        self.now_tx.send_modify(|now| *now += delta);
    }

    /// Advance virtual time by `delta` and wait until the backoff loop finishes checking
    /// interrupts and parks on the next step (proving it has not exited the wait yet).
    pub(crate) async fn advance_and_settle(&mut self, delta: Duration) {
        let mut new_now = Duration::ZERO;
        self.now_tx.send_modify(|now| {
            *now += delta;
            new_now = *now;
        });
        tokio::time::timeout(
            Duration::from_secs(10),
            self.sleeping_rx
                .wait_for(|target| target.is_some_and(|t| t > new_now)),
        )
        .await
        .expect("backoff wait exited earlier than expected")
        .unwrap();
    }

    /// Return any backoff waits entered so far without blocking.
    pub(crate) fn try_next_wait(&mut self) -> Option<Duration> {
        self.wait_rx.try_recv().ok()
    }
}

#[cfg(test)]
#[path = "media_batch_resend_tests.rs"]
mod tests;
