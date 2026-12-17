//! Attachments and note bodies inside saved Favorites (`favorite.db`).
//!
//! Each picture, video, file or note body `<dataitem>` inside a favorite's
//! `<favitem>` XML is listed, downloaded and cached through the daemon's
//! shared media asset and job stack (`media_assets` / `media_jobs`), with
//! `messageId: null`, `favoriteId: Some(id)` and `itemId: Some(dataId)`.
//!
//! Verified bytes are written to the official WeChat 4.x V2 Favorites cache
//! (`<account_dir>/business/favorite/{data|thumb}/<fileid[0..2]>/<fileid>`)
//! whenever the account's `image_dat` key and profile writer guards allow it,
//! and served from there before any network transfer. When official writeback
//! is unavailable (for example, no `image_dat` key), verified bytes remain in
//! the daemon's encrypted media cache (`officialWriteback: blocked`).
use super::*;
use std::io::Read;
use wechat_error::codes;
use wechat_profile::{FavoriteMediaSlot, FavoriteSyncStatus};
use wechat_protocol::favorites::{
    is_favorite_media_expired_code, is_favorite_media_retryable_code, FavoriteDownloadDescriptor,
};

#[path = "media_favorites_xml.rs"]
mod xml;

use xml::{
    discover_favorite_copies, find_data_item, note_body_data_ids, unsupported_code_for_reason,
    validate_note_body_file, validate_note_body_reader, PlannedFavoriteCopy,
    MAX_FAVORITE_IMAGE_BYTES,
};
pub(super) use xml::{favorite_profile_key, parse_favorite_profile_key};

/// Maximum number of uncached `WeNoteHtmlFile` bodies prefetched in one
/// Favorites sync pass.
pub(crate) const MAX_NOTE_BODY_PREFETCH_PER_SYNC: usize = 10;

/// Single renewability rule for failed Favorites media downloads, shared by
/// `fail_media_job`, `report_renewal` and `start_favorite_media_transfer`.
///
/// Explicit requests may renew any failed Favorites download except permanent
/// expiry, unsupported/invalid metadata, or content/size-limit verdicts that
/// cannot change for the same bytes.
pub(super) fn favorite_failure_retryable(reason: Option<&str>) -> bool {
    let Some(code) = reason else {
        return true;
    };
    if code.starts_with("unsupported") || code.ends_with("_unsupported") {
        return false;
    }
    !matches!(
        code,
        "media_expired"
            | "media_metadata_invalid"
            | "media_metadata_unavailable"
            | "media_key_missing"
            | "media_source_changed"
            | "media_identity_unavailable"
            | "source_size_limit"
            | "image_size_limit"
            | "image_decode_failed"
            | "image_decode_limit"
            | "image_no_frames"
            | "jpeg_trailer_missing"
            | "png_trailer_missing"
            | "gif_trailer_missing"
            | "webp_length_invalid"
            | "wxgf_invalid"
            | "wxgf_partition_missing"
            | "wxgf_partition_limit"
            | "wxgf_key_picture_missing"
            | "wxgf_decode_failed"
            | "wxgf_preview_limit"
    )
}

pub(super) type FavoriteDownloadOutcome = (
    OwnedPayload,
    String,
    Option<MediaVariant>,
    Option<u32>,
    Option<&'static str>,
);

fn map_favorite_cdn_error(error: anyhow::Error) -> anyhow::Error {
    if let Some(rejected) = wechat_protocol::ServiceRejected::find(&error) {
        if rejected.service == wechat_protocol::Service::CdnDownload {
            let code = i64::from(rejected.code);
            if is_favorite_media_expired_code(code) {
                return error.context(codes::MEDIA_EXPIRED);
            }
            if is_favorite_media_retryable_code(code) {
                return error.context(codes::TRANSPORT_UNAVAILABLE);
            }
        }
    }
    if error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<wechat_protocol::transport::TransportError>(),
            Some(
                wechat_protocol::transport::TransportError::Disconnected
                    | wechat_protocol::transport::TransportError::Timeout
                    | wechat_protocol::transport::TransportError::Interrupted
            )
        )
    }) {
        return error.context(codes::TRANSPORT_UNAVAILABLE);
    }
    error
}

impl Core {
    /// Check that a Favorite media handle's source favorite and `<dataitem>`
    /// still exist in `favorite.db` with the same immutable download fields.
    pub(super) fn authorize_favorite_media(
        &self,
        account: &str,
        binding: &identity::FavoriteIdentity,
    ) -> Result<()> {
        let reader = self.profile_reader_owned(account)?;
        let item = reader
            .favorite_item(binding.favorite_id)?
            .filter(|row| {
                row.sync_status != Some(FavoriteSyncStatus::NoDetail) && !row.content.is_empty()
            })
            .context(codes::MEDIA_SOURCE_CHANGED)?;
        let data_item =
            find_data_item(&item.content, &binding.data_id).context(codes::MEDIA_SOURCE_CHANGED)?;
        ensure!(
            data_item.identity_hash(binding.favorite_id)? == binding.item_hash,
            codes::MEDIA_SOURCE_CHANGED
        );
        Ok(())
    }

    /// List the media copies of one `<dataitem>` inside a saved favorite.
    /// Never starts a network download. Checks the official V2 Favorites cache
    /// first so already-cached verified copies return `available`.
    pub fn favorite_item_assets(
        &self,
        account: &str,
        favorite_id: u32,
        data_id: &str,
    ) -> Result<Vec<MediaAsset>> {
        let reader = self.profile_reader_owned(account)?;
        let favorite = reader
            .favorite_item(favorite_id)?
            .context(codes::FAVORITE_NOT_FOUND)?;
        ensure!(
            favorite.sync_status != Some(FavoriteSyncStatus::NoDetail)
                && !favorite.content.is_empty(),
            codes::FAVORITE_ITEM_NOT_FOUND
        );
        let item =
            find_data_item(&favorite.content, data_id).context(codes::FAVORITE_ITEM_NOT_FOUND)?;
        let item_hash = item.identity_hash(favorite_id)?;
        let binding = identity::FavoriteIdentity {
            favorite_id,
            data_id: item.data_id.clone(),
            item_hash,
        };
        discover_favorite_copies(&item)
            .into_iter()
            .map(|copy| self.list_favorite_copy(account, &reader, &binding, copy))
            .collect()
    }

    /// [`Self::favorite_item_assets`] under the account lock, for API requests.
    pub(crate) async fn favorite_item_assets_locked(
        self: &Arc<Self>,
        account: &str,
        favorite_id: u32,
        data_id: &str,
    ) -> Result<Vec<MediaAsset>> {
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let (account, data_id) = (account.to_owned(), data_id.to_owned());
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            core.favorite_item_assets(&account, favorite_id, &data_id)
        })
        .await?
    }

    fn list_favorite_copy(
        &self,
        account: &str,
        reader: &wechat_profile::ProfileReader,
        binding: &identity::FavoriteIdentity,
        copy: PlannedFavoriteCopy,
    ) -> Result<MediaAsset> {
        let identity_digest = digest(&serde_json::to_vec(&(
            "favorite-item-v1",
            account,
            binding.favorite_id,
            &binding.data_id,
            copy.variant,
            &binding.item_hash,
        ))?);
        let id = format!("asset_{}", &identity_digest[..40]);
        let existing = self
            .store
            .media_asset(account, &id)
            .ok()
            .filter(|_| self.store.touch_media_asset(account, &id).unwrap_or(false));
        let mut asset = if let Some(existing) = existing {
            serde_json::from_value(existing.metadata)?
        } else {
            let (state, reason, retryable, official_writeback) = match copy.unsupported_reason {
                Some(code) => (
                    "unsupported".into(),
                    Some(code.as_str().into()),
                    false,
                    "unsupported".into(),
                ),
                None => ("pending".into(), None, true, "pending".into()),
            };
            let asset = MediaAsset {
                id: id.clone(),
                account_id: account.into(),
                message_id: None,
                favorite_id: Some(binding.favorite_id),
                item_id: Some(binding.data_id.clone()),
                kind: copy.kind,
                variant: copy.variant,
                actual_variant: None,
                state,
                content_type: None,
                byte_length: None,
                advertised_byte_length: copy.expected_bytes,
                auto_download_allowed: None,
                sha256: None,
                filename: copy.filename.clone(),
                expires_at: None,
                reason,
                retryable,
                job_id: None,
                content_url: None,
                animation_frames: None,
                preview: None,
                official_writeback,
            };
            let sealed = self.vault.seal(
                account,
                &format!("plan:{id}"),
                &serde_json::to_vec(&identity::AuthorizedPlan {
                    identity: None,
                    favorite: Some(binding.clone()),
                    plan: copy.plan.clone(),
                })?,
            )?;
            self.store.put_media_asset(
                account,
                &MediaAssetRecord {
                    id: id.clone(),
                    message_id: None,
                    variant: serde_json::to_value(copy.variant)?.as_str().unwrap().into(),
                    kind: serde_json::to_value(copy.kind)?.as_str().unwrap().into(),
                    metadata: serde_json::to_value(&asset)?,
                    plan: sealed,
                    payload: None,
                },
            )?;
            asset
        };
        let has_active_job = asset
            .job_id
            .as_deref()
            .and_then(|jid| self.store.media_job(account, jid).ok())
            .is_some_and(|job| matches!(job.state.as_str(), "queued" | "running"));
        if asset.state != "available"
            && !has_active_job
            && copy.unsupported_reason != Some(codes::UNSUPPORTED_MEDIA)
        {
            asset = self.adopt_official_favorite_cache(account, reader, &id, &copy, asset)?;
        }
        if asset.state == "available" && asset.official_writeback != "complete" {
            asset = self.repair_favorite_cached_asset(account, asset)?;
        }
        self.authorize_media_record(account, &self.store.media_asset(account, &id)?)?;
        asset.advertised_byte_length = copy.expected_bytes;
        asset.auto_download_allowed = Some(automatic::allowed(&asset, 0));
        self.report_renewal(account, &mut asset);
        Ok(asset)
    }

    /// Adopt verified bytes already present in `<account_dir>/business/favorite/`
    /// before any download. Never clobbers or downloads.
    ///
    /// WeChat's V2 file format has no authentication tag, so a file on disk is
    /// adopted only when the XML declares a valid MD5 and the decrypted bytes
    /// match it (plus `fullsize`/`thumbfullsize` when present).
    fn adopt_official_favorite_cache(
        &self,
        account: &str,
        reader: &wechat_profile::ProfileReader,
        id: &str,
        copy: &PlannedFavoriteCopy,
        mut asset: MediaAsset,
    ) -> Result<MediaAsset> {
        let Some(expected_md5) = copy.expected_md5.as_deref() else {
            return Ok(asset);
        };
        let Ok(verified) = reader.verified_favorite_media(copy.slot, &copy.file_key) else {
            return Ok(asset);
        };
        if !expected_md5.eq_ignore_ascii_case(&verified.md5)
            || copy
                .expected_bytes
                .is_some_and(|expected| expected != verified.byte_length)
        {
            return Ok(asset);
        }
        let Ok((mime, frames)) =
            self.validate_official_favorite_copy(reader, copy, verified.byte_length)
        else {
            return Ok(asset);
        };
        asset.state = "available".into();
        asset.actual_variant = Some(copy.variant);
        asset.content_type = Some(mime);
        asset.byte_length = Some(verified.byte_length);
        asset.sha256 = Some(verified.sha256);
        asset.reason = None;
        asset.retryable = false;
        asset.job_id = None;
        asset.content_url = Some(format!("/v1/accounts/{account}/media/{id}/content"));
        asset.animation_frames = frames;
        asset.official_writeback = "complete".into();
        let key = favorite_profile_key(copy.slot, &copy.file_key);
        self.store.save_media_asset_in_profile(
            account,
            id,
            &serde_json::to_value(&asset)?,
            &key,
        )?;
        Ok(asset)
    }

    fn validate_official_favorite_copy(
        &self,
        reader: &wechat_profile::ProfileReader,
        copy: &PlannedFavoriteCopy,
        byte_length: u64,
    ) -> Result<(String, Option<u32>)> {
        let mut opened = reader.open_favorite_media(copy.slot, &copy.file_key, None)?;
        if copy.note_body {
            return validate_note_body_reader(&mut opened.reader, copy.markdown);
        }
        if matches!(copy.kind, MediaKind::File | MediaKind::Video)
            && copy.variant != MediaVariant::Thumbnail
        {
            return match copy.kind {
                MediaKind::File => Ok(("application/octet-stream".into(), None)),
                MediaKind::Video => {
                    let content_type =
                        wechat_media::inspect_video_reader(&mut opened.reader, byte_length)
                            .map_err(|_| anyhow::anyhow!(codes::MEDIA_INTEGRITY_FAILED))?;
                    Ok((content_type.into(), None))
                }
                _ => bail!(codes::UNSUPPORTED_MEDIA),
            };
        }
        ensure!(
            byte_length <= MAX_FAVORITE_IMAGE_BYTES as u64,
            codes::IMAGE_SIZE_LIMIT
        );
        let mut bytes = Vec::with_capacity(byte_length as usize);
        opened.reader.read_to_end(&mut bytes)?;
        validate_asset_bytes(copy.kind, copy.variant, &bytes)
    }

    /// Start downloading one copy of a favorite item's attachment.
    ///
    /// No idempotency key is required: a repeat joins a running job, returns
    /// immediately with `state: "available"` if the asset is already cached
    /// (including when adopted after an earlier failure or expiry), renews
    /// cancelled and retryable failed attempts under a new job key, and honors
    /// `retryable: false` by not starting new jobs for non-retryable failures.
    pub(crate) fn start_favorite_media_transfer(
        self: &Arc<Self>,
        account: &str,
        favorite_id: u32,
        data_id: &str,
        request: FavoriteMediaTransferRequest,
    ) -> Result<MediaJob> {
        let assets = self.favorite_item_assets(account, favorite_id, data_id)?;
        let asset = match &request.asset_id {
            Some(id) => assets
                .into_iter()
                .find(|a| &a.id == id)
                .context(codes::MEDIA_ASSET_NOT_FOUND)?,
            None => select_asset(assets, request.quality)?,
        };
        ensure!(
            request.quality == MediaVariant::Best
                || (asset.variant == request.quality
                    && (asset.state != "available"
                        || asset.actual_variant == Some(request.quality))),
            codes::UNSUPPORTED_MEDIA_VARIANT
        );
        if asset.state == "expired" {
            bail!(codes::MEDIA_EXPIRED);
        }
        if asset.state == "unsupported" {
            bail!(unsupported_code_for_reason(asset.reason.as_deref()));
        }
        // Always walk the full chain to the last existing job, then decide from
        // that job's own state and error_code rather than the asset's current
        // state (which tracks the newest link and would stall on earlier links).
        let mut key = format!("download:{}", asset.id);
        let mut tail: Option<MediaJobRecord> = None;
        while let Ok(job) = self.store.media_job_by_key(account, &key) {
            key = format!("download:{}:after:{}", asset.id, job.id);
            tail = Some(job);
        }
        if let Some(last) = tail {
            match last.state.as_str() {
                "queued" | "running" => {
                    if last.state == "queued" {
                        self.spawn_media_worker(account, &last.id);
                    }
                    return Ok(public_job(account, &last));
                }
                "available" if asset.state == "available" => {
                    return Ok(public_job(account, &last));
                }
                "cancelled" | "available" => {}
                "failed" => {
                    if asset.state != "available"
                        && !favorite_failure_retryable(last.error_code.as_deref())
                    {
                        return Ok(public_job(account, &last));
                    }
                }
                _ => {
                    if asset.state != "available" {
                        return Ok(public_job(account, &last));
                    }
                }
            }
        } else if asset.state == "failed" && !favorite_failure_retryable(asset.reason.as_deref()) {
            if let Some(existing) = asset
                .job_id
                .as_deref()
                .and_then(|jid| self.store.media_job(account, jid).ok())
            {
                return Ok(public_job(account, &existing));
            }
            bail!(codes::MEDIA_JOB_NOT_RETRYABLE);
        }
        let id = format!("job_{}", uuid::Uuid::new_v4());
        let hash = digest(asset.id.as_bytes());
        let (row, created) = self.store.create_media_job(
            account,
            &id,
            &key,
            &hash,
            "download",
            &json!({"assetId": asset.id, "favoriteId": favorite_id, "completedBytes": 0}),
            b"",
        )?;
        if created && asset.state == "available" {
            let mut row = row;
            row.state = "available".into();
            row.phase = "completed".into();
            row.data["completedBytes"] = asset.byte_length.into();
            row.data["totalBytes"] = asset.byte_length.into();
            let saved = self.store.save_media_job(account, &row)?;
            return Ok(public_job(account, &saved));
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
        Ok(public_job(account, &row))
    }

    /// Execute one Favorites CDN download step inside `perform_download_guarded`.
    pub(super) fn download_favorite_media(
        &self,
        job: download::DownloadJob<'_>,
        permit: Option<&mut MediaAccountPermit>,
        descriptor: FavoriteDownloadDescriptor,
        note_body: bool,
        markdown: bool,
    ) -> Result<FavoriteDownloadOutcome> {
        let download::DownloadJob {
            account,
            id,
            asset,
            progress,
            ..
        } = job;
        let mut state = self.account_state(account)?;
        let cdn = self
            .account_upstream(account)?
            .media_transport_route(&mut state, None)?;
        self.save_state(account, &state)?;
        let unlocked = permit.is_some();
        let fence = unlocked
            .then(|| self.media_authorization_fence(account))
            .transpose()?;
        // Stream every file, full video and note body (including unknown-size
        // note bodies) to a private file in O(1) RAM. Only pictures and
        // thumbnails (capped at `MAX_FAVORITE_IMAGE_BYTES`) stay in memory.
        let streamed = matches!(asset.kind, MediaKind::File | MediaKind::Video)
            && asset.variant != MediaVariant::Thumbnail;
        let (payload, receipt, mime, frames) =
            cdn_transfer(if unlocked { permit } else { None }, self, account, || {
                // Integrity rule: when the XML carries an MD5, require an exact
                // MD5 match (and exact size when present). Without an MD5, the
                // file is never adopted from disk and a CDN download is accepted
                // only on an exact size match when `fullsize`/`thumbfullsize` is
                // present (or as decrypted when neither MD5 nor size exists).
                if streamed {
                    let mut got = None;
                    let file = PlainFile::write_with("wechat-fav-download-", |output| {
                        got = Some(
                            cdn.download_favorite_to(&descriptor, progress, output)
                                .map_err(map_favorite_cdn_error)?,
                        );
                        Ok(())
                    })?;
                    let receipt = got.context(codes::MEDIA_INTEGRITY_FAILED)?;
                    ensure!(
                        file.byte_length == receipt.byte_length
                            && file.sha256 == receipt.sha256
                            && descriptor
                                .expected_bytes
                                .is_none_or(|n| n == file.byte_length)
                            && descriptor
                                .expected_md5
                                .as_deref()
                                .is_none_or(|m| m.eq_ignore_ascii_case(&file.md5)),
                        codes::MEDIA_INTEGRITY_FAILED
                    );
                    let (mime, frames) = if note_body {
                        validate_note_body_file(&file, markdown)?
                    } else {
                        validate_asset_file(asset.kind, &file)?
                    };
                    return Ok((OwnedPayload::File(file), receipt, mime, frames));
                }
                let (bytes, receipt) = cdn
                    .download_favorite(&descriptor, progress)
                    .map_err(map_favorite_cdn_error)?
                    .into_parts();
                ensure!(
                    bytes.len() <= MAX_FAVORITE_IMAGE_BYTES,
                    codes::IMAGE_SIZE_LIMIT
                );
                ensure!(
                    descriptor
                        .expected_bytes
                        .is_none_or(|n| n == bytes.len() as u64)
                        && descriptor
                            .expected_md5
                            .as_deref()
                            .is_none_or(|m| m.eq_ignore_ascii_case(&receipt.md5)),
                    codes::MEDIA_INTEGRITY_FAILED
                );
                let (mime, frames) = validate_asset_bytes(asset.kind, asset.variant, &bytes)?;
                Ok((OwnedPayload::Bytes(bytes), receipt, mime, frames))
            })?;
        if let Some(fence) = fence {
            self.resume_media_state(account, id, &fence)?;
        } else {
            self.active_media_job(account, id)?;
        }
        ensure!(
            receipt.byte_length == payload.as_payload().len(),
            codes::MEDIA_INTEGRITY_FAILED
        );
        let slot = if descriptor.thumbnail {
            FavoriteMediaSlot::Thumb
        } else {
            FavoriteMediaSlot::Data
        };
        let writeback = self.project_favorite_media_payload(
            account,
            id,
            asset,
            slot,
            &descriptor.file_key,
            payload.as_payload(),
        );
        Ok((payload, mime, Some(asset.variant), frames, Some(writeback)))
    }

    pub(super) fn project_favorite_media_payload(
        &self,
        account: &str,
        intent: &str,
        asset: &MediaAsset,
        slot: FavoriteMediaSlot,
        file_key: &str,
        payload: Payload<'_>,
    ) -> &'static str {
        let attempt = || -> Result<()> {
            self.authorize_media_record(account, &self.store.media_asset(account, &asset.id)?)?;
            let options = self.write_options(account, intent)?;
            let (location, keys) = self.profile_location_keys(account)?;
            wechat_profile::apply_favorite_media(
                &location,
                &keys,
                slot,
                file_key,
                payload.profile(),
                &options,
            )?;
            Ok(())
        };
        if attempt().is_ok() {
            "complete"
        } else {
            "blocked"
        }
    }

    pub(super) fn repair_favorite_cached_asset(
        &self,
        account: &str,
        mut asset: MediaAsset,
    ) -> Result<MediaAsset> {
        let record = self.store.media_asset(account, &asset.id)?;
        self.authorize_media_record(account, &record)?;
        if asset.state != "available"
            || ["complete", "unsupported"].contains(&asset.official_writeback.as_str())
        {
            return Ok(asset);
        }
        let DownloadPlan::FavoriteCdn { descriptor, .. } = self.asset_plan(account, &record)?.plan
        else {
            return Ok(asset);
        };
        let Some(file) = self.asset_file(account, &asset)? else {
            return Ok(asset);
        };
        let slot = if descriptor.thumbnail {
            FavoriteMediaSlot::Thumb
        } else {
            FavoriteMediaSlot::Data
        };
        let intent = format!("media-cache-repair:{}", asset.id);
        let status = self.project_favorite_media_payload(
            account,
            &intent,
            &asset,
            slot,
            &descriptor.file_key,
            Payload::File(&file),
        );
        asset.official_writeback = status.into();
        self.store
            .save_media_asset(account, &asset.id, &serde_json::to_value(&asset)?, None)?;
        let _ = self.release_to_profile_payload(account, &asset, Payload::File(&file));
        Ok(asset)
    }

    /// Return the official Favorites cache `(slot, file_key)` for `asset` from
    /// its sealed plan, when it is a Favorites CDN asset.
    pub(super) fn favorite_asset_cache_slot(
        &self,
        account: &str,
        asset_id: &str,
    ) -> Result<Option<(FavoriteMediaSlot, String)>> {
        let record = self.store.media_asset(account, asset_id)?;
        let DownloadPlan::FavoriteCdn { descriptor, .. } = self.asset_plan(account, &record)?.plan
        else {
            return Ok(None);
        };
        let slot = if descriptor.thumbnail {
            FavoriteMediaSlot::Thumb
        } else {
            FavoriteMediaSlot::Data
        };
        Ok(Some((slot, descriptor.file_key.clone())))
    }

    /// Bounded background prefetch of uncached `WeNoteHtmlFile` bodies after a
    /// Favorites detail read (`BatchGetFavItem` CGI 402).
    ///
    /// Skips bodies already cached, starts at most
    /// [`MAX_NOTE_BODY_PREFETCH_PER_SYNC`] transfers per pass, and ignores
    /// per-item errors so sync is never blocked or failed.
    pub(crate) fn prefetch_favorite_note_bodies(
        self: &Arc<Self>,
        account: &str,
        favorite_ids: &[u32],
    ) -> usize {
        if favorite_ids.is_empty()
            || self.upstream.kind() == crate::upstream::UpstreamKind::Simulator
            || tokio::runtime::Handle::try_current().is_err()
            || self.stopping.load(Ordering::Acquire)
            || self.media_network_suspended(account).unwrap_or(true)
            || self
                .store
                .runtime(account, "desired")
                .ok()
                .flatten()
                .as_deref()
                != Some(b"connected")
        {
            return 0;
        }
        let Ok(reader) = self.profile_reader_owned(account) else {
            return 0;
        };
        let mut started = 0usize;
        for &favorite_id in favorite_ids {
            if started >= MAX_NOTE_BODY_PREFETCH_PER_SYNC {
                break;
            }
            let Ok(Some(row)) = reader.favorite_item(favorite_id) else {
                continue;
            };
            if row.sync_status == Some(FavoriteSyncStatus::NoDetail) || row.content.is_empty() {
                continue;
            }
            for data_id in note_body_data_ids(&row.content) {
                if started >= MAX_NOTE_BODY_PREFETCH_PER_SYNC {
                    break;
                }
                let Ok(assets) = self.favorite_item_assets(account, favorite_id, &data_id) else {
                    continue;
                };
                let Some(body) = assets
                    .into_iter()
                    .find(|asset| asset.variant == MediaVariant::Original)
                else {
                    continue;
                };
                if body.state != "pending" {
                    continue;
                }
                let request = FavoriteMediaTransferRequest {
                    asset_id: Some(body.id),
                    quality: MediaVariant::Original,
                };
                if self
                    .start_favorite_media_transfer(account, favorite_id, &data_id, request)
                    .is_ok()
                {
                    started += 1;
                }
            }
        }
        started
    }
}

#[cfg(test)]
#[path = "media_favorites_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "media_favorites_edge_tests.rs"]
mod edge_tests;
