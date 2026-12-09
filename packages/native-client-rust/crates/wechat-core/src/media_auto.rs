//! Receipt-time hub downloads, independent of API clients and UI visibility.
use super::*;
use wechat_error::codes;
use wechat_store::{Diagnostic, EventKind};

// Keep the existing voice queue readable across daemon upgrades.
const VOICE_PREFIX: &str = "received-voice:";
const MEDIA_PREFIX: &str = "received-media:";

pub(super) fn advertised_length(plan: &DownloadPlan) -> Option<u64> {
    match plan {
        DownloadPlan::Cdn { descriptor } | DownloadPlan::ChatHistoryCdn { descriptor, .. } => {
            descriptor.expected_bytes
        }
        DownloadPlan::TpHttp { descriptor } => descriptor.expected_bytes,
        DownloadPlan::Voice { length, .. } => Some(u64::from(*length)),
        DownloadPlan::Sticker { descriptor } => Some(descriptor.expected_bytes),
        _ => None,
    }
}
pub(super) fn allowed(asset: &MediaAsset, limit: u64) -> bool {
    if matches!(
        asset.kind,
        MediaKind::Image | MediaKind::Video | MediaKind::Sticker
    ) && asset.variant == MediaVariant::Thumbnail
    {
        return true;
    }
    if asset.kind == MediaKind::Voice {
        return asset.variant == MediaVariant::Normal;
    }
    matches!(
        (asset.kind, asset.variant),
        (
            MediaKind::Image,
            MediaVariant::Standard | MediaVariant::Original
        ) | (
            MediaKind::Video,
            MediaVariant::Normal | MediaVariant::Original
        ) | (MediaKind::File, MediaVariant::Original)
            | (MediaKind::Sticker, MediaVariant::Original)
    ) && limit > 0
        && asset
            .advertised_byte_length
            .is_some_and(|size| size > 0 && size <= limit)
}

#[derive(Serialize, Deserialize)]
struct PendingMedia {
    request: MediaTransferRequest,
    attempts: u8,
}

impl Core {
    pub(crate) fn queue_received_media(&self, account: &str, message: &str) -> Result<()> {
        let assets = match self.media_assets(account, message) {
            Ok(assets) => assets,
            Err(error) => {
                // None has a message-level attachment yet: application messages without media,
                // chat histories, whose items are not downloaded automatically, and upload
                // notices, whose file is queued when it replaces the notice.
                if !codes::UNSUPPORTED_APPLICATION_MEDIA.is(&error)
                    && !codes::CHAT_HISTORY_ITEM_REQUIRED.is(&error)
                    && !codes::FILE_UPLOAD_PENDING.is(&error)
                {
                    self.store.append_event_once(
                        account,
                        &format!("auto-media-unavailable:{message}"),
                        &Diagnostic::new(
                            EventKind::MediaAutoDownload,
                            json!({"messageId":message,"state":"unavailable"}),
                        ),
                    )?;
                }
                return Ok(());
            }
        };
        for asset in assets {
            if asset.auto_download_allowed != Some(true)
                || (asset.state == "available" && asset.actual_variant == Some(asset.variant))
            {
                continue;
            }
            let prefix = if asset.kind == MediaKind::Voice {
                VOICE_PREFIX
            } else {
                MEDIA_PREFIX
            };
            // The sealed plan binds the source row, chat, server ID and content.
            let key = format!("{prefix}{}", asset.id);
            if self.store.runtime(account, &key)?.is_none() {
                let pending = PendingMedia {
                    request: MediaTransferRequest {
                        message_id: message.into(),
                        asset_id: Some(asset.id),
                        quality: asset.variant,
                    },
                    attempts: 0,
                };
                self.store
                    .put_runtime(account, &key, &serde_json::to_vec(&pending)?)?;
            }
        }
        Ok(())
    }

    /// Whether received media may start transfers now: the daemon is not
    /// stopping and the account is connected, validated by this daemon and not
    /// suspended. Reads only.
    fn received_media_admissible(&self, account: &str) -> Result<bool> {
        Ok(!self.stopping.load(Ordering::SeqCst)
            && !self.media_network_suspended(account)?
            && self.store.runtime(account, "desired")?.as_deref() == Some(b"connected")
            && self
                .store
                .runtime(account, "validated-generation")?
                .as_deref()
                == Some(self.ownership_generation.as_bytes()))
    }

    pub(crate) fn admit_received_media(self: &Arc<Self>, account: &str) -> Result<usize> {
        if !self.received_media_admissible(account)? {
            return Ok(0);
        }
        let mut admitted = 0;
        let mut pending_rows = self.store.runtime_prefix(account, VOICE_PREFIX, 4)?;
        pending_rows.extend(self.store.runtime_prefix(account, MEDIA_PREFIX, 4)?);
        for (key, bytes) in pending_rows {
            let mut pending: PendingMedia = serde_json::from_slice(&bytes)?;
            let message_id = pending.request.message_id.clone();
            let outcome = (|| {
                let asset = self.media_asset(
                    account,
                    pending
                        .request
                        .asset_id
                        .as_deref()
                        .context(codes::INVALID_AUTOMATIC_MEDIA)?,
                )?;
                ensure!(
                    asset.message_id.as_deref() == Some(message_id.as_str())
                        && asset.variant == pending.request.quality,
                    codes::INVALID_AUTOMATIC_MEDIA
                );
                if asset.auto_download_allowed != Some(true) {
                    return Ok(None);
                }
                self.start_media_transfer(account, pending.request.clone())
                    .map(|job| Some((job, asset.kind)))
            })();
            match outcome {
                Ok(Some((job, kind))) => {
                    let data = json!({
                        "messageId": message_id,
                        "kind": kind,
                        "quality": pending.request.quality,
                        "jobId": job.id,
                        "state": job.state,
                    });
                    let event = Diagnostic::new(EventKind::MediaAutoDownload, data);
                    let event_key = format!("auto-media-job:{}", job.id);
                    self.store.append_event_once(account, &event_key, &event)?;
                    self.store.clear_runtime(account, &key)?;
                    admitted += 1;
                }
                Ok(None) => self.store.clear_runtime(account, &key)?,
                Err(error)
                    if error
                        .downcast_ref::<wechat_store::MediaQueueFullError>()
                        .is_some() =>
                {
                    break
                }
                Err(_) => {
                    pending.attempts = pending.attempts.saturating_add(1);
                    if pending.attempts >= 3 {
                        self.store.append_event_once(
                            account,
                            &format!("auto-media-unavailable:{key}"),
                            &Diagnostic::new(
                                EventKind::MediaAutoDownload,
                                json!({"messageId":message_id,"quality":pending.request.quality,"state":"unavailable"}),
                            ),
                        )?;
                        self.store.clear_runtime(account, &key)?;
                    } else {
                        self.store
                            .put_runtime(account, &key, &serde_json::to_vec(&pending)?)?;
                    }
                }
            }
        }
        Ok(admitted)
    }

    pub(crate) fn media_network_suspended(&self, account: &str) -> Result<bool> {
        let disconnected =
            self.store.runtime(account, "desired")?.as_deref() == Some(b"disconnected");
        let auto_disabled = self.store.runtime(account, "auto-connect")?.as_deref() == Some(b"0")
            && self
                .store
                .runtime(account, "validated-generation")?
                .as_deref()
                != Some(self.ownership_generation.as_bytes());
        Ok(disconnected || auto_disabled)
    }

    pub(crate) fn start_received_media_worker(self: &Arc<Self>, account: &str) {
        let core = self.clone();
        let account = account.to_owned();
        tokio::spawn(async move {
            let _running = core.loop_running(crate::LoopKind::ReceivedMedia);
            loop {
                let pass = core.loop_pass(crate::LoopKind::ReceivedMedia);
                if core.stopping.load(Ordering::SeqCst) || core.store.account(&account).is_err() {
                    break;
                }
                core.received_media_pass(&account).await;
                drop(pass);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }

    /// One pass of the received-media worker. Without the account lock it
    /// checks that media is queued and could be admitted, so the pass of an
    /// idle account, or of one that can't start transfers, takes no lock
    /// (#988). Admission checks both again under the lock.
    pub(crate) async fn received_media_pass(self: &Arc<Self>, account: &str) {
        let local = self.clone();
        let id = account.to_owned();
        let ready = tokio::task::spawn_blocking(move || {
            let queued = !local.store.runtime_prefix(&id, VOICE_PREFIX, 1)?.is_empty()
                || !local.store.runtime_prefix(&id, MEDIA_PREFIX, 1)?.is_empty();
            Ok::<_, anyhow::Error>(queued && local.received_media_admissible(&id)?)
        })
        .await;
        if !matches!(ready, Ok(Ok(true))) {
            return;
        }
        if let Ok(guard) = self.lock_account(account).await {
            let local = self.clone();
            let account = account.to_owned();
            let _ = tokio::task::spawn_blocking(move || {
                let _guard = guard;
                local.admit_received_media(&account)
            })
            .await;
        }
    }
}
