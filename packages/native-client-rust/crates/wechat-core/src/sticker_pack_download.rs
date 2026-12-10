//! Explicit pack acquisition. A locator never establishes account membership.
use super::sticker_media::sticker_extension;
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use wechat_error::codes;
use wechat_profile::StickerPackCacheKind as Cache;
use wechat_protocol::sticker_packs as wire;

/// What finishing an acquisition reads from the pack's detail and captions.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct PackContents {
    /// Item IDs in service order; the archive is checked against them.
    pub(super) items: Vec<String>,
    /// Captions by item, written to the profile when the pack is added.
    pub(super) captions: Vec<wire::StickerPackCaption>,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Acquisition {
    pub(super) pack: String,
    pub(super) item: Option<String>,
    pub(super) fence: MediaAuthorizationFence,
    pub(super) submitted: bool,
    /// The acquisition reply, kept until the acquisition finishes.
    #[serde(default, with = "super::plan_compaction::plan_bytes::option")]
    pub(super) reply: Option<Vec<u8>>,
    /// Plans written by earlier versions keep the decoded detail and captions
    /// in place of `contents`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) detail: Option<wire::StickerPackDetail>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) captions: Option<wire::StickerPackCaptions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) contents: Option<PackContents>,
    pub(super) locator: Option<MediaDescriptor>,
}
impl Acquisition {
    fn contents(&self) -> Result<PackContents> {
        if let Some(contents) = &self.contents {
            return Ok(contents.clone());
        }
        let detail = self
            .detail
            .as_ref()
            .context(codes::STICKER_METADATA_INCOMPLETE)?;
        Ok(PackContents {
            items: detail.items.iter().map(|item| item.id.clone()).collect(),
            captions: self
                .captions
                .iter()
                .flat_map(|captions| captions.items.clone())
                .collect(),
        })
    }
}

pub(super) fn pack_asset_id(pack: &str, item: &str, role: &str) -> String {
    format!(
        "sticker_pack_{}_{}_{}",
        &digest(pack.as_bytes())[..24],
        item,
        role
    )
}
impl Core {
    /// Acquire one selected pack, or its selected item, through an idempotent job.
    /// Unadded content remains temporary; it never fabricates profile membership.
    pub(crate) fn download_sticker_pack(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        pack: &str,
        item: Option<&str>,
    ) -> Result<MediaJob> {
        ensure!(
            !key.is_empty() && key.len() <= 200 && !key.chars().any(char::is_control),
            codes::INVALID_IDEMPOTENCY_KEY
        );
        ensure!(
            !pack.is_empty() && pack.len() <= 1024 && !pack.chars().any(char::is_control),
            codes::INVALID_STICKER_PACK_ID
        );
        if let Some(item) = item {
            ensure!(
                item.len() == 32 && item.bytes().all(|b| b.is_ascii_hexdigit()),
                codes::INVALID_STICKER_ID
            );
        }
        let hash = digest(&serde_json::to_vec(&(pack, item))?);
        let key = format!("pack-download:{key}");
        if let Some(row) = self.store.find_media_job(account, &key, &hash)? {
            return Ok(public_job(account, &row));
        }
        self.account_state(account)?;
        let id = format!("job_{}", uuid::Uuid::new_v4());
        let plan = Acquisition {
            pack: pack.into(),
            item: item.map(str::to_ascii_lowercase),
            fence: self.media_authorization_fence(account)?,
            submitted: false,
            reply: None,
            detail: None,
            captions: None,
            contents: None,
            locator: None,
        };
        let payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(&plan)?,
        )?;
        let (row, created) = self.store.create_media_job(account, &id, &key, &hash, "sticker_acquire",
            &json!({"packId":pack,"preparationId":id,"serverAcceptance":"pending","profileWriteback":"not_applicable","result":{"serverAcceptance":"pending"}}), &payload)?;
        if created {
            self.spawn_media_worker(account, &row.id);
        }
        Ok(public_job(account, &row))
    }
    fn acquisition(&self, account: &str, id: &str) -> Result<Acquisition> {
        let row = self.store.media_job(account, id)?;
        Ok(serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("media-job:{id}"),
            &row.payload,
        )?)?)
    }
    fn save_acquisition(&self, account: &str, id: &str, plan: &Acquisition) -> Result<()> {
        let mut row = self.store.media_job(account, id)?;
        row.payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(plan)?,
        )?;
        if plan.locator.is_some() {
            row.data["serverAcceptance"] = "accepted".into();
            row.data["result"]["serverAcceptance"] = "accepted".into();
        }
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
    pub(super) fn perform_sticker_pack_download(
        &self,
        account: &str,
        id: &str,
        permit: &mut MediaAccountPermit,
    ) -> Result<()> {
        let mut plan = self.acquisition(account, id)?;
        ensure!(
            !plan.submitted || plan.locator.is_some(),
            codes::STICKER_SUBMISSION_NEEDS_REVIEW
        );
        let archive_id = format!("{id}_archive");
        let owned = self.media_content_owned(account, &archive_id, true).ok();
        ensure!(
            owned.is_some() || self.store.media_job(account, id)?.phase != "projecting",
            codes::MEDIA_NOT_CACHED
        );
        let bytes = if let Some(content) = owned {
            content.bytes
        } else {
            if plan.locator.is_none() {
                let mut state = self.resume_media_state(account, id, &plan.fence)?;
                let raw = permit.transfer(self, account, || {
                    self.native_request(account, &mut state, async |ctx| {
                        ctx.sticker_pack_detail_raw(&plan.pack).await
                    })
                })?;
                let detail_code = wechat_protocol::protobuf::base_code(
                    &wechat_protocol::protobuf::decode(&raw)?,
                )?;
                if detail_code != 0 {
                    return Err(anyhow::Error::new(StickerServiceRejected {
                        stage: "sticker_pack_detail",
                        code: detail_code,
                    })
                    .context(codes::STICKER_PACK_DETAIL_REJECTED));
                }
                let detail = wire::decode_sticker_pack_detail(&raw, &plan.pack)?;
                ensure!(
                    super::sticker_catalog::eligible_pack(&detail.summary),
                    codes::STICKER_PACK_NOT_ELIGIBLE
                );
                ensure!(
                    !detail.items.is_empty()
                        && plan
                            .item
                            .as_ref()
                            .is_none_or(|id| detail.items.iter().any(|item| &item.id == id)),
                    codes::STICKER_PACK_ITEM_NOT_FOUND
                );
                let mut state = self.resume_media_state(account, id, &plan.fence)?;
                let captions = permit.transfer(self, account, || {
                    self.native_request(account, &mut state, async |ctx| {
                        ctx.sticker_pack_captions_raw(&plan.pack).await
                    })
                })?;
                let captions_code = wechat_protocol::protobuf::base_code(
                    &wechat_protocol::protobuf::decode(&captions)?,
                )?;
                if captions_code != 0 {
                    return Err(anyhow::Error::new(StickerServiceRejected {
                        stage: "sticker_pack_captions",
                        code: captions_code,
                    })
                    .context(codes::STICKER_PACK_CAPTIONS_REJECTED));
                }
                plan.contents = Some(PackContents {
                    items: detail.items.iter().map(|item| item.id.clone()).collect(),
                    captions: wire::decode_sticker_pack_captions(&captions)?.items,
                });
                self.phase_media(account, id, "submitting")?;
                plan.submitted = true;
                self.save_acquisition(account, id, &plan)?;
                let mut state = self.resume_media_state(account, id, &plan.fence)?;
                let raw = permit.transfer(self, account, || {
                    self.native_request(account, &mut state, async |ctx| {
                        ctx.sticker_pack_acquisition_raw(&plan.pack).await
                    })
                })?;
                plan.reply = Some(raw.clone());
                self.save_acquisition(account, id, &plan)?;
                let code = wechat_protocol::protobuf::base_code(
                    &wechat_protocol::protobuf::decode(&raw)?,
                )?;
                if code != 0 {
                    self.phase_media(account, id, "rejected")?;
                    return Err(anyhow::Error::new(StickerServiceRejected {
                        stage: "acquisition",
                        code,
                    })
                    .context(codes::STICKER_PACK_ACQUISITION_REJECTED));
                }
                plan.locator = Some(wire::decode_sticker_pack_acquisition(&raw)?);
                self.save_acquisition(account, id, &plan)?;
            }
            self.phase_media(account, id, "downloading")?;
            let mut state = self.resume_media_state(account, id, &plan.fence)?;
            let config = permit.transfer(self, account, || {
                self.native_request(account, &mut state, async |ctx| ctx.cdn_config().await)
            })?;
            let cdn = self.native_media_transport(config)?;
            // The official client downloads pack archives as storage objects.
            // Its task ID is the archive task kind (2), an underscore and the
            // product ID; some archives are only served on this route.
            let downloaded = permit.transfer(self, account, || {
                cdn.download_storage(
                    plan.locator.as_ref().unwrap(),
                    &format!("2_{}", plan.pack),
                    &|n, t| self.progress_media(account, id, n, t),
                )
            })?;
            self.resume_media_state(account, id, &plan.fence)?;
            ensure!(
                downloaded.substituted_filetype.is_none_or(|t| t == 5),
                codes::UNSUPPORTED_MEDIA_VARIANT
            );
            self.store_pack_bytes(
                account,
                id,
                &archive_id,
                "pack.zip",
                &downloaded.bytes,
                "application/zip",
                0,
            )?;
            downloaded.bytes
        };
        let ids = plan.contents()?.items;
        let archive = permit.transfer(self, account, || {
            wechat_media::decode_sticker_archive(&bytes, &plan.pack, &ids)
        })?;
        self.resume_media_state(account, id, &plan.fence)?;
        self.phase_media(account, id, "projecting")?;
        self.finish_verified_pack_content(account, id, &plan, archive)
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn store_pack_bytes(
        &self,
        account: &str,
        job: &str,
        id: &str,
        filename: &str,
        bytes: &[u8],
        mime: &str,
        frames: u32,
    ) -> Result<MediaAsset> {
        let mut asset = MediaAsset {
            id: id.into(),
            account_id: account.into(),
            message_id: None,
            favorite_id: None,
            item_id: None,
            kind: if mime == "application/zip" {
                MediaKind::File
            } else {
                MediaKind::Sticker
            },
            variant: MediaVariant::Original,
            actual_variant: Some(MediaVariant::Original),
            state: "available".into(),
            content_type: Some(mime.into()),
            byte_length: Some(bytes.len() as u64),
            advertised_byte_length: None,
            auto_download_allowed: Some(false),
            sha256: Some(digest(bytes)),
            filename: Some(filename.into()),
            expires_at: None,
            reason: None,
            retryable: false,
            job_id: Some(job.into()),
            content_url: Some(format!("/v1/accounts/{account}/media/{id}/content")),
            animation_frames: (frames > 0 && mime != "image/x-wxgf").then_some(frames),
            official_writeback: "not_applicable".into(),
            preview: None,
        };
        if mime == "image/x-wxgf" {
            asset.preview = self.cache_wxgf_preview(account, id, bytes).ok();
        } else if frames > 0 {
            if let Ok(preview) = wechat_media::sticker_preview(bytes) {
                let sheet = preview.contact_sheet;
                let extension = if sheet.inspection.content_type == "image/png" {
                    "png"
                } else {
                    "jpg"
                };
                asset.preview = Some(MediaImagePreview {
                    source_sha256: digest(bytes),
                    content_type: sheet.inspection.content_type,
                    byte_length: sheet.bytes.len() as u64,
                    sha256: digest(&sheet.bytes),
                    filename: format!("{id}.preview.{extension}"),
                    content_url: format!(
                        "/v1/accounts/{account}/media/{id}/content?representation=preview"
                    ),
                });
            }
        }
        let mut metadata = serde_json::to_value(&asset)?;
        metadata["preparationExpiresAt"] = (chrono::Utc::now().timestamp() + 86400).into();
        let payload = self
            .vault
            .seal_media(account, &format!("asset:{id}"), bytes)?;
        let plan = self.vault.seal(
            account,
            &format!("plan:{id}"),
            &serde_json::to_vec(&identity::AuthorizedPlan {
                identity: None,
                favorite: None,
                plan: DownloadPlan::CachedOnly,
            })?,
        )?;
        self.store.put_media_asset(
            account,
            &MediaAssetRecord {
                id: id.into(),
                message_id: None,
                variant: "original".into(),
                kind: if mime == "application/zip" {
                    "file"
                } else {
                    "sticker"
                }
                .into(),
                metadata: metadata.clone(),
                plan,
                payload: Some(payload.clone()),
            },
        )?;
        self.store
            .save_media_asset(account, id, &metadata, Some(&payload))?;
        Ok(asset)
    }
    fn finish_pack_content(
        &self,
        account: &str,
        job: &str,
        plan: &Acquisition,
        bytes: &[u8],
    ) -> Result<()> {
        let ids = plan.contents()?.items;
        let archive = wechat_media::decode_sticker_archive(bytes, &plan.pack, &ids)?;
        self.finish_verified_pack_content(account, job, plan, archive)
    }
    fn finish_verified_pack_content(
        &self,
        account: &str,
        job: &str,
        plan: &Acquisition,
        archive: wechat_media::StickerArchive,
    ) -> Result<()> {
        let added = self
            .profile_reader_owned(account)?
            .installed_sticker_packs()?
            .iter()
            .any(|p| p.id == plan.pack);
        let profile_writeback = if added { "complete" } else { "not_applicable" };
        if added {
            let mut originals = vec![];
            let mut thumbnails = vec![];
            let mut rows = vec![];
            for item in &archive.items {
                rows.push(wechat_profile::StickerPackFileRecord {
                    id: item.id.clone(),
                    file_type: item.file_type,
                    sort_order: i64::from(item.ordinal),
                    original_size: item.original.len() as u32,
                    original_offset: originals.len() as u32,
                    thumbnail_size: item.thumbnail.len() as u32,
                    thumbnail_offset: thumbnails.len() as u32,
                });
                originals.extend(&item.original);
                thumbnails.extend(&item.thumbnail);
            }
            let identity = self.profile_identity(account)?;
            let (location, keys) = self.profile_location_keys(account)?;
            let options = self.write_options(account, job)?;
            for (kind, data) in [
                (Cache::Original, originals.as_slice()),
                (Cache::Thumbnail, thumbnails.as_slice()),
                (Cache::Icon, archive.icon.as_slice()),
            ] {
                wechat_profile::apply_sticker_pack_cache(
                    &location,
                    identity.uin,
                    &identity.username,
                    &plan.pack,
                    kind,
                    data,
                    &options,
                )?;
                ensure!(
                    wechat_profile::read_sticker_pack_cache(
                        &location,
                        identity.uin,
                        &identity.username,
                        &plan.pack,
                        kind
                    )? == data,
                    codes::MEDIA_INTEGRITY_FAILED
                );
            }
            wechat_profile::apply_sticker_pack_content(
                &location, &keys, &plan.pack, &rows, &options,
            )?;
            let captions = plan
                .contents()?
                .captions
                .iter()
                .flat_map(|r| {
                    r.captions.iter().map(|(language, caption)| {
                        wechat_profile::StickerPackCaptionRecord {
                            id: r.id.clone(),
                            language: language.clone(),
                            caption: caption.clone(),
                        }
                    })
                })
                .collect::<Vec<_>>();
            wechat_profile::apply_sticker_pack_captions(
                &location, &keys, &plan.pack, &captions, &options,
            )?;
        }
        let mut output = vec![];
        for item in archive.items {
            if plan
                .item
                .as_ref()
                .is_some_and(|selected| selected != &item.id)
            {
                continue;
            }
            let inspection = wechat_media::inspect_image(&item.original)?;
            let extension = sticker_extension(&inspection.content_type)
                .context(codes::UNSUPPORTED_STICKER_ARCHIVE)?;
            let asset = self.store_pack_bytes(
                account,
                job,
                &pack_asset_id(&plan.pack, &item.id, "original"),
                &format!("{}.{extension}", item.id),
                &item.original,
                &inspection.content_type,
                inspection.frames,
            )?;
            let thumb = wechat_media::inspect_image(&item.thumbnail)?;
            let extension = sticker_extension(&thumb.content_type)
                .context(codes::UNSUPPORTED_STICKER_ARCHIVE_THUMBNAIL)?;
            self.store_pack_bytes(
                account,
                job,
                &pack_asset_id(&plan.pack, &item.id, "thumbnail"),
                &format!("{}.thumb.{extension}", item.id),
                &item.thumbnail,
                &thumb.content_type,
                thumb.frames,
            )?;
            if profile_writeback == "complete" {
                self.pack_profile_asset(account, &plan.pack, &item.id, "original", &asset)?;
                let id = pack_asset_id(&plan.pack, &item.id, "thumbnail");
                self.pack_profile_asset(
                    account,
                    &plan.pack,
                    &item.id,
                    "thumbnail",
                    &self.media_asset(account, &id)?,
                )?;
            }
            output.push(asset);
        }
        let icon_inspection = wechat_media::inspect_image(&archive.icon)?;
        let icon = self.store_pack_bytes(
            account,
            job,
            &pack_asset_id(&plan.pack, "icon", "icon"),
            "icon.png",
            &archive.icon,
            &icon_inspection.content_type,
            1,
        )?;
        if profile_writeback == "complete" {
            self.pack_profile_asset(account, &plan.pack, "icon", "icon", &icon)?;
        }
        let mut row = self.store.media_job(account, job)?;
        row.state = "available".into();
        row.phase = "completed".into();
        row.retryable = false;
        row.error_code = None;
        row.data["profileWriteback"] = profile_writeback.into();
        row.data["result"] = json!({"packId":plan.pack,"serverAcceptance":"accepted","profileWriteback":row.data["profileWriteback"],"membership":if added {"added"}else{"not_added"},"contentReadiness":"available","items":output});
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
    fn pack_profile_asset(
        &self,
        account: &str,
        pack: &str,
        item: &str,
        role: &str,
        asset: &MediaAsset,
    ) -> Result<()> {
        let mut asset = asset.clone();
        asset.official_writeback = "complete".into();
        let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&(pack, item, role))?);
        self.store.save_media_asset_in_profile(
            account,
            &asset.id,
            &serde_json::to_value(&asset)?,
            &format!("sticker-pack:{encoded}"),
        )?;
        Ok(())
    }
    pub(super) fn pack_cache_item(
        &self,
        account: &str,
        pack: &str,
        item: &str,
        role: &str,
    ) -> Result<Vec<u8>> {
        let identity = self.profile_identity(account)?;
        let (location, _) = self.profile_location_keys(account)?;
        let kind = match role {
            "original" => Cache::Original,
            "thumbnail" => Cache::Thumbnail,
            "icon" => Cache::Icon,
            _ => bail!(codes::UNSUPPORTED_MEDIA_VARIANT),
        };
        let bytes = wechat_profile::read_sticker_pack_cache(
            &location,
            identity.uin,
            &identity.username,
            pack,
            kind,
        )?;
        if role == "icon" {
            wechat_media::inspect_image(&bytes)?;
            return Ok(bytes);
        }
        let row = self
            .profile_reader_owned(account)?
            .sticker_pack_files(pack)?
            .into_iter()
            .find(|r| r.id == item)
            .context(codes::STICKER_PACK_ITEM_NOT_FOUND)?;
        let (offset, size) = if role == "original" {
            (row.original_offset, row.original_size)
        } else {
            (row.thumbnail_offset, row.thumbnail_size)
        };
        let end = offset
            .checked_add(size)
            .context(codes::MEDIA_INTEGRITY_FAILED)?;
        let slice = bytes
            .get(offset as usize..end as usize)
            .context(codes::MEDIA_INTEGRITY_FAILED)?;
        if role == "original" {
            use md5::Md5;
            ensure!(
                format!("{:x}", Md5::digest(slice)) == item,
                codes::MEDIA_INTEGRITY_FAILED
            );
        }
        wechat_media::inspect_image(slice)?;
        Ok(slice.to_vec())
    }
    pub(super) fn repair_sticker_pack_download(&self, account: &str, id: &str) -> Result<bool> {
        let plan = self.acquisition(account, id)?;
        ensure!(
            plan.locator.is_some(),
            codes::STICKER_SUBMISSION_NEEDS_REVIEW
        );
        let bytes = self
            .media_content_owned(account, &format!("{id}_archive"), true)?
            .bytes;
        self.finish_pack_content(account, id, &plan, &bytes)?;
        Ok(true)
    }
    /// Reduce a finished acquisition's plan to what a later pack add reads:
    /// the pack, selected item, item IDs, captions and archive locator. The
    /// reply and the decoded detail are dropped. Returns whether the plan was
    /// rewritten; one already reduced is left as it is.
    pub(super) fn compact_acquisition(&self, account: &str, row: &MediaJobRecord) -> Result<bool> {
        ensure!(
            row.kind == "sticker_acquire" && row.state == "available",
            codes::INVALID_STICKER_CONSUMER
        );
        let mut plan: Acquisition = serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("media-job:{}", row.id),
            &row.payload,
        )?)?;
        if plan.locator.is_none()
            || (plan.contents.is_some()
                && plan.reply.is_none()
                && plan.detail.is_none()
                && plan.captions.is_none())
        {
            return Ok(false);
        }
        plan.contents = Some(plan.contents()?);
        plan.reply = None;
        plan.detail = None;
        plan.captions = None;
        let sealed = self.vault.seal(
            account,
            &format!("media-job:{}", row.id),
            &serde_json::to_vec(&plan)?,
        )?;
        self.store
            .replace_media_job_payload(account, &row.id, &row.payload, &sealed)
    }
    pub(super) fn promote_owned_sticker_pack(&self, account: &str, pack: &str) -> Result<()> {
        for id in self.store.completed_sticker_acquisitions(account, pack)? {
            let Ok(bytes) = self.media_content(account, &format!("{id}_archive")) else {
                continue;
            };
            let plan = self.acquisition(account, &id)?;
            ensure!(
                plan.pack == pack && plan.locator.is_some(),
                codes::STICKER_PACK_IDENTITY_MISMATCH
            );
            let mut row = self.store.media_job(account, &id)?;
            row.data["profileWriteback"] = "pending".into();
            self.store.save_media_job(account, &row)?;
            if self
                .finish_pack_content(account, &id, &plan, &bytes.bytes)
                .is_err()
            {
                let mut row = self.store.media_job(account, &id)?;
                row.data["profileWriteback"] = "blocked".into();
                row.data["result"]["profileWriteback"] = "blocked".into();
                self.store.save_media_job(account, &row)?;
            }
            return Ok(());
        }
        Ok(())
    }
    pub(super) fn indexed_pack_asset(
        &self,
        account: &str,
        pack: &str,
        item: &str,
        role: &str,
    ) -> Option<MediaAsset> {
        let id = pack_asset_id(pack, item, role);
        if let Ok(asset) = self.media_asset(account, &id) {
            if asset.state == "available" && self.media_content(account, &id).is_ok() {
                return Some(asset);
            }
        }
        let bytes = self.pack_cache_item(account, pack, item, role).ok()?;
        let image = wechat_media::inspect_image(&bytes).ok()?;
        let extension = sticker_extension(&image.content_type)?;
        let asset = self
            .store_pack_bytes(
                account,
                "profile-index",
                &id,
                &format!("{item}.{extension}"),
                &bytes,
                &image.content_type,
                image.frames,
            )
            .ok()?;
        self.pack_profile_asset(account, pack, item, role, &asset)
            .ok()?;
        self.media_asset(account, &id).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StickerSendKind, StickerSendRequest, StickerSendSource};
    use md5::Md5;

    fn has_ffmpeg() -> bool {
        std::process::Command::new("ffmpeg")
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok()
    }

    #[tokio::test]
    async fn wxgf_pack_item_writes_back_to_profile_and_stays_sendable() {
        let (_dir, core) = crate::media::storage_tests::profile_core();
        let gif = include_bytes!("../../wechat-simulator/fixtures/sticker.gif");
        let wxgf = include_bytes!("../../wechat-media/tests/fixtures/static.wxgf");
        let png = wechat_media::sticker_preview(gif).unwrap().still.bytes;
        let item = format!("{:x}", Md5::digest(wxgf));
        let pack = "pack.fixture";
        core.project_sticker_packs(
            "one",
            vec![wechat_profile::StickerPackRecord {
                id: pack.into(),
                ..Default::default()
            }],
        )
        .unwrap();
        // The current-thread runtime reaches no await, so workers cannot make network calls.
        let job = core
            .download_sticker_pack("one", "pack-fixture", pack, None)
            .unwrap();
        let mut plan = core.acquisition("one", &job.id).unwrap();
        plan.contents = Some(PackContents {
            items: vec![item.clone()],
            captions: vec![],
        });
        core.finish_verified_pack_content(
            "one",
            &job.id,
            &plan,
            wechat_media::StickerArchive {
                icon: png.clone(),
                items: vec![wechat_media::StickerArchiveItem {
                    id: item.clone(),
                    ordinal: 1,
                    original: wxgf.to_vec(),
                    thumbnail: png.clone(),
                    file_type: 0,
                }],
            },
        )
        .unwrap();
        let result = core.media_job("one", &job.id).unwrap().result;
        assert_eq!(result["profileWriteback"], "complete");
        assert_eq!(result["contentReadiness"], "available");
        assert!(!core.store.incomplete_media_writeback("one").unwrap());
        let files = core
            .profile_reader_owned("one")
            .unwrap()
            .sticker_pack_files(pack)
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].id, item);
        assert_eq!(files[0].file_type, 0);

        let original = core
            .indexed_pack_asset("one", pack, &item, "original")
            .unwrap();
        assert_eq!(original.animation_frames, None);
        let content = core.media_content("one", &original.id).unwrap();
        assert_eq!(content.content_type, "image/x-wxgf");
        assert_eq!(content.filename, Some(format!("{item}.wxgf")));
        assert_eq!(content.bytes, wxgf);
        if has_ffmpeg() {
            let preview = core.media_preview_content("one", &original.id).unwrap();
            assert_eq!(preview.content_type, "image/jpeg");
            assert_eq!(preview.source_sha256, Some(content.sha256));
        } else {
            assert!(original.preview.is_none());
        }
        let thumb = core
            .media_content("one", &pack_asset_id(pack, &item, "thumbnail"))
            .unwrap();
        assert_eq!(thumb.content_type, "image/png");
        assert_eq!(thumb.filename, Some(format!("{item}.thumb.png")));
        assert_eq!(thumb.bytes, png);

        let send = core
            .send_sticker(
                "one",
                "pack-send",
                StickerSendRequest {
                    kind: StickerSendKind::Sticker,
                    thread_id: "filehelper".into(),
                    source: StickerSendSource::Pack {
                        pack_id: pack.into(),
                        sticker_id: item,
                    },
                },
            )
            .unwrap();
        let row = core.store.media_job("one", &send.id).unwrap();
        let (source, bytes) = core
            .source_bytes("one", row.data["sourceId"].as_str().unwrap())
            .unwrap();
        assert_eq!(source.media_type, "image/x-wxgf");
        assert_eq!(bytes, wxgf);
    }

    #[tokio::test]
    async fn unadded_pack_acquisition_does_not_block_export_or_queue_repair() {
        let (_dir, core) = crate::media::storage_tests::profile_core();
        let gif = include_bytes!("../../wechat-simulator/fixtures/sticker.gif");
        let png = wechat_media::sticker_preview(gif).unwrap().still.bytes;
        let item = format!("{:x}", Md5::digest(gif));
        let pack = "pack.unadded";
        let job = core
            .download_sticker_pack("one", "pack-unadded", pack, None)
            .unwrap();
        let mut plan = core.acquisition("one", &job.id).unwrap();
        plan.locator = Some(MediaDescriptor {
            file_id: "30570201".into(),
            aes_key: vec![0; 16],
            quality: wechat_protocol::media::MediaQuality::File,
            expected_bytes: Some(16),
            expected_md5: None,
            strict_size: true,
            expires_at: None,
        });
        plan.contents = Some(PackContents {
            items: vec![item.clone()],
            captions: vec![],
        });
        core.save_acquisition("one", &job.id, &plan).unwrap();
        core.finish_verified_pack_content(
            "one",
            &job.id,
            &plan,
            wechat_media::StickerArchive {
                icon: png.clone(),
                items: vec![wechat_media::StickerArchiveItem {
                    id: item,
                    ordinal: 1,
                    original: gif.to_vec(),
                    thumbnail: png,
                    file_type: 2,
                }],
            },
        )
        .unwrap();
        let result = core.media_job("one", &job.id).unwrap().result;
        assert_eq!(result["profileWriteback"], "not_applicable");
        assert!(!core.store.incomplete_media_writeback("one").unwrap());
        assert!(core
            .store
            .media_writeback_candidates("one", 10)
            .unwrap()
            .is_empty());
    }
}
