//! One download job's transfer, with one step per kind of download plan.
//!
//! `perform_download_guarded` in `media.rs` loads the job and its plan, runs
//! the step for the plan, and then stores and writes back the verified bytes.
use super::*;
use wechat_error::codes;

/// What the transfer steps of one download job share.
#[derive(Clone, Copy)]
pub(super) struct DownloadJob<'a> {
    pub(super) account: &'a str,
    /// The download job's ID.
    pub(super) id: &'a str,
    pub(super) asset_id: &'a str,
    pub(super) asset: &'a MediaAsset,
    /// Records progress on the job, and bounds a link thumbnail's size.
    pub(super) progress: crate::upstream::media::Progress<'a>,
}

/// The payload a step downloaded, its content type, the variant it turned out
/// to be, its animation frame count, and the official profile writeback result.
type Downloaded = (
    OwnedPayload,
    String,
    Option<MediaVariant>,
    Option<u32>,
    Option<&'static str>,
);

/// The voice note a voice plan downloads.
#[derive(Clone, Copy)]
pub(super) struct VoiceNote {
    pub(super) server_id: u64,
    /// The length the message XML advertises.
    pub(super) length: u32,
    pub(super) voice_format: Option<u32>,
}

/// How a voice note's bytes were fetched, which its failures report.
struct VoiceFetch {
    transport: &'static str,
    cdn_fallback: bool,
    chunk_count: usize,
    offset_mismatch: bool,
    early_eof: bool,
}

impl Core {
    /// A chat-history item's copy: the planned CDN file type first and, only when the CDN
    /// refuses it with -5103017, the item's `retry` file type once, as the official client does.
    pub(super) fn download_chat_history_item(
        &self,
        job: DownloadJob<'_>,
        mut permit: Option<&mut MediaAccountPermit>,
        descriptor: MediaDescriptor,
        retry: Option<MediaQuality>,
    ) -> Result<Downloaded> {
        let mut fallback = retry.map(|quality| {
            let mut next = descriptor.clone();
            next.quality = quality;
            next
        });
        // The retry is a second CDN request for the same job: it starts only while the job is
        // still active and, when the transfer runs unlocked, the account's authorization and
        // logout epoch are the ones the first request started with.
        let fence = (permit.is_some() && fallback.is_some())
            .then(|| self.media_authorization_fence(job.account))
            .transpose()?;
        match self.download_cdn_media(job, permit.as_deref_mut(), descriptor, false) {
            Err(error)
                if fallback.is_some()
                    && wechat_protocol::ServiceRejected::find(&error).is_some_and(|rejected| {
                        rejected.code == discovery::CHAT_HISTORY_RETRY_CODE
                    }) =>
            {
                match &fence {
                    Some(fence) => {
                        self.resume_media_state(job.account, job.id, fence)?;
                    }
                    None => {
                        self.active_media_job(job.account, job.id)?;
                    }
                }
                let mut next = fallback.take().context(codes::MEDIA_METADATA_INVALID)?;
                // An image's fallback is its standard copy, not the original: it is checked and
                // reported as `standard`, and the original's advertised size does not apply.
                let mut asset = job.asset.clone();
                if asset.variant == MediaVariant::Original && next.quality == MediaQuality::Standard
                {
                    asset.variant = MediaVariant::Standard;
                    next.expected_bytes = None;
                }
                let job = DownloadJob {
                    asset: &asset,
                    ..job
                };
                self.download_cdn_media(job, permit, next, false)
            }
            result => result,
        }
    }

    /// A CDN download: an image, file or video, or a link thumbnail kept on the CDN.
    pub(super) fn download_cdn_media(
        &self,
        job: DownloadJob<'_>,
        permit: Option<&mut MediaAccountPermit>,
        mut descriptor: MediaDescriptor,
        link_thumbnail: bool,
    ) -> Result<Downloaded> {
        let DownloadJob {
            account,
            id,
            asset,
            progress,
            ..
        } = job;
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
        let (payload, media, mime, frames) =
            cdn_transfer(if unlocked { permit } else { None }, self, account, || {
                if streamed {
                    let mut receipt = None;
                    let file = PlainFile::write_with("wechat-media-download-", |output| {
                        receipt = Some(cdn.download_to(&descriptor, progress, output)?);
                        Ok(())
                    })?;
                    let receipt = receipt.context(codes::MEDIA_INTEGRITY_FAILED)?;
                    ensure!(
                        file.byte_length == receipt.byte_length && file.sha256 == receipt.sha256,
                        codes::MEDIA_INTEGRITY_FAILED
                    );
                    let (mime, frames) = validate_asset_file(asset.kind, &file)?;
                    return Ok((OwnedPayload::File(file), receipt, mime, frames));
                }
                let (bytes, receipt) = cdn.download(&descriptor, progress)?.into_parts();
                let (mime, frames) = validate_asset_bytes(asset.kind, asset.variant, &bytes)?;
                Ok((OwnedPayload::Bytes(bytes), receipt, mime, frames))
            })?;
        if let Some(fence) = fence {
            self.resume_media_state(account, id, &fence)?;
        }
        if link_thumbnail {
            ensure!(
                media.byte_length <= wechat_protocol::media::MAX_LINK_THUMBNAIL_BYTES as u64,
                codes::LINK_THUMBNAIL_SIZE_LIMIT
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
            codes::UNSUPPORTED_MEDIA_VARIANT
        );
        let actual = received_video_variant(asset.kind, asset.variant, descriptor.quality, &media);
        ensure!(
            actual == Some(asset.variant),
            codes::UNSUPPORTED_MEDIA_VARIANT
        );
        let official_writeback = if asset.official_writeback == "unsupported" {
            None
        } else {
            match (asset.kind, payload.as_payload()) {
                (MediaKind::Image, Payload::Bytes(bytes)) => {
                    Some(self.project_received_image(account, id, asset, bytes))
                }
                (MediaKind::File | MediaKind::Video, payload) => {
                    Some(self.project_received_hardlink_payload(account, id, asset, payload))
                }
                _ => None,
            }
        };
        Ok((payload, mime, actual, frames, official_writeback))
    }

    /// An Enterprise WeChat (WeCom) encrypted HTTP download.
    pub(super) fn download_tp_http_media(
        &self,
        job: DownloadJob<'_>,
        permit: Option<&mut MediaAccountPermit>,
        descriptor: TpMediaDescriptor,
    ) -> Result<Downloaded> {
        let DownloadJob {
            account,
            id,
            asset,
            progress,
            ..
        } = job;
        let unlocked = permit.is_some();
        let fence = unlocked
            .then(|| self.media_authorization_fence(account))
            .transpose()?;
        let streamed = matches!(asset.kind, MediaKind::File | MediaKind::Video)
            && asset.variant != MediaVariant::Thumbnail;
        let (payload, media, mime, frames) =
            cdn_transfer(if unlocked { permit } else { None }, self, account, || {
                if streamed {
                    let mut receipt = None;
                    let file = PlainFile::write_with("wechat-media-download-", |output| {
                        receipt = Some(self.upstream.download_tp_media_to(
                            &descriptor,
                            progress,
                            output,
                        )?);
                        Ok(())
                    })?;
                    let receipt = receipt.context(codes::MEDIA_INTEGRITY_FAILED)?;
                    ensure!(
                        file.byte_length == receipt.byte_length && file.sha256 == receipt.sha256,
                        codes::MEDIA_INTEGRITY_FAILED
                    );
                    let (mime, frames) = validate_asset_file(asset.kind, &file)?;
                    return Ok((OwnedPayload::File(file), receipt, mime, frames));
                }
                let (bytes, receipt) = self
                    .upstream
                    .download_tp_media(&descriptor, progress)?
                    .into_parts();
                let (mime, frames) = validate_asset_bytes(asset.kind, asset.variant, &bytes)?;
                Ok((OwnedPayload::Bytes(bytes), receipt, mime, frames))
            })?;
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
            codes::UNSUPPORTED_MEDIA_VARIANT
        );
        let official_writeback = if asset.official_writeback == "unsupported" {
            None
        } else {
            match (asset.kind, payload.as_payload()) {
                (MediaKind::Image, Payload::Bytes(bytes)) => {
                    Some(self.project_received_image(account, id, asset, bytes))
                }
                (MediaKind::File | MediaKind::Video, payload) => {
                    Some(self.project_received_hardlink_payload(account, id, asset, payload))
                }
                _ => None,
            }
        };
        Ok((
            payload,
            mime,
            Some(asset.variant),
            frames,
            official_writeback,
        ))
    }

    /// A link thumbnail served over public HTTP.
    pub(super) fn download_http_link_thumbnail(
        &self,
        job: DownloadJob<'_>,
        permit: Option<&mut MediaAccountPermit>,
        url: String,
    ) -> Result<Downloaded> {
        let DownloadJob {
            account,
            id,
            progress,
            ..
        } = job;
        crate::upstream::require_native(self.upstream.kind())?;
        let fence = permit
            .as_ref()
            .map(|_| self.media_authorization_fence(account))
            .transpose()?;
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        let bytes = cdn_transfer(permit, self, account, || {
            crate::async_bridge::block_on(wechat_protocol::media::fetch_link_thumbnail_async(
                &url, &*http, progress,
            ))
        })?;
        if let Some(fence) = fence {
            self.resume_media_state(account, id, &fence)?;
        }
        let (mime, frames) =
            validate_asset_bytes(MediaKind::Image, MediaVariant::Thumbnail, &bytes)?;
        Ok((
            OwnedPayload::Bytes(bytes),
            mime,
            Some(MediaVariant::Thumbnail),
            frames,
            None,
        ))
    }

    /// A Channels post's video, resolved fresh and streamed directly to a private
    /// file in O(1) RAM through the shared Channels streamer.
    pub(super) fn download_channels_video(
        &self,
        job: DownloadJob<'_>,
        permit: Option<&mut MediaAccountPermit>,
        object_id: u64,
        nonce: String,
    ) -> Result<Downloaded> {
        let DownloadJob {
            account,
            id,
            asset_id,
            ..
        } = job;
        let post = wechat_protocol::ChannelsPost { object_id, nonce };
        let mut state = self.account_state(account)?;
        let upstream = self.account_upstream(account)?;
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        let fence = permit
            .as_ref()
            .map(|_| self.media_authorization_fence(account))
            .transpose()?;
        let before = serde_json::to_vec(&state)?;
        let fetched = cdn_transfer(permit, self, account, || {
            let mut checkpoint = || match &fence {
                Some(fence) => self.resume_media_state(account, id, fence).map(|_| ()),
                None => self
                    .authorize_media_record(account, &self.store.media_asset(account, asset_id)?),
            };
            let media = upstream.resolve_channels_media(&mut state, &post, &mut checkpoint)?;
            let mut facts = None;
            let file = PlainFile::write_with("wechat-channels-download-", |output| {
                facts = Some(crate::async_bridge::block_on(
                    crate::channels_stream::download_channels_media_to_writer(
                        &media,
                        wechat_protocol::media::MAX_CHANNELS_VIDEO_BYTES as u64,
                        &*http,
                        &|done, total| self.progress_media(account, id, done, total),
                        output,
                    ),
                )?);
                Ok(())
            })?;
            Ok((
                file,
                facts.context(wechat_error::codes::CHANNELS_DOWNLOAD_FAILED)?,
            ))
        });
        if let Some(fence) = &fence {
            let current = self.resume_media_state(account, id, fence)?;
            // A push may refresh cookies while the transfer is in flight.
            if serde_json::to_vec(&current)? != before {
                state = current;
            }
        }
        self.save_state(account, &state)?;
        let (file, facts) = fetched?;
        let (mime, frames) = validate_asset_file(MediaKind::Video, &file).map_err(|_| {
            anyhow::Error::new(wechat_protocol::media::ChannelsDownloadFailure {
                check: "container",
                facts: facts.clone(),
            })
        })?;
        Ok((
            OwnedPayload::File(file),
            mime,
            Some(MediaVariant::Normal),
            frames,
            None,
        ))
    }

    /// A received sticker's original.
    pub(super) fn download_sticker_media(
        &self,
        job: DownloadJob<'_>,
        permit: Option<&mut MediaAccountPermit>,
        descriptor: StickerDescriptor,
    ) -> Result<Downloaded> {
        let DownloadJob {
            account,
            id,
            progress,
            ..
        } = job;
        let mut state = self.account_state(account)?;
        let fence = permit
            .as_ref()
            .map(|_| self.media_authorization_fence(account))
            .transpose()?;
        let (bytes, inspection) = cdn_transfer(permit, self, account, || {
            self.upstream
                .download_sticker(&mut state, &descriptor, progress)
        })?;
        if let Some(fence) = fence {
            self.resume_media_state(account, id, &fence)?;
        }
        Ok((
            OwnedPayload::Bytes(bytes),
            inspection.content_type,
            Some(MediaVariant::Original),
            Some(inspection.frames),
            None,
        ))
    }

    /// A saved sticker, written to the official cache and completed from there.
    pub(super) fn download_saved_sticker(
        &self,
        job: DownloadJob<'_>,
        permit: Option<&mut MediaAccountPermit>,
        sticker: String,
        url: String,
    ) -> Result<()> {
        let DownloadJob {
            account,
            id,
            progress,
            ..
        } = job;
        let fence = self.media_authorization_fence(account)?;
        let http = crate::upstream::public_media_http(&*self.upstream)?;
        let (bytes, inspection) = cdn_transfer(permit, self, account, || {
            crate::async_bridge::block_on(wechat_protocol::media::fetch_sticker_original_async(
                &url, &sticker, &*http, progress,
            ))
        })?;
        self.resume_media_state(account, id, &fence)?;
        self.write_saved_cache(account, id, &sticker, &bytes)?;
        let refreshed = self
            .custom_sticker(account, &sticker)?
            .original
            .context(codes::STICKER_SOURCE_UNAVAILABLE)?;
        ensure!(
            refreshed.state == "available",
            codes::STICKER_CACHE_UNREADABLE
        );
        // The official cache is canonical. No second payload is installed.
        let _ = inspection;
        self.complete_download(account, id, &refreshed)
    }

    /// A voice note, from its inline or profile copy, the CDN, or CGI chunks.
    pub(super) fn download_voice_note(
        &self,
        job: DownloadJob<'_>,
        mut permit: Option<&mut MediaAccountPermit>,
        note: VoiceNote,
        inline: Option<Vec<u8>>,
        as_wav: bool,
        cdn: Option<wechat_protocol::media::VoiceCdnDescriptor>,
    ) -> Result<Downloaded> {
        let DownloadJob { account, asset, .. } = job;
        let VoiceNote {
            length,
            voice_format,
            ..
        } = note;
        // The profile's copy first: plans no longer keep audio the
        // profile holds. Both official clients accept inline/profile
        // voice bytes even when their byte length differs from XML.
        let mut from_profile = false;
        let mut bytes = inline
            .filter(|v| voice::is_usable_inline_voice(v, length, voice_format))
            .or_else(|| {
                self.profile_voice_for(account, asset)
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
                let cdn_attempt =
                    self.download_voice_over_cdn(job, permit.as_deref_mut(), &descriptor);
                match cdn_attempt {
                    Ok(downloaded) => {
                        bytes = downloaded;
                        transport = "cdn";
                    }
                    Err(error) => {
                        let fatal = is_media_auth_rejected(&error)
                            || (self.stopping.load(Ordering::Acquire)
                                && is_stop_interruption(&error))
                            || [
                                codes::MEDIA_CANCELLED,
                                codes::MEDIA_WORKER_STOPPING,
                                codes::MEDIA_DISCONNECTED,
                                codes::AUTH_REQUIRED,
                                codes::MEDIA_AUTHORIZATION_CHANGED,
                            ]
                            .iter()
                            .any(|code| code.is_in(&error));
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
            (bytes, chunk_count, offset_mismatch, early_eof) =
                self.download_voice_over_cgi(job, permit, note, transport, cdn_fallback, bytes)?;
        }
        self.finish_voice_download(
            job,
            note,
            bytes,
            from_profile,
            as_wav,
            VoiceFetch {
                transport,
                cdn_fallback,
                chunk_count,
                offset_mismatch,
                early_eof,
            },
        )
    }

    /// One attempt to download a voice note over the CDN (`filetype = 15`).
    fn download_voice_over_cdn(
        &self,
        job: DownloadJob<'_>,
        permit: Option<&mut MediaAccountPermit>,
        descriptor: &wechat_protocol::media::VoiceCdnDescriptor,
    ) -> Result<Vec<u8>> {
        let DownloadJob {
            account,
            id,
            progress,
            ..
        } = job;
        let mut state = self.account_state(account)?;
        let client = self
            .account_upstream(account)?
            .media_transport_route(&mut state, None)?;
        self.save_state(account, &state)?;
        let unlocked = permit.is_some();
        let fence = unlocked
            .then(|| self.media_authorization_fence(account))
            .transpose()?;
        let reply = cdn_transfer(if unlocked { permit } else { None }, self, account, || {
            client.download_voice_cdn(descriptor, progress)
        });
        if let Some(fence) = fence {
            self.resume_media_state(account, id, &fence)?;
        }
        let downloaded = reply?;
        ensure!(!downloaded.is_empty(), codes::EMPTY_CDN_VOICE);
        ensure!(
            downloaded.len() <= wechat_protocol::media::MAX_VOICE_CDN_BYTES,
            codes::UNSUPPORTED_VOICE_SIZE
        );
        Ok(downloaded)
    }

    /// Download a voice note over CGI in chunks. Returns the bytes, the chunk
    /// count, whether an offset mismatched, and whether it ended early.
    fn download_voice_over_cgi(
        &self,
        job: DownloadJob<'_>,
        mut permit: Option<&mut MediaAccountPermit>,
        note: VoiceNote,
        transport: &'static str,
        cdn_fallback: bool,
        mut bytes: Vec<u8>,
    ) -> Result<(Vec<u8>, usize, bool, bool)> {
        let DownloadJob {
            account,
            id,
            progress,
            ..
        } = job;
        let VoiceNote {
            server_id,
            length,
            voice_format,
        } = note;
        let mut chunk_count = 0usize;
        let mut offset_mismatch = false;
        let mut early_eof = false;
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
                    detected_format: voice::detect_voice_format(&bytes, voice_format).as_str(),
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
                        .renew_session(&state, &self.computer_name())?;
                    self.save_state(account, &state)?;
                    renewed = true;
                    continue;
                }
                Err(error) => {
                    let already_classified = service_diagnostic(&error).is_some()
                        || (self.stopping.load(Ordering::Acquire) && is_stop_interruption(&error))
                        || [
                            codes::MEDIA_CANCELLED,
                            codes::MEDIA_WORKER_STOPPING,
                            codes::MEDIA_DISCONNECTED,
                            codes::AUTH_REQUIRED,
                            codes::MEDIA_AUTHORIZATION_CHANGED,
                        ]
                        .iter()
                        .any(|code| code.is_in(&error));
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
                        detected_format: voice::detect_voice_format(&bytes, voice_format).as_str(),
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
            ensure!(
                bytes.len() <= 16 * 1024 * 1024,
                codes::UNSUPPORTED_VOICE_SIZE
            );
            progress(
                bytes.len() as u64,
                Some((length as u64).max(bytes.len() as u64)),
            )?;
        }
        self.save_state(account, &state)?;
        Ok((bytes, chunk_count, offset_mismatch, early_eof))
    }

    /// Check, decode and write back a fetched voice note.
    fn finish_voice_download(
        &self,
        job: DownloadJob<'_>,
        note: VoiceNote,
        bytes: Vec<u8>,
        from_profile: bool,
        as_wav: bool,
        fetch: VoiceFetch,
    ) -> Result<Downloaded> {
        let DownloadJob {
            account, id, asset, ..
        } = job;
        let VoiceNote {
            length,
            voice_format,
            ..
        } = note;
        let VoiceFetch {
            transport,
            cdn_fallback,
            chunk_count,
            offset_mismatch,
            early_eof,
        } = fetch;
        let bytes = if from_profile {
            bytes
        } else {
            voice::normalize_encoded_voice(bytes, voice_format)
        };
        let detected = voice::detect_voice_format(&bytes, voice_format);
        // Validate known container framing and reject early-EOF unknown payloads
        // before decoding or persisting into write-once `VoiceInfo` on both the
        // Normal (WAV) and Encoded paths.
        voice::validate_encoded_voice(&bytes, voice_format, early_eof, from_profile).map_err(
            |error| {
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
            },
        )?;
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
            let official_writeback = Some(self.project_received_voice(account, id, asset, &bytes));
            Ok((
                OwnedPayload::Bytes(wav),
                "audio/wav".into(),
                Some(MediaVariant::Normal),
                None,
                official_writeback,
            ))
        } else {
            // Match official clients: store raw encoded voice bytes without
            // requiring SILK decoding on `--quality encoded`.
            let official_writeback = Some(self.project_received_voice(account, id, asset, &bytes));
            Ok((
                OwnedPayload::Bytes(bytes),
                detected.content_type().into(),
                Some(MediaVariant::Encoded),
                None,
                official_writeback,
            ))
        }
    }
}
