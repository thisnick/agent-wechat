//! The media of the WeCom (Enterprise WeChat) items of a combined record, which is copied to the
//! WeChat CDN before the record is sent.
//!
//! A message from a WeCom sender carries HTTPS addresses (`tpurl`, `tpvideourl`, ...) and an
//! `authkey` instead of WeChat CDN references. The official client builds the record item for
//! such an image, video or file from its source, then, before it sends the record, downloads the
//! item's bytes from WeCom and uploads them to the ordinary WeChat CDN, each as its own object
//! (an image and its thumbnail as file type 1, a video 4, a file 5), and writes the new
//! references into the item. An item whose bytes can't be downloaded or uploaded is sent as a
//! text item with its placeholder instead. The record never carries the WeCom addresses or keys.
//! The source bytes come from `forward_source.rs`.
#[path = "forward_note_upload.rs"]
mod note_upload;
use super::combine::downgrade_record_item;
use super::*;
use crate::account_network::AccountNetworkPermit;
use crate::upstream::media::{MediaTransport, Progress};
use std::io::Read;
use wechat_error::ErrorCode;
use wechat_protocol::media::{
    MediaQuality, PreparedUpload, UploadedMedia, MAX_NATIVE_UPLOAD_BYTES,
};

/// The largest item copied for a record: an ordinary CDN upload (25 MiB). A larger file needs
/// the large-file route, which is not used here, and is sent as its placeholder.
const RECORD_UPLOAD_LIMIT: u64 = MAX_NATIVE_UPLOAD_BYTES as u64;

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

/// How a forward ends when it stops at a combined record step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecordStop {
    /// The forward was cancelled: every queued step is cancelled.
    Cancelled,
    /// The step failed: it records the code, and the queued steps after it are cancelled.
    Failed,
}

impl RecordStop {
    /// The operation and receipt state this stop is reported as.
    pub(super) fn state(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

/// How a combined record step stands once its WeCom items are handled.
pub(super) enum RecordReady {
    /// The step's final XML is saved in the plan: submit it.
    Submit,
    /// The operation was settled elsewhere, cancelled before submission, while media was copied.
    Settled,
    /// Stop the forward with `code`. The receipts already say so.
    Stop { stop: RecordStop, code: String },
}

/// What happened to one WeCom item's media. An error instead stops the whole forward.
enum ItemCopy {
    /// Uploaded: the item's bytes, and its thumbnail when one could be made and uploaded.
    Copied(Box<RecordCopies>),
    /// The item's bytes couldn't be downloaded or uploaded: it is sent as its placeholder.
    Failed,
}

/// The objects uploaded for one WeCom item: its bytes, and for an image or video a thumbnail.
type RecordCopies = (UploadedMedia, Option<UploadedMedia>);

/// The objects the official client uploads for a WeCom item, each as its own object with a new
/// key: the item's bytes (an image as file type 1, a video 4, a file 5) and, for an image or
/// video, its thumbnail as an image (file type 1).
pub(super) struct RecordUploads {
    data: PreparedUpload,
    thumb: Option<PreparedUpload>,
}

/// Prepare a WeCom item's uploads. Errors when its own bytes can't be prepared; a thumbnail that
/// can't be is left out.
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
        !data.is_empty() && data.len() as u64 <= RECORD_UPLOAD_LIMIT,
        codes::FORWARD_MEDIA_UNAVAILABLE
    );
    let data = PreparedUpload::prepare(data, quality, name, destination)?;
    let thumb = thumb.and_then(|bytes| {
        PreparedUpload::prepare(bytes, MediaQuality::Original, "thumb.jpg", destination).ok()
    });
    Ok(RecordUploads { data, thumb })
}

/// Upload a WeCom item's objects to the WeChat CDN through the account's media transport. Errors
/// when the item's own bytes don't upload, or when `progress` stops the upload; a thumbnail that
/// doesn't upload is left out.
pub(super) fn upload_record_copies(
    cdn: &dyn MediaTransport,
    uploads: &RecordUploads,
    progress: Progress<'_>,
) -> Result<RecordCopies> {
    let data = cdn.upload(&uploads.data, progress)?;
    let thumb = match uploads
        .thumb
        .as_ref()
        .map(|thumb| cdn.upload(thumb, progress))
    {
        Some(Err(error))
            if codes::CANCELLED.is_in(&error)
                || codes::FORWARD_OPERATION_INTERRUPTED.is_in(&error) =>
        {
            return Err(error);
        }
        Some(uploaded) => uploaded.ok(),
        None => None,
    };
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

/// Mark the forward stopped at step `idx`: a cancelled forward cancels every queued step, a
/// failed one fails `idx` with `code` and cancels the queued steps after it. The receipt states
/// are the plan's existing strings.
fn stop_record(
    receipts: &mut ForwardReceipts,
    idx: usize,
    stop: RecordStop,
    code: &str,
) -> RecordReady {
    let from = match stop {
        RecordStop::Cancelled => idx,
        RecordStop::Failed => {
            receipts.items[idx].state = stop.state().into();
            receipts.items[idx].error_code = Some(code.into());
            idx + 1
        }
    };
    for item in receipts.items.iter_mut().skip(from) {
        if item.state == "queued" {
            item.state = RecordStop::Cancelled.state().into();
        }
    }
    RecordReady::Stop {
        stop,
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
    let (raw, wxgf) = read_record_original(core, account, asset)?;
    if kind == MediaKind::Image && wxgf {
        return Ok(wechat_media::wxgf_preview(&raw)?.bytes);
    }
    Ok(raw)
}

// Note anchors refer to the original bytes even when a thumbnail needs a decoded preview.
fn read_record_original(
    core: &Core,
    account: &str,
    asset: &crate::MediaAsset,
) -> Result<(Vec<u8>, bool)> {
    let mut stream = core.media_content_stream(account, &asset.id, |_, _| None)?;
    let mut raw = Vec::new();
    (&mut stream.body)
        .take(RECORD_UPLOAD_LIMIT + 1)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= RECORD_UPLOAD_LIMIT,
        codes::FORWARD_MEDIA_UNAVAILABLE
    );
    Ok((raw, stream.content_type == "image/x-wxgf"))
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
            .thumbnail,
        ),
        MediaKind::Video => Some(crate::media::video_thumbnail(data, stop)?),
        _ => None,
    })
}

/// Whether an item whose message advertises `size` bytes is too large to copy, so it is sent as
/// its placeholder without downloading it. An unknown or zero size is not.
fn over_record_limit(size: Option<u64>) -> bool {
    size.is_some_and(|n| n > RECORD_UPLOAD_LIMIT)
}

impl Core {
    /// Copy the media of the WeCom items of the combined record at step `idx` to the WeChat CDN,
    /// or turn an item whose media can't be copied into its text placeholder, then save the final
    /// record XML in the sealed plan, before the step is fenced for submission. A step without
    /// WeCom items is left as it is. The forward stops as cancelled only when it was cancelled,
    /// and as failed when the account no longer matches the plan. Errors only when the daemon is
    /// stopping.
    pub(super) async fn prepare_combined_record(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &mut ForwardPlan,
        idx: usize,
        receipts: &mut ForwardReceipts,
        cancel: &Arc<AtomicBool>,
    ) -> Result<RecordReady> {
        if let ForwardStepPayload::AppMsg {
            favorite: Some(_), ..
        } = &plan.steps[idx].payload
        {
            return self
                .prepare_favorite(account, id, plan, idx, receipts, cancel)
                .await;
        }
        let pending = match &mut plan.steps[idx].payload {
            ForwardStepPayload::AppMsg { pending, .. } => pending.take(),
            _ => None,
        };
        let Some(mut pending) = pending else {
            return Ok(RecordReady::Submit);
        };
        let fence = ForwardFence::of(plan);
        let destination = plan.request.destination.clone();
        for reupload in &pending.reuploads {
            let Some(item) = pending.record.items.get_mut(reupload.index) else {
                let code = codes::INVALID_FORWARD_OPERATION.as_str();
                return Ok(stop_record(receipts, idx, RecordStop::Failed, code));
            };
            let copied = if over_record_limit(item.data_size) {
                Ok(ItemCopy::Failed)
            } else {
                self.copy_record_item(account, &destination, &fence, reupload, cancel)
                    .await
            };
            match copied {
                Ok(ItemCopy::Copied(copies)) => {
                    let (data, thumb) = *copies;
                    apply_record_upload(item, reupload.kind, &data, thumb.as_ref());
                }
                Ok(ItemCopy::Failed) => downgrade_record_item(item, reupload.kind),
                Err(error) => {
                    let cancelled = cancel.load(Ordering::SeqCst);
                    if codes::FORWARD_OPERATION_INTERRUPTED.is(&error)
                        || (self.stopping.load(Ordering::Acquire) && !cancelled)
                    {
                        bail!(codes::FORWARD_OPERATION_INTERRUPTED);
                    }
                    if cancelled {
                        let code = codes::CANCELLED.as_str();
                        return Ok(stop_record(receipts, idx, RecordStop::Cancelled, code));
                    }
                    // A sign-in or ownership change carries its code. A local failure without
                    // one (a store read, a worker join) is not an account change: nothing was
                    // sent, so report the forward as interrupted.
                    let code = ErrorCode::of(&error)
                        .unwrap_or(codes::FORWARD_OPERATION_INTERRUPTED)
                        .as_str();
                    return Ok(stop_record(receipts, idx, RecordStop::Failed, code));
                }
            }
        }
        let wire = match combine_record_xml(&fence.own, &pending.record) {
            Ok(wire) => wire,
            Err(error) => {
                let code = ErrorCode::of(&error).unwrap_or(codes::INVALID_FORWARD_OPERATION);
                return Ok(stop_record(
                    receipts,
                    idx,
                    RecordStop::Failed,
                    code.as_str(),
                ));
            }
        };
        self.save_card(account, id, plan, idx, wire).await
    }

    async fn save_card(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        plan: &mut ForwardPlan,
        idx: usize,
        wire: String,
    ) -> Result<RecordReady> {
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

    /// Download one WeCom item's media through the source message's media, make its thumbnail,
    /// and upload both to the WeChat CDN. `Failed` when the item's own bytes can't be had or
    /// uploaded; an error (cancelled, stopping, or an account fence failure) stops the forward.
    async fn copy_record_item(
        self: &Arc<Self>,
        account: &str,
        destination: &str,
        fence: &ForwardFence,
        reupload: &RecordReupload,
        cancel: &Arc<AtomicBool>,
    ) -> Result<ItemCopy> {
        let source = &reupload.source_message_id;
        let limit = Some(RECORD_UPLOAD_LIMIT);
        let Ok(asset) = self
            .resolve_source_media_asset(account, source, cancel, limit)
            .await
        else {
            self.check_forward_running(cancel)?;
            return Ok(ItemCopy::Failed);
        };
        let core = self.clone();
        let (kind, account_s, flag) = (reupload.kind, account.to_owned(), cancel.clone());
        let read = blocking(move || {
            let data = read_record_source(&core, &account_s, &asset, kind)?;
            let stop = || core.check_forward_running(&flag);
            // A thumbnail that can't be made here is looked for below.
            let thumb = record_thumbnail(kind, &data, stop).ok().flatten();
            let name = upload_name(asset.filename.clone(), fallback_upload_name(kind));
            Ok((data, thumb, name))
        })
        .await;
        let Ok((data, thumb, name)) = read else {
            self.check_forward_running(cancel)?;
            return Ok(ItemCopy::Failed);
        };
        let thumb = match thumb {
            Some(thumb) => Some(thumb),
            None if kind != MediaKind::File => {
                self.source_thumbnail_bytes(account, source, cancel).await?
            }
            None => None,
        };
        let Ok(uploads) = prepare_record_uploads(kind, &name, destination, &data, thumb.as_deref())
        else {
            return Ok(ItemCopy::Failed);
        };
        self.upload_record_item(account, fence, uploads, cancel)
            .await
    }

    /// The source message's own thumbnail bytes (its WeCom copy, which the official client
    /// uploads), when it is cached or downloads, for an item whose thumbnail couldn't be made.
    async fn source_thumbnail_bytes(
        self: &Arc<Self>,
        account: &str,
        source: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<Vec<u8>>> {
        // The fallback thumbnail is optional: failing to get it means no thumbnail, unless this
        // forward was cancelled or the daemon is stopping.
        let asset = match self
            .resolve_source_thumbnail(account, source, cancel, RECORD_UPLOAD_LIMIT)
            .await
        {
            Ok(Some(asset)) => asset,
            Ok(None) => return Ok(None),
            Err(error)
                if codes::FORWARD_OPERATION_INTERRUPTED.is(&error)
                    || cancel.load(Ordering::SeqCst)
                    || self.stopping.load(Ordering::Acquire) =>
            {
                return Err(error);
            }
            Err(_) => return Ok(None),
        };
        let core = self.clone();
        let account_s = account.to_owned();
        let read =
            blocking(move || read_record_source(&core, &account_s, &asset, MediaKind::Image));
        Ok(read.await.ok())
    }

    /// Upload one item's prepared objects, as the media send path does: check the forward's
    /// account fence and resolve the CDN route under the account writer, upload with the writer
    /// released, then check the fence again. A fence failure is an error, which stops the
    /// forward; an upload that fails without one makes the item `Failed`.
    async fn upload_record_item(
        self: &Arc<Self>,
        account: &str,
        fence: &ForwardFence,
        uploads: RecordUploads,
        cancel: &Arc<AtomicBool>,
    ) -> Result<ItemCopy> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let (account_s, fence, flag) = (account.to_owned(), fence.clone(), cancel.clone());
        blocking(move || {
            let mut permit = AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let (mut state, _) = core.forward_state(&account_s, &fence)?;
            let Ok(cdn) = core
                .account_upstream(&account_s)
                .and_then(|upstream| upstream.media_transport_route(&mut state, None))
            else {
                return Ok(ItemCopy::Failed);
            };
            core.save_state(&account_s, &state)?;
            let progress = |_: u64, _: Option<u64>| core.check_forward_running(&flag);
            let uploaded = permit.transfer(&core, &account_s, || {
                upload_record_copies(&*cdn, &uploads, &progress)
            });
            // The writer is held again: the account must still be the one the plan names.
            core.forward_state(&account_s, &fence)?;
            match uploaded {
                Ok(copies) => Ok(ItemCopy::Copied(Box::new(copies))),
                Err(_) => {
                    core.check_forward_running(&flag)?;
                    Ok(ItemCopy::Failed)
                }
            }
        })
        .await
    }
}

#[cfg(test)]
#[path = "forward_media_tests.rs"]
mod tests;
