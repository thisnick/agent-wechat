//! Which waiting media download starts next.
//!
//! A download still waits for a place in `Core::download_permit`, in line with everything
//! else that uses one: card avatars, Moments, articles and Mini Programs. When it gets the
//! place, it hands it to the waiting download that should start first, which can be itself.
//! Each waiting download takes one place and gives one away, so the rest of the line doesn't
//! change.
//!
//! What people are looking at is kept in memory only. After a restart nobody is known to be
//! looking, and waiting downloads start in the order they were created.
use super::public_job;
use crate::runtime::DownloadPermit;
use crate::{Core, MediaJob, MediaTransferRequest, MediaVariant, MediaView};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};
use wechat_error::codes;
use wechat_store::JobState;

/// After this many downloads in a row started ahead of the longest waiting one, that one
/// starts, so that steady browsing can't hold up a voice note, a file or an earlier chat.
const PASSED_OVER: u8 = 4;

/// A place to download in and the account guard the job starts under.
pub(crate) type DownloadTurn = (DownloadPermit, tokio::sync::OwnedMutexGuard<()>);

/// Each account's waiting media downloads.
#[derive(Default)]
pub(crate) struct DownloadQueue(Mutex<BTreeMap<String, AccountQueue>>);

#[derive(Default)]
struct AccountQueue {
    /// Longest waiting first.
    waiting: Vec<Waiting>,
    /// The waiting downloads of pictures a person has seen, by job.
    seen: HashMap<String, Seen>,
    /// The chat of the picture seen last. Seeing one in another chat means this one was left,
    /// so clients report neither leaving a chat nor closing a picture.
    chat: Option<String>,
    /// The picture opened last, while its chat is still the one above.
    open: Option<Picture>,
    clock: u64,
    passed_over: u8,
}
struct Waiting {
    job: String,
    turn: tokio::sync::oneshot::Sender<DownloadTurn>,
}
#[derive(Clone, PartialEq)]
struct Picture {
    chat: String,
    message: String,
    /// The item of a forwarded chat history.
    item: Option<String>,
}
struct Seen {
    picture: Picture,
    /// Whether it was ever opened, not only on screen.
    opened: bool,
    thumbnail: bool,
    at: u64,
}
/// How close a waiting picture is to what the person is looking at now, nearest last.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Nearness {
    OtherChat,
    OpenedInOtherChat,
    ThisChat,
    OpenNow,
}

impl AccountQueue {
    fn nearness(&self, seen: &Seen) -> Nearness {
        if self.open.as_ref() == Some(&seen.picture) {
            Nearness::OpenNow
        } else if self.chat.as_ref() == Some(&seen.picture.chat) {
            Nearness::ThisChat
        } else if seen.opened {
            Nearness::OpenedInOtherChat
        } else {
            Nearness::OtherChat
        }
    }
    /// The nearest picture, thumbnails before larger copies and the one seen last first.
    /// Without one, the longest waiting.
    fn next(&mut self) -> Option<usize> {
        let nearest = self
            .waiting
            .iter()
            .enumerate()
            .filter_map(|(at, waiting)| {
                let seen = self.seen.get(&waiting.job)?;
                Some((self.nearness(seen), seen.thumbnail, seen.at, at))
            })
            .max();
        let (open, at) = match nearest {
            Some((nearness, _, _, at)) => (nearness == Nearness::OpenNow, at),
            None if self.waiting.is_empty() => return None,
            None => (false, 0),
        };
        if at == 0 || (self.passed_over >= PASSED_OVER && !open) {
            self.passed_over = 0;
            return Some(0);
        }
        self.passed_over = self.passed_over.saturating_add(1);
        Some(at)
    }
    fn take(&mut self, at: usize) -> Waiting {
        let waiting = self.waiting.remove(at);
        self.seen.remove(&waiting.job);
        waiting
    }
    fn see(&mut self, job: &str, picture: Picture, thumbnail: bool, view: MediaView) {
        if self.chat.as_ref() != Some(&picture.chat) {
            self.chat = Some(picture.chat.clone());
            self.open = None;
        }
        let mut opened = self.seen.get(job).is_some_and(|before| before.opened);
        if view == MediaView::Open {
            self.open = Some(picture.clone());
            opened = true;
        }
        self.clock += 1;
        let seen = Seen {
            picture,
            opened,
            thumbnail,
            at: self.clock,
        };
        self.seen.insert(job.to_owned(), seen);
    }
}

impl DownloadQueue {
    fn with<T>(&self, account: &str, action: impl FnOnce(&mut AccountQueue) -> T) -> T {
        let mut accounts = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let queue = accounts.entry(account.to_owned()).or_default();
        let result = action(queue);
        if queue.waiting.is_empty() && queue.seen.is_empty() {
            accounts.remove(account);
        }
        result
    }
    /// Wait in line for `job`, or `None` when it already waits.
    fn join(
        &self,
        account: &str,
        job: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<DownloadTurn>> {
        self.with(account, |queue| {
            if queue.waiting.iter().any(|waiting| waiting.job == job) {
                return None;
            }
            let (turn, granted) = tokio::sync::oneshot::channel();
            queue.waiting.push(Waiting {
                job: job.into(),
                turn,
            });
            Some(granted)
        })
    }
    fn grant(&self, account: &str, mut turn: DownloadTurn) {
        while let Some(waiting) = self.with(account, |queue| queue.next().map(|at| queue.take(at)))
        {
            match waiting.turn.send(turn) {
                Ok(()) => return,
                // Its worker is gone, so the place goes to the next one.
                Err(unused) => turn = unused,
            }
        }
    }
    /// No place came for `job`: end one wait, its own unless another download's place already
    /// ended that.
    fn give_up(&self, account: &str, job: &str) {
        self.with(account, |queue| {
            let own = queue.waiting.iter().position(|waiting| waiting.job == job);
            if let Some(at) = own.or(queue.waiting.len().checked_sub(1)) {
                queue.take(at);
            }
        });
    }
}

impl Core {
    /// Wait until `job` may download. `None` means another worker already waits for it.
    pub(crate) async fn download_turn(
        self: &Arc<Self>,
        account: &str,
        job: &str,
    ) -> Result<Option<DownloadTurn>> {
        let Some(granted) = self.download_queue.join(account, job) else {
            return Ok(None);
        };
        let (core, account, job) = (self.clone(), account.to_owned(), job.to_owned());
        tokio::spawn(async move {
            // Choose under the account guard, which a request to view a picture also holds.
            let turn = async {
                let permit = core.download_permit(&account).await?;
                Ok::<_, anyhow::Error>((permit, core.lock_account(&account).await?))
            };
            match turn.await {
                Ok(turn) => core.download_queue.grant(&account, turn),
                Err(_) => core.download_queue.give_up(&account, &job),
            }
        });
        Ok(Some(granted.await.context(codes::MEDIA_WORKER_STOPPED)?))
    }
    /// Start a transfer a client asked for, or join the one under way. With `view`, someone is
    /// looking at the picture: its waiting download moves up, and a download that has ended is
    /// returned as it is, since looking at a picture is not asking for it again. The caller
    /// holds the account guard, so the job can't start before its place in line is known.
    pub(crate) fn start_viewed_media_transfer(
        self: &Arc<Self>,
        account: &str,
        item: Option<&str>,
        request: MediaTransferRequest,
        view: Option<MediaView>,
    ) -> Result<MediaJob> {
        let message = request.message_id.clone();
        let thumbnail = request.quality == MediaVariant::Thumbnail;
        let started = match view {
            Some(_) => self.job_of_viewed_copy(account, item, &request)?,
            None => None,
        };
        let job = match (started, item) {
            (Some(job), _) => job,
            (None, Some(item)) => self.start_chat_history_item_transfer(account, item, request)?,
            (None, None) => self.start_media_transfer(account, request)?,
        };
        let queued = JobState::of(&job.state) == Some(JobState::Queued);
        if let (Some(view), true) = (view, queued) {
            // The same chat can continue in another database, so only its table names it.
            let picture = Picture {
                chat: crate::source_message_id(&message)?.table,
                message,
                item: item.map(str::to_owned),
            };
            self.download_queue.with(account, |queue| {
                queue.see(&job.id, picture, thumbnail, view);
            });
        }
        Ok(job)
    }
    /// The job already started for the copy `request` names, without reading its message again.
    fn job_of_viewed_copy(
        self: &Arc<Self>,
        account: &str,
        item: Option<&str>,
        request: &MediaTransferRequest,
    ) -> Result<Option<MediaJob>> {
        let Some(id) = &request.asset_id else {
            return Ok(None);
        };
        let asset = self.media_asset(account, id)?;
        let requested = asset.message_id.as_ref() == Some(&request.message_id)
            && asset.item_id.as_deref() == item
            && asset.variant == request.quality;
        let (true, Some(job)) = (requested && asset.state != "available", asset.job_id) else {
            return Ok(None);
        };
        let Ok(row) = self.store.media_job(account, &job) else {
            return Ok(None);
        };
        if JobState::of(&row.state) == Some(JobState::Queued) {
            self.spawn_media_worker(account, &row.id);
        }
        Ok(Some(public_job(account, &row)))
    }
}

#[cfg(test)]
#[path = "media_queue_tests.rs"]
mod tests;
