//! Ephemeral multi-select message downloads with automatic variant fallback and streaming ZIP output.
//!
//! No download bundle state or ZIP archive is stored in `control.sqlite`. Metadata lives
//! in a bounded, TTL-evicted in-memory registry on [`CoreShared`], invalidated on logout
//! or ownership-generation changes, and `/content` streams verified media bytes directly
//! in 64 KiB chunks.
pub(crate) mod candidates;
mod finalize;
mod plan;
mod registry;
mod render;
pub mod types;
mod worker;
pub mod zip_stream;

#[cfg(test)]
mod integration_tests;
#[cfg(test)]
mod tests;

pub(crate) use plan::{
    MSG_TYPE_APP, MSG_TYPE_CONTACT_CARD, MSG_TYPE_IMAGE, MSG_TYPE_LOCATION, MSG_TYPE_RECALLED_SYS,
    MSG_TYPE_STICKER, MSG_TYPE_SYSTEM_MIN, MSG_TYPE_TEXT, MSG_TYPE_VIDEO, MSG_TYPE_VOICE,
    MSG_TYPE_WECOM_CONTACT_CARD,
};
pub(crate) use registry::DownloadRegistry;
pub use render::{deduplicate_name, extension_for_mime, sanitize_filename};
pub use types::*;
pub use zip_stream::extract_zip_file_to_new_dir;

use crate::Core;
use finalize::{build_initial_bundle, finalize_ready_bundle, open_finalized_content};
use plan::{build_download_plan, plan_to_preview};
use registry::{current_download_fence, lock_registry, BundleRecord};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};
use worker::spawn_bundle_worker;

impl Core {
    /// Side-effect-free preview of a multi-select message download.
    pub fn preview_message_download_with_scope(
        &self,
        account: &str,
        request: &MessageDownloadRequest,
        allow_media: bool,
    ) -> std::result::Result<MessageDownloadPreview, DownloadError> {
        let plan = build_download_plan(self, account, request, allow_media)?;
        Ok(plan_to_preview(&plan))
    }

    /// Creates an ephemeral download bundle and begins retrieving any missing attachments.
    pub async fn create_message_download_with_scope(
        self: &Arc<Self>,
        account: &str,
        request: MessageDownloadRequest,
        allow_media: bool,
    ) -> std::result::Result<MessageDownload, DownloadError> {
        let core = self.clone();
        let acc = account.to_owned();
        let (plan, fence, public, mut runtime, finalized) =
            tokio::task::spawn_blocking(move || {
                let fence = current_download_fence(&core, &acc)?;
                let plan = build_download_plan(&core, &acc, &request, allow_media)?;
                let id = format!("dl_{}", uuid::Uuid::new_v4().simple());
                let (mut public, mut runtime) = build_initial_bundle(&acc, &id, &plan);
                let needs_worker = public.state == DownloadBundleState::Preparing;
                let finalized = if !needs_worker && public.state == DownloadBundleState::Ready {
                    finalize_ready_bundle(&core, &acc, &plan, &mut runtime, &mut public)?
                } else {
                    None
                };
                Ok::<_, DownloadError>((plan, fence, public, runtime, finalized))
            })
            .await
            .map_err(|_| DownloadError::Internal("download_worker_join_failed".into()))??;

        let id = public.id.clone();
        let needs_worker = public.state == DownloadBundleState::Preparing;
        let cancel = Arc::new(AtomicBool::new(false));
        let record = BundleRecord {
            plan: plan.clone(),
            fence: fence.clone(),
            public: public.clone(),
            finalized,
            cancel: cancel.clone(),
            owned_jobs: Vec::new(),
            last_touched: Instant::now(),
        };
        {
            let mut reg = lock_registry(self)?;
            reg.insert(account, &id, record);
        }
        if needs_worker {
            spawn_bundle_worker(
                self.clone(),
                account.to_owned(),
                id,
                plan,
                std::mem::take(&mut runtime),
                fence,
                cancel,
            );
        }
        Ok(public)
    }

    /// Returns the current state and live progress of an ephemeral download bundle.
    pub fn message_download_with_scope(
        &self,
        account: &str,
        id: &str,
        allow_media: bool,
    ) -> std::result::Result<MessageDownload, DownloadError> {
        let fence = current_download_fence(self, account)?;
        let mut reg = lock_registry(self)?;
        let rec = reg.get_mut(account, id).ok_or(DownloadError::NotFound)?;
        if rec.fence != fence {
            let _ = reg.remove(account, id);
            return Err(DownloadError::NotFound);
        }
        if rec.plan.has_media && !allow_media {
            return Err(DownloadError::MediaScopeRequired);
        }
        Ok(rec.public.clone())
    }

    /// Opens the streaming response body for a `ready` download bundle.
    pub fn open_message_download_content_with_scope(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        allow_media: bool,
    ) -> std::result::Result<MessageDownloadContent, DownloadError> {
        let fence = current_download_fence(self, account)?;
        let finalized = {
            let mut reg = lock_registry(self)?;
            let rec = reg.get_mut(account, id).ok_or(DownloadError::NotFound)?;
            if rec.fence != fence {
                let _ = reg.remove(account, id);
                return Err(DownloadError::NotFound);
            }
            if rec.plan.has_media && !allow_media {
                return Err(DownloadError::MediaScopeRequired);
            }
            if rec.public.state != DownloadBundleState::Ready {
                return Err(DownloadError::NotReady);
            }
            rec.finalized.clone().ok_or(DownloadError::NotReady)?
        };
        open_finalized_content(self, account, &finalized)
    }

    /// Cancels an in-progress download bundle or releases a finished bundle's ephemeral record.
    pub fn cancel_message_download_with_scope(
        &self,
        account: &str,
        id: &str,
        allow_media: bool,
    ) -> std::result::Result<MessageDownload, DownloadError> {
        let fence = current_download_fence(self, account)?;
        let removed = {
            let mut reg = lock_registry(self)?;
            let rec = reg.get_mut(account, id).ok_or(DownloadError::NotFound)?;
            if rec.fence != fence {
                let _ = reg.remove(account, id);
                return Err(DownloadError::NotFound);
            }
            if rec.plan.has_media && !allow_media {
                return Err(DownloadError::MediaScopeRequired);
            }
            reg.remove(account, id).ok_or(DownloadError::NotFound)?
        };
        removed.cancel.store(true, Ordering::Release);
        for job_id in &removed.owned_jobs {
            let _ = self.cancel_media_job(account, job_id);
        }
        let mut public = removed.public;
        public.state = DownloadBundleState::Cancelled;
        for item in &mut public.items {
            if matches!(
                item.state,
                DownloadItemState::Queued
                    | DownloadItemState::Downloading
                    | DownloadItemState::NeedsFetch
            ) {
                item.state = DownloadItemState::Cancelled;
            }
        }
        public.summary = plan::summarize_items(&public.items);
        public.updated_at = chrono::Utc::now().to_rfc3339();
        Ok(public)
    }

    /// Drops all ephemeral in-memory caches for an account (e.g. on logout or reset).
    pub(crate) fn clear_ephemeral_account_caches(&self, account: &str) {
        if let Ok(mut cache) = self.card_avatars.lock() {
            cache.clear_account(account);
        }
        self.forget_moments(account);
        self.forget_channels_sources(account);
        if let Ok(mut reg) = self.message_downloads.lock() {
            reg.clear_account(account);
        }
        self.forget_favorites(account);
        self.forget_typing(account);
        self.forget_silent_notes(account);
        if let Ok(mut waiting) = self.waiting_message_security.lock() {
            waiting.clear_account(account);
        }
    }
}
