//! The verified bytes of a selected message's media, for a forward: a cached copy, or one
//! downloaded through the message's media jobs.
use super::*;

const MEDIA_JOB_POLL_STEP: Duration = Duration::from_millis(50);
const ACCEPTED_PROJECTION_WAIT_LIMIT: Duration = Duration::from_secs(5);

pub(super) fn pick_forward_cached_asset(assets: &[crate::MediaAsset]) -> Option<crate::MediaAsset> {
    let preferred = [
        MediaVariant::Original,
        MediaVariant::Standard,
        MediaVariant::Normal,
        MediaVariant::Best,
    ];
    for variant in preferred {
        if let Some(asset) = assets
            .iter()
            .find(|a| a.state == "available" && a.variant == variant)
        {
            return Some(asset.clone());
        }
    }
    None
}

pub(super) fn pick_forward_download_candidates(
    assets: &[crate::MediaAsset],
) -> Vec<crate::MediaAsset> {
    let mut out = Vec::new();
    for variant in [
        MediaVariant::Original,
        MediaVariant::Standard,
        MediaVariant::Normal,
    ] {
        for asset in assets.iter().filter(|a| {
            a.variant == variant && !matches!(a.state.as_str(), "expired" | "unsupported")
        }) {
            out.push(asset.clone());
        }
    }
    out
}

/// The assets whose known size is at most `max_bytes`: the stored length of a cached copy, else
/// the length its message advertises. A copy of unknown size is kept.
pub(super) fn assets_within(
    assets: Vec<crate::MediaAsset>,
    max_bytes: Option<u64>,
) -> Vec<crate::MediaAsset> {
    let Some(max) = max_bytes else {
        return assets;
    };
    assets
        .into_iter()
        .filter(|a| {
            a.byte_length
                .or(a.advertised_byte_length)
                .is_none_or(|n| n <= max)
        })
        .collect()
}

/// The upload file name for forwarded media of `kind` whose source has no usable one.
pub(super) fn fallback_upload_name(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "forwarded-image.jpg",
        MediaKind::Video => "forwarded-video.mp4",
        MediaKind::File => "forwarded-file.bin",
        MediaKind::Voice => "forwarded-voice.silk",
        MediaKind::Sticker => "forwarded-sticker.gif",
    }
}

/// `preferred` when it is a usable upload file name (non-empty, at most 255 bytes, no path
/// separator or control character, not `.` or `..`), else `fallback`.
pub(super) fn upload_name(preferred: Option<String>, fallback: &str) -> String {
    preferred
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 255
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control)
        })
        .unwrap_or_else(|| fallback.to_owned())
}

impl Core {
    /// A non-thumbnail copy of a selected message's media: the best cached copy, else the first
    /// one that downloads. Copies larger than `max_bytes` are skipped before any download.
    /// Errors with `cancelled` only when this forward is cancelled.
    pub(crate) async fn resolve_source_media_asset(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        cancel: &AtomicBool,
        max_bytes: Option<u64>,
    ) -> Result<crate::MediaAsset> {
        let assets = {
            let core = self.clone();
            let account = account.to_owned();
            let msg_id = source_message_id.to_owned();
            blocking(move || core.media_assets(&account, &msg_id)).await?
        };
        let assets = assets_within(assets, max_bytes);
        if let Some(cached) = pick_forward_cached_asset(&assets) {
            return Ok(cached);
        }
        // Download an explicit non-thumbnail variant so a cached thumbnail never
        // short-circuits `MediaVariant::Best`.
        let candidates = pick_forward_download_candidates(&assets);
        ensure!(!candidates.is_empty(), codes::FORWARD_MEDIA_UNAVAILABLE);
        for candidate in candidates {
            let downloaded = self
                .download_source_asset(account, source_message_id, &candidate, cancel)
                .await?;
            if let Some(asset) = downloaded.filter(|a| a.variant != MediaVariant::Thumbnail) {
                return Ok(asset);
            }
        }
        bail!(codes::FORWARD_MEDIA_UNAVAILABLE)
    }

    /// The thumbnail copy of a selected message's media, cached or downloaded, or `None` when it
    /// has none or it can't be had. Errors only when the forward is cancelled or the daemon stops.
    pub(crate) async fn resolve_source_thumbnail(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        cancel: &AtomicBool,
        max_bytes: u64,
    ) -> Result<Option<crate::MediaAsset>> {
        let assets = {
            let core = self.clone();
            let account = account.to_owned();
            let msg_id = source_message_id.to_owned();
            blocking(move || core.media_assets(&account, &msg_id)).await
        };
        let thumbnail = assets_within(assets.unwrap_or_default(), Some(max_bytes))
            .into_iter()
            .find(|a| {
                a.variant == MediaVariant::Thumbnail
                    && !matches!(a.state.as_str(), "expired" | "unsupported")
            });
        match thumbnail {
            Some(asset) if asset.state == "available" => Ok(Some(asset)),
            Some(asset) => {
                self.download_source_asset(account, source_message_id, &asset, cancel)
                    .await
            }
            None => Ok(None),
        }
    }

    /// Download `candidate`, one copy of a selected message's media, through its media job, and
    /// return the stored copy, or `None` when it can't be had. The download job of a copy is
    /// reused, and one cancelled earlier (by a caller that has since gone) is run again, as a
    /// retry does. Errors only when this forward is cancelled or the daemon stops.
    pub(crate) async fn download_source_asset(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        candidate: &crate::MediaAsset,
        cancel: &AtomicBool,
    ) -> Result<Option<crate::MediaAsset>> {
        self.check_forward_running(cancel)?;
        let started = self.start_source_download(account, source_message_id, candidate);
        let Ok(job) = started.await else {
            return Ok(None);
        };
        let job = self.finish_source_download(account, job, cancel).await?;
        self.check_forward_running(cancel)?;
        let Some(asset_id) = job.asset_id.filter(|_| job.state == "available") else {
            return Ok(None);
        };
        let core = self.clone();
        let account_s = account.to_owned();
        Ok(blocking(move || core.media_asset(&account_s, &asset_id))
            .await
            .ok())
    }

    /// Start the download job of `candidate`, or find the one it has.
    pub(crate) async fn start_source_download(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        candidate: &crate::MediaAsset,
    ) -> Result<crate::MediaJob> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let (account_s, msg_id) = (account.to_owned(), source_message_id.to_owned());
        let (candidate_id, candidate_variant) = (candidate.id.clone(), candidate.variant);
        blocking(move || {
            let _guard = guard;
            core.start_media_transfer(
                &account_s,
                MediaTransferRequest {
                    message_id: msg_id,
                    asset_id: Some(candidate_id),
                    quality: candidate_variant,
                },
            )
        })
        .await
    }

    /// Wait until a download job ends, running it once more if it was
    /// cancelled by someone else.
    pub(crate) async fn finish_source_download(
        self: &Arc<Self>,
        account: &str,
        job: crate::MediaJob,
        cancel: &AtomicBool,
    ) -> Result<crate::MediaJob> {
        let mut job = self.wait_media_job(account, &job.id, cancel).await?;
        if job.state == "cancelled" && !cancel.load(Ordering::SeqCst) {
            let core = self.clone();
            let (account_s, job_id) = (account.to_owned(), job.id.clone());
            if let Ok(retried) = blocking(move || core.retry_media_job(&account_s, &job_id)).await {
                job = self.wait_media_job(account, &retried.id, cancel).await?;
            }
        }
        Ok(job)
    }

    /// Errors with `cancelled` when this forward is cancelled, or with
    /// `forward_operation_interrupted` when the daemon is stopping.
    pub(super) fn check_forward_running(&self, cancel: &AtomicBool) -> Result<()> {
        ensure!(!cancel.load(Ordering::SeqCst), codes::CANCELLED);
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            codes::FORWARD_OPERATION_INTERRUPTED
        );
        Ok(())
    }

    pub(super) async fn wait_media_job(
        self: &Arc<Self>,
        account: &str,
        job_id: &str,
        cancel: &AtomicBool,
    ) -> Result<crate::MediaJob> {
        self.wait_media_job_for(account, job_id, cancel, ACCEPTED_PROJECTION_WAIT_LIMIT)
            .await
    }

    /// Wait until a media job ends, cancelling it once `cancel` is set. An accepted job is
    /// returned once its message is in the profile, or after `projection_wait`. Returns early,
    /// with the job still queued or running, when the daemon is stopping.
    pub(crate) async fn wait_media_job_for(
        self: &Arc<Self>,
        account: &str,
        job_id: &str,
        cancel: &AtomicBool,
        projection_wait: Duration,
    ) -> Result<crate::MediaJob> {
        let mut cancel_sent = false;
        let mut accepted_since: Option<Instant> = None;
        loop {
            let job = {
                let core = self.clone();
                let account = account.to_owned();
                let job_id = job_id.to_owned();
                blocking(move || core.media_job(&account, &job_id)).await?
            };
            if job.state == "accepted" {
                if media_job_projection_settled(&job) {
                    return Ok(job);
                }
                let started = *accepted_since.get_or_insert_with(Instant::now);
                if started.elapsed() >= projection_wait {
                    return Ok(job);
                }
            } else if !matches!(job.state.as_str(), "queued" | "running") {
                return Ok(job);
            }
            if self.stopping.load(Ordering::Acquire) {
                return Ok(job);
            }
            if cancel.load(Ordering::SeqCst)
                && !cancel_sent
                && matches!(job.state.as_str(), "queued" | "running")
            {
                cancel_sent = true;
                let core = self.clone();
                let account = account.to_owned();
                let job_id = job_id.to_owned();
                let _ = blocking(move || core.cancel_media_job(&account, &job_id)).await;
            }
            tokio::time::sleep(MEDIA_JOB_POLL_STEP).await;
        }
    }
}
