//! Failed-download renewal policy for incoming media transfers.
//!
//! Incoming downloads deduplicate by deterministic job key (`download:{asset_id}`).
//! When a prior download failed locally or transiently (for example before a protocol
//! fix or on retryable HTTP/auth failure), an explicit new transfer request rotates
//! to a fresh job key (`download:{asset_id}:after:{previous_id}`), preserving the
//! earlier job record. Cancelled, expired, unsupported, permanent local-verdict, and
//! upstream service-rejected video jobs are never renewed, and automatic background
//! downloads do not renew failed video jobs.
use super::*;

/// Whether a download transfer was requested explicitly by a caller or workflow,
/// or admitted automatically by the background received-media worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransferAdmission {
    Explicit,
    Automatic,
}

/// Kinds whose failed download is always replaced by a fresh job when requested
/// again. A failed asset of these kinds reports `retryable`.
fn renews_failed_download(kind: MediaKind) -> bool {
    matches!(
        kind,
        MediaKind::Image | MediaKind::Voice | MediaKind::Sticker
    )
}

/// Whether a recorded video failure code represents a permanent verdict that
/// an explicit re-download cannot resolve for the same message metadata.
fn is_non_renewable_video_error_code(code: Option<&str>) -> bool {
    let Some(code) = code else {
        return false;
    };
    if code.starts_with("unsupported") || code.ends_with("_unsupported") {
        return true;
    }
    code == "media_service_rejected"
        || code == codes::MEDIA_EXPIRED.as_str()
        || code == codes::MEDIA_METADATA_INVALID.as_str()
        || code == codes::MEDIA_METADATA_UNAVAILABLE.as_str()
        || code == codes::MEDIA_KEY_MISSING.as_str()
        || code == codes::MEDIA_SOURCE_CHANGED.as_str()
        || code == codes::MEDIA_IDENTITY_UNAVAILABLE.as_str()
        || code == codes::MESSAGE_RECALLED.as_str()
        || matches!(
            code,
            "tp_media_source_not_allowed" | "tp_media_size_limit" | "tp_media_encoding_refused"
        )
}

/// Whether a job's recorded `serviceStage`/`serviceCode` reflects a permanent
/// upstream rejection rather than a transient HTTP (408/429/5xx) or session
/// auth (`-13`) failure.
fn has_permanent_service_rejection(previous: &MediaJobRecord) -> bool {
    let result = &previous.data["result"];
    let stage = &result["serviceStage"];
    let code = &result["serviceCode"];
    if stage.is_null() && code.is_null() {
        return false;
    }
    let transient_http = stage.as_str() == Some("http")
        && code
            .as_i64()
            .is_some_and(|c| matches!(c, 408 | 429 | 500..=599));
    let transient_auth = matches!(
        stage.as_str(),
        Some(
            "bootstrap"
                | "authentication"
                | "voice"
                | "native_envelope"
                | "channels_authorization"
                | "channels_page"
        )
    ) && code.as_i64()
        == Some(i64::from(
            wechat_protocol::ServiceRejected::SESSION_REJECTED,
        ));
    !(transient_http || transient_auth)
}

/// Whether a prior failed video download job may be replaced by a fresh job on
/// an explicit transfer request. Respects cancelled, expired, unsupported,
/// permanent local-verdict, and upstream service-rejected failures.
pub(super) fn renewable_failed_video_job(previous: &MediaJobRecord, asset_id: &str) -> bool {
    previous.kind == "download"
        && previous.state == "failed"
        && !previous.cancel_requested
        && previous.data["assetId"].as_str() == Some(asset_id)
        && !is_non_renewable_video_error_code(previous.error_code.as_deref())
        && !has_permanent_service_rejection(previous)
}

impl Core {
    /// Resolve the deterministic job key for a download transfer.
    ///
    /// Always walks existing `:after:` links to the chain's last recorded job
    /// so both explicit and automatic callers deduplicate onto the current tail
    /// rather than stalling on a stale earlier link, then advances one step past
    /// the tail only when the tail is renewable for this admission mode.
    pub(super) fn resolve_download_job_key(
        &self,
        account: &str,
        asset: &MediaAsset,
        is_channels: bool,
        admission: TransferAdmission,
    ) -> String {
        let mut key = format!("download:{}", asset.id);
        let mut tail: Option<(String, MediaJobRecord)> = None;
        while let Ok(job) = self.store.media_job_by_key(account, &key) {
            let next_key = format!("download:{}:after:{}", asset.id, job.id);
            tail = Some((key, job));
            key = next_key;
        }
        let Some((tail_key, last)) = tail else {
            return key;
        };
        let renews_video = !is_channels
            && asset.kind == MediaKind::Video
            && admission == TransferAdmission::Explicit;
        let renewable = if is_channels {
            match last.state.as_str() {
                "available" => asset.state != "available",
                "failed" | "cancelled" | "expired" => true,
                _ => false,
            }
        } else if renews_failed_download(asset.kind) {
            // Voice, image, or sticker re-download starts a fresh job when the
            // prior attempt failed (e.g. after upgrading past a strict HEIC original
            // failure, a DNS fix, or transient server drift), while keeping cancelled
            // jobs respected so automatic downloads do not restart them.
            last.state == "failed"
        } else if renews_video {
            renewable_failed_video_job(&last, &asset.id)
        } else {
            false
        };
        if renewable {
            key
        } else {
            tail_key
        }
    }

    /// The stored asset mirrors its job's retryability. When an explicit new
    /// request can renew a failed download, the API reports the asset as
    /// `retryable` while leaving the historical failed job itself non-retryable.
    pub(super) fn report_renewal(&self, account: &str, asset: &mut MediaAsset) {
        if asset.state != "failed" {
            return;
        }
        if asset.favorite_id.is_some() {
            asset.retryable = favorites::favorite_failure_retryable(asset.reason.as_deref());
        } else if renews_failed_download(asset.kind) {
            asset.retryable = true;
        } else if asset.kind == MediaKind::Video
            && !self.channels_asset(account, &asset.id).unwrap_or(true)
        {
            let renewable = match asset
                .job_id
                .as_deref()
                .and_then(|job_id| self.store.media_job(account, job_id).ok())
            {
                Some(job) => renewable_failed_video_job(&job, &asset.id),
                None => !is_non_renewable_video_error_code(asset.reason.as_deref()),
            };
            if renewable {
                asset.retryable = true;
            }
        }
    }
}
