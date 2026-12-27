//! The steps of one outgoing image, file, video or voice send job.
//!
//! `perform_media_send_guarded` in `media.rs` runs them in order: check the
//! sources, prepare a video or send voice notes, upload, read the upload back,
//! and submit the message. The plan is saved after each accepted upload, and
//! a voice note is marked `submitting` before it is sent.
use super::*;
use wechat_error::codes;

/// Status of a voice note that is encoded but not submitted yet.
pub(super) const VOICE_NOTE_PREPARED: &str = "prepared";

/// One send job and its decrypted upload, shared by the steps of the send.
#[derive(Clone, Copy)]
pub(super) struct SendUpload<'a> {
    pub(super) account: &'a str,
    /// The media job's ID.
    pub(super) id: &'a str,
    pub(super) source: &'a OwnedMediaSource,
    /// The upload decrypted into a private file.
    pub(super) source_file: &'a PlainFile,
    pub(super) source_len: usize,
}

/// Record each voice note's outcome in the job's data.
pub(super) fn record_voice_notes(data: &mut serde_json::Value, notes: &[VoicePart]) {
    let notes = notes.iter().enumerate().map(|(index, note)| {
        json!({
            "index": index,
            "state": note.status,
            "durationMs": note.duration_ms,
            "serverMessageId": note.server_id,
        })
    });
    data["result"]["chunks"] = notes.collect();
    crate::recall_window::note_accepted(data, chrono::Utc::now().timestamp());
}

impl Core {
    /// Check the sizes of the upload and the other sources the plan names.
    pub(super) fn check_send_sources(
        &self,
        job: SendUpload<'_>,
        row: &MediaJobRecord,
        plan: &SendPlan,
    ) -> Result<()> {
        let SendUpload {
            account,
            source,
            source_len,
            ..
        } = job;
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
                codes::SOURCE_SIZE_LIMIT
            );
        }
        let phase = wechat_store::JobPhase::of(&row.phase);
        if matches!(
            phase,
            Some(wechat_store::JobPhase::Uploading | wechat_store::JobPhase::Readback)
        ) && plan.request.kind == MediaKind::File
            && source_len > MAX_ORDINARY_SOURCE_BYTES
        {
            ensure!(
                plan.reservation.is_some(),
                codes::FILE_RESERVATION_NEEDS_REVIEW
            );
            if phase == Some(wechat_store::JobPhase::Readback) {
                ensure!(
                    plan.uploaded_file.is_some(),
                    codes::FILE_RESERVATION_NEEDS_REVIEW
                );
            }
        }
        Ok(())
    }

    /// Read back and submit a completed upload again, without uploading it.
    pub(super) fn send_reused_upload(
        &self,
        job: SendUpload<'_>,
        permit: Option<&mut MediaAccountPermit>,
        plan: &SendPlan,
    ) -> Result<()> {
        let SendUpload {
            account,
            id,
            source,
            source_file,
            ..
        } = job;
        let source_md5 = source_file.md5.clone();
        self.perform_reused_file_send(
            account,
            id,
            plan,
            (source, &source_md5),
            |uploaded, state| {
                let conf = if uploaded.descriptor.quality == MediaQuality::LargeFile {
                    self.native_request(account, state, async |request| {
                        request.large_cdn_config(LargeCdnRoute::Download).await
                    })?
                } else {
                    self.native_request(account, state, async |request| request.cdn_config().await)?
                };
                self.save_state(account, state)?;
                let cdn = self.native_media_transport(conf)?;
                let fence = self.media_authorization_fence(account)?;
                let readback = cdn_transfer(permit, self, account, || {
                    read_back_uploaded_file(&cdn, uploaded, source_file, &|n, t| {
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
        )
    }

    /// Prepare a video's normal encoding, or measure its duration.
    pub(super) fn prepare_send_video(
        &self,
        job: SendUpload<'_>,
        permit: Option<&mut MediaAccountPermit>,
        plan: &mut SendPlan,
        state: &mut wechat_protocol::AccountState,
    ) -> Result<()> {
        let SendUpload {
            account,
            id,
            source,
            source_file,
            ..
        } = job;
        if plan.request.video_quality.is_some() && plan.prepared_video_source_id.is_none() {
            ensure!(
                plan.uploaded_video.is_none(),
                codes::VIDEO_PREPARATION_MISSING
            );
            let fence = self.media_authorization_fence(account)?;
            let (seconds, normal) = cdn_transfer(permit, self, account, || {
                let seconds =
                    video_duration_file(source_file, || self.progress_media(account, id, 0, None))?;
                let normal = video::prepare_normal_file(&source_file.path, seconds, || {
                    self.progress_media(account, id, 0, None)
                })?;
                Ok((seconds, normal))
            })?;
            *state = self.resume_media_state(account, id, &fence)?;
            let prepared = self.upload_source(account, "video-normal.mp4", "video/mp4", &normal)?;
            plan.request.play_seconds = Some(seconds);
            plan.prepared_video_source_id = Some(prepared.id);
            self.save_send_plan(account, id, plan)?;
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
            plan.request.play_seconds = Some(video_duration_file(source_file, || {
                self.progress_media(account, id, 0, None)
            })?);
            self.save_send_plan(account, id, plan)?;
        }
        Ok(())
    }

    /// Encode and submit voice notes one at a time, then finish the job.
    pub(super) fn send_voice_notes(
        &self,
        job: SendUpload<'_>,
        mut permit: Option<&mut MediaAccountPermit>,
        plan: &mut SendPlan,
        state: &mut wechat_protocol::AccountState,
    ) -> Result<()> {
        let SendUpload {
            account,
            id,
            source_file,
            ..
        } = job;
        if plan.voice.is_empty() {
            let bytes = source_file.read_bounded(MediaKind::Voice.max_source_bytes())?;
            let pcm = audio_pcm(&bytes, || self.progress_media(account, id, 0, None))?;
            ensure!(
                !pcm.is_empty() && pcm.len() <= 300 * 16000,
                codes::VOICE_DURATION_LIMIT
            );
            for (index, chunk) in pcm.chunks(voice_note_samples(pcm.len())).enumerate() {
                let encoded = wechat_protocol::silk::encode(chunk)?;
                ensure!(
                    encoded.len() <= wechat_protocol::silk::MAX_NOTE_BYTES,
                    codes::UNSUPPORTED_VOICE_CHUNK
                );
                plan.voice.push(VoicePart {
                    client_id: format!("{}_{}", plan.client_id, index),
                    encoded,
                    duration_ms: ((chunk.len() as u64 * 1000) / 16000) as u32,
                    status: VOICE_NOTE_PREPARED.into(),
                    server_id: None,
                });
            }
            self.save_send_plan(account, id, plan)?;
        }
        let mut clawbot_cdn: Option<Box<dyn crate::upstream::media::MediaTransport>> = None;
        for index in 0..plan.voice.len() {
            if plan.voice[index].status == "accepted" {
                continue;
            }
            self.progress_media(account, id, index as u64, Some(plan.voice.len() as u64))?;
            let uploaded = self.upload_clawbot_voice(
                job,
                permit.as_deref_mut(),
                plan,
                index,
                &mut clawbot_cdn,
                state,
            )?;
            self.phase_media(account, id, "submitting")?;
            plan.voice[index].status = "submitting".into();
            self.save_send_plan(account, id, plan)?;
            let part = &plan.voice[index];
            let result = self.account_upstream(account)?.submit_media(
                state,
                MediaSubmission {
                    destination: &plan.request.thread_id,
                    client_id: &part.client_id,
                    created_at: plan.created_at,
                    body: match &uploaded {
                        Some(upload) => MediaBody::UploadedVoice {
                            upload,
                            duration_ms: part.duration_ms,
                        },
                        None => MediaBody::Voice {
                            encoded: &part.encoded,
                            duration_ms: part.duration_ms,
                        },
                    },
                    group: None,
                    // If audio longer than 60 seconds is split into several voice notes,
                    // only the first note carries the reply reference.
                    quote: (index == 0).then(|| plan.media_quote.clone()).flatten(),
                },
            );
            let receipt = match result {
                Ok(receipt) => receipt,
                Err(error) => {
                    plan.voice[index].status = "needs_review".into();
                    self.save_send_plan(account, id, plan)?;
                    let _ = self.save_state(account, state);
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
            self.save_send_plan(account, id, plan)?;
            self.save_state(account, state)?;
            if receipt.status == wechat_protocol::media_send::SendStatus::ServerAccepted {
                let _ = self.project_media_send_receipts(account, id);
            }
            if receipt.status != wechat_protocol::media_send::SendStatus::ServerAccepted {
                return self.finish_media_send(account, id, receipt);
            }
            self.phase_media(account, id, "preparing")?;
        }
        let last = plan.voice.last().and_then(|p| p.server_id.clone());
        self.finish_media_send(
            account,
            id,
            wechat_protocol::media_send::MediaSendResult {
                status: wechat_protocol::media_send::SendStatus::ServerAccepted,
                service_code: 0,
                server_message_id: last,
                client_id_matches: Some(true),
            },
        )
    }

    /// Upload one voice note to the CDN for a ClawBot chat, whose send service
    /// takes a file ID. Other chats take the voice in the send itself.
    fn upload_clawbot_voice(
        &self,
        job: SendUpload<'_>,
        permit: Option<&mut MediaAccountPermit>,
        plan: &SendPlan,
        index: usize,
        clawbot_cdn: &mut Option<Box<dyn crate::upstream::media::MediaTransport>>,
        state: &mut wechat_protocol::AccountState,
    ) -> Result<Option<UploadedMedia>> {
        if !wechat_protocol::clawbot::is_clawbot_chat(&plan.request.thread_id) {
            return Ok(None);
        }
        let SendUpload { account, id, .. } = job;
        self.phase_media(account, id, "uploading")?;
        if clawbot_cdn.is_none() {
            let route = self
                .account_upstream(account)?
                .media_transport_route(state, None)?;
            self.save_state(account, state)?;
            *clawbot_cdn = Some(route);
        }
        let cdn = clawbot_cdn.as_deref().unwrap();
        let prepared = wechat_protocol::media::PreparedUpload::prepare(
            &plan.voice[index].encoded,
            MediaQuality::Voice,
            "voice.silk",
            &plan.request.thread_id,
        )?;
        let fence = self.media_authorization_fence(account)?;
        let total = Some(plan.voice.len() as u64);
        // One small request; the job's own progress counts voice notes, while
        // the callback still checks cancellation and pause during the upload.
        let uploaded = cdn_transfer(permit, self, account, || {
            cdn.upload(&prepared, &|_, _| {
                self.progress_media(account, id, index as u64, total)
            })
        })?;
        *state = self.resume_media_state(account, id, &fence)?;
        Ok(Some(uploaded))
    }

    /// Upload a file to the CDN, unless an earlier run completed the upload.
    pub(super) fn upload_send_file(
        &self,
        job: SendUpload<'_>,
        permit: Option<&mut MediaAccountPermit>,
        plan: &mut SendPlan,
        cdn: &dyn crate::upstream::media::MediaTransport,
        modern_file: bool,
        state: &mut wechat_protocol::AccountState,
    ) -> Result<()> {
        let SendUpload {
            account,
            id,
            source,
            source_file,
            source_len,
        } = job;
        let material = plan.material.as_ref().unwrap();
        let callback = |n, t| self.progress_media(account, id, n, t);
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
            let uploaded = cdn_transfer(permit, self, account, || {
                if modern_file {
                    cdn.upload_large_file(&prepared, material.task_id, &callback)
                } else {
                    cdn.upload_file(&prepared, &callback)
                }
            })?;
            if let Some(current) =
                self.complete_file_cdn_upload(account, id, plan, uploaded, fence.as_ref())?
            {
                *state = current;
            }
        }
        Ok(())
    }

    /// Save a completed file upload's receipt, then recheck authorization if
    /// the upload took a fence, returning the current account state.
    pub(super) fn complete_file_cdn_upload(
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

    /// Prepare and upload an image's variants, unless an earlier run uploaded them.
    pub(super) fn upload_send_image(
        &self,
        job: SendUpload<'_>,
        permit: Option<&mut MediaAccountPermit>,
        plan: &mut SendPlan,
        cdn: &dyn crate::upstream::media::MediaTransport,
        state: &mut wechat_protocol::AccountState,
    ) -> Result<()> {
        let SendUpload {
            account,
            id,
            source,
            source_file,
            ..
        } = job;
        let material = plan.material.as_ref().unwrap();
        let callback = |n, t| self.progress_media(account, id, n, t);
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
            let sizing = ImageVariantSizing::OfficialStripPng;
            let quality = plan.request.image_quality.unwrap_or_default();
            let bytes = source_file.read_bounded(MediaKind::Image.max_source_bytes())?;
            let copies = image_variants(&bytes, standard, thumb, sizing, quality)?;
            let prepared =
                ImageUploadCopies::new(&copies, &source.name, &plan.request.thread_id, material)?;
            let mut row = self.store.media_job(account, id)?;
            let (main, (width, height), hash_field) = match &copies.original {
                Some(original) => (
                    original,
                    prepared.original_dimensions(),
                    "sentOriginalSha256",
                ),
                None => (
                    &copies.standard,
                    prepared.standard_dimensions(),
                    "sentStandardSha256",
                ),
            };
            let mut preparation = json!({"sourceSha256":source.sha256,"sourcePreserved":*main==bytes,"width":width,"height":height,"originalAdvertised":copies.original.is_some()});
            preparation[hash_field] = digest(main).into();
            row.data["result"]["imagePreparation"] = preparation;
            self.store.save_media_job(account, &row)?;
            self.phase_media(account, id, "uploading")?;
            let fence = self.media_authorization_fence(account)?;
            let uploaded = cdn_transfer(permit, self, account, || prepared.upload(cdn, &callback))?;
            plan.uploaded_image = Some(ImageUploadReceipt::new(uploaded, quality)?);
            plan.image_variant_sizing = sizing;
            // Retain accepted CDN objects before a late cancellation or logout check.
            self.save_send_plan(account, id, plan)?;
            *state = self.resume_media_state(account, id, &fence)?;
        }
        Ok(())
    }

    /// Upload a video with its thumbnail, and its original when that was requested.
    pub(super) fn upload_send_video(
        &self,
        job: SendUpload<'_>,
        mut permit: Option<&mut MediaAccountPermit>,
        plan: &mut SendPlan,
        cdn: &dyn crate::upstream::media::MediaTransport,
        state: &mut wechat_protocol::AccountState,
    ) -> Result<()> {
        let SendUpload {
            account,
            id,
            source,
            source_file,
            source_len,
        } = job;
        let material = plan.material.as_ref().unwrap();
        let callback = |n, t| self.progress_media(account, id, n, t);
        let normal = if let Some(source_id) = &plan.prepared_video_source_id {
            self.source_bytes(account, source_id)?.1
        } else {
            ensure!(
                plan.request.video_quality.is_none(),
                codes::VIDEO_PREPARATION_MISSING
            );
            // Sent as-is: the source is the normal video and keeps its
            // ordinary size limit, checked before it is read.
            source_file.read_bounded(MAX_ORDINARY_SOURCE_BYTES)?
        };
        ensure!(
            normal.len() <= MAX_ORDINARY_SOURCE_BYTES,
            codes::SOURCE_SIZE_LIMIT
        );
        if plan.uploaded_video.is_none() {
            ensure!(
                normal.len() >= 12 && normal[4..8] == *b"ftyp",
                codes::UNSUPPORTED_VIDEO_CONTAINER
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
                let source =
                    self.upload_source(account, "video-thumbnail.jpg", "image/jpeg", &thumbnail)?;
                plan.prepared_video_thumbnail_source_id = Some(source.id);
                self.save_send_plan(account, id, plan)?;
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
            self.save_send_plan(account, id, plan)?;
            *state = self.resume_media_state(account, id, &fence)?;
        }
        if plan.request.video_quality == Some(VideoSendQuality::Original)
            && plan.uploaded_video.as_ref().unwrap().original.is_none()
        {
            let raw_material = plan
                .original_video_material
                .as_ref()
                .context(codes::VIDEO_PREPARATION_MISSING)?;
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
                .media_transport_route(state, route)?;
            self.save_state(account, state)?;
            self.phase_media(account, id, "uploading")?;
            let fence = self.media_authorization_fence(account)?;
            let uploaded = cdn_transfer(permit, self, account, || {
                raw_cdn.upload_video_original_file(&prepared, raw_material.task_id, &callback)
            })?;
            plan.uploaded_video.as_mut().unwrap().original = Some(uploaded);
            self.save_send_plan(account, id, plan)?;
            *state = self.resume_media_state(account, id, &fence)?;
            ensure!(
                plan.uploaded_video
                    .as_ref()
                    .unwrap()
                    .original
                    .as_ref()
                    .unwrap()
                    .sha256
                    == source.sha256,
                codes::MEDIA_INTEGRITY_FAILED
            );
        }
        Ok(())
    }

    /// Read an uploaded file back. Returns the SHA-256 of a whole readback, and
    /// whether only the first range was checked.
    pub(super) fn read_back_send_file(
        &self,
        job: SendUpload<'_>,
        permit: Option<&mut MediaAccountPermit>,
        plan: &SendPlan,
        cdn: &dyn crate::upstream::media::MediaTransport,
        state: &mut wechat_protocol::AccountState,
    ) -> Result<(Vec<String>, bool)> {
        let SendUpload {
            account,
            id,
            source_file,
            ..
        } = job;
        let callback = |n, t| self.progress_media(account, id, n, t);
        let mut verified = vec![];
        let mut first_range_only = false;
        if let Some(u) = &plan.uploaded_file {
            let fence = permit
                .is_some()
                .then(|| self.media_authorization_fence(account))
                .transpose()?;
            let readback = cdn_transfer(permit, self, account, || {
                read_back_uploaded_file(cdn, u, source_file, &callback)
            })?;
            if let Some(fence) = fence {
                *state = self.resume_media_state(account, id, &fence)?;
            }
            match readback {
                Readback::Whole(sha256) => verified.push(sha256),
                Readback::FirstRange => first_range_only = true,
            }
        }
        Ok((verified, first_range_only))
    }

    /// Download every uploaded image and video variant and check its SHA-256.
    pub(super) fn verify_uploaded_variants(
        &self,
        account: &str,
        id: &str,
        mut permit: Option<&mut MediaAccountPermit>,
        plan: &SendPlan,
        cdn: &dyn crate::upstream::media::MediaTransport,
        state: &mut wechat_protocol::AccountState,
    ) -> Result<Vec<String>> {
        let callback = |n, t| self.progress_media(account, id, n, t);
        let mut verified = vec![];
        if let Some(receipt) = &plan.uploaded_image {
            for variant in receipt.variants_for_verification() {
                let fence = self.media_authorization_fence(account)?;
                let downloaded = cdn_transfer(permit.as_deref_mut(), self, account, || {
                    cdn.download(&variant.descriptor, &callback)
                })?;
                *state = self.resume_media_state(account, id, &fence)?;
                ensure!(
                    downloaded.sha256 == variant.sha256,
                    codes::MEDIA_INTEGRITY_FAILED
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
                    .media_transport_route(state, route)?;
                self.save_state(account, state)?;
                let fence = self.media_authorization_fence(account)?;
                let downloaded = cdn_transfer(permit.as_deref_mut(), self, account, || {
                    download_cdn.download_to(&variant.descriptor, &callback, &mut std::io::sink())
                })?;
                *state = self.resume_media_state(account, id, &fence)?;
                ensure!(
                    downloaded.sha256 == variant.sha256,
                    codes::MEDIA_INTEGRITY_FAILED
                );
                verified.push(downloaded.sha256);
            }
        }
        Ok(verified)
    }

    /// Record the readback on the job and submit the message.
    pub(super) fn submit_verified_upload(
        &self,
        account: &str,
        id: &str,
        plan: &SendPlan,
        mut state: wechat_protocol::AccountState,
        verified: Vec<String>,
        first_range_only: bool,
    ) -> Result<()> {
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
                    .context(codes::VIDEO_DURATION_REQUIRED)?,
            },
            _ => bail!(codes::UNSUPPORTED_MEDIA_SEND),
        };
        let result = self.account_upstream(account)?.submit_media(
            &mut state,
            MediaSubmission {
                destination: &plan.request.thread_id,
                client_id: &plan.client_id,
                created_at: plan.created_at,
                body,
                group: plan.media_group,
                quote: plan.media_quote.clone(),
            },
        );
        match result {
            Ok(receipt) => {
                self.finish_media_send(account, id, receipt)?;
                let _ = self.save_state(account, &state);
                Ok(())
            }
            Err(error) => {
                let _ = self.save_state(account, &state);
                Err(error)
            }
        }
    }
}

#[cfg(test)]
#[path = "media_send_tests.rs"]
pub(super) mod tests;

/// An image's copies ready to upload: with an original, or, as the official clients send a
/// photo without "Full Image", only its standard copy and thumbnail.
enum ImageUploadCopies {
    WithOriginal(PreparedImageUpload),
    Standard(wechat_protocol::media::PreparedStandardImageUpload),
}
impl ImageUploadCopies {
    fn new(
        copies: &images::ImageCopies,
        name: &str,
        thread_id: &str,
        material: &UploadMaterial,
    ) -> Result<Self> {
        let (key, file_key) = (&material.key, &material.file_key);
        Ok(match &copies.original {
            Some(original) => Self::WithOriginal(PreparedImageUpload::with_material(
                original,
                &copies.standard,
                &copies.thumbnail,
                name,
                thread_id,
                key,
                file_key,
            )?),
            None => Self::Standard(
                wechat_protocol::media::PreparedStandardImageUpload::with_material(
                    &copies.standard,
                    &copies.thumbnail,
                    name,
                    thread_id,
                    key,
                    file_key,
                )?,
            ),
        })
    }
    fn original_dimensions(&self) -> (u32, u32) {
        match self {
            Self::WithOriginal(p) => (p.width, p.height),
            Self::Standard(p) => (p.width, p.height),
        }
    }
    fn standard_dimensions(&self) -> (u32, u32) {
        match self {
            Self::WithOriginal(p) => (p.standard.width, p.standard.height),
            Self::Standard(p) => (p.width, p.height),
        }
    }
    fn upload(
        &self,
        cdn: &dyn crate::upstream::media::MediaTransport,
        progress: crate::upstream::media::Progress<'_>,
    ) -> Result<wechat_protocol::media::UploadedImage> {
        match self {
            Self::WithOriginal(p) => cdn.upload_image(p, progress),
            Self::Standard(p) => cdn.upload_standard_image(p, progress),
        }
    }
}
