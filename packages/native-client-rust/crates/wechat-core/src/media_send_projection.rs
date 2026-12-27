//! Writing an accepted outgoing send into the official profile, with its
//! media written back where the profile has a place for it.
use super::batch::JobState;
use super::*;
use wechat_error::codes;
use wechat_store::JobKind;

/// An image send's original, standard and thumbnail bytes.
type ImageVariants = images::ImageCopies;
/// The bytes one asset of an accepted send must hold (`None` stands for the
/// source file itself), their SHA-256 and their content type.
type ExpectedAsset = (
    Option<std::borrow::Cow<'static, [u8]>>,
    String,
    &'static str,
);

/// The XML message type, content and summary that record an accepted image,
/// file or video send in the profile. A photo or video carrying a set or compact
/// reply reference stores its `<extcommoninfo>` child inside `<msg>`, as the
/// official client stores its own.
pub(super) fn accepted_message_content(
    own: &str,
    plan: &SendPlan,
    source: &OwnedMediaSource,
) -> Result<(u32, String, String)> {
    let mut options = wechat_protocol::media_send::MediaSendOptions::new();
    if let Some(group) = plan.media_group {
        options = options.with_group(group);
    }
    if let Some(quote) = plan.media_quote.clone() {
        options = options.with_quote(quote);
    }
    Ok(match plan.request.kind {
        MediaKind::File => (
            49,
            wechat_protocol::media_send::local_file_xml_with_reservation(
                own,
                plan.uploaded_file
                    .as_ref()
                    .context(codes::UPLOADED_MEDIA_MISSING)?,
                plan.reservation.as_ref(),
            )?,
            source.name.clone(),
        ),
        MediaKind::Image => (
            3,
            with_ext_common_info(
                wechat_protocol::media_send::local_image_xml(
                    &plan
                        .uploaded_image
                        .as_ref()
                        .context(codes::UPLOADED_MEDIA_MISSING)?
                        .uploaded,
                )?,
                &options,
            )?,
            String::new(),
        ),
        MediaKind::Video => (
            43,
            with_ext_common_info(
                wechat_protocol::media_send::local_video_xml(
                    plan.uploaded_video
                        .as_ref()
                        .context(codes::UPLOADED_MEDIA_MISSING)?,
                    plan.request
                        .play_seconds
                        .context(codes::VIDEO_DURATION_REQUIRED)?,
                )?,
                &options,
            )?,
            String::new(),
        ),
        _ => bail!(codes::UNSUPPORTED_MEDIA_PROJECTION),
    })
}

/// `xml` with `<extcommoninfo>` as the last child of `<msg>` when set.
fn with_ext_common_info(
    xml: String,
    options: &wechat_protocol::media_send::MediaSendOptions,
) -> Result<String> {
    let Some(ext) = options.ext_common_info_xml() else {
        return Ok(xml);
    };
    let body = xml
        .strip_suffix("</msg>")
        .context(codes::UNSUPPORTED_MEDIA_PROJECTION)?;
    Ok(format!("{body}{ext}</msg>"))
}

impl Core {
    /// Project a `send` job only if it is still in a settled state when checked
    /// under the account lock. Returns whether a projection update was saved.
    pub(super) fn project_settled_media_send_receipts(
        &self,
        account: &str,
        id: &str,
    ) -> Result<bool> {
        let row = self.store.media_job(account, id)?;
        if JobKind::of(&row.kind) != Some(JobKind::Send) || row.payload.is_empty() {
            return Ok(false);
        }
        let Some(state) = JobState::of(&row.state).filter(|s| s.is_settled()) else {
            return Ok(false);
        };
        self.project_media_send_receipts_for_row(account, &row, state)
    }

    /// Project a `send` job's accepted receipts (settled jobs, plus running
    /// voice sends as each voice note is accepted). Queued jobs are skipped.
    pub(super) fn project_media_send_receipts(&self, account: &str, id: &str) -> Result<()> {
        let row = self.store.media_job(account, id)?;
        if JobKind::of(&row.kind) != Some(JobKind::Send) || row.payload.is_empty() {
            return Ok(());
        }
        let Some(state) = JobState::of(&row.state) else {
            return Ok(());
        };
        if !state.is_settled() && state != JobState::Running {
            return Ok(());
        }
        let _ = self.project_media_send_receipts_for_row(account, &row, state)?;
        Ok(())
    }

    fn project_media_send_receipts_for_row(
        &self,
        account: &str,
        row: &MediaJobRecord,
        state: JobState,
    ) -> Result<bool> {
        let id = &row.id;
        let plan: SendPlan = serde_json::from_slice(&self.vault.open_record(
            account,
            &format!("media-job:{id}"),
            &row.payload,
        )?)?;
        if state == JobState::Running && plan.request.kind != MediaKind::Voice {
            return Ok(false);
        }
        let own = self
            .profile_username(account)?
            .context(codes::PROFILE_IDENTITY_UNAVAILABLE)?;
        let mut message_ids = vec![];
        let mut official_media_writeback = if plan.request.kind == MediaKind::Voice {
            "complete"
        } else {
            "unsupported"
        };
        let mut unknown = state == JobState::NeedsReview;
        if plan.request.kind == MediaKind::Voice {
            self.project_voice_receipts(account, id, &plan, &mut unknown, &mut message_ids)?;
        } else if state == JobState::Accepted {
            self.project_accepted_non_voice_receipt(
                account,
                row,
                &own,
                &plan,
                &mut official_media_writeback,
                &mut message_ids,
            )?;
        }
        let profile_projection = if unknown {
            "unknown"
        } else if message_ids.is_empty() {
            "not_applicable"
        } else {
            "complete"
        };
        #[cfg(test)]
        self.media_projection_hooks.before_save(id);
        self.store.save_media_job_projection(
            account,
            row,
            wechat_store::MediaJobProjection {
                profile_projection,
                message_ids: &message_ids,
                official_media_writeback,
            },
        )
    }

    fn project_accepted_non_voice_receipt(
        &self,
        account: &str,
        row: &MediaJobRecord,
        own: &str,
        plan: &SendPlan,
        official_media_writeback: &mut &'static str,
        message_ids: &mut Vec<String>,
    ) -> Result<()> {
        let id = &row.id;
        let server = row.data["serverMessageId"]
            .as_str()
            .context(codes::ACCEPTED_MEDIA_IDENTITY_MISSING)?;
        // Decrypted to a private file: a file or original video is written
        // to the profile and the encrypted cache from it in steps.
        let (source, source_file) = self.source_file(account, &plan.request.source_id)?;
        let (kind, content, summary) = accepted_message_content(own, plan, &source)?;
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
        let image_bytes = self.regenerated_image_variants(account, plan, &source_file)?;
        for asset in self.media_assets(account, &message_id)? {
            // `None` stands for the source file itself.
            let Some((raw, expected, mime)) =
                self.expected_projection(account, plan, &source_file, &image_bytes, &asset)?
            else {
                continue;
            };
            let payload = match &raw {
                Some(bytes) => Payload::Bytes(bytes),
                None => Payload::File(&source_file),
            };
            ensure!(payload.sha256() == expected, codes::MEDIA_INTEGRITY_FAILED);
            let status = match (plan.request.kind, payload.bytes()) {
                (MediaKind::Image, Some(bytes)) => {
                    self.project_received_image(account, id, &asset, bytes)
                }
                (MediaKind::File | MediaKind::Video, _) => {
                    self.project_received_hardlink_payload(account, id, &asset, payload)
                }
                _ => "unsupported",
            };
            if status != "complete" || *official_media_writeback == "unsupported" {
                *official_media_writeback = status;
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
        Ok(())
    }

    /// Record each accepted voice note in the profile with its audio.
    pub(super) fn project_voice_receipts(
        &self,
        account: &str,
        id: &str,
        plan: &SendPlan,
        unknown: &mut bool,
        message_ids: &mut Vec<String>,
    ) -> Result<()> {
        for (index, part) in plan.voice.iter().enumerate() {
            if matches!(part.status.as_str(), "needs_review" | "submitting") {
                *unknown = true;
            }
            if part.status != "accepted" {
                continue;
            }
            let server = part
                .server_id
                .as_deref()
                .context(codes::ACCEPTED_VOICE_IDENTITY_MISSING)?;
            let mut voice_options = wechat_protocol::media_send::MediaSendOptions::new();
            if index == 0 {
                if let Some(quote) = plan.media_quote.clone() {
                    voice_options = voice_options.with_quote(quote);
                }
            }
            let content = with_ext_common_info(
                wechat_protocol::media_send::local_voice_xml(part.encoded.len(), part.duration_ms)?,
                &voice_options,
            )?;
            let receipt = format!("media-projection:{id}:{index}");
            let source = self.project_accepted_media(
                account,
                &plan.request.thread_id,
                crate::downloads::MSG_TYPE_VOICE as u32,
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
                        wechat_protocol::silk::wav(&wechat_protocol::silk::decode(&part.encoded)?)?,
                        "audio/wav",
                    )
                };
                let mut cached =
                    self.cache_asset(account, &asset.id, &bytes, mime, Some(asset.variant), None)?;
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
        Ok(())
    }

    /// The image variants an accepted image send uploaded, made again from its sources.
    pub(super) fn regenerated_image_variants(
        &self,
        account: &str,
        plan: &SendPlan,
        source_file: &PlainFile,
    ) -> Result<Option<ImageVariants>> {
        Ok(if plan.request.kind == MediaKind::Image {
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
        })
    }

    /// What one asset of an accepted send must hold, or `None` when the asset is
    /// a variant the send has no bytes for.
    pub(super) fn expected_projection(
        &self,
        account: &str,
        plan: &SendPlan,
        source_file: &PlainFile,
        image_bytes: &Option<ImageVariants>,
        asset: &MediaAsset,
    ) -> Result<Option<ExpectedAsset>> {
        Ok(Some(match plan.request.kind {
            MediaKind::Image => {
                let variants = image_bytes.as_ref().unwrap();
                let uploaded = &plan.uploaded_image.as_ref().unwrap().uploaded;
                match asset.variant {
                    MediaVariant::Original => {
                        let original = variants
                            .original
                            .as_ref()
                            .context(codes::UPLOADED_IMAGE_ORIGINAL_MISSING)?;
                        (
                            Some(original.clone().into()),
                            uploaded
                                .original
                                .as_ref()
                                .context(codes::UPLOADED_IMAGE_ORIGINAL_MISSING)?
                                .sha256
                                .clone(),
                            image_content_type(original),
                        )
                    }
                    MediaVariant::Standard => (
                        Some(variants.standard.clone().into()),
                        uploaded.standard.sha256.clone(),
                        image_content_type(&variants.standard),
                    ),
                    MediaVariant::Thumbnail => (
                        Some(variants.thumbnail.clone().into()),
                        uploaded.thumbnail.sha256.clone(),
                        "image/jpeg",
                    ),
                    _ => return Ok(None),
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
                        video_thumbnail_file(source_file, || Ok(()))?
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
                                codes::VIDEO_PREPARATION_MISSING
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
                        .context(codes::UPLOADED_MEDIA_MISSING)?;
                    (
                        None,
                        original.sha256.clone(),
                        source_file.video_container()?,
                    )
                } else {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        }))
    }
}

/// The content type of an image copy: a PNG kept unchanged, otherwise a JPEG.
fn image_content_type(bytes: &[u8]) -> &'static str {
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => "image/png",
        _ => "image/jpeg",
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct ProjectionTestHooks {
    state: Arc<std::sync::Mutex<ProjectionHookState>>,
    pub(crate) batch_resend: crate::media::batch::resend::ResendTestHooks,
}

#[cfg(test)]
pub(crate) struct WorkerHookGuard {
    state: Arc<std::sync::Mutex<ProjectionHookState>>,
    job_id: String,
}

#[cfg(test)]
impl Drop for WorkerHookGuard {
    fn drop(&mut self) {
        let waiters = {
            let mut state = self.state.lock().unwrap();
            let remaining = state
                .active_workers
                .get_mut(&self.job_id)
                .map(|count| {
                    *count = count.saturating_sub(1);
                    *count
                })
                .unwrap_or(0);
            if remaining == 0 {
                state.active_workers.remove(&self.job_id);
                state.worker_idle.remove(&self.job_id).unwrap_or_default()
            } else {
                vec![]
            }
        };
        for tx in waiters {
            let _ = tx.send(());
        }
    }
}

#[cfg(test)]
#[derive(Default)]
struct ProjectionHookState {
    before_save: std::collections::HashMap<
        String,
        (
            tokio::sync::oneshot::Sender<()>,
            std::sync::mpsc::Receiver<()>,
        ),
    >,
    resume_done: std::collections::HashMap<String, tokio::sync::oneshot::Sender<()>>,
    batch_item_started:
        std::collections::HashMap<(String, usize), tokio::sync::oneshot::Sender<()>>,
    active_workers: std::collections::HashMap<String, usize>,
    worker_idle: std::collections::HashMap<String, Vec<tokio::sync::oneshot::Sender<()>>>,
    before_native_account: Option<Box<dyn FnOnce() + Send>>,
    after_native_account: Option<Box<dyn FnOnce() + Send>>,
    fail_next_source_write: Option<std::io::ErrorKind>,
}

#[cfg(test)]
impl ProjectionTestHooks {
    pub(crate) fn pause_before_save(
        &self,
        job_id: &str,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        self.state
            .lock()
            .unwrap()
            .before_save
            .insert(job_id.to_owned(), (reached_tx, release_rx));
        (reached_rx, release_tx)
    }

    pub(crate) fn before_save(&self, job_id: &str) {
        let gate = self.state.lock().unwrap().before_save.remove(job_id);
        if let Some((reached_tx, release_rx)) = gate {
            let _ = reached_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(15));
        }
    }

    pub(crate) fn watch_resume_projection_done(
        &self,
        job_id: &str,
    ) -> tokio::sync::oneshot::Receiver<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .resume_done
            .insert(job_id.to_owned(), tx);
        rx
    }

    pub(crate) fn mark_resume_done(&self, job_id: &str) {
        if let Some(tx) = self.state.lock().unwrap().resume_done.remove(job_id) {
            let _ = tx.send(());
        }
    }

    pub(crate) fn watch_batch_item_started(
        &self,
        batch_id: &str,
        index: usize,
    ) -> tokio::sync::oneshot::Receiver<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .batch_item_started
            .insert((batch_id.to_owned(), index), tx);
        rx
    }

    pub(crate) fn mark_batch_item_started(&self, batch_id: &str, index: usize) {
        if let Some(tx) = self
            .state
            .lock()
            .unwrap()
            .batch_item_started
            .remove(&(batch_id.to_owned(), index))
        {
            let _ = tx.send(());
        }
    }

    pub(crate) fn begin_worker(&self, job_id: &str) -> WorkerHookGuard {
        *self
            .state
            .lock()
            .unwrap()
            .active_workers
            .entry(job_id.to_owned())
            .or_insert(0) += 1;
        WorkerHookGuard {
            state: Arc::clone(&self.state),
            job_id: job_id.to_owned(),
        }
    }

    pub(crate) async fn wait_workers_idle(&self, job_id: &str) {
        let rx = {
            let mut state = self.state.lock().unwrap();
            if state.active_workers.get(job_id).copied().unwrap_or(0) == 0 {
                return;
            }
            let (tx, rx) = tokio::sync::oneshot::channel();
            state
                .worker_idle
                .entry(job_id.to_owned())
                .or_default()
                .push(tx);
            rx
        };
        let _ = rx.await;
    }

    pub(crate) fn on_next_before_native_account(&self, hook: impl FnOnce() + Send + 'static) {
        self.state.lock().unwrap().before_native_account = Some(Box::new(hook));
    }

    pub(crate) fn on_next_after_native_account(&self, hook: impl FnOnce() + Send + 'static) {
        self.state.lock().unwrap().after_native_account = Some(Box::new(hook));
    }

    pub(crate) fn fire_before_native_account(&self) {
        let hook = self.state.lock().unwrap().before_native_account.take();
        if let Some(hook) = hook {
            hook();
        }
    }

    pub(crate) fn fire_after_native_account(&self) {
        let hook = self.state.lock().unwrap().after_native_account.take();
        if let Some(hook) = hook {
            hook();
        }
    }

    pub(crate) fn fail_next_source_write(&self, kind: std::io::ErrorKind) {
        self.state.lock().unwrap().fail_next_source_write = Some(kind);
    }

    pub(crate) fn take_source_write_error(&self) -> Option<std::io::ErrorKind> {
        self.state.lock().unwrap().fail_next_source_write.take()
    }
}

#[cfg(test)]
#[path = "media_send_projection_tests.rs"]
mod projection_tests;

#[cfg(test)]
mod tests {
    use super::with_ext_common_info;
    use wechat_profile::MediaGroup;
    use wechat_protocol::media_send::{MediaGroup as WireGroup, MediaQuote, MediaSendOptions};

    #[test]
    fn with_ext_common_info_appends_group_quote_and_combined_before_closing_msg_tag() {
        let xml = "<msg><img length=\"1\"/></msg>".to_owned();
        assert_eq!(
            with_ext_common_info(xml.clone(), &MediaSendOptions::new()).unwrap(),
            xml
        );
        let id = uuid::Uuid::parse_str("0b7f3c1e-5d2a-4c8e-9f61-2a4b6c8d0e1f").unwrap();
        let wire_group = WireGroup::new(id, 3)
            .unwrap()
            .with_media_expire_at(1_701_209_600);
        let expected_group = MediaGroup::new(id.to_string(), 3, 1)
            .unwrap()
            .with_media_expire_at(1_701_209_600);
        let grouped =
            with_ext_common_info(xml.clone(), &MediaSendOptions::new().with_group(wire_group))
                .unwrap();
        assert_eq!(
            grouped,
            "<msg><img length=\"1\"/><extcommoninfo><groupinfo><type>1</type>\
             <id>0b7f3c1e-5d2a-4c8e-9f61-2a4b6c8d0e1f</id><count>3</count></groupinfo>\
             <media_expire_at>1701209600</media_expire_at></extcommoninfo></msg>"
        );
        assert_eq!(MediaGroup::parse(&grouped), Some(expected_group.clone()));

        let quote = MediaQuote::new(9_000_000_000_000_000_001, 1_765_785_600).unwrap();
        let quoted = with_ext_common_info(
            xml.clone(),
            &MediaSendOptions::new().with_quote(quote.clone()),
        )
        .unwrap();
        assert_eq!(
            quoted,
            "<msg><img length=\"1\"/><extcommoninfo><refermsg>\
             <svrid>9000000000000000001</svrid><createtime>1765785600</createtime>\
             </refermsg></extcommoninfo></msg>"
        );
        assert_eq!(MediaGroup::parse(&quoted), None);

        let combined = with_ext_common_info(
            xml,
            &MediaSendOptions::new()
                .with_group(wire_group)
                .with_quote(quote.clone()),
        )
        .unwrap();
        assert_eq!(
            combined,
            "<msg><img length=\"1\"/><extcommoninfo><refermsg>\
             <svrid>9000000000000000001</svrid><createtime>1765785600</createtime>\
             </refermsg><groupinfo><type>1</type>\
             <id>0b7f3c1e-5d2a-4c8e-9f61-2a4b6c8d0e1f</id><count>3</count></groupinfo>\
             <media_expire_at>1701209600</media_expire_at></extcommoninfo></msg>"
        );
        assert_eq!(MediaGroup::parse(&combined), Some(expected_group));
        assert!(with_ext_common_info(
            "<other/>".to_owned(),
            &MediaSendOptions::new().with_quote(quote),
        )
        .is_err());
    }
}
