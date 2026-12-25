//! The verified bytes of a selected message's media, for a forward: a cached copy, or one
//! downloaded through the message's media jobs.
use super::*;
use crate::ImageSendQuality;

const MEDIA_JOB_POLL_STEP: Duration = Duration::from_millis(50);
const ACCEPTED_PROJECTION_WAIT_LIMIT: Duration = Duration::from_secs(5);
/// Maximum total time a separate-mode forward waits across its steps to download uncached
/// `Original` image copies when a usable cached `Standard` copy is already available as a
/// fallback. Keeps total forward latency within the default 30-second CLI wait budget.
pub(super) const ORIGINAL_UPGRADE_WAIT_LIMIT: Duration = Duration::from_secs(15);

pub(super) fn pick_forward_cached_asset(assets: &[crate::MediaAsset]) -> Option<crate::MediaAsset> {
    let preferred = [
        MediaVariant::Original,
        MediaVariant::Standard,
        MediaVariant::Normal,
        MediaVariant::Best,
    ];
    for variant in preferred {
        if let Some(asset) = assets.iter().find(|a| {
            a.state == "available" && a.variant == variant && a.actual_variant == Some(variant)
        }) {
            return Some(asset.clone());
        }
    }
    for variant in preferred {
        if let Some(asset) = assets.iter().find(|a| {
            a.state == "available"
                && a.variant == variant
                && a.actual_variant != Some(MediaVariant::Thumbnail)
        }) {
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
            a.variant == variant
                && !matches!(a.state.as_str(), "expired" | "unsupported")
                && a.actual_variant != Some(MediaVariant::Thumbnail)
        }) {
            out.push(asset.clone());
        }
    }
    out
}

/// Staged source upload or prepared sticker ready for one separate-mode forward step.
pub(super) enum PreparedForwardSource {
    Media {
        source_id: String,
        /// Verified variant actually resolved from the source message (`asset.actual_variant`).
        actual_variant: Option<MediaVariant>,
    },
    Sticker {
        preparation_id: String,
    },
}

impl PreparedForwardSource {
    pub(super) fn media_source_id(&self) -> Option<&str> {
        match self {
            Self::Media { source_id, .. } if !source_id.is_empty() => Some(source_id.as_str()),
            _ => None,
        }
    }
}

/// Image send quality for a separate-mode media forward: preserve the original only when the
/// resolved source asset is a verified `Original` image copy. Videos stay on `Normal`
/// (`video_quality: None`) because original video sends allow up to 512 MiB with full readback
/// and neither the official forward path nor `--mode combine` re-uploads raw video originals.
pub(super) fn forward_image_quality(
    kind: MediaKind,
    actual_variant: Option<MediaVariant>,
) -> Option<ImageSendQuality> {
    (kind == MediaKind::Image && actual_variant == Some(MediaVariant::Original))
        .then_some(ImageSendQuality::Original)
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

/// Result of resolving an image for a separate-mode forward. When an opportunistic
/// `Original` upgrade (or a cached `Original`) has a usable cached `Standard` backup,
/// `fallback` lets staging fall back to `Standard` instead of failing the step.
pub(super) struct ResolvedSeparateImage {
    pub(super) asset: crate::MediaAsset,
    pub(super) fallback: Option<crate::MediaAsset>,
}

/// Whether an `Original` image asset can be sent as-is without WXGF decoding and fits
/// the outbound image size limit.
fn is_sendable_original_image(asset: &crate::MediaAsset) -> bool {
    asset.actual_variant == Some(MediaVariant::Original)
        && asset.content_type.as_deref() != Some("image/x-wxgf")
        && asset
            .byte_length
            .is_none_or(|n| n > 0 && n <= MediaKind::Image.max_source_bytes() as u64)
}

fn cached_standard_image(assets: &[crate::MediaAsset]) -> Option<crate::MediaAsset> {
    assets
        .iter()
        .find(|a| {
            a.state == "available"
                && a.variant == MediaVariant::Standard
                && a.actual_variant == Some(MediaVariant::Standard)
                && a.content_type.as_deref() != Some("image/x-wxgf")
        })
        .cloned()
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
        self.resolve_uncached_media_asset(account, source_message_id, &assets, cancel)
            .await
    }

    async fn resolve_uncached_media_asset(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        assets: &[crate::MediaAsset],
        cancel: &AtomicBool,
    ) -> Result<crate::MediaAsset> {
        // Download an explicit non-thumbnail variant so a cached thumbnail never
        // short-circuits `MediaVariant::Best`.
        let candidates = pick_forward_download_candidates(assets);
        ensure!(!candidates.is_empty(), codes::FORWARD_MEDIA_UNAVAILABLE);
        for candidate in candidates {
            let downloaded = self
                .download_source_asset(account, source_message_id, &candidate, cancel)
                .await?;
            if let Some(asset) = downloaded.filter(|a| {
                a.variant != MediaVariant::Thumbnail
                    && a.actual_variant != Some(MediaVariant::Thumbnail)
            }) {
                return Ok(asset);
            }
        }
        bail!(codes::FORWARD_MEDIA_UNAVAILABLE)
    }

    /// Resolve the image copy for a separate-mode forward. When a sendable `Original` is already
    /// cached, returns it immediately (keeping any cached `Standard` as a staging fallback). When
    /// a non-original copy (such as `Standard`) is cached and a non-expired `Original` is
    /// downloadable, tries to download the `Original` within the remaining `original_wait` budget
    /// (deducting elapsed wait time), accepts it only when it can be sent as-is (not WXGF), and
    /// keeps the cached copy as fallback if the download fails, expires, times out, yields WXGF,
    /// or fails to stage. When nothing is cached yet, downloads the best available copy
    /// (`Original` first, then `Standard`).
    pub(super) async fn resolve_separate_image_asset(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        cancel: &AtomicBool,
        original_wait: &mut Duration,
    ) -> Result<ResolvedSeparateImage> {
        let assets = {
            let core = self.clone();
            let account = account.to_owned();
            let msg_id = source_message_id.to_owned();
            blocking(move || core.media_assets(&account, &msg_id)).await?
        };
        if let Some(cached) = pick_forward_cached_asset(&assets) {
            if cached.actual_variant == Some(MediaVariant::Original) {
                let fallback = cached_standard_image(&assets);
                if is_sendable_original_image(&cached) {
                    return Ok(ResolvedSeparateImage {
                        asset: cached,
                        fallback,
                    });
                }
                if let Some(standard) = fallback {
                    return Ok(ResolvedSeparateImage {
                        asset: standard,
                        fallback: None,
                    });
                }
                return Ok(ResolvedSeparateImage {
                    asset: cached,
                    fallback: None,
                });
            }
            if !original_wait.is_zero() {
                if let Some(original) = assets.iter().find(|a| {
                    a.variant == MediaVariant::Original
                        && a.state != "available"
                        && !matches!(a.state.as_str(), "expired" | "unsupported")
                        && a.actual_variant != Some(MediaVariant::Thumbnail)
                }) {
                    let started = Instant::now();
                    let attempt = tokio::time::timeout(
                        *original_wait,
                        self.download_source_asset(account, source_message_id, original, cancel),
                    )
                    .await;
                    *original_wait = original_wait.saturating_sub(started.elapsed());
                    match attempt {
                        Ok(Ok(Some(asset))) if is_sendable_original_image(&asset) => {
                            return Ok(ResolvedSeparateImage {
                                asset,
                                fallback: Some(cached),
                            });
                        }
                        Ok(Err(error))
                            if codes::CANCELLED.is(&error)
                                || codes::FORWARD_OPERATION_INTERRUPTED.is(&error) =>
                        {
                            return Err(error);
                        }
                        Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {
                            self.check_forward_running(cancel)?;
                        }
                    }
                }
            }
            return Ok(ResolvedSeparateImage {
                asset: cached,
                fallback: None,
            });
        }
        let asset = self
            .resolve_uncached_media_asset(account, source_message_id, &assets, cancel)
            .await?;
        Ok(ResolvedSeparateImage {
            asset,
            fallback: None,
        })
    }

    /// Stage a resolved separate-mode image, falling back to its cached backup copy if
    /// staging the `Original` fails or produces a non-original (e.g. decoded WXGF) upload.
    pub(super) async fn stage_separate_image_with_fallback(
        self: &Arc<Self>,
        account: &str,
        resolved: ResolvedSeparateImage,
        filename: Option<String>,
        cancel: &AtomicBool,
    ) -> Result<PreparedForwardSource> {
        let ResolvedSeparateImage { asset, fallback } = resolved;
        match self
            .stage_forward_media_source(account, &asset, MediaKind::Image, filename.clone())
            .await
        {
            Ok(prepared) => {
                if let Some(fallback) = fallback {
                    let staged_original = matches!(
                        &prepared,
                        PreparedForwardSource::Media {
                            actual_variant: Some(MediaVariant::Original),
                            ..
                        }
                    );
                    if !staged_original {
                        if let Some(source_id) = prepared.media_source_id() {
                            let core = self.clone();
                            let account_s = account.to_owned();
                            let source_s = source_id.to_owned();
                            let _ = blocking(move || {
                                core.store.delete_media_source(&account_s, &source_s)
                            })
                            .await;
                        }
                        self.check_forward_running(cancel)?;
                        return self
                            .stage_forward_media_source(
                                account,
                                &fallback,
                                MediaKind::Image,
                                filename,
                            )
                            .await;
                    }
                }
                Ok(prepared)
            }
            Err(err) => {
                if let Some(fallback) = fallback {
                    self.check_forward_running(cancel)?;
                    self.stage_forward_media_source(account, &fallback, MediaKind::Image, filename)
                        .await
                } else {
                    Err(err)
                }
            }
        }
    }

    /// Resolve and stage one separate-mode media step.
    pub(super) async fn prepare_forward_media_source(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        kind: MediaKind,
        filename: Option<String>,
        cancel: &AtomicBool,
        original_wait: &mut Duration,
    ) -> Result<PreparedForwardSource> {
        if kind == MediaKind::Image {
            let resolved = self
                .resolve_separate_image_asset(account, source_message_id, cancel, original_wait)
                .await?;
            self.check_forward_running(cancel)?;
            self.stage_separate_image_with_fallback(account, resolved, filename, cancel)
                .await
        } else {
            let asset = self
                .resolve_source_media_asset(account, source_message_id, cancel, None)
                .await?;
            self.check_forward_running(cancel)?;
            self.stage_forward_media_source(account, &asset, kind, filename)
                .await
        }
    }

    /// Stage a resolved source media asset as an outbound upload source, decoding WXGF images
    /// first and carrying `asset.actual_variant` so separate-mode forwards send verified image
    /// originals as original without mislabeling standard, unverified, or decoded WXGF copies.
    pub(super) async fn stage_forward_media_source(
        self: &Arc<Self>,
        account: &str,
        asset: &crate::MediaAsset,
        media_kind: MediaKind,
        preferred_name: Option<String>,
    ) -> Result<PreparedForwardSource> {
        let core = self.clone();
        let account_s = account.to_owned();
        let asset_id = asset.id.clone();
        let actual_variant = asset.actual_variant;
        let desired_name = upload_name(
            preferred_name.or_else(|| asset.filename.clone()),
            fallback_upload_name(media_kind),
        );
        let (source_id, staged_variant) =
            blocking(move || -> Result<(String, Option<MediaVariant>)> {
                let mut stream = core.media_content_stream(&account_s, &asset_id, |_, _| None)?;
                if media_kind == MediaKind::Image && stream.content_type == "image/x-wxgf" {
                    use std::io::Read;
                    let mut raw = Vec::new();
                    stream
                        .body
                        .take(crate::MAX_ORDINARY_SOURCE_BYTES as u64 + 1)
                        .read_to_end(&mut raw)?;
                    ensure!(
                        raw.len() <= crate::MAX_ORDINARY_SOURCE_BYTES,
                        codes::FORWARD_MEDIA_UNAVAILABLE
                    );
                    let decoded = wechat_media::wxgf_preview(&raw)?;
                    let upload_name = match decoded.inspection.content_type.as_str() {
                        "image/png" => "forwarded-image.png",
                        "image/gif" => "forwarded-image.gif",
                        _ => "forwarded-image.jpg",
                    };
                    let uploaded = core.upload_source(
                        &account_s,
                        upload_name,
                        &decoded.inspection.content_type,
                        &decoded.bytes,
                    )?;
                    // A decoded WXGF still is a lossy single-frame preview, never the original.
                    Ok((uploaded.id, None))
                } else {
                    if media_kind == MediaKind::Image {
                        ensure!(
                            stream.byte_length <= MediaKind::Image.max_source_bytes() as u64,
                            codes::SOURCE_SIZE_LIMIT
                        );
                    }
                    let uploaded = core.upload_source_stream(
                        &account_s,
                        &desired_name,
                        &stream.content_type,
                        &mut stream.body,
                    )?;
                    Ok((uploaded.id, actual_variant))
                }
            })
            .await?;
        Ok(PreparedForwardSource::Media {
            source_id,
            actual_variant: staged_variant,
        })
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

#[cfg(test)]
#[path = "forward_source_tests.rs"]
mod tests;
