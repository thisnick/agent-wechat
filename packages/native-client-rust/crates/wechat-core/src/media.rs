//! Server-owned media transfers and one-shot outgoing media jobs.
use crate::media_types::*;
use crate::upstream::media::{MediaBody, MediaSubmission};
use crate::{source_message_id, Core};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use wechat_protocol::{
    file_upload::FileUploadReservation,
    media::{
        LargeCdnRoute, MediaDescriptor, MediaQuality, PreparedAsyncUpload, PreparedImageUpload,
        PreparedVideoUpload, StickerDescriptor, TpMediaDescriptor, UploadedImage, UploadedMedia,
        UploadedVideo,
    },
};
use wechat_store::{MediaAssetRecord, MediaJobRecord, OwnedMediaSource};
#[path = "media_auto.rs"]
mod automatic;
#[path = "media_plain.rs"]
mod plain;
use plain::{OwnedPayload, Payload, PlainFile};
#[path = "media_content.rs"]
mod content;
pub(crate) use content::VerifiedContent;
#[path = "media_identity.rs"]
mod identity;
#[path = "media_plan_compaction.rs"]
mod plan_compaction;
#[path = "sticker_catalog.rs"]
mod sticker_catalog;
#[path = "sticker_jobs.rs"]
mod sticker_jobs;
#[path = "sticker_media.rs"]
mod sticker_media;
#[path = "sticker_pack_download.rs"]
mod sticker_pack_download;
#[path = "sticker_pack_jobs.rs"]
mod sticker_pack_jobs;
#[path = "sticker_pack_projection.rs"]
mod sticker_pack_projection;
#[path = "sticker_preparations.rs"]
mod sticker_preparations;
#[path = "sticker_projection.rs"]
mod sticker_projection;
#[path = "sticker_send.rs"]
mod sticker_send;
#[path = "sticker_sync.rs"]
mod sticker_sync;
#[path = "media_storage.rs"]
mod storage;
#[path = "media_video.rs"]
mod video;
#[path = "media_voice.rs"]
pub(crate) mod voice;

use crate::account_network::AccountNetworkPermit as MediaAccountPermit;

#[derive(Clone, Serialize, Deserialize)]
struct MediaAuthorizationFence {
    authorization: [u8; 32],
    logout_epoch: Option<Vec<u8>>,
}
type MediaPlan = (MediaKind, MediaVariant, DownloadPlan, Option<String>);

/// The shared card a message carries, and whether it is the message's own card rather than one
/// embedded in a quote.
fn message_card(msg: &wechat_profile::Message) -> Option<(crate::links::ParsedLink, bool)> {
    let app = crate::quotes::message_app(msg)?;
    match crate::quotes::quoted_link(&app) {
        Some(quoted) => Some((quoted, false)),
        None => app.link.map(|own| (own, true)),
    }
}

/// A card's thumbnail, plus the video of a message's own Channels card. A quoted Channels card
/// shows only its cover.
fn card_plans(link: crate::links::ParsedLink, direct: bool) -> Vec<MediaPlan> {
    let mut plans: Vec<MediaPlan> = link
        .thumbnail
        .into_iter()
        .map(|source| {
            (
                MediaKind::Image,
                MediaVariant::Thumbnail,
                DownloadPlan::LinkThumbnail { source },
                Some("link-preview".into()),
            )
        })
        .collect();
    if let (true, Some(Some(video))) = (direct, link.channels) {
        plans.push((
            MediaKind::Video,
            MediaVariant::Normal,
            DownloadPlan::Channels {
                object_id: video.object_id,
                nonce: video.nonce,
            },
            Some("channels-video.mp4".into()),
        ));
    }
    plans
}

fn cdn_transfer<T>(
    permit: Option<&mut MediaAccountPermit>,
    core: &Core,
    account: &str,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if let Some(permit) = permit {
        permit.transfer(core, account, action)
    } else {
        action()
    }
}

/// How much of an uploaded file was read back before its message is sent.
enum Readback {
    /// Every byte was downloaded; this is its SHA-256.
    Whole(String),
    /// Only the first range of a large file was fetched.
    FirstRange,
}

/// Check an uploaded ordinary file against its source before the message that
/// points at it is submitted.
///
/// A file below the large-file size is downloaded whole and its SHA-256
/// compared. A large file (over 25 MiB) is checked from one request instead:
/// the reply's total size and MD5 fields must match the upload, and the
/// decrypted first range must equal the start of `source`, which shows the
/// object exists under the returned ID and decrypts with the key the message
/// will carry. Bytes after the first range are not read. The official client
/// sends the message after `complete` without reading the object back at all;
/// each block was sent with its MD5 and acknowledged by the server during
/// upload, and downloading everything again cost a second full transfer
/// (#894).
fn read_back_uploaded_file(
    cdn: &dyn crate::upstream::media::MediaTransport,
    uploaded: &UploadedMedia,
    source: &PlainFile,
    progress: crate::upstream::media::Progress<'_>,
) -> Result<Readback> {
    if uploaded.descriptor.quality != MediaQuality::LargeFile {
        // Readback only needs the digest, so nothing is kept.
        let downloaded = cdn.download_to(&uploaded.descriptor, progress, &mut std::io::sink())?;
        ensure!(
            downloaded.sha256 == uploaded.sha256,
            "media_integrity_failed"
        );
        return Ok(Readback::Whole(downloaded.sha256));
    }
    let start = cdn.download_first_range(&uploaded.descriptor, progress)?;
    ensure!(
        !start.is_empty() && start.len() as u64 <= source.byte_length,
        "media_integrity_failed"
    );
    let mut expected = vec![0; start.len()];
    std::io::Read::read_exact(&mut source.open()?, &mut expected)?;
    ensure!(start == expected, "media_integrity_failed");
    // The check is finished, so the job should not sit at one range of many.
    let total = (source.byte_length / 16 + 1) * 16;
    progress(total, Some(total))?;
    Ok(Readback::FirstRange)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
enum DownloadPlan {
    LinkThumbnail {
        source: crate::links::LinkThumbnail,
    },
    Cdn {
        descriptor: MediaDescriptor,
    },
    /// Enterprise WeChat (WeCom) encrypted HTTP media (`tpurl`/`tphdurl`/`tpthumburl`/`tpvideourl`).
    TpHttp {
        descriptor: TpMediaDescriptor,
    },
    /// A Channels post's video. Only the post identity is kept; playback material is resolved
    /// fresh for each transfer and never stored.
    Channels {
        object_id: u64,
        nonce: String,
    },
    Sticker {
        descriptor: StickerDescriptor,
    },
    SavedSticker {
        id: String,
        url: String,
    },
    Voice {
        server_id: u64,
        length: u32,
        inline: Option<Vec<u8>>,
        as_wav: bool,
        #[serde(default)]
        voice_format: Option<u32>,
        #[serde(default)]
        cdn: Option<wechat_protocol::media::VoiceCdnDescriptor>,
    },
    CachedOnly,
}
#[derive(Clone, Serialize, Deserialize)]
struct VoicePart {
    client_id: String,
    encoded: Vec<u8>,
    duration_ms: u32,
    status: String,
    server_id: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct UploadMaterial {
    key: Vec<u8>,
    file_key: String,
    #[serde(default)]
    task_id: u64,
}
impl Drop for UploadMaterial {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
        self.file_key.zeroize();
        self.task_id.zeroize();
    }
}
#[derive(Clone, Serialize)]
struct ImageUploadReceipt {
    #[serde(flatten)]
    uploaded: UploadedImage,
    // The existing CDN carrier also uploads a compact original for standard sends.
    // Keep that operational receipt for readback/recovery, but never advertise or
    // project it as a message asset.
    #[serde(skip_serializing_if = "Option::is_none")]
    unadvertised_original: Option<UploadedMedia>,
}
impl<'de> Deserialize<'de> for ImageUploadReceipt {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Saved {
            #[serde(flatten)]
            uploaded: UploadedImage,
            #[serde(default)]
            unadvertised_original: Option<UploadedMedia>,
            // Old receipts without this field always advertised their original.
            #[serde(default)]
            original_advertised: Option<bool>,
        }
        let mut saved = Saved::deserialize(deserializer)?;
        if saved.original_advertised == Some(false) {
            if let Some(original) = saved.uploaded.original.take() {
                if saved.unadvertised_original.is_some() {
                    return Err(serde::de::Error::custom(
                        "conflicting image upload receipts",
                    ));
                }
                saved.unadvertised_original = Some(original);
            }
        }
        Ok(Self {
            uploaded: saved.uploaded,
            unadvertised_original: saved.unadvertised_original,
        })
    }
}
impl ImageUploadReceipt {
    fn new(mut uploaded: UploadedImage, quality: ImageSendQuality) -> Result<Self> {
        if quality == ImageSendQuality::Original {
            ensure!(
                uploaded.original.is_some(),
                "uploaded_image_original_missing"
            );
        }
        let unadvertised_original = if quality == ImageSendQuality::Standard {
            uploaded.original.take()
        } else {
            None
        };
        Ok(Self {
            uploaded,
            unadvertised_original,
        })
    }
    fn variants_for_verification(&self) -> impl Iterator<Item = &UploadedMedia> {
        self.uploaded
            .original
            .iter()
            .chain(self.unadvertised_original.iter())
            .chain([&self.uploaded.standard, &self.uploaded.thumbnail])
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct SendPlan {
    request: MediaSendRequest,
    client_id: String,
    created_at: u32,
    material: Option<UploadMaterial>,
    #[serde(default)]
    reservation: Option<FileUploadReservation>,
    #[serde(default)]
    file_upload_progress_id: Option<String>,
    uploaded_file: Option<UploadedMedia>,
    uploaded_image: Option<ImageUploadReceipt>,
    #[serde(default)]
    image_variant_sizing: ImageVariantSizing,
    uploaded_video: Option<UploadedVideo>,
    #[serde(default)]
    prepared_video_thumbnail_source_id: Option<String>,
    #[serde(default)]
    prepared_video_source_id: Option<String>,
    #[serde(default)]
    original_video_material: Option<UploadMaterial>,
    voice: Vec<VoicePart>,
    #[serde(default)]
    reuse_completed_upload: Option<CompletedUploadReuse>,
}
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
enum ImageVariantSizing {
    #[default]
    Legacy,
    DownscaleOnly,
}
#[derive(Clone, Serialize, Deserialize)]
struct CompletedUploadReuse {
    version: u32,
    source_sha256: String,
    plan_binding_sha256: String,
    authorization: MediaAuthorizationFence,
}
fn no_final_media_submission(row: &MediaJobRecord) -> bool {
    row.data.is_object()
        && (row.data["result"].is_null() || row.data["result"].is_object())
        && row.data["serverMessageId"].is_null()
        && row.data["result"]["nativeReceipt"].is_null()
        && (row.data["result"]["messageIds"].is_null()
            || row.data["result"]["messageIds"]
                .as_array()
                .is_some_and(|ids| ids.is_empty()))
}
fn validate_completed_upload_plan(
    plan: &SendPlan,
    source: &OwnedMediaSource,
    source_md5: Option<&str>,
) -> Result<()> {
    ensure!(
        plan.request.kind == MediaKind::File
            && plan.request.source_id == source.id
            && plan.request.standard_source_id.is_none()
            && plan.request.thumbnail_source_id.is_none()
            && plan.uploaded_image.is_none()
            && plan.uploaded_video.is_none()
            && plan.voice.is_empty()
            && source.byte_length > MAX_ORDINARY_SOURCE_BYTES as u64
            && source.byte_length <= MAX_SOURCE_BYTES as u64,
        "completed_upload_retry_not_admitted"
    );
    validate_destination(&plan.request.thread_id)?;
    let uploaded = plan
        .uploaded_file
        .as_ref()
        .context("completed_upload_retry_not_admitted")?;
    let material = plan
        .material
        .as_ref()
        .context("completed_upload_retry_not_admitted")?;
    let reservation = plan
        .reservation
        .as_ref()
        .context("completed_upload_retry_not_admitted")?;
    reservation.validate()?;
    let progress = plan
        .file_upload_progress_id
        .as_deref()
        .context("completed_upload_retry_not_admitted")?;
    let prefix = format!("{}_{}_", plan.request.thread_id, plan.created_at);
    let suffix = progress
        .strip_prefix(&prefix)
        .context("completed_upload_retry_not_admitted")?;
    let local = suffix
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .context("completed_upload_retry_not_admitted")?;
    ensure!(
        plan.created_at > 0
            && suffix == local.to_string()
            && plan.client_id == format!("{progress}_xwechat_1")
            && plan.client_id.len() <= 1024
            && material.task_id != 0
            && material.key.len() == 16
            && material.file_key.len() == 32
            && material.file_key.bytes().all(|b| b.is_ascii_hexdigit())
            && uploaded.descriptor.aes_key == material.key
            && uploaded.descriptor.quality == file_upload_quality(source.byte_length as usize)
            && uploaded.descriptor.strict_size
            && uploaded.descriptor.expected_bytes == Some(source.byte_length)
            && uploaded.descriptor.expected_md5.as_deref() == Some(uploaded.md5.as_str())
            && !uploaded.descriptor.file_id.is_empty()
            && uploaded.descriptor.file_id.len() <= 8192
            && !uploaded.descriptor.file_id.chars().any(char::is_control)
            && uploaded.plaintext_bytes as u64 == source.byte_length
            && uploaded.file_name == source.name
            && uploaded.sha256 == source.sha256
            && source.sha256.len() == 64
            && source.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && uploaded.md5.len() == 32
            && uploaded.md5.bytes().all(|b| b.is_ascii_hexdigit())
            && source_md5.is_none_or(|value| value == uploaded.md5),
        "completed_upload_retry_not_admitted"
    );
    if let Some(reuse) = &plan.reuse_completed_upload {
        ensure!(
            reuse.version == 1
                && reuse.source_sha256 == source.sha256
                && reuse.plan_binding_sha256 == completed_upload_binding(plan)?,
            "completed_upload_retry_not_admitted"
        );
    }
    Ok(())
}
fn completed_upload_binding(plan: &SendPlan) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&json!({
        "request":plan.request,"clientId":plan.client_id,"createdAt":plan.created_at,
        "material":plan.material,"reservation":plan.reservation,
        "progressId":plan.file_upload_progress_id,"uploadedFile":plan.uploaded_file
    }))?))
}
pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn validate_send_source_sizes(
    request: &MediaSendRequest,
    primary: u64,
    standard: Option<u64>,
    thumbnail: Option<u64>,
) -> Result<()> {
    ensure!(
        request.kind == MediaKind::Video || request.video_quality.is_none(),
        "invalid_video_quality"
    );
    ensure!(
        request.kind == MediaKind::Image || request.image_quality.is_none(),
        "invalid_image_quality"
    );
    ensure!(
        request.kind == MediaKind::Image || standard.is_none(),
        "unsupported_standard_variant"
    );
    ensure!(
        matches!(request.kind, MediaKind::Image | MediaKind::Video) || thumbnail.is_none(),
        "unsupported_thumbnail_variant"
    );
    ensure!(
        primary > 0 && primary <= request.kind.max_source_bytes() as u64,
        "source_size_limit"
    );
    for size in [standard, thumbnail].into_iter().flatten() {
        ensure!(
            size > 0 && size <= MAX_ORDINARY_SOURCE_BYTES as u64,
            "source_size_limit"
        );
    }
    Ok(())
}
fn file_upload_quality(bytes: usize) -> MediaQuality {
    if bytes > wechat_protocol::media::MAX_CDN_TRANSFER_BYTES {
        MediaQuality::LargeFile
    } else {
        MediaQuality::File
    }
}
fn file_uses_multiphase(bytes: usize) -> bool {
    bytes > MAX_ORDINARY_SOURCE_BYTES
}
fn new_upload_task_id() -> Result<u64> {
    Ok(u64::from_le_bytes(wechat_protocol::crypto::random::<8>()?).max(1))
}
fn initialize_file_upload_ids(plan: &mut SendPlan, source_bytes: usize) -> Result<bool> {
    if plan.request.kind != MediaKind::File || source_bytes <= MAX_ORDINARY_SOURCE_BYTES {
        return Ok(false);
    }
    if plan.file_upload_progress_id.is_some() {
        return Ok(false);
    }
    ensure!(
        plan.reservation.is_none() && plan.uploaded_file.is_none(),
        "file_reservation_needs_review"
    );
    let local = u32::from_le_bytes(wechat_protocol::crypto::random::<4>()?).max(1);
    let progress_id = format!("{}_{}_{local}", plan.request.thread_id, plan.created_at);
    plan.client_id = format!("{progress_id}_xwechat_1");
    plan.file_upload_progress_id = Some(progress_id);
    Ok(true)
}
/// ID prefix of the stored previews earlier versions kept as uploads. Previews
/// are now decoded on request; maintenance deletes these rows.
const WXGF_PREVIEW_PREFIX: &str = "wxgf-preview-v1_";
fn media_request_hash(
    request: &MediaSendRequest,
    primary: &str,
    standard: Option<&str>,
    thumbnail: Option<&str>,
    filename: Option<&str>,
) -> Result<String> {
    let mut normalized = json!({"threadId":request.thread_id,"kind":request.kind,"playSeconds":request.play_seconds,"durationMs":request.duration_ms,"filename":filename,"sourceHashes":{"primary":primary,"standard":standard,"thumbnail":thumbnail}});
    if let Some(quality) = request.video_quality {
        normalized["videoQuality"] = serde_json::to_value(quality)?;
    }
    // Omitted and `standard` are the same request, so only `original` is hashed.
    if request.image_quality == Some(ImageSendQuality::Original) {
        normalized["imageQuality"] = serde_json::to_value(ImageSendQuality::Original)?;
    }
    Ok(digest(&serde_json::to_vec(&normalized)?))
}
fn public_job(account: &str, row: &MediaJobRecord) -> MediaJob {
    MediaJob {
        id: row.id.clone(),
        account_id: account.into(),
        kind: row.kind.clone(),
        state: row.state.clone(),
        phase: row.phase.clone(),
        attempts: row.attempts,
        cancel_requested: row.cancel_requested,
        retryable: row.retryable,
        reason: row.error_code.clone(),
        asset_id: row.data["assetId"].as_str().map(str::to_string),
        source_id: row.data["sourceId"].as_str().map(str::to_string),
        thread_id: row.data["threadId"].as_str().map(str::to_string),
        server_message_id: row.data["serverMessageId"].as_str().map(str::to_string),
        completed_bytes: row.data["completedBytes"].as_u64().unwrap_or(0),
        total_bytes: row.data["totalBytes"].as_u64(),
        result: row.data["result"].clone(),
        created_at: row.created_at.clone(),
        updated_at: row.updated_at.clone(),
    }
}
impl Core {
    pub fn upload_source(
        &self,
        account: &str,
        name: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<OwnedMediaSource> {
        self.upload_source_stream(account, name, mime, &mut &bytes[..])
    }
    /// Store an upload read from `input`, encrypting it as it arrives so the
    /// whole file is never held in memory. An empty input or one longer than the
    /// upload limit fails with `source_size_limit` and stores nothing.
    pub fn upload_source_stream(
        &self,
        account: &str,
        name: &str,
        mime: &str,
        input: &mut dyn std::io::Read,
    ) -> Result<OwnedMediaSource> {
        self.store.account(account)?;
        ensure!(
            !name.is_empty()
                && name.len() <= 255
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\'])
                && !name.chars().any(|c| c.is_control()),
            "invalid_upload_filename"
        );
        ensure!(
            mime.len() <= 128 && !mime.chars().any(|c| c.is_control()),
            "invalid_content_type"
        );
        let id = format!("upload_{}", uuid::Uuid::new_v4());
        self.store
            .create_media_source_streamed(account, &id, name, mime, |file| {
                let (length, sha256) = self
                    .vault
                    .seal_media_stream(
                        account,
                        &format!("source:{id}"),
                        input,
                        file,
                        MAX_SOURCE_BYTES as u64,
                    )
                    .map_err(|error| {
                        if error.to_string() == "protected record exceeds limit" {
                            anyhow::anyhow!("source_size_limit")
                        } else {
                            error
                        }
                    })?;
                ensure!(length > 0, "source_size_limit");
                Ok((length, sha256))
            })
            .map_err(|error| {
                match error
                    .chain()
                    .find(|cause| cause.to_string() == "source_size_limit")
                {
                    Some(_) => anyhow::anyhow!("source_size_limit"),
                    None => error,
                }
            })
    }
    /// Decrypt an upload into a new private file at `path`, checking its length
    /// and SHA-256 before returning. Memory stays bounded for any upload size.
    /// On any failure the file is removed, so nothing unverified remains.
    pub(crate) fn source_to_file(
        &self,
        account: &str,
        id: &str,
        path: &std::path::Path,
    ) -> Result<OwnedMediaSource> {
        use sha2::{Digest, Sha256};
        struct Hashing<W> {
            inner: W,
            hash: Sha256,
            length: u64,
        }
        impl<W: std::io::Write> std::io::Write for Hashing<W> {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                let written = self.inner.write(data)?;
                self.hash.update(&data[..written]);
                self.length += written as u64;
                Ok(written)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.inner.flush()
            }
        }
        let result = (|| -> Result<OwnedMediaSource> {
            let (meta, mut reader) = self.store.media_source_reader(account, id)?;
            let file = wechat_platform::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            let mut output = Hashing {
                inner: std::io::BufWriter::new(file),
                hash: Sha256::new(),
                length: 0,
            };
            self.vault.open_media_stream(
                account,
                &format!("source:{id}"),
                &mut reader,
                &mut output,
            )?;
            std::io::Write::flush(&mut output)?;
            ensure!(
                output.length == meta.byte_length
                    && format!("{:x}", output.hash.finalize()) == meta.sha256,
                "source_integrity_failed"
            );
            Ok(meta)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(path);
        }
        result
    }
    fn source_bytes(&self, account: &str, id: &str) -> Result<(OwnedMediaSource, Vec<u8>)> {
        let (meta, sealed) = self.store.media_source(account, id)?;
        let mut opened = self
            .vault
            .open_media_record(account, &format!("source:{id}"), &sealed)?;
        let bytes = std::mem::take(&mut *opened);
        ensure!(
            bytes.len() as u64 == meta.byte_length && digest(&bytes) == meta.sha256,
            "source_integrity_failed"
        );
        Ok((meta, bytes))
    }
    pub fn media_asset(&self, account: &str, id: &str) -> Result<MediaAsset> {
        let row = self.store.media_asset(account, id)?;
        self.authorize_media_record(account, &row)?;
        let mut asset: MediaAsset = serde_json::from_value(row.metadata.clone())?;
        if row.metadata["preparationExpiresAt"]
            .as_i64()
            .is_some_and(|expiry| expiry <= chrono::Utc::now().timestamp())
        {
            asset.state = "expired".into();
            asset.reason = Some("sticker_preparation_expired".into());
            asset.content_url = None;
        }
        if row.message_id.is_some() {
            asset.advertised_byte_length =
                automatic::advertised_length(&self.asset_plan(account, &row)?.plan);
        }
        asset.auto_download_allowed = Some(automatic::allowed(
            &asset,
            self.store
                .account_settings(account)?
                .auto_download_max_bytes,
        ));
        report_renewal(&mut asset);
        Ok(asset)
    }
    pub fn media_content(&self, account: &str, id: &str) -> Result<MediaContent> {
        self.media_content_owned(account, id, false)
    }
    fn media_content_owned(
        &self,
        account: &str,
        id: &str,
        retained_preparation: bool,
    ) -> Result<MediaContent> {
        let metadata = self.store.media_asset(account, id)?;
        self.authorize_media_record(account, &metadata)?;
        ensure!(
            retained_preparation
                || metadata.metadata["preparationExpiresAt"]
                    .as_i64()
                    .is_none_or(|expiry| expiry > chrono::Utc::now().timestamp()),
            "sticker_preparation_expired"
        );
        let asset: MediaAsset = serde_json::from_value(metadata.metadata)?;
        ensure!(asset.state == "available", "media_not_available");
        let row = self.store.media_asset_with_payload(account, id)?;
        self.authorize_media_record(account, &row)?;
        let asset: MediaAsset = serde_json::from_value(row.metadata.clone())?;
        ensure!(asset.state == "available", "media_not_available");
        let bytes = match row.payload.as_deref() {
            Some(sealed) => {
                let mut opened =
                    self.vault
                        .open_media_record(account, &format!("asset:{id}"), sealed)?;
                std::mem::take(&mut *opened)
            }
            // No copy is kept here once the official profile holds the bytes.
            None => {
                let key = self
                    .store
                    .media_asset_profile_key(account, id)?
                    .context("media_not_cached")?;
                self.profile_media_bytes(account, &asset, &key)?
            }
        };
        ensure!(
            asset.byte_length == Some(bytes.len() as u64)
                && asset.sha256.as_deref() == Some(&digest(&bytes)),
            "media_integrity_failed"
        );
        self.authorize_media_record(account, &row)?;
        Ok(MediaContent {
            bytes,
            content_type: asset
                .content_type
                .unwrap_or_else(|| "application/octet-stream".into()),
            sha256: asset.sha256.context("media_integrity_failed")?,
            filename: asset.filename,
            source_sha256: None,
        })
    }
    pub fn media_preview_content(&self, account: &str, id: &str) -> Result<MediaContent> {
        // The preview is decoded from the verified source each time; no copy of
        // it is stored.
        let original = self.media_content(account, id)?;
        let asset = self.media_asset(account, id)?;
        let preview = asset.preview.context("media_preview_unavailable")?;
        ensure!(
            preview.source_sha256 == original.sha256,
            "media_integrity_failed"
        );
        let decoded = if asset.kind == MediaKind::Sticker {
            wechat_media::sticker_preview(&original.bytes)?.contact_sheet
        } else {
            Self::wxgf_preview(&original.bytes)?
        };
        let sha256 = digest(&decoded.bytes);
        if sha256 != preview.sha256
            || decoded.bytes.len() as u64 != preview.byte_length
            || decoded.inspection.content_type != preview.content_type
        {
            // A different FFmpeg build can encode the same frame differently.
            // Record what is served now, so the next read of this attachment
            // describes the preview a client will receive.
            let mut described = self.media_asset(account, id)?;
            if let Some(recorded) = described.preview.as_mut() {
                recorded.sha256 = sha256.clone();
                recorded.byte_length = decoded.bytes.len() as u64;
                recorded.content_type = decoded.inspection.content_type.clone();
            }
            self.store
                .save_media_asset(account, id, &serde_json::to_value(&described)?, None)?;
        }
        self.media_asset(account, id)?;
        Ok(MediaContent {
            sha256,
            bytes: decoded.bytes,
            content_type: decoded.inspection.content_type,
            filename: Some(preview.filename),
            source_sha256: Some(original.sha256),
        })
    }
    pub fn media_job(&self, account: &str, id: &str) -> Result<MediaJob> {
        Ok(public_job(account, &self.store.media_job(account, id)?))
    }
    pub fn media_job_by_key(&self, account: &str, key: &str) -> Result<MediaJob> {
        Ok(public_job(
            account,
            &self
                .store
                .media_job_by_key(account, &format!("send:{key}"))?,
        ))
    }
    pub fn cancel_media_job(&self, account: &str, id: &str) -> Result<MediaJob> {
        let row = self.store.cancel_media_job(account, id)?;
        Ok(public_job(account, &row))
    }
    pub fn retry_media_job(self: &Arc<Self>, account: &str, id: &str) -> Result<MediaJob> {
        let row = self.store.retry_media_job(account, id)?;
        self.spawn_media_worker(account, id);
        Ok(public_job(account, &row))
    }
    pub async fn retry_media_job_reuse_completed_upload(
        self: &Arc<Self>,
        account: &str,
        id: &str,
    ) -> Result<MediaJob> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let id = id.to_owned();
        let (row, account) = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let row = core.queue_completed_upload_reuse(&account, &id)?;
            Ok::<_, anyhow::Error>((row, account))
        })
        .await
        .context("media_retry_admission_stopped")??;
        self.spawn_media_worker(&account, &row.id);
        Ok(public_job(&account, &row))
    }
    fn queue_completed_upload_reuse(&self, account: &str, id: &str) -> Result<MediaJobRecord> {
        ensure!(
            !self.media_network_suspended(account)? && !self.stopping.load(Ordering::Acquire),
            "media_disconnected"
        );
        let expected = self.store.media_job(account, id)?;
        ensure!(
            expected.kind == "send"
                && expected.state == "unsupported"
                && expected.phase == "readback"
                && expected.error_code.as_deref() == Some("unsupported_media")
                && expected.attempts < 3
                && !expected.cancel_requested
                && no_final_media_submission(&expected),
            "completed_upload_retry_not_admitted"
        );
        let mut plan: SendPlan = serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("media-job:{id}"),
            &expected.payload,
        )?)?;
        let source = self
            .store
            .media_source_metadata(account, &plan.request.source_id)?;
        validate_completed_upload_plan(&plan, &source, None)?;
        let authorization = self.media_authorization_fence(account)?;
        plan.reuse_completed_upload = Some(CompletedUploadReuse {
            version: 1,
            source_sha256: source.sha256.clone(),
            plan_binding_sha256: completed_upload_binding(&plan)?,
            authorization: authorization.clone(),
        });
        let payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(&plan)?,
        )?;
        let state_cipher = self
            .store
            .runtime(account, "account-state")?
            .context("auth_required")?;
        let request_hash = media_request_hash(
            &plan.request,
            &source.sha256,
            None,
            None,
            Some(&source.name),
        )?;
        self.store.retry_media_job_completed_upload(
            account,
            wechat_store::CompletedUploadRetry {
                expected: &expected,
                source: &source,
                request_hash: &request_hash,
                expected_authorization: &state_cipher,
                expected_logout_epoch: authorization.logout_epoch.as_deref(),
                ownership_generation: &self.ownership_generation,
                payload: &payload,
            },
        )
    }
    pub fn resume_media_jobs(self: &Arc<Self>) -> Result<usize> {
        let mut n = 0;
        for account in self.store.accounts()? {
            for id in self.store.pending_media_projections(&account.id)? {
                let core = self.clone();
                let account = account.id.clone();
                tokio::spawn(async move {
                    if let Ok(_guard) = core.lock_account(&account).await {
                        let local = core.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            local.project_media_send_receipts(&account, &id)
                        })
                        .await;
                    }
                });
            }
            let suspended = self.media_network_suspended(&account.id)?;
            for id in self.store.queued_media_jobs(&account.id)? {
                if suspended && self.store.media_job(&account.id, &id)?.kind != "sticker_prepare" {
                    continue;
                }
                self.spawn_media_worker(&account.id, &id);
                n += 1;
            }
        }
        Ok(n)
    }
    fn spawn_media_worker(self: &Arc<Self>, account: &str, id: &str) {
        let core = self.clone();
        let account = account.to_string();
        let id = id.to_string();
        tokio::spawn(async move {
            let result = core.clone().run_media_worker(&account, &id).await;
            if result.is_err() {
                let _ = core.fail_media_job(&account, &id, "worker_interrupted");
            }
        });
    }
    /// Read already indexed media on consistent snapshots; only missing indexing uses the writer.
    pub async fn media_assets_concurrent(
        self: &Arc<Self>,
        account: &str,
        ids: Vec<String>,
    ) -> Result<Vec<(String, Result<Vec<MediaAsset>>)>> {
        ensure!(
            !ids.is_empty()
                && ids.len() <= 40
                && ids.iter().all(|id| !id.is_empty() && id.len() <= 8192),
            "invalid_request"
        );
        let owned = account.to_owned();
        let rows = self
            .read(account, move |core| {
                Ok(ids
                    .into_iter()
                    .map(|id| {
                        let value = core.indexed_message_media(&owned, &id);
                        (id, value)
                    })
                    .collect::<Vec<_>>())
            })
            .await?;
        if rows.iter().all(|(_, result)| !matches!(result, Ok(None))) {
            return Ok(rows
                .into_iter()
                .map(|(id, result)| (id, result.map(Option::unwrap)))
                .collect());
        }
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            Ok(rows
                .into_iter()
                .map(|(id, result)| {
                    let result = match result {
                        Ok(None) => core.media_assets(&account, &id),
                        Ok(Some(assets)) => Ok(assets),
                        Err(error) => Err(error),
                    };
                    (id, result)
                })
                .collect())
        })
        .await?
    }
    fn indexed_message_media(
        &self,
        account: &str,
        message_id: &str,
    ) -> Result<Option<Vec<MediaAsset>>> {
        let reader = self.profile_reader_owned(account)?;
        self.ensure_message_not_recalled_with_reader(account, message_id, &reader)?;
        let own = self.profile_username(account)?;
        let msg = reader.message(&source_message_id(message_id)?, own.as_deref())?;
        if !matches!(msg.message_type, 3 | 34 | 43 | 47 | 49) {
            return Ok(Some(vec![]));
        }
        let rows = self.store.media_assets(account, message_id)?;
        if rows.is_empty() {
            return Ok(None);
        }
        if msg.message_type == 47 {
            return rows
                .iter()
                .map(|row| self.media_asset(account, &row.id))
                .collect::<Result<Vec<_>>>()
                .map(Some);
        }
        let binding = identity::capture(&msg)?;
        let content = msg
            .content
            .text
            .as_deref()
            .context("media_metadata_unavailable")?;
        let mut quoted = msg.clone();
        let plans = if let Some((link, direct)) = message_card(&msg) {
            card_plans(link, direct)
        } else if let Some(content) = crate::quotes::quoted_image_content(&msg) {
            quoted.message_type = 3;
            discover(&quoted, &content)?
        } else if let Some((kind, content)) = crate::quotes::quoted_sticker_content(&msg) {
            quoted.message_type = i64::from(kind);
            quoted.local_type = kind.to_string();
            discover(&quoted, &content)?
        } else {
            discover(&msg, content)?
        };

        let mut assets = vec![];
        for (_, variant, _, _) in plans {
            let hash = digest(&serde_json::to_vec(&(
                "bound-source-v1",
                account,
                &binding,
                variant,
                content,
            ))?);
            let id = format!("asset_{}", &hash[..40]);
            let Some(row) = rows.iter().find(|row| row.id == id) else {
                return Ok(None);
            };
            let asset = self.media_asset(account, &row.id)?;
            if asset.state != "available" {
                return Ok(None);
            }
            assets.push(asset);
        }
        Ok(Some(assets))
    }
    pub fn media_assets(&self, account: &str, message_id: &str) -> Result<Vec<MediaAsset>> {
        let reader = self.profile_reader_owned(account)?;
        self.media_assets_with_reader(account, message_id, &reader)
    }
    #[expect(clippy::too_many_lines)]
    fn media_assets_with_reader(
        &self,
        account: &str,
        message_id: &str,
        reader: &wechat_profile::ProfileReader,
    ) -> Result<Vec<MediaAsset>> {
        self.ensure_message_not_recalled_with_reader(account, message_id, reader)?;
        let own = self.profile_username(account)?;
        let msg = reader.message(&source_message_id(message_id)?, own.as_deref())?;
        if !matches!(msg.message_type, 3 | 34 | 43 | 47 | 49) {
            return Ok(vec![]);
        }
        if msg.message_type == 47 {
            let cached = self.store.media_assets(account, message_id)?;
            if !cached.is_empty() {
                return cached
                    .iter()
                    .map(|row| {
                        self.authorize_media_record(account, row)?;
                        self.media_asset(account, &row.id)
                    })
                    .collect();
            }
        }
        let binding = identity::capture(&msg)?;
        let content = msg
            .content
            .text
            .as_deref()
            .context("media_metadata_unavailable")?;
        let quoted_image = crate::quotes::quoted_image_content(&msg);
        let quoted_sticker = crate::quotes::quoted_sticker_content(&msg);
        let link = message_card(&msg);
        let sidecar_only = quoted_image.is_some()
            || quoted_sticker.is_some()
            || link.is_some()
            || crate::quotes::message_app(&msg).is_some_and(|app| app.sticker.is_some());
        let mut quoted = msg.clone();
        let mut plans = if let Some((link, direct)) = link {
            card_plans(link, direct)
        } else if let Some(content) = &quoted_image {
            quoted.message_type = 3;
            discover(&quoted, content)?
        } else if let Some((kind, content)) = &quoted_sticker {
            quoted.message_type = i64::from(*kind);
            // Embedded subtype belongs to the quote, not the outer reply.
            quoted.local_type = kind.to_string();
            discover(&quoted, content)?
        } else if msg.message_type == 34 && self.streaming_voice_active(account, message_id)? {
            // In-progress streaming voice note (endflag="0") within its bounded settle
            // window: wait for endflag="1" (or fallback settlement) before creating assets.
            vec![]
        } else {
            discover(&msg, content)?
        };
        if msg.message_type == 34 {
            if let Some(server) = &msg.server_message_id {
                // A plan keeps encoded audio only from a retained sync batch,
                // which the profile does not hold yet. When the profile holds
                // the note, a download reads that copy instead.
                let inline = if plan_compaction::profile_voice(reader, &msg).is_some() {
                    None
                } else {
                    self.native_inline(account, &msg)?
                };
                for (_, _, plan, _) in &mut plans {
                    if let DownloadPlan::Voice {
                        server_id,
                        inline: target,
                        ..
                    } = plan
                    {
                        *server_id = server.parse()?;
                        *target = inline.clone();
                    }
                }
            }
        }
        let limit = self
            .store
            .account_settings(account)?
            .auto_download_max_bytes;
        let mut out = vec![];
        for (kind, variant, plan, filename) in plans {
            let identity = digest(&serde_json::to_vec(&(
                "bound-source-v1",
                account,
                &binding,
                variant,
                content,
            ))?);
            let id = format!("asset_{}", &identity[..40]);
            let expires = match &plan {
                DownloadPlan::Cdn { descriptor } => descriptor.expires_at,
                DownloadPlan::TpHttp { descriptor } => descriptor.expires_at,
                DownloadPlan::Sticker { descriptor } => descriptor.expires_at,
                _ => None,
            };
            // Listing restarts retention's idle clock for the row. A row
            // retention removed in between is recreated below with the same ID.
            let existing = self
                .store
                .media_asset(account, &id)
                .ok()
                .filter(|_| self.store.touch_media_asset(account, &id).unwrap_or(false));
            let mut asset = if let Some(existing) = existing {
                serde_json::from_value(existing.metadata)?
            } else {
                let asset = MediaAsset {
                    id: id.clone(),
                    account_id: account.into(),
                    message_id: Some(message_id.into()),
                    kind,
                    variant,
                    actual_variant: None,
                    state: "pending".into(),
                    content_type: None,
                    byte_length: None,
                    advertised_byte_length: automatic::advertised_length(&plan),
                    auto_download_allowed: None,
                    sha256: None,
                    filename,
                    expires_at: expires,
                    reason: None,
                    retryable: true,
                    job_id: None,
                    content_url: None,
                    animation_frames: None,
                    preview: None,
                    official_writeback: if !sidecar_only
                        && matches!(
                            kind,
                            MediaKind::Voice
                                | MediaKind::Image
                                | MediaKind::File
                                | MediaKind::Video
                        ) {
                        "pending"
                    } else {
                        "unsupported"
                    }
                    .into(),
                };
                let sealed = self.vault.seal(
                    account,
                    &format!("plan:{id}"),
                    &serde_json::to_vec(&identity::AuthorizedPlan {
                        identity: Some(binding.clone()),
                        plan: plan.clone(),
                    })?,
                )?;
                self.store.put_media_asset(
                    account,
                    &MediaAssetRecord {
                        id: id.clone(),
                        message_id: Some(message_id.into()),
                        variant: serde_json::to_value(variant)?.as_str().unwrap().into(),
                        kind: serde_json::to_value(kind)?.as_str().unwrap().into(),
                        metadata: serde_json::to_value(&asset)?,
                        plan: sealed,
                        payload: None,
                    },
                )?;
                asset
            };
            if asset.state != "available" && kind == MediaKind::Image && !sidecar_only {
                let q = match variant {
                    MediaVariant::Original => wechat_profile::ImageQuality::Original,
                    MediaVariant::Thumbnail => wechat_profile::ImageQuality::Thumbnail,
                    _ => wechat_profile::ImageQuality::Standard,
                };
                if let Ok(cached) = reader.cached_image(&msg.id, q) {
                    asset = self.cache_asset(
                        account,
                        &id,
                        &cached.media.bytes,
                        &cached.media.media_type,
                        match cached.quality {
                            wechat_profile::VerifiedImageQuality::Original => {
                                Some(MediaVariant::Original)
                            }
                            wechat_profile::VerifiedImageQuality::Standard => {
                                Some(MediaVariant::Standard)
                            }
                            wechat_profile::VerifiedImageQuality::Thumbnail => {
                                Some(MediaVariant::Thumbnail)
                            }
                            wechat_profile::VerifiedImageQuality::Unknown => None,
                        },
                        None,
                    )?;
                }
            }
            if asset.state != "available" && matches!(kind, MediaKind::File | MediaKind::Video) {
                let expected_md5 = match &plan {
                    DownloadPlan::Cdn { descriptor } => descriptor.expected_md5.as_deref(),
                    DownloadPlan::TpHttp { descriptor } => descriptor.expected_md5.as_deref(),
                    _ => None,
                };
                if let Some(md5) = expected_md5 {
                    let cache_kind = if kind == MediaKind::File {
                        wechat_profile::HardlinkKind::File
                    } else {
                        wechat_profile::HardlinkKind::Video
                    };
                    if variant == MediaVariant::Thumbnail {
                        // A video thumbnail is a small JPEG, checked in memory.
                        if let Ok(cached) = reader.cached_hardlink_file(cache_kind, md5) {
                            if let Ok((mime, frames)) =
                                validate_asset_bytes(kind, variant, &cached.bytes)
                            {
                                asset = self.cache_asset(
                                    account,
                                    &id,
                                    &cached.bytes,
                                    &mime,
                                    Some(variant),
                                    frames,
                                )?;
                            }
                        }
                    } else if let Ok(cached) = reader.verified_hardlink_file(cache_kind, md5) {
                        // The profile already holds these bytes, for example after
                        // the same file was sent or received before. They are
                        // checked and sealed from the profile file in steps.
                        let file = PlainFile::existing(
                            cached.path,
                            cached.byte_length,
                            cached.md5,
                            cached.sha256,
                        );
                        if let Ok((mime, frames)) = validate_asset_file(kind, &file) {
                            asset = self.cache_asset_payload(
                                account,
                                &id,
                                Payload::File(&file),
                                &mime,
                                Some(variant),
                                frames,
                            )?;
                        }
                    }
                }
            }
            if asset.state != "available"
                && expires.is_some_and(|t| {
                    t <= wechat_protocol::wire::unix_time().unwrap_or(u32::MAX) as u64
                })
            {
                asset.state = "expired".into();
                asset.reason = Some("media_expired".into());
                asset.retryable = false;
                self.store
                    .save_media_asset(account, &id, &serde_json::to_value(&asset)?, None)?;
            }
            if asset.state == "available" && asset.official_writeback != "complete" {
                asset = self.repair_cached_asset(account, asset)?;
            }
            self.authorize_media_record(account, &self.store.media_asset(account, &id)?)?;
            asset.advertised_byte_length = automatic::advertised_length(&plan);
            asset.auto_download_allowed = Some(automatic::allowed(&asset, limit));
            report_renewal(&mut asset);
            out.push(asset);
        }
        Ok(out)
    }
    fn native_inline(
        &self,
        account: &str,
        msg: &wechat_profile::Message,
    ) -> Result<Option<Vec<u8>>> {
        let Some(server) = &msg.server_message_id else {
            return Ok(None);
        };
        let Some(own) = self.profile_username(account)? else {
            return Ok(None);
        };
        for (id, sealed) in self.store.media_sync_receipts(account)? {
            let plain = self
                .vault
                .open_record(account, &format!("apply:{id}"), &sealed)?;
            let page: wechat_protocol::SyncBatch = serde_json::from_slice(&plain)?;
            for command in page.commands {
                if command.id != 5 {
                    continue;
                }
                let Ok(m) = wechat_protocol::wire::decode_add_message(&command.payload, &own)
                else {
                    continue;
                };
                if m.server_message_id.as_ref() == Some(server)
                    && Some(&m.peer) == msg.peer.as_ref()
                    && m.message_type as i64 == msg.message_type
                    && m.created_at as i64 == msg.create_time
                    && !m.inline_data.is_empty()
                {
                    if m.message_type == 34 {
                        let incomplete = std::str::from_utf8(&m.content)
                            .ok()
                            .and_then(|text| voice::parse_voice_xml(text, Some(&m.peer)))
                            .is_some_and(|v| v.end_flag == Some(0) || v.cancel_flag == Some(1));
                        if incomplete {
                            continue;
                        }
                    }
                    return Ok(Some(m.inline_data));
                }
            }
        }
        Ok(None)
    }
    /// Whether an asset is a Channels video, whose playback material is resolved per transfer.
    fn channels_asset(&self, account: &str, id: &str) -> Result<bool> {
        let stored = self.store.media_asset(account, id)?;
        Ok(matches!(
            self.asset_plan(account, &stored)?.plan,
            DownloadPlan::Channels { .. }
        ))
    }
    pub fn start_media_transfer(
        self: &Arc<Self>,
        account: &str,
        request: MediaTransferRequest,
    ) -> Result<MediaJob> {
        Ok(self.start_media_transfer_owned(account, request)?.0)
    }
    pub(crate) fn start_media_transfer_owned(
        self: &Arc<Self>,
        account: &str,
        request: MediaTransferRequest,
    ) -> Result<(MediaJob, bool)> {
        if let Some(id) = &request.asset_id {
            let captured = self.media_asset(account, id)?;
            ensure!(
                captured.message_id.as_deref() == Some(request.message_id.as_str()),
                "media_source_changed"
            );
        }
        let assets = self.media_assets(account, &request.message_id)?;
        let asset = if let Some(id) = &request.asset_id {
            assets
                .into_iter()
                .find(|a| &a.id == id)
                .context("media_asset_not_found")?
        } else {
            select_asset(assets, request.quality)?
        };
        ensure!(
            request.quality == MediaVariant::Best
                || (asset.variant == request.quality
                    && (asset.state != "available"
                        || asset.actual_variant == Some(request.quality))),
            "unsupported_media_variant"
        );
        if matches!(asset.state.as_str(), "expired" | "unsupported") {
            bail!(
                "{}",
                asset.reason.unwrap_or_else(|| "unsupported_media".into())
            );
        }
        let mut asset = asset;
        let mut key = format!("download:{}", asset.id);
        let is_channels = self.channels_asset(account, &asset.id)?;
        if is_channels {
            // A Channels video is renewable: when its cached file is gone, or its last transfer
            // failed, an explicit new request resolves fresh material in one new job. Nothing
            // retries automatically; each new job comes from a separate request.
            if asset.state == "available" && !self.store.media_asset_cached(account, &asset.id)? {
                asset.state = "pending".into();
                asset.actual_variant = None;
                asset.content_type = None;
                asset.byte_length = None;
                asset.sha256 = None;
                asset.content_url = None;
                asset.reason = None;
                asset.retryable = true;
                self.store.save_media_asset(
                    account,
                    &asset.id,
                    &serde_json::to_value(&asset)?,
                    None,
                )?;
            }
        }
        if is_channels || renews_failed_download(asset.kind) {
            while let Ok(previous) = self.store.media_job_by_key(account, &key) {
                let renewable = if is_channels {
                    match previous.state.as_str() {
                        "available" => asset.state != "available",
                        "failed" | "cancelled" | "expired" => true,
                        _ => false,
                    }
                } else {
                    // Explicit voice, image or sticker re-download starts a fresh job when the
                    // prior attempt failed (e.g. after upgrading past a strict HEIC original
                    // failure, a DNS fix or transient server drift), while keeping cancelled
                    // jobs respected so automatic downloads do not restart them.
                    previous.state == "failed"
                };
                if !renewable {
                    break;
                }
                key = format!("download:{}:after:{}", asset.id, previous.id);
            }
        }
        let id = format!("job_{}", uuid::Uuid::new_v4());
        let hash = digest(asset.id.as_bytes());
        let (row, created) = self.store.create_media_job(
            account,
            &id,
            &key,
            &hash,
            "download",
            &json!({"assetId":asset.id,"completedBytes":0}),
            b"",
        )?;
        if created && asset.state == "available" {
            let mut row = row;
            row.state = "available".into();
            row.phase = "completed".into();
            row.data["completedBytes"] = asset.byte_length.into();
            let saved = self.store.save_media_job(account, &row)?;
            return Ok((public_job(account, &saved), created));
        }
        if created {
            let mut metadata = asset;
            metadata.state = "pending".into();
            metadata.reason = None;
            metadata.retryable = false;
            metadata.job_id = Some(row.id.clone());
            self.store.save_media_asset(
                account,
                &metadata.id,
                &serde_json::to_value(&metadata)?,
                None,
            )?;
        }
        if row.state == "queued" {
            self.spawn_media_worker(account, &row.id);
        }
        Ok((public_job(account, &row), created))
    }
    pub fn send_media(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        mut request: MediaSendRequest,
    ) -> Result<MediaJob> {
        ensure!(
            request.kind == MediaKind::Video || request.video_quality.is_none(),
            "invalid_video_quality"
        );
        if request.kind == MediaKind::Video {
            request.video_quality = Some(request.video_quality.unwrap_or_default());
        }
        self.account_state(account)?;
        if self.store.send_by_key(account, key).is_ok() {
            bail!("idempotency_conflict");
        }
        ensure!(
            !key.is_empty() && key.len() <= 200 && !key.chars().any(char::is_control),
            "invalid_media_idempotency_key"
        );
        ensure!(
            request.play_seconds.is_none_or(|n| n > 0 && n <= 3600),
            "invalid_video_duration"
        );
        ensure!(
            request.kind == MediaKind::Image || request.standard_source_id.is_none(),
            "unsupported_standard_variant"
        );
        ensure!(
            matches!(request.kind, MediaKind::Image | MediaKind::Video)
                || request.thumbnail_source_id.is_none(),
            "unsupported_thumbnail_variant"
        );
        validate_destination(&request.thread_id)?;
        ensure!(
            request.kind != MediaKind::Sticker,
            "sticker_send_unsupported"
        );
        // Only the metadata row is read here; the bytes are checked when the
        // job runs, before any network request.
        let source = self
            .store
            .media_source_metadata(account, &request.source_id)?;
        let extra_source = |id: &Option<String>| -> Result<Option<OwnedMediaSource>> {
            id.as_ref()
                .map(|id| self.store.media_source_metadata(account, id))
                .transpose()
        };
        let standard = extra_source(&request.standard_source_id)?;
        let thumbnail = extra_source(&request.thumbnail_source_id)?;
        validate_send_source_sizes(
            &request,
            source.byte_length,
            standard.as_ref().map(|source| source.byte_length),
            thumbnail.as_ref().map(|source| source.byte_length),
        )?;
        let hash = media_request_hash(
            &request,
            &source.sha256,
            standard.as_ref().map(|source| source.sha256.as_str()),
            thumbnail.as_ref().map(|source| source.sha256.as_str()),
            (request.kind == MediaKind::File).then_some(source.name.as_str()),
        )?;
        let id = format!("job_{}", uuid::Uuid::new_v4());
        let mut plan = SendPlan {
            request: request.clone(),
            client_id: format!("aw_{}", uuid::Uuid::new_v4().simple()),
            created_at: wechat_protocol::wire::unix_time()?,
            material: None,
            reservation: None,
            file_upload_progress_id: None,
            uploaded_file: None,
            uploaded_image: None,
            image_variant_sizing: ImageVariantSizing::default(),
            uploaded_video: None,
            prepared_video_thumbnail_source_id: None,
            prepared_video_source_id: None,
            original_video_material: None,
            voice: vec![],
            reuse_completed_upload: None,
        };
        initialize_file_upload_ids(&mut plan, source.byte_length as usize)?;
        let payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(&plan)?,
        )?;
        let (row, new) = self.store.create_media_job(
            account,
            &id,
            &format!("send:{key}"),
            &hash,
            "send",
            &json!({"threadId":request.thread_id,"sourceId":request.source_id,"completedBytes":0}),
            &payload,
        )?;
        if new {
            self.spawn_media_worker(account, &row.id);
        }
        Ok(public_job(account, &row))
    }
    fn cache_asset(
        &self,
        account: &str,
        id: &str,
        bytes: &[u8],
        mime: &str,
        actual: Option<MediaVariant>,
        frames: Option<u32>,
    ) -> Result<MediaAsset> {
        self.cache_asset_payload(account, id, Payload::Bytes(bytes), mime, actual, frames)
    }
    /// Keep this store's own encrypted copy of a verified attachment. A file
    /// payload is sealed in steps, never read into memory.
    fn cache_asset_payload(
        &self,
        account: &str,
        id: &str,
        payload: Payload<'_>,
        mime: &str,
        actual: Option<MediaVariant>,
        frames: Option<u32>,
    ) -> Result<MediaAsset> {
        let mut asset = self.media_asset(account, id)?;
        asset.preview = if mime == "image/x-wxgf" {
            ensure!(
                matches!(asset.kind, MediaKind::Image | MediaKind::Sticker),
                "unsupported_media"
            );
            let bytes = payload.bytes().context("unsupported_media")?;
            Some(self.cache_wxgf_preview(account, id, bytes)?)
        } else {
            None
        };
        asset.state = "available".into();
        asset.content_type = Some(mime.into());
        asset.byte_length = Some(payload.len());
        asset.sha256 = Some(payload.sha256());
        asset.actual_variant = actual;
        asset.retryable = false;
        asset.reason = None;
        asset.content_url = Some(format!("/v1/accounts/{account}/media/{id}/content"));
        asset.animation_frames = if mime == "image/x-wxgf" { None } else { frames };
        if mime == "image/x-wxgf" {
            asset.filename = Some(format!("{id}.wxgf"));
        } else if asset.kind == MediaKind::Video
            && asset.variant == MediaVariant::Original
            && asset.filename.as_deref() == Some("original.mp4")
        {
            let extension = match mime {
                "video/quicktime" => Some("mov"),
                "video/3gpp" => Some("3gp"),
                "video/3gpp2" => Some("3g2"),
                "video/mj2" => Some("mj2"),
                _ => None,
            };
            if let Some(extension) = extension {
                asset.filename = Some(format!("original.{extension}"));
            }
        }
        let sealed = payload
            .bytes()
            .map(|bytes| {
                self.vault
                    .seal_media(account, &format!("asset:{id}"), bytes)
            })
            .transpose()?;
        self.authorize_media_record(account, &self.store.media_asset(account, id)?)?;
        let mut metadata = serde_json::to_value(&asset)?;
        if let Some(expiry) = self
            .store
            .media_asset(account, id)?
            .metadata
            .get("preparationExpiresAt")
        {
            metadata["preparationExpiresAt"] = expiry.clone();
        }
        match (sealed, payload) {
            (Some(sealed), _) => {
                self.store
                    .save_media_asset(account, id, &metadata, Some(&sealed))?;
            }
            (None, Payload::File(file)) => self.save_asset_file(account, id, &metadata, file)?,
            (None, Payload::Bytes(_)) => unreachable!("bytes are sealed above"),
        }
        Ok(asset)
    }
    fn cache_wxgf_preview(
        &self,
        account: &str,
        asset_id: &str,
        bytes: &[u8],
    ) -> Result<MediaImagePreview> {
        let source_sha256 = digest(bytes);
        // Decoding also proves the image can be shown. The preview itself is
        // decoded again on request and is not stored.
        let decoded = Self::wxgf_preview(bytes)?;
        let extension = if decoded.inspection.content_type == "image/png" {
            "png"
        } else {
            "jpg"
        };
        Ok(MediaImagePreview {
            source_sha256,
            byte_length: decoded.bytes.len() as u64,
            sha256: digest(&decoded.bytes),
            filename: format!("{asset_id}.still.{extension}"),
            content_type: decoded.inspection.content_type,
            content_url: format!(
                "/v1/accounts/{account}/media/{asset_id}/content?representation=preview"
            ),
        })
    }
    async fn run_media_worker(self: Arc<Self>, account: &str, id: &str) -> Result<()> {
        let kind = self.store.media_job(account, id)?.kind;
        let incoming = kind == "download";
        let _preparation_permit = if matches!(kind.as_str(), "sticker_prepare" | "sticker_acquire")
        {
            Some(
                self.sticker_preparation_limit
                    .clone()
                    .acquire_owned()
                    .await?,
            )
        } else {
            None
        };
        let download_permit = if incoming {
            Some(self.download_permit(account).await?)
        } else {
            None
        };
        let media_guard = if incoming {
            None
        } else {
            Some(self.lock_media_job(account).await?)
        };
        let guard = self.lock_account(account).await?;
        if kind != "sticker_prepare" && self.media_network_suspended(account)? {
            return Ok(());
        }
        let core = self.clone();
        let account = account.to_string();
        let id = id.to_string();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let _media_guard = media_guard;
            let _download_permit = download_permit;
            let mut permit = MediaAccountPermit {
                guard: Some(guard),
                runtime,
            };
            if !core.store.claim_media_job(&account, &id)? {
                return Ok(());
            }
            let row = core.store.media_job(&account, &id)?;
            let outcome = if row.kind == "sticker_prepare" {
                core.perform_sticker_preparation(&account, &id, &mut permit)
            } else if row.kind == "sticker_send" {
                core.perform_sticker_send(&account, &id, &mut permit)
            } else if row.kind == "sticker_acquire" {
                core.perform_sticker_pack_download(&account, &id, &mut permit)
            } else if row.kind == "sticker_pack" {
                core.perform_sticker_pack_job(&account, &id, &mut permit)
            } else if row.kind == "sticker_saved" {
                core.perform_saved_sticker_job(&account, &id, &mut permit)
            } else if row.kind == "download" {
                core.perform_download_guarded(&account, &id, Some(&mut permit))
            } else {
                core.perform_media_send_guarded(&account, &id, Some(&mut permit))
            };
            if let Err(error) = outcome {
                core.record_media_failure_diagnostics(&account, &id, &error)?;
                core.fail_media_job(&account, &id, &classify_error(&error))?;
            }
            let _ = core.schedule_sticker_reconciliation(&account);
            Ok(())
        })
        .await
        .context("media_worker_stopped")?
    }
    fn record_media_failure_diagnostics(
        &self,
        account: &str,
        id: &str,
        error: &anyhow::Error,
    ) -> Result<()> {
        let service = service_diagnostic(error).or_else(|| sticker_service_diagnostic(error));
        let cdn = cdn_download_failure(error);
        let channels = channels_download_failure(error);
        let voice = voice::voice_download_failure(error);
        let upload = cdn_upload_failure(error);
        let profile = profile_failure_diagnostic(error);
        let codes = classified_chain_codes(error);
        if service.is_none()
            && cdn.is_none()
            && channels.is_none()
            && voice.is_none()
            && upload.is_none()
            && profile.is_none()
            && codes.is_empty()
        {
            return Ok(());
        }
        let mut row = self.store.media_job(account, id)?;
        if let Some((stage, code)) = service {
            row.data["result"]["serviceStage"] = stage.into();
            row.data["result"]["serviceCode"] = code.into();
        }
        if let Some(detail) = cdn {
            row.data["result"]["cdnDownloadFailure"] = detail;
        }
        if let Some(detail) = channels {
            row.data["result"]["channelsDownloadFailure"] = detail;
        }
        if let Some(detail) = voice {
            row.data["result"]["voiceDownloadFailure"] = detail;
        }
        if let Some(detail) = upload {
            row.data["result"]["cdnUploadFailure"] = detail;
        }
        if let Some(detail) = profile {
            row.data["result"]["profileFailure"] = detail;
        }
        if !codes.is_empty() {
            row.data["result"]["failureCodes"] = json!(codes);
        }
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
    fn progress_media(&self, account: &str, id: &str, done: u64, total: Option<u64>) -> Result<()> {
        let mut row = self.active_media_job(account, id)?;
        let completed = serde_json::Value::from(done);
        let total_value = serde_json::Value::from(total);
        if row.data.get("completedBytes") == Some(&completed)
            && row.data.get("totalBytes") == Some(&total_value)
        {
            return Ok(());
        }
        row.data["completedBytes"] = completed;
        row.data["totalBytes"] = total_value;
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
    fn active_media_job(&self, account: &str, id: &str) -> Result<MediaJobRecord> {
        let row = self.store.media_job(account, id)?;
        ensure!(!row.cancel_requested, "media_cancelled");
        ensure!(
            self.store.runtime(account, "logged-out")?.is_none(),
            "auth_required"
        );
        ensure!(
            !self.media_network_suspended(account)?,
            "media_disconnected"
        );
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            "media_worker_stopping"
        );
        Ok(row)
    }
    fn media_authorization_fence(&self, account: &str) -> Result<MediaAuthorizationFence> {
        let logout_epoch = self.store.runtime(account, "logout-epoch")?;
        let encrypted = self
            .store
            .runtime(account, "account-state")?
            .context("auth_required")?;
        ensure!(
            self.store.saved_login_authorization_current(
                account,
                &encrypted,
                logout_epoch.as_deref()
            )?,
            "media_authorization_changed"
        );
        Ok(MediaAuthorizationFence {
            authorization: crate::runtime::authorization(&self.account_state(account)?)?,
            logout_epoch,
        })
    }
    fn resume_media_state(
        &self,
        account: &str,
        id: &str,
        fence: &MediaAuthorizationFence,
    ) -> Result<wechat_protocol::AccountState> {
        let current = self
            .media_authorization_fence(account)
            .map_err(|_| anyhow::anyhow!("media_authorization_changed"))?;
        ensure!(
            current.authorization == fence.authorization
                && current.logout_epoch == fence.logout_epoch,
            "media_authorization_changed"
        );
        self.active_media_job(account, id)?;
        // Push can replace the cookie while CDN I/O is in progress. Never save
        // the pre-transfer AccountState over that newly accepted state.
        self.account_state(account)
    }
    fn complete_file_cdn_upload(
        &self,
        account: &str,
        id: &str,
        plan: &mut SendPlan,
        uploaded: UploadedMedia,
        fence: Option<&MediaAuthorizationFence>,
    ) -> Result<Option<wechat_protocol::AccountState>> {
        // Completion metadata survives a late cancellation or authorization fence.
        plan.uploaded_file = Some(uploaded);
        self.save_send_plan(account, id, plan)?;
        fence
            .map(|fence| self.resume_media_state(account, id, fence))
            .transpose()
    }
    fn fail_media_job(&self, account: &str, id: &str, code: &str) -> Result<()> {
        let mut row = self.store.media_job(account, id)?;
        if matches!(
            row.state.as_str(),
            "available" | "accepted" | "needs_review"
        ) {
            return Ok(());
        }
        let uncertain =
            matches!(
                row.kind.as_str(),
                "send" | "sticker_saved" | "sticker_pack" | "sticker_send" | "sticker_acquire"
            ) && (matches!(row.phase.as_str(), "reserving" | "uploading" | "submitting")
                || matches!(
                    code,
                    "file_reservation_needs_review"
                        | "media_authorization_changed"
                        | "sticker_submission_needs_review"
                ));
        row.state = if uncertain {
            "needs_review"
        } else if matches!(code, "media_cancelled" | "voice_cancelled") {
            "cancelled"
        } else if code == "media_expired" {
            "expired"
        } else if code.starts_with("unsupported") || code.ends_with("_unsupported") {
            "unsupported"
        } else {
            "failed"
        }
        .into();
        row.retryable = !uncertain
            && row.phase != "rejected"
            && row.attempts < 3
            && matches!(
                code,
                "transport_unavailable"
                    | "media_worker_stopping"
                    | "worker_interrupted"
                    | "media_cancelled"
                    | "media_disconnected"
                    | "auth_required"
                    | "channels_download_failed"
                    | "channels_integrity_failed"
            );
        row.error_code = Some(code.into());
        if matches!(
            row.kind.as_str(),
            "sticker_saved" | "sticker_pack" | "sticker_send"
        ) && row.data["serverAcceptance"] == "accepted"
        {
            row.data["result"]["serverAcceptance"] = "accepted".into();
            row.data["result"]["profileWriteback"] = "blocked".into();
        }
        self.store.save_media_job(account, &row)?;
        if row.kind == "send" {
            let _ = self.project_media_send_receipts(account, id);
        }
        Ok(())
    }
    fn phase_media(&self, account: &str, id: &str, phase: &str) -> Result<MediaJobRecord> {
        let mut row = self.store.media_job(account, id)?;
        ensure!(!row.cancel_requested, "media_cancelled");
        ensure!(
            self.store.runtime(account, "logged-out")?.is_none(),
            "auth_required"
        );
        ensure!(
            !self.media_network_suspended(account)?,
            "media_disconnected"
        );
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            "media_worker_stopping"
        );
        row.phase = phase.into();
        self.store.save_media_job(account, &row)
    }
    #[cfg(test)]
    pub(crate) fn perform_download(&self, account: &str, id: &str) -> Result<()> {
        self.perform_download_guarded(account, id, None)
    }
    #[expect(clippy::too_many_lines)]
    fn perform_download_guarded(
        &self,
        account: &str,
        id: &str,
        mut permit: Option<&mut MediaAccountPermit>,
    ) -> Result<()> {
        let row = self.store.media_job(account, id)?;
        let asset_id = row.data["assetId"]
            .as_str()
            .context("media_asset_not_found")?;
        let stored = self.store.media_asset(account, asset_id)?;
        self.authorize_media_record(account, &stored)?;
        self.phase_media(account, id, "downloading")?;
        let asset: MediaAsset = serde_json::from_value(stored.metadata.clone())?;
        if asset.state == "available" {
            return self.complete_download(account, id, &asset);
        }
        let plan = self.asset_plan(account, &stored)?.plan;
        let link_thumbnail = matches!(&plan, DownloadPlan::LinkThumbnail { .. });
        let progress = |n, t: Option<u64>| {
            if link_thumbnail {
                let bound = wechat_protocol::media::MAX_LINK_THUMBNAIL_BYTES as u64 + 16;
                ensure!(
                    n <= bound && t.is_none_or(|t| t <= bound),
                    "link_thumbnail_size_limit"
                );
            }
            self.progress_media(account, id, n, t)
        };
        let mut official_writeback = None;
        let (payload, mime, actual, frames) = match plan {
            DownloadPlan::Cdn { mut descriptor }
            | DownloadPlan::LinkThumbnail {
                source: crate::links::LinkThumbnail::Cdn(mut descriptor),
            } => {
                // Persisted plans from older releases also marked normal videos
                // and CDN original images strict. Normal videos still verify a
                // selected representation against the CDN response digest; CDN
                // image originals still keep expected_md5 for non-transcoded
                // images and only allow size/digest divergence for verified
                // transcoded JPEGs (rsppicformat=1, substituteftype=1).
                if (asset.kind == MediaKind::Video && asset.variant == MediaVariant::Normal)
                    || (asset.kind == MediaKind::Image && asset.variant == MediaVariant::Original)
                {
                    descriptor.strict_size = false;
                }
                let mut state = self.account_state(account)?;
                let route = if descriptor.quality == MediaQuality::LargeFile {
                    Some(LargeCdnRoute::Download)
                } else if descriptor.quality == MediaQuality::Video
                    && descriptor
                        .expected_bytes
                        .is_some_and(|size| size > 25 * 1024 * 1024)
                {
                    Some(LargeCdnRoute::VideoDownload)
                } else {
                    None
                };
                let cdn = self
                    .account_upstream(account)?
                    .media_transport_route(&mut state, route)?;
                self.save_state(account, &state)?;
                let unlocked = permit.is_some();
                let fence = unlocked
                    .then(|| self.media_authorization_fence(account))
                    .transpose()?;
                // A file or movie can be 512 MiB: it is decrypted into a private
                // file as it arrives, and kept there until every check passed.
                let streamed = matches!(asset.kind, MediaKind::File | MediaKind::Video)
                    && asset.variant != MediaVariant::Thumbnail
                    && !link_thumbnail;
                let (payload, media, mime, frames) = cdn_transfer(
                    if unlocked {
                        permit.as_deref_mut()
                    } else {
                        None
                    },
                    self,
                    account,
                    || {
                        if streamed {
                            let mut receipt = None;
                            let file = PlainFile::write_with("wechat-media-download-", |output| {
                                receipt = Some(cdn.download_to(&descriptor, &progress, output)?);
                                Ok(())
                            })?;
                            let receipt = receipt.context("media_integrity_failed")?;
                            ensure!(
                                file.byte_length == receipt.byte_length
                                    && file.sha256 == receipt.sha256,
                                "media_integrity_failed"
                            );
                            let (mime, frames) = validate_asset_file(asset.kind, &file)?;
                            return Ok((OwnedPayload::File(file), receipt, mime, frames));
                        }
                        let (bytes, receipt) = cdn.download(&descriptor, &progress)?.into_parts();
                        let (mime, frames) =
                            validate_asset_bytes(asset.kind, asset.variant, &bytes)?;
                        if mime == "image/x-wxgf" {
                            self.cache_wxgf_preview(account, asset_id, &bytes)?;
                        }
                        Ok((OwnedPayload::Bytes(bytes), receipt, mime, frames))
                    },
                )?;
                if let Some(fence) = fence {
                    self.resume_media_state(account, id, &fence)?;
                }
                if link_thumbnail {
                    ensure!(
                        media.byte_length
                            <= wechat_protocol::media::MAX_LINK_THUMBNAIL_BYTES as u64,
                        "link_thumbnail_size_limit"
                    );
                }
                let transcoded_image_original = asset.kind == MediaKind::Image
                    && asset.variant == MediaVariant::Original
                    && mime == "image/jpeg"
                    && media.picture_format == Some(1)
                    && media.substituted_filetype == Some(1);
                ensure!(
                    asset.variant != MediaVariant::Original
                        || transcoded_image_original
                        || (media.advertised_size_matches != Some(false)
                            && descriptor
                                .expected_md5
                                .as_ref()
                                .is_none_or(|v| v.eq_ignore_ascii_case(&media.md5))),
                    "unsupported_media_variant"
                );
                let actual =
                    received_video_variant(asset.kind, asset.variant, descriptor.quality, &media);
                ensure!(actual == Some(asset.variant), "unsupported_media_variant");
                official_writeback = if asset.official_writeback == "unsupported" {
                    None
                } else {
                    match (asset.kind, payload.as_payload()) {
                        (MediaKind::Image, Payload::Bytes(bytes)) => {
                            Some(self.project_received_image(account, id, &asset, bytes))
                        }
                        (MediaKind::File | MediaKind::Video, payload) => Some(
                            self.project_received_hardlink_payload(account, id, &asset, payload),
                        ),
                        _ => None,
                    }
                };
                (payload, mime, actual, frames)
            }
            DownloadPlan::TpHttp { descriptor } => {
                let unlocked = permit.is_some();
                let fence = unlocked
                    .then(|| self.media_authorization_fence(account))
                    .transpose()?;
                let streamed = matches!(asset.kind, MediaKind::File | MediaKind::Video)
                    && asset.variant != MediaVariant::Thumbnail;
                let (payload, media, mime, frames) = cdn_transfer(
                    if unlocked {
                        permit.as_deref_mut()
                    } else {
                        None
                    },
                    self,
                    account,
                    || {
                        if streamed {
                            let mut receipt = None;
                            let file = PlainFile::write_with("wechat-media-download-", |output| {
                                receipt = Some(self.upstream.download_tp_media_to(
                                    &descriptor,
                                    &progress,
                                    output,
                                )?);
                                Ok(())
                            })?;
                            let receipt = receipt.context("media_integrity_failed")?;
                            ensure!(
                                file.byte_length == receipt.byte_length
                                    && file.sha256 == receipt.sha256,
                                "media_integrity_failed"
                            );
                            let (mime, frames) = validate_asset_file(asset.kind, &file)?;
                            return Ok((OwnedPayload::File(file), receipt, mime, frames));
                        }
                        let (bytes, receipt) = self
                            .upstream
                            .download_tp_media(&descriptor, &progress)?
                            .into_parts();
                        let (mime, frames) =
                            validate_asset_bytes(asset.kind, asset.variant, &bytes)?;
                        if mime == "image/x-wxgf" {
                            self.cache_wxgf_preview(account, asset_id, &bytes)?;
                        }
                        Ok((OwnedPayload::Bytes(bytes), receipt, mime, frames))
                    },
                )?;
                if let Some(fence) = fence {
                    self.resume_media_state(account, id, &fence)?;
                }
                ensure!(
                    asset.variant != MediaVariant::Original
                        || (media.advertised_size_matches != Some(false)
                            && descriptor
                                .expected_md5
                                .as_ref()
                                .is_none_or(|v| v.eq_ignore_ascii_case(&media.md5))),
                    "unsupported_media_variant"
                );
                official_writeback = if asset.official_writeback == "unsupported" {
                    None
                } else {
                    match (asset.kind, payload.as_payload()) {
                        (MediaKind::Image, Payload::Bytes(bytes)) => {
                            Some(self.project_received_image(account, id, &asset, bytes))
                        }
                        (MediaKind::File | MediaKind::Video, payload) => Some(
                            self.project_received_hardlink_payload(account, id, &asset, payload),
                        ),
                        _ => None,
                    }
                };
                (payload, mime, Some(asset.variant), frames)
            }
            DownloadPlan::LinkThumbnail {
                source: crate::links::LinkThumbnail::Http(url),
            } => {
                crate::upstream::require_native(self.upstream.kind())?;
                let fence = permit
                    .as_ref()
                    .map(|_| self.media_authorization_fence(account))
                    .transpose()?;
                let http = crate::upstream::public_media_http(&*self.upstream)?;
                let bytes = cdn_transfer(permit.as_deref_mut(), self, account, || {
                    crate::async_bridge::block_on(
                        wechat_protocol::media::fetch_link_thumbnail_async(&url, &*http, progress),
                    )
                })?;
                if let Some(fence) = fence {
                    self.resume_media_state(account, id, &fence)?;
                }
                let (mime, frames) =
                    validate_asset_bytes(MediaKind::Image, MediaVariant::Thumbnail, &bytes)?;
                (
                    OwnedPayload::Bytes(bytes),
                    mime,
                    Some(MediaVariant::Thumbnail),
                    frames,
                )
            }
            DownloadPlan::Channels { object_id, nonce } => {
                let post = wechat_protocol::ChannelsPost { object_id, nonce };
                let mut state = self.account_state(account)?;
                let upstream = self.account_upstream(account)?;
                let fence = permit
                    .as_ref()
                    .map(|_| self.media_authorization_fence(account))
                    .transpose()?;
                let before = serde_json::to_vec(&state)?;
                let fetched = cdn_transfer(permit.as_deref_mut(), self, account, || {
                    let mut checkpoint = || match &fence {
                        Some(fence) => self.resume_media_state(account, id, fence).map(|_| ()),
                        None => self.authorize_media_record(
                            account,
                            &self.store.media_asset(account, asset_id)?,
                        ),
                    };
                    upstream.fetch_channels_video(
                        &mut state,
                        &post,
                        wechat_protocol::media::MAX_CHANNELS_VIDEO_BYTES,
                        &mut checkpoint,
                        &progress,
                    )
                });
                if let Some(fence) = &fence {
                    let current = self.resume_media_state(account, id, fence)?;
                    // A push may refresh cookies while the transfer is in flight.
                    if serde_json::to_vec(&current)? != before {
                        state = current;
                    }
                }
                self.save_state(account, &state)?;
                let video = fetched?;
                let (mime, frames) =
                    validate_asset_bytes(MediaKind::Video, MediaVariant::Normal, &video.bytes)
                        .map_err(|_| {
                            anyhow::Error::new(wechat_protocol::media::ChannelsDownloadFailure {
                                check: "container",
                                facts: video.facts.clone(),
                            })
                        })?;
                (
                    OwnedPayload::Bytes(video.bytes),
                    mime,
                    Some(MediaVariant::Normal),
                    frames,
                )
            }
            DownloadPlan::Sticker { descriptor } => {
                let mut state = self.account_state(account)?;
                let fence = permit
                    .as_ref()
                    .map(|_| self.media_authorization_fence(account))
                    .transpose()?;
                let (bytes, inspection) =
                    cdn_transfer(permit.as_deref_mut(), self, account, || {
                        self.upstream
                            .download_sticker(&mut state, &descriptor, &progress)
                    })?;
                if let Some(fence) = fence {
                    self.resume_media_state(account, id, &fence)?;
                }
                (
                    OwnedPayload::Bytes(bytes),
                    inspection.content_type,
                    Some(MediaVariant::Original),
                    Some(inspection.frames),
                )
            }
            DownloadPlan::SavedSticker { id: sticker, url } => {
                let fence = self.media_authorization_fence(account)?;
                let http = crate::upstream::public_media_http(&*self.upstream)?;
                let (bytes, inspection) =
                    cdn_transfer(permit.as_deref_mut(), self, account, || {
                        crate::async_bridge::block_on(
                            wechat_protocol::media::fetch_sticker_original_async(
                                &url, &sticker, &*http, &progress,
                            ),
                        )
                    })?;
                self.resume_media_state(account, id, &fence)?;
                self.write_saved_cache(account, id, &sticker, &bytes)?;
                let refreshed = self
                    .custom_sticker(account, &sticker)?
                    .original
                    .context("sticker_source_unavailable")?;
                ensure!(refreshed.state == "available", "sticker_cache_unreadable");
                // The official cache is canonical. No second payload is installed.
                let _ = inspection;
                return self.complete_download(account, id, &refreshed);
            }
            DownloadPlan::Voice {
                server_id,
                length,
                inline,
                as_wav,
                voice_format,
                cdn,
            } => {
                // The profile's copy first: plans no longer keep audio the
                // profile holds. Both official clients accept inline/profile
                // voice bytes even when their byte length differs from XML.
                let mut from_profile = false;
                let mut bytes = inline
                    .filter(|v| voice::is_usable_inline_voice(v, length, voice_format))
                    .or_else(|| {
                        self.profile_voice_for(account, &asset)
                            .filter(|v| v.len() > 1 && v.len() <= 16 * 1024 * 1024)
                            .inspect(|_| from_profile = true)
                    })
                    .unwrap_or_default();
                let mut transport: &'static str = if bytes.is_empty() { "cgi" } else { "inline" };
                let mut cdn_fallback = false;
                let mut chunk_count = 0usize;
                let mut offset_mismatch = false;
                let mut early_eof = false;

                if bytes.is_empty() {
                    // Official Linux and Android clients try CDN (filetype=15) first
                    // when `voiceurl` and `aeskey` are present, falling back to CGI 128
                    // on non-fatal transfer failures.
                    if let Some(descriptor) = cdn {
                        let cdn_attempt = (|| -> Result<Vec<u8>> {
                            let mut state = self.account_state(account)?;
                            let client = self
                                .account_upstream(account)?
                                .media_transport_route(&mut state, None)?;
                            self.save_state(account, &state)?;
                            let unlocked = permit.is_some();
                            let fence = unlocked
                                .then(|| self.media_authorization_fence(account))
                                .transpose()?;
                            let reply = cdn_transfer(
                                if unlocked {
                                    permit.as_deref_mut()
                                } else {
                                    None
                                },
                                self,
                                account,
                                || client.download_voice_cdn(&descriptor, &progress),
                            );
                            if let Some(fence) = fence {
                                self.resume_media_state(account, id, &fence)?;
                            }
                            let downloaded = reply?;
                            ensure!(!downloaded.is_empty(), "empty_cdn_voice");
                            ensure!(
                                downloaded.len() <= wechat_protocol::media::MAX_VOICE_CDN_BYTES,
                                "unsupported_voice_size"
                            );
                            Ok(downloaded)
                        })();
                        match cdn_attempt {
                            Ok(downloaded) => {
                                bytes = downloaded;
                                transport = "cdn";
                            }
                            Err(error) => {
                                let fatal = is_media_auth_rejected(&error)
                                    || error.chain().any(|cause| {
                                        matches!(
                                            cause.to_string().as_str(),
                                            "media_cancelled"
                                                | "media_worker_stopping"
                                                | "media_disconnected"
                                                | "auth_required"
                                                | "media_authorization_changed"
                                        )
                                    });
                                if fatal {
                                    return Err(error);
                                }
                                cdn_fallback = true;
                            }
                        }
                    }
                }

                if bytes.is_empty() {
                    transport = "cgi";
                    let mut state = self.account_state(account)?;
                    let mut renewed = false;
                    let mut consecutive_empty = 0u8;
                    const MAX_VOICE_CHUNKS: usize = 512;
                    while bytes.len() < length as usize {
                        ensure!(
                            chunk_count < MAX_VOICE_CHUNKS,
                            voice::VoiceDownloadFailure {
                                stage: "cgi_chunk_limit",
                                transport,
                                cdn_fallback,
                                advertised_bytes: length,
                                received_bytes: bytes.len(),
                                chunk_count,
                                offset_mismatch,
                                voice_format,
                                detected_format: voice::detect_voice_format(&bytes, voice_format)
                                    .as_str(),
                                reason: "media_processing_failed".into(),
                            }
                        );
                        progress(bytes.len() as u64, Some(length as u64))?;
                        let fence = permit
                            .as_ref()
                            .map(|_| self.media_authorization_fence(account))
                            .transpose()?;
                        let before = serde_json::to_vec(&state)?;
                        let reply = cdn_transfer(permit.as_deref_mut(), self, account, || {
                            self.account_upstream(account)?.download_voice(
                                &mut state,
                                server_id,
                                length,
                                bytes.len() as u32,
                            )
                        });
                        if let Some(fence) = fence {
                            let current = self.resume_media_state(account, id, &fence)?;
                            // A push may refresh cookies while a chunk is in flight.
                            if serde_json::to_vec(&current)? != before {
                                state = current;
                            }
                        }
                        self.save_state(account, &state)?;
                        let chunk = match reply {
                            Ok(chunk) => chunk,
                            Err(error) if !renewed && is_media_auth_rejected(&error) => {
                                state = self
                                    .account_upstream(account)?
                                    .renew_session(&state, "agent-wechat media")?;
                                self.save_state(account, &state)?;
                                renewed = true;
                                continue;
                            }
                            Err(error) => {
                                let already_classified = service_diagnostic(&error).is_some()
                                    || error.chain().any(|cause| {
                                        matches!(
                                            cause.to_string().as_str(),
                                            "media_cancelled"
                                                | "media_worker_stopping"
                                                | "media_disconnected"
                                                | "auth_required"
                                                | "media_authorization_changed"
                                        )
                                    });
                                if already_classified {
                                    return Err(error);
                                }
                                let reason = classify_error(&error);
                                return Err(error.context(voice::VoiceDownloadFailure {
                                    stage: "cgi_chunk",
                                    transport,
                                    cdn_fallback,
                                    advertised_bytes: length,
                                    received_bytes: bytes.len(),
                                    chunk_count,
                                    offset_mismatch,
                                    voice_format,
                                    detected_format: voice::detect_voice_format(
                                        &bytes,
                                        voice_format,
                                    )
                                    .as_str(),
                                    reason,
                                }));
                            }
                        };
                        chunk_count += 1;
                        if !chunk.offset_matches {
                            offset_mismatch = true;
                        }
                        if chunk.bytes.is_empty() {
                            consecutive_empty = consecutive_empty.saturating_add(1);
                            if consecutive_empty >= 3 {
                                if !bytes.is_empty() {
                                    // Match Android VoiceDownloadTask: treat repeated empty
                                    // trailing chunks (e.g. shorter transcoded stream) as EOF.
                                    early_eof = true;
                                    break;
                                }
                                return Err(anyhow::Error::new(voice::VoiceDownloadFailure {
                                    stage: "cgi_empty",
                                    transport,
                                    cdn_fallback,
                                    advertised_bytes: length,
                                    received_bytes: 0,
                                    chunk_count,
                                    offset_mismatch,
                                    voice_format,
                                    detected_format: "unknown",
                                    reason: "media_processing_failed".into(),
                                }));
                            }
                            continue;
                        }
                        consecutive_empty = 0;
                        bytes.extend(chunk.bytes);
                        ensure!(bytes.len() <= 16 * 1024 * 1024, "unsupported_voice_size");
                        progress(
                            bytes.len() as u64,
                            Some((length as u64).max(bytes.len() as u64)),
                        )?;
                    }
                    self.save_state(account, &state)?;
                }

                let bytes = if from_profile {
                    bytes
                } else {
                    voice::normalize_encoded_voice(bytes, voice_format)
                };
                let detected = voice::detect_voice_format(&bytes, voice_format);
                // Validate known container framing and reject early-EOF unknown payloads
                // before decoding or persisting into write-once `VoiceInfo` on both the
                // Normal (WAV) and Encoded paths.
                voice::validate_encoded_voice(&bytes, voice_format, early_eof, from_profile)
                    .map_err(|error| {
                        let reason = classify_error(&error);
                        error.context(voice::VoiceDownloadFailure {
                            stage: "validate",
                            transport,
                            cdn_fallback,
                            advertised_bytes: length,
                            received_bytes: bytes.len(),
                            chunk_count,
                            offset_mismatch,
                            voice_format,
                            detected_format: detected.as_str(),
                            reason,
                        })
                    })?;
                if as_wav {
                    let wav = voice::decode_voice_to_wav(&bytes, voice_format, || {
                        self.active_media_job(account, id)?;
                        Ok(())
                    })
                    .map_err(|error| {
                        let classified = classify_error(&error);
                        let reason = match classified.as_str() {
                            "voice_duration_limit"
                            | "media_encoder_unavailable"
                            | "media_cancelled"
                            | "media_disconnected"
                            | "auth_required"
                            | "media_worker_stopping" => classified,
                            "unsupported_media" => "unsupported_voice_codec".into(),
                            _ => "voice_decode_failed".into(),
                        };
                        error.context(voice::VoiceDownloadFailure {
                            stage: "decode",
                            transport,
                            cdn_fallback,
                            advertised_bytes: length,
                            received_bytes: bytes.len(),
                            chunk_count,
                            offset_mismatch,
                            voice_format,
                            detected_format: detected.as_str(),
                            reason,
                        })
                    })?;
                    official_writeback =
                        Some(self.project_received_voice(account, id, &asset, &bytes));
                    (
                        OwnedPayload::Bytes(wav),
                        "audio/wav".into(),
                        Some(MediaVariant::Normal),
                        None,
                    )
                } else {
                    // Match official clients: store raw encoded voice bytes without
                    // requiring SILK decoding on `--quality encoded`.
                    official_writeback =
                        Some(self.project_received_voice(account, id, &asset, &bytes));
                    (
                        OwnedPayload::Bytes(bytes),
                        detected.content_type().into(),
                        Some(MediaVariant::Encoded),
                        None,
                    )
                }
            }
            DownloadPlan::CachedOnly => bail!("unsupported_media_transport"),
        };
        let payload = payload.as_payload();
        self.progress_media(account, id, payload.len(), Some(payload.len()))?;
        let mut asset =
            self.cache_asset_payload(account, asset_id, payload, &mime, actual, frames)?;
        if let Some(status) = official_writeback {
            asset.official_writeback = status.into();
            self.store
                .save_media_asset(account, asset_id, &serde_json::to_value(&asset)?, None)?;
            // The copy stays whenever the profile cannot return these bytes.
            let _ = self.release_to_profile_payload(account, &asset, payload);
        }
        self.complete_download(account, id, &asset)
    }
    /// Repair only bytes and receipts already owned by this account. This method
    /// has no transport path and is safe to call after explicit logout. The
    /// caller holds the account mutation guard for this bounded batch.
    pub fn repair_media_writeback(&self, account: &str, limit: usize) -> Result<serde_json::Value> {
        ensure!((1..=100).contains(&limit), "invalid_limit");
        let mut candidates = self.store.media_writeback_candidates(account, limit + 1)?;
        let has_more = candidates.len() > limit;
        candidates.truncate(limit);
        let mut repaired = 0;
        let mut blocked = 0;
        for (family, id) in &candidates {
            let result = if family == "asset" {
                self.media_asset(account, id)
                    .and_then(|asset| self.repair_cached_asset(account, asset))
                    .map(|asset| asset.official_writeback == "complete")
            } else if self.store.media_job(account, id)?.kind == "sticker_send" {
                self.repair_sticker_send(account, id)
            } else if self.store.media_job(account, id)?.kind == "sticker_acquire" {
                self.repair_sticker_pack_download(account, id)
            } else if self.store.media_job(account, id)?.kind == "sticker_pack" {
                self.repair_sticker_pack_job(account, id)
            } else if self.store.media_job(account, id)?.kind == "sticker_saved" {
                self.repair_saved_sticker_job(account, id)
            } else {
                self.project_media_send_receipts(account, id)
                    .and_then(|()| self.store.media_job(account, id))
                    .map(|job| job.data["result"]["officialMediaWriteback"] == "complete")
            };
            let complete = result.unwrap_or(false);
            self.store
                .record_media_writeback_scan(account, family, id, complete)?;
            if complete {
                repaired += 1;
            } else {
                blocked += 1;
            }
        }
        Ok(
            json!({"scanned":candidates.len(),"repaired":repaired,"blocked":blocked,"hasMore":has_more}),
        )
    }
    fn repair_cached_asset(&self, account: &str, mut asset: MediaAsset) -> Result<MediaAsset> {
        self.authorize_media_record(account, &self.store.media_asset(account, &asset.id)?)?;
        if asset.state != "available"
            || ["complete", "unsupported"].contains(&asset.official_writeback.as_str())
        {
            return Ok(asset);
        }
        if asset.actual_variant != Some(asset.variant) {
            return Ok(asset);
        }
        if matches!(asset.kind, MediaKind::File | MediaKind::Video) {
            // A file or movie can be 512 MiB: decrypt this store's copy into a
            // private file in steps and write the profile from it.
            let Some(file) = self.asset_file(account, &asset)? else {
                return Ok(asset);
            };
            let receipt = format!("media-cache-repair:{}", asset.id);
            let status = self.project_received_hardlink_payload(
                account,
                &receipt,
                &asset,
                Payload::File(&file),
            );
            asset.official_writeback = status.into();
            self.store.save_media_asset(
                account,
                &asset.id,
                &serde_json::to_value(&asset)?,
                None,
            )?;
            let _ = self.release_to_profile_payload(account, &asset, Payload::File(&file));
            return Ok(asset);
        }
        let record = self.store.media_asset_with_payload(account, &asset.id)?;
        let Some(sealed) = record.payload else {
            return Ok(asset);
        };
        let bytes =
            self.vault
                .open_media_record(account, &format!("asset:{}", asset.id), &sealed)?;
        ensure!(
            asset.byte_length == Some(bytes.len() as u64)
                && asset.sha256.as_deref() == Some(digest(&bytes).as_str()),
            "media_integrity_failed"
        );
        let receipt = format!("media-cache-repair:{}", asset.id);
        let status = match asset.kind {
            MediaKind::Image => self.project_received_image(account, &receipt, &asset, &bytes),
            MediaKind::File | MediaKind::Video => {
                self.project_received_hardlink(account, &receipt, &asset, &bytes)
            }
            MediaKind::Voice if asset.variant == MediaVariant::Encoded => {
                self.project_received_voice(account, &receipt, &asset, &bytes)
            }
            MediaKind::Voice if asset.variant == MediaVariant::Normal => {
                let encoded = (|| -> Result<Vec<u8>> {
                    let source = source_message_id(
                        asset
                            .message_id
                            .as_deref()
                            .context("media_message_missing")?,
                    )?;
                    let reader = self.profile_reader_owned(account)?;
                    let own = self.profile_username(account)?;
                    let message = reader.message(&source, own.as_deref())?;
                    let chat = message.peer.as_deref().context("media_message_missing")?;
                    let server = message
                        .server_message_id
                        .as_deref()
                        .context("media_message_missing")?;
                    let shards = reader
                        .schemas()
                        .iter()
                        .filter(|schema| schema.database.rsplit('/').next() == Some("media_0.db"))
                        .collect::<Vec<_>>();
                    ensure!(shards.len() == 1, "unsupported_media_profile");
                    let cached = reader
                        .cached_voice(&shards[0].database, chat, &source.local_id, Some(server))
                        .ok()
                        .map(|cached| cached.bytes);
                    let encoded = match cached {
                        Some(encoded) => encoded,
                        None => self
                            .native_inline(account, &message)?
                            .context("media_encoded_voice_missing")?,
                    };
                    let voice_format = message
                        .content
                        .text
                        .as_deref()
                        .and_then(|t| voice::parse_voice_xml(t, message.peer.as_deref()))
                        .and_then(|v| v.voice_format);
                    let wav = voice::decode_voice_to_wav(&encoded, voice_format, || Ok(()))?;
                    ensure!(wav.as_slice() == bytes.as_slice(), "media_integrity_failed");
                    Ok(encoded)
                })();
                match encoded {
                    Ok(encoded) => self.project_received_voice(account, &receipt, &asset, &encoded),
                    Err(_) => "blocked",
                }
            }
            _ => return Ok(asset),
        };
        asset.official_writeback = status.into();
        self.store
            .save_media_asset(account, &asset.id, &serde_json::to_value(&asset)?, None)?;
        let _ = self.release_to_profile(account, &asset, &bytes);
        Ok(asset)
    }
    fn project_received_hardlink(
        &self,
        account: &str,
        job: &str,
        asset: &MediaAsset,
        bytes: &[u8],
    ) -> &'static str {
        self.project_received_hardlink_payload(account, job, asset, Payload::Bytes(bytes))
    }
    /// Write a file or video into the official profile. A file payload is
    /// hashed and copied in steps.
    fn project_received_hardlink_payload(
        &self,
        account: &str,
        job: &str,
        asset: &MediaAsset,
        payload: Payload<'_>,
    ) -> &'static str {
        let attempt = || -> Result<()> {
            self.authorize_media_record(account, &self.store.media_asset(account, &asset.id)?)?;
            let source = source_message_id(
                asset
                    .message_id
                    .as_deref()
                    .context("media_message_missing")?,
            )?;
            let reader = self.profile_reader_owned(account)?;
            let own = self.profile_username(account)?;
            let message = reader.message(&source, own.as_deref())?;
            let chat = message.peer.context("media_message_missing")?;
            let options = self.write_options(account, job)?;
            let (location, keys) = self.profile_location_keys(account)?;
            match asset.kind {
                MediaKind::File => {
                    wechat_profile::cache_file_projection_payload(
                        &location,
                        &keys,
                        &source,
                        &chat,
                        payload.profile(),
                        &options,
                    )?;
                }
                MediaKind::Video => {
                    let quality = match asset.variant {
                        MediaVariant::Normal => wechat_profile::VideoQuality::Normal,
                        MediaVariant::Original => wechat_profile::VideoQuality::Original,
                        MediaVariant::Thumbnail => wechat_profile::VideoQuality::Thumbnail,
                        _ => bail!("unsupported_media_variant"),
                    };
                    wechat_profile::cache_video_projection_payload(
                        &location,
                        &keys,
                        &source,
                        &chat,
                        quality,
                        payload.profile(),
                        &options,
                    )?;
                }
                _ => bail!("unsupported_media_variant"),
            };
            Ok(())
        };
        if attempt().is_ok() {
            "complete"
        } else {
            "blocked"
        }
    }
    fn project_received_image(
        &self,
        account: &str,
        job: &str,
        asset: &MediaAsset,
        bytes: &[u8],
    ) -> &'static str {
        let attempt = || -> Result<()> {
            self.authorize_media_record(account, &self.store.media_asset(account, &asset.id)?)?;
            let source = source_message_id(
                asset
                    .message_id
                    .as_deref()
                    .context("media_message_missing")?,
            )?;
            let reader = self.profile_reader_owned(account)?;
            let own = self.profile_username(account)?;
            let message = reader.message(&source, own.as_deref())?;
            let chat = message.peer.context("media_message_missing")?;
            let quality = match asset.variant {
                MediaVariant::Original => wechat_profile::ImageQuality::Original,
                MediaVariant::Standard => wechat_profile::ImageQuality::Standard,
                MediaVariant::Thumbnail => wechat_profile::ImageQuality::Thumbnail,
                _ => bail!("unsupported_media_variant"),
            };
            let options = self.write_options(account, job)?;
            let (location, keys) = self.profile_location_keys(account)?;
            wechat_profile::cache_image_projection(
                &location, &keys, &source, &chat, quality, bytes, &options,
            )?;
            Ok(())
        };
        if attempt().is_ok() {
            "complete"
        } else {
            "blocked"
        }
    }
    fn project_received_voice(
        &self,
        account: &str,
        job: &str,
        asset: &MediaAsset,
        encoded: &[u8],
    ) -> &'static str {
        let attempt = || -> Result<()> {
            self.authorize_media_record(account, &self.store.media_asset(account, &asset.id)?)?;
            let source = source_message_id(
                asset
                    .message_id
                    .as_deref()
                    .context("media_message_missing")?,
            )?;
            let reader = self.profile_reader_owned(account)?;
            let own = self.profile_username(account)?;
            let message = reader.message(&source, own.as_deref())?;
            let chat = message.peer.context("media_message_missing")?;
            let options = self.write_options(account, job)?;
            let (location, keys) = self.profile_location_keys(account)?;
            wechat_profile::cache_voice_projection(
                &location, &keys, &source, &chat, encoded, &options,
            )?;
            Ok(())
        };
        if attempt().is_ok() {
            "complete"
        } else {
            "blocked"
        }
    }
    fn complete_download(&self, account: &str, id: &str, asset: &MediaAsset) -> Result<()> {
        self.authorize_media_record(account, &self.store.media_asset(account, &asset.id)?)?;
        let mut row = self.store.media_job(account, id)?;
        row.state = "available".into();
        row.phase = "completed".into();
        row.retryable = false;
        row.error_code = None;
        row.data["completedBytes"] = asset.byte_length.into();
        row.data["totalBytes"] = asset.byte_length.into();
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
}

// Only a whole numeric suffix on these fixed library messages may cross the
// protected boundary. General error strings can contain URLs or account data.
/// Sizes, media type and box types of a Channels video that failed a check. Holds no address,
/// token, key or video bytes.
fn channels_download_failure(error: &anyhow::Error) -> Option<serde_json::Value> {
    let failure = error.chain().find_map(|cause| {
        cause.downcast_ref::<wechat_protocol::media::ChannelsDownloadFailure>()
    })?;
    let facts = &failure.facts;
    Some(json!({
        "check": failure.check,
        "advertisedBytes": facts.advertised_bytes,
        "advertisedCdnBytes": facts.advertised_cdn_bytes,
        "contentLength": facts.content_length,
        "receivedBytes": facts.received_bytes,
        "contentType": facts.content_type,
        "encodedBox": facts.encoded_box,
        "decodedBox": facts.decoded_box,
    }))
}
fn cdn_download_failure(error: &anyhow::Error) -> Option<serde_json::Value> {
    use wechat_protocol::media::{LargeFileDownloadError, SourceEvidence};
    if let Some(mismatch) = video_representation_mismatch(error) {
        let evidence = |value: Option<SourceEvidence>| {
            value.map(|value| {
                json!({
                    "matchesAdvertised": value.matches_advertised,
                    "matchesDelivered": value.matches_delivered,
                })
            })
        };
        return Some(json!({
            "kind": "video_representation_mismatch",
            "advertisedBytes": mismatch.advertised_bytes,
            "deliveredBytes": mismatch.delivered_bytes,
            "advertisedDigestMatches": mismatch.advertised_digest_matches,
            "substituteftype": mismatch.substituted_filetype,
            "istrans": mismatch.istrans,
            "videoformat": mismatch.videoformat,
            "rawfilesize": evidence(mismatch.rawfilesize),
            "rawfilemd5": evidence(mismatch.rawfilemd5),
        }));
    }
    let failure = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<LargeFileDownloadError>())?;
    Some(match failure {
        LargeFileDownloadError::UnknownField => json!({"kind":"unknown_field"}),
        LargeFileDownloadError::FixedControlMismatch { control, actual } => {
            json!({"kind":"fixed_control_mismatch","field":control.field_name(),"actual":actual})
        }
    })
}
/// Where a large-file CDN upload stopped: request, block, attempts, server
/// retries and a fixed cause. No server text, addresses, keys or file data.
fn cdn_upload_failure(error: &anyhow::Error) -> Option<serde_json::Value> {
    let failure = wechat_protocol::media::LargeFileUploadFailure::find(error)?;
    Some(json!({
        "phase": failure.phase,
        "block": failure.block,
        "attempts": failure.attempts,
        "serverRetries": failure.server_retries,
        "cause": failure.cause.as_str(),
    }))
}
fn video_representation_mismatch(
    error: &anyhow::Error,
) -> Option<&wechat_protocol::media::VideoRepresentationMismatch> {
    error.chain().find_map(|cause| cause.downcast_ref())
}
fn service_diagnostic(error: &anyhow::Error) -> Option<(&'static str, i32)> {
    use wechat_protocol::Service;
    if let Some(failure) = wechat_protocol::ServiceRejected::find(error) {
        let stage = match failure.service {
            Service::CdnBootstrap => Some("bootstrap"),
            Service::CdnDownload => Some("download"),
            Service::CdnUpload => Some("upload"),
            Service::LargeFileUpload => Some("large_file_upload"),
            Service::AccountAuthentication | Service::AutomaticAuthentication => {
                Some("authentication")
            }
            Service::Voice => Some("voice"),
            Service::NativeEnvelope => Some("native_envelope"),
            Service::ChannelsAuthorization => Some("channels_authorization"),
            Service::ChannelsPage => Some("channels_page"),
            Service::Channels => Some("channels"),
            Service::ChannelsDetail => Some("channels_detail"),
            _ => None,
        };
        if let Some(stage) = stage {
            return Some((stage, failure.code));
        }
    }
    // HTTP statuses come from the HTTP layer, not from a service code.
    for cause in error.chain() {
        let message = cause.to_string();
        for prefix in ["CDN HTTP status ", "sticker_http_status_"] {
            if let Some(value) = message.strip_prefix(prefix) {
                if let Ok(code) = value.parse::<i32>() {
                    return Some(("http", code));
                }
            }
        }
    }
    None
}
pub(crate) fn is_media_auth_rejected(error: &anyhow::Error) -> bool {
    matches!(
        service_diagnostic(error),
        Some((
            "bootstrap"
                | "authentication"
                | "voice"
                | "native_envelope"
                | "channels_authorization"
                | "channels_page",
            -13
        ))
    )
}
/// Fixed stage and numeric `BaseResponse.Ret` from a sticker RPC rejection.
/// Never carries raw response bodies, URLs, keys, or account text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StickerServiceRejected {
    stage: &'static str,
    code: i32,
}
impl std::fmt::Display for StickerServiceRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "sticker {} returned {}", self.stage, self.code)
    }
}
impl std::error::Error for StickerServiceRejected {}

fn sticker_service_diagnostic(error: &anyhow::Error) -> Option<(&'static str, i32)> {
    let failure = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<StickerServiceRejected>())?;
    Some((failure.stage, failure.code))
}

fn profile_error_variant_code(error: &wechat_profile::ProfileError) -> &'static str {
    use wechat_profile::ProfileError;
    match error {
        ProfileError::InvalidProfile => "profile_invalid",
        ProfileError::SnapshotRequired => "profile_snapshot_required",
        ProfileError::ParallelSnapshotUnavailable => "profile_snapshot_unavailable",
        ProfileError::SourceChanged => "profile_source_changed",
        ProfileError::UnsupportedFile => "profile_file_unsupported",
        ProfileError::ResourceLimit => "profile_resource_limit",
        ProfileError::KeysMissing => "profile_keys_missing",
        ProfileError::InsecureKeysFile => "profile_keys_insecure",
        ProfileError::InvalidKeysFile => "profile_keys_invalid",
        ProfileError::AccountMismatch => "profile_account_mismatch",
        ProfileError::KeyUnavailable(_) => "profile_key_unavailable",
        ProfileError::KeyMismatch(_) => "profile_key_mismatch",
        ProfileError::DatabaseOpen(_) => "profile_database_open_failed",
        ProfileError::SqlcipherUnavailable => "profile_sqlcipher_unavailable",
        ProfileError::UnsupportedSchema(_) => "profile_schema_unsupported",
        ProfileError::WritesUnsupported => "profile_writes_unsupported",
        ProfileError::InvalidCursor => "profile_invalid_cursor",
        ProfileError::CursorExpired => "profile_cursor_expired",
        ProfileError::InvalidQuery => "profile_invalid_query",
        ProfileError::NotCached => "profile_not_cached",
        ProfileError::ImageQualityUnavailable => "profile_image_quality_unavailable",
        ProfileError::ImageKeyUnavailable => "profile_image_key_unavailable",
        ProfileError::InvalidDat => "profile_invalid_dat",
        ProfileError::InvalidMetadata => "profile_invalid_metadata",
        ProfileError::Io(_) => "profile_io_failed",
        ProfileError::Database => "profile_database_failed",
    }
}

fn profile_error_code(error: &anyhow::Error) -> Option<&'static str> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<wechat_profile::ProfileError>())
        .map(profile_error_variant_code)
}

fn profile_failure_diagnostic(error: &anyhow::Error) -> Option<serde_json::Value> {
    use wechat_profile::ProfileError;
    let failure = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<ProfileError>())?;
    let mut detail = json!({ "code": profile_error_variant_code(failure) });
    if let ProfileError::KeyMismatch(relative)
    | ProfileError::KeyUnavailable(relative)
    | ProfileError::DatabaseOpen(relative)
    | ProfileError::UnsupportedSchema(relative) = failure
    {
        // Relative profile inventory names are useful for diagnostics; never
        // include HOME paths, SQL, parameters, or credential material.
        if !relative.is_empty()
            && relative.len() <= 4096
            && !relative.chars().any(char::is_control)
            && std::path::Path::new(relative)
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
            && !relative.contains('\\')
        {
            detail["database"] = json!(relative);
        }
    }
    Some(detail)
}

const EXACT_MEDIA_ERROR_CODES: &[&str] = &[
    "channels_post_unavailable",
    "channels_unsupported_media",
    "channels_route_unsupported",
    "channels_rejected",
    "channels_media_too_large",
    "channels_download_failed",
    "channels_integrity_failed",
    "channels_ticket_failed",
    "channels_page_failed",
    "channels_detail_failed",
    "channels_ticket_unreadable",
    "channels_page_unreadable",
    "channels_detail_unreadable",
    "sticker_pack_not_eligible",
    "sticker_pack_membership_rejected",
    "sticker_pack_readback_mismatch",
    "sticker_pack_list_restarted",
    "sticker_pack_list_invalid",
    "sticker_pack_list_rejected",
    "sticker_pack_detail_rejected",
    "sticker_pack_captions_rejected",
    "sticker_pack_acquisition_rejected",
    "sticker_pack_identity_mismatch",
    "sticker_pack_duplicate_item",
    "sticker_pack_item_limit",
    "sticker_pack_item_not_found",
    "sticker_pack_not_added",
    "sticker_caption_duplicate_language",
    "invalid_sticker_pack_id",
    "invalid_sticker_pack_record",
    "invalid_sticker_pack_scalar",
    "invalid_sticker_pack_locator",
    "sticker_submission_needs_review",
    "sticker_revision_mismatch",
    "sticker_readback_mismatch",
    "sticker_version_unavailable",
    "custom_stickers_rejected",
    "custom_sticker_mutation_rejected",
    "custom_sticker_not_found",
    "custom_sticker_anchor_not_found",
    "invalid_sticker_id",
    "invalid_sticker_ids",
    "invalid_sticker_cursor",
    "invalid_sticker_completion",
    "invalid_sticker_metadata",
    "invalid_sticker_placement",
    "invalid_sticker_source",
    "invalid_sticker_consumer",
    "sticker_cursor_limit",
    "sticker_cursor_missing",
    "sticker_cursor_not_advancing",
    "sticker_page_limit",
    "sticker_receipt_limit",
    "sticker_request_limit",
    "sticker_list_invalid",
    "sticker_metadata_limit",
    "sticker_metadata_incomplete",
    "unrequested_sticker_metadata",
    "sticker_preparation_not_available",
    "sticker_source_message_mismatch",
    "sticker_source_size_limit",
    "sticker_source_unavailable",
    "sticker_source_changed",
    "sticker_preview_size_limit",
    "sticker_projection_conflict",
    "sticker_archive_expansion_limit",
    "sticker_archive_pair_missing",
    "sticker_response_too_large",
    "sticker_content_encoding_refused",
    "unsupported_sticker_source",
    "sticker_send_rejected",
    "sticker_send_reply_mismatch",
    "sticker_send_final_id_missing",
    "invalid_sticker_send_source",
    "invalid_sticker_send_identity",
    "invalid_sticker_cache_month",
    "sticker_upload_rejected",
    "sticker_upload_item_rejected",
    "sticker_upload_reply_invalid",
    "sticker_upload_identity_mismatch",
    "sticker_upload_progress_invalid",
    "sticker_upload_offset_invalid",
    "sticker_cache_unreadable",
    "sticker_trim_invalid",
    "sticker_encoder_unavailable",
    "sticker_encoder_timeout",
    "sticker_encoder_failed",
    "sticker_encoder_output_limit",
    "sticker_duration_changed",
    "sticker_preparation_expired",
    "sticker_adjustment_required",
    "sticker_input_unsupported",
    "sticker_output_size_limit",
    "sticker_decoded_size_limit",
    "sticker_frame_limit",
    "sticker_timing_invalid",
    "file_reservation_needs_review",
    "media_authorization_changed",
    "source_size_limit",
    "image_size_limit",
    "image_decode_limit",
    "image_decode_failed",
    "image_no_frames",
    "jpeg_trailer_missing",
    "png_trailer_missing",
    "gif_trailer_missing",
    "webp_length_invalid",
    "wxgf_invalid",
    "wxgf_partition_missing",
    "wxgf_partition_limit",
    "wxgf_decode_failed",
    "wxgf_decoder_unavailable",
    "wxgf_decode_timeout",
    "wxgf_preview_limit",
];

fn classified_chain_codes(error: &anyhow::Error) -> Vec<&'static str> {
    let mut codes = Vec::new();
    for cause in error.chain() {
        let matched = cause
            .downcast_ref::<wechat_profile::ProfileError>()
            .map(profile_error_variant_code)
            .or_else(|| {
                let message = cause.to_string();
                EXACT_MEDIA_ERROR_CODES
                    .iter()
                    .copied()
                    .find(|&code| code == message)
            });
        if let Some(code) = matched {
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
    }
    codes
}

pub(crate) fn classify_error(error: &anyhow::Error) -> String {
    if let Some((stage, code)) = service_diagnostic(error) {
        if is_media_auth_rejected(error) {
            return "auth_required".into();
        }
        if stage == "http" && matches!(code, 408 | 429 | 500..=599) {
            return "transport_unavailable".into();
        }
        if stage.starts_with("channels") {
            return "channels_rejected".into();
        }
        return "media_service_rejected".into();
    }
    if let Some((_, code)) = sticker_service_diagnostic(error) {
        if code == wechat_protocol::ServiceRejected::SESSION_REJECTED {
            return "auth_required".into();
        }
    }
    if video_representation_mismatch(error).is_some() {
        return "media_integrity_failed".into();
    }
    for cause in error.chain() {
        let message = cause.to_string();
        if EXACT_MEDIA_ERROR_CODES.contains(&message.as_str()) {
            return message;
        }
    }
    let message = error
        .chain()
        .map(|cause| cause.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    for code in [
        "message_recalled",
        "media_identity_unavailable",
        "media_source_changed",
        "voice_cancelled",
        "media_cancelled",
        "media_disconnected",
        "auth_required",
        "media_expired",
        "media_worker_stopping",
        "media_integrity_failed",
        "media_metadata_invalid",
        "source_integrity_failed",
        "unsupported_media_transport",
        "voice_duration_limit",
        "media_encoder_unavailable",
        "sticker_source_not_allowed",
        "sticker_source_dns_not_public",
        "link_thumbnail_source_not_allowed",
        "link_thumbnail_dns_not_public",
        "link_thumbnail_size_limit",
        "link_thumbnail_encoding_refused",
        "link_source_not_allowed",
        "tp_media_source_not_allowed",
        "tp_media_dns_not_public",
        "tp_media_size_limit",
        "tp_media_encoding_refused",
    ] {
        if message.contains(code) {
            return code.into();
        }
    }
    if let Some(code) = profile_error_code(error) {
        return code.into();
    }
    // Delivered bytes or reply metadata disagree with the advertised tuple.
    if message.contains("checksum")
        || message.contains("length mismatch")
        || message.contains("size mismatch")
    {
        return "media_integrity_failed".into();
    }
    if message.contains("unsupported") || message.contains("Unsupported") {
        return "unsupported_media".into();
    }
    if message.contains("timed out")
        || message.contains("connection")
        || message.contains("fetch_failed")
        || message.contains("dns_failed")
        || message.contains("error sending request")
        || message.contains("incomplete message")
        || message.contains("unexpected end of file")
        || message.contains("HTTP status 5")
    {
        return "transport_unavailable".into();
    }
    "media_processing_failed".into()
}
fn validate_destination(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 256
            && !value.chars().any(|c| c.is_control() || c.is_whitespace()),
        "invalid_send_destination"
    );
    if let Some(group) = value.strip_suffix("@chatroom") {
        ensure!(
            !group.is_empty() && !group.contains('@'),
            "invalid_send_destination"
        );
    }
    Ok(())
}
/// Downloads have passed the transport's integrity checks. A returned video
/// representation 9 can satisfy a normal-video request; other requests require
/// either no substitution or the requested filetype (preventing a Standard
/// downgrade from satisfying an Original request).
fn received_video_variant(
    kind: MediaKind,
    variant: MediaVariant,
    quality: MediaQuality,
    media: &wechat_protocol::media::DownloadReceipt,
) -> Option<MediaVariant> {
    let ordinary = media
        .substituted_filetype
        .is_none_or(|v| v == quality.filetype());
    let observed_normal = kind == MediaKind::Video
        && variant == MediaVariant::Normal
        && quality == MediaQuality::Video
        && media.requested_quality == MediaQuality::Video
        && media.substituted_filetype == Some(9);
    (ordinary || observed_normal).then_some(variant)
}

/// Kinds whose failed download is replaced by a fresh job when the download is requested again
/// (see `start_media_transfer`). A failed asset of these kinds reports `retryable`.
fn renews_failed_download(kind: MediaKind) -> bool {
    matches!(
        kind,
        MediaKind::Image | MediaKind::Voice | MediaKind::Sticker
    )
}
/// The stored asset mirrors its job's retryability. A new request can still renew a failed
/// download of a renewable kind, so the API reports it as retryable.
fn report_renewal(asset: &mut MediaAsset) {
    if asset.state == "failed" && renews_failed_download(asset.kind) {
        asset.retryable = true;
    }
}
fn select_asset(mut assets: Vec<MediaAsset>, quality: MediaVariant) -> Result<MediaAsset> {
    if quality != MediaVariant::Best {
        return assets
            .into_iter()
            .find(|a| a.variant == quality)
            .context("unsupported_media_variant");
    }
    if let Some(i) = assets.iter().position(|a| a.state == "available") {
        return Ok(assets.remove(i));
    }
    for variant in [
        MediaVariant::Original,
        MediaVariant::Normal,
        MediaVariant::Standard,
        MediaVariant::Thumbnail,
        MediaVariant::Encoded,
    ] {
        if let Some(i) = assets.iter().position(|a| a.variant == variant) {
            return Ok(assets.remove(i));
        }
    }
    bail!("unsupported_media")
}
fn validate_asset_bytes(
    kind: MediaKind,
    variant: MediaVariant,
    bytes: &[u8],
) -> Result<(String, Option<u32>)> {
    if kind == MediaKind::Video && variant == MediaVariant::Thumbnail {
        let result = wechat_protocol::media::inspect_image(bytes)?;
        ensure!(
            result.content_type == "image/jpeg",
            "media_integrity_failed"
        );
        return Ok((result.content_type, Some(result.frames)));
    }
    validate_media_bytes(kind, bytes)
}
/// [`validate_asset_bytes`] for a file or movie in a private file; only the
/// movie's box headers are read.
fn validate_asset_file(kind: MediaKind, file: &PlainFile) -> Result<(String, Option<u32>)> {
    match kind {
        MediaKind::Video => {
            let content_type = file
                .video_container()
                .map_err(|_| anyhow::anyhow!("media_integrity_failed"))?;
            Ok((content_type.into(), None))
        }
        MediaKind::File => Ok(("application/octet-stream".into(), None)),
        _ => bail!("unsupported_media"),
    }
}
fn validate_media_bytes(kind: MediaKind, bytes: &[u8]) -> Result<(String, Option<u32>)> {
    match kind {
        MediaKind::Image | MediaKind::Sticker => {
            let result = wechat_protocol::media::inspect_image(bytes)?;
            let frames = (result.content_type != "image/x-wxgf").then_some(result.frames);
            Ok((result.content_type, frames))
        }
        MediaKind::Video => {
            let content_type = wechat_media::inspect_video_container(bytes)
                .map_err(|_| anyhow::anyhow!("media_integrity_failed"))?;
            Ok((content_type.into(), None))
        }
        MediaKind::File => Ok(("application/octet-stream".into(), None)),
        MediaKind::Voice => {
            ensure!(!bytes.is_empty(), "empty_voice_payload");
            Ok((
                voice::detect_voice_format(bytes, None)
                    .content_type()
                    .into(),
                None,
            ))
        }
    }
}

type DiscoveredMedia = (MediaKind, MediaVariant, DownloadPlan, Option<String>);
#[expect(clippy::too_many_lines)]
fn discover(msg: &wechat_profile::Message, content: &str) -> Result<Vec<DiscoveredMedia>> {
    ensure!(content.len() <= 1024 * 1024, "media_metadata_limit");
    let mut xml = content.trim_start();
    if !xml.starts_with('<')
        && msg
            .peer
            .as_ref()
            .is_some_and(|p| p.ends_with("@chatroom") || p.ends_with("@im.chatroom"))
    {
        if let Some((prefix, rest)) = xml.split_once(":\n") {
            ensure!(
                !prefix.is_empty()
                    && prefix.len() <= 128
                    && prefix
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.@-".contains(&b)),
                "media_metadata_invalid"
            );
            xml = rest;
        }
    }
    ensure!(
        !xml.to_ascii_uppercase().contains("<!DOCTYPE")
            && !xml.to_ascii_uppercase().contains("<!ENTITY"),
        "media_metadata_invalid"
    );
    let doc =
        roxmltree::Document::parse(xml).map_err(|_| anyhow::anyhow!("media_metadata_invalid"))?;
    ensure!(doc.descendants().count() <= 4096, "media_metadata_limit");
    let root = doc.root_element();
    let element = |name: &str| -> Result<roxmltree::Node<'_, '_>> {
        let list = root
            .descendants()
            .filter(|n| {
                n.is_element() && n.tag_name().name() == name && n.tag_name().namespace().is_none()
            })
            .collect::<Vec<_>>();
        ensure!(list.len() == 1, "media_metadata_invalid");
        Ok(list[0])
    };
    let number = |v: Option<&str>| {
        v.filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse::<u64>().ok())
    };
    let key = |v: Option<&str>| -> Result<Vec<u8>> {
        let k = hex_decode(v.context("media_key_missing")?)?;
        ensure!(k.len() == 16, "media_metadata_invalid");
        Ok(k)
    };
    let md5_attr = |v: Option<&str>| -> Result<Option<String>> {
        match v.filter(|s| !s.is_empty()) {
            None => Ok(None),
            Some(s) => {
                ensure!(
                    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()),
                    "media_metadata_invalid"
                );
                Ok(Some(s.to_string()))
            }
        }
    };
    let mut out = vec![];
    match msg.message_type {
        3 => {
            let n = element("img")?;
            let expiry =
                number(n.attribute("expiretime")).or_else(|| number(n.attribute("expire")));
            for (variant, cdn_url, cdn_aes, cdn_size, tp_url, tp_aes, tp_size, quality) in [
                (
                    MediaVariant::Original,
                    "cdnbigimgurl",
                    "aeskey",
                    "hdlength",
                    "tphdurl",
                    "aeskey",
                    "tphdlength",
                    MediaQuality::Original,
                ),
                (
                    MediaVariant::Standard,
                    "cdnmidimgurl",
                    "aeskey",
                    "length",
                    "tpurl",
                    "aeskey",
                    "tplength",
                    MediaQuality::Standard,
                ),
                (
                    MediaVariant::Thumbnail,
                    "cdnthumburl",
                    "cdnthumbaeskey",
                    "cdnthumblength",
                    "tpthumburl",
                    "tpthumbaeskey",
                    "tpthumblength",
                    MediaQuality::Thumbnail,
                ),
            ] {
                if let Some(file_id) = n.attribute(cdn_url).filter(|v| !v.is_empty()) {
                    let bytes = number(n.attribute(cdn_size));
                    if bytes == Some(0) {
                        continue;
                    }
                    let md5 = if variant == MediaVariant::Original {
                        n.attribute("md5")
                            .filter(|v| !v.is_empty())
                            .map(str::to_string)
                    } else {
                        None
                    };
                    // CDN image downloads with downpicformat=1 may transcode
                    // non-JPEG originals (such as HEIC photos) into a larger
                    // JPEG whose size and MD5 differ from the XML attributes.
                    // Keep expected_bytes and expected_md5 so non-transcoded
                    // originals stay verified while DownloadState and Core
                    // accept verified transcoded JPEGs (rsppicformat=1,
                    // substituteftype=1).
                    out.push((
                        MediaKind::Image,
                        variant,
                        DownloadPlan::Cdn {
                            descriptor: MediaDescriptor {
                                file_id: file_id.into(),
                                aes_key: key(n.attribute(cdn_aes))?,
                                quality,
                                expected_bytes: bytes,
                                expected_md5: md5,
                                strict_size: false,
                                expires_at: expiry,
                            },
                        },
                        None,
                    ));
                } else if let Some(url) = n.attribute(tp_url).filter(|v| !v.is_empty()) {
                    let bytes = number(n.attribute(tp_size));
                    if bytes == Some(0) {
                        continue;
                    }
                    wechat_protocol::media::validate_tp_media_url(url)?;
                    let auth_key = n
                        .attribute("tpauthkey")
                        .filter(|v| !v.is_empty())
                        .context("media_metadata_invalid")?;
                    wechat_protocol::media::validate_tp_auth_key(auth_key)?;
                    let aes_attr = n.attribute(tp_aes).filter(|v| !v.is_empty()).or_else(|| {
                        (tp_aes == "tpthumbaeskey")
                            .then(|| n.attribute("aeskey").filter(|v| !v.is_empty()))
                            .flatten()
                    });
                    let md5 = if variant == MediaVariant::Original {
                        md5_attr(n.attribute("md5"))?
                    } else {
                        None
                    };
                    out.push((
                        MediaKind::Image,
                        variant,
                        DownloadPlan::TpHttp {
                            descriptor: TpMediaDescriptor {
                                url: url.into(),
                                auth_key: auth_key.into(),
                                aes_key: key(aes_attr)?,
                                quality,
                                expected_bytes: bytes,
                                expected_md5: md5,
                                strict_size: variant == MediaVariant::Original,
                                expires_at: expiry,
                            },
                        },
                        None,
                    ));
                }
            }
        }
        43 => {
            let n = element("videomsg")?;
            let expiry = number(n.attribute("expiretime"));
            for (
                variant,
                cdn_url,
                cdn_aes,
                cdn_size,
                cdn_md5,
                tp_url,
                tp_aes,
                tp_size,
                tp_md5,
                quality,
            ) in [
                (
                    MediaVariant::Normal,
                    "cdnvideourl",
                    "aeskey",
                    "length",
                    "md5",
                    Some("tpvideourl"),
                    "aeskey",
                    "length",
                    Some("md5"),
                    MediaQuality::Video,
                ),
                (
                    MediaVariant::Original,
                    "cdnrawvideourl",
                    "cdnrawvideoaeskey",
                    "rawlength",
                    "rawmd5",
                    None,
                    "",
                    "",
                    None,
                    MediaQuality::Video,
                ),
                (
                    MediaVariant::Thumbnail,
                    "cdnthumburl",
                    "cdnthumbaeskey",
                    "cdnthumblength",
                    "cdnthumbmd5",
                    Some("tpthumburl"),
                    "tpthumbaeskey",
                    "tpthumblength",
                    None,
                    MediaQuality::Thumbnail,
                ),
            ] {
                let filename = Some(
                    if variant == MediaVariant::Original {
                        "original.mp4"
                    } else if variant == MediaVariant::Thumbnail {
                        "video-thumbnail.jpg"
                    } else {
                        "video.mp4"
                    }
                    .into(),
                );
                if let Some(id) = n.attribute(cdn_url).filter(|s| !s.is_empty()) {
                    out.push((
                        MediaKind::Video,
                        variant,
                        DownloadPlan::Cdn {
                            descriptor: MediaDescriptor {
                                file_id: id.into(),
                                aes_key: key(n.attribute(cdn_aes))?,
                                quality,
                                expected_bytes: number(n.attribute(cdn_size)),
                                expected_md5: n
                                    .attribute(cdn_md5)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string),
                                strict_size: true,
                                expires_at: expiry,
                            },
                        },
                        filename,
                    ));
                } else if let Some(url) =
                    tp_url.and_then(|attr| n.attribute(attr).filter(|s| !s.is_empty()))
                {
                    let bytes = number(n.attribute(tp_size));
                    if bytes == Some(0) {
                        continue;
                    }
                    wechat_protocol::media::validate_tp_media_url(url)?;
                    let auth_key = n
                        .attribute("tpauthkey")
                        .filter(|v| !v.is_empty())
                        .context("media_metadata_invalid")?;
                    wechat_protocol::media::validate_tp_auth_key(auth_key)?;
                    let aes_attr = n.attribute(tp_aes).filter(|v| !v.is_empty()).or_else(|| {
                        (tp_aes == "tpthumbaeskey")
                            .then(|| n.attribute("aeskey").filter(|v| !v.is_empty()))
                            .flatten()
                    });
                    out.push((
                        MediaKind::Video,
                        variant,
                        DownloadPlan::TpHttp {
                            descriptor: TpMediaDescriptor {
                                url: url.into(),
                                auth_key: auth_key.into(),
                                aes_key: key(aes_attr)?,
                                quality,
                                expected_bytes: bytes,
                                expected_md5: md5_attr(tp_md5.and_then(|attr| n.attribute(attr)))?,
                                strict_size: true,
                                expires_at: expiry,
                            },
                        },
                        filename,
                    ));
                }
            }
        }
        49 => {
            if let Some(sticker) = crate::quotes::app_message(xml).and_then(|app| app.sticker) {
                let stored = msg.local_type.parse::<u64>().ok().map(|v| v >> 32);
                ensure!(matches!(stored, Some(0 | 8)), "media_metadata_invalid");
                if let Some(descriptor) = sticker.original {
                    out.push((
                        MediaKind::Sticker,
                        MediaVariant::Original,
                        DownloadPlan::Sticker { descriptor },
                        None,
                    ));
                }
                if let Some(source) = sticker.thumbnail {
                    out.push((
                        MediaKind::Sticker,
                        MediaVariant::Thumbnail,
                        DownloadPlan::LinkThumbnail { source },
                        None,
                    ));
                }
                return Ok(out);
            }
            let app = element("appmsg")?;
            let child = |name: &str| {
                app.children()
                    .find(|n| n.is_element() && n.tag_name().name() == name)
            };
            ensure!(
                child("type").and_then(|n| n.text()) == Some("6"),
                "unsupported_application_media"
            );
            let attach = child("appattach").context("media_metadata_invalid")?;
            let value = |name: &str| {
                attach
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == name)
                    .and_then(|n| n.text())
                    .filter(|s| !s.is_empty())
            };
            let encryption = match attach
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "encryver")
            {
                None => 1,
                Some(version) => number(version.text()).context("media_metadata_invalid")?,
            };
            // Both observed versions use the supplied AES key and file CDN
            // transport. Version 0 files still require full size/digest checks.
            ensure!(
                matches!(encryption, 0 | 1),
                "unsupported_attachment_encryption"
            );
            let filename = child("title")
                .and_then(|n| n.text())
                .filter(|s| {
                    s.len() <= 255 && !s.contains(['/', '\\']) && !s.chars().any(|c| c.is_control())
                })
                .map(str::to_string);
            let expected_bytes = number(value("totallen"));
            let quality = file_upload_quality(usize::try_from(expected_bytes.unwrap_or(0))?);
            let expected_md5 = child("md5")
                .and_then(|n| n.text())
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let expires_at = number(value("expiretime"));
            let plan = if let Some(file_id) = value("cdnattachurl") {
                DownloadPlan::Cdn {
                    descriptor: MediaDescriptor {
                        file_id: file_id.into(),
                        aes_key: key(value("aeskey"))?,
                        quality,
                        expected_bytes,
                        expected_md5,
                        strict_size: true,
                        expires_at,
                    },
                }
            } else if let Some(url) = value("tpurl") {
                wechat_protocol::media::validate_tp_media_url(url)?;
                let auth_key = value("tpauthkey").context("unsupported_attachment_transport")?;
                wechat_protocol::media::validate_tp_auth_key(auth_key)?;
                let expected_md5 = md5_attr(expected_md5.as_deref())?;
                DownloadPlan::TpHttp {
                    descriptor: TpMediaDescriptor {
                        url: url.into(),
                        auth_key: auth_key.into(),
                        aes_key: key(value("aeskey"))?,
                        quality,
                        expected_bytes,
                        expected_md5,
                        strict_size: true,
                        expires_at,
                    },
                }
            } else {
                bail!("unsupported_attachment_transport");
            };
            out.push((MediaKind::File, MediaVariant::Original, plan, filename));
        }
        34 => {
            let n = element("voicemsg")?;
            if number(n.attribute("cancelflag")) == Some(1) {
                // Cancelled recordings have no downloadable audio.
                return Ok(vec![]);
            }
            if number(n.attribute("endflag")) == Some(0)
                && number(n.attribute("length")).unwrap_or(0) == 0
            {
                // A zero-length streaming stub has no downloadable bytes yet.
                return Ok(vec![]);
            }
            let length = u32::try_from(
                number(n.attribute("length")).context("media_voice_length_missing")?,
            )?;
            ensure!(
                length > 0 && length <= 16 * 1024 * 1024,
                "unsupported_voice_size"
            );
            let voice_format =
                number(n.attribute("voiceformat")).and_then(|v| u32::try_from(v).ok());
            let cdn = n
                .attribute("voiceurl")
                .map(str::trim)
                .filter(|v| !v.is_empty() && v.len() <= 8192 && !v.chars().any(char::is_control))
                .and_then(|file_id| {
                    let aes_key = key(n
                        .attribute("aeskey")
                        .map(str::trim)
                        .filter(|v| !v.is_empty()))
                    .ok()?;
                    Some(wechat_protocol::media::VoiceCdnDescriptor {
                        file_id: file_id.into(),
                        aes_key,
                        expected_bytes: Some(u64::from(length)),
                    })
                });
            let server_id = msg
                .server_message_id
                .as_ref()
                .context("media_server_id_missing")?
                .parse()?;
            for (variant, as_wav) in [(MediaVariant::Normal, true), (MediaVariant::Encoded, false)]
            {
                out.push((
                    MediaKind::Voice,
                    variant,
                    DownloadPlan::Voice {
                        server_id,
                        length,
                        inline: None,
                        as_wav,
                        voice_format,
                        cdn: cdn.clone(),
                    },
                    None,
                ));
            }
        }
        47 => {
            let n = element("emoji")?;
            let length = number(n.attribute("len")).context("media_metadata_invalid")?;
            let md5 = n
                .attribute("md5")
                .filter(|v| !v.is_empty())
                .context("media_metadata_invalid")?;
            let expires_at = number(n.attribute("expiretime"));
            if let Some(url) = n.attribute("cdnurl").filter(|v| !v.is_empty()) {
                wechat_protocol::media::validate_sticker_url(url)?;
                out.push((
                    MediaKind::Sticker,
                    MediaVariant::Original,
                    DownloadPlan::Sticker {
                        descriptor: StickerDescriptor {
                            url: url.into(),
                            expected_bytes: length,
                            expected_md5: md5.into(),
                            expires_at,
                        },
                    },
                    None,
                ));
            } else if let Some(url) = n.attribute("tpurl").filter(|v| !v.is_empty()) {
                ensure!(
                    length > 0 && length <= 16 * 1024 * 1024,
                    "media_metadata_invalid"
                );
                let md5 = md5_attr(Some(md5))?.context("media_metadata_invalid")?;
                wechat_protocol::media::validate_tp_media_url(url)?;
                let auth_key = n
                    .attribute("tpauthkey")
                    .filter(|v| !v.is_empty())
                    .context("media_metadata_invalid")?;
                wechat_protocol::media::validate_tp_auth_key(auth_key)?;
                out.push((
                    MediaKind::Sticker,
                    MediaVariant::Original,
                    DownloadPlan::TpHttp {
                        descriptor: TpMediaDescriptor {
                            url: url.into(),
                            auth_key: auth_key.into(),
                            aes_key: key(n.attribute("aeskey").filter(|v| !v.is_empty()))?,
                            quality: MediaQuality::Thumbnail,
                            expected_bytes: Some(length),
                            expected_md5: Some(md5),
                            strict_size: true,
                            expires_at,
                        },
                    },
                    None,
                ));
            } else {
                bail!("unsupported_sticker_source");
            }
        }
        _ => bail!("unsupported_media"),
    };
    ensure!(!out.is_empty(), "unsupported_media_transport");
    Ok(out)
}
fn hex_decode(s: &str) -> Result<Vec<u8>> {
    ensure!(
        s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()),
        "media_metadata_invalid"
    );
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(Into::into))
        .collect()
}

impl Core {
    fn save_send_plan(&self, account: &str, id: &str, plan: &SendPlan) -> Result<()> {
        let mut row = self.store.media_job(account, id)?;
        row.payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(plan)?,
        )?;
        if plan.request.kind == MediaKind::Voice {
            row.data["result"]["chunks"] = json!(plan.voice.iter().enumerate().map(|(i,p)|json!({"index":i,"state":p.status,"durationMs":p.duration_ms,"serverMessageId":p.server_id})).collect::<Vec<_>>());
        }
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
    fn ensure_upload_material(&self, account: &str, id: &str, plan: &mut SendPlan) -> Result<()> {
        let mut changed = if let Some(material) = plan.material.as_mut() {
            if material.task_id == 0 {
                material.task_id = new_upload_task_id()?;
                true
            } else {
                false
            }
        } else {
            plan.material = Some(UploadMaterial {
                key: wechat_protocol::crypto::random::<16>()?.to_vec(),
                file_key: hex_string(&wechat_protocol::crypto::random::<16>()?),
                task_id: new_upload_task_id()?,
            });
            true
        };
        if plan.request.video_quality == Some(VideoSendQuality::Original) {
            if let Some(material) = plan.original_video_material.as_mut() {
                if material.task_id == 0 {
                    material.task_id = new_upload_task_id()?;
                    changed = true;
                }
            } else {
                plan.original_video_material = Some(UploadMaterial {
                    key: wechat_protocol::crypto::random::<16>()?.to_vec(),
                    file_key: hex_string(&wechat_protocol::crypto::random::<16>()?),
                    task_id: new_upload_task_id()?,
                });
                changed = true;
            }
        }
        if changed {
            self.save_send_plan(account, id, plan)?;
        }
        Ok(())
    }
    fn reserve_media_file_upload(
        &self,
        account: &str,
        id: &str,
        plan: &mut SendPlan,
        source_bytes: usize,
        reserve: impl FnOnce() -> Result<FileUploadReservation>,
    ) -> Result<bool> {
        if plan.request.kind != MediaKind::File || source_bytes <= MAX_ORDINARY_SOURCE_BYTES {
            return Ok(false);
        }
        ensure!(
            plan.file_upload_progress_id
                .as_deref()
                .is_some_and(|value| !value.is_empty()),
            "file_reservation_needs_review"
        );
        if let Some(reservation) = &plan.reservation {
            reservation.validate()?;
            return Ok(false);
        }
        ensure!(
            self.store.media_job(account, id)?.phase != "reserving",
            "file_reservation_needs_review"
        );
        // CGI6691 can create account state. Persist this boundary first and
        // retain the receipt before any state write or transfer can fail.
        self.phase_media(account, id, "reserving")?;
        plan.reservation = Some(reserve()?);
        plan.reservation.as_ref().unwrap().validate()?;
        self.save_send_plan(account, id, plan)?;
        Ok(true)
    }
    #[cfg(test)]
    fn perform_media_send(&self, account: &str, id: &str) -> Result<()> {
        self.perform_media_send_guarded(account, id, None)
    }
    #[expect(clippy::too_many_lines)]
    fn perform_media_send_guarded(
        &self,
        account: &str,
        id: &str,
        mut permit: Option<&mut MediaAccountPermit>,
    ) -> Result<()> {
        let row = self.store.media_job(account, id)?;
        let mut plan: SendPlan = serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("media-job:{id}"),
            &row.payload,
        )?)?;
        self.progress_media(account, id, 0, None)?;
        // The upload is decrypted once into a private file, checked against its
        // record, and removed when this run returns. Large files and original
        // videos are read from it in steps; nothing here holds them in memory.
        let (source, source_file) = self.source_file(account, &plan.request.source_id)?;
        let source_len = usize::try_from(source.byte_length)?;
        let source_size = |id: &Option<String>| -> Result<Option<u64>> {
            id.as_ref()
                .map(|id| Ok(self.store.media_source_metadata(account, id)?.byte_length))
                .transpose()
        };
        validate_send_source_sizes(
            &plan.request,
            source.byte_length,
            source_size(&plan.request.standard_source_id)?,
            source_size(&plan.request.thumbnail_source_id)?,
        )?;
        if let Some(id) = &plan.prepared_video_thumbnail_source_id {
            ensure!(
                self.store.media_source_metadata(account, id)?.byte_length
                    <= MAX_ORDINARY_SOURCE_BYTES as u64,
                "source_size_limit"
            );
        }
        if row.phase == "readback"
            && plan.request.kind == MediaKind::File
            && source_len > MAX_ORDINARY_SOURCE_BYTES
        {
            ensure!(
                plan.reservation.is_some() && plan.uploaded_file.is_some(),
                "file_reservation_needs_review"
            );
        }
        if plan.reuse_completed_upload.is_some() {
            // This protected mode branches before every material, reservation
            // and upload path. Authenticate the source before any network I/O.
            let source_md5 = source_file.md5.clone();
            return self.perform_reused_file_send(
                account,
                id,
                &plan,
                (&source, &source_md5),
                |uploaded, state| {
                    let conf = if uploaded.descriptor.quality == MediaQuality::LargeFile {
                        self.native_request(account, state, async |request| {
                            request.large_cdn_config(LargeCdnRoute::Download).await
                        })?
                    } else {
                        self.native_request(account, state, async |request| {
                            request.cdn_config().await
                        })?
                    };
                    self.save_state(account, state)?;
                    let cdn = self.native_media_transport(conf)?;
                    let fence = self.media_authorization_fence(account)?;
                    let readback = cdn_transfer(permit, self, account, || {
                        read_back_uploaded_file(&cdn, uploaded, &source_file, &|n, t| {
                            self.progress_media(account, id, n, t)
                        })
                    })?;
                    *state = self.resume_media_state(account, id, &fence)?;
                    Ok(readback)
                },
                |plan, state| {
                    self.native_request(account, state, async |request| {
                        request
                            .send_file(
                                &plan.request.thread_id,
                                &plan.client_id,
                                plan.created_at,
                                plan.uploaded_file.as_ref().unwrap(),
                                plan.reservation.as_ref(),
                            )
                            .await
                    })
                },
            );
        }
        let mut state = self.account_state(account)?;
        if plan.request.kind == MediaKind::Video {
            if plan.request.video_quality.is_some() && plan.prepared_video_source_id.is_none() {
                ensure!(plan.uploaded_video.is_none(), "video_preparation_missing");
                let fence = self.media_authorization_fence(account)?;
                let (seconds, normal) = cdn_transfer(permit.as_deref_mut(), self, account, || {
                    let seconds = video_duration_file(&source_file, || {
                        self.progress_media(account, id, 0, None)
                    })?;
                    let normal = video::prepare_normal_file(&source_file.path, seconds, || {
                        self.progress_media(account, id, 0, None)
                    })?;
                    Ok((seconds, normal))
                })?;
                state = self.resume_media_state(account, id, &fence)?;
                let prepared =
                    self.upload_source(account, "video-normal.mp4", "video/mp4", &normal)?;
                plan.request.play_seconds = Some(seconds);
                plan.prepared_video_source_id = Some(prepared.id);
                self.save_send_plan(account, id, &plan)?;
                let mut row = self.store.media_job(account, id)?;
                row.data["result"]["videoPreparation"] = json!({
                    "quality": plan.request.video_quality,
                    "sourceSha256": source.sha256,
                    "normalSha256": digest(&normal),
                    "normalBytes": normal.len(),
                    "originalIncluded": plan.request.video_quality == Some(VideoSendQuality::Original)
                });
                self.store.save_media_job(account, &row)?;
            } else if plan.request.play_seconds.is_none() {
                plan.request.play_seconds = Some(video_duration_file(&source_file, || {
                    self.progress_media(account, id, 0, None)
                })?);
                self.save_send_plan(account, id, &plan)?;
            }
        }
        if plan.request.kind == MediaKind::Voice {
            if plan.voice.is_empty() {
                let bytes = source_file.read_bounded(MediaKind::Voice.max_source_bytes())?;
                let pcm = audio_pcm(&bytes, || self.progress_media(account, id, 0, None))?;
                ensure!(
                    !pcm.is_empty() && pcm.len() <= 300 * 16000,
                    "voice_duration_limit"
                );
                for (index, chunk) in pcm.chunks(voice_note_samples(pcm.len())).enumerate() {
                    let encoded = wechat_protocol::silk::encode(chunk)?;
                    ensure!(
                        encoded.len() <= wechat_protocol::silk::MAX_NOTE_BYTES,
                        "unsupported_voice_chunk"
                    );
                    plan.voice.push(VoicePart {
                        client_id: format!("{}_{}", plan.client_id, index),
                        encoded,
                        duration_ms: ((chunk.len() as u64 * 1000) / 16000) as u32,
                        status: "prepared".into(),
                        server_id: None,
                    });
                }
                self.save_send_plan(account, id, &plan)?;
            }
            for index in 0..plan.voice.len() {
                if plan.voice[index].status == "accepted" {
                    continue;
                }
                self.progress_media(account, id, index as u64, Some(plan.voice.len() as u64))?;
                self.phase_media(account, id, "submitting")?;
                plan.voice[index].status = "submitting".into();
                self.save_send_plan(account, id, &plan)?;
                let part = &plan.voice[index];
                let result = self.account_upstream(account)?.submit_media(
                    &mut state,
                    MediaSubmission {
                        destination: &plan.request.thread_id,
                        client_id: &part.client_id,
                        created_at: plan.created_at,
                        body: MediaBody::Voice {
                            encoded: &part.encoded,
                            duration_ms: part.duration_ms,
                        },
                    },
                );
                let receipt = match result {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        plan.voice[index].status = "needs_review".into();
                        self.save_send_plan(account, id, &plan)?;
                        let _ = self.save_state(account, &state);
                        return Err(error);
                    }
                };
                plan.voice[index].server_id = receipt.server_message_id.clone();
                plan.voice[index].status = match receipt.status {
                    wechat_protocol::media_send::SendStatus::ServerAccepted => "accepted",
                    wechat_protocol::media_send::SendStatus::Rejected => "rejected",
                    wechat_protocol::media_send::SendStatus::NeedsReview => "needs_review",
                }
                .into();
                // Preserve a known server result before any optional local state
                // or profile update can fail under a disconnect/logout fence.
                self.save_send_plan(account, id, &plan)?;
                self.save_state(account, &state)?;
                if receipt.status == wechat_protocol::media_send::SendStatus::ServerAccepted {
                    let _ = self.project_media_send_receipts(account, id);
                }
                if receipt.status != wechat_protocol::media_send::SendStatus::ServerAccepted {
                    return self.finish_media_send(account, id, receipt);
                }
                self.phase_media(account, id, "preparing")?;
            }
            let last = plan.voice.last().and_then(|p| p.server_id.clone());
            return self.finish_media_send(
                account,
                id,
                wechat_protocol::media_send::MediaSendResult {
                    status: wechat_protocol::media_send::SendStatus::ServerAccepted,
                    service_code: 0,
                    server_message_id: last,
                    client_id_matches: Some(true),
                },
            );
        }
        if initialize_file_upload_ids(&mut plan, source_len)? {
            ensure!(
                matches!(row.phase.as_str(), "queued" | "preparing"),
                "file_reservation_needs_review"
            );
            self.save_send_plan(account, id, &plan)?;
        }
        self.ensure_upload_material(account, id, &mut plan)?;
        let modern_file = plan.request.kind == MediaKind::File && file_uses_multiphase(source_len);
        let upload_route = modern_file.then_some(LargeCdnRoute::Upload);
        let mut cdn = self
            .account_upstream(account)?
            .media_transport_route(&mut state, upload_route)?;
        self.save_state(account, &state)?;
        let destination = plan.request.thread_id.clone();
        let progress_id = plan.file_upload_progress_id.clone();
        if self.reserve_media_file_upload(account, id, &mut plan, source_len, || {
            self.native_request(account, &mut state, async |request| {
                request
                    .reserve_file_upload(
                        &destination,
                        progress_id
                            .as_deref()
                            .context("file_reservation_needs_review")?,
                        &source.name,
                        source_len,
                        &source_file.md5,
                    )
                    .await
            })
        })? {
            self.save_state(account, &state)?;
        }
        let material = plan.material.as_ref().unwrap();
        let callback = |n, t| self.progress_media(account, id, n, t);
        match plan.request.kind {
            MediaKind::File => {
                if plan.uploaded_file.is_none() {
                    let prepared = PreparedAsyncUpload::from_file(
                        source_file.open()?,
                        source_file.byte_length,
                        &source_file.md5,
                        &source_file.sha256,
                        file_upload_quality(source_len),
                        &source.name,
                        &plan.request.thread_id,
                        &material.key,
                        &material.file_key,
                    )?;
                    self.phase_media(account, id, "uploading")?;
                    let fence = permit
                        .is_some()
                        .then(|| self.media_authorization_fence(account))
                        .transpose()?;
                    let uploaded = cdn_transfer(permit.as_deref_mut(), self, account, || {
                        if modern_file {
                            cdn.upload_large_file(&prepared, material.task_id, &callback)
                        } else {
                            cdn.upload_file(&prepared, &callback)
                        }
                    })?;
                    if let Some(current) = self.complete_file_cdn_upload(
                        account,
                        id,
                        &mut plan,
                        uploaded,
                        fence.as_ref(),
                    )? {
                        state = current;
                    }
                }
            }
            MediaKind::Image => {
                if plan.uploaded_image.is_none() {
                    let standard = plan
                        .request
                        .standard_source_id
                        .as_ref()
                        .map(|s| self.source_bytes(account, s))
                        .transpose()?
                        .map(|v| v.1);
                    let thumb = plan
                        .request
                        .thumbnail_source_id
                        .as_ref()
                        .map(|s| self.source_bytes(account, s))
                        .transpose()?
                        .map(|v| v.1);
                    let sizing = ImageVariantSizing::DownscaleOnly;
                    let quality = plan.request.image_quality.unwrap_or_default();
                    let bytes = source_file.read_bounded(MediaKind::Image.max_source_bytes())?;
                    let (original, standard, thumbnail) =
                        image_variants(&bytes, standard, thumb, sizing, quality)?;
                    let prepared = PreparedImageUpload::with_material(
                        &original,
                        &standard,
                        &thumbnail,
                        &source.name,
                        &plan.request.thread_id,
                        &material.key,
                        &material.file_key,
                    )?;
                    let mut row = self.store.media_job(account, id)?;
                    let (main, width, height, hash_field) = if quality == ImageSendQuality::Original
                    {
                        (
                            &original,
                            prepared.width,
                            prepared.height,
                            "sentOriginalSha256",
                        )
                    } else {
                        (
                            &standard,
                            prepared.standard.width,
                            prepared.standard.height,
                            "sentStandardSha256",
                        )
                    };
                    let mut preparation = json!({"sourceSha256":source.sha256,"sourcePreserved":*main==bytes,"width":width,"height":height,"originalAdvertised":quality == ImageSendQuality::Original});
                    preparation[hash_field] = digest(main).into();
                    row.data["result"]["imagePreparation"] = preparation;
                    self.store.save_media_job(account, &row)?;
                    self.phase_media(account, id, "uploading")?;
                    let uploaded = cdn.upload_image(&prepared, &callback)?;
                    plan.uploaded_image = Some(ImageUploadReceipt::new(uploaded, quality)?);
                    plan.image_variant_sizing = sizing;
                    self.save_send_plan(account, id, &plan)?;
                }
            }
            MediaKind::Video => {
                let normal = if let Some(source_id) = &plan.prepared_video_source_id {
                    self.source_bytes(account, source_id)?.1
                } else {
                    ensure!(
                        plan.request.video_quality.is_none(),
                        "video_preparation_missing"
                    );
                    // Sent as-is: the source is the normal video and keeps its
                    // ordinary size limit, checked before it is read.
                    source_file.read_bounded(MAX_ORDINARY_SOURCE_BYTES)?
                };
                ensure!(
                    normal.len() <= MAX_ORDINARY_SOURCE_BYTES,
                    "source_size_limit"
                );
                if plan.uploaded_video.is_none() {
                    ensure!(
                        normal.len() >= 12 && normal[4..8] == *b"ftyp",
                        "unsupported_video_container"
                    );
                    let thumb = if let Some(source_id) = plan
                        .request
                        .thumbnail_source_id
                        .as_ref()
                        .or(plan.prepared_video_thumbnail_source_id.as_ref())
                    {
                        self.source_bytes(account, source_id)?.1
                    } else {
                        let thumbnail =
                            video_thumbnail(&normal, || self.progress_media(account, id, 0, None))?;
                        let source = self.upload_source(
                            account,
                            "video-thumbnail.jpg",
                            "image/jpeg",
                            &thumbnail,
                        )?;
                        plan.prepared_video_thumbnail_source_id = Some(source.id);
                        self.save_send_plan(account, id, &plan)?;
                        thumbnail
                    };
                    let prepared = PreparedVideoUpload::with_material(
                        &normal,
                        &thumb,
                        &source.name,
                        &plan.request.thread_id,
                        &material.key,
                        &material.file_key,
                    )?;
                    self.phase_media(account, id, "uploading")?;
                    let fence = self.media_authorization_fence(account)?;
                    let uploaded = cdn_transfer(permit.as_deref_mut(), self, account, || {
                        cdn.upload_video(&prepared, &callback)
                    })?;
                    plan.uploaded_video = Some(uploaded);
                    // Retain accepted CDN objects before a late cancellation or logout check.
                    self.save_send_plan(account, id, &plan)?;
                    state = self.resume_media_state(account, id, &fence)?;
                }
                if plan.request.video_quality == Some(VideoSendQuality::Original)
                    && plan.uploaded_video.as_ref().unwrap().original.is_none()
                {
                    let raw_material = plan
                        .original_video_material
                        .as_ref()
                        .context("video_preparation_missing")?;
                    let prepared = PreparedAsyncUpload::from_file(
                        source_file.open()?,
                        source_file.byte_length,
                        &source_file.md5,
                        &source_file.sha256,
                        MediaQuality::Video,
                        &source.name,
                        &plan.request.thread_id,
                        &raw_material.key,
                        &raw_material.file_key,
                    )?;
                    let route = file_uses_multiphase(source_len).then_some(LargeCdnRoute::Upload);
                    let raw_cdn = self
                        .account_upstream(account)?
                        .media_transport_route(&mut state, route)?;
                    self.save_state(account, &state)?;
                    self.phase_media(account, id, "uploading")?;
                    let fence = self.media_authorization_fence(account)?;
                    let uploaded = cdn_transfer(permit.as_deref_mut(), self, account, || {
                        raw_cdn.upload_video_original_file(
                            &prepared,
                            raw_material.task_id,
                            &callback,
                        )
                    })?;
                    plan.uploaded_video.as_mut().unwrap().original = Some(uploaded);
                    self.save_send_plan(account, id, &plan)?;
                    state = self.resume_media_state(account, id, &fence)?;
                    ensure!(
                        plan.uploaded_video
                            .as_ref()
                            .unwrap()
                            .original
                            .as_ref()
                            .unwrap()
                            .sha256
                            == source.sha256,
                        "media_integrity_failed"
                    );
                }
            }
            _ => bail!("unsupported_media_send"),
        }
        self.phase_media(account, id, "readback")?;
        if modern_file {
            let uploaded = plan
                .uploaded_file
                .as_ref()
                .context("missing_uploaded_file")?;
            let download_route = (uploaded.descriptor.quality == MediaQuality::LargeFile)
                .then_some(LargeCdnRoute::Download);
            cdn = self
                .account_upstream(account)?
                .media_transport_route(&mut state, download_route)?;
            self.save_state(account, &state)?;
        }
        let mut verified = vec![];
        let mut first_range_only = false;
        if let Some(u) = &plan.uploaded_file {
            let fence = permit
                .is_some()
                .then(|| self.media_authorization_fence(account))
                .transpose()?;
            let readback = cdn_transfer(permit.as_deref_mut(), self, account, || {
                read_back_uploaded_file(&*cdn, u, &source_file, &callback)
            })?;
            if let Some(fence) = fence {
                state = self.resume_media_state(account, id, &fence)?;
            }
            match readback {
                Readback::Whole(sha256) => verified.push(sha256),
                Readback::FirstRange => first_range_only = true,
            }
        }
        drop(source_file);
        if let Some(receipt) = &plan.uploaded_image {
            for variant in receipt.variants_for_verification() {
                let downloaded = cdn.download(&variant.descriptor, &callback)?;
                ensure!(
                    downloaded.sha256 == variant.sha256,
                    "media_integrity_failed"
                );
                wechat_protocol::media::inspect_image(&downloaded.bytes)?;
                verified.push(downloaded.sha256);
            }
        }
        if let Some(u) = &plan.uploaded_video {
            for variant in [&u.video, &u.thumbnail]
                .into_iter()
                .chain(u.original.as_ref())
            {
                let route = (variant.descriptor.quality == MediaQuality::Video
                    && variant
                        .descriptor
                        .expected_bytes
                        .is_some_and(|length| length > 25 * 1024 * 1024))
                .then_some(LargeCdnRoute::VideoDownload);
                let download_cdn = self
                    .account_upstream(account)?
                    .media_transport_route(&mut state, route)?;
                self.save_state(account, &state)?;
                let fence = self.media_authorization_fence(account)?;
                let downloaded = cdn_transfer(permit.as_deref_mut(), self, account, || {
                    download_cdn.download_to(&variant.descriptor, &callback, &mut std::io::sink())
                })?;
                state = self.resume_media_state(account, id, &fence)?;
                ensure!(
                    downloaded.sha256 == variant.sha256,
                    "media_integrity_failed"
                );
                verified.push(downloaded.sha256);
            }
        }
        let mut row = self.store.media_job(account, id)?;
        row.data["result"]["uploadReadbackVerified"] = true.into();
        row.data["result"]["verifiedSha256"] = verified.into();
        if first_range_only {
            row.data["result"]["uploadReadbackScope"] = "first_range".into();
        }
        self.store.save_media_job(account, &row)?;
        self.phase_media(account, id, "submitting")?;
        let body = match plan.request.kind {
            MediaKind::File => MediaBody::File {
                upload: plan.uploaded_file.as_ref().unwrap(),
                reservation: plan.reservation.as_ref(),
            },
            MediaKind::Image => MediaBody::Image(&plan.uploaded_image.as_ref().unwrap().uploaded),
            MediaKind::Video => MediaBody::Video {
                upload: plan.uploaded_video.as_ref().unwrap(),
                seconds: plan
                    .request
                    .play_seconds
                    .filter(|s| *s > 0)
                    .context("video_duration_required")?,
            },
            _ => bail!("unsupported_media_send"),
        };
        let result = self.account_upstream(account)?.submit_media(
            &mut state,
            MediaSubmission {
                destination: &plan.request.thread_id,
                client_id: &plan.client_id,
                created_at: plan.created_at,
                body,
            },
        );
        match result {
            Ok(receipt) => {
                self.finish_media_send(account, id, receipt)?;
                self.save_state(account, &state)
            }
            Err(error) => {
                let _ = self.save_state(account, &state);
                Err(error)
            }
        }
    }
    /// A completed upload can only pass through readback and its first final
    /// submission. This path has no reservation or upload transport callbacks.
    fn perform_reused_file_send(
        &self,
        account: &str,
        id: &str,
        plan: &SendPlan,
        source: (&OwnedMediaSource, &str),
        readback: impl FnOnce(&UploadedMedia, &mut wechat_protocol::AccountState) -> Result<Readback>,
        submit: impl FnOnce(
            &SendPlan,
            &mut wechat_protocol::AccountState,
        ) -> Result<wechat_protocol::media_send::MediaSendResult>,
    ) -> Result<()> {
        let row = self.active_media_job(account, id)?;
        ensure!(
            row.kind == "send"
                && row.state == "running"
                && row.phase == "readback"
                && row.attempts <= 3
                && no_final_media_submission(&row),
            "completed_upload_retry_not_admitted"
        );
        validate_completed_upload_plan(plan, source.0, Some(source.1))?;
        let mode = plan
            .reuse_completed_upload
            .as_ref()
            .context("completed_upload_retry_not_admitted")?;
        let mut state = self.resume_media_state(account, id, &mode.authorization)?;
        let uploaded = plan.uploaded_file.as_ref().unwrap();
        let verified = readback(uploaded, &mut state)?;
        if let Readback::Whole(sha256) = &verified {
            ensure!(*sha256 == uploaded.sha256, "media_integrity_failed");
        }
        // Re-read current accepted cookies and check cancellation/logout before
        // crossing the journalled first business-submission boundary.
        state = self.resume_media_state(account, id, &mode.authorization)?;
        let mut row = self.store.media_job(account, id)?;
        row.data["result"]["uploadReadbackVerified"] = true.into();
        match verified {
            Readback::Whole(sha256) => row.data["result"]["verifiedSha256"] = json!([sha256]),
            Readback::FirstRange => {
                row.data["result"]["verifiedSha256"] = json!([]);
                row.data["result"]["uploadReadbackScope"] = "first_range".into();
            }
        }
        self.store.save_media_job(account, &row)?;
        self.phase_media(account, id, "submitting")?;
        match submit(plan, &mut state) {
            Ok(receipt) => {
                self.finish_media_send(account, id, receipt)?;
                self.save_state(account, &state)
            }
            Err(error) => {
                let _ = self.save_state(account, &state);
                Err(error)
            }
        }
    }
    fn finish_media_send(
        &self,
        account: &str,
        id: &str,
        receipt: wechat_protocol::media_send::MediaSendResult,
    ) -> Result<()> {
        let mut row = self.store.media_job(account, id)?;
        row.state = match receipt.status {
            wechat_protocol::media_send::SendStatus::ServerAccepted => "accepted",
            wechat_protocol::media_send::SendStatus::Rejected => "failed",
            wechat_protocol::media_send::SendStatus::NeedsReview => "needs_review",
        }
        .into();
        row.phase = "completed".into();
        row.retryable = false;
        row.data["serverMessageId"] = receipt.server_message_id.clone().into();
        row.data["result"]["nativeReceipt"] = serde_json::to_value(receipt)?;
        self.store.save_media_job(account, &row)?;
        if row.state == "accepted" && self.project_media_send_receipts(account, id).is_err() {
            let mut row = self.store.media_job(account, id)?;
            row.data["result"]["profileProjection"] = "pending".into();
            self.store.save_media_job(account, &row)?;
        }
        Ok(())
    }
}
impl Core {
    #[expect(clippy::too_many_lines)]
    fn project_media_send_receipts(&self, account: &str, id: &str) -> Result<()> {
        let row = self.store.media_job(account, id)?;
        let plan: SendPlan = serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("media-job:{id}"),
            &row.payload,
        )?)?;
        let own = self
            .profile_username(account)?
            .context("profile_identity_unavailable")?;
        let mut message_ids = vec![];
        let mut official_media_writeback = if plan.request.kind == MediaKind::Voice {
            "complete"
        } else {
            "unsupported"
        };
        let mut unknown = row.state == "needs_review";
        if plan.request.kind == MediaKind::Voice {
            for (index, part) in plan.voice.iter().enumerate() {
                if matches!(part.status.as_str(), "needs_review" | "submitting") {
                    unknown = true;
                }
                if part.status != "accepted" {
                    continue;
                }
                let server = part
                    .server_id
                    .as_deref()
                    .context("accepted_voice_identity_missing")?;
                let content = wechat_protocol::media_send::local_voice_xml(
                    part.encoded.len(),
                    part.duration_ms,
                )?;
                let receipt = format!("media-projection:{id}:{index}");
                let source = self.project_accepted_media(
                    account,
                    &plan.request.thread_id,
                    34,
                    &content,
                    "",
                    plan.created_at as u64,
                    server,
                    &receipt,
                )?;
                let options = self.write_options(account, &receipt)?;
                let (location, keys) = self.profile_location_keys(account)?;
                wechat_profile::cache_voice_projection(
                    &location,
                    &keys,
                    &source,
                    &plan.request.thread_id,
                    &part.encoded,
                    &options,
                )?;
                let message_id = crate::message_id(&source)?;
                for asset in self.media_assets(account, &message_id)? {
                    let (bytes, mime) = if asset.variant == MediaVariant::Encoded {
                        (part.encoded.clone(), "audio/silk")
                    } else {
                        (
                            wechat_protocol::silk::wav(&wechat_protocol::silk::decode(
                                &part.encoded,
                            )?)?,
                            "audio/wav",
                        )
                    };
                    let mut cached = self.cache_asset(
                        account,
                        &asset.id,
                        &bytes,
                        mime,
                        Some(asset.variant),
                        None,
                    )?;
                    cached.official_writeback = "complete".into();
                    self.store.save_media_asset(
                        account,
                        &asset.id,
                        &serde_json::to_value(&cached)?,
                        None,
                    )?;
                    let _ = self.release_to_profile(account, &cached, &bytes);
                }
                message_ids.push(message_id);
            }
        } else if row.state == "accepted" {
            let server = row.data["serverMessageId"]
                .as_str()
                .context("accepted_media_identity_missing")?;
            // Decrypted to a private file: a file or original video is written
            // to the profile and the encrypted cache from it in steps.
            let (source, source_file) = self.source_file(account, &plan.request.source_id)?;
            let (kind, content, summary) = match plan.request.kind {
                MediaKind::File => (
                    49,
                    wechat_protocol::media_send::local_file_xml_with_reservation(
                        &own,
                        plan.uploaded_file
                            .as_ref()
                            .context("uploaded_media_missing")?,
                        plan.reservation.as_ref(),
                    )?,
                    source.name.clone(),
                ),
                MediaKind::Image => (
                    3,
                    wechat_protocol::media_send::local_image_xml(
                        &plan
                            .uploaded_image
                            .as_ref()
                            .context("uploaded_media_missing")?
                            .uploaded,
                    )?,
                    String::new(),
                ),
                MediaKind::Video => (
                    43,
                    wechat_protocol::media_send::local_video_xml(
                        plan.uploaded_video
                            .as_ref()
                            .context("uploaded_media_missing")?,
                        plan.request
                            .play_seconds
                            .context("video_duration_required")?,
                    )?,
                    String::new(),
                ),
                _ => bail!("unsupported_media_projection"),
            };
            let target = self.project_accepted_media(
                account,
                &plan.request.thread_id,
                kind,
                &content,
                &summary,
                plan.created_at as u64,
                server,
                &format!("media-projection:{id}"),
            )?;
            let message_id = crate::message_id(&target)?;
            let image_bytes = if plan.request.kind == MediaKind::Image {
                let standard = plan
                    .request
                    .standard_source_id
                    .as_ref()
                    .map(|id| self.source_bytes(account, id).map(|v| v.1))
                    .transpose()?;
                let thumbnail = plan
                    .request
                    .thumbnail_source_id
                    .as_ref()
                    .map(|id| self.source_bytes(account, id).map(|v| v.1))
                    .transpose()?;
                // Regenerate the exact bytes recorded by the uploaded image, including older jobs.
                let bytes = source_file.read_bounded(MediaKind::Image.max_source_bytes())?;
                Some(image_variants(
                    &bytes,
                    standard,
                    thumbnail,
                    plan.image_variant_sizing,
                    plan.request.image_quality.unwrap_or_default(),
                )?)
            } else {
                None
            };
            for asset in self.media_assets(account, &message_id)? {
                // `None` stands for the source file itself.
                let (raw, expected, mime): (Option<std::borrow::Cow<'_, [u8]>>, String, &str) =
                    match plan.request.kind {
                        MediaKind::Image => {
                            let variants = image_bytes.as_ref().unwrap();
                            let uploaded = &plan.uploaded_image.as_ref().unwrap().uploaded;
                            match asset.variant {
                                MediaVariant::Original => (
                                    Some(variants.0.clone().into()),
                                    uploaded
                                        .original
                                        .as_ref()
                                        .context("uploaded_image_original_missing")?
                                        .sha256
                                        .clone(),
                                    "image/jpeg",
                                ),
                                MediaVariant::Standard => (
                                    Some(variants.1.clone().into()),
                                    uploaded.standard.sha256.clone(),
                                    "image/jpeg",
                                ),
                                MediaVariant::Thumbnail => (
                                    Some(variants.2.clone().into()),
                                    uploaded.thumbnail.sha256.clone(),
                                    "image/jpeg",
                                ),
                                _ => continue,
                            }
                        }
                        MediaKind::File => (
                            None,
                            plan.uploaded_file.as_ref().unwrap().sha256.clone(),
                            "application/octet-stream",
                        ),
                        MediaKind::Video => {
                            let uploaded = plan.uploaded_video.as_ref().unwrap();
                            if asset.variant == MediaVariant::Thumbnail {
                                let raw = if let Some(id) = plan
                                    .request
                                    .thumbnail_source_id
                                    .as_ref()
                                    .or(plan.prepared_video_thumbnail_source_id.as_ref())
                                {
                                    self.source_bytes(account, id)?.1
                                } else {
                                    // Compatibility for a pre-thumbnail-checkpoint job:
                                    // accept regenerated bytes only on exact saved SHA.
                                    video_thumbnail_file(&source_file, || Ok(()))?
                                };
                                (
                                    Some(raw.into()),
                                    uploaded.thumbnail.sha256.clone(),
                                    "image/jpeg",
                                )
                            } else if asset.variant == MediaVariant::Normal {
                                (
                                    if let Some(source_id) = &plan.prepared_video_source_id {
                                        Some(self.source_bytes(account, source_id)?.1.into())
                                    } else {
                                        ensure!(
                                            plan.request.video_quality.is_none(),
                                            "video_preparation_missing"
                                        );
                                        None
                                    },
                                    uploaded.video.sha256.clone(),
                                    "video/mp4",
                                )
                            } else if asset.variant == MediaVariant::Original {
                                let original = uploaded
                                    .original
                                    .as_ref()
                                    .context("uploaded_media_missing")?;
                                (
                                    None,
                                    original.sha256.clone(),
                                    source_file.video_container()?,
                                )
                            } else {
                                continue;
                            }
                        }
                        _ => continue,
                    };
                let payload = match &raw {
                    Some(bytes) => Payload::Bytes(bytes),
                    None => Payload::File(&source_file),
                };
                ensure!(payload.sha256() == expected, "media_integrity_failed");
                let status = match (plan.request.kind, payload.bytes()) {
                    (MediaKind::Image, Some(bytes)) => {
                        self.project_received_image(account, id, &asset, bytes)
                    }
                    (MediaKind::File | MediaKind::Video, _) => {
                        self.project_received_hardlink_payload(account, id, &asset, payload)
                    }
                    _ => "unsupported",
                };
                if status != "complete" || official_media_writeback == "unsupported" {
                    official_media_writeback = status;
                }
                let mut cached = self.cache_asset_payload(
                    account,
                    &asset.id,
                    payload,
                    mime,
                    Some(asset.variant),
                    None,
                )?;
                cached.official_writeback = status.into();
                self.store.save_media_asset(
                    account,
                    &asset.id,
                    &serde_json::to_value(&cached)?,
                    None,
                )?;
                let _ = self.release_to_profile_payload(account, &cached, payload);
            }
            message_ids.push(message_id);
        }
        let mut row = self.store.media_job(account, id)?;
        row.data["result"]["profileProjection"] = if unknown {
            "unknown"
        } else if message_ids.is_empty() {
            "not_applicable"
        } else {
            "complete"
        }
        .into();
        row.data["result"]["messageIds"] = message_ids.into();
        row.data["result"]["officialMediaWriteback"] = official_media_writeback.into();
        self.store.save_media_job(account, &row)?;
        Ok(())
    }

    pub(crate) fn repair_media_job_projection(
        &self,
        account: &str,
        id: &str,
    ) -> Result<Option<String>> {
        let extract = |job: &crate::MediaJob| -> Option<String> {
            job.result["messageIds"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|v| v.as_str())
                .or_else(|| job.result["messageId"].as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let job = self.media_job(account, id)?;
        if let Some(msg_id) = extract(&job) {
            return Ok(Some(msg_id));
        }
        if job.kind == "sticker_send" {
            let _ = self.repair_sticker_send(account, id);
        } else if job.state == "accepted" {
            let _ = self.project_media_send_receipts(account, id);
        }
        let refreshed = self.media_job(account, id)?;
        Ok(extract(&refreshed))
    }
}
fn hex_string(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn image_variants(
    bytes: &[u8],
    standard: Option<Vec<u8>>,
    thumbnail: Option<Vec<u8>>,
    sizing: ImageVariantSizing,
    quality: ImageSendQuality,
) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let decoded = decode_send_image(bytes)?;
    let (original, original_image) = match quality {
        ImageSendQuality::Original => {
            let original = original_image_variant(bytes, &decoded)?;
            // The previews come from the decoded source, which a large photo has
            // already reduced, and are drawn upright because the unchanged
            // original keeps its EXIF orientation.
            let mut upright = decoded;
            upright.apply_orientation(source_orientation(bytes));
            (original, upright)
        }
        ImageSendQuality::Standard => {
            let original = if bytes.len() <= 65520
                && image::guess_format(bytes)? == image::ImageFormat::Jpeg
                && wechat_protocol::media::inspect_image(bytes).is_ok()
            {
                bytes.to_vec()
            } else {
                fit_jpeg(&decoded, 1280, 65520, sizing)?
            };
            let original_image = image::load_from_memory(&original)?;
            (original, original_image)
        }
    };
    let supplied_jpeg = |raw: Vec<u8>| -> Result<Vec<u8>> {
        ensure!(
            raw.len() <= 65520 && image::guess_format(&raw)? == image::ImageFormat::Jpeg,
            "unsupported_image_variant"
        );
        wechat_protocol::media::inspect_image(&raw)?;
        Ok(raw)
    };
    let standard = match standard {
        Some(s) => supplied_jpeg(s)?,
        None => fit_jpeg(&original_image, 640, 65520, sizing)?,
    };
    let standard_image = image::load_from_memory(&standard)?;
    let thumbnail = match thumbnail {
        Some(s) => supplied_jpeg(s)?,
        None => fit_jpeg(&standard_image, 160, 65520, sizing)?,
    };
    Ok((original, standard, thumbnail))
}

/// The original copy of an `original` image send. A JPEG source is sent
/// unchanged, whatever its resolution. Another format has no JPEG to keep, so
/// it is converted once at its full resolution.
fn original_image_variant(bytes: &[u8], decoded: &image::DynamicImage) -> Result<Vec<u8>> {
    if image::guess_format(bytes)? == image::ImageFormat::Jpeg {
        return Ok(bytes.to_vec());
    }
    let pixels = decoded.to_rgb8();
    for quality in [95, 90, 85, 75] {
        let mut out = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&pixels)?;
        if out.len() <= wechat_protocol::media::MAX_NATIVE_UPLOAD_BYTES {
            return Ok(out);
        }
    }
    bail!("unsupported_image_size")
}
/// EXIF orientation of the source, or upright when it records none.
fn source_orientation(bytes: &[u8]) -> image::metadata::Orientation {
    use image::ImageDecoder;
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_decoder().ok())
        .and_then(|mut decoder| decoder.orientation().ok())
        .unwrap_or(image::metadata::Orientation::NoTransforms)
}
fn image_decode_error(error: image::ImageError) -> anyhow::Error {
    anyhow::anyhow!(match error {
        image::ImageError::Limits(_) => "image_decode_limit",
        image::ImageError::Unsupported(_) => "unsupported_media",
        _ => "image_decode_failed",
    })
}

fn decode_send_image(bytes: &[u8]) -> Result<image::DynamicImage> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_ORDINARY_SOURCE_BYTES,
        "source_size_limit"
    );
    let format = image::guess_format(bytes).map_err(image_decode_error)?;
    let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(image_decode_error)?;
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        width > 0 && height > 0 && width <= 8192 && height <= 8192,
        "image_decode_limit"
    );
    if format == image::ImageFormat::Jpeg && pixels > 16_777_216 {
        // Bound source/coefficient work separately from the reduced pixel buffer.
        // JPEG IDCT scaling avoids allocating a full 50 MP RGB image just to
        // resize it to the existing 1280-pixel send representation.
        ensure!(pixels <= 64_000_000, "image_decode_limit");
        return decode_large_send_jpeg(bytes);
    }
    ensure!(pixels <= 16_777_216, "image_decode_limit");
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(image_decode_error)
}

fn decode_large_send_jpeg(bytes: &[u8]) -> Result<image::DynamicImage> {
    use jpeg_decoder::PixelFormat;

    let failure = |_| anyhow::anyhow!("image_decode_failed");
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_max_decoding_buffer_size(128 * 1024 * 1024);
    decoder.read_info().map_err(failure)?;
    let info = decoder.info().context("image_decode_failed")?;
    ensure!(
        matches!(info.pixel_format, PixelFormat::L8 | PixelFormat::RGB24),
        "unsupported_media"
    );
    let (width, height) = decoder.scale(1280, 1280).map_err(failure)?;
    let (width, height) = (u32::from(width), u32::from(height));
    ensure!(
        u64::from(width) * u64::from(height) <= 16_777_216,
        "image_decode_limit"
    );
    let pixels = decoder.decode().map_err(failure)?;
    match info.pixel_format {
        PixelFormat::L8 => {
            image::GrayImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageLuma8)
        }
        PixelFormat::RGB24 => {
            image::RgbImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageRgb8)
        }
        _ => unreachable!(),
    }
    .context("image_decode_failed")
}
fn fit_jpeg(
    image: &image::DynamicImage,
    max_edge: u32,
    max_bytes: usize,
    sizing: ImageVariantSizing,
) -> Result<Vec<u8>> {
    let input_edge = match sizing {
        ImageVariantSizing::Legacy => u32::MAX,
        ImageVariantSizing::DownscaleOnly => image.width().max(image.height()),
    };
    for edge in [max_edge, max_edge / 2, max_edge / 4, max_edge / 8] {
        let edge = edge.max(1).min(input_edge);
        let resized = image.thumbnail(edge, edge).to_rgb8();
        for quality in [85, 70, 55, 40] {
            let mut bytes = vec![];
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
                .encode_image(&resized)?;
            if bytes.len() <= max_bytes {
                return Ok(bytes);
            }
        }
    }
    bail!("unsupported_image_size")
}
fn run_ffmpeg(
    input: &[u8],
    output: &str,
    input_formats: &str,
    options: &[&str],
    cancelled: impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    use std::io::Write;
    let dir = wechat_platform::private_tempdir("wechat-media-")?;
    let input_path = dir.path().join("input.bin");
    let mut f = wechat_platform::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&input_path)?;
    f.write_all(input)?;
    drop(f);
    run_ffmpeg_file(&input_path, output, input_formats, options, cancelled)
}
/// [`run_ffmpeg`] for an input already in a private file.
fn run_ffmpeg_file(
    input_path: &std::path::Path,
    output: &str,
    input_formats: &str,
    options: &[&str],
    mut cancelled: impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    use std::process::{Command, Stdio};
    let dir = wechat_platform::private_tempdir("wechat-media-")?;
    let output_path = dir.path().join(output);
    let mut command = Command::new("ffmpeg");
    command.args([
        "-v",
        "error",
        "-nostdin",
        "-y",
        "-protocol_whitelist",
        if input_formats == "mov" {
            "file"
        } else {
            "file,pipe"
        },
        "-format_whitelist",
        input_formats,
        "-threads",
        "1",
    ]);
    if input_formats == "mov" {
        command.args([
            "-max_alloc",
            "67108864",
            "-enable_drefs",
            "0",
            "-use_absolute_path",
            "0",
        ]);
    }
    command
        .arg("-i")
        .arg(input_path)
        .args(options)
        .args(["-fs", "33554432"])
        .arg(&output_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|_| anyhow::anyhow!("media_encoder_unavailable"))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        if let Err(e) = cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "media_encoder_failed");
            break;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("media_encoder_timeout");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let metadata = std::fs::metadata(&output_path)?;
    ensure!(
        metadata.len() > 0 && metadata.len() <= 32 * 1024 * 1024,
        "media_encoder_output_limit"
    );
    Ok(std::fs::read(output_path)?)
}
/// Narrow RIFF/WAVE fast path: one PCM16 mono16kHz data chunk, with bounded
/// unknown chunks and checked RIFF padding. Other valid formats use FFmpeg.
fn pcm16k_wav(bytes: &[u8]) -> Result<Option<Vec<i16>>> {
    if bytes.len() < 12 || bytes[..4] != *b"RIFF" || bytes[8..12] != *b"WAVE" {
        return Ok(None);
    }
    let declared = u32::from_le_bytes(bytes[4..8].try_into()?) as usize;
    ensure!(
        declared.checked_add(8) == Some(bytes.len()),
        "media_audio_invalid"
    );
    let mut at = 12usize;
    let mut format = None;
    let mut data = None;
    let mut chunks = 0;
    while at < bytes.len() {
        chunks += 1;
        ensure!(
            chunks <= 1024 && bytes.len() - at >= 8,
            "media_audio_invalid"
        );
        let kind = &bytes[at..at + 4];
        let length = u32::from_le_bytes(bytes[at + 4..at + 8].try_into()?) as usize;
        at += 8;
        let end = at.checked_add(length).context("media_audio_invalid")?;
        ensure!(end <= bytes.len(), "media_audio_invalid");
        if kind == b"fmt " {
            ensure!(format.is_none() && length >= 16, "media_audio_invalid");
            let raw = &bytes[at..end];
            let u16_at = |offset| u16::from_le_bytes([raw[offset], raw[offset + 1]]);
            let u32_at = |offset| u32::from_le_bytes(raw[offset..offset + 4].try_into().unwrap());
            let supported = u16_at(0) == 1
                && u16_at(2) == 1
                && u32_at(4) == 16000
                && u32_at(8) == 32000
                && u16_at(12) == 2
                && u16_at(14) == 16
                && (length == 16 || (length == 18 && u16_at(16) == 0));
            format = Some(supported);
        } else if kind == b"data" {
            ensure!(data.is_none(), "media_audio_invalid");
            data = Some(&bytes[at..end]);
        }
        at = end.checked_add(length & 1).context("media_audio_invalid")?;
        ensure!(at <= bytes.len(), "media_audio_invalid");
    }
    let supported = format.context("media_audio_invalid")?;
    let raw = data.context("media_audio_invalid")?;
    if !supported {
        return Ok(None);
    }
    ensure!(
        !raw.is_empty() && raw.len().is_multiple_of(2) && raw.len() <= 300 * 16000 * 2,
        "voice_duration_limit"
    );
    Ok(Some(
        raw.chunks_exact(2)
            .map(|v| i16::from_le_bytes([v[0], v[1]]))
            .collect(),
    ))
}
/// Samples per voice note: audio up to the official 60-second limit stays one
/// note; longer audio uses the fewest notes of equal length, so a clip slightly
/// over a multiple of 60 seconds does not end with a near-empty note.
fn voice_note_samples(total: usize) -> usize {
    let notes = total.div_ceil(wechat_protocol::silk::MAX_SAMPLES).max(1);
    total.div_ceil(notes).max(1)
}
fn audio_pcm(bytes: &[u8], cancelled: impl FnMut() -> Result<()>) -> Result<Vec<i16>> {
    if wechat_protocol::silk::validate_framing(bytes).is_ok() {
        return wechat_protocol::silk::decode(bytes);
    }
    if let Some(pcm) = pcm16k_wav(bytes)? {
        return Ok(pcm);
    }
    let raw = run_ffmpeg(
        bytes,
        "audio.pcm",
        "wav,mp3,flac,ogg,aac,mov,matroska,webm,caf,amr",
        &[
            "-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-t", "301",
        ],
        cancelled,
    )?;
    ensure!(
        raw.len() % 2 == 0 && raw.len() <= 300 * 16000 * 2,
        "voice_duration_limit"
    );
    Ok(raw
        .chunks_exact(2)
        .map(|s| i16::from_le_bytes([s[0], s[1]]))
        .collect())
}
#[cfg(test)]
fn video_duration(input: &[u8], mut cancelled: impl FnMut() -> Result<()>) -> Result<u32> {
    use std::io::Write;
    cancelled()?;
    wechat_media::inspect_video_container(input)?;
    let dir = wechat_platform::private_tempdir("wechat-media-")?;
    let input_path = dir.path().join("input.bin");
    let mut source = wechat_platform::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&input_path)?;
    source.write_all(input)?;
    drop(source);
    probe_duration(&input_path, cancelled)
}
/// The duration of a video in a private file, which FFprobe reads directly.
fn video_duration_file(
    source: &PlainFile,
    mut cancelled: impl FnMut() -> Result<()>,
) -> Result<u32> {
    cancelled()?;
    source.video_container()?;
    probe_duration(&source.path, cancelled)
}
fn probe_duration(
    input_path: &std::path::Path,
    mut cancelled: impl FnMut() -> Result<()>,
) -> Result<u32> {
    use std::process::{Command, Stdio};
    let dir = wechat_platform::private_tempdir("wechat-media-")?;
    let result_path = dir.path().join("probe.json");
    let result = wechat_platform::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&result_path)?;
    let mut child = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-max_alloc",
            "67108864",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov",
            "-enable_drefs",
            "0",
            "-use_absolute_path",
            "0",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
        ])
        .arg(input_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(result))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| anyhow::anyhow!("media_encoder_unavailable"))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Err(error) = cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        if std::fs::metadata(&result_path)?.len() > 65536 {
            let _ = child.kill();
            let _ = child.wait();
            bail!("media_probe_output_limit");
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                ensure!(status.success(), "media_probe_failed");
                break;
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("media_encoder_timeout");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let bytes = std::fs::read(result_path)?;
    ensure!(bytes.len() <= 65536, "media_probe_output_limit");
    let result: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("media_probe_failed"))?;
    let duration = result["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .context("video_duration_required")?;
    ensure!(
        duration.is_finite() && duration > 0.0 && duration <= 3600.0,
        "video_duration_limit"
    );
    Ok(duration.ceil() as u32)
}
const VIDEO_THUMBNAIL_OPTIONS: &[&str] = &[
    "-frames:v",
    "1",
    "-vf",
    "scale=240:240:force_original_aspect_ratio=decrease",
    "-q:v",
    "5",
];
fn video_thumbnail(bytes: &[u8], cancelled: impl FnMut() -> Result<()>) -> Result<Vec<u8>> {
    wechat_media::inspect_video_container(bytes)?;
    let jpeg = run_ffmpeg(
        bytes,
        "thumb.jpg",
        "mov",
        VIDEO_THUMBNAIL_OPTIONS,
        cancelled,
    )?;
    wechat_protocol::media::inspect_image(&jpeg)?;
    Ok(jpeg)
}
/// [`video_thumbnail`] for a video in a private file.
fn video_thumbnail_file(
    source: &PlainFile,
    cancelled: impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    source.video_container()?;
    let jpeg = run_ffmpeg_file(
        &source.path,
        "thumb.jpg",
        "mov",
        VIDEO_THUMBNAIL_OPTIONS,
        cancelled,
    )?;
    wechat_protocol::media::inspect_image(&jpeg)?;
    Ok(jpeg)
}

#[cfg(test)]
#[path = "media_concurrency_tests.rs"]
mod concurrency_tests;
#[cfg(test)]
#[path = "media_plan_compaction_tests.rs"]
mod plan_compaction_tests;
#[cfg(test)]
#[path = "media_storage_tests.rs"]
mod storage_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persisted_cdn_download_diagnostics_ignore_response_context_and_preserve_reason() {
        use wechat_protocol::media::{
            LargeFileDownloadControl as Control, LargeFileDownloadError as Failure,
        };
        for (index, failure, expected) in [
            (0, Failure::UnknownField, json!({"kind":"unknown_field"})),
            (
                1,
                Failure::FixedControlMismatch {
                    control: Control::Version,
                    actual: 1,
                },
                json!({"kind":"fixed_control_mismatch","field":"ver","actual":1}),
            ),
        ] {
            let (_dir, core) = test_core();
            let id = format!("diagnostic-{index}");
            plan_job(&core, &id, &file_plan());
            let mut row = core.store.media_job("one", &id).unwrap();
            row.phase = "readback".into();
            let payload = row.payload.clone();
            core.store.save_media_job("one", &row).unwrap();
            let secret = "private raw body route file-id auth-key value";
            let error = anyhow::Error::new(failure).context(secret);
            core.record_media_failure_diagnostics("one", &id, &error)
                .unwrap();
            core.fail_media_job("one", &id, &classify_error(&error))
                .unwrap();
            let saved = core.store.media_job("one", &id).unwrap();
            assert_eq!(saved.data["result"]["cdnDownloadFailure"], expected);
            assert_eq!(saved.error_code.as_deref(), Some("unsupported_media"));
            assert_eq!(saved.state, "unsupported");
            assert!(!saved.retryable);
            assert_eq!(saved.payload, payload);
            assert!(!serde_json::to_string(&saved.data).unwrap().contains(secret));
            assert!(
                !serde_json::to_string(&core.store.events("one", 0, 100).unwrap())
                    .unwrap()
                    .contains(secret)
            );
        }
        assert!(cdn_download_failure(&anyhow::anyhow!(
            "Unsupported large-file download response field with private details"
        ))
        .is_none());
    }
    #[test]
    fn video_representation_mismatch_is_an_integrity_failure_with_a_typed_diagnostic() {
        use wechat_protocol::media::{SourceEvidence, VideoRepresentationMismatch};
        let (_dir, core) = test_core();
        let (row, created) = core
            .store
            .create_media_job(
                "one",
                "video-mismatch",
                "download:asset-video",
                &digest(b"asset-video"),
                "download",
                &json!({"assetId":"asset-video","completedBytes":0}),
                b"",
            )
            .unwrap();
        assert!(created);
        let mut row = row;
        row.state = "running".into();
        row.phase = "downloading".into();
        core.store.save_media_job("one", &row).unwrap();
        let mismatch = VideoRepresentationMismatch {
            advertised_bytes: Some(9_390_687),
            delivered_bytes: 15_272_939,
            advertised_digest_matches: Some(false),
            substituted_filetype: Some(4),
            istrans: None,
            videoformat: Some(1),
            rawfilesize: Some(SourceEvidence {
                matches_advertised: false,
                matches_delivered: true,
            }),
            rawfilemd5: None,
        };
        let secret = "private raw body route file-id auth-key value";
        let error = anyhow::Error::new(mismatch).context(secret);
        assert_eq!(classify_error(&error), "media_integrity_failed");
        core.record_media_failure_diagnostics("one", "video-mismatch", &error)
            .unwrap();
        core.fail_media_job("one", "video-mismatch", &classify_error(&error))
            .unwrap();
        let saved = core.store.media_job("one", "video-mismatch").unwrap();
        assert_eq!(
            saved.data["result"]["cdnDownloadFailure"],
            json!({
                "kind": "video_representation_mismatch",
                "advertisedBytes": 9_390_687,
                "deliveredBytes": 15_272_939,
                "advertisedDigestMatches": false,
                "substituteftype": 4,
                "istrans": null,
                "videoformat": 1,
                "rawfilesize": {"matchesAdvertised": false, "matchesDelivered": true},
                "rawfilemd5": null,
            })
        );
        assert_eq!(saved.error_code.as_deref(), Some("media_integrity_failed"));
        assert_eq!(saved.state, "failed");
        assert!(!saved.retryable);
        assert!(!serde_json::to_string(&saved.data).unwrap().contains(secret));
        let public = public_job("one", &saved);
        assert_eq!(public.reason.as_deref(), Some("media_integrity_failed"));
    }
    #[test]
    fn advertised_size_and_checksum_mismatches_share_the_integrity_code() {
        for message in [
            "Advertised media size mismatch",
            "Advertised media checksum mismatch",
            "Large-video download source size mismatch",
            "Large-file download source size mismatch",
            "CDN source checksum mismatch",
        ] {
            let error = anyhow::anyhow!(message).context("opaque wrapper");
            assert_eq!(
                classify_error(&error),
                "media_integrity_failed",
                "{message}"
            );
            assert!(cdn_download_failure(&error).is_none());
        }
        assert_eq!(
            classify_error(&anyhow::anyhow!("Inconsistent CDN range response")),
            "media_processing_failed"
        );
    }
    #[test]
    fn sticker_upload_validation_keeps_safe_diagnostic_codes() {
        for code in [
            "sticker_upload_rejected",
            "sticker_upload_item_rejected",
            "sticker_upload_reply_invalid",
            "sticker_upload_identity_mismatch",
            "sticker_upload_progress_invalid",
        ] {
            assert_eq!(
                classify_error(&anyhow::anyhow!(code).context("upload failed")),
                code
            );
        }
    }
    #[test]
    #[expect(clippy::too_many_lines)]
    fn saved_sticker_and_profile_errors_classify_and_record_safe_diagnostics() {
        for code in [
            "custom_stickers_rejected",
            "invalid_sticker_id",
            "invalid_sticker_cursor",
            "invalid_sticker_completion",
            "invalid_sticker_metadata",
            "sticker_cursor_limit",
            "sticker_metadata_limit",
            "invalid_sticker_ids",
            "sticker_receipt_limit",
            "sticker_list_invalid",
            "sticker_cursor_missing",
            "sticker_cursor_not_advancing",
            "sticker_page_limit",
            "unrequested_sticker_metadata",
            "sticker_pack_list_rejected",
            "sticker_pack_detail_rejected",
            "sticker_pack_acquisition_rejected",
            "sticker_send_rejected",
            "unsupported_sticker_source",
        ] {
            let err = anyhow::anyhow!(code).context("opaque wrapper");
            assert_eq!(classify_error(&err), code);
            assert_eq!(classified_chain_codes(&err), vec![code]);
        }

        let (_dir, core) = test_core();
        let make_job = |id: &str| {
            let (mut row, created) = core
                .store
                .create_media_job(
                    "one",
                    id,
                    &format!("saved:{id}"),
                    &digest(id.as_bytes()),
                    "sticker_saved",
                    &json!({
                        "serverAcceptance": "pending",
                        "profileWriteback": "pending",
                        "result": {
                            "serverAcceptance": "pending",
                            "profileWriteback": "pending"
                        }
                    }),
                    b"",
                )
                .unwrap();
            assert!(created);
            row.state = "running".into();
            row.phase = "preparing".into();
            core.store.save_media_job("one", &row).unwrap();
        };

        // 1. Sticker RPC rejection carries stage, numeric Ret, and exact reason without leaking text.
        make_job("saved-rpc");
        let secret = "https://private.invalid/token=secret";
        let rpc_err = anyhow::Error::new(StickerServiceRejected {
            stage: "custom_stickers",
            code: -1,
        })
        .context("custom_stickers_rejected")
        .context(secret);
        let reason = classify_error(&rpc_err);
        assert_eq!(reason, "custom_stickers_rejected");
        core.record_media_failure_diagnostics("one", "saved-rpc", &rpc_err)
            .unwrap();
        core.fail_media_job("one", "saved-rpc", &reason).unwrap();
        let saved = core.store.media_job("one", "saved-rpc").unwrap();
        assert_eq!(
            saved.error_code.as_deref(),
            Some("custom_stickers_rejected")
        );
        assert_eq!(saved.data["result"]["serviceStage"], "custom_stickers");
        assert_eq!(saved.data["result"]["serviceCode"], -1);
        assert_eq!(
            saved.data["result"]["failureCodes"],
            json!(["custom_stickers_rejected"])
        );
        assert!(!serde_json::to_string(&saved.data).unwrap().contains(secret));

        // 2. Session rejection (-13) on a sticker RPC still maps to auth_required,
        // and a post-submission rejected phase is never marked retryable.
        make_job("saved-rejected-auth");
        let mut rejected_row = core.store.media_job("one", "saved-rejected-auth").unwrap();
        rejected_row.phase = "rejected".into();
        core.store.save_media_job("one", &rejected_row).unwrap();
        let auth_err = anyhow::Error::new(StickerServiceRejected {
            stage: "custom_sticker_mutation",
            code: wechat_protocol::ServiceRejected::SESSION_REJECTED,
        })
        .context("custom_sticker_mutation_rejected");
        let auth_reason = classify_error(&auth_err);
        assert_eq!(auth_reason, "auth_required");
        core.record_media_failure_diagnostics("one", "saved-rejected-auth", &auth_err)
            .unwrap();
        core.fail_media_job("one", "saved-rejected-auth", &auth_reason)
            .unwrap();
        let failed_rejected = core.store.media_job("one", "saved-rejected-auth").unwrap();
        assert_eq!(failed_rejected.state, "failed");
        assert!(!failed_rejected.retryable);
        assert_eq!(failed_rejected.error_code.as_deref(), Some("auth_required"));
        assert_eq!(
            failed_rejected.data["result"]["serviceStage"],
            "custom_sticker_mutation"
        );
        assert_eq!(
            failed_rejected.data["result"]["serviceCode"],
            wechat_protocol::ServiceRejected::SESSION_REJECTED
        );

        // 3. ProfileError classifies to a fixed code and keeps only a validated relative database name.
        make_job("saved-profile");
        let profile_err = anyhow::Error::new(wechat_profile::ProfileError::KeyUnavailable(
            "emoticon/emoticon.db".into(),
        ))
        .context(secret);
        let reason = classify_error(&profile_err);
        assert_eq!(reason, "profile_key_unavailable");
        core.record_media_failure_diagnostics("one", "saved-profile", &profile_err)
            .unwrap();
        core.fail_media_job("one", "saved-profile", &reason)
            .unwrap();
        let saved = core.store.media_job("one", "saved-profile").unwrap();
        assert_eq!(saved.error_code.as_deref(), Some("profile_key_unavailable"));
        assert_eq!(
            saved.data["result"]["profileFailure"],
            json!({
                "code": "profile_key_unavailable",
                "database": "emoticon/emoticon.db"
            })
        );
        assert_eq!(
            saved.data["result"]["failureCodes"],
            json!(["profile_key_unavailable"])
        );
        assert!(!serde_json::to_string(&saved.data).unwrap().contains(secret));

        // 4. Unsafe paths, empty names, control chars, and OS I/O strings are stripped;
        // outer explicit codes take precedence.
        for unsafe_name in [
            "/Users/alice/private/emoticon.db",
            "",
            "emoticon/\nemoticon.db",
        ] {
            let unsafe_path_err = anyhow::Error::new(wechat_profile::ProfileError::DatabaseOpen(
                unsafe_name.into(),
            ));
            assert_eq!(
                profile_failure_diagnostic(&unsafe_path_err),
                Some(json!({ "code": "profile_database_open_failed" }))
            );
        }
        let io_err = anyhow::Error::new(wechat_profile::ProfileError::Io(std::io::Error::other(
            "/Users/alice/secret-path",
        )));
        assert_eq!(classify_error(&io_err), "profile_io_failed");
        assert_eq!(
            profile_failure_diagnostic(&io_err),
            Some(json!({ "code": "profile_io_failed" }))
        );
        let wrapped = anyhow::Error::new(wechat_profile::ProfileError::Database)
            .context("sticker_cache_unreadable");
        assert_eq!(classify_error(&wrapped), "sticker_cache_unreadable");
        assert_eq!(
            classified_chain_codes(&wrapped),
            vec!["sticker_cache_unreadable", "profile_database_failed"]
        );

        // 5. Unsupported profile schema/file/write variants keep job state "unsupported".
        make_job("saved-unsupported-schema");
        let schema_err = anyhow::Error::new(wechat_profile::ProfileError::UnsupportedSchema(
            "emoticon/emoticon.db".into(),
        ));
        let schema_reason = classify_error(&schema_err);
        assert_eq!(schema_reason, "profile_schema_unsupported");
        core.record_media_failure_diagnostics("one", "saved-unsupported-schema", &schema_err)
            .unwrap();
        core.fail_media_job("one", "saved-unsupported-schema", &schema_reason)
            .unwrap();
        let saved_schema = core
            .store
            .media_job("one", "saved-unsupported-schema")
            .unwrap();
        assert_eq!(saved_schema.state, "unsupported");
        assert_eq!(
            saved_schema.error_code.as_deref(),
            Some("profile_schema_unsupported")
        );
        assert_eq!(
            saved_schema.data["result"]["profileFailure"],
            json!({
                "code": "profile_schema_unsupported",
                "database": "emoticon/emoticon.db"
            })
        );
        assert_eq!(
            classify_error(&anyhow::Error::new(
                wechat_profile::ProfileError::UnsupportedFile
            )),
            "profile_file_unsupported"
        );
        assert_eq!(
            classify_error(&anyhow::Error::new(
                wechat_profile::ProfileError::WritesUnsupported
            )),
            "profile_writes_unsupported"
        );
    }
    // Large metadata with a tiny sealed fixture keeps admission tests from
    // allocating hundreds of MiB. Full worker source authentication is tested
    // separately; the readback/submit seam receives that authenticated proof.
    fn completed_retry_fixture(core: &Core, id: &str) -> (SendPlan, OwnedMediaSource) {
        core.save_state("one", &accepted_media_state()).unwrap();
        core.store
            .put_runtime("one", "desired", b"connected")
            .unwrap();
        core.store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let bytes = b"owned fixture";
        let source_id = format!("source-{id}");
        let payload = core
            .vault
            .seal_media("one", &format!("source:{source_id}"), bytes)
            .unwrap();
        core.store
            .create_media_source(
                "one",
                &source_id,
                "fixture.bin",
                "application/octet-stream",
                (MAX_ORDINARY_SOURCE_BYTES + 1) as u64,
                &digest(bytes),
                &payload,
            )
            .unwrap();
        let source = core.store.media_source_metadata("one", &source_id).unwrap();
        let mut plan = file_plan();
        plan.request.source_id = source_id;
        initialize_file_upload_ids(&mut plan, source.byte_length as usize).unwrap();
        plan.material = Some(UploadMaterial {
            key: vec![4; 16],
            file_key: "5".repeat(32),
            task_id: 17,
        });
        plan.reservation = Some(reservation());
        plan.uploaded_file = Some(UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: "synthetic-owned-object".into(),
                aes_key: vec![4; 16],
                quality: file_upload_quality(source.byte_length as usize),
                expected_bytes: Some(source.byte_length),
                expected_md5: Some(hex_string(&wechat_protocol::crypto::md5(bytes))),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: source.byte_length as u32,
            md5: hex_string(&wechat_protocol::crypto::md5(bytes)),
            sha256: source.sha256.clone(),
            file_name: source.name.clone(),
            width: None,
            height: None,
        });
        let payload = core
            .vault
            .seal(
                "one",
                &format!("media-job:{id}"),
                &serde_json::to_vec(&plan).unwrap(),
            )
            .unwrap();
        let hash = media_request_hash(
            &plan.request,
            &source.sha256,
            None,
            None,
            Some(&source.name),
        )
        .unwrap();
        core.store.create_media_job("one",id,&format!("send:{id}"),&hash,"send",
            &json!({"sourceId":source.id,"threadId":"filehelper","result":{"cdnDownloadFailure":{"kind":"unknown_field"}}}),&payload).unwrap();
        assert!(core.store.claim_media_job("one", id).unwrap());
        let mut row = core.store.media_job("one", id).unwrap();
        row.state = "unsupported".into();
        row.phase = "readback".into();
        row.error_code = Some("unsupported_media".into());
        core.store.save_media_job("one", &row).unwrap();
        (plan, source)
    }
    #[test]
    fn completed_upload_retry_admission_rejects_unsafe_or_changed_proof() {
        for case in [
            "needs_review",
            "unknown",
            "submitting",
            "server",
            "receipt",
            "message",
            "malformed_messages",
            "malformed_root",
            "malformed_result",
            "attempts",
            "missing_material",
            "missing_reservation",
            "changed_aes",
            "changed_source",
            "changed_md5",
            "missing_upload",
            "wrong_request",
            "malformed_client_id",
        ] {
            let (_dir, core) = test_core();
            let (mut plan, _source) = completed_retry_fixture(&core, "retry");
            let mut row = core.store.media_job("one", "retry").unwrap();
            match case {
                "needs_review" | "unknown" => row.state = case.into(),
                "submitting" => row.phase = "submitting".into(),
                "server" => row.data["serverMessageId"] = "123".into(),
                "receipt" => row.data["result"]["nativeReceipt"] = json!({"status":"needs_review"}),
                "message" => row.data["result"]["messageIds"] = json!(["local-message"]),
                "malformed_messages" => {
                    row.data["result"]["messageIds"] = json!({"unexpected":true})
                }
                "malformed_root" => row.data = json!(["unexpected"]),
                "malformed_result" => row.data["result"] = json!("unexpected"),
                "attempts" => {
                    // Attempts are immutable through save_media_job.
                    for _ in 0..2 {
                        let mut queued = core.store.media_job("one", "retry").unwrap();
                        queued.state = "queued".into();
                        core.store.save_media_job("one", &queued).unwrap();
                        assert!(core.store.claim_media_job("one", "retry").unwrap());
                    }
                }
                "missing_material" => plan.material = None,
                "missing_reservation" => plan.reservation = None,
                "changed_aes" => plan.material.as_mut().unwrap().key[0] ^= 1,
                "changed_source" => plan.uploaded_file.as_mut().unwrap().sha256 = "f".repeat(64),
                "changed_md5" => {
                    plan.uploaded_file.as_mut().unwrap().descriptor.expected_md5 =
                        Some("f".repeat(32))
                }
                "missing_upload" => plan.uploaded_file = None,
                "wrong_request" => plan.request.thread_id = "different_destination".into(),
                "malformed_client_id" => plan.client_id.push_str("_unknown"),
                _ => unreachable!(),
            }
            row.payload = core
                .vault
                .seal(
                    "one",
                    "media-job:retry",
                    &serde_json::to_vec(&plan).unwrap(),
                )
                .unwrap();
            core.store.save_media_job("one", &row).unwrap();
            assert!(
                core.queue_completed_upload_reuse("one", "retry").is_err(),
                "{case}"
            );
            assert_ne!(
                core.store.media_job("one", "retry").unwrap().state,
                "queued",
                "{case}"
            );
        }
    }
    #[test]
    fn completed_upload_retry_preserves_identity_and_diagnostic_and_binds_every_saved_input() {
        let (_dir, core) = test_core();
        let (original, source) = completed_retry_fixture(&core, "retry");
        assert!(core.retry_media_job("one", "retry").is_err());
        let queued = core.queue_completed_upload_reuse("one", "retry").unwrap();
        assert_eq!(queued.state, "queued");
        assert_eq!(queued.phase, "readback");
        assert_eq!(queued.attempts, 1);
        assert_eq!(
            queued.data["result"]["cdnDownloadFailure"]["kind"],
            "unknown_field"
        );
        assert_eq!(
            queued.data["result"]["completedUploadReuse"]["previousReason"],
            "unsupported_media"
        );
        assert!(core.queue_completed_upload_reuse("one", "retry").is_err());
        let saved = saved_plan(&core, "retry");
        assert_eq!(saved.client_id, original.client_id);
        assert_eq!(
            saved.file_upload_progress_id,
            original.file_upload_progress_id
        );
        assert_eq!(
            completed_upload_binding(&saved).unwrap(),
            completed_upload_binding(&original).unwrap()
        );
        for case in ["file_key", "task_id", "reservation", "client_id", "source"] {
            let mut altered = saved.clone();
            match case {
                "file_key" => altered.material.as_mut().unwrap().file_key = "6".repeat(32),
                "task_id" => altered.material.as_mut().unwrap().task_id += 1,
                "reservation" => altered.reservation.as_mut().unwrap().overwrite_newmsgid -= 1,
                "client_id" => altered.client_id.push('x'),
                "source" => altered.request.source_id.push('x'),
                _ => unreachable!(),
            }
            assert!(
                validate_completed_upload_plan(&altered, &source, None).is_err(),
                "{case}"
            );
        }
        // Even a valid AEAD record must authenticate the original byte count and
        // source hash before this queued mode can reach any network call.
        assert!(core.store.claim_media_job("one", "retry").unwrap());
        assert!(core
            .perform_media_send("one", "retry")
            .unwrap_err()
            .to_string()
            .contains("source_integrity_failed"));
        assert_eq!(
            core.store.media_job("one", "retry").unwrap().phase,
            "readback"
        );
    }
    #[test]
    fn completed_upload_worker_checks_saved_proof_and_login_before_readback() {
        use std::cell::Cell;
        for case in [
            "missing_material",
            "changed_reservation",
            "keys",
            "epoch",
            "logout",
        ] {
            let (_dir, core) = test_core();
            let (_original, source) = completed_retry_fixture(&core, "retry");
            core.queue_completed_upload_reuse("one", "retry").unwrap();
            assert!(core.store.claim_media_job("one", "retry").unwrap());
            let mut plan = saved_plan(&core, "retry");
            let md5 = plan.uploaded_file.as_ref().unwrap().md5.clone();
            match case {
                "missing_material" => plan.material = None,
                "changed_reservation" => plan.reservation.as_mut().unwrap().overwrite_newmsgid -= 1,
                "keys" => {
                    let mut state = core.account_state("one").unwrap();
                    state.request_key[0] ^= 1;
                    core.save_state("one", &state).unwrap();
                }
                "epoch" => core
                    .store
                    .put_runtime("one", "logout-epoch", b"new epoch")
                    .unwrap(),
                "logout" => core
                    .store
                    .put_runtime("one", "logged-out", b"logged out")
                    .unwrap(),
                _ => unreachable!(),
            }
            let readbacks = Cell::new(0);
            let submissions = Cell::new(0);
            let result = core.perform_reused_file_send(
                "one",
                "retry",
                &plan,
                (&source, &md5),
                |_, _| {
                    readbacks.set(readbacks.get() + 1);
                    Ok(Readback::Whole(source.sha256.clone()))
                },
                |_, _| {
                    submissions.set(submissions.get() + 1);
                    bail!("unexpected submission")
                },
            );
            assert!(result.is_err(), "{case}");
            assert_eq!(readbacks.get(), 0, "{case}");
            assert_eq!(submissions.get(), 0, "{case}");
            assert_eq!(
                core.store.media_job("one", "retry").unwrap().phase,
                "readback"
            );
        }
    }
    #[test]
    fn completed_upload_worker_requires_full_strict_readback_before_first_submission() {
        use std::cell::Cell;
        for case in [
            "verified", "range", "cookie", "unknown", "checksum", "cancel", "keys",
        ] {
            let (_dir, core) = test_core();
            let (_plan, source) = completed_retry_fixture(&core, "retry");
            core.queue_completed_upload_reuse("one", "retry").unwrap();
            assert!(core.store.claim_media_job("one", "retry").unwrap());
            let plan = saved_plan(&core, "retry");
            let binding = completed_upload_binding(&plan).unwrap();
            let readbacks = Cell::new(0);
            let submissions = Cell::new(0);
            let outcome = core.perform_reused_file_send(
                "one",
                "retry",
                &plan,
                (&source, &plan.uploaded_file.as_ref().unwrap().md5),
                |uploaded, _state| {
                    readbacks.set(readbacks.get() + 1);
                    if case == "unknown" {
                        return Err(anyhow::Error::new(
                            wechat_protocol::media::LargeFileDownloadError::UnknownField,
                        ));
                    }
                    if case == "checksum" {
                        return Ok(Readback::Whole("f".repeat(64)));
                    }
                    if case == "cookie" {
                        let mut state = core.account_state("one").unwrap();
                        state.cookie = vec![7, 8, 9];
                        core.save_state("one", &state).unwrap();
                    }
                    if case == "cancel" {
                        core.store.cancel_media_job("one", "retry").unwrap();
                    }
                    if case == "keys" {
                        let mut state = core.account_state("one").unwrap();
                        state.request_key[0] ^= 1;
                        core.save_state("one", &state).unwrap();
                    }
                    if case == "range" {
                        return Ok(Readback::FirstRange);
                    }
                    Ok(Readback::Whole(uploaded.sha256.clone()))
                },
                |submitted, state| {
                    if case == "cookie" {
                        assert_eq!(state.cookie, vec![7, 8, 9]);
                    }
                    submissions.set(submissions.get() + 1);
                    assert_eq!(completed_upload_binding(submitted).unwrap(), binding);
                    let row = core.store.media_job("one", "retry").unwrap();
                    assert_eq!(row.phase, "submitting");
                    assert_eq!(row.data["result"]["uploadReadbackVerified"], true);
                    // A first-range check claims no whole-object digest.
                    let (digests, scope) = if case == "range" {
                        (json!([]), json!("first_range"))
                    } else {
                        (
                            json!([submitted.uploaded_file.as_ref().unwrap().sha256]),
                            json!(null),
                        )
                    };
                    assert_eq!(row.data["result"]["verifiedSha256"], digests);
                    assert_eq!(row.data["result"]["uploadReadbackScope"], scope);
                    Ok(wechat_protocol::media_send::MediaSendResult {
                        status: wechat_protocol::media_send::SendStatus::Rejected,
                        service_code: -1,
                        server_message_id: None,
                        client_id_matches: Some(true),
                    })
                },
            );
            assert_eq!(readbacks.get(), 1, "{case}");
            assert_eq!(
                submissions.get(),
                u32::from(matches!(case, "verified" | "range" | "cookie")),
                "{case}"
            );
            assert_eq!(
                outcome.is_ok(),
                matches!(case, "verified" | "range" | "cookie"),
                "{case}"
            );
            let saved = saved_plan(&core, "retry");
            assert_eq!(completed_upload_binding(&saved).unwrap(), binding);
            if case == "unknown" {
                core.record_media_failure_diagnostics(
                    "one",
                    "retry",
                    outcome.as_ref().unwrap_err(),
                )
                .unwrap();
                core.fail_media_job(
                    "one",
                    "retry",
                    &classify_error(outcome.as_ref().unwrap_err()),
                )
                .unwrap();
                let row = core.store.media_job("one", "retry").unwrap();
                assert_eq!(row.state, "unsupported");
                assert_eq!(row.phase, "readback");
                assert_eq!(
                    row.data["result"]["cdnDownloadFailure"],
                    json!({"kind":"unknown_field"})
                );
            }
        }
    }
    pub(super) fn accepted_media_state() -> wechat_protocol::AccountState {
        wechat_protocol::AccountState {
            schema: 1,
            device: wechat_protocol::DeviceProfile {
                device_id: [b"A".as_slice(), &[1u8; 15]].concat(),
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 1,
            own_username: "synthetic_self".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }
    fn completed_test_upload() -> UploadedMedia {
        UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: "owned-complete-object".into(),
                aes_key: vec![4; 16],
                quality: MediaQuality::File,
                expected_bytes: Some(8),
                expected_md5: Some("0".repeat(32)),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: 8,
            md5: "0".repeat(32),
            sha256: "1".repeat(64),
            file_name: "fixture.bin".into(),
            width: None,
            height: None,
        }
    }
    #[test]
    fn large_file_readback_checks_the_first_range_and_smaller_files_whole() {
        use crate::upstream::media::{MediaTransport, Progress};
        use std::cell::Cell;
        struct Cdn {
            stored: Vec<u8>,
            whole: Cell<u32>,
            ranges: Cell<u32>,
        }
        impl MediaTransport for Cdn {
            fn download(
                &self,
                descriptor: &MediaDescriptor,
                _: Progress<'_>,
            ) -> Result<wechat_protocol::media::DownloadedMedia> {
                self.whole.set(self.whole.get() + 1);
                Ok(wechat_protocol::media::DownloadedMedia {
                    md5: "0".repeat(32),
                    sha256: digest(&self.stored),
                    bytes: self.stored.clone(),
                    requested_quality: descriptor.quality,
                    substituted_filetype: None,
                    picture_format: None,
                    advertised_size_matches: Some(true),
                })
            }
            fn download_first_range(
                &self,
                _: &MediaDescriptor,
                _: Progress<'_>,
            ) -> Result<Vec<u8>> {
                self.ranges.set(self.ranges.get() + 1);
                Ok(self.stored[..self.stored.len().min(512 * 1024 - 16)].to_vec())
            }
            fn upload(
                &self,
                _: &wechat_protocol::media::PreparedUpload,
                _: Progress<'_>,
            ) -> Result<UploadedMedia> {
                bail!("unused")
            }
            fn upload_image(
                &self,
                _: &PreparedImageUpload,
                _: Progress<'_>,
            ) -> Result<wechat_protocol::media::UploadedImage> {
                bail!("unused")
            }
            fn upload_video(
                &self,
                _: &PreparedVideoUpload,
                _: Progress<'_>,
            ) -> Result<wechat_protocol::media::UploadedVideo> {
                bail!("unused")
            }
        }
        let bytes: Vec<u8> = (0..600 * 1024).map(|i| (i % 251) as u8).collect();
        let source = PlainFile::write_with("wechat-readback-test-", |out| {
            out.write_all(&bytes)?;
            Ok(())
        })
        .unwrap();
        let cdn = |stored: &[u8]| Cdn {
            stored: stored.to_vec(),
            whole: Cell::new(0),
            ranges: Cell::new(0),
        };
        let mut large = completed_test_upload();
        large.descriptor.quality = MediaQuality::LargeFile;
        large.sha256 = digest(&bytes);

        // A large file takes one ranged request and no whole download.
        let stored = cdn(&bytes);
        assert!(matches!(
            read_back_uploaded_file(&stored, &large, &source, &|_, _| Ok(())).unwrap(),
            Readback::FirstRange
        ));
        assert_eq!((stored.whole.get(), stored.ranges.get()), (0, 1));

        // An object whose start differs from the source is refused, as is an
        // empty reply.
        let mut changed = bytes.clone();
        changed[1000] ^= 1;
        for wrong in [changed.as_slice(), &[]] {
            let error = read_back_uploaded_file(&cdn(wrong), &large, &source, &|_, _| Ok(()))
                .err()
                .unwrap();
            assert_eq!(error.to_string(), "media_integrity_failed");
        }

        // A file below the large-file size is still downloaded whole.
        let mut small = large.clone();
        small.descriptor.quality = MediaQuality::File;
        let stored = cdn(&bytes);
        assert!(matches!(
            read_back_uploaded_file(&stored, &small, &source, &|_, _| Ok(())).unwrap(),
            Readback::Whole(sha256) if sha256 == digest(&bytes)
        ));
        assert_eq!((stored.whole.get(), stored.ranges.get()), (1, 0));
        let stored = cdn(&changed);
        assert!(read_back_uploaded_file(&stored, &small, &source, &|_, _| Ok(())).is_err());
    }
    #[tokio::test]
    async fn paused_file_cdn_allows_account_work_but_preserves_receipts_across_late_fences() {
        use std::future::Future;
        for change in ["cookie", "cancel", "logout", "keys", "epoch", "disconnect"] {
            let (_dir, core) = test_core();
            core.save_state("one", &accepted_media_state()).unwrap();
            core.store
                .put_runtime("one", "desired", b"connected")
                .unwrap();
            core.store
                .mark_validated_if_active("one", &core.ownership_generation)
                .unwrap();
            let source = core
                .upload_source(
                    "one",
                    "fixture.bin",
                    "application/octet-stream",
                    b"original",
                )
                .unwrap();
            let mut plan = file_plan();
            plan.request.source_id = source.id.clone();
            plan.reservation = Some(reservation());
            plan_job(&core, "paused-file", &plan);
            core.ensure_upload_material("one", "paused-file", &mut plan)
                .unwrap();
            core.phase_media("one", "paused-file", "uploading").unwrap();
            let media_guard = core.lock_media_job("one").await.unwrap();
            let guard = core.lock_account("one").await.unwrap();
            let runtime = tokio::runtime::Handle::current();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let local = core.clone();
            let submitted = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let final_submission = submitted.clone();
            let worker = tokio::task::spawn_blocking(move || {
                let _media_guard = media_guard;
                let mut permit = MediaAccountPermit {
                    guard: Some(guard),
                    runtime,
                };
                let fence = local.media_authorization_fence("one").unwrap();
                let uploaded = permit
                    .transfer(&local, "one", || {
                        started_tx.send(()).unwrap();
                        release_rx.recv().context("test transport stopped")?;
                        Ok(completed_test_upload())
                    })
                    .unwrap();
                match local.complete_file_cdn_upload(
                    "one",
                    "paused-file",
                    &mut plan,
                    uploaded,
                    Some(&fence),
                ) {
                    Ok(state) => {
                        // This stands for the next guarded business submission.
                        final_submission.store(true, Ordering::SeqCst);
                        Some(state.unwrap().cookie.clone())
                    }
                    Err(error) => {
                        local
                            .fail_media_job("one", "paused-file", &classify_error(&error))
                            .unwrap();
                        None
                    }
                }
            });
            tokio::time::timeout(Duration::from_secs(5), started_rx)
                .await
                .unwrap()
                .unwrap();
            // A second media worker stays serialized while heartbeat/sync work
            // can acquire the ordinary account mutation guard immediately.
            let mut second = Box::pin(core.lock_media_job("one"));
            assert!(
                std::future::poll_fn(|cx| std::task::Poll::Ready(
                    second.as_mut().poll(cx).is_pending()
                ))
                .await
            );
            drop(second);
            let account_guard =
                tokio::time::timeout(Duration::from_secs(5), core.lock_account("one"))
                    .await
                    .unwrap()
                    .unwrap();
            match change {
                "cookie" => {
                    let mut state = core.account_state("one").unwrap();
                    state.cookie = vec![7, 8, 9];
                    core.save_state("one", &state).unwrap();
                }
                "keys" => {
                    let mut state = core.account_state("one").unwrap();
                    state.request_key[0] ^= 1;
                    core.save_state("one", &state).unwrap();
                }
                "epoch" => core
                    .store
                    .put_runtime("one", "logout-epoch", b"new-login-epoch")
                    .unwrap(),
                "disconnect" => {
                    core.disconnect("one").unwrap();
                }
                "cancel" => {
                    core.store.cancel_media_job("one", "paused-file").unwrap();
                }
                "logout" => {
                    let stamp = chrono::Utc::now().to_rfc3339();
                    core.store
                        .begin_logout(
                            &wechat_store::Operation {
                                id: "logout-test".into(),
                                account_id: "one".into(),
                                kind: "logout".into(),
                                state: "queued".into(),
                                result: json!({}),
                                created_at: stamp.clone(),
                                updated_at: stamp,
                            },
                            b"new-logout-epoch",
                        )
                        .unwrap();
                }
                _ => unreachable!(),
            }
            drop(account_guard);
            release_tx.send(()).unwrap();
            let cookie = tokio::time::timeout(Duration::from_secs(5), worker)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(submitted.load(Ordering::SeqCst), change == "cookie");
            if change == "cookie" {
                assert_eq!(cookie, Some(vec![7, 8, 9]));
            }
            let saved = saved_plan(&core, "paused-file");
            assert_eq!(
                saved.uploaded_file.unwrap().descriptor.file_id,
                "owned-complete-object"
            );
            assert!(saved.material.is_some());
            assert!(saved.reservation.is_some());
            assert_eq!(core.source_bytes("one", &source.id).unwrap().1, b"original");
            if change != "cookie" {
                assert_eq!(
                    core.store.media_job("one", "paused-file").unwrap().state,
                    "needs_review"
                );
                assert!(core.store.retry_media_job("one", "paused-file").is_err());
            }
        }
    }
    pub(super) fn file_plan() -> SendPlan {
        SendPlan {
            request: MediaSendRequest {
                thread_id: "filehelper".into(),
                kind: MediaKind::File,
                source_id: "source-test".into(),
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: None,
            },
            client_id: "persisted-client-id".into(),
            created_at: 123,
            material: None,
            reservation: None,
            file_upload_progress_id: None,
            uploaded_file: None,
            uploaded_image: None,
            image_variant_sizing: ImageVariantSizing::default(),
            uploaded_video: None,
            prepared_video_thumbnail_source_id: None,
            prepared_video_source_id: None,
            original_video_material: None,
            voice: vec![],
            reuse_completed_upload: None,
        }
    }
    pub(super) fn plan_job(core: &Core, id: &str, plan: &SendPlan) {
        let payload = core
            .vault
            .seal(
                "one",
                &format!("media-job:{id}"),
                &serde_json::to_vec(plan).unwrap(),
            )
            .unwrap();
        core.store
            .create_media_job(
                "one",
                id,
                &format!("send:{id}"),
                &"0".repeat(64),
                "send",
                &json!({}),
                &payload,
            )
            .unwrap();
        assert!(core.store.claim_media_job("one", id).unwrap());
    }
    fn saved_plan(core: &Core, id: &str) -> SendPlan {
        let row = core.store.media_job("one", id).unwrap();
        serde_json::from_slice(
            &core
                .vault
                .open_record("one", &format!("media-job:{id}"), &row.payload)
                .unwrap(),
        )
        .unwrap()
    }
    pub(super) fn reservation() -> FileUploadReservation {
        FileUploadReservation {
            file_upload_token: "v1_c3ludGhldGljLXByaXZhdGU=".into(),
            overwrite_newmsgid: u64::MAX,
        }
    }
    pub(super) fn test_core() -> (tempfile::TempDir, Arc<Core>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        let core = Core::new(store, None).unwrap();
        (dir, core)
    }
    #[test]
    fn destination_validation_supports_direct_and_group_without_test_only_restrictions() {
        for value in ["filehelper", "wxid_synthetic", "123456@chatroom"] {
            assert!(validate_destination(value).is_ok());
        }
        for value in [
            "",
            "@chatroom",
            "x@y@chatroom",
            "display name",
            "line\nbreak",
        ] {
            assert!(validate_destination(value).is_err());
        }
    }
    #[test]
    fn source_limits_follow_kind_and_variant_roles_on_queue_and_replay() {
        let mut plan = file_plan();
        assert!(
            validate_send_source_sizes(&plan.request, MAX_SOURCE_BYTES as u64, None, None).is_ok()
        );
        assert!(
            validate_send_source_sizes(&plan.request, MAX_SOURCE_BYTES as u64 + 1, None, None)
                .is_err()
        );
        assert!(validate_send_source_sizes(&plan.request, 1, Some(1), None).is_err());
        assert!(validate_send_source_sizes(&plan.request, 1, None, Some(1)).is_err());
        for kind in [MediaKind::Image, MediaKind::Video, MediaKind::Voice] {
            plan.request.kind = kind;
            assert!(validate_send_source_sizes(
                &plan.request,
                MAX_ORDINARY_SOURCE_BYTES as u64,
                None,
                None
            )
            .is_ok());
            assert!(validate_send_source_sizes(
                &plan.request,
                kind.max_source_bytes() as u64 + 1,
                None,
                None
            )
            .is_err());
        }
        plan.request.kind = MediaKind::Image;
        for (standard, thumbnail) in [
            (Some(MAX_ORDINARY_SOURCE_BYTES as u64 + 1), None),
            (None, Some(MAX_ORDINARY_SOURCE_BYTES as u64 + 1)),
            (Some(0), None),
        ] {
            assert!(validate_send_source_sizes(&plan.request, 1, standard, thumbnail).is_err());
        }
        let (_dir, core) = test_core();
        let source = core
            .upload_source(
                "one",
                "large.bin",
                "application/octet-stream",
                &vec![3; MAX_ORDINARY_SOURCE_BYTES + 1],
            )
            .unwrap();
        plan.request.kind = MediaKind::Image;
        plan.request.source_id = source.id;
        plan_job(&core, "oversized-image", &plan);
        assert_eq!(
            core.perform_media_send("one", "oversized-image")
                .unwrap_err()
                .to_string(),
            "source_size_limit"
        );
        assert_eq!(
            core.store
                .media_job("one", "oversized-image")
                .unwrap()
                .phase,
            "preparing"
        );
        assert!(saved_plan(&core, "oversized-image").material.is_none());
    }
    #[test]
    fn protected_plan_backwards_decode_repairs_task_once_without_changing_material() {
        let (_dir, core) = test_core();
        let mut value = serde_json::to_value(file_plan()).unwrap();
        value.as_object_mut().unwrap().remove("reservation");
        value
            .as_object_mut()
            .unwrap()
            .remove("file_upload_progress_id");
        value["material"] =
            json!({"key":vec![4u8;16],"file_key":"00112233445566778899aabbccddeeff"});
        let mut plan: SendPlan = serde_json::from_value(value).unwrap();
        assert!(plan.reservation.is_none());
        assert!(plan.file_upload_progress_id.is_none());
        assert_eq!(plan.material.as_ref().unwrap().task_id, 0);
        plan_job(&core, "legacy-plan", &plan);
        core.ensure_upload_material("one", "legacy-plan", &mut plan)
            .unwrap();
        let restored = saved_plan(&core, "legacy-plan");
        let material = restored.material.as_ref().unwrap();
        assert_ne!(material.task_id, 0);
        assert_eq!(material.key, vec![4; 16]);
        assert_eq!(material.file_key, "00112233445566778899aabbccddeeff");
        assert_eq!(restored.client_id, "persisted-client-id");
        let sealed = core.store.media_job("one", "legacy-plan").unwrap().payload;
        core.ensure_upload_material("one", "legacy-plan", &mut plan)
            .unwrap();
        assert_eq!(
            core.store.media_job("one", "legacy-plan").unwrap().payload,
            sealed
        );
        assert!(core
            .vault
            .open_record("two", "media-job:legacy-plan", &sealed)
            .is_err());
    }
    #[test]
    fn video_material_and_prepared_sources_survive_replay_without_rotation() {
        let (_dir, core) = test_core();
        let mut plan = file_plan();
        plan.request.kind = MediaKind::Video;
        plan.request.video_quality = Some(VideoSendQuality::Original);
        let normal = core
            .upload_source("one", "normal.mp4", "video/mp4", b"owned normal bytes")
            .unwrap();
        plan.prepared_video_source_id = Some(normal.id.clone());
        plan_job(&core, "video-original-material", &plan);
        core.ensure_upload_material("one", "video-original-material", &mut plan)
            .unwrap();
        let before = saved_plan(&core, "video-original-material");
        let main = before.material.as_ref().unwrap();
        let raw = before.original_video_material.as_ref().unwrap();
        assert_ne!(main.key, raw.key);
        assert_ne!(main.file_key, raw.file_key);
        assert_ne!(main.task_id, raw.task_id);
        core.ensure_upload_material("one", "video-original-material", &mut plan)
            .unwrap();
        let after = saved_plan(&core, "video-original-material");
        assert_eq!(
            serde_json::to_value(&before).unwrap(),
            serde_json::to_value(&after).unwrap()
        );
        assert_eq!(
            core.source_bytes("one", after.prepared_video_source_id.as_ref().unwrap())
                .unwrap()
                .1,
            b"owned normal bytes"
        );
        let mut legacy = serde_json::to_value(file_plan()).unwrap();
        for key in ["prepared_video_source_id", "original_video_material"] {
            legacy.as_object_mut().unwrap().remove(key);
        }
        legacy["request"]
            .as_object_mut()
            .unwrap()
            .remove("videoQuality");
        let legacy: SendPlan = serde_json::from_value(legacy).unwrap();
        assert!(legacy.request.video_quality.is_none());
        assert!(legacy.prepared_video_source_id.is_none());
        assert!(legacy.original_video_material.is_none());
    }

    #[test]
    fn video_quality_is_bound_to_content_and_rejected_on_other_kinds() {
        let mut plan = file_plan();
        plan.request.kind = MediaKind::Video;
        plan.request.video_quality = Some(VideoSendQuality::Normal);
        let normal = media_request_hash(&plan.request, "source", None, None, None).unwrap();
        plan.request.video_quality = Some(VideoSendQuality::Original);
        assert_ne!(
            normal,
            media_request_hash(&plan.request, "source", None, None, None).unwrap()
        );
        assert!(validate_send_source_sizes(
            &plan.request,
            MAX_VIDEO_SOURCE_BYTES as u64,
            None,
            None
        )
        .is_ok());
        assert!(validate_send_source_sizes(
            &plan.request,
            MAX_VIDEO_SOURCE_BYTES as u64 + 1,
            None,
            None
        )
        .is_err());
        for kind in [MediaKind::File, MediaKind::Image, MediaKind::Voice] {
            plan.request.kind = kind;
            assert_eq!(
                validate_send_source_sizes(&plan.request, 1, None, None)
                    .unwrap_err()
                    .to_string(),
                "invalid_video_quality"
            );
        }
    }

    #[test]
    fn file_progress_and_final_ids_are_generated_once_and_never_rebuilt_from_receipts() {
        let mut small = file_plan();
        assert!(!initialize_file_upload_ids(&mut small, MAX_ORDINARY_SOURCE_BYTES).unwrap());
        assert_eq!(small.client_id, "persisted-client-id");
        assert!(small.file_upload_progress_id.is_none());
        let mut plan = file_plan();
        assert!(initialize_file_upload_ids(&mut plan, MAX_ORDINARY_SOURCE_BYTES + 1).unwrap());
        let progress = plan.file_upload_progress_id.as_ref().unwrap().clone();
        assert!(progress.starts_with("filehelper_123_"));
        assert_ne!(
            progress.rsplit('_').next().unwrap().parse::<u32>().unwrap(),
            0
        );
        assert_eq!(plan.client_id, format!("{progress}_xwechat_1"));
        let saved = serde_json::to_vec(&plan).unwrap();
        assert!(!initialize_file_upload_ids(&mut plan, MAX_SOURCE_BYTES).unwrap());
        assert_eq!(serde_json::to_vec(&plan).unwrap(), saved);
        let mut missing_id = file_plan();
        missing_id.reservation = Some(reservation());
        assert!(initialize_file_upload_ids(&mut missing_id, MAX_SOURCE_BYTES).is_err());
        assert_eq!(missing_id.client_id, "persisted-client-id");
        assert!(missing_id.file_upload_progress_id.is_none());
    }
    #[test]
    fn reservation_is_saved_before_transfer_and_reused_without_another_rpc() {
        let (_dir, core) = test_core();
        let mut plan = file_plan();
        initialize_file_upload_ids(&mut plan, MAX_SOURCE_BYTES).unwrap();
        plan_job(&core, "reserved-plan", &plan);
        let calls = std::cell::Cell::new(0);
        assert!(core
            .reserve_media_file_upload(
                "one",
                "reserved-plan",
                &mut plan,
                MAX_ORDINARY_SOURCE_BYTES + 1,
                || {
                    calls.set(calls.get() + 1);
                    assert_eq!(
                        core.store.media_job("one", "reserved-plan")?.phase,
                        "reserving"
                    );
                    assert!(saved_plan(&core, "reserved-plan").reservation.is_none());
                    Ok(reservation())
                }
            )
            .unwrap());
        let restored = saved_plan(&core, "reserved-plan");
        assert_eq!(
            restored.reservation.as_ref().unwrap().overwrite_newmsgid,
            u64::MAX
        );
        let row = core.store.media_job("one", "reserved-plan").unwrap();
        let token = reservation().file_upload_token.clone();
        assert!(!row
            .payload
            .windows(token.len())
            .any(|bytes| bytes == token.as_bytes()));
        assert!(!serde_json::to_string(&row.data).unwrap().contains(&token));
        assert!(!core
            .reserve_media_file_upload("one", "reserved-plan", &mut plan, MAX_SOURCE_BYTES, || {
                calls.set(calls.get() + 1);
                bail!("must not reserve twice")
            })
            .unwrap());
        assert_eq!(calls.get(), 1);
        plan.uploaded_file = Some(UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: "persisted-object".into(),
                aes_key: vec![4; 16],
                quality: MediaQuality::LargeFile,
                expected_bytes: Some(MAX_SOURCE_BYTES as u64),
                expected_md5: Some("0".repeat(32)),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: MAX_SOURCE_BYTES as u32,
            md5: "0".repeat(32),
            sha256: "1".repeat(64),
            file_name: "large.bin".into(),
            width: None,
            height: None,
        });
        core.save_send_plan("one", "reserved-plan", &plan).unwrap();
        core.phase_media("one", "reserved-plan", "readback")
            .unwrap();
        core.store.recover_media_jobs("one").unwrap();
        assert_eq!(
            core.store.media_job("one", "reserved-plan").unwrap().state,
            "queued"
        );
        let mut replay = saved_plan(&core, "reserved-plan");
        assert!(replay.uploaded_file.is_some());
        assert!(!core
            .reserve_media_file_upload(
                "one",
                "reserved-plan",
                &mut replay,
                MAX_SOURCE_BYTES,
                || {
                    calls.set(calls.get() + 1);
                    bail!("readback must reuse both persisted receipts")
                }
            )
            .unwrap());
        assert_eq!(calls.get(), 1);
    }
    #[test]
    fn uncertain_reservation_is_never_repeated_and_cancellation_preserves_receipt() {
        let (_dir, core) = test_core();
        let mut plan = file_plan();
        initialize_file_upload_ids(&mut plan, MAX_SOURCE_BYTES).unwrap();
        plan_job(&core, "uncertain-reservation", &plan);
        let calls = std::cell::Cell::new(0);
        for _ in 0..2 {
            assert!(core
                .reserve_media_file_upload(
                    "one",
                    "uncertain-reservation",
                    &mut plan,
                    MAX_SOURCE_BYTES,
                    || {
                        calls.set(calls.get() + 1);
                        bail!("transport_unavailable")
                    }
                )
                .is_err());
        }
        assert_eq!(calls.get(), 1);
        core.fail_media_job("one", "uncertain-reservation", "transport_unavailable")
            .unwrap();
        assert_eq!(
            core.store
                .media_job("one", "uncertain-reservation")
                .unwrap()
                .state,
            "needs_review"
        );
        assert!(core
            .store
            .retry_media_job("one", "uncertain-reservation")
            .is_err());
        for during_rpc in [false, true] {
            let id = if during_rpc {
                "cancel-during-reservation"
            } else {
                "cancel-before-reservation"
            };
            let mut plan = file_plan();
            initialize_file_upload_ids(&mut plan, MAX_SOURCE_BYTES).unwrap();
            plan_job(&core, id, &plan);
            if !during_rpc {
                core.store.cancel_media_job("one", id).unwrap();
            }
            let mut called = false;
            let outcome =
                core.reserve_media_file_upload("one", id, &mut plan, MAX_SOURCE_BYTES, || {
                    called = true;
                    core.store.cancel_media_job("one", id)?;
                    Ok(reservation())
                });
            assert_eq!(called, during_rpc);
            assert_eq!(outcome.is_ok(), during_rpc);
            assert_eq!(saved_plan(&core, id).reservation.is_some(), during_rpc);
            assert!(core.progress_media("one", id, 0, None).is_err());
            core.fail_media_job("one", id, "media_cancelled").unwrap();
            assert_eq!(
                core.store.media_job("one", id).unwrap().state,
                if during_rpc {
                    "needs_review"
                } else {
                    "cancelled"
                }
            );
        }
    }
    #[test]
    fn progress_media_skips_redundant_writes_while_enforcing_fences() {
        let (_dir, core) = test_core();
        let mut plan = file_plan();
        initialize_file_upload_ids(&mut plan, MAX_SOURCE_BYTES).unwrap();
        let id = "progress-dedupe";
        plan_job(&core, id, &plan);

        core.progress_media("one", id, 65_536, Some(131_072))
            .unwrap();
        let first = core.store.media_job("one", id).unwrap();
        assert_eq!(first.data["completedBytes"], 65_536);
        assert_eq!(first.data["totalBytes"], 131_072);

        std::thread::sleep(std::time::Duration::from_millis(20));
        core.progress_media("one", id, 65_536, Some(131_072))
            .unwrap();
        let unchanged = core.store.media_job("one", id).unwrap();
        assert_eq!(unchanged.updated_at, first.updated_at);

        std::thread::sleep(std::time::Duration::from_millis(20));
        core.progress_media("one", id, 131_072, Some(131_072))
            .unwrap();
        let advanced = core.store.media_job("one", id).unwrap();
        assert_eq!(advanced.data["completedBytes"], 131_072);
        assert_ne!(advanced.updated_at, first.updated_at);

        core.store.cancel_media_job("one", id).unwrap();
        let err = core
            .progress_media("one", id, 131_072, Some(131_072))
            .unwrap_err();
        assert!(err.to_string().contains("media_cancelled"), "{err:#}");
    }
    #[test]
    fn logout_during_reservation_retains_receipt_and_blocks_transfer() {
        let (_dir, core) = test_core();
        let mut plan = file_plan();
        initialize_file_upload_ids(&mut plan, MAX_SOURCE_BYTES).unwrap();
        plan_job(&core, "logout-reservation", &plan);
        assert!(core
            .reserve_media_file_upload(
                "one",
                "logout-reservation",
                &mut plan,
                MAX_SOURCE_BYTES,
                || {
                    core.store.put_runtime("one", "logged-out", b"1")?;
                    Ok(reservation())
                }
            )
            .unwrap());
        assert_eq!(
            saved_plan(&core, "logout-reservation")
                .reservation
                .as_ref()
                .unwrap()
                .overwrite_newmsgid,
            u64::MAX
        );
        assert_eq!(
            core.phase_media("one", "logout-reservation", "uploading")
                .err()
                .unwrap()
                .to_string(),
            "auth_required"
        );
        core.fail_media_job("one", "logout-reservation", "auth_required")
            .unwrap();
        let row = core.store.media_job("one", "logout-reservation").unwrap();
        assert_eq!(row.state, "needs_review");
        assert_eq!(row.phase, "reserving");
        assert!(!row.retryable);
    }
    #[test]
    fn file_quality_has_separate_plaintext_and_ciphertext_boundaries() {
        let boundary = wechat_protocol::media::MAX_CDN_TRANSFER_BYTES;
        for bytes in [boundary - 17, boundary - 16, boundary - 1, boundary] {
            assert_eq!(file_upload_quality(bytes), MediaQuality::File);
        }
        assert!(!file_uses_multiphase(boundary - 17));
        for bytes in [
            boundary - 16,
            boundary - 1,
            boundary,
            boundary + 1,
            MAX_SOURCE_BYTES,
        ] {
            assert!(file_uses_multiphase(bytes));
        }
        assert_eq!(file_upload_quality(boundary + 1), MediaQuality::LargeFile);
        assert_eq!(
            file_upload_quality(MAX_SOURCE_BYTES),
            MediaQuality::LargeFile
        );
        let xml = file_message_xml(
            "<encryver>1</encryver>",
            "<cdnattachurl>synthetic-large-file</cdnattachurl>",
        );
        for (length, quality) in [
            (boundary, MediaQuality::File),
            (boundary + 1, MediaQuality::LargeFile),
            (MAX_SOURCE_BYTES, MediaQuality::LargeFile),
        ] {
            let xml = xml.replace(
                "<totallen>8260</totallen>",
                &format!("<totallen>{length}</totallen>"),
            );
            let plans = discover(&message(49), &xml).unwrap();
            let DownloadPlan::Cdn { descriptor } = &plans[0].2 else {
                panic!("expected file CDN plan")
            };
            assert_eq!(descriptor.quality, quality);
            assert_eq!(descriptor.expected_bytes, Some(length as u64));
            assert!(descriptor.strict_size);
        }
    }
    #[test]
    fn queued_media_respects_disconnected_and_auto_connect_policy() {
        let (_dir, core) = test_core();
        assert!(!core.media_network_suspended("one").unwrap());
        core.store
            .put_runtime("one", "desired", b"disconnected")
            .unwrap();
        assert!(core.media_network_suspended("one").unwrap());
        core.store
            .put_runtime("one", "desired", b"connected")
            .unwrap();
        core.store.put_runtime("one", "auto-connect", b"0").unwrap();
        assert!(core.media_network_suspended("one").unwrap());
        core.store
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();
        assert!(!core.media_network_suspended("one").unwrap());
    }
    #[test]
    fn idempotency_uses_content_and_variant_roles_instead_of_upload_ids() {
        let mut request = MediaSendRequest {
            thread_id: "filehelper".into(),
            kind: MediaKind::Image,
            source_id: "first".into(),
            standard_source_id: None,
            thumbnail_source_id: None,
            play_seconds: None,
            duration_ms: None,
            video_quality: None,
            image_quality: None,
        };
        let before = media_request_hash(
            &request,
            "same-content",
            Some("standard"),
            Some("thumb"),
            None,
        )
        .unwrap();
        request.source_id = "reuploaded-same-content".into();
        request.standard_source_id = Some("different-standard-id".into());
        assert_eq!(
            before,
            media_request_hash(
                &request,
                "same-content",
                Some("standard"),
                Some("thumb"),
                None
            )
            .unwrap()
        );
        assert_ne!(
            before,
            media_request_hash(
                &request,
                "different-content",
                Some("standard"),
                Some("thumb"),
                None
            )
            .unwrap()
        );
        assert_ne!(
            media_request_hash(&request, "same", Some("variant"), None, None).unwrap(),
            media_request_hash(&request, "same", None, Some("variant"), None).unwrap()
        );
        request.kind = MediaKind::File;
        assert_ne!(
            media_request_hash(&request, "same", None, None, Some("first.txt")).unwrap(),
            media_request_hash(&request, "same", None, None, Some("second.txt")).unwrap()
        );
    }
    #[test]
    fn immutable_sources_and_cached_expired_bytes_survive_restart_protected() {
        let (dir, core) = test_core();
        let raw = b"synthetic private attachment bytes";
        let source = core
            .upload_source("one", "report.txt", "text/plain", raw)
            .unwrap();
        let (_, sealed) = core.store.media_source("one", &source.id).unwrap();
        assert!(!sealed.windows(raw.len()).any(|w| w == raw));
        assert!(core.source_bytes("two", &source.id).is_err());
        for name in ["../escape", "bad\nname", ".", "a/b"] {
            assert!(core.upload_source("one", name, "text/plain", raw).is_err());
        }
        let asset = MediaAsset {
            id: "asset_synthetic".into(),
            account_id: "one".into(),
            message_id: None,
            kind: MediaKind::File,
            variant: MediaVariant::Original,
            actual_variant: None,
            state: "pending".into(),
            content_type: None,
            byte_length: None,
            advertised_byte_length: None,
            auto_download_allowed: None,
            sha256: None,
            filename: Some("report.txt".into()),
            expires_at: Some(1),
            reason: None,
            retryable: true,
            job_id: None,
            content_url: None,
            animation_frames: None,
            official_writeback: "unsupported".into(),
            preview: None,
        };
        let plan = core
            .vault
            .seal(
                "one",
                "plan:asset_synthetic",
                &serde_json::to_vec(&DownloadPlan::CachedOnly).unwrap(),
            )
            .unwrap();
        core.store
            .put_media_asset(
                "one",
                &MediaAssetRecord {
                    id: asset.id.clone(),
                    message_id: None,
                    variant: "original".into(),
                    kind: "file".into(),
                    metadata: serde_json::to_value(asset).unwrap(),
                    plan,
                    payload: None,
                },
            )
            .unwrap();
        let available = core
            .cache_asset(
                "one",
                "asset_synthetic",
                raw,
                "text/plain",
                Some(MediaVariant::Original),
                None,
            )
            .unwrap();
        assert_eq!(available.state, "available");
        assert_eq!(available.expires_at, Some(1));
        // A logout fence does not turn local-only repair into authentication or
        // a new transport job. Missing profile metadata remains an explicit gap.
        core.store.put_runtime("one", "logged-out", b"1").unwrap();
        let repaired = core.repair_media_writeback("one", 10).unwrap();
        assert_eq!(repaired["scanned"], 1);
        assert_eq!(repaired["blocked"], 1);
        assert!(core.store.queued_media_jobs("one").unwrap().is_empty());
        assert!(core.repair_media_writeback("one", 0).is_err());
        assert!(core.repair_media_writeback("one", 101).is_err());
        let restored = core.source_bytes("one", &source.id).unwrap().1;
        assert_eq!(restored, raw);
        drop(core);
        let store = Arc::new(wechat_store::Store::open_existing(&dir.path().join("data")).unwrap());
        let core = Core::new(store, None).unwrap();
        assert_eq!(core.source_bytes("one", &source.id).unwrap().1, raw);
        assert_eq!(
            core.media_content("one", "asset_synthetic").unwrap().bytes,
            raw
        );
        assert!(core.media_content("two", "asset_synthetic").is_err());
    }
    #[test]
    fn verified_original_video_cache_uses_its_container_extension_without_renaming_other_files() {
        let (_dir, core) = test_core();
        fn movie(brand: &[u8; 4]) -> Vec<u8> {
            fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
                let mut bytes = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
                bytes.extend_from_slice(kind);
                bytes.extend_from_slice(payload);
                bytes
            }
            [
                atom(b"ftyp", &[brand.as_slice(), &[0; 4]].concat()),
                atom(b"moov", &[0; 8]),
                atom(b"mdat", b"synthetic container media"),
            ]
            .concat()
        }
        for (index, (brand, mime, kind, variant, name, expected)) in [
            (
                b"qt  ",
                "video/quicktime",
                "video",
                "original",
                "original.mp4",
                "original.mov",
            ),
            (
                b"3gp4",
                "video/3gpp",
                "video",
                "original",
                "original.mp4",
                "original.3gp",
            ),
            (
                b"3g2a",
                "video/3gpp2",
                "video",
                "original",
                "original.mp4",
                "original.3g2",
            ),
            (
                b"mjp2",
                "video/mj2",
                "video",
                "original",
                "original.mp4",
                "original.mj2",
            ),
            (
                b"isom",
                "video/mp4",
                "video",
                "original",
                "original.mp4",
                "original.mp4",
            ),
            (
                b"qt  ",
                "video/quicktime",
                "file",
                "original",
                "original.mp4",
                "original.mp4",
            ),
            (
                b"qt  ",
                "video/quicktime",
                "video",
                "normal",
                "video.mp4",
                "video.mp4",
            ),
            (
                b"qt  ",
                "video/quicktime",
                "video",
                "original",
                "custom.mp4",
                "custom.mp4",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let bytes = movie(brand);
            assert_eq!(wechat_media::inspect_video_container(&bytes).unwrap(), mime);
            let id = format!("asset_movie_filename_{index}");
            let asset: MediaAsset = serde_json::from_value(json!({
                "id":id, "accountId":"one", "kind":kind, "variant":variant,
                "filename":name, "state":"pending", "retryable":true,
                "officialWriteback":"unsupported"
            }))
            .unwrap();
            core.store
                .put_media_asset(
                    "one",
                    &MediaAssetRecord {
                        id: id.clone(),
                        message_id: None,
                        variant: variant.into(),
                        kind: kind.into(),
                        metadata: serde_json::to_value(&asset).unwrap(),
                        plan: vec![],
                        payload: None,
                    },
                )
                .unwrap();
            let available = core
                .cache_asset("one", &id, &bytes, mime, Some(asset.variant), None)
                .unwrap();
            assert_eq!(available.filename.as_deref(), Some(expected));
            assert_eq!(available.content_type.as_deref(), Some(mime));
            assert_eq!(
                core.media_asset("one", &id).unwrap().filename.as_deref(),
                Some(expected)
            );
            let content = core.media_content("one", &id).unwrap();
            assert_eq!(content.bytes, bytes);
            assert_eq!(content.content_type, mime);
            assert_eq!(content.filename.as_deref(), Some(expected));
        }
    }
    #[test]
    fn wxgf_source_stays_encrypted_and_its_preview_is_decoded_on_request_across_restarts() {
        let (dir, core) = test_core();
        let raw = include_bytes!("../../wechat-media/tests/fixtures/static.wxgf");
        let asset: MediaAsset = serde_json::from_value(json!({
            "id":"asset_wxgf", "accountId":"one", "kind":"image", "variant":"original",
            "state":"pending", "retryable":true, "officialWriteback":"unsupported", "expiresAt":1
        }))
        .unwrap();
        core.store
            .put_media_asset(
                "one",
                &MediaAssetRecord {
                    id: asset.id.clone(),
                    message_id: None,
                    variant: "original".into(),
                    kind: "image".into(),
                    metadata: serde_json::to_value(&asset).unwrap(),
                    plan: vec![],
                    payload: None,
                },
            )
            .unwrap();
        let available = core
            .cache_asset(
                "one",
                &asset.id,
                raw,
                "image/x-wxgf",
                Some(MediaVariant::Original),
                Some(1),
            )
            .unwrap();
        assert_eq!(available.animation_frames, None);
        assert_eq!(available.sha256.as_deref(), Some(digest(raw).as_str()));
        assert_eq!(available.expires_at, Some(1));
        let preview = available.preview.as_ref().unwrap();
        assert_eq!(preview.source_sha256, digest(raw));
        assert_ne!(preview.sha256, preview.source_sha256);
        let original = core.media_content("one", &asset.id).unwrap();
        assert_eq!(original.bytes, raw);
        assert_eq!(original.content_type, "image/x-wxgf");
        let still = core.media_preview_content("one", &asset.id).unwrap();
        assert_eq!(still.source_sha256.as_deref(), Some(digest(raw).as_str()));
        assert_eq!(digest(&still.bytes), preview.sha256);
        assert_eq!(wechat_media::inspect_image(&still.bytes).unwrap().frames, 1);
        // The preview is decoded on request. Nothing is stored for it, so the
        // account holds no upload and exactly one payload file: the original.
        let media = dir.path().join("data/accounts/one/agent/media");
        let stored = || std::fs::read_dir(&media).unwrap().count();
        assert_eq!(stored(), 1);
        assert!(core
            .store
            .media_source_ids_with_prefix("one", WXGF_PREVIEW_PREFIX, 10)
            .unwrap()
            .is_empty());
        let again = core
            .cache_asset(
                "one",
                &asset.id,
                raw,
                "image/x-wxgf",
                Some(MediaVariant::Original),
                None,
            )
            .unwrap();
        assert_eq!(again.preview.unwrap().sha256, preview.sha256);
        assert_eq!(stored(), 1);
        assert!(core.media_preview_content("two", &asset.id).is_err());
        drop(core);
        let core = Core::new(
            Arc::new(wechat_store::Store::open_existing(&dir.path().join("data")).unwrap()),
            None,
        )
        .unwrap();
        assert_eq!(core.media_content("one", &asset.id).unwrap().bytes, raw);
        assert_eq!(
            core.media_preview_content("one", &asset.id).unwrap().bytes,
            still.bytes
        );
        // A preview described by another decoder build is served as decoded
        // now, and the description is corrected for the next reader.
        let mut stale = core.media_asset("one", &asset.id).unwrap();
        stale.preview.as_mut().unwrap().sha256 = "1".repeat(64);
        stale.preview.as_mut().unwrap().byte_length = 1;
        core.store
            .save_media_asset(
                "one",
                &asset.id,
                &serde_json::to_value(stale).unwrap(),
                None,
            )
            .unwrap();
        assert_eq!(
            core.media_preview_content("one", &asset.id).unwrap().bytes,
            still.bytes
        );
        let corrected = core.media_asset("one", &asset.id).unwrap().preview.unwrap();
        assert_eq!(corrected.sha256, digest(&still.bytes));
        assert_eq!(corrected.byte_length, still.bytes.len() as u64);
        let mut tampered = core.media_asset("one", &asset.id).unwrap();
        tampered.preview.as_mut().unwrap().source_sha256 = "0".repeat(64);
        core.store
            .save_media_asset(
                "one",
                &asset.id,
                &serde_json::to_value(tampered).unwrap(),
                None,
            )
            .unwrap();
        assert_eq!(
            core.media_preview_content("one", &asset.id)
                .err()
                .unwrap()
                .to_string(),
            "media_integrity_failed"
        );
    }
    #[test]
    fn concurrent_wxgf_discoveries_describe_the_same_preview() {
        let (_dir, core) = test_core();
        let barrier = std::sync::Barrier::new(2);
        let bytes = include_bytes!("../../wechat-media/tests/fixtures/static.wxgf");
        let previews = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                barrier.wait();
                core.cache_wxgf_preview("one", "first", bytes)
            });
            let second = scope.spawn(|| {
                barrier.wait();
                core.cache_wxgf_preview("one", "second", bytes)
            });
            (
                first.join().unwrap().unwrap(),
                second.join().unwrap().unwrap(),
            )
        });
        assert_eq!(previews.0.sha256, previews.1.sha256);
        assert_eq!(previews.0.source_sha256, digest(bytes));
        assert_eq!(previews.1.source_sha256, digest(bytes));
    }
    #[test]
    fn uncertain_send_is_terminal_and_preserves_full_decimal_server_id() {
        let (_dir, core) = test_core();
        let (mut row, _) = core
            .store
            .create_media_job(
                "one",
                "job_test",
                "send:test",
                &"0".repeat(64),
                "send",
                &json!({}),
                b"protected",
            )
            .unwrap();
        core.store.claim_media_job("one", &row.id).unwrap();
        row.phase = "submitting".into();
        row.state = "running".into();
        core.store.save_media_job("one", &row).unwrap();
        core.fail_media_job("one", &row.id, "transport_unavailable")
            .unwrap();
        assert_eq!(
            core.media_job("one", &row.id).unwrap().state,
            "needs_review"
        );
        assert!(core.store.retry_media_job("one", &row.id).is_err());
        let (row, _) = core
            .store
            .create_media_job(
                "one",
                "job_accepted",
                "send:accepted",
                &"1".repeat(64),
                "send",
                &json!({}),
                b"protected",
            )
            .unwrap();
        core.finish_media_send(
            "one",
            &row.id,
            wechat_protocol::media_send::MediaSendResult {
                status: wechat_protocol::media_send::SendStatus::ServerAccepted,
                service_code: 0,
                server_message_id: Some(u64::MAX.to_string()),
                client_id_matches: Some(true),
            },
        )
        .unwrap();
        let accepted = core.media_job("one", &row.id).unwrap();
        assert_eq!(accepted.server_message_id, Some(u64::MAX.to_string()));
        assert_eq!(
            accepted.result["nativeReceipt"]["serverMessageId"],
            u64::MAX.to_string()
        );
    }
    #[test]
    fn sticker_discovery_rejects_other_hosts_and_never_returns_xml_bytes() {
        let msg = message(47);
        let xml="<msg><emoji md5=\"00000000000000000000000000000000\" len=\"42\" cdnurl=\"https://127.0.0.1/private\"/></msg>";
        assert!(discover(&msg, xml).is_err());
    }
    fn file_message_xml(encryption: &str, transport: &str) -> String {
        format!(
            "<msg><appmsg><title>synthetic.pdf</title><type>6</type><md5>0123456789abcdef0123456789abcdef</md5><appattach><totallen>8260</totallen><fileext>pdf</fileext>{transport}<aeskey>01010101010101010101010101010101</aeskey>{encryption}</appattach></appmsg></msg>"
        )
    }
    #[test]
    fn file_cdn_versions_zero_one_and_omitted_keep_strict_integrity_metadata() {
        for encryption in ["", "<encryver>0</encryver>", "<encryver>1</encryver>"] {
            let xml =
                file_message_xml(encryption, "<cdnattachurl>synthetic-file-id</cdnattachurl>");
            let plans = discover(&message(49), &xml).unwrap();
            assert_eq!(plans.len(), 1);
            let (kind, variant, plan, filename) = &plans[0];
            assert_eq!(*kind, MediaKind::File);
            assert_eq!(*variant, MediaVariant::Original);
            assert_eq!(filename.as_deref(), Some("synthetic.pdf"));
            let DownloadPlan::Cdn { descriptor } = plan else {
                panic!("file must use the verified CDN path");
            };
            assert_eq!(descriptor.quality, MediaQuality::File);
            assert_eq!(descriptor.file_id, "synthetic-file-id");
            assert_eq!(descriptor.aes_key, vec![1; 16]);
            assert_eq!(descriptor.expected_bytes, Some(8260));
            assert_eq!(
                descriptor.expected_md5.as_deref(),
                Some("0123456789abcdef0123456789abcdef")
            );
            assert!(descriptor.strict_size);
        }
    }
    #[test]
    fn file_discovery_rejects_unknown_or_malformed_versions_and_missing_transport() {
        for (version, expected) in [
            ("2", "unsupported_attachment_encryption"),
            ("-1", "media_metadata_invalid"),
            ("invalid", "media_metadata_invalid"),
            ("18446744073709551616", "media_metadata_invalid"),
            ("", "media_metadata_invalid"),
        ] {
            let xml = file_message_xml(
                &format!("<encryver>{version}</encryver>"),
                "<cdnattachurl>synthetic-file-id</cdnattachurl>",
            );
            assert_eq!(
                discover(&message(49), &xml).err().unwrap().to_string(),
                expected
            );
        }
        for transport in ["", "<cdnattachurl/>"] {
            let xml = file_message_xml("<encryver>0</encryver>", transport);
            assert_eq!(
                discover(&message(49), &xml).err().unwrap().to_string(),
                "unsupported_attachment_transport"
            );
        }
        let xml = file_message_xml(
            "<encryver>0</encryver>",
            "<cdnattachurl>synthetic-file-id</cdnattachurl>",
        )
        .replace("<type>6</type>", "<type>74</type>");
        assert_eq!(
            discover(&message(49), &xml).err().unwrap().to_string(),
            "unsupported_application_media"
        );
    }
    fn message(kind: i64) -> wechat_profile::Message {
        wechat_profile::Message {
            id: wechat_profile::SourceMessageId {
                database: "message/message_0.db".into(),
                table: "Msg_synthetic".into(),
                local_id: "1".into(),
            },
            server_message_id: Some("18446744073709551615".into()),
            server_id_signed: None,
            peer: Some("synthetic".into()),
            sender: Some("synthetic".into()),
            outgoing: Some(false),
            message_type: kind,
            local_type: kind.to_string(),
            create_time: 1,
            sort_seq: None,
            content: wechat_profile::DecodedField {
                text: None,
                state: wechat_profile::DecodeState::Null,
                compression_flag: None,
            },
            source: wechat_profile::DecodedField {
                text: None,
                state: wechat_profile::DecodeState::Null,
                compression_flag: None,
            },
            raw_fields: Default::default(),
        }
    }
    #[test]
    fn image_variants_are_distinct_and_decodable() {
        let sizing = ImageVariantSizing::DownscaleOnly;
        let mut source = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(800, 600)
            .write_to(&mut source, image::ImageFormat::Png)
            .unwrap();
        let raw = source.into_inner();
        let (a, b, c) =
            image_variants(&raw, None, None, sizing, ImageSendQuality::Standard).unwrap();
        assert!(image_variants(&a, Some(raw), None, sizing, ImageSendQuality::Standard).is_err());
        assert!(image_variants(
            &a,
            None,
            Some(vec![0; 65521]),
            sizing,
            ImageSendQuality::Standard
        )
        .is_err());
        for bytes in [&a, &b, &c] {
            assert!(bytes.len() <= 65520);
            wechat_protocol::media::inspect_image(bytes).unwrap();
        }
        assert_ne!(digest(&a), digest(&c));
    }
    #[test]
    fn image_variants_do_not_upscale_a_small_png() {
        let mut noise = 1u32;
        let pixels = image::RgbImage::from_fn(422, 415, |x, y| {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            if (x + y).is_multiple_of(10) {
                let [red, green, blue, _] = noise.to_le_bytes();
                image::Rgb([red, green, blue])
            } else {
                image::Rgb([128; 3])
            }
        });
        let mut source = std::io::Cursor::new(vec![]);
        pixels
            .write_to(&mut source, image::ImageFormat::Png)
            .unwrap();

        let (original, standard, thumbnail) = image_variants(
            source.get_ref(),
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Standard,
        )
        .unwrap();
        let original_size = wechat_protocol::media::inspect_image(&original).unwrap();
        assert!(original_size.width <= 422 && original_size.height <= 415);
        PreparedImageUpload::with_material(
            &original,
            &standard,
            &thumbnail,
            "noise.png",
            "filehelper",
            &[1; 16],
            "0123456789abcdef0123456789abcdef",
        )
        .unwrap();
    }
    fn photo(width: u32, height: u32, format: image::ImageFormat) -> Vec<u8> {
        let pixels = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x / 16) as u8, (y / 16) as u8, ((x + y) / 32) as u8])
        });
        let mut source = std::io::Cursor::new(vec![]);
        pixels.write_to(&mut source, format).unwrap();
        source.into_inner()
    }
    fn prepared(original: &[u8], standard: &[u8], thumbnail: &[u8]) -> PreparedImageUpload {
        PreparedImageUpload::with_material(
            original,
            standard,
            thumbnail,
            "original.jpg",
            "filehelper",
            &[2; 16],
            "0123456789abcdef0123456789abcdef",
        )
        .unwrap()
    }
    fn original_variants(source: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        image_variants(
            source,
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Original,
        )
        .unwrap()
    }
    #[test]
    fn original_image_quality_sends_a_large_jpeg_unchanged() {
        // 24 million pixels and a 6,000-pixel edge: beyond both the full-decode
        // and the preview limits, and far beyond 65,520 bytes.
        let source = photo(6000, 4000, image::ImageFormat::Jpeg);
        assert!(source.len() > 65520);
        let (original, standard, thumbnail) = original_variants(&source);
        assert_eq!(original, source);
        let upload = prepared(&original, &standard, &thumbnail);
        assert_eq!((upload.width, upload.height), (6000, 4000));
        assert_eq!((upload.standard.width, upload.standard.height), (640, 427));
        assert!(standard.len() <= 65520 && thumbnail.len() <= 65520);
        // The same source without the option keeps the compact original.
        let (compact, ..) = image_variants(
            &source,
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Standard,
        )
        .unwrap();
        assert!(compact.len() <= 65520 && compact != source);
    }
    #[test]
    fn original_image_quality_converts_other_formats_at_full_resolution() {
        let source = photo(2048, 1536, image::ImageFormat::Png);
        let (original, standard, thumbnail) = original_variants(&source);
        assert_eq!(
            image::guess_format(&original).unwrap(),
            image::ImageFormat::Jpeg
        );
        let upload = prepared(&original, &standard, &thumbnail);
        assert_eq!((upload.width, upload.height), (2048, 1536));
        assert!(original.len() > 65520);
    }
    #[test]
    fn original_image_previews_follow_exif_orientation() {
        let mut source = photo(400, 200, image::ImageFormat::Jpeg);
        // APP1 Exif segment whose only entry is Orientation = 6 (rotate 90 degrees).
        let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
        exif.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut segment = vec![0xff, 0xe1];
        segment.extend(((exif.len() + 2) as u16).to_be_bytes());
        segment.extend(exif);
        source.splice(2..2, segment);
        let (original, standard, thumbnail) = original_variants(&source);
        assert_eq!(original, source);
        let upload = prepared(&original, &standard, &thumbnail);
        assert_eq!((upload.width, upload.height), (400, 200));
        assert_eq!((upload.standard.width, upload.standard.height), (200, 400));
        assert_eq!((upload.thumbnail.width, upload.thumbnail.height), (80, 160));
    }
    #[test]
    fn image_send_quality_defaults_to_standard() {
        assert_eq!(ImageSendQuality::default(), ImageSendQuality::Standard);
    }
    #[test]
    fn standard_image_quality_hashes_like_an_omitted_one() {
        let mut plan = file_plan();
        plan.request.kind = MediaKind::Image;
        let hash = |request: &MediaSendRequest| {
            media_request_hash(request, "source", None, None, None).unwrap()
        };
        let omitted = hash(&plan.request);
        plan.request.image_quality = Some(ImageSendQuality::Standard);
        assert_eq!(omitted, hash(&plan.request));
        plan.request.image_quality = Some(ImageSendQuality::Original);
        assert_ne!(omitted, hash(&plan.request));
        plan.request.kind = MediaKind::File;
        assert!(validate_send_source_sizes(&plan.request, 1, None, None).is_err());
    }
    #[test]
    fn image_writeback_preserves_legacy_variant_sizing() {
        let mut serialized = serde_json::to_value(file_plan()).unwrap();
        serialized
            .as_object_mut()
            .unwrap()
            .remove("image_variant_sizing");
        let plan: SendPlan = serde_json::from_value(serialized).unwrap();
        let mut source = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(80, 60)
            .write_to(&mut source, image::ImageFormat::Png)
            .unwrap();
        let (original, standard, thumbnail) = image_variants(
            source.get_ref(),
            None,
            None,
            plan.image_variant_sizing,
            ImageSendQuality::Standard,
        )
        .unwrap();
        for (bytes, dimensions) in [
            (&original, (1280, 960)),
            (&standard, (640, 480)),
            (&thumbnail, (160, 120)),
        ] {
            let size = wechat_protocol::media::inspect_image(bytes).unwrap();
            assert_eq!((size.width, size.height), dimensions);
        }
    }
    #[test]
    fn large_jpeg_preparation_scales_before_allocating_output_pixels() {
        for compressed in [
            include_bytes!("../tests/fixtures/send-images/50mp-baseline.jpg.zst").as_slice(),
            include_bytes!("../tests/fixtures/send-images/50mp-progressive.jpg.zst").as_slice(),
        ] {
            let source = zstd::stream::decode_all(compressed).unwrap();
            let decoded = decode_send_image(&source).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (1532, 2040));
            assert!(decoded.as_bytes().len() < 10 * 1024 * 1024);
            let top = decoded.to_rgb8().get_pixel(0, 0).0;
            assert!(top[2] > top[0] + 100, "lost the synthetic blue pixels");
            let (original, standard, thumbnail) = image_variants(
                &source,
                None,
                None,
                ImageVariantSizing::DownscaleOnly,
                ImageSendQuality::Standard,
            )
            .unwrap();
            for (bytes, edge) in [(&original, 1280), (&standard, 640), (&thumbnail, 160)] {
                let inspected = wechat_protocol::media::inspect_image(bytes).unwrap();
                assert!(inspected.width <= edge && inspected.height <= edge);
                assert!(bytes.len() <= 65520);
            }
            assert_ne!(digest(&source), digest(&original));
            assert!(decode_send_image(&source[..source.len() / 2]).is_err());
        }
    }
    #[test]
    fn image_source_limits_are_checked_before_decoding_pixels() {
        let source = zstd::stream::decode_all(
            include_bytes!("../tests/fixtures/send-images/50mp-baseline.jpg.zst").as_slice(),
        )
        .unwrap();
        let marker = source.windows(2).position(|b| b == [0xff, 0xc0]).unwrap();
        for (width, height) in [(8192u16, 8192u16), (8193, 100)] {
            let mut oversized = source.clone();
            oversized[marker + 5..marker + 7].copy_from_slice(&height.to_be_bytes());
            oversized[marker + 7..marker + 9].copy_from_slice(&width.to_be_bytes());
            let error = decode_send_image(&oversized).unwrap_err();
            assert_eq!(classify_error(&error), "image_decode_limit");
        }
        let mut oversized_png = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_luma8(4097, 4096)
            .write_to(&mut oversized_png, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(
            classify_error(&decode_send_image(oversized_png.get_ref()).unwrap_err()),
            "image_decode_limit"
        );
        assert_eq!(
            classify_error(&image_decode_error(image::ImageError::Limits(
                image::error::LimitError::from_kind(
                    image::error::LimitErrorKind::InsufficientMemory
                )
            ))),
            "image_decode_limit"
        );
    }
    #[test]
    fn large_grayscale_jpeg_preparation_retains_luminance() {
        let source = zstd::stream::decode_all(
            include_bytes!("../tests/fixtures/send-images/50mp-gray.jpg.zst").as_slice(),
        )
        .unwrap();
        let decoded = decode_send_image(&source).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1532, 2040));
        assert_eq!(decoded.as_luma8().unwrap().get_pixel(0, 0).0, [128]);
        let (original, _, _) = image_variants(
            &source,
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Standard,
        )
        .unwrap();
        wechat_protocol::media::inspect_image(&original).unwrap();
    }
    #[test]
    fn small_jpeg_source_bytes_are_still_preserved() {
        let mut source = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(80, 60)
            .write_to(&mut source, image::ImageFormat::Jpeg)
            .unwrap();
        let source = source.into_inner();
        let (original, standard, thumbnail) = image_variants(
            &source,
            None,
            None,
            ImageVariantSizing::DownscaleOnly,
            ImageSendQuality::Standard,
        )
        .unwrap();
        assert_eq!(source, original);
        for variant in [&standard, &thumbnail] {
            let size = wechat_protocol::media::inspect_image(variant).unwrap();
            assert_eq!((size.width, size.height), (80, 60));
        }
    }
    fn synthetic_image_upload() -> UploadedImage {
        let uploaded = |id: &str, quality, key: u8, size: u32, width, height| UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: id.into(),
                aes_key: vec![key; 16],
                quality,
                expected_bytes: Some(size as u64),
                expected_md5: Some("0".repeat(32)),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: size,
            md5: "0".repeat(32),
            sha256: "0".repeat(64),
            file_name: "synthetic.jpg".into(),
            width: Some(width),
            height: Some(height),
        };
        UploadedImage {
            original: Some(uploaded(
                "original<&\"id",
                MediaQuality::Original,
                1,
                100,
                80,
                60,
            )),
            standard: uploaded("standard", MediaQuality::Standard, 1, 60, 40, 30),
            thumbnail: uploaded("thumbnail", MediaQuality::Thumbnail, 2, 20, 20, 15),
        }
    }
    #[test]
    fn image_receipts_keep_advertised_variants_across_replay_and_local_repair() {
        let image = synthetic_image_upload();
        let legacy: ImageUploadReceipt =
            serde_json::from_value(serde_json::to_value(&image).unwrap()).unwrap();
        assert!(legacy.uploaded.original.is_some());
        assert!(legacy.unadvertised_original.is_none());
        assert_eq!(
            discover(
                &message(3),
                &wechat_protocol::media_send::local_image_xml(&legacy.uploaded).unwrap()
            )
            .unwrap()
            .len(),
            3
        );
        for advertised in [false, true] {
            // Both the old original-only receipts and the earlier standard-only
            // receipts keep their advertised variants and all carrier readbacks.
            let mut old = serde_json::to_value(&image).unwrap();
            old["original_advertised"] = advertised.into();
            let old: ImageUploadReceipt = serde_json::from_value(old).unwrap();
            assert_eq!(old.uploaded.original.is_some(), advertised);
            assert_eq!(old.unadvertised_original.is_some(), !advertised);
            assert_eq!(old.variants_for_verification().count(), 3);
            let quality = if advertised {
                ImageSendQuality::Original
            } else {
                ImageSendQuality::Standard
            };
            let receipt = ImageUploadReceipt::new(image.clone(), quality).unwrap();
            let saved = serde_json::to_value(&receipt).unwrap();
            assert!(saved.get("original_advertised").is_none());
            assert_eq!(saved["original"].is_null(), !advertised);
            let replayed: ImageUploadReceipt = serde_json::from_value(saved).unwrap();
            assert_eq!(replayed.uploaded.original.is_some(), advertised);
            assert_eq!(replayed.unadvertised_original.is_some(), !advertised);
            assert_eq!(replayed.variants_for_verification().count(), 3);
            let variants = discover(
                &message(3),
                &wechat_protocol::media_send::local_image_xml(&replayed.uploaded).unwrap(),
            )
            .unwrap()
            .into_iter()
            .map(|entry| entry.1)
            .collect::<Vec<_>>();
            assert_eq!(variants.contains(&MediaVariant::Original), advertised);
            assert!(variants.contains(&MediaVariant::Standard));
            assert!(variants.contains(&MediaVariant::Thumbnail));
        }
        let mut standard = image;
        standard.original = None;
        assert!(ImageUploadReceipt::new(standard.clone(), ImageSendQuality::Original).is_err());
        assert!(
            ImageUploadReceipt::new(standard, ImageSendQuality::Standard)
                .unwrap()
                .uploaded
                .original
                .is_none()
        );
    }
    #[test]
    fn accepted_local_xml_preserves_distinct_variants_and_escapes_opaque_ids() {
        let image = synthetic_image_upload();
        let xml = wechat_protocol::media_send::local_image_xml(&image).unwrap();
        let plans = discover(&message(3), &xml).unwrap();
        assert_eq!(plans.len(), 3);
        for ((_, variant, plan, _), id, size, key) in plans
            .into_iter()
            .zip(["original<&\"id", "standard", "thumbnail"])
            .zip([100, 60, 20])
            .zip([1, 1, 2])
            .map(|(((plan, id), size), key)| (plan, id, size, key))
        {
            let DownloadPlan::Cdn { descriptor } = plan else {
                panic!()
            };
            assert_eq!(descriptor.file_id, id);
            assert_eq!(descriptor.expected_bytes, Some(size));
            assert_eq!(descriptor.aes_key, vec![key; 16]);
            assert_ne!(variant, MediaVariant::Best);
        }
        let voice = wechat_protocol::media_send::local_voice_xml(200, 1000).unwrap();
        assert_eq!(discover(&message(34), &voice).unwrap().len(), 2);
    }
    #[test]
    fn video_thumbnail_is_a_distinct_tuple_and_never_validated_as_mp4() {
        let plans=discover(&message(43),"<msg><videomsg cdnvideourl=\"normal-id\" aeskey=\"01010101010101010101010101010101\" length=\"100\" cdnthumburl=\"thumbnail-id\" cdnthumbaeskey=\"02020202020202020202020202020202\" cdnthumblength=\"200\"/></msg>").unwrap();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[1].1, MediaVariant::Thumbnail);
        let DownloadPlan::Cdn { descriptor } = &plans[1].2 else {
            panic!()
        };
        assert_eq!(descriptor.quality, MediaQuality::Thumbnail);
        assert_eq!(descriptor.expected_bytes, Some(200));
        assert_eq!(descriptor.aes_key, vec![2; 16]);
        let mut output = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(8, 6)
            .write_to(&mut output, image::ImageFormat::Jpeg)
            .unwrap();
        let jpeg = output.into_inner();
        assert_eq!(
            validate_asset_bytes(MediaKind::Video, MediaVariant::Thumbnail, &jpeg)
                .unwrap()
                .0,
            "image/jpeg"
        );
        assert!(validate_asset_bytes(MediaKind::Video, MediaVariant::Normal, &jpeg).is_err());
        assert!(validate_asset_bytes(
            MediaKind::Video,
            MediaVariant::Thumbnail,
            b"\0\0\0\x18ftypisomsynthetic"
        )
        .is_err());
    }
    #[test]
    fn raw_and_normal_video_tuples_remain_separate() {
        let plans=discover(&message(43),"<msg><videomsg cdnvideourl=\"normal-id\" aeskey=\"01010101010101010101010101010101\" length=\"100\" cdnrawvideourl=\"original-id\" cdnrawvideoaeskey=\"02020202020202020202020202020202\" rawlength=\"200\"/></msg>").unwrap();
        assert_eq!(plans.len(), 2);
        match &plans[1].2 {
            DownloadPlan::Cdn { descriptor } => {
                assert_eq!(descriptor.file_id, "original-id");
                assert_eq!(descriptor.expected_bytes, Some(200));
                assert_eq!(descriptor.aes_key, vec![2; 16]);
            }
            _ => panic!(),
        }
    }
    #[test]
    fn pcm_wav_fast_path_checks_format_chunks_padding_and_truncation() {
        let mut wav = b"RIFF".to_vec();
        wav.extend([0; 4]);
        wav.extend(b"WAVEJUNK");
        wav.extend(1u32.to_le_bytes());
        wav.extend([77, 0]);
        wav.extend(b"fmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]);
        wav.extend(16000u32.to_le_bytes());
        wav.extend(32000u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(4u32.to_le_bytes());
        wav.extend([0, 128, 255, 127]);
        let length = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&length.to_le_bytes());
        assert_eq!(pcm16k_wav(&wav).unwrap(), Some(vec![i16::MIN, i16::MAX]));
        for n in 12..wav.len() {
            assert!(pcm16k_wav(&wav[..n]).is_err());
        }
        let mut stereo = wav.clone();
        stereo[32] = 2;
        assert!(pcm16k_wav(&stereo).unwrap().is_none());
        let mut truncated_chunk = wav.clone();
        truncated_chunk[50..54].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(pcm16k_wav(&truncated_chunk).is_err());
    }
    #[test]
    fn service_errors_expose_only_fixed_stage_and_whole_numeric_codes() {
        use wechat_protocol::{Service, ServiceRejected};
        let expired_auth =
            anyhow::Error::new(ServiceRejected::new(Service::CdnBootstrap, -13)).context("media");
        assert_eq!(service_diagnostic(&expired_auth), Some(("bootstrap", -13)));
        assert_eq!(classify_error(&expired_auth), "auth_required");
        let denied = anyhow::anyhow!("CDN HTTP status 403");
        assert_eq!(classify_error(&denied), "media_service_rejected");
        for status in [408, 429, 503] {
            assert_eq!(
                classify_error(&anyhow::anyhow!("CDN HTTP status {status}")),
                "transport_unavailable"
            );
        }
        // Message text alone is not a service diagnostic.
        assert!(service_diagnostic(&anyhow::anyhow!("CDN bootstrap returned -13")).is_none());
        assert!(service_diagnostic(&anyhow::anyhow!(
            "CDN HTTP status 403 https://secret.invalid"
        ))
        .is_none());
        assert_eq!(
            service_diagnostic(&ServiceRejected::new(Service::Room, 4).into()),
            None,
            "boundaries outside media have no media stage"
        );
        // A large-file CDN rejection names its stage and code instead of falling
        // through to media_processing_failed (#706).
        let large_file =
            anyhow::Error::new(ServiceRejected::new(Service::LargeFileUpload, -5103015))
                .context("uploading");
        assert_eq!(
            service_diagnostic(&large_file),
            Some(("large_file_upload", -5103015))
        );
        assert_eq!(classify_error(&large_file), "media_service_rejected");
        let stopped = anyhow::Error::new(ServiceRejected::new(Service::LargeFileUpload, -5103015))
            .context(wechat_protocol::media::LargeFileUploadFailure {
                phase: "uploadblock",
                block: Some(2),
                attempts: 1,
                server_retries: 3,
                cause: wechat_protocol::media::LargeFileUploadCause::ServiceRejected,
            });
        assert_eq!(
            service_diagnostic(&stopped),
            Some(("large_file_upload", -5103015))
        );
        assert_eq!(classify_error(&stopped), "media_service_rejected");
        assert_eq!(
            cdn_upload_failure(&stopped),
            Some(json!({
                "phase": "uploadblock",
                "block": 2,
                "attempts": 1,
                "serverRetries": 3,
                "cause": "service_rejected",
            }))
        );
        // A tag on a transport failure keeps its retryable classification.
        let dropped = anyhow::anyhow!("connection closed before message completed").context(
            wechat_protocol::media::LargeFileUploadFailure {
                phase: "uploadblock",
                block: Some(7),
                attempts: 5,
                server_retries: 0,
                cause: wechat_protocol::media::LargeFileUploadCause::Transport,
            },
        );
        assert_eq!(classify_error(&dropped), "transport_unavailable");
        assert!(cdn_upload_failure(&anyhow::anyhow!("other")).is_none());
        let nested = anyhow::anyhow!("connection closed before message completed")
            .context("opaque request wrapper");
        assert_eq!(classify_error(&nested), "transport_unavailable");
    }
    #[test]
    fn image_validation_errors_expose_only_exact_fixed_codes() {
        for code in [
            "image_decode_failed",
            "image_decode_limit",
            "jpeg_trailer_missing",
            "png_trailer_missing",
            "gif_trailer_missing",
            "webp_length_invalid",
        ] {
            let error = anyhow::anyhow!("{code}").context("opaque validation wrapper");
            assert_eq!(classify_error(&error), code);
        }
        assert_eq!(
            classify_error(&anyhow::anyhow!(
                "image_decode_failed https://private.invalid/image"
            )),
            "media_processing_failed"
        );
    }
    #[test]
    fn voice_notes_split_only_beyond_sixty_seconds() {
        let max = wechat_protocol::silk::MAX_SAMPLES;
        assert_eq!(max, 60 * 16000);
        let notes = |total: usize| {
            let size = voice_note_samples(total);
            assert!(size <= max, "{total}");
            let lengths = vec![0i16; total]
                .chunks(size)
                .map(<[i16]>::len)
                .collect::<Vec<_>>();
            assert_eq!(lengths.iter().sum::<usize>(), total);
            lengths
        };
        assert_eq!(notes(1), [1]);
        assert_eq!(notes(10 * 16000), [10 * 16000]);
        assert_eq!(notes(30 * 16000), [30 * 16000]);
        assert_eq!(notes(max), [max]);
        // Just over the limit: two equal halves, not 60 s plus a sliver.
        assert_eq!(notes(max + 320), [max / 2 + 160, max / 2 + 160]);
        assert_eq!(notes(90 * 16000), [45 * 16000, 45 * 16000]);
        assert_eq!(notes(300 * 16000), [max; 5]);
        assert_eq!(notes(300 * 16000 - 1).len(), 5);
    }
    #[test]
    fn fresh_audio_uses_independent_codec() {
        let pcm = (0..16000)
            .map(|i| ((i as f64 * 440.0 * std::f64::consts::TAU / 16000.0).sin() * 12000.0) as i16)
            .collect::<Vec<_>>();
        let silk = wechat_protocol::silk::encode(&pcm).unwrap();
        let decoded = audio_pcm(&silk, || Ok(())).unwrap();
        assert_eq!(decoded.len(), 16000);
    }
    #[test]
    fn voice_sources_include_opus_caf_and_amr() {
        // Newer FFmpeg muxers cannot write Opus into CAF; ALAC still covers the container.
        let encoded = |codec: &str, format: &str| {
            let dir = wechat_platform::private_tempdir("wechat-voice-source-test-").unwrap();
            let path = dir.path().join("source");
            assert!(std::process::Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=1",
                    "-ar",
                    "48000",
                    "-c:a",
                    codec,
                    "-f",
                    format,
                ])
                .arg(&path)
                .status()
                .unwrap()
                .success());
            std::fs::read(path).unwrap()
        };
        // AMR storage format: magic, then fifty 20 ms speech frames of one mode.
        let amr = |magic: &[u8], frame_header: u8, payload: usize| {
            let mut file = magic.to_vec();
            for _ in 0..50 {
                file.push(frame_header);
                file.resize(file.len() + payload, 0);
            }
            file
        };
        for (name, source) in [
            ("ogg opus", encoded("libopus", "ogg")),
            ("webm opus", encoded("libopus", "webm")),
            ("caf alac", encoded("alac", "caf")),
            ("amr-nb", amr(b"#!AMR\n", 0x3c, 31)),
            ("amr-wb", amr(b"#!AMR-WB\n", 0x44, 60)),
        ] {
            let pcm = audio_pcm(&source, || Ok(())).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert!(pcm.len().abs_diff(16000) <= 800, "{name}: {}", pcm.len());
        }
    }

    #[test]
    fn wecom_tp_media_discovery_supports_images_files_videos_stickers_and_im_chatroom() {
        let mut msg = message(3);
        msg.peer = Some("100001@im.chatroom".into());
        msg.sender = Some("200001@openim".into());
        let image_xml = concat!(
            "200001@openim:\n",
            "<msg><img aeskey=\"01010101010101010101010101010101\" encryver=\"0\" ",
            "cdnthumbaeskey=\"\" cdnthumburl=\"\" cdnthumblength=\"0\" cdnmidimgurl=\"\" length=\"0\" ",
            "tphdurl=\"https://wwfile.work.weixin.qq.com/cgi-bin/download?f=hd&amp;t=tok&amp;p=1\" tphdlength=\"500\" ",
            "tpurl=\"https://wwfile.work.weixin.qq.com/cgi-bin/download?f=std&amp;t=tok&amp;p=2\" tplength=\"300\" ",
            "tpthumburl=\"https://wwfile.work.weixin.qq.com/cgi-bin/download?f=th&amp;t=tok&amp;p=3\" tpthumblength=\"100\" ",
            "tpthumbaeskey=\"02020202020202020202020202020202\" ",
            "tpauthkey=\"3044020100043d\" md5=\"0123456789abcdef0123456789abcdef\"/></msg>"
        );
        let plans = discover(&msg, image_xml).unwrap();
        assert_eq!(plans.len(), 3);
        for (
            (kind, variant, plan, _),
            expected_variant,
            expected_len,
            expected_key,
            expected_strict,
            expected_md5,
        ) in plans
            .into_iter()
            .zip([
                (
                    MediaVariant::Original,
                    500,
                    1u8,
                    true,
                    Some("0123456789abcdef0123456789abcdef"),
                ),
                (MediaVariant::Standard, 300, 1u8, false, None),
                (MediaVariant::Thumbnail, 100, 2u8, false, None),
            ])
            .map(|(p, (v, l, k, s, m))| (p, v, l, k, s, m))
        {
            assert_eq!(kind, MediaKind::Image);
            assert_eq!(variant, expected_variant);
            let DownloadPlan::TpHttp { descriptor } = plan else {
                panic!("expected TpHttp plan");
            };
            assert_eq!(descriptor.expected_bytes, Some(expected_len));
            assert_eq!(descriptor.aes_key, vec![expected_key; 16]);
            assert_eq!(descriptor.auth_key, "3044020100043d");
            assert_eq!(descriptor.strict_size, expected_strict);
            assert_eq!(descriptor.expected_md5.as_deref(), expected_md5);
            assert_eq!(
                automatic::advertised_length(&DownloadPlan::TpHttp { descriptor }),
                Some(expected_len)
            );
        }

        // Empty tpthumbaeskey falls back to aeskey.
        let fallback_thumb = image_xml.replace("02020202020202020202020202020202", "");
        let plans = discover(&msg, &fallback_thumb).unwrap();
        let DownloadPlan::TpHttp { descriptor } = &plans[2].2 else {
            panic!("expected TpHttp thumbnail");
        };
        assert_eq!(descriptor.aes_key, vec![1u8; 16]);

        // WeCom file (type 49 subtype 6) with empty cdnattachurl + tpurl + tpauthkey + encryver=0.
        let mut file_msg = message(49);
        file_msg.peer = Some("100001@im.chatroom".into());
        file_msg.sender = Some("200001@openim".into());
        let file_xml = concat!(
            "200001@openim:\n",
            "<msg><appmsg><title><![CDATA[report.xlsx]]></title><type>6</type>",
            "<md5><![CDATA[0123456789abcdef0123456789abcdef]]></md5>",
            "<appattach><totallen><![CDATA[65124]]></totallen><attachid /><fileext><![CDATA[xlsx]]></fileext>",
            "<cdnattachurl /><aeskey><![CDATA[03030303030303030303030303030303]]></aeskey><encryver>0</encryver>",
            "<tpurl><![CDATA[https://wwfile.work.weixin.qq.com/cgi-bin/download?f=doc&t=tok&p=5]]></tpurl>",
            "<tpauthkey><![CDATA[3044020100043d]]></tpauthkey></appattach></appmsg></msg>"
        );
        let plans = discover(&file_msg, file_xml).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].0, MediaKind::File);
        assert_eq!(plans[0].1, MediaVariant::Original);
        assert_eq!(plans[0].3.as_deref(), Some("report.xlsx"));
        let DownloadPlan::TpHttp { descriptor } = &plans[0].2 else {
            panic!("expected TpHttp file plan");
        };
        assert_eq!(descriptor.quality, MediaQuality::File);
        assert_eq!(descriptor.expected_bytes, Some(65124));
        assert_eq!(descriptor.aes_key, vec![3u8; 16]);
        assert_eq!(
            descriptor.expected_md5.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert!(descriptor.strict_size);

        // Large WeCom file selects LargeFile quality.
        let big_len = wechat_protocol::media::MAX_CDN_TRANSFER_BYTES + 1;
        let big_file_xml = file_xml.replace("65124", &big_len.to_string());
        let big_plans = discover(&file_msg, &big_file_xml).unwrap();
        let DownloadPlan::TpHttp { descriptor } = &big_plans[0].2 else {
            panic!("expected TpHttp large file plan");
        };
        assert_eq!(descriptor.quality, MediaQuality::LargeFile);

        // Untrusted host or missing tpauthkey fails closed.
        let bad_host = file_xml.replace("wwfile.work.weixin.qq.com", "127.0.0.1");
        assert_eq!(
            discover(&file_msg, &bad_host).err().unwrap().to_string(),
            "tp_media_source_not_allowed"
        );
        let no_auth = file_xml.replace("<tpauthkey><![CDATA[3044020100043d]]></tpauthkey>", "");
        assert_eq!(
            discover(&file_msg, &no_auth).err().unwrap().to_string(),
            "unsupported_attachment_transport"
        );

        // WeCom video (type 43).
        let video_xml = concat!(
            "<msg><videomsg length=\"4096\" md5=\"0123456789abcdef0123456789abcdef\" ",
            "aeskey=\"04040404040404040404040404040404\" ",
            "tpvideourl=\"https://wwfile.work.weixin.qq.com/cgi-bin/download?f=v&amp;t=tok&amp;p=4\" ",
            "tpthumburl=\"https://wwfile.work.weixin.qq.com/cgi-bin/download?f=vt&amp;t=tok&amp;p=3\" ",
            "tpthumblength=\"512\" tpthumbaeskey=\"05050505050505050505050505050505\" ",
            "tpauthkey=\"3044020100043d\"/></msg>"
        );
        let vplans = discover(&message(43), video_xml).unwrap();
        assert_eq!(vplans.len(), 2);
        assert_eq!(vplans[0].1, MediaVariant::Normal);
        assert_eq!(vplans[1].1, MediaVariant::Thumbnail);

        // WeCom sticker (type 47).
        let sticker_xml = concat!(
            "<msg><emoji len=\"1024\" md5=\"0123456789abcdef0123456789abcdef\" ",
            "aeskey=\"06060606060606060606060606060606\" ",
            "tpurl=\"https://wwfile.work.weixin.qq.com/cgi-bin/download?f=e&amp;t=tok&amp;p=19\" ",
            "tpauthkey=\"3044020100043d\"/></msg>"
        );
        let splans = discover(&message(47), sticker_xml).unwrap();
        assert_eq!(splans.len(), 1);
        assert_eq!(splans[0].0, MediaKind::Sticker);
    }

    #[test]
    #[expect(clippy::too_many_lines)]
    fn wecom_tp_download_writes_back_to_official_profile_and_redacts_secrets() {
        use md5::Digest;
        use std::collections::BTreeMap;

        struct MockTpUpstream {
            payloads: BTreeMap<String, Result<Vec<u8>, String>>,
        }
        impl crate::upstream::Upstream for MockTpUpstream {
            fn kind(&self) -> crate::upstream::UpstreamKind {
                crate::upstream::UpstreamKind::Native
            }
            fn download_tp_media(
                &self,
                descriptor: &TpMediaDescriptor,
                _progress: crate::upstream::media::Progress<'_>,
            ) -> Result<wechat_protocol::media::DownloadedMedia> {
                let bytes = match self
                    .payloads
                    .get(&descriptor.url)
                    .context("missing_mock_payload")?
                {
                    Ok(bytes) => bytes.clone(),
                    Err(err) => bail!("{err}"),
                };
                if let Some(expected) = descriptor.expected_md5.as_deref() {
                    let actual = format!("{:x}", md5::Md5::digest(&bytes));
                    ensure!(
                        actual.eq_ignore_ascii_case(expected),
                        "Advertised media checksum mismatch"
                    );
                }
                let md5 = format!("{:x}", md5::Md5::digest(&bytes));
                let sha256 = digest(&bytes);
                let size_matches = descriptor.expected_bytes.map(|n| n == bytes.len() as u64);
                Ok(wechat_protocol::media::DownloadedMedia {
                    bytes,
                    requested_quality: descriptor.quality,
                    substituted_filetype: None,
                    picture_format: None,
                    md5,
                    sha256,
                    advertised_size_matches: size_matches,
                })
            }
            fn download_tp_media_to(
                &self,
                descriptor: &TpMediaDescriptor,
                progress: crate::upstream::media::Progress<'_>,
                sink: &mut (dyn std::io::Write + Send),
            ) -> Result<wechat_protocol::media::DownloadReceipt> {
                let (bytes, receipt) = self.download_tp_media(descriptor, progress)?.into_parts();
                sink.write_all(&bytes)?;
                Ok(receipt)
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.create_account("a").unwrap();

        let make_jpeg = |dim: u32, salt: u32| {
            let mut jpeg = std::io::Cursor::new(Vec::new());
            let img = image::RgbImage::from_fn(dim, dim, |x, y| {
                image::Rgb([
                    ((x * 3 + salt) & 0xff) as u8,
                    ((y * 5 + salt) & 0xff) as u8,
                    (((x ^ y) * 7 + salt) & 0xff) as u8,
                ])
            });
            image::DynamicImage::ImageRgb8(img)
                .write_to(&mut jpeg, image::ImageFormat::Jpeg)
                .unwrap();
            jpeg.into_inner()
        };
        let make_mp4 = |payload: &[u8]| {
            let atom = |kind: &[u8; 4], data: &[u8]| {
                let mut b = ((data.len() + 8) as u32).to_be_bytes().to_vec();
                b.extend_from_slice(kind);
                b.extend_from_slice(data);
                b
            };
            let mut out = Vec::new();
            out.extend(atom(b"ftyp", b"isom\0\0\0\0"));
            out.extend(atom(b"moov", &[0; 8]));
            out.extend(atom(b"mdat", payload));
            out
        };
        let orig_jpeg = make_jpeg(128, 1);
        let std_jpeg = make_jpeg(96, 2);
        let thumb_jpeg = make_jpeg(64, 3);
        let orig_md5 = format!("{:x}", md5::Md5::digest(&orig_jpeg));
        let file_bytes = b"synthetic-xlsx-payload-bytes".to_vec();
        let file_md5 = format!("{:x}", md5::Md5::digest(&file_bytes));
        let video_bytes = make_mp4(b"synthetic-wecom-video-stream");
        let video_md5 = format!("{:x}", md5::Md5::digest(&video_bytes));
        let vthumb_bytes = make_jpeg(48, 4);
        let sticker_bytes = make_jpeg(64, 5);
        let sticker_md5 = format!("{:x}", md5::Md5::digest(&sticker_bytes));

        let orig_url = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=img_hd&t=secret&p=1";
        let img_url = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=img&t=secret&p=2";
        let thumb_url = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=img_th&t=secret&p=3";
        let file_url = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=doc&t=secret&p=5";
        let video_url = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=vid&t=secret&p=4";
        let vthumb_url = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=vth&t=secret&p=4";
        let sticker_url = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=stk&t=secret&p=2";
        let forbidden_url = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=403&t=secret&p=5";
        let room = "490001@im.chatroom";
        let sender = "250001@openim";

        let mut payloads = BTreeMap::new();
        payloads.insert(orig_url.to_string(), Ok(orig_jpeg.clone()));
        payloads.insert(img_url.to_string(), Ok(std_jpeg.clone()));
        payloads.insert(thumb_url.to_string(), Ok(thumb_jpeg.clone()));
        payloads.insert(file_url.to_string(), Ok(file_bytes.clone()));
        payloads.insert(video_url.to_string(), Ok(video_bytes.clone()));
        payloads.insert(vthumb_url.to_string(), Ok(vthumb_bytes.clone()));
        payloads.insert(sticker_url.to_string(), Ok(sticker_bytes.clone()));
        payloads.insert(forbidden_url.to_string(), Err("CDN HTTP status 403".into()));
        let core = Core::with_upstream(store.clone(), None, Arc::new(MockTpUpstream { payloads }))
            .unwrap();

        let password = [42u8; 32];
        let state = wechat_protocol::AccountState {
            schema: 1,
            device: wechat_protocol::DeviceProfile {
                device_id: vec![b'A'; 16],
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 7,
            own_username: "synthetic_self".into(),
            cookie: vec![1; 15],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: wechat_protocol::protobuf::message(&[
                wechat_protocol::protobuf::bytes(
                    1,
                    &wechat_protocol::protobuf::buffer(b"synthetic-a"),
                ),
                wechat_protocol::protobuf::bytes(
                    2,
                    &wechat_protocol::protobuf::buffer(b"synthetic-b"),
                ),
            ])
            .unwrap(),
            key_info: vec![4; 180],
            database_password: password.to_vec(),
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };
        core.test_managed_profile("a", &state).unwrap();

        let img_xml = format!(
            "{sender}:\n<msg><img aeskey=\"01010101010101010101010101010101\" encryver=\"0\" cdnmidimgurl=\"\" length=\"0\" tphdurl=\"{}\" tphdlength=\"{}\" tpurl=\"{}\" tplength=\"{}\" tpthumburl=\"{}\" tpthumblength=\"{}\" tpauthkey=\"3044020100043d\" md5=\"{orig_md5}\"/></msg>",
            orig_url.replace('&', "&amp;"),
            orig_jpeg.len(),
            img_url.replace('&', "&amp;"),
            std_jpeg.len(),
            thumb_url.replace('&', "&amp;"),
            thumb_jpeg.len(),
        );
        let file_xml = format!(
            "{sender}:\n<msg><appmsg><title><![CDATA[summary.xlsx]]></title><type>6</type><md5><![CDATA[{file_md5}]]></md5><appattach><totallen><![CDATA[{}]]></totallen><fileext><![CDATA[xlsx]]></fileext><cdnattachurl /><aeskey><![CDATA[02020202020202020202020202020202]]></aeskey><encryver>0</encryver><tpurl><![CDATA[{file_url}]]></tpurl><tpauthkey><![CDATA[3044020100043d]]></tpauthkey></appattach></appmsg></msg>",
            file_bytes.len()
        );
        let video_xml = format!(
            "{sender}:\n<msg><videomsg aeskey=\"03030303030303030303030303030303\" length=\"{}\" md5=\"{video_md5}\" cdnthumblength=\"0\" tpvideourl=\"{}\" tpthumburl=\"{}\" tpthumblength=\"{}\" tpauthkey=\"3044020100043d\"/></msg>",
            video_bytes.len(),
            video_url.replace('&', "&amp;"),
            vthumb_url.replace('&', "&amp;"),
            vthumb_bytes.len(),
        );
        let sticker_inner = format!(
            "<msg><emoji len=\"{}\" md5=\"{sticker_md5}\" aeskey=\"04040404040404040404040404040404\" tpurl=\"{}\" tpauthkey=\"3044020100043d\"/></msg>",
            sticker_bytes.len(),
            sticker_url.replace('&', "&amp;"),
        );
        let sticker_xml = format!("{sender}:\n{sticker_inner}");
        let quoted_sticker_xml = format!(
            "{sender}:\n<msg><appmsg><type>57</type><title>nice sticker</title><refermsg><type>47</type><svrid>103</svrid><fromusr>{room}</fromusr><chatusr>{sender}</chatusr><content><![CDATA[{sender}:\n{sticker_inner}]]></content></refermsg></appmsg></msg>"
        );
        let expired_cached_file_xml = format!(
            "{sender}:\n<msg><appmsg><title><![CDATA[cached-expired.xlsx]]></title><type>6</type><md5><![CDATA[{file_md5}]]></md5><appattach><totallen><![CDATA[{}]]></totallen><fileext><![CDATA[xlsx]]></fileext><cdnattachurl /><aeskey><![CDATA[02020202020202020202020202020202]]></aeskey><encryver>0</encryver><expiretime>1</expiretime><tpurl><![CDATA[{forbidden_url}]]></tpurl><tpauthkey><![CDATA[3044020100043d]]></tpauthkey></appattach></appmsg></msg>",
            file_bytes.len()
        );
        let forbidden_file_xml = format!(
            "{sender}:\n<msg><appmsg><title><![CDATA[rejected.xlsx]]></title><type>6</type><md5><![CDATA[aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa]]></md5><appattach><totallen><![CDATA[128]]></totallen><fileext><![CDATA[xlsx]]></fileext><cdnattachurl /><aeskey><![CDATA[02020202020202020202020202020202]]></aeskey><encryver>0</encryver><tpurl><![CDATA[{forbidden_url}]]></tpurl><tpauthkey><![CDATA[3044020100043d]]></tpauthkey></appattach></appmsg></msg>"
        );
        let add_cmd = |kind: u32, body: &str, sid: u64, time: u32| wechat_protocol::SyncCommand {
            id: 5,
            payload: wechat_protocol::protobuf::message(&[
                wechat_protocol::protobuf::uint(1, 1),
                wechat_protocol::protobuf::bytes(
                    2,
                    &wechat_protocol::protobuf::bytes(1, room.as_bytes()),
                ),
                wechat_protocol::protobuf::bytes(
                    3,
                    &wechat_protocol::protobuf::bytes(1, b"synthetic_self"),
                ),
                wechat_protocol::protobuf::uint(4, u64::from(kind)),
                wechat_protocol::protobuf::bytes(
                    5,
                    &wechat_protocol::protobuf::bytes(1, body.as_bytes()),
                ),
                wechat_protocol::protobuf::uint(6, 0),
                wechat_protocol::protobuf::uint(7, 0),
                wechat_protocol::protobuf::bytes(8, &wechat_protocol::protobuf::buffer(b"")),
                wechat_protocol::protobuf::uint(9, u64::from(time)),
                wechat_protocol::protobuf::bytes(10, b"<msgsource/>"),
                wechat_protocol::protobuf::uint(12, sid),
                wechat_protocol::protobuf::uint(13, 9),
            ])
            .unwrap(),
        };
        for (idx, (kind, body, sid, time)) in [
            (3u32, img_xml.as_str(), 100u64, 1_700_000_000u32),
            (49, file_xml.as_str(), 101, 1_700_000_001),
            (43, video_xml.as_str(), 102, 1_700_000_002),
            (47, sticker_xml.as_str(), 103, 1_700_000_003),
            (49, quoted_sticker_xml.as_str(), 104, 1_700_000_004),
            (49, expired_cached_file_xml.as_str(), 105, 1_700_000_005),
            (49, forbidden_file_xml.as_str(), 106, 1_700_000_006),
        ]
        .into_iter()
        .enumerate()
        {
            core.apply_received_sync_command(
                "a",
                &add_cmd(kind, body, sid, time),
                &format!("tp-sync-{idx}"),
                "live",
            )
            .unwrap();
        }

        let messages = core.messages("a", room, Some(20), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .clone();
        let find_msg = |sid: &str| {
            messages
                .iter()
                .find(|m| m["serverId"].as_str() == Some(sid))
                .unwrap()
                .clone()
        };
        // Every synced @im.chatroom message strips the group envelope and attributes @openim sender.
        for sid in ["100", "101", "102", "103", "104", "105", "106"] {
            assert_eq!(
                find_msg(sid)["senderId"].as_str(),
                Some(sender),
                "sid={sid}"
            );
        }
        assert_eq!(find_msg("104")["quote"]["state"].as_str(), Some("embedded"));
        assert_eq!(
            find_msg("104")["quote"]["embeddedSticker"].as_bool(),
            Some(true)
        );

        let run_download = |asset_id: &str, job_id: &str| {
            let hash = digest(asset_id.as_bytes());
            core.store
                .create_media_job(
                    "a",
                    job_id,
                    &format!("download:{asset_id}"),
                    &hash,
                    "download",
                    &json!({"assetId": asset_id, "completedBytes": 0}),
                    b"",
                )
                .unwrap();
            core.perform_download("a", job_id)
        };

        // 1. Image (Original + Standard + Thumbnail), File, Video (Normal + Thumbnail via tpthumblength), Sticker.
        for (sid, expected_variants) in [
            (
                "100",
                vec![
                    (MediaVariant::Original, orig_jpeg.as_slice(), true),
                    (MediaVariant::Standard, std_jpeg.as_slice(), true),
                    (MediaVariant::Thumbnail, thumb_jpeg.as_slice(), true),
                ],
            ),
            (
                "101",
                vec![(MediaVariant::Original, file_bytes.as_slice(), true)],
            ),
            (
                "102",
                vec![
                    (MediaVariant::Normal, video_bytes.as_slice(), true),
                    (MediaVariant::Thumbnail, vthumb_bytes.as_slice(), true),
                ],
            ),
            (
                "103",
                vec![(MediaVariant::Original, sticker_bytes.as_slice(), false)],
            ),
            (
                "104",
                vec![(MediaVariant::Original, sticker_bytes.as_slice(), false)],
            ),
        ] {
            let id = find_msg(sid)["id"].as_str().unwrap().to_string();
            let assets = core.media_assets("a", &id).unwrap();
            assert_eq!(assets.len(), expected_variants.len(), "sid={sid}");
            let serialized = serde_json::to_string(&assets).unwrap();
            assert!(!serialized.contains("wwfile.work.weixin.qq.com"));
            assert!(!serialized.contains("3044020100043d"));
            for (variant, expected_bytes, expect_writeback) in expected_variants {
                let asset = assets.iter().find(|a| a.variant == variant).unwrap();
                run_download(&asset.id, &format!("job_tp_{sid}_{variant:?}")).unwrap();
                let done = core.media_asset("a", &asset.id).unwrap();
                assert_eq!(done.state, "available", "sid={sid} variant={variant:?}");
                if expect_writeback {
                    assert_eq!(
                        done.official_writeback, "complete",
                        "sid={sid} variant={variant:?}"
                    );
                }
                assert_eq!(done.byte_length, Some(expected_bytes.len() as u64));
                let content = core.media_content("a", &asset.id).unwrap();
                assert_eq!(content.bytes, expected_bytes);
            }
        }

        // 2. Cached verified hardlink bytes precede expiry check for TpHttp (sid=105 shares MD5 with sid=101, expiretime=1).
        let cached_expired_id = find_msg("105")["id"].as_str().unwrap().to_string();
        let cached_expired_assets = core.media_assets("a", &cached_expired_id).unwrap();
        assert_eq!(cached_expired_assets.len(), 1);
        assert_eq!(cached_expired_assets[0].state, "available");
        assert_eq!(
            core.media_content("a", &cached_expired_assets[0].id)
                .unwrap()
                .bytes,
            file_bytes
        );

        // 3. HTTP 403/404 from TP host classifies as media_service_rejected, never media_expired.
        let rejected_id = find_msg("106")["id"].as_str().unwrap().to_string();
        let rejected_assets = core.media_assets("a", &rejected_id).unwrap();
        assert_eq!(rejected_assets.len(), 1);
        let err = run_download(&rejected_assets[0].id, "job_tp_106_403").unwrap_err();
        assert_eq!(classify_error(&err), "media_service_rejected");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[expect(clippy::too_many_lines)]
    async fn cdn_transcoded_original_image_downloads_and_writes_back_to_official_profile() {
        use md5::Digest;
        use std::collections::BTreeMap;

        struct MockCdnEntry {
            bytes: Vec<u8>,
            substituted_filetype: Option<u32>,
            picture_format: Option<u32>,
        }
        fn aes_ecb_encrypt(plain: &[u8], key: &[u8]) -> Result<Vec<u8>> {
            ensure!(key.len() == 16, "expected 16-byte AES key");
            let mut padded = plain.to_vec();
            let pad = 16 - (padded.len() % 16);
            padded.resize(padded.len() + pad, pad as u8);
            let mut out = Vec::with_capacity(padded.len());
            for block in padded.chunks_exact(16) {
                let mut xored = [0u8; 16];
                for i in 0..16 {
                    xored[i] = block[i] ^ key[i];
                }
                let enc = wechat_protocol::crypto::cbc_encrypt(&xored, key)?;
                out.extend_from_slice(&enc[..16]);
            }
            Ok(out)
        }
        struct MockCdnHttp {
            ciphertext: Vec<u8>,
            substituted_filetype: Option<u32>,
            picture_format: Option<u32>,
        }
        impl wechat_protocol::transport::HttpTransport for MockCdnHttp {
            fn send<'a>(
                &'a self,
                request: wechat_protocol::transport::HttpRequest,
            ) -> wechat_protocol::transport::TransportFuture<
                'a,
                Result<wechat_protocol::transport::HttpResponse>,
            > {
                let outcome = (|| {
                    let fields = wechat_protocol::media::unpack_cdn(&request.body)?;
                    let parse_usize = |k: &str| -> Result<usize> {
                        let raw = fields.get(k).context("missing CDN request field")?;
                        Ok(std::str::from_utf8(raw)?.parse()?)
                    };
                    let start = parse_usize("rangestart")?;
                    let end = parse_usize("rangeend")?.min(self.ciphertext.len() - 1);
                    let mut reply = wechat_protocol::media::CdnFields::new();
                    for (k, v) in [
                        ("ver", 0usize),
                        ("seq", parse_usize("seq")?),
                        ("retcode", 0),
                        ("istrans", 999),
                        ("videoformat", 0),
                        ("backsrcnum", 0),
                        ("rangestart", start),
                        ("rangeend", end),
                        ("totalsize", self.ciphertext.len()),
                    ] {
                        reply.insert(k.into(), v.to_string().into_bytes());
                    }
                    if let Some(v) = self.picture_format {
                        reply.insert("rsppicformat".into(), v.to_string().into_bytes());
                    }
                    if let Some(v) = self.substituted_filetype {
                        reply.insert("substituteftype".into(), v.to_string().into_bytes());
                    }
                    reply.insert("filedata".into(), self.ciphertext[start..=end].to_vec());
                    Ok(wechat_protocol::transport::HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: wechat_protocol::media::pack_cdn(&reply)?,
                    })
                })();
                Box::pin(async move { outcome })
            }
        }
        struct MockCdnTransport {
            entries: BTreeMap<String, MockCdnEntry>,
        }
        impl crate::upstream::media::MediaTransport for MockCdnTransport {
            fn download(
                &self,
                descriptor: &MediaDescriptor,
                _progress: crate::upstream::media::Progress<'_>,
            ) -> Result<wechat_protocol::media::DownloadedMedia> {
                let entry = self
                    .entries
                    .get(&descriptor.file_id)
                    .context("missing_mock_cdn_entry")?;
                let ciphertext = aes_ecb_encrypt(&entry.bytes, &descriptor.aes_key)?;
                let cdn = wechat_protocol::media::CdnClient::new(
                    wechat_protocol::media::CdnConfig {
                        version: 1,
                        uin: 9,
                        client_version: 456,
                        client_os_type: "UnifiedPCLinux x86_64".into(),
                        auth_key: b"synthetic-auth".to_vec(),
                        server_ips: vec![std::net::Ipv4Addr::new(1, 1, 1, 1)],
                        front_id: 0,
                        location: None,
                    },
                    std::time::Duration::from_secs(10),
                )?;
                let http = MockCdnHttp {
                    ciphertext,
                    substituted_filetype: entry.substituted_filetype,
                    picture_format: entry.picture_format,
                };
                let clock = wechat_protocol::transport::SystemClock::new();
                std::thread::scope(|s| {
                    s.spawn(|| {
                        tokio::runtime::Builder::new_current_thread()
                            .build()?
                            .block_on(cdn.download_async(descriptor, &http, &clock))
                    })
                    .join()
                    .expect("mock CDN download thread panicked")
                })
            }
            fn upload(
                &self,
                _prepared: &wechat_protocol::media::PreparedUpload,
                _progress: crate::upstream::media::Progress<'_>,
            ) -> Result<wechat_protocol::media::UploadedMedia> {
                bail!("unsupported_simulator_operation")
            }
            fn upload_image(
                &self,
                _prepared: &wechat_protocol::media::PreparedImageUpload,
                _progress: crate::upstream::media::Progress<'_>,
            ) -> Result<wechat_protocol::media::UploadedImage> {
                bail!("unsupported_simulator_operation")
            }
            fn upload_video(
                &self,
                _prepared: &wechat_protocol::media::PreparedVideoUpload,
                _progress: crate::upstream::media::Progress<'_>,
            ) -> Result<wechat_protocol::media::UploadedVideo> {
                bail!("unsupported_simulator_operation")
            }
        }
        struct MockCdnUpstream {
            entries: Arc<BTreeMap<String, MockCdnEntry>>,
        }
        impl crate::upstream::Upstream for MockCdnUpstream {
            fn kind(&self) -> crate::upstream::UpstreamKind {
                crate::upstream::UpstreamKind::Native
            }
            fn media_transport_route(
                &self,
                _state: &mut wechat_protocol::AccountState,
                _route: Option<LargeCdnRoute>,
            ) -> Result<Box<dyn crate::upstream::media::MediaTransport>> {
                Ok(Box::new(MockCdnTransport {
                    entries: self
                        .entries
                        .iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                MockCdnEntry {
                                    bytes: v.bytes.clone(),
                                    substituted_filetype: v.substituted_filetype,
                                    picture_format: v.picture_format,
                                },
                            )
                        })
                        .collect(),
                }))
            }
        }

        let make_image = |dim: u32, salt: u32, fmt: image::ImageFormat| {
            let mut out = std::io::Cursor::new(Vec::new());
            let img = image::RgbImage::from_fn(dim, dim, |x, y| {
                image::Rgb([
                    ((x * 11 + salt) & 0xff) as u8,
                    ((y * 17 + salt) & 0xff) as u8,
                    (((x ^ y) * 23 + salt) & 0xff) as u8,
                ])
            });
            image::DynamicImage::ImageRgb8(img)
                .write_to(&mut out, fmt)
                .unwrap();
            out.into_inner()
        };

        let transcoded_jpeg = make_image(160, 7, image::ImageFormat::Jpeg);
        let advertised_heic_len = (transcoded_jpeg.len() / 2) as u64;
        let advertised_heic_md5 = "11111111111111111111111111111111";
        let std_jpeg = make_image(96, 3, image::ImageFormat::Jpeg);
        let thumb_jpeg = make_image(48, 5, image::ImageFormat::Jpeg);
        let mismatched_png = make_image(128, 9, image::ImageFormat::Png);
        assert!(transcoded_jpeg.len() as u64 > advertised_heic_len);
        assert_ne!(
            format!("{:x}", md5::Md5::digest(&transcoded_jpeg)),
            advertised_heic_md5
        );

        let mut entries = BTreeMap::new();
        for fid in [
            "cdn-heic-orig-fresh",
            "cdn-heic-orig-legacy",
            "cdn-heic-orig-retry",
        ] {
            entries.insert(
                fid.into(),
                MockCdnEntry {
                    bytes: transcoded_jpeg.clone(),
                    substituted_filetype: Some(1),
                    picture_format: Some(1),
                },
            );
        }
        entries.insert(
            "cdn-heic-orig-downgraded".into(),
            MockCdnEntry {
                bytes: std_jpeg.clone(),
                substituted_filetype: Some(2),
                picture_format: Some(1),
            },
        );
        entries.insert(
            "cdn-heic-orig-unmarked".into(),
            MockCdnEntry {
                bytes: std_jpeg.clone(),
                substituted_filetype: None,
                picture_format: Some(1),
            },
        );
        entries.insert(
            "cdn-heic-orig-png".into(),
            MockCdnEntry {
                bytes: mismatched_png.clone(),
                substituted_filetype: Some(1),
                picture_format: Some(1),
            },
        );
        entries.insert(
            "cdn-heic-std".into(),
            MockCdnEntry {
                bytes: std_jpeg.clone(),
                substituted_filetype: Some(2),
                picture_format: Some(1),
            },
        );
        entries.insert(
            "cdn-heic-thumb".into(),
            MockCdnEntry {
                bytes: thumb_jpeg.clone(),
                substituted_filetype: Some(3),
                picture_format: Some(1),
            },
        );

        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
        store.create_account("a").unwrap();
        let core = Core::with_upstream(
            store.clone(),
            None,
            Arc::new(MockCdnUpstream {
                entries: Arc::new(entries),
            }),
        )
        .unwrap();

        let state = wechat_protocol::AccountState {
            schema: 1,
            device: wechat_protocol::DeviceProfile {
                device_id: vec![b'B'; 16],
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 9,
            own_username: "synthetic_self".into(),
            cookie: vec![1; 15],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: wechat_protocol::protobuf::message(&[
                wechat_protocol::protobuf::bytes(
                    1,
                    &wechat_protocol::protobuf::buffer(b"synthetic-a"),
                ),
                wechat_protocol::protobuf::bytes(
                    2,
                    &wechat_protocol::protobuf::buffer(b"synthetic-b"),
                ),
            ])
            .unwrap(),
            key_info: vec![4; 180],
            database_password: vec![43u8; 32],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };
        core.test_managed_profile("a", &state).unwrap();
        core.store
            .put_runtime("a", "desired", b"connected")
            .unwrap();
        core.store
            .put_runtime(
                "a",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();

        let peer = "peer_heic_sender";
        let make_xml = |big_id: &str| {
            format!(
                "<msg><img aeskey=\"01010101010101010101010101010101\" encryver=\"1\" \
                 cdnbigimgurl=\"{big_id}\" hdlength=\"{advertised_heic_len}\" \
                 cdnmidimgurl=\"cdn-heic-std\" length=\"{}\" \
                 cdnthumburl=\"cdn-heic-thumb\" cdnthumbaeskey=\"01010101010101010101010101010101\" \
                 cdnthumblength=\"{}\" md5=\"{advertised_heic_md5}\"/></msg>",
                std_jpeg.len() / 2,
                thumb_jpeg.len(),
            )
        };
        let fresh_xml = make_xml("cdn-heic-orig-fresh");
        let legacy_xml = make_xml("cdn-heic-orig-legacy");
        let retry_xml = make_xml("cdn-heic-orig-retry");
        let downgraded_xml = make_xml("cdn-heic-orig-downgraded");
        let unmarked_xml = make_xml("cdn-heic-orig-unmarked");
        let png_xml = make_xml("cdn-heic-orig-png");

        // Fresh CDN discovery keeps expected_bytes and expected_md5, clearing only strict_size.
        let discovered = discover(&message(3), &fresh_xml).unwrap();
        let (_, _, DownloadPlan::Cdn { descriptor }, _) = discovered
            .iter()
            .find(|(_, v, _, _)| *v == MediaVariant::Original)
            .unwrap()
        else {
            panic!("expected CDN original image plan");
        };
        assert!(!descriptor.strict_size);
        assert_eq!(
            descriptor.expected_md5.as_deref(),
            Some(advertised_heic_md5)
        );
        assert_eq!(descriptor.expected_bytes, Some(advertised_heic_len));

        let add_cmd = |body: &str, sid: u64, time: u32| wechat_protocol::SyncCommand {
            id: 5,
            payload: wechat_protocol::protobuf::message(&[
                wechat_protocol::protobuf::uint(1, 1),
                wechat_protocol::protobuf::bytes(
                    2,
                    &wechat_protocol::protobuf::bytes(1, peer.as_bytes()),
                ),
                wechat_protocol::protobuf::bytes(
                    3,
                    &wechat_protocol::protobuf::bytes(1, b"synthetic_self"),
                ),
                wechat_protocol::protobuf::uint(4, 3),
                wechat_protocol::protobuf::bytes(
                    5,
                    &wechat_protocol::protobuf::bytes(1, body.as_bytes()),
                ),
                wechat_protocol::protobuf::uint(6, 0),
                wechat_protocol::protobuf::uint(7, 0),
                wechat_protocol::protobuf::bytes(8, &wechat_protocol::protobuf::buffer(b"")),
                wechat_protocol::protobuf::uint(9, u64::from(time)),
                wechat_protocol::protobuf::bytes(10, b"<msgsource/>"),
                wechat_protocol::protobuf::uint(12, sid),
                wechat_protocol::protobuf::uint(13, 9),
            ])
            .unwrap(),
        };
        for (idx, (body, sid, time)) in [
            (fresh_xml.as_str(), 200u64, 1_700_000_100u32),
            (legacy_xml.as_str(), 201, 1_700_000_101),
            (downgraded_xml.as_str(), 202, 1_700_000_102),
            (unmarked_xml.as_str(), 203, 1_700_000_103),
            (png_xml.as_str(), 204, 1_700_000_104),
            (retry_xml.as_str(), 205, 1_700_000_105),
        ]
        .into_iter()
        .enumerate()
        {
            core.apply_received_sync_command(
                "a",
                &add_cmd(body, sid, time),
                &format!("heic-sync-{idx}"),
                "live",
            )
            .unwrap();
        }

        let msgs = core.messages("a", peer, Some(10), None).unwrap()["items"]
            .as_array()
            .unwrap()
            .clone();
        let msg_id_for = |sid: &str| {
            msgs.iter()
                .find(|m| m["serverId"].as_str() == Some(sid))
                .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let run_download = |asset_id: &str, job_id: &str| {
            let hash = digest(asset_id.as_bytes());
            core.store
                .create_media_job(
                    "a",
                    job_id,
                    &format!("download:{asset_id}"),
                    &hash,
                    "download",
                    &json!({"assetId": asset_id, "completedBytes": 0}),
                    b"",
                )
                .unwrap();
            core.perform_download("a", job_id)
        };

        // 1. Fresh transcoded HEIC -> JPEG original succeeds, writes back to official profile,
        //    releases its sidecar copy, and reads back identically.
        let fresh_mid = msg_id_for("200");
        let fresh_assets = core.media_assets("a", &fresh_mid).unwrap();
        let fresh_orig = fresh_assets
            .iter()
            .find(|a| a.variant == MediaVariant::Original)
            .unwrap();
        assert_eq!(fresh_orig.advertised_byte_length, Some(advertised_heic_len));
        run_download(&fresh_orig.id, "job_heic_fresh").unwrap();
        let done = core.media_asset("a", &fresh_orig.id).unwrap();
        assert_eq!(done.state, "available");
        assert_eq!(done.actual_variant, Some(MediaVariant::Original));
        assert_eq!(done.byte_length, Some(transcoded_jpeg.len() as u64));
        assert_eq!(done.official_writeback, "complete");
        let stored_row = core
            .store
            .media_asset_with_payload("a", &fresh_orig.id)
            .unwrap();
        assert!(
            stored_row.payload.is_none(),
            "sidecar copy should be released to profile"
        );
        assert_eq!(
            core.store
                .media_asset_profile_key("a", &fresh_orig.id)
                .unwrap()
                .as_deref(),
            Some("message")
        );
        assert_eq!(
            core.media_content("a", &fresh_orig.id).unwrap().bytes,
            transcoded_jpeg
        );
        let source = source_message_id(&fresh_mid).unwrap();
        let cached = core
            .profile_reader_owned("a")
            .unwrap()
            .cached_image(&source, wechat_profile::ImageQuality::Original)
            .unwrap();
        assert_eq!(
            cached.quality,
            wechat_profile::VerifiedImageQuality::Original
        );
        assert_eq!(cached.media.bytes, transcoded_jpeg);

        // 2a. Legacy persisted plan with strict_size=true and expected_md5=Some(heic_md5) is
        //     normalized on execution and succeeds without re-syncing.
        let legacy_mid = msg_id_for("201");
        let legacy_assets = core.media_assets("a", &legacy_mid).unwrap();
        let legacy_orig = legacy_assets
            .iter()
            .find(|a| a.variant == MediaVariant::Original)
            .unwrap();
        let legacy_row = core.store.media_asset("a", &legacy_orig.id).unwrap();
        let mut legacy_plan = core.asset_plan("a", &legacy_row).unwrap();
        let DownloadPlan::Cdn {
            descriptor: ref mut legacy_desc,
        } = legacy_plan.plan
        else {
            panic!("expected CDN plan");
        };
        legacy_desc.strict_size = true;
        legacy_desc.expected_md5 = Some(advertised_heic_md5.into());
        let legacy_asset_id = "asset_legacy_strict_heic_original";
        let mut legacy_meta = legacy_row.metadata.clone();
        legacy_meta["id"] = json!(legacy_asset_id);
        let sealed = core
            .vault
            .seal(
                "a",
                &format!("plan:{legacy_asset_id}"),
                &serde_json::to_vec(&legacy_plan).unwrap(),
            )
            .unwrap();
        core.store
            .put_media_asset(
                "a",
                &MediaAssetRecord {
                    id: legacy_asset_id.into(),
                    message_id: Some(legacy_mid.clone()),
                    variant: "original".into(),
                    kind: "image".into(),
                    metadata: legacy_meta,
                    plan: sealed,
                    payload: None,
                },
            )
            .unwrap();
        run_download(legacy_asset_id, "job_heic_legacy_strict").unwrap();
        let legacy_strict_done = core.media_asset("a", legacy_asset_id).unwrap();
        assert_eq!(legacy_strict_done.state, "available");
        assert_eq!(legacy_strict_done.official_writeback, "complete");

        // 2b. A previously failed (non-retryable media_integrity_failed) image download rotates to
        //     a fresh job via start_media_transfer and completes through the worker.
        let retry_mid = msg_id_for("205");
        let retry_assets = core.media_assets("a", &retry_mid).unwrap();
        let retry_orig = retry_assets
            .iter()
            .find(|a| a.variant == MediaVariant::Original)
            .unwrap();
        let prior_job_id = "job_prior_failed_heic_original";
        let (mut prior_row, created) = core
            .store
            .create_media_job(
                "a",
                prior_job_id,
                &format!("download:{}", retry_orig.id),
                &digest(retry_orig.id.as_bytes()),
                "download",
                &json!({"assetId": retry_orig.id, "completedBytes": transcoded_jpeg.len()}),
                b"",
            )
            .unwrap();
        assert!(created);
        prior_row.state = "failed".into();
        prior_row.phase = "downloading".into();
        prior_row.error_code = Some("media_integrity_failed".into());
        prior_row.retryable = false;
        core.store.save_media_job("a", &prior_row).unwrap();
        let mut failed_asset = retry_orig.clone();
        failed_asset.state = "failed".into();
        failed_asset.reason = Some("media_integrity_failed".into());
        failed_asset.retryable = false;
        failed_asset.job_id = Some(prior_job_id.into());
        core.store
            .save_media_asset(
                "a",
                &retry_orig.id,
                &serde_json::to_value(&failed_asset).unwrap(),
                None,
            )
            .unwrap();

        let renewed = core
            .start_media_transfer(
                "a",
                MediaTransferRequest {
                    message_id: retry_mid.clone(),
                    asset_id: Some(retry_orig.id.clone()),
                    quality: MediaVariant::Original,
                },
            )
            .unwrap();
        assert_ne!(renewed.id, prior_job_id);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let state = core.store.media_job("a", &renewed.id).unwrap().state;
            if state != "queued" && state != "running" {
                assert_eq!(state, "available");
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for renewed image download job"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let retry_done = core.media_asset("a", &retry_orig.id).unwrap();
        assert_eq!(retry_done.state, "available");
        assert_eq!(retry_done.official_writeback, "complete");
        assert_eq!(
            core.media_content("a", &retry_orig.id).unwrap().bytes,
            transcoded_jpeg
        );

        // 3. Downgraded (substituteftype=2), unmarked (substituteftype=None), and non-JPEG
        //    mismatched originals are still rejected.
        for (sid, job_id) in [
            ("202", "job_heic_downgraded"),
            ("203", "job_heic_unmarked"),
            ("204", "job_heic_png_mismatch"),
        ] {
            let mid = msg_id_for(sid);
            let assets = core.media_assets("a", &mid).unwrap();
            let orig = assets
                .iter()
                .find(|a| a.variant == MediaVariant::Original)
                .unwrap();
            let err = run_download(&orig.id, job_id).unwrap_err();
            assert_eq!(classify_error(&err), "media_integrity_failed", "sid={sid}");
        }
    }
}
#[test]
fn observed_video_subtype_only_satisfies_normal_video_requests() {
    let mut media = wechat_protocol::media::DownloadReceipt {
        byte_length: 0,
        requested_quality: wechat_protocol::media::MediaQuality::Video,
        substituted_filetype: Some(9),
        picture_format: None,
        md5: String::new(),
        sha256: String::new(),
        advertised_size_matches: Some(false),
    };
    assert_eq!(
        received_video_variant(
            MediaKind::Video,
            MediaVariant::Normal,
            wechat_protocol::media::MediaQuality::Video,
            &media
        ),
        Some(MediaVariant::Normal)
    );
    assert_eq!(
        received_video_variant(
            MediaKind::Video,
            MediaVariant::Original,
            wechat_protocol::media::MediaQuality::Video,
            &media
        ),
        None
    );
    assert_eq!(
        received_video_variant(
            MediaKind::Image,
            MediaVariant::Normal,
            MediaQuality::Video,
            &media
        ),
        None
    );
    media.requested_quality = MediaQuality::Thumbnail;
    assert_eq!(
        received_video_variant(
            MediaKind::Video,
            MediaVariant::Normal,
            MediaQuality::Video,
            &media
        ),
        None
    );
    media.requested_quality = MediaQuality::Video;
    media.substituted_filetype = Some(10);
    assert_eq!(
        received_video_variant(
            MediaKind::Video,
            MediaVariant::Normal,
            wechat_protocol::media::MediaQuality::Video,
            &media
        ),
        None
    );
}

#[path = "recall_send_author_media.rs"]
mod recall_send_author;
