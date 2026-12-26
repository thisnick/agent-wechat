//! Sticker sends retain one client identity, every acknowledgement and owned media.
use super::*;
use crate::{StickerSendRequest, StickerSendSource};
use wechat_error::codes;
use wechat_protocol::{media_send::MediaQuote, sticker_send as wire};
#[derive(Serialize, Deserialize)]
struct StickerSendPlan {
    request: StickerSendRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_quote: Option<MediaQuote>,
    fence: MediaAuthorizationFence,
    client_id: String,
    created_at: u32,
    #[serde(default)]
    cache_month: String,
    content_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_md5: Option<String>,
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
    pub(crate) fn send_sticker(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: StickerSendRequest,
    ) -> Result<MediaJob> {
        ensure!(
            !key.is_empty() && key.len() <= 200 && !key.chars().any(char::is_control),
            codes::INVALID_IDEMPOTENCY_KEY
        );
        validate_destination(&request.thread_id)?;
        crate::runtime::clawbot_send::ensure_supported(&request.thread_id, false)?;
        if let Some(quote) = &request.quote {
            quote.validate()?;
        }
        let hash = digest(&serde_json::to_vec(&request)?);
        ensure!(
            self.store.send_by_key(account, key).is_err(),
            codes::IDEMPOTENCY_CONFLICT
        );
        let key = format!("send:{key}");
        if let Some(row) = self.store.find_media_job(account, &key, &hash)? {
            return Ok(public_job(account, &row));
        }
        // The sign-in check other sends run, before any work and the fence.
        self.account_state(account)?;
        self.validate_sticker_send_membership(account, &request.source)?;
        let media_quote = request
            .quote
            .as_ref()
            .map(|reference| self.resolve_media_quote(account, &request.thread_id, reference, true))
            .transpose()?;
        let (source, original_url, product) = match &request.source {
            StickerSendSource::Saved { sticker_id } => {
                let record = self
                    .profile_reader_owned(account)?
                    .saved_sticker_record(sticker_id)?;
                let canonical_id = sticker_id.to_ascii_lowercase();
                let cached = self
                    .saved_cache_bytes(account, sticker_id)
                    .ok()
                    .and_then(|bytes| {
                        // Official Linux keeps the Saved sticker's canonical MD5
                        // as CGI 175 field 1, `<emoji md5>`, and monthly cache
                        // key even when sending a cached WXGF alternate.
                        let sticker = validate_send_bytes(&bytes, None).ok()?;
                        let source_md5 = if sticker.image.content_type == "image/x-wxgf" {
                            if sticker.id.eq_ignore_ascii_case(&canonical_id) {
                                None
                            } else if !record.extern_md5.is_empty()
                                && sticker.id.eq_ignore_ascii_case(&record.extern_md5)
                            {
                                Some(sticker.id.clone())
                            } else {
                                return None;
                            }
                        } else if sticker.id.eq_ignore_ascii_case(&canonical_id) {
                            None
                        } else {
                            return None;
                        };
                        Some((canonical_id.clone(), source_md5, bytes, sticker))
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
                    .context(codes::STICKER_SOURCE_UNAVAILABLE)?;
                let bytes = self.media_content(account, &asset.id)?.bytes;
                let sticker = validate_send_bytes(&bytes, Some(sticker_id))?;
                (
                    Some((sticker.id.clone(), None, bytes, sticker)),
                    None,
                    Some(pack_id.as_str()),
                )
            }
            StickerSendSource::Prepared { preparation_id } => {
                let prepared: crate::PreparedSticker = serde_json::from_value(
                    self.sticker_preparation(account, preparation_id)?.result,
                )?;
                let bytes = self.media_content(account, &prepared.original.id)?.bytes;
                let sticker = validate_send_bytes(&bytes, None)?;
                (Some((sticker.id.clone(), None, bytes, sticker)), None, None)
            }
        };
        let (content_id, source_md5, source_id, xml) =
            if let Some((content_id, source_md5, bytes, sticker)) = source {
                let (source_id, xml) = self.stage_sticker_send(
                    account,
                    &content_id,
                    &bytes,
                    &sticker,
                    product,
                    media_quote.clone(),
                )?;
                (content_id, source_md5, Some(source_id), xml)
            } else {
                let StickerSendSource::Saved { sticker_id } = &request.source else {
                    bail!(codes::STICKER_SOURCE_UNAVAILABLE);
                };
                (sticker_id.to_ascii_lowercase(), None, None, String::new())
            };
        let id = format!("job_{}", uuid::Uuid::new_v4());
        let plan = StickerSendPlan {
            request: request.sealed(),
            media_quote,
            fence: self.media_authorization_fence(account)?,
            client_id: format!("aw_{}", uuid::Uuid::new_v4().simple()),
            created_at: wechat_protocol::wire::unix_time()?,
            cache_month: String::new(),
            content_id,
            source_md5,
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
        content_id: &str,
        bytes: &[u8],
        sticker: &VerifiedSticker,
        product: Option<&str>,
        quote: Option<MediaQuote>,
    ) -> Result<(String, String)> {
        let source = self.upload_source(
            account,
            &format!("{content_id}.{}", sticker.extension),
            &sticker.image.content_type,
            bytes,
        )?;
        Ok((
            source.id,
            sticker_xml(content_id, bytes, &sticker.image, product, quote),
        ))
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
                codes::CUSTOM_STICKER_NOT_FOUND
            ),
            StickerSendSource::Pack { pack_id, .. } => ensure!(
                self.profile_reader_owned(account)?
                    .installed_sticker_packs()?
                    .iter()
                    .any(|pack| &pack.id == pack_id),
                codes::STICKER_PACK_NOT_ADDED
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
        if let Some(server) = &plan.server_id {
            row.data["serverMessageId"] = server.clone().into();
            crate::recall_window::note_accepted(&mut row.data, chrono::Utc::now().timestamp());
        }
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
        self.perform_sticker_send_with(account, id, permit, |state, chunk, quote| {
            self.native_request(account, state, async |ctx| {
                ctx.send_sticker_chunk_with_quote_raw(chunk, quote).await
            })
        })
    }

    fn perform_sticker_send_with(
        &self,
        account: &str,
        id: &str,
        permit: &mut MediaAccountPermit,
        mut short_link: impl FnMut(
            &mut wechat_protocol::AccountState,
            &wire::StickerSendChunk<'_>,
            Option<MediaQuote>,
        ) -> Result<Vec<u8>>,
    ) -> Result<()> {
        let mut plan = self.sticker_send_plan(account, id)?;
        if plan.server_id.is_some() {
            return self.finish_sticker_send(account, id, &plan);
        }
        ensure!(!plan.submitted, codes::STICKER_SUBMISSION_NEEDS_REVIEW);
        if plan.offset == 0 {
            // It may have waited in the queue; see `media_send_time.rs`.
            // The month of its cached file goes with the time.
            plan.created_at = wechat_protocol::wire::unix_time()?;
            plan.cache_month.clear();
        }
        self.validate_sticker_send_membership(account, &plan.request.source)?;
        if plan.source_id.is_none() {
            self.phase_media(account, id, "downloading")?;
            let url = plan
                .original_url
                .as_deref()
                .context(codes::STICKER_SOURCE_UNAVAILABLE)?;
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
            let (source_id, xml) = self.stage_sticker_send(
                account,
                &plan.content_id,
                &bytes,
                &sticker,
                None,
                plan.media_quote.clone(),
            )?;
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
            let (raw, size) = permit.transfer(self, account, || {
                self.submit_sticker_chunk(
                    account,
                    &mut state,
                    &chunk,
                    &shared,
                    plan.media_quote.clone(),
                    &mut short_link,
                )
            })?;
            ensure!(
                raw.len() <= 65536 && plan.replies.len() < 2050,
                codes::STICKER_RECEIPT_LIMIT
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
            let code =
                wechat_protocol::protobuf::base_code(&wechat_protocol::protobuf::decode(&raw)?)?;
            if code != 0 {
                return Err(anyhow::Error::new(StickerServiceRejected {
                    stage: "sticker_send",
                    code,
                })
                .context(codes::STICKER_SEND_REJECTED));
            }
            let ack = size.decode_acknowledgement(&raw, &chunk)?;
            plan.offset = ack.next_offset;
            plan.probe = false;
            if plan.offset as usize == bytes.len() {
                plan.server_id = ack.server_id;
            }
            plan.submitted = false;
            // Record what WeChat accepted before checking for a sign-out: the
            // local repair needs the server ID.
            self.save_sticker_send_plan(account, id, &plan)?;
            self.resume_media_state(account, id, &plan.fence)?;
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
        quote: Option<MediaQuote>,
        short_link: impl FnOnce(
            &mut wechat_protocol::AccountState,
            &wire::StickerSendChunk<'_>,
            Option<MediaQuote>,
        ) -> Result<Vec<u8>>,
    ) -> Result<(Vec<u8>, wire::StickerChunkSize)> {
        if let Some(mailbox) = self.long_link(account) {
            let piece = crate::long_link::LongLinkStickerChunk {
                id: chunk.id.to_owned(),
                recipient: chunk.recipient.to_owned(),
                client_id: chunk.client_id.to_owned(),
                source: source.clone(),
                offset: chunk.offset,
                probe: chunk.probe,
                quote: quote.clone(),
            };
            if let crate::long_link::LongLinkOutcome::Sent(result) = mailbox.submit(piece) {
                // Mirror the owner's state, including any adopted cookie.
                if let Ok(client) = self.native_account(account, Default::default()) {
                    if let Ok(accepted) = client.export_account_state() {
                        *state = accepted;
                    }
                }
                return result.map(|raw| (raw, mailbox.sticker_chunk_size));
            }
        }
        short_link(state, chunk, quote).map(|raw| (raw, wire::StickerChunkSize::Standard))
    }
    fn finish_sticker_send(&self, account: &str, id: &str, plan: &StickerSendPlan) -> Result<()> {
        let (bytes, sticker) = self.sticker_send_bytes(account, plan)?;
        let cached_exact = self.write_sticker_message_cache(account, id, plan, &bytes)?;
        let server = plan
            .server_id
            .as_deref()
            .context(codes::STICKER_SUBMISSION_NEEDS_REVIEW)?;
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
            favorite_id: None,
            item_id: None,
            kind: MediaKind::Sticker,
            variant: MediaVariant::Original,
            actual_variant: Some(MediaVariant::Original),
            state: "available".into(),
            content_type: Some(sticker.image.content_type.clone()),
            byte_length: Some(bytes.len() as u64),
            advertised_byte_length: None,
            auto_download_allowed: Some(false),
            sha256: Some(digest(&bytes)),
            filename: Some(format!("{}.{}", plan.content_id, sticker.extension)),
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
                favorite: None,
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
        if cached_exact {
            let month = self.sticker_send_month(plan)?;
            let profile_key = match plan.source_md5.as_deref() {
                Some(external) => {
                    format!("sticker-message:{month}:{}:{external}", plan.content_id)
                }
                None => format!("sticker-message:{month}:{}", plan.content_id),
            };
            self.store.save_media_asset_in_profile(
                account,
                &asset.id,
                &serde_json::to_value(&asset)?,
                &profile_key,
            )?;
        }
        let mut row = self.store.media_job(account, id)?;
        row.state = "available".into();
        row.phase = "completed".into();
        row.retryable = false;
        row.error_code = None;
        row.data["profileWriteback"] = "complete".into();
        row.data["serverMessageId"] = server.into();
        row.data["result"] = json!({"serverAcceptance":"accepted","serverMessageId":server,"messageId":message_id,"profileWriteback":"complete","officialMediaWriteback":"complete","sticker":asset});
        self.store.save_media_job(account, &row)?;
        Ok(())
    }
    /// Add the stickers WeChat accepted before an interruption to their chats,
    /// from the stored plans and images; nothing is sent. Each is tried once,
    /// and one that can't be saved doesn't hold back the others. With
    /// `expiring_at`, only those whose record cleanup would drop then.
    pub(crate) fn repair_sticker_sends(
        &self,
        account: &str,
        expiring_at: Option<i64>,
    ) -> Result<()> {
        for id in self.store.unsaved_sticker_sends(account, expiring_at)? {
            let _ = self.repair_sticker_send(account, &id);
        }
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
                .context(codes::STICKER_SOURCE_UNAVAILABLE)?,
        )?;
        let expected_md5 = plan.source_md5.as_deref().unwrap_or(&plan.content_id);
        let sticker = validate_send_bytes(&bytes, Some(expected_md5))?;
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
            .context(codes::INVALID_STICKER_CACHE_MONTH)?
            .format("%Y-%m")
            .to_string())
    }
    /// Publish `bytes` into the official local-month message cache.
    ///
    /// Returns `Ok(true)` when the profile cache holds these exact bytes.
    /// Returns `Ok(false)` when the same canonical sticker ID already has a
    /// verified alternate representation in this month's cache (for example,
    /// the canonical GIF and its Saved WXGF alternate were both sent in the
    /// same month): the existing profile file is preserved untouched and the
    /// caller keeps this send's bytes in its sidecar asset so `sha256` matches.
    fn write_sticker_message_cache(
        &self,
        account: &str,
        id: &str,
        plan: &StickerSendPlan,
        bytes: &[u8],
    ) -> Result<bool> {
        let identity = self.profile_identity(account)?;
        let (location, _) = self.profile_location_keys(account)?;
        let month = self.sticker_send_month(plan)?;
        match wechat_profile::apply_message_sticker_cache_with_external_md5(
            &location,
            identity.uin,
            &identity.username,
            &month,
            &plan.content_id,
            bytes,
            plan.source_md5.as_deref(),
            &self.write_options(account, id)?,
        ) {
            Ok(_) => Ok(true),
            Err(wechat_profile::ProfileError::SourceChanged) => {
                // Canonical GIF/PNG/JPEG already cached while sending a WXGF alternate.
                if plan.source_md5.is_some()
                    && wechat_profile::read_message_sticker_cache(
                        &location,
                        identity.uin,
                        &identity.username,
                        &month,
                        &plan.content_id,
                    )
                    .is_ok()
                {
                    return Ok(false);
                }
                // Saved WXGF alternate already cached while sending the canonical original.
                if plan.source_md5.is_none() {
                    if let StickerSendSource::Saved { sticker_id } = &plan.request.source {
                        if let Ok(record) = self
                            .profile_reader_owned(account)?
                            .saved_sticker_record(sticker_id)
                        {
                            if !record.extern_md5.is_empty()
                                && wechat_profile::read_message_sticker_cache_with_external_md5(
                                    &location,
                                    identity.uin,
                                    &identity.username,
                                    &month,
                                    &plan.content_id,
                                    Some(&record.extern_md5),
                                )
                                .is_ok()
                            {
                                return Ok(false);
                            }
                        }
                    }
                }
                Err(wechat_profile::ProfileError::SourceChanged.into())
            }
            Err(error) => Err(error.into()),
        }
    }
}
struct VerifiedSticker {
    id: String,
    image: wechat_media::ImageInspection,
    extension: &'static str,
}

fn validate_send_bytes(bytes: &[u8], expected: Option<&str>) -> Result<VerifiedSticker> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= wechat_media::MAX_IMAGE_BYTES,
        codes::UNSUPPORTED_STICKER_SEND_FORMAT
    );
    let image = wechat_media::inspect_image(bytes)?;
    let extension = super::sticker_media::sticker_extension(&image.content_type)
        .context(codes::UNSUPPORTED_STICKER_SEND_FORMAT)?;
    use md5::Md5;
    let id = format!("{:x}", Md5::digest(bytes));
    ensure!(
        expected.is_none_or(|expected| expected.eq_ignore_ascii_case(&id)),
        codes::MEDIA_INTEGRITY_FAILED
    );
    Ok(VerifiedSticker {
        id,
        image,
        extension,
    })
}
fn sticker_xml(
    id: &str,
    bytes: &[u8],
    image: &wechat_media::ImageInspection,
    product: Option<&str>,
    quote: Option<MediaQuote>,
) -> String {
    let wire_type = wire::sticker_wire_type(bytes).to_string();
    let len = bytes.len().to_string();
    let width = image.width.to_string();
    let height = image.height.to_string();
    let mut emoji_attrs = vec![
        ("md5", id),
        ("type", wire_type.as_str()),
        ("len", len.as_str()),
        ("width", width.as_str()),
        ("height", height.as_str()),
    ];
    if let Some(product_id) = product {
        emoji_attrs.push(("productid", product_id));
    }
    let mut w = crate::xml_writer::XmlWriter::new();
    w.decl_1_0();
    w.element("msg", &[], |w| {
        w.empty_element("emoji", &emoji_attrs);
        w.empty_element("gameext", &[("type", "0"), ("content", "0")]);
        if let Some(quote) = quote {
            w.raw(&quote.to_string());
        }
    });
    w.into_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use md5::Md5;

    const GIF: &[u8] = include_bytes!("../../wechat-simulator/fixtures/sticker.gif");
    const JPEG: &[u8] = include_bytes!("../../wechat-media/tests/fixtures/progressive.jpg");
    const WXGF: &[u8] = include_bytes!("../../wechat-media/tests/fixtures/static.wxgf");

    fn cache_saved(core: &Core, sticker_id: &str, bytes: &[u8]) {
        let content_id = format!("{:x}", Md5::digest(bytes));
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let identity = core.profile_identity("one").unwrap();
        let options = core.write_options("one", "sticker-send-fixture").unwrap();
        let cache_root = location.root().join("business/emoticon/Persist");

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
                dir.join(sticker_id),
            )
            .unwrap();
        }
        wechat_profile::apply_saved_stickers(
            &location,
            &keys,
            &wechat_profile::SavedStickerProjection {
                order: vec![sticker_id.to_owned()],
                removed_metadata: vec![],
                records: vec![wechat_profile::SavedStickerRecord {
                    id: sticker_id.to_owned(),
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
    }

    mod route {
        use super::*;
        use crate::upstream::PushConnection;
        use wechat_protocol::{
            protobuf as pb,
            wire::{Heartbeat, SyncBatch},
            AccountState,
        };

        struct LargePush;
        impl PushConnection for LargePush {
            fn heartbeat(&mut self, _: &mut AccountState, _: &[u8]) -> Result<Heartbeat> {
                unreachable!()
            }
            fn sync(&mut self, _: &mut AccountState, _: &[u8], _: u32) -> Result<SyncBatch> {
                unreachable!()
            }
            fn poll(
                &mut self,
                _: std::time::Duration,
            ) -> Result<Option<wechat_protocol::push::Notification>> {
                unreachable!()
            }
            fn sends_sticker_chunks(&self) -> bool {
                true
            }
            fn sticker_chunk_size(&self) -> wire::StickerChunkSize {
                wire::StickerChunkSize::LongLink
            }
            fn send_sticker_chunk(
                &mut self,
                chunk: &wire::StickerSendChunk<'_>,
                size: wire::StickerChunkSize,
                _quote: Option<MediaQuote>,
            ) -> Result<Vec<u8>> {
                assert_eq!(size, wire::StickerChunkSize::LongLink);
                assert_eq!(chunk.offset, 0);
                sticker_reply(chunk, if chunk.probe { 0 } else { 128 * 1024 })
            }
        }

        fn sticker_reply(chunk: &wire::StickerSendChunk<'_>, next: usize) -> Result<Vec<u8>> {
            let total = chunk.source.len();
            let item = pb::message(&[
                pb::int32(1, 0),
                pb::uint(2, next as u64),
                pb::uint(3, total as u64),
                pb::bytes(4, chunk.id.as_bytes()),
                pb::uint(5, 1),
                pb::uint(
                    6,
                    if next == total {
                        9000000000000000001
                    } else {
                        0
                    },
                ),
            ])?;
            pb::message(&[
                pb::bytes(1, &pb::int32(1, 0)),
                pb::int32(2, 1),
                pb::bytes(3, &item),
            ])
        }

        fn queue_sticker(core: &Arc<Core>, key: &str) -> MediaJob {
            let sticker_id = format!("{:x}", Md5::digest(GIF));
            let request = StickerSendRequest {
                kind: crate::StickerSendKind::Sticker,
                thread_id: "filehelper".into(),
                source: StickerSendSource::Saved { sticker_id },
                quote: None,
            };
            core.send_sticker("one", key, request).unwrap()
        }

        /// Send a sticker that WeChat accepts while the account is being signed
        /// out, then sign it in again.
        async fn accepted_during_a_sign_out(core: &Arc<Core>) -> String {
            let _worker = core.lock_media_job("one").await.unwrap();
            let guard = core.lock_account("one").await.unwrap();
            let job = queue_sticker(core, "accepted-during-sign-out");
            let core = core.clone();
            tokio::task::spawn_blocking(move || {
                let mut permit = MediaAccountPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                assert!(core.store.claim_media_job("one", &job.id).unwrap());
                let error = core
                    .perform_sticker_send_with("one", &job.id, &mut permit, |_, chunk, _| {
                        if chunk.probe {
                            return sticker_reply(chunk, 0);
                        }
                        core.logout_local("one")?;
                        sticker_reply(chunk, chunk.source.len())
                    })
                    .unwrap_err();
                core.fail_media_job("one", &job.id, &super::super::super::classify_error(&error))
                    .unwrap();
                core.store.clear_runtime("one", "logged-out").unwrap();
                job.id
            })
            .await
            .unwrap()
        }

        fn saved_messages(core: &Core) -> usize {
            let page = core.messages("one", "filehelper", None, None).unwrap();
            page["items"].as_array().unwrap().len()
        }

        fn replies(core: &Core, id: &str) -> usize {
            core.sticker_send_plan("one", id).unwrap().replies.len()
        }

        #[tokio::test]
        async fn a_sticker_accepted_during_a_sign_out_keeps_its_receipt() {
            let (_dir, core) = crate::media::storage_tests::profile_core();
            cache_saved(&core, &format!("{:x}", Md5::digest(GIF)), GIF);
            let id = accepted_during_a_sign_out(&core).await;
            let stopped = core.media_job("one", &id).unwrap();
            assert_eq!(stopped.state, "needs_review");
            assert_eq!(stopped.result["serverAcceptance"], "accepted");
            assert_eq!(stopped.result["profileWriteback"], "blocked");
            assert_eq!(
                stopped.server_message_id.as_deref(),
                Some("9000000000000000001")
            );

            core.repair_media_writeback("one", 10).unwrap();
            let repaired = core.media_job("one", &id).unwrap();
            assert_eq!(repaired.state, "available");
            assert_eq!(repaired.result["profileWriteback"], "complete");
            assert!(repaired.result["messageId"].is_string());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_sign_in_adds_an_accepted_sticker_once_without_sending() {
            let (_dir, core) = crate::media::storage_tests::profile_core();
            cache_saved(&core, &format!("{:x}", Md5::digest(GIF)), GIF);
            let id = accepted_during_a_sign_out(&core).await;
            let sent = replies(&core, &id);
            assert_eq!(saved_messages(&core), 0);

            // The sign-in doesn't wait for the save: it completes while the
            // lock the save needs is taken.
            let busy = core.lock_sync_replay("one").await.unwrap();
            let state = core.account_state("one").unwrap();
            core.profile_after_sign_in("one", &state).await.unwrap();
            assert_eq!(core.media_job("one", &id).unwrap().state, "needs_review");
            drop(busy);
            for _ in 0..500 {
                if core.media_job("one", &id).unwrap().state == "available" {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            let saved = core.media_job("one", &id).unwrap();
            assert_eq!(saved.state, "available");
            assert_eq!(saved.result["profileWriteback"], "complete");
            assert_eq!(saved_messages(&core), 1);
            // The plan holds every reply, so a new request would add one.
            assert_eq!(replies(&core, &id), sent);

            // Interrupted after the message was written, before the job was.
            let mut row = core.store.media_job("one", &id).unwrap();
            row.state = "needs_review".into();
            row.data["profileWriteback"] = "pending".into();
            core.store.save_media_job("one", &row).unwrap();
            core.finish_refused_saves("one").await.unwrap();
            assert_eq!(core.media_job("one", &id).unwrap().state, "available");
            assert_eq!(saved_messages(&core), 1);
            assert_eq!(replies(&core, &id), sent);
        }

        #[tokio::test]
        async fn cleanup_adds_an_accepted_sticker_before_it_drops_the_record() {
            let (_dir, core) = crate::media::storage_tests::profile_core();
            cache_saved(&core, &format!("{:x}", Md5::digest(GIF)), GIF);
            let id = accepted_during_a_sign_out(&core).await;
            let now = chrono::Utc::now().timestamp();
            let days = wechat_store::REVIEW_DAYS * 86_400;

            // Not due yet: cleanup leaves the job alone.
            core.guarded_retention("one", now + days - 600).await;
            assert_eq!(core.media_job("one", &id).unwrap().state, "needs_review");

            core.guarded_retention("one", now + days + 600).await;
            assert_eq!(core.media_job("one", &id).unwrap().state, "available");
            assert_eq!(saved_messages(&core), 1);
        }

        #[tokio::test]
        async fn a_sticker_that_cannot_be_saved_is_tried_once_and_holds_nothing_back() {
            let (_dir, core) = crate::media::storage_tests::profile_core();
            cache_saved(&core, &format!("{:x}", Md5::digest(GIF)), GIF);
            // The broken one is older, so it is tried first.
            let ids = {
                let _worker = core.lock_media_job("one").await.unwrap();
                [
                    ("broken", "9000000000000000002", "needs_review"),
                    ("failed-write", "9000000000000000003", "failed"),
                ]
                .map(|(key, server_id, state)| {
                    let id = queue_sticker(&core, key).id;
                    let mut plan = core.sticker_send_plan("one", &id).unwrap();
                    plan.server_id = Some(server_id.into());
                    core.save_sticker_send_plan("one", &id, &plan).unwrap();
                    let mut row = core.store.media_job("one", &id).unwrap();
                    row.state = state.into();
                    core.store.save_media_job("one", &row).unwrap();
                    id
                })
            };
            assert_eq!(core.store.unsaved_sticker_sends("one", None).unwrap(), ids);
            let [broken, failed] = ids;
            let plan = core.sticker_send_plan("one", &broken).unwrap();
            let source = plan.source_id.unwrap();
            assert!(core.store.delete_media_source("one", &source).unwrap());
            let before = core.store.media_job("one", &broken).unwrap();
            core.finish_refused_saves("one").await.unwrap();

            assert_eq!(core.media_job("one", &failed).unwrap().state, "available");
            assert_eq!(saved_messages(&core), 1);
            // Unchanged, so its 7 days keep running.
            let after = core.store.media_job("one", &broken).unwrap();
            assert_eq!(after.state, "needs_review");
            assert_eq!(after.updated_at, before.updated_at);
        }

        #[tokio::test]
        async fn long_link_ack_then_short_link_continues_at_confirmed_offset() {
            let (_dir, core) = crate::media::storage_tests::profile_core();
            // A valid GIF comment makes the fixture just over 128 KiB.
            let mut bytes = GIF[..GIF.len() - 1].to_vec();
            bytes.extend([0x21, 0xfe]);
            for _ in 0..500 {
                bytes.push(255);
                bytes.extend([b'a'; 255]);
            }
            bytes.extend([0, 0x3b]);
            let sticker_id = format!("{:x}", Md5::digest(&bytes));
            cache_saved(&core, &sticker_id, &bytes);
            let _worker = core.lock_media_job("one").await.unwrap();
            let guard = core.lock_account("one").await.unwrap();
            let job = core
                .send_sticker(
                    "one",
                    "route-switch",
                    StickerSendRequest {
                        kind: crate::StickerSendKind::Sticker,
                        thread_id: "filehelper".into(),
                        source: StickerSendSource::Saved { sticker_id },
                        quote: None,
                    },
                )
                .unwrap();
            let mut push = LargePush;
            let registration = core.open_long_link("one", &push).unwrap();
            tokio::task::spawn_blocking(move || {
                let mut permit = MediaAccountPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                assert!(core.store.claim_media_job("one", &job.id).unwrap());
                let owner = std::thread::spawn(move || {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    let mut done = false;
                    while !done {
                        assert!(std::time::Instant::now() < deadline);
                        registration
                            .mailbox
                            .run(|piece| {
                                if !piece.probe {
                                    registration.mailbox.close();
                                    done = true;
                                }
                                push.send_sticker_chunk(
                                    &piece.borrowed(),
                                    registration.mailbox.sticker_chunk_size,
                                    piece.quote.clone(),
                                )
                            })
                            .unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                });
                let mut offsets = vec![];
                core.perform_sticker_send_with("one", &job.id, &mut permit, |_, chunk, _| {
                    offsets.push(chunk.offset);
                    assert!(!chunk.probe);
                    assert!(chunk.source.len() - chunk.offset as usize <= 8192);
                    sticker_reply(chunk, chunk.source.len())
                })
                .unwrap();
                owner.join().unwrap();
                assert_eq!(offsets, [131072]);
                let done = core.media_job("one", &job.id).unwrap();
                assert_eq!(done.state, "available");
                assert_eq!(
                    done.server_message_id.as_deref(),
                    Some("9000000000000000001")
                );
                assert_eq!(done.result["serverMessageId"], "9000000000000000001");
                let job_events: Vec<wechat_store::JobUpdatedEvent> = core
                    .store
                    .events("one", 0, 100)
                    .unwrap()
                    .into_iter()
                    .filter(|event| event.kind == wechat_store::EventKind::JobUpdated.as_str())
                    .map(|event| serde_json::from_value(event.data).unwrap())
                    .filter(|event: &wechat_store::JobUpdatedEvent| event.id == job.id)
                    .collect();
                assert!(
                    job_events.iter().any(|event| {
                        event.phase == "submitting" && event.server_message_id.is_none()
                    }),
                    "expected pre-acceptance job.updated event with serverMessageId = None: {job_events:?}"
                );
                assert!(
                    job_events.iter().any(|event| {
                        event.phase == "submitting"
                            && event.server_message_id.as_deref() == Some("9000000000000000001")
                    }),
                    "expected post-acceptance job.updated event with serverMessageId set: {job_events:?}"
                );
                let final_event = job_events.last().unwrap();
                assert_eq!(final_event.state, "available");
                assert_eq!(
                    final_event.server_message_id.as_deref(),
                    Some("9000000000000000001")
                );
            })
            .await
            .unwrap();
        }
    }

    fn has_ffmpeg() -> bool {
        std::process::Command::new("ffmpeg")
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok()
    }

    #[tokio::test]
    async fn saved_sticker_send_preserves_each_source_through_staging_and_profile_readback() {
        let (_dir, core) = crate::media::storage_tests::profile_core();
        let png = wechat_media::sticker_preview(GIF).unwrap().still.bytes;
        for (index, (bytes, mime, extension, expected_wire_type)) in [
            (GIF, "image/gif", "gif", 2),
            (png.as_slice(), "image/png", "png", 1),
            (JPEG, "image/jpeg", "jpg", 5),
            (WXGF, "image/x-wxgf", "wxgf", 2),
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
            cache_saved(&core, &sticker_id, bytes);
            // This test does not yield to the spawned worker or use the network.
            let job = core
                .send_sticker(
                    "one",
                    &format!("sticker-{extension}"),
                    StickerSendRequest {
                        kind: crate::StickerSendKind::Sticker,
                        thread_id: "filehelper".into(),
                        source: StickerSendSource::Saved {
                            sticker_id: sticker_id.clone(),
                        },
                        quote: None,
                    },
                )
                .unwrap();
            let mut plan = core.sticker_send_plan("one", &job.id).unwrap();
            assert_eq!(plan.content_id, sticker_id);
            assert_eq!(
                plan.source_md5.as_deref(),
                (sticker_id != content_id).then_some(content_id.as_str())
            );
            assert!(plan.xml.contains(&format!("md5=\"{sticker_id}\"")));
            assert!(plan.xml.contains(&format!("type=\"{expected_wire_type}\"")));
            assert!(plan.xml.contains(&format!("len=\"{}\"", bytes.len())));
            let (source, owned) = core
                .source_bytes("one", plan.source_id.as_deref().unwrap())
                .unwrap();
            let filename = format!("{sticker_id}.{extension}");
            assert_eq!(source.name, filename);
            assert_eq!(source.media_type, mime);
            assert_eq!(source.sha256, digest(bytes));
            assert_eq!(owned, bytes);

            let expected_server = (9_000_000_000_000_000_001_u64 + index as u64).to_string();
            assert_eq!(
                core.media_job("one", &job.id).unwrap().server_message_id,
                None
            );
            plan.server_id = Some(expected_server.clone());
            core.save_sticker_send_plan("one", &job.id, &plan).unwrap();
            assert_eq!(
                core.media_job("one", &job.id)
                    .unwrap()
                    .server_message_id
                    .as_deref(),
                Some(expected_server.as_str())
            );
            core.finish_sticker_send("one", &job.id, &plan).unwrap();
            let job = core.media_job("one", &job.id).unwrap();
            assert_eq!(
                job.server_message_id.as_deref(),
                Some(expected_server.as_str())
            );
            assert_eq!(job.result["serverMessageId"], expected_server);
            let stored = core.store.media_job("one", &job.id).unwrap();
            assert!(stored.data["acceptedTimes"][&expected_server].is_i64());
            let asset: MediaAsset = serde_json::from_value(job.result["sticker"].clone()).unwrap();
            assert_eq!(asset.content_type.as_deref(), Some(mime));
            assert_eq!(asset.filename.as_deref(), Some(filename.as_str()));
            assert_eq!(core.media_content("one", &asset.id).unwrap().bytes, bytes);
            if mime == "image/x-wxgf" {
                assert_eq!(asset.animation_frames, None);
                if has_ffmpeg() {
                    let preview = core.media_preview_content("one", &asset.id).unwrap();
                    assert_eq!(preview.content_type, "image/jpeg");
                    assert_eq!(
                        preview.source_sha256.as_deref(),
                        Some(source.sha256.as_str())
                    );
                } else {
                    assert!(asset.preview.is_none());
                }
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

    #[tokio::test]
    async fn saved_canonical_wxgf_and_same_month_alternate_coexist_without_clobbering() {
        let (_dir, core) = crate::media::storage_tests::profile_core();
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let identity = core.profile_identity("one").unwrap();
        let options = core.write_options("one", "sticker-wxgf-coexist").unwrap();

        // 1. Canonical-ID WXGF Saved sticker with empty extern_md5 stays readable and sendable.
        let wxgf_id = format!("{:x}", Md5::digest(WXGF));
        wechat_profile::apply_saved_sticker_cache(
            &location,
            identity.uin,
            &identity.username,
            &wxgf_id,
            WXGF,
            &options,
        )
        .unwrap();
        wechat_profile::apply_saved_stickers(
            &location,
            &keys,
            &wechat_profile::SavedStickerProjection {
                order: vec![wxgf_id.clone()],
                removed_metadata: vec![],
                records: vec![wechat_profile::SavedStickerRecord {
                    id: wxgf_id.clone(),
                    extern_md5: String::new(),
                    ..Default::default()
                }],
            },
            &options,
        )
        .unwrap();
        let item = core.custom_sticker("one", &wxgf_id).unwrap();
        let orig = item.original.unwrap();
        assert_eq!(orig.state, "available");
        assert_eq!(orig.content_type.as_deref(), Some("image/x-wxgf"));
        assert_eq!(orig.animation_frames, None);
        let canonical_job = core
            .send_sticker(
                "one",
                "canonical-wxgf",
                StickerSendRequest {
                    kind: crate::StickerSendKind::Sticker,
                    thread_id: "filehelper".into(),
                    source: StickerSendSource::Saved {
                        sticker_id: wxgf_id.clone(),
                    },
                    quote: None,
                },
            )
            .unwrap();
        let plan = core.sticker_send_plan("one", &canonical_job.id).unwrap();
        assert_eq!(plan.content_id, wxgf_id);
        assert_eq!(plan.source_md5, None);

        // 2. When the canonical GIF is already in this month's message cache,
        // sending a Saved WXGF alternate for the same canonical ID preserves the
        // canonical cache file and still completes readback.
        let gif_id = format!("{:x}", Md5::digest(GIF));
        let month = chrono::Local::now().format("%Y-%m").to_string();
        wechat_profile::apply_message_sticker_cache(
            &location,
            identity.uin,
            &identity.username,
            &month,
            &gif_id,
            GIF,
            &options,
        )
        .unwrap();
        let cache_root = location.root().join("business/emoticon/Persist");
        let dir = cache_root.join(&gif_id[..2]);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(
            cache_root.join(&wxgf_id[..2]).join(&wxgf_id),
            dir.join(&gif_id),
        )
        .unwrap();
        wechat_profile::apply_saved_stickers(
            &location,
            &keys,
            &wechat_profile::SavedStickerProjection {
                order: vec![wxgf_id.clone(), gif_id.clone()],
                removed_metadata: vec![],
                records: vec![
                    wechat_profile::SavedStickerRecord {
                        id: wxgf_id.clone(),
                        ..Default::default()
                    },
                    wechat_profile::SavedStickerRecord {
                        id: gif_id.clone(),
                        extern_md5: wxgf_id.clone(),
                        ..Default::default()
                    },
                ],
            },
            &options,
        )
        .unwrap();
        let alt_job = core
            .send_sticker(
                "one",
                "alt-wxgf-same-month",
                StickerSendRequest {
                    kind: crate::StickerSendKind::Sticker,
                    thread_id: "filehelper".into(),
                    source: StickerSendSource::Saved {
                        sticker_id: gif_id.clone(),
                    },
                    quote: None,
                },
            )
            .unwrap();
        let mut alt_plan = core.sticker_send_plan("one", &alt_job.id).unwrap();
        alt_plan.cache_month = month.clone();
        alt_plan.server_id = Some("9000000000000000099".into());
        core.finish_sticker_send("one", &alt_job.id, &alt_plan)
            .unwrap();
        // Existing canonical GIF in the monthly profile cache stays untouched.
        assert_eq!(
            wechat_profile::read_message_sticker_cache(
                &location,
                identity.uin,
                &identity.username,
                &month,
                &gif_id,
            )
            .unwrap(),
            GIF
        );
        // Sent job's asset still serves the submitted WXGF bytes cleanly.
        let finished = core.media_job("one", &alt_job.id).unwrap();
        assert_eq!(
            finished.server_message_id.as_deref(),
            Some("9000000000000000099")
        );
        let asset: MediaAsset = serde_json::from_value(finished.result["sticker"].clone()).unwrap();
        assert_eq!(core.media_content("one", &asset.id).unwrap().bytes, WXGF);
    }
}
