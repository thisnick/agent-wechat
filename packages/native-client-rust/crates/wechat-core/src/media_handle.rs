//! Account-bound media API: uploads, a message's attachments and their
//! downloads, saved media bytes and image reads, media jobs, and writeback
//! repair. Each method keeps the guard and thread its operation has always
//! used.
use crate::*;
use anyhow::{Context, Result};
use std::sync::Arc;
use wechat_profile::{CachedImage, ImageQuality};
use wechat_store::{Operation, OwnedMediaSource};

/// Media operations bound to one account.
///
/// Like [`Core::groups`], binding does not look the account up. Several media
/// operations check their input before they check the account, so an unknown
/// account keeps getting the same response: each operation checks the account
/// where it always has.
#[derive(Clone)]
pub struct MediaAccount {
    core: Arc<Core>,
    account: String,
}
impl Core {
    /// Bind media operations to one account without starting work.
    pub fn media(self: &Arc<Self>, account: &str) -> MediaAccount {
        MediaAccount {
            core: self.clone(),
            account: account.into(),
        }
    }
}
impl MediaAccount {
    /// Run `action` on a blocking thread without the account guard.
    async fn blocking<T: Send + 'static>(
        &self,
        action: impl FnOnce(Arc<Core>, String) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let core = self.core.clone();
        let account = self.account.clone();
        tokio::task::spawn_blocking(move || action(core, account))
            .await
            .context("account worker stopped")?
    }
    /// Take the account guard, then run `action` on a blocking thread that
    /// holds it.
    async fn run<T: Send + 'static>(
        &self,
        action: impl FnOnce(Arc<Core>, String) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let guard = self.core.lock_account(&self.account).await?;
        self.blocking(move |core, account| {
            let _guard = guard;
            action(core, account)
        })
        .await
    }
    /// Fail as the account lookup does when the account is not registered.
    /// An upload checks this before it reads the request body.
    pub fn check_account(&self) -> Result<()> {
        self.core.store.account(&self.account)?;
        Ok(())
    }
    /// Store an upload read from `input` on a blocking thread, without the
    /// account guard, encrypting it as it arrives. An empty input or one longer
    /// than the upload limit fails with `source_size_limit` and stores nothing.
    pub async fn upload(
        &self,
        name: &str,
        mime: &str,
        input: impl std::io::Read + Send + 'static,
    ) -> Result<OwnedMediaSource> {
        let (name, mime) = (name.to_owned(), mime.to_owned());
        self.blocking(move |core, account| {
            let mut input = input;
            core.upload_source_stream(&account, &name, &mime, &mut input)
        })
        .await
    }
    /// Delete an upload that a failed upload request stored, whether or not a
    /// send still names it, on a blocking thread without the account guard.
    /// Returns false when the upload no longer exists.
    pub async fn discard_upload(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.blocking(move |core, account| core.store.delete_media_source(&account, &id))
            .await
    }
    /// Delete an upload the caller has finished with, on a blocking thread
    /// without the account guard. An upload that an unfinished send or
    /// preparation still needs is kept: `upload_in_use`. Returns false when the
    /// upload no longer exists.
    pub async fn release_upload(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.blocking(move |core, account| core.release_upload(&account, &id))
            .await
    }
    /// The attachments of each message, read from a request snapshot. A
    /// message whose attachments are not indexed yet is indexed under the
    /// account guard. Each message has its own result.
    pub async fn assets(
        &self,
        message_ids: Vec<String>,
    ) -> Result<Vec<(String, Result<Vec<MediaAsset>>)>> {
        self.core
            .media_assets_concurrent(&self.account, message_ids)
            .await
    }
    /// Start downloading one attachment of a message, admitted under the
    /// account guard on a blocking thread. Repeating a request returns the job
    /// already running for it. `view` says a person is looking at the picture,
    /// which moves a download still waiting ahead of the others.
    pub async fn transfer(
        &self,
        request: MediaTransferRequest,
        view: Option<MediaView>,
    ) -> Result<MediaJob> {
        self.run(move |core, account| {
            core.start_viewed_media_transfer(&account, None, request, view)
        })
        .await
    }
    /// The attachments of one item inside a forwarded chat history. Listing
    /// creates the item's asset records on first use, so it holds the account
    /// guard.
    pub async fn item_assets(&self, message_id: &str, item_id: &str) -> Result<Vec<MediaAsset>> {
        self.core
            .chat_history_item_assets_locked(&self.account, message_id, item_id)
            .await
    }
    /// Start downloading one copy of a chat-history item, admitted under the
    /// account guard on a blocking thread. `view` is as in [`Self::transfer`].
    pub async fn item_transfer(
        &self,
        item_id: &str,
        request: MediaTransferRequest,
        view: Option<MediaView>,
    ) -> Result<MediaJob> {
        let item_id = item_id.to_owned();
        self.run(move |core, account| {
            core.start_viewed_media_transfer(&account, Some(&item_id), request, view)
        })
        .await
    }
    /// The media copies of one `<dataitem>` inside a saved favorite. Listing
    /// creates the item's asset records on first use, so it holds the account
    /// guard and never downloads.
    pub async fn favorite_item_assets(
        &self,
        favorite_id: u32,
        data_id: &str,
    ) -> Result<Vec<MediaAsset>> {
        self.core
            .favorite_item_assets_locked(&self.account, favorite_id, data_id)
            .await
    }
    /// Start downloading one copy of a favorite item's attachment, admitted
    /// under the account guard on a blocking thread.
    pub async fn favorite_item_transfer(
        &self,
        favorite_id: u32,
        data_id: &str,
        request: FavoriteMediaTransferRequest,
    ) -> Result<MediaJob> {
        let data_id = data_id.to_owned();
        self.run(move |core, account| {
            core.start_favorite_media_transfer(&account, favorite_id, &data_id, request)
        })
        .await
    }
    /// One media asset and whether its bytes are available, read from a
    /// request snapshot.
    pub async fn asset(&self, id: &str) -> Result<MediaAsset> {
        let account = self.account.clone();
        let id = id.to_owned();
        self.core
            .read(&self.account, move |core| core.media_asset(&account, &id))
            .await
    }
    /// Open one asset's verified bytes from a request snapshot, with how long
    /// the read waited and ran. `select` receives the asset's length and
    /// SHA-256 and returns the inclusive byte range to read, or `None` for all
    /// of it. The body reads only what was selected, as it is sent.
    pub async fn content(
        &self,
        id: &str,
        select: impl FnOnce(u64, &str) -> Option<(u64, u64)> + Send + 'static,
    ) -> Result<(MediaContentStream, ReadTimings)> {
        let account = self.account.clone();
        let id = id.to_owned();
        self.core
            .read_timed(&self.account, move |core| {
                core.media_content_stream(&account, &id, select)
            })
            .await
    }
    /// Stream an uncached video asset (Channels, chat CDN, Favorites storage CDN,
    /// or WeCom `tp_media`) directly on demand without writing unverified bytes to
    /// disk, or return `Ok(None)` for non-video or already-cached assets.
    pub async fn try_stream_video(
        &self,
        id: &str,
        range: MomentMediaRangeRequest,
    ) -> Result<Option<MomentMediaStream>> {
        self.core
            .try_video_asset_stream(&self.account, id, range)
            .await
    }
    /// One asset's still preview, decoded from its verified bytes on a request
    /// snapshot, with how long the read waited and ran.
    pub async fn preview(&self, id: &str) -> Result<(MediaContent, ReadTimings)> {
        let account = self.account.clone();
        let id = id.to_owned();
        self.core
            .read_timed(&self.account, move |core| {
                core.media_preview_content(&account, &id)
            })
            .await
    }
    /// A saved image message at `quality`, read from the official profile on a
    /// request snapshot.
    pub async fn image(&self, id: &str, quality: ImageQuality) -> Result<CachedImage> {
        let account = self.account.clone();
        let id = id.to_owned();
        self.core
            .read(&self.account, move |core| {
                core.image(&account, &id, quality)
            })
            .await
    }
    /// One media or send job, read on the caller's thread without the account
    /// guard.
    pub fn job(&self, id: &str) -> Result<MediaJob> {
        self.core.media_job(&self.account, id)
    }
    /// Read the send job recorded under an idempotency key, on the caller's
    /// thread without the account guard.
    pub fn job_by_key(&self, key: &str) -> Result<MediaJob> {
        self.core.media_job_by_key(&self.account, key)
    }
    /// Ask a media or send job to stop, on the caller's thread without the
    /// account guard.
    pub fn cancel_job(&self, id: &str) -> Result<MediaJob> {
        self.core.cancel_media_job(&self.account, id)
    }
    /// Queue a failed job again from the start and start its worker, on the
    /// caller's thread without the account guard.
    pub fn retry_job(&self, id: &str) -> Result<MediaJob> {
        self.core.retry_media_job(&self.account, id)
    }
    /// Retry a send whose upload finished but whose readback was unsupported,
    /// reusing the finished upload. Admission holds the account guard.
    pub async fn retry_completed_upload(&self, id: &str) -> Result<MediaJob> {
        self.core
            .retry_media_job_reuse_completed_upload(&self.account, id)
            .await
    }
    /// Start an operation that writes up to `limit` already accepted or cached
    /// media records into the official profile. It never sends or downloads.
    pub fn repair_writeback(&self, limit: usize) -> Result<Operation> {
        self.core
            .repair_media_writeback_operation(&self.account, limit)
    }
}
