//! Sticker sends retain one client identity, every acknowledgement and owned media.
use super::*;
use crate::{StickerSendRequest, StickerSendSource};
use wechat_protocol::sticker_send as wire;
#[derive(Serialize, Deserialize)]
struct StickerSendPlan {
    request: StickerSendRequest,
    fence: MediaAuthorizationFence,
    client_id: String,
    created_at: u32,
    #[serde(default)]
    cache_month: String,
    content_id: String,
    source_id: Option<String>,
    original_url: Option<String>,
    xml: String,
    offset: u32,
    probe: bool,
    submitted: bool,
    #[serde(with = "super::plan_compaction::plan_bytes::list")]
    replies: Vec<Vec<u8>>,
    server_id: Option<String>,
}
impl Core {
    /// Send verified GIF, PNG, JPEG or WXGF sticker bytes in their original format.
    /// Acquire the canonical Saved original when no supported cached bytes exist.
    pub fn send_sticker(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: StickerSendRequest,
    ) -> Result<MediaJob> {
        ensure!(
            !key.is_empty() && key.len() <= 200 && !key.chars().any(char::is_control),
            "invalid_idempotency_key"
        );
        validate_destination(&request.thread_id)?;
        let hash = digest(&serde_json::to_vec(&request)?);
        ensure!(
            self.store.send_by_key(account, key).is_err(),
            "idempotency_conflict"
        );
        let key = format!("send:{key}");
        if let Some(row) = self.store.find_media_job(account, &key, &hash)? {
            return Ok(public_job(account, &row));
        }
        self.validate_sticker_send_membership(account, &request.source)?;
        let (source, original_url, product) = match &request.source {
            StickerSendSource::Saved { sticker_id } => {
                let record = self
                    .profile_reader_owned(account)?
                    .saved_sticker_record(sticker_id)?;
                let cached = self
                    .saved_cache_bytes(account, sticker_id)
                    .ok()
                    .and_then(|bytes| {
                        // The profile reader has matched the canonical MD5 or,
                        // for WXGF, the Saved record's separate external MD5.
                        let sticker = validate_send_bytes(&bytes, None).ok()?;
                        Some((bytes, sticker))
                    });
                if cached.is_none() {
                    wechat_protocol::media::validate_sticker_url(&record.cdn_url)?;
                }
                (cached, Some(record.cdn_url), None)
            }
            StickerSendSource::Pack {
                pack_id,
                sticker_id,
            } => {
                let asset = self
                    .indexed_pack_asset(account, pack_id, sticker_id, "original")
                    .context("sticker_source_unavailable")?;
                let bytes = self.media_content(account, &asset.id)?.bytes;
                let sticker = validate_send_bytes(&bytes, Some(sticker_id))?;
                (Some((bytes, sticker)), None, Some(pack_id.as_str()))
            }
            StickerSendSource::Prepared { preparation_id } => {
                let prepared: crate::PreparedSticker = serde_json::from_value(
                    self.sticker_preparation(account, preparation_id)?.result,
                )?;
                let bytes = self.media_content(account, &prepared.original.id)?.bytes;
                let sticker = validate_send_bytes(&bytes, None)?;
                (Some((bytes, sticker)), None, None)
            }
        };
        let (content_id, source_id, xml) = if let Some((bytes, sticker)) = source {
            let (source_id, xml) = self.stage_sticker_send(account, &bytes, &sticker, product)?;
            (sticker.id, Some(source_id), xml)
        } else {
            let StickerSendSource::Saved { sticker_id } = &request.source else {
                bail!("sticker_source_unavailable");
            };
            (sticker_id.clone(), None, String::new())
        };
        let id = format!("job_{}", uuid::Uuid::new_v4());
        let plan = StickerSendPlan {
            request,
            fence: self.media_authorization_fence(account)?,
            client_id: format!("aw_{}", uuid::Uuid::new_v4().simple()),
            created_at: wechat_protocol::wire::unix_time()?,
            cache_month: String::new(),
            content_id,
            source_id,
            original_url,
            xml,
            offset: 0,
            probe: true,
            submitted: false,
            replies: vec![],
            server_id: None,
        };
        let payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(&plan)?,
        )?;
        let (row,created)=self.store.create_media_job(account,&id,&key,&hash,"sticker_send",&json!({"threadId":plan.request.thread_id,"sourceId":plan.source_id,"serverAcceptance":"pending","profileWriteback":"pending","result":{"serverAcceptance":"pending","profileWriteback":"pending"}}),&payload)?;
        if created {
            self.spawn_media_worker(account, &id);
        }
        Ok(public_job(account, &row))
    }
    fn stage_sticker_send(
        &self,
        account: &str,
        bytes: &[u8],
        sticker: &VerifiedSticker,
        product: Option<&str>,
    ) -> Result<(String, String)> {
        let source = self.upload_source(
            account,
            &sticker.filename(),
            &sticker.image.content_type,
            bytes,
        )?;
        Ok((source.id, sticker_xml(sticker, bytes.len(), product)))
    }
    fn validate_sticker_send_membership(
        &self,
        account: &str,
        source: &StickerSendSource,
    ) -> Result<()> {
        match source {
            StickerSendSource::Saved { sticker_id } => ensure!(
                self.saved_stickers(account)?
                    .items
                    .iter()
                    .any(|item| &item.id == sticker_id),
                "custom_sticker_not_found"
            ),
            StickerSendSource::Pack { pack_id, .. } => ensure!(
                self.profile_reader_owned(account)?
                    .installed_sticker_packs()?
                    .iter()
                    .any(|pack| &pack.id == pack_id),
                "sticker_pack_not_added"
            ),
            StickerSendSource::Prepared { .. } => {}
        }
        Ok(())
    }
    fn sticker_send_plan(&self, account: &str, id: &str) -> Result<StickerSendPlan> {
        let row = self.store.media_job(account, id)?;
        Ok(serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("media-job:{id}"),
            &row.payload,
        )?)?)
    }
    fn save_sticker_send_plan(
        &self,
        account: &str,
        id: &str,
        plan: &StickerSendPlan,
    ) -> Result<()> {
        let mut row = self.store.media_job(account, id)?;
        row.payload = self.vault.seal(
            account,
            &format!("media-job:{id}"),
            &serde_json::to_vec(plan)?,
        )?;
        row.data["serverAcceptance"] = if plan.server_id.is_some() {
            "accepted"
        } else if plan.submitted {
            "uncertain"
        } else {
            "pending"
        }
        .into();
        row.data["result"]["serverAcceptance"] = row.data["serverAcceptance"].clone();
        row.data["completedBytes"] = plan.offset.into();
        row.data["sourceId"] = json!(plan.source_id);
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
    pub(super) fn perform_sticker_send(
        &self,
        account: &str,
        id: &str,
        permit: &mut MediaAccountPermit,
    ) -> Result<()> {
        let mut plan = self.sticker_send_plan(account, id)?;
        if plan.server_id.is_some() {
            return self.finish_sticker_send(account, id, &plan);
        }
        ensure!(!plan.submitted, "sticker_submission_needs_review");
        self.validate_sticker_send_membership(account, &plan.request.source)?;
        if plan.source_id.is_none() {
            self.phase_media(account, id, "downloading")?;
            let url = plan
                .original_url
                .as_deref()
                .context("sticker_source_unavailable")?;
            crate::upstream::require_native(self.upstream.kind())?;
            let http = crate::upstream::public_media_http(&*self.upstream)?;
            let (bytes, _) = permit.transfer(self, account, || {
                crate::async_bridge::block_on(wechat_protocol::media::fetch_sticker_original_async(
                    url,
                    &plan.content_id,
                    &*http,
                    |_, _| Ok(()),
                ))
            })?;
            self.resume_media_state(account, id, &plan.fence)?;
            self.validate_sticker_send_membership(account, &plan.request.source)?;
            let sticker = validate_send_bytes(&bytes, Some(&plan.content_id))?;
            let (source_id, xml) = self.stage_sticker_send(account, &bytes, &sticker, None)?;
            plan.source_id = Some(source_id);
            plan.xml = xml;
            self.save_sticker_send_plan(account, id, &plan)?;
        }
        let (bytes, _) = self.sticker_send_bytes(account, &plan)?;
        if plan.cache_month.is_empty() {
            plan.cache_month = chrono::Local::now().format("%Y-%m").to_string();
            self.save_sticker_send_plan(account, id, &plan)?;
        }
        self.write_sticker_message_cache(account, id, &plan, &bytes)?;
        let shared: Arc<[u8]> = Arc::from(bytes.as_slice());
        while plan.server_id.is_none() {
            self.phase_media(account, id, "submitting")?;
            plan.submitted = true;
            self.save_sticker_send_plan(account, id, &plan)?;
            let chunk = wire::StickerSendChunk {
                id: &plan.content_id,
                recipient: &plan.request.thread_id,
                client_id: &plan.client_id,
                source: &bytes,
                offset: plan.offset,
                probe: plan.probe,
            };
            let mut state = self.resume_media_state(account, id, &plan.fence)?;
            let raw = permit.transfer(self, account, || {
                self.submit_sticker_chunk(account, &mut state, &chunk, &shared)
            })?;
            ensure!(
                raw.len() <= 65536 && plan.replies.len() < 2050,
                "sticker_receipt_limit"
            );
            plan.replies.push(raw.clone());
            self.save_sticker_send_plan(account, id, &plan)?;
            let chunk = wire::StickerSendChunk {
                id: &plan.content_id,
                recipient: &plan.request.thread_id,
                client_id: &plan.client_id,
                source: &bytes,
                offset: plan.offset,
                probe: plan.probe,
            };
            let ack = wire::decode_sticker_send_acknowledgement(&raw, &chunk)?;
            self.resume_media_state(account, id, &plan.fence)?;
            plan.offset = ack.next_offset;
            plan.probe = false;
            if plan.offset as usize == bytes.len() {
                plan.server_id = ack.server_id;
            }
            plan.submitted = false;
            self.save_sticker_send_plan(account, id, &plan)?;
        }
        self.phase_media(account, id, "projecting")?;
        self.finish_sticker_send(account, id, &plan)
    }
    /// Submit one journaled piece: on the connected push session's long link,
    /// as the official client does, otherwise on the short link. The short link
    /// is used only when the session never started the piece; a started piece's
    /// failure stays uncertain and is never resubmitted on another transport.
    fn submit_sticker_chunk(
        &self,
        account: &str,
        state: &mut wechat_protocol::AccountState,
        chunk: &wire::StickerSendChunk<'_>,
        source: &Arc<[u8]>,
    ) -> Result<Vec<u8>> {
        if let Some(mailbox) = self.long_link(account) {
            let piece = crate::long_link::LongLinkStickerChunk {
                id: chunk.id.to_owned(),
                recipient: chunk.recipient.to_owned(),
                client_id: chunk.client_id.to_owned(),
                source: source.clone(),
                offset: chunk.offset,
                probe: chunk.probe,
            };
            if let crate::long_link::LongLinkOutcome::Sent(result) = mailbox.submit(piece) {
                // Mirror the owner's state, including any adopted cookie.
                if let Ok(client) = self.native_account(account, Default::default()) {
                    if let Ok(accepted) = client.export_account_state() {
                        *state = accepted;
                    }
                }
                return result;
            }
        }
        self.native_request(account, state, async |ctx| {
            ctx.send_sticker_chunk_raw(chunk).await
        })
    }
    fn finish_sticker_send(&self, account: &str, id: &str, plan: &StickerSendPlan) -> Result<()> {
        let (bytes, sticker) = self.sticker_send_bytes(account, plan)?;
        self.write_sticker_message_cache(account, id, plan, &bytes)?;
        let server = plan
            .server_id
            .as_deref()
            .context("sticker_submission_needs_review")?;
        let source = self.project_accepted_media(
            account,
            &plan.request.thread_id,
            47,
            &plan.xml,
            "",
            u64::from(plan.created_at),
            server,
            &format!("sticker-send:{id}"),
        )?;
        let message_id = crate::message_id(&source)?;
        let message = self
            .profile_reader_owned(account)?
            .message(&source, Some(&self.profile_identity(account)?.username))?;
        let asset_id = format!("asset_sticker_{}", &digest(message_id.as_bytes())[..40]);
        let wxgf = sticker.image.content_type == "image/x-wxgf";
        let asset = MediaAsset {
            id: asset_id.clone(),
            account_id: account.into(),
            message_id: Some(message_id.clone()),
            kind: MediaKind::Sticker,
            variant: MediaVariant::Original,
            actual_variant: Some(MediaVariant::Original),
            state: "available".into(),
            content_type: Some(sticker.image.content_type.clone()),
            byte_length: Some(bytes.len() as u64),
            advertised_byte_length: None,
            auto_download_allowed: Some(false),
            sha256: Some(digest(&bytes)),
            filename: Some(sticker.filename()),
            expires_at: None,
            reason: None,
            retryable: false,
            job_id: Some(id.into()),
            content_url: Some(format!("/v1/accounts/{account}/media/{asset_id}/content")),
            animation_frames: (!wxgf).then_some(sticker.image.frames),
            official_writeback: "complete".into(),
            preview: if wxgf {
                self.cache_wxgf_preview(account, &asset_id, &bytes).ok()
            } else {
                None
            },
        };
        let owned = self
            .vault
            .seal_media(account, &format!("asset:{asset_id}"), &bytes)?;
        let binding = self.vault.seal(
            account,
            &format!("plan:{asset_id}"),
            &serde_json::to_vec(&identity::AuthorizedPlan {
                identity: Some(identity::capture(&message)?),
                plan: DownloadPlan::CachedOnly,
            })?,
        )?;
        self.store.put_media_asset(
            account,
            &MediaAssetRecord {
                id: asset_id,
                message_id: Some(message_id.clone()),
                kind: "sticker".into(),
                variant: "original".into(),
                metadata: serde_json::to_value(&asset)?,
                plan: binding,
                payload: Some(owned),
            },
        )?;
        let month = self.sticker_send_month(plan)?;
        self.store.save_media_asset_in_profile(
            account,
            &asset.id,
            &serde_json::to_value(&asset)?,
            &format!("sticker-message:{month}:{}", plan.content_id),
        )?;
        let mut row = self.store.media_job(account, id)?;
        row.state = "available".into();
        row.phase = "completed".into();
        row.retryable = false;
        row.error_code = None;
        row.data["profileWriteback"] = "complete".into();
        row.data["result"] = json!({"serverAcceptance":"accepted","serverMessageId":server,"messageId":message_id,"profileWriteback":"complete","officialMediaWriteback":"complete","sticker":asset});
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
    pub(super) fn repair_sticker_send(&self, account: &str, id: &str) -> Result<bool> {
        let plan = self.sticker_send_plan(account, id)?;
        self.finish_sticker_send(account, id, &plan)?;
        Ok(true)
    }
    fn sticker_send_bytes(
        &self,
        account: &str,
        plan: &StickerSendPlan,
    ) -> Result<(Vec<u8>, VerifiedSticker)> {
        let (_, bytes) = self.source_bytes(
            account,
            plan.source_id
                .as_deref()
                .context("sticker_source_unavailable")?,
        )?;
        let sticker = validate_send_bytes(&bytes, Some(&plan.content_id))?;
        Ok((bytes, sticker))
    }
    fn sticker_send_month(&self, plan: &StickerSendPlan) -> Result<String> {
        if !plan.cache_month.is_empty() {
            return Ok(plan.cache_month.clone());
        }
        use chrono::TimeZone;
        Ok(chrono::Local
            .timestamp_opt(i64::from(plan.created_at), 0)
            .single()
            .context("invalid_sticker_cache_month")?
            .format("%Y-%m")
            .to_string())
    }
    fn write_sticker_message_cache(
        &self,
        account: &str,
        id: &str,
        plan: &StickerSendPlan,
        bytes: &[u8],
    ) -> Result<()> {
        let identity = self.profile_identity(account)?;
        let (location, _) = self.profile_location_keys(account)?;
        wechat_profile::apply_message_sticker_cache(
            &location,
            identity.uin,
            &identity.username,
            &self.sticker_send_month(plan)?,
            &plan.content_id,
            bytes,
            &self.write_options(account, id)?,
        )?;
        Ok(())
    }
}
fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

struct VerifiedSticker {
    id: String,
    image: wechat_media::ImageInspection,
    extension: &'static str,
}
impl VerifiedSticker {
    fn filename(&self) -> String {
        format!("{}.{}", self.id, self.extension)
    }
}

fn validate_send_bytes(bytes: &[u8], expected: Option<&str>) -> Result<VerifiedSticker> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= wechat_media::MAX_IMAGE_BYTES,
        "unsupported_sticker_send_format"
    );
    let image = wechat_media::inspect_image(bytes)?;
    let extension = super::sticker_media::sticker_extension(&image.content_type)
        .context("unsupported_sticker_send_format")?;
    use md5::Md5;
    let id = format!("{:x}", Md5::digest(bytes));
    ensure!(
        expected.is_none_or(|expected| expected.eq_ignore_ascii_case(&id)),
        "media_integrity_failed"
    );
    Ok(VerifiedSticker {
        id,
        image,
        extension,
    })
}
fn sticker_xml(sticker: &VerifiedSticker, length: usize, product: Option<&str>) -> String {
    let VerifiedSticker { id, image, .. } = sticker;
    let product = product
        .map(|id| format!(" productid=\"{}\"", escape(id)))
        .unwrap_or_default();
    format!("<?xml version=\"1.0\"?><msg><emoji md5=\"{id}\" type=\"2\" len=\"{length}\" width=\"{}\" height=\"{}\"{product}/><gameext type=\"0\" content=\"0\"/></msg>", image.width, image.height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use md5::Md5;

    const GIF: &[u8] = include_bytes!("../../wechat-simulator/fixtures/sticker.gif");
    const JPEG: &[u8] = include_bytes!("../../wechat-media/tests/fixtures/progressive.jpg");
    const WXGF: &[u8] = include_bytes!("../../wechat-media/tests/fixtures/static.wxgf");

    #[tokio::test]
    async fn saved_sticker_send_preserves_each_source_through_staging_and_profile_readback() {
        let (_dir, core) = crate::media::storage_tests::profile_core();
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let identity = core.profile_identity("one").unwrap();
        let options = core.write_options("one", "sticker-send-fixture").unwrap();
        let png = wechat_media::sticker_preview(GIF).unwrap().still.bytes;
        let cache_root = location.root().join("business/emoticon/Persist");

        for (index, (bytes, mime, extension)) in [
            (GIF, "image/gif", "gif"),
            (png.as_slice(), "image/png", "png"),
            (JPEG, "image/jpeg", "jpg"),
            (WXGF, "image/x-wxgf", "wxgf"),
        ]
        .into_iter()
        .enumerate()
        {
            let content_id = format!("{:x}", Md5::digest(bytes));
            let sticker_id = if mime == "image/x-wxgf" {
                "0123456789abcdef0123456789abcdef".to_owned()
            } else {
                content_id.clone()
            };
            wechat_profile::apply_saved_sticker_cache(
                &location,
                identity.uin,
                &identity.username,
                &content_id,
                bytes,
                &options,
            )
            .unwrap();
            if sticker_id != content_id {
                let dir = cache_root.join(&sticker_id[..2]);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::copy(
                    cache_root.join(&content_id[..2]).join(&content_id),
                    dir.join(&sticker_id),
                )
                .unwrap();
            }
            wechat_profile::apply_saved_stickers(
                &location,
                &keys,
                &wechat_profile::SavedStickerProjection {
                    order: vec![sticker_id.clone()],
                    removed_metadata: vec![],
                    records: vec![wechat_profile::SavedStickerRecord {
                        id: sticker_id.clone(),
                        extern_md5: if sticker_id != content_id {
                            content_id.clone()
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    }],
                },
                &options,
            )
            .unwrap();

            // This test does not yield to the spawned worker or use the network.
            let job = core
                .send_sticker(
                    "one",
                    &format!("sticker-{extension}"),
                    StickerSendRequest {
                        kind: crate::StickerSendKind::Sticker,
                        thread_id: "filehelper".into(),
                        source: StickerSendSource::Saved { sticker_id },
                    },
                )
                .unwrap();
            let mut plan = core.sticker_send_plan("one", &job.id).unwrap();
            assert_eq!(plan.content_id, content_id);
            assert!(plan.xml.contains(&format!("md5=\"{content_id}\"")));
            assert!(plan.xml.contains(&format!("len=\"{}\"", bytes.len())));
            let (source, owned) = core
                .source_bytes("one", plan.source_id.as_deref().unwrap())
                .unwrap();
            let filename = format!("{content_id}.{extension}");
            assert_eq!(source.name, filename);
            assert_eq!(source.media_type, mime);
            assert_eq!(source.sha256, digest(bytes));
            assert_eq!(owned, bytes);

            plan.server_id = Some((9_000_000_000_000_000_001_u64 + index as u64).to_string());
            core.finish_sticker_send("one", &job.id, &plan).unwrap();
            let job = core.media_job("one", &job.id).unwrap();
            let asset: MediaAsset = serde_json::from_value(job.result["sticker"].clone()).unwrap();
            assert_eq!(asset.content_type.as_deref(), Some(mime));
            assert_eq!(asset.filename.as_deref(), Some(filename.as_str()));
            assert_eq!(core.media_content("one", &asset.id).unwrap().bytes, bytes);
            if mime == "image/x-wxgf" {
                assert_eq!(asset.animation_frames, None);
                let preview = core.media_preview_content("one", &asset.id).unwrap();
                assert_eq!(preview.content_type, "image/jpeg");
                assert_eq!(
                    preview.source_sha256.as_deref(),
                    Some(source.sha256.as_str())
                );
            }
        }
    }

    #[test]
    fn sticker_send_rejects_unsupported_oversized_and_wrong_identity_bytes() {
        let webp = include_bytes!("../../wechat-media/tests/fixtures/two-frame.webp");
        let oversized = vec![0; wechat_media::MAX_IMAGE_BYTES + 1];
        for input in [webp.as_slice(), &oversized, b""] {
            let error = validate_send_bytes(input, None).err().unwrap();
            assert_eq!(error.to_string(), "unsupported_sticker_send_format");
        }
        let error = validate_send_bytes(JPEG, Some("00000000000000000000000000000000"))
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "media_integrity_failed");
    }
}
