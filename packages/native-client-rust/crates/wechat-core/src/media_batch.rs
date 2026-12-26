//! Send several images and videos to one chat as one job, optionally shown as one set.
//!
//! A `send_batch` job holds the request. It sends each item as an ordinary `send` job keyed
//! `__batch:{job}:{index}`, one at a time: an item starts only after the previous item's job has
//! ended, as the official client waits for each upload's reply. An item whose connection drops
//! before WeChat could have accepted the message is retried automatically with bounded exponential
//! backoff before moving on; a failed item does not stop the batch. Items of a set all carry the
//! batch's [`MediaGroup`] in their sealed plan, each with its own expiry 14 days after its message
//! time.
//!
//! The batch job never talks to WeChat itself, so it runs outside the account's one-at-a-time
//! media slot that its items need. It resumes after a restart: an item whose job exists is waited
//! for or read, never queued twice. Retrying the batch sends again only items that failed or were
//! cancelled and whose own job can be retried, never an item whose outcome is unknown.
use super::*;
use crate::media_types::MediaBatchItemState as Item;
use crate::runtime::forwards::{extract_media_job_message_id, extract_media_job_server_id};
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use wechat_protocol::media_send::{MediaGroup, MediaQuote};

#[path = "media_batch_resend.rs"]
pub(in crate::media) mod resend;

/// Fewest and most items of one batch. 99 is the most the official mobile client lets one pick
/// for a chat.
const ITEMS: std::ops::RangeInclusive<usize> = 2..=99;
/// The official client marks every item of a set to expire 14 days after it is sent, its default
/// for both images and videos.
pub(super) const SET_EXPIRY_SECONDS: u32 = 14 * 86_400;
/// How long an ending batch waits in all for the messages of its accepted items to reach the
/// profile, as a forward waits for its media. The last item's message usually arrives just after
/// its job ends.
const MESSAGE_WAIT: Duration = Duration::from_secs(5);
/// How often a running batch looks for a cancel request to pass on to the item being sent.
const CANCEL_POLL: Duration = Duration::from_secs(1);
/// Error code recorded on items and batches stopped before submission by a logout.
const LOGOUT_BEFORE_SUBMISSION: &str = "logout_before_submission";

/// Run store work on the blocking pool.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .context(codes::MEDIA_WORKER_STOPPED)?
}

/// The sealed request of a batch.
#[derive(Serialize, Deserialize)]
struct BatchPlan {
    request: MediaBatchSendRequest,
    /// The set's ID and count. Each item's job adds its own expiry.
    media_group: Option<MediaGroup>,
    /// Compact reply reference attached to the first item only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_quote: Option<MediaQuote>,
    /// Size of each item's primary upload, for progress.
    item_bytes: Vec<u64>,
    /// Account `logout-epoch` when the batch was queued; any logout after this fences it.
    #[serde(default)]
    logout_epoch: Option<Vec<u8>>,
}

/// Outcome of running a batch's send loop.
enum BatchRun {
    Paused,
    Finished {
        logout_fenced: bool,
        cancelled_during_wait: bool,
    },
}

/// The media job states a batch reads from its items' jobs or ends in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum JobState {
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
    /// A job's state, or `None` for one this crate does not recognize.
    pub(super) fn of(state: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(state.into())).ok()
    }

    /// Whether a job in this state has ended (`queued` and `running` are active).
    pub(super) fn is_settled(self) -> bool {
        match self {
            Self::Queued | Self::Running => false,
            Self::Available
            | Self::Accepted
            | Self::Partial
            | Self::NeedsReview
            | Self::Cancelled
            | Self::Expired
            | Self::Unsupported
            | Self::Failed => true,
        }
    }

    fn name(self) -> Result<String> {
        Ok(serde_json::from_value(serde_json::to_value(self)?)?)
    }

    /// How a batch with these items ended. `cancelled` is whether its job was asked to stop.
    fn ended(
        items: &[MediaBatchItemOutcome],
        cancelled: bool,
        cancelled_during_wait: bool,
    ) -> Self {
        let has = |state: Item| items.iter().any(|item| item.state == state);
        let accepted = items
            .iter()
            .filter(|item| item.state == Item::Accepted)
            .count();
        if has(Item::NeedsReview) {
            Self::NeedsReview
        } else if accepted == items.len() {
            Self::Accepted
        } else if cancelled && (has(Item::Cancelled) || cancelled_during_wait) {
            Self::Cancelled
        } else if accepted == 0 {
            Self::Failed
        } else {
            Self::Partial
        }
    }

    /// The ended batch's own error code: the first reason of an item that ended this way.
    fn reason(self, items: &[MediaBatchItemOutcome]) -> Option<String> {
        let first = |state: Item| {
            items
                .iter()
                .find(|item| item.state == state)
                .and_then(|item| item.reason.clone())
        };
        match self {
            Self::NeedsReview => first(Item::NeedsReview),
            Self::Cancelled => Some(codes::MEDIA_CANCELLED.as_str().into()),
            Self::Partial | Self::Failed => first(Item::Failed).or_else(|| first(Item::Cancelled)),
            _ => None,
        }
    }
}

/// Record where an item stands from its own send job.
fn apply_item_job(item: &mut MediaBatchItemOutcome, job: &MediaJob) {
    let (state, retryable) = match JobState::of(&job.state) {
        Some(JobState::Accepted) => (Item::Accepted, false),
        Some(JobState::Queued | JobState::Running) => (Item::Sending, false),
        Some(JobState::Failed | JobState::Expired | JobState::Unsupported) => {
            (Item::Failed, job.retryable)
        }
        Some(JobState::Cancelled) => (Item::Cancelled, job.retryable),
        // `needs_review` and anything this batch does not know: never send it again.
        _ => (Item::NeedsReview, false),
    };
    item.job_id = Some(job.id.clone());
    item.state = state;
    item.retryable = retryable;
    item.server_message_id = extract_media_job_server_id(job);
    item.message_id = extract_media_job_message_id(job);
    item.reason = match state {
        Item::Accepted | Item::Sending | Item::Pending => None,
        _ => Some(
            job.reason
                .clone()
                .unwrap_or_else(|| codes::SUBMISSION_OUTCOME_UNKNOWN.as_str().into()),
        ),
    };
}

/// Write the batch's progress into its job record.
fn record_progress(
    row: &mut MediaJobRecord,
    plan: &BatchPlan,
    result: &mut MediaBatchResult,
    auto_retries_suppressed: bool,
) -> Result<()> {
    result.message_ids = result
        .items
        .iter()
        .filter_map(|item| item.message_id.clone())
        .collect();
    let done: u64 = result
        .items
        .iter()
        .zip(&plan.item_bytes)
        .filter(|(item, _)| item.state == Item::Accepted)
        .map(|(_, bytes)| bytes)
        .sum();
    row.data["completedBytes"] = done.into();
    row.data["result"] = serde_json::to_value(&*result)?;
    resend::set_batch_auto_retries_suppressed(&mut row.data, auto_retries_suppressed);
    Ok(())
}

struct CheckedMediaBatchSend {
    request: MediaBatchSendRequest,
    as_set: bool,
    item_bytes: Vec<u64>,
    hash: String,
}

enum PreparedMediaBatchSend {
    Replay(MediaJob),
    Ready(CheckedMediaBatchSend),
}

impl Core {
    fn prepare_media_batch_send(
        &self,
        account: &str,
        key: &str,
        request: MediaBatchSendRequest,
    ) -> Result<PreparedMediaBatchSend> {
        let count = request.items.len();
        ensure!(
            ITEMS.contains(&count)
                && request
                    .items
                    .iter()
                    .all(|item| matches!(item.kind, MediaKind::Image | MediaKind::Video)),
            codes::INVALID_MEDIA_BATCH
        );
        let as_set = request.as_set.unwrap_or(false);
        ensure!(
            !as_set || count >= MediaGroup::MIN_COUNT as usize,
            codes::MEDIA_SET_TOO_SMALL
        );
        if let Some(quote) = &request.quote {
            quote.validate()?;
        }
        self.admit_send_key(account, key)?;
        let mut hashes = Vec::with_capacity(count);
        let mut item_bytes = Vec::with_capacity(count);
        for item in &request.items {
            let checked = self.check_media_send(account, item.send_request(&request.thread_id))?;
            hashes.push(checked.hash);
            item_bytes.push(checked.primary_bytes);
        }
        let mut normalized = json!({"kind":SEND_BATCH_KIND,"asSet":as_set,"items":hashes});
        if let Some(quote) = &request.quote {
            normalized["quote"] = serde_json::to_value(quote)?;
        }
        let hash = digest(&serde_json::to_vec(&normalized)?);
        let job_key = format!("send:{key}");
        if let Some(row) = self.store.find_media_job(account, &job_key, &hash)? {
            return Ok(PreparedMediaBatchSend::Replay(public_job(account, &row)));
        }
        Ok(PreparedMediaBatchSend::Ready(CheckedMediaBatchSend {
            request,
            as_set,
            item_bytes,
            hash,
        }))
    }

    fn commit_media_batch_send(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        checked: CheckedMediaBatchSend,
        media_quote: Option<MediaQuote>,
    ) -> Result<MediaJob> {
        let CheckedMediaBatchSend {
            request,
            as_set,
            item_bytes,
            hash,
        } = checked;
        let count = request.items.len();
        let job_key = format!("send:{key}");
        let media_group = if as_set {
            Some(MediaGroup::new(uuid::Uuid::new_v4(), count as u32)?)
        } else {
            None
        };
        let result = MediaBatchResult {
            message_ids: vec![],
            media_group: media_group.map(|group| MediaBatchGroup {
                id: group.id().to_string(),
                count: group.count(),
            }),
            items: request
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| MediaBatchItemOutcome {
                    index: index as u32,
                    kind: item.kind,
                    source_id: item.source_id.clone(),
                    job_id: None,
                    state: Item::Pending,
                    server_message_id: None,
                    message_id: None,
                    reason: None,
                    retryable: false,
                })
                .collect(),
        };
        let data = json!({
            "threadId": request.thread_id,
            "completedBytes": 0,
            "totalBytes": item_bytes.iter().sum::<u64>(),
            "result": result,
        });
        let id = format!("job_{}", uuid::Uuid::new_v4());
        let logout_epoch = self.store.runtime(account, "logout-epoch")?;
        let plan = BatchPlan {
            request: request.sealed(),
            media_group,
            media_quote,
            item_bytes,
            logout_epoch,
        };
        let payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(&plan)?,
        )?;
        let (row, new) = self.store.create_media_job(
            account,
            &id,
            &job_key,
            &hash,
            SEND_BATCH_KIND,
            &data,
            &payload,
        )?;
        if new {
            self.spawn_media_worker(account, &row.id);
        }
        Ok(public_job(account, &row))
    }

    /// Queue a batch of images and videos. Every item and upload is checked first, so a batch
    /// with an invalid item sends nothing. An identical idempotency key replays before touching
    /// the profile; new quoted batches resolve their reference on a read view.
    pub async fn send_media_batch(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: MediaBatchSendRequest,
    ) -> Result<MediaJob> {
        if request.quote.is_none() {
            let (core, owned_account, owned_key) =
                (self.clone(), account.to_owned(), key.to_owned());
            return blocking(move || {
                match core.prepare_media_batch_send(&owned_account, &owned_key, request)? {
                    PreparedMediaBatchSend::Replay(job) => Ok(job),
                    PreparedMediaBatchSend::Ready(checked) => {
                        core.commit_media_batch_send(&owned_account, &owned_key, checked, None)
                    }
                }
            })
            .await;
        }
        let (core, owned_account, owned_key) = (self.clone(), account.to_owned(), key.to_owned());
        let checked = match blocking(move || {
            core.prepare_media_batch_send(&owned_account, &owned_key, request)
        })
        .await?
        {
            PreparedMediaBatchSend::Replay(job) => return Ok(job),
            PreparedMediaBatchSend::Ready(checked) => checked,
        };
        let reference = checked
            .request
            .quote
            .clone()
            .context(codes::INVALID_QUOTE_REFERENCE)?;
        let owned_account = account.to_owned();
        let thread_id = checked.request.thread_id.clone();
        let media_quote = self
            .read(account, move |view| {
                view.resolve_media_quote(&owned_account, &thread_id, &reference, true)
            })
            .await?;
        let (core, owned_account, owned_key) = (self.clone(), account.to_owned(), key.to_owned());
        blocking(move || {
            core.admit_send_key(&owned_account, &owned_key)?;
            core.commit_media_batch_send(&owned_account, &owned_key, checked, Some(media_quote))
        })
        .await
    }

    /// Whether the account is logged out or has logged out since this batch was queued.
    fn batch_fenced_by_logout(&self, account: &str, plan: &BatchPlan) -> Result<bool> {
        Ok(self.store.runtime(account, "logged-out")?.is_some()
            || self.store.runtime(account, "logout-epoch")? != plan.logout_epoch)
    }

    /// Queue an ended batch again to send its failed and cancelled items that can be retried,
    /// under the same set.
    pub(super) fn retry_media_batch(self: &Arc<Self>, account: &str, id: &str) -> Result<MediaJob> {
        let row = self.store.media_job(account, id)?;
        ensure!(!row.payload.is_empty(), codes::MEDIA_JOB_NOT_RETRYABLE);
        let plan: BatchPlan = serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("media-job:{id}"),
            &row.payload,
        )?)?;
        ensure!(
            !self.batch_fenced_by_logout(account, &plan)?,
            codes::MEDIA_JOB_NOT_RETRYABLE
        );
        let mut result: MediaBatchResult = serde_json::from_value(row.data["result"].clone())?;
        let mut again = false;
        for item in &mut result.items {
            let resend = matches!(item.state, Item::Failed | Item::Cancelled) && item.retryable;
            if resend || matches!(item.state, Item::Pending | Item::Sending) {
                again = true;
                item.state = Item::Pending;
                item.reason = None;
                item.retryable = false;
            }
        }
        ensure!(again, codes::MEDIA_JOB_NOT_RETRYABLE);
        let mut data = row.data.clone();
        data["result"] = serde_json::to_value(&result)?;
        resend::set_batch_auto_retries_suppressed(&mut data, false);
        let row =
            self.store
                .requeue_media_batch(account, id, &data, plan.logout_epoch.as_deref())?;
        self.spawn_media_worker(account, id);
        Ok(public_job(account, &row))
    }

    /// Send the batch's pending items, then record how it ended. Returns early, leaving the job
    /// to resume, when the daemon stops or the account's network is suspended.
    pub(super) async fn run_media_batch(self: Arc<Self>, account: &str, id: &str) -> Result<()> {
        if self.stopping.load(Ordering::Acquire) {
            return Ok(());
        }
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        let Some((plan, mut result, mut auto_retries_suppressed)) = blocking(move || {
            if core.stopping.load(Ordering::Acquire) || core.media_network_suspended(&owned)? {
                return Ok(None);
            }
            if !core.store.claim_media_job(&owned, &job)? {
                return Ok(None);
            }
            let row = core.store.media_job(&owned, &job)?;
            let plan: BatchPlan = serde_json::from_slice(&core.vault.open_record(
                &owned,
                &format!("media-job:{job}"),
                &row.payload,
            )?)?;
            let result: MediaBatchResult = serde_json::from_value(row.data["result"].clone())?;
            let suppressed = resend::batch_auto_retries_suppressed(&row.data);
            Ok(Some((plan, result, suppressed)))
        })
        .await?
        else {
            return Ok(());
        };
        let plan = Arc::new(plan);
        let cancel = Arc::new(AtomicBool::new(false));
        let watcher = tokio::spawn(self.clone().watch_batch_cancel(
            account.to_owned(),
            id.to_owned(),
            cancel.clone(),
        ));
        let sent = self
            .send_batch_items(
                account,
                id,
                &plan,
                &mut result,
                &cancel,
                &mut auto_retries_suppressed,
            )
            .await;
        watcher.abort();
        let BatchRun::Finished {
            logout_fenced,
            cancelled_during_wait,
        } = sent?
        else {
            return Ok(());
        };
        self.await_item_messages(account, &mut result, &cancel, logout_fenced)
            .await?;
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        blocking(move || {
            core.finish_media_batch(
                &owned,
                &job,
                &plan,
                &mut result,
                logout_fenced,
                cancelled_during_wait,
                auto_retries_suppressed,
            )
        })
        .await
    }

    /// Send each pending item in order. Returns [`BatchRun::Paused`] when the batch must stop and
    /// resume later.
    async fn send_batch_items(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
        result: &mut MediaBatchResult,
        cancel: &AtomicBool,
        auto_retries_suppressed: &mut bool,
    ) -> Result<BatchRun> {
        let mut cancelled_during_wait = false;
        for index in 0..result.items.len() {
            if !matches!(result.items[index].state, Item::Pending | Item::Sending) {
                continue;
            }
            if self.is_batch_logout_fenced(account, plan).await? {
                return self
                    .finish_logout_fenced_items(account, id, index, result, cancelled_during_wait)
                    .await;
            }
            if !cancel.load(Ordering::SeqCst) && self.is_media_network_suspended(account).await? {
                match self
                    .pause_or_finish_suspended_batch(account, id, plan, cancel)
                    .await?
                {
                    resend::SuspendAction::Paused => return Ok(BatchRun::Paused),
                    resend::SuspendAction::LogoutFenced => {
                        return self
                            .finish_logout_fenced_items(
                                account,
                                id,
                                index,
                                result,
                                cancelled_during_wait,
                            )
                            .await;
                    }
                    resend::SuspendAction::Cancelled => {}
                }
            }
            if cancel.load(Ordering::SeqCst) && result.items[index].state == Item::Pending {
                // Not started in this run; an item being sent is cancelled through its own job.
                let item = &mut result.items[index];
                item.state = Item::Cancelled;
                item.reason = Some(codes::MEDIA_CANCELLED.as_str().into());
                item.retryable = true;
                continue;
            }
            if self.stopping.load(Ordering::Acquire) {
                self.pause_batch_on_stop(account, id, plan).await;
                return Ok(BatchRun::Paused);
            }
            let item_state = result.items[index].state;
            let suppressed = *auto_retries_suppressed;
            let (core, owned, job, batch) = (
                self.clone(),
                account.to_owned(),
                id.to_owned(),
                plan.clone(),
            );
            let started = blocking(move || {
                core.start_batch_item(&owned, &job, &batch, index, item_state, suppressed)
            })
            .await;
            let job = match started {
                Ok(job) => {
                    #[cfg(test)]
                    self.media_projection_hooks
                        .mark_batch_item_started(id, index);
                    job
                }
                Err(error) => {
                    match self
                        .handle_start_batch_item_error(
                            account,
                            id,
                            plan,
                            index,
                            result,
                            cancel,
                            &mut cancelled_during_wait,
                            *auto_retries_suppressed,
                            error,
                        )
                        .await?
                    {
                        resend::StartItemErrorAction::Continue => continue,
                        resend::StartItemErrorAction::Paused => return Ok(BatchRun::Paused),
                        resend::StartItemErrorAction::LogoutFenced => {
                            return self
                                .finish_logout_fenced_items(
                                    account,
                                    id,
                                    index,
                                    result,
                                    cancelled_during_wait,
                                )
                                .await;
                        }
                    }
                }
            };
            apply_item_job(&mut result.items[index], &job);
            self.note_settled_item_for_suppression(
                account,
                result.items[index].state,
                &job,
                auto_retries_suppressed,
            )
            .await?;
            self.save_batch_progress(account, id, plan, result, *auto_retries_suppressed)
                .await?;
            if result.items[index].state != Item::Sending {
                continue;
            }
            // The next item waits only for this one to end, as the official client does; the
            // message ID is read again when the batch finishes.
            let done = self
                .wait_media_job_for(account, &job.id, cancel, Duration::ZERO)
                .await?;
            let done = match self
                .resend_dropped_item(
                    account,
                    id,
                    plan,
                    index,
                    done,
                    cancel,
                    auto_retries_suppressed,
                )
                .await?
            {
                resend::ResendOutcome::Settled(done) => done,
                resend::ResendOutcome::Cancelled(done) => {
                    cancelled_during_wait = true;
                    done
                }
                resend::ResendOutcome::Paused => return Ok(BatchRun::Paused),
                resend::ResendOutcome::LogoutFenced => {
                    return self
                        .finish_logout_fenced_items(account, id, index, result, true)
                        .await;
                }
            };
            apply_item_job(&mut result.items[index], &done);
            if result.items[index].state == Item::Sending {
                // The daemon is stopping; the item's job resumes on its own.
                self.pause_batch_on_stop(account, id, plan).await;
                return Ok(BatchRun::Paused);
            }
            if result.items[index].state == Item::Accepted {
                *auto_retries_suppressed = false;
            }
            self.save_batch_progress(account, id, plan, result, *auto_retries_suppressed)
                .await?;
        }
        let logout_fenced = self.is_batch_logout_fenced(account, plan).await?;
        Ok(BatchRun::Finished {
            logout_fenced,
            cancelled_during_wait,
        })
    }

    async fn is_batch_logout_fenced(
        self: &Arc<Self>,
        account: &str,
        plan: &Arc<BatchPlan>,
    ) -> Result<bool> {
        let (core, owned, batch) = (self.clone(), account.to_owned(), plan.clone());
        blocking(move || core.batch_fenced_by_logout(&owned, &batch)).await
    }

    /// Cancel any still-queued or running child jobs and mark all remaining items stopped by
    /// logout, never retryable.
    async fn finish_logout_fenced_items(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        start: usize,
        result: &mut MediaBatchResult,
        cancelled_during_wait: bool,
    ) -> Result<BatchRun> {
        let (core, owned, job) = (self.clone(), account.to_owned(), id.to_owned());
        blocking(move || core.store.cancel_batch_children_for_logout(&owned, &job)).await?;
        let cancel_now = AtomicBool::new(true);
        for index in start..result.items.len() {
            match result.items[index].state {
                Item::Pending => {
                    let item = &mut result.items[index];
                    item.state = Item::Cancelled;
                    item.reason = Some(LOGOUT_BEFORE_SUBMISSION.into());
                    item.retryable = false;
                }
                Item::Sending => {
                    let key = format!("send:__batch:{id}:{index}");
                    let (core, owned) = (self.clone(), account.to_owned());
                    let existing =
                        blocking(move || Ok(core.store.media_job_by_key(&owned, &key).ok()))
                            .await?;
                    let Some(child) = existing else {
                        let item = &mut result.items[index];
                        item.state = Item::Cancelled;
                        item.reason = Some(LOGOUT_BEFORE_SUBMISSION.into());
                        item.retryable = false;
                        continue;
                    };
                    let child_job = if matches!(
                        JobState::of(&child.state),
                        Some(JobState::Queued | JobState::Running)
                    ) {
                        self.wait_media_job_for(account, &child.id, &cancel_now, Duration::ZERO)
                            .await?
                    } else {
                        public_job(account, &child)
                    };
                    apply_item_job(&mut result.items[index], &child_job);
                    if result.items[index].state == Item::Sending {
                        return Ok(BatchRun::Paused);
                    }
                    result.items[index].retryable = false;
                }
                _ => {}
            }
        }
        for item in &mut result.items {
            item.retryable = false;
        }
        Ok(BatchRun::Finished {
            logout_fenced: true,
            cancelled_during_wait,
        })
    }

    /// Read the message ID of each accepted item, waiting up to [`MESSAGE_WAIT`] in all for
    /// those whose message is not in the profile yet.
    async fn await_item_messages(
        self: &Arc<Self>,
        account: &str,
        result: &mut MediaBatchResult,
        cancel: &AtomicBool,
        logout_fenced: bool,
    ) -> Result<()> {
        let deadline = Instant::now() + MESSAGE_WAIT;
        for item in &mut result.items {
            let Some(job_id) = item.job_id.clone() else {
                continue;
            };
            if item.state != Item::Accepted || item.message_id.is_some() {
                continue;
            }
            let wait = if logout_fenced {
                Duration::ZERO
            } else {
                deadline.saturating_duration_since(Instant::now())
            };
            let job = self
                .wait_media_job_for(account, &job_id, cancel, wait)
                .await?;
            apply_item_job(item, &job);
        }
        Ok(())
    }

    /// The send job of item `index`: the existing one, queued again when it failed or was
    /// cancelled and can be retried, or a new one. A new item of a set expires 14 days after its
    /// job is created, the time its message carries. Both are renewed when the send starts.
    fn start_batch_item(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &BatchPlan,
        index: usize,
        item_state: Item,
        auto_retries_suppressed: bool,
    ) -> Result<MediaJob> {
        ensure!(
            !self.batch_fenced_by_logout(account, plan)?,
            codes::AUTH_REQUIRED
        );
        let key = format!("__batch:{id}:{index}");
        let Ok(row) = self.store.media_job_by_key(account, &format!("send:{key}")) else {
            let request = plan.request.items[index].send_request(&plan.request.thread_id);
            let quote = if index == 0 {
                plan.media_quote.clone()
            } else {
                None
            };
            let expires = wechat_protocol::wire::unix_time()?.saturating_add(SET_EXPIRY_SECONDS);
            let group = plan
                .media_group
                .map(|group| group.with_media_expire_at(expires));
            return self.send_media_in_group(account, &key, request, group, quote);
        };
        if item_state == Item::Sending
            && !auto_retries_suppressed
            && resend::can_resume_auto_retry(&row)
        {
            match self.store.requeue_batch_item_auto_retry(
                account,
                id,
                &row.id,
                plan.logout_epoch.as_deref(),
                resend::MAX_AUTO_RETRIES,
            ) {
                Ok(row) => {
                    self.spawn_media_worker(account, &row.id);
                    return Ok(public_job(account, &row));
                }
                Err(error) if codes::MEDIA_JOB_NOT_RETRYABLE.is(&error) => {
                    let current = self.store.media_job(account, &row.id)?;
                    return Ok(public_job(account, &current));
                }
                Err(error) => return Err(error),
            }
        }
        let ended = JobState::of(&row.state);
        if matches!(ended, Some(JobState::Failed | JobState::Cancelled)) && row.retryable {
            if item_state == Item::Sending && resend::dropped_before_submission_record(&row) {
                return Ok(public_job(account, &row));
            }
            let row = self.store.retry_media_job(account, &row.id)?;
            self.spawn_media_worker(account, &row.id);
            return Ok(public_job(account, &row));
        }
        Ok(public_job(account, &row))
    }

    async fn save_batch_progress(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &Arc<BatchPlan>,
        result: &MediaBatchResult,
        auto_retries_suppressed: bool,
    ) -> Result<()> {
        let (core, owned, job, batch) = (
            self.clone(),
            account.to_owned(),
            id.to_owned(),
            plan.clone(),
        );
        let mut result = result.clone();
        blocking(move || {
            let mut row = core.store.media_job(&owned, &job)?;
            record_progress(&mut row, &batch, &mut result, auto_retries_suppressed)?;
            core.store.save_media_job(&owned, &row)?;
            Ok(())
        })
        .await
    }

    /// Record how the batch ended.
    #[allow(clippy::too_many_arguments)]
    fn finish_media_batch(
        &self,
        account: &str,
        id: &str,
        plan: &BatchPlan,
        result: &mut MediaBatchResult,
        logout_fenced: bool,
        cancelled_during_wait: bool,
        auto_retries_suppressed: bool,
    ) -> Result<()> {
        let mut row = self.store.media_job(account, id)?;
        let logout_fenced = logout_fenced || self.batch_fenced_by_logout(account, plan)?;
        if logout_fenced {
            for item in &mut result.items {
                item.retryable = false;
            }
            row.cancel_requested = true;
        }
        let state = JobState::ended(
            &result.items,
            row.cancel_requested || logout_fenced,
            cancelled_during_wait,
        );
        row.state = state.name()?;
        row.phase = "completed".into();
        row.error_code = if logout_fenced && state == JobState::Cancelled {
            Some(LOGOUT_BEFORE_SUBMISSION.into())
        } else {
            state.reason(&result.items)
        };
        row.retryable = !logout_fenced && result.items.iter().any(|item| item.retryable);
        record_progress(&mut row, plan, result, auto_retries_suppressed)?;
        self.store.save_media_job(account, &row)?;
        Ok(())
    }

    /// Set `cancel` once the batch's job is asked to stop, so the item being sent is cancelled
    /// too.
    async fn watch_batch_cancel(
        self: Arc<Self>,
        account: String,
        id: String,
        cancel: Arc<AtomicBool>,
    ) {
        loop {
            tokio::time::sleep(CANCEL_POLL).await;
            let (core, owned, job) = (self.clone(), account.clone(), id.clone());
            match blocking(move || core.store.media_job(&owned, &job)).await {
                Ok(row) if row.cancel_requested => {
                    cancel.store(true, Ordering::SeqCst);
                    return;
                }
                Ok(row) if JobState::of(&row.state) == Some(JobState::Running) => {}
                _ => return,
            }
        }
    }
}

/// Uploads that batches may still send: those of every item not yet accepted of each batch that
/// is queued, running or can be retried. `None`, so that nothing is released, when a batch's plan
/// cannot be read.
pub(super) fn batch_sources_in_use(
    store: &wechat_store::Store,
    vault: &wechat_store::vault::Vault,
    account: &str,
) -> Result<Option<std::collections::BTreeSet<String>>> {
    let mut needed = std::collections::BTreeSet::new();
    for row in store.open_media_batches(account)? {
        let plan = vault
            .open_record(account, &format!("media-job:{}", row.id), &row.payload)
            .ok()
            .and_then(|plain| serde_json::from_slice::<BatchPlan>(&plain).ok());
        let Some(plan) = plan else {
            return Ok(None);
        };
        let result = serde_json::from_value::<MediaBatchResult>(row.data["result"].clone()).ok();
        for (index, item) in plan.request.items.iter().enumerate() {
            let accepted = result
                .as_ref()
                .and_then(|result| result.items.get(index))
                .is_some_and(|outcome| outcome.state == Item::Accepted);
            if !accepted {
                needed.insert(item.source_id.clone());
                needed.extend(item.standard_source_id.clone());
                needed.extend(item.thumbnail_source_id.clone());
            }
        }
    }
    Ok(Some(needed))
}

#[cfg(test)]
#[path = "media_batch_tests.rs"]
mod tests;
