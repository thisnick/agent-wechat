//! Source media of a forward: the verified bytes of a selected message, and the media of the
//! WeCom (Enterprise WeChat) items of a combined record, which is copied to the WeChat CDN before
//! the record is sent.
//!
//! A message from a WeCom sender carries HTTPS addresses (`tpurl`, `tpvideourl`, ...) and an
//! `authkey` instead of WeChat CDN references. The official client builds the record item for
//! such an image, video or file from its source, then, before it sends the record, downloads the
//! item's bytes from WeCom and uploads them to the ordinary WeChat CDN, each as its own object
//! (an image and any thumbnail as file type 1, a video 4, a file 5), and writes the new references
//! into the item. An item whose download or upload fails is sent as a text item with its
//! placeholder instead. The record never carries the WeCom addresses or keys.
use super::*;
use crate::account_network::AccountNetworkPermit;
use crate::upstream::media::{MediaTransport, Progress};
use std::io::Read;
use wechat_error::ErrorCode;
use wechat_protocol::media::{
    MediaQuality, PreparedUpload, UploadedMedia, MAX_NATIVE_UPLOAD_BYTES,
};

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

impl Core {
    pub(super) async fn resolve_source_media_asset(
        self: &Arc<Self>,
        account: &str,
        source_message_id: &str,
        cancel: &AtomicBool,
    ) -> Result<crate::MediaAsset> {
        // First check if a full (non-thumbnail) asset is already cached locally.
        let assets = {
            let core = self.clone();
            let account = account.to_owned();
            let msg_id = source_message_id.to_owned();
            blocking(move || core.media_assets(&account, &msg_id)).await?
        };
        if let Some(cached) = pick_forward_cached_asset(&assets) {
            return Ok(cached);
        }
        // Otherwise trigger a download of an explicit non-thumbnail variant so a cached
        // thumbnail never short-circuits `MediaVariant::Best`.
        let candidates = pick_forward_download_candidates(&assets);
        ensure!(!candidates.is_empty(), codes::FORWARD_MEDIA_UNAVAILABLE);
        for candidate in candidates {
            if cancel.load(Ordering::SeqCst) {
                bail!(codes::CANCELLED);
            }
            if self.stopping.load(Ordering::Acquire) {
                bail!(codes::FORWARD_OPERATION_INTERRUPTED);
            }
            let guard = self.lock_account(account).await?;
            let job = {
                let core = self.clone();
                let account = account.to_owned();
                let msg_id = source_message_id.to_owned();
                let candidate_id = candidate.id.clone();
                let candidate_variant = candidate.variant;
                blocking(move || {
                    let _guard = guard;
                    core.start_media_transfer(
                        &account,
                        MediaTransferRequest {
                            message_id: msg_id,
                            asset_id: Some(candidate_id),
                            quality: candidate_variant,
                        },
                    )
                })
                .await
            };
            let Ok(job) = job else {
                continue;
            };
            let job = self.wait_media_job(account, &job.id, cancel).await?;
            if job.state == "cancelled" || cancel.load(Ordering::SeqCst) {
                bail!(codes::CANCELLED);
            }
            if self.stopping.load(Ordering::Acquire) {
                bail!(codes::FORWARD_OPERATION_INTERRUPTED);
            }
            if job.state != "available" {
                continue;
            }
            let Some(asset_id) = job.asset_id else {
                continue;
            };
            let core = self.clone();
            let account_s = account.to_owned();
            if let Ok(asset) = blocking(move || core.media_asset(&account_s, &asset_id)).await {
                if asset.variant != MediaVariant::Thumbnail {
                    return Ok(asset);
                }
            }
        }
        bail!(codes::FORWARD_MEDIA_UNAVAILABLE)
    }

    pub(super) async fn wait_media_job(
        self: &Arc<Self>,
        account: &str,
        job_id: &str,
        cancel: &AtomicBool,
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
                if started.elapsed() >= ACCEPTED_PROJECTION_WAIT_LIMIT {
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

/// A WeCom image, video or file item of a combined record whose media is copied to the WeChat
/// CDN before the record is sent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct RecordReupload {
    /// Position of the item in the record's items.
    pub(super) index: usize,
    /// The opaque ID of the selected message the item was built from.
    pub(super) source_message_id: String,
    /// `Image`, `Video` or `File`.
    pub(super) kind: MediaKind,
}

/// A combined record whose WeCom items still need their media copied to the WeChat CDN. The items
/// are complete except for their CDN references. Execution fills those in, or turns an item into
/// its text placeholder, and saves the final XML in the plan before the step is submitted.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PendingRecord {
    pub(super) record: CombineRecordPayload,
    pub(super) reuploads: Vec<RecordReupload>,
}

/// How a combined record step stands once its WeCom items are handled.
pub(super) enum RecordReady {
    /// The step's final XML is saved in the plan: submit it.
    Submit,
    /// The operation was settled elsewhere, cancelled before submission, while media was copied.
    Settled,
    /// Stop the forward in `state` (`cancelled` or `failed`) with `code`. The receipts say so.
    Stop { state: &'static str, code: String },
}

/// The account and destination a forward was admitted for.
struct RecordTarget {
    destination: String,
    own: String,
    authorization: [u8; 32],
}

/// The objects uploaded for one WeCom item: its bytes, and for an image or video a thumbnail.
type RecordCopies = (UploadedMedia, Option<UploadedMedia>);

/// The objects the official client uploads for a WeCom item, each as its own object with a new
/// key: the item's bytes (an image as file type 1, a video 4, a file 5) and, for an image or
/// video, its thumbnail as an image (file type 1). A file over 25 MiB, which needs the large-file
/// route, is not prepared.
pub(super) struct RecordUploads {
    data: PreparedUpload,
    thumb: Option<PreparedUpload>,
}

pub(super) fn prepare_record_uploads(
    kind: MediaKind,
    name: &str,
    destination: &str,
    data: &[u8],
    thumb: Option<&[u8]>,
) -> Result<RecordUploads> {
    let quality = match kind {
        MediaKind::Image => MediaQuality::Original,
        MediaKind::Video => MediaQuality::Video,
        MediaKind::File => MediaQuality::File,
        _ => bail!(codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE),
    };
    ensure!(
        !data.is_empty() && data.len() <= MAX_NATIVE_UPLOAD_BYTES,
        codes::FORWARD_MEDIA_UNAVAILABLE
    );
    let data = PreparedUpload::prepare(data, quality, name, destination)?;
    let thumb = thumb
        .map(|bytes| {
            PreparedUpload::prepare(bytes, MediaQuality::Original, "thumb.jpg", destination)
        })
        .transpose()?;
    Ok(RecordUploads { data, thumb })
}

/// Upload a WeCom item's objects to the WeChat CDN through the account's media transport.
pub(super) fn upload_record_copies(
    cdn: &dyn MediaTransport,
    uploads: &RecordUploads,
    progress: Progress<'_>,
) -> Result<RecordCopies> {
    let data = cdn.upload(&uploads.data, progress)?;
    let thumb = uploads
        .thumb
        .as_ref()
        .map(|thumb| cdn.upload(thumb, progress))
        .transpose()?;
    Ok((data, thumb))
}

/// Write the WeChat CDN copies uploaded for a WeCom item into it, as the official client does
/// after its upload: each copy's reference, key and size, the bytes' digest, and `jpg` as an
/// image's format. Two differences from the official item:
///
/// - The official client also writes `<filetype>`, `<thumbfiletype>` and `<thumbfullmd5>`.
///   They are left out: a recipient asks for a record image and any thumbnail as file type 1, a
///   video as 4 and a file as 5 when no type is given, which is how they were uploaded, and
///   checks no thumbnail digest.
/// - It leaves the source's WeCom `authkey` in the item. It isn't written here: the item no
///   longer refers to WeCom.
pub(super) fn apply_record_upload(
    item: &mut RecordDataItem,
    kind: MediaKind,
    data: &UploadedMedia,
    thumb: Option<&UploadedMedia>,
) {
    item.cdn_data_url = Some(data.descriptor.file_id.clone());
    item.cdn_data_key = Some(crate::media::hex_string(&data.descriptor.aes_key));
    item.data_size = Some(u64::from(data.plaintext_bytes));
    item.full_md5 = Some(data.md5.clone());
    if kind == MediaKind::Image {
        item.data_fmt = Some("jpg".into());
    }
    if let Some(thumb) = thumb {
        item.cdn_thumb_url = Some(thumb.descriptor.file_id.clone());
        item.cdn_thumb_key = Some(crate::media::hex_string(&thumb.descriptor.aes_key));
        item.thumb_size = Some(u64::from(thumb.plaintext_bytes));
    }
}

/// Turn a WeCom item whose media couldn't be copied into the text item the official client sends
/// in its place: the kind's placeholder, keeping who sent it and when, without media fields.
pub(super) fn downgrade_record_item(item: &mut RecordDataItem, kind: MediaKind) {
    let placeholder = match kind {
        MediaKind::Image => "[Image]",
        MediaKind::Video => "[Video]",
        _ => "[File]",
    };
    let source = std::mem::take(item);
    *item = RecordDataItem {
        datatype: 1,
        data_id: source.data_id,
        source_name: source.source_name,
        source_time: source.source_time,
        from_user: source.from_user,
        real_chat_name: source.real_chat_name,
        src_msg_local_id: source.src_msg_local_id,
        src_msg_create_time: source.src_msg_create_time,
        from_new_msg_id: source.from_new_msg_id,
        data_desc: Some(placeholder.into()),
        ..Default::default()
    };
}

/// Mark the forward stopped at step `idx`: a cancelled forward cancels every queued step, a
/// failed one fails `idx` and cancels the queued steps after it.
fn stop_record(
    receipts: &mut ForwardReceipts,
    idx: usize,
    state: &'static str,
    code: &str,
) -> RecordReady {
    let from = if state == "cancelled" { idx } else { idx + 1 };
    if state != "cancelled" {
        receipts.items[idx].state = state.into();
        receipts.items[idx].error_code = Some(code.into());
    }
    for item in receipts.items.iter_mut().skip(from) {
        if item.state == "queued" {
            item.state = "cancelled".into();
        }
    }
    RecordReady::Stop {
        state,
        code: code.into(),
    }
}

/// The verified bytes of a selected message's media `asset`, read for upload. A WXGF image is
/// decoded first, as for a separate forward.
fn read_record_source(
    core: &Core,
    account: &str,
    asset: &crate::MediaAsset,
    kind: MediaKind,
) -> Result<Vec<u8>> {
    let mut stream = core.media_content_stream(account, &asset.id, |_, _| None)?;
    let mut raw = Vec::new();
    (&mut stream.body)
        .take(MAX_NATIVE_UPLOAD_BYTES as u64 + 1)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() <= MAX_NATIVE_UPLOAD_BYTES,
        codes::FORWARD_MEDIA_UNAVAILABLE
    );
    if kind == MediaKind::Image && stream.content_type == "image/x-wxgf" {
        raw = wechat_media::wxgf_preview(&raw)?.bytes;
    }
    Ok(raw)
}

/// The thumbnail uploaded with an image or video item, made from its bytes as an image or video
/// send makes one.
fn record_thumbnail(
    kind: MediaKind,
    data: &[u8],
    stop: impl FnMut() -> Result<()>,
) -> Result<Option<Vec<u8>>> {
    Ok(match kind {
        MediaKind::Image => Some(
            crate::media::image_variants(
                data,
                None,
                None,
                crate::media::ImageVariantSizing::DownscaleOnly,
                crate::ImageSendQuality::Standard,
            )?
            .2,
        ),
        MediaKind::Video => Some(crate::media::video_thumbnail(data, stop)?),
        _ => None,
    })
}

/// A name for the upload of a WeCom item's bytes.
fn record_upload_name(kind: MediaKind, asset: &crate::MediaAsset) -> String {
    let fallback = match kind {
        MediaKind::Image => "image.jpg",
        MediaKind::Video => "video.mp4",
        _ => "file",
    };
    asset
        .filename
        .clone()
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 255
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control)
        })
        .unwrap_or_else(|| fallback.into())
}

impl Core {
    /// Copy the media of the WeCom items of the combined record at step `idx` to the WeChat CDN,
    /// or turn an item whose media can't be copied into its text placeholder, then save the final
    /// record XML in the sealed plan, before the step is fenced for submission. A step without
    /// WeCom items is left as it is. Errors only when the daemon is stopping.
    pub(super) async fn prepare_combined_record(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &mut ForwardPlan,
        idx: usize,
        receipts: &mut ForwardReceipts,
        cancel: &Arc<AtomicBool>,
    ) -> Result<RecordReady> {
        let pending = match &mut plan.steps[idx].payload {
            ForwardStepPayload::AppMsg { pending, .. } => pending.take(),
            _ => None,
        };
        let Some(mut pending) = pending else {
            return Ok(RecordReady::Submit);
        };
        let target = RecordTarget {
            destination: plan.request.destination.clone(),
            own: plan.own.clone(),
            authorization: plan.authorization,
        };
        for reupload in &pending.reuploads {
            let copied = self
                .copy_record_item(account, &target, reupload, cancel)
                .await;
            let Some(item) = pending.record.items.get_mut(reupload.index) else {
                let code = codes::INVALID_FORWARD_OPERATION.as_str();
                return Ok(stop_record(receipts, idx, "failed", code));
            };
            match copied {
                Ok((data, thumb)) => {
                    apply_record_upload(item, reupload.kind, &data, thumb.as_ref())
                }
                Err(error) => {
                    let cancelled = cancel.load(Ordering::SeqCst);
                    if codes::FORWARD_OPERATION_INTERRUPTED.is(&error)
                        || (self.stopping.load(Ordering::Acquire) && !cancelled)
                    {
                        bail!(codes::FORWARD_OPERATION_INTERRUPTED);
                    }
                    if cancelled || codes::CANCELLED.is(&error) {
                        let code = codes::CANCELLED.as_str();
                        return Ok(stop_record(receipts, idx, "cancelled", code));
                    }
                    if codes::AUTHORIZATION_GENERATION_CHANGED.is_in(&error) {
                        let code = codes::AUTHORIZATION_GENERATION_CHANGED.as_str();
                        return Ok(stop_record(receipts, idx, "failed", code));
                    }
                    downgrade_record_item(item, reupload.kind);
                }
            }
        }
        let wire = match combine_record_xml(&target.own, &pending.record) {
            Ok(wire) => wire,
            Err(error) => {
                let code = ErrorCode::of(&error).unwrap_or(codes::INVALID_FORWARD_OPERATION);
                return Ok(stop_record(receipts, idx, "failed", code.as_str()));
            }
        };
        if let ForwardStepPayload::AppMsg { wire_xml, .. } = &mut plan.steps[idx].payload {
            *wire_xml = wire;
        }
        // The XML submitted, matched against the echo and projected must be the one saved here.
        let sealed = self.vault.seal(
            account,
            &purpose(id, "request"),
            &serde_json::to_vec(&*plan)?,
        )?;
        let core = self.clone();
        let (account_s, id_s) = (account.to_owned(), id.to_owned());
        let saved = blocking(move || {
            core.store
                .update_forward_request(&account_s, &id_s, idx, &sealed)
        })
        .await?;
        Ok(if saved {
            RecordReady::Submit
        } else {
            RecordReady::Settled
        })
    }

    /// Download one WeCom item's media through the source message's media, and upload it with a
    /// thumbnail to the WeChat CDN. The account writer is released while the bytes are read,
    /// prepared and uploaded; the upload stops when the forward is cancelled or the daemon stops.
    async fn copy_record_item(
        self: &Arc<Self>,
        account: &str,
        target: &RecordTarget,
        reupload: &RecordReupload,
        cancel: &Arc<AtomicBool>,
    ) -> Result<RecordCopies> {
        let asset = self
            .resolve_source_media_asset(account, &reupload.source_message_id, cancel)
            .await?;
        let core = self.clone();
        let kind = reupload.kind;
        let (account_s, destination) = (account.to_owned(), target.destination.clone());
        let stop_flag = cancel.clone();
        let uploads = blocking(move || {
            let stop = || -> Result<()> {
                ensure!(!stop_flag.load(Ordering::SeqCst), codes::CANCELLED);
                ensure!(
                    !core.stopping.load(Ordering::Acquire),
                    codes::FORWARD_OPERATION_INTERRUPTED
                );
                Ok(())
            };
            let data = read_record_source(&core, &account_s, &asset, kind)?;
            let thumb = record_thumbnail(kind, &data, stop)?;
            let name = record_upload_name(kind, &asset);
            prepare_record_uploads(kind, &name, &destination, &data, thumb.as_deref())
        })
        .await?;

        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account_s = account.to_owned();
        let (expected_own, expected_auth) = (target.own.clone(), target.authorization);
        let stop_flag = cancel.clone();
        blocking(move || {
            let mut permit = AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let mut state = core.account_state(&account_s)?;
            ensure!(
                state.own_username == expected_own && authorization(&state)? == expected_auth,
                codes::AUTHORIZATION_GENERATION_CHANGED
            );
            let expected = core
                .store
                .runtime(&account_s, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let fence = core.session_fence(&account_s)?;
            let desired = core.store.runtime(&account_s, "desired")?;
            let upstream = core.account_upstream(&account_s)?;
            let progress = |_: u64, _: Option<u64>| -> Result<()> {
                ensure!(!stop_flag.load(Ordering::SeqCst), codes::CANCELLED);
                ensure!(
                    !core.stopping.load(Ordering::Acquire),
                    codes::FORWARD_OPERATION_INTERRUPTED
                );
                Ok(())
            };
            let copies = permit.transfer(&core, &account_s, || {
                let cdn = upstream.media_transport_route(&mut state, None)?;
                upload_record_copies(&*cdn, &uploads, &progress)
            });
            let _ =
                core.save_network_state(&account_s, &state, &expected, &fence, desired.as_deref());
            copies
        })
        .await
    }
}

#[cfg(test)]
#[path = "forward_media_tests.rs"]
mod tests;
