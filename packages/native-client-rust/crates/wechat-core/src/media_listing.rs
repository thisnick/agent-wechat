//! Listing a message's attachments: the download plans its XML describes, and
//! one asset record per plan with what the profile already holds for it.
use super::*;

/// What every planned asset of one listed message shares.
#[derive(Clone, Copy)]
pub(super) struct AssetListing<'a> {
    pub(super) account: &'a str,
    pub(super) message_id: &'a str,
    pub(super) reader: &'a wechat_profile::ProfileReader,
    pub(super) msg: &'a wechat_profile::Message,
    pub(super) binding: &'a identity::MessageIdentity,
    pub(super) content: &'a str,
    /// The chat-history item being listed, when the message is a forwarded chat history.
    pub(super) item: Option<&'a str>,
    /// The media lives only in an account-owned file, never in the profile.
    pub(super) sidecar_only: bool,
    /// The account's automatic download limit in bytes.
    pub(super) limit: u64,
}

impl Core {
    /// The download plans a message describes, and whether its media can only be
    /// kept in an account-owned file (quotes, shared cards and stickers).
    pub(super) fn listing_plans(
        &self,
        account: &str,
        message_id: &str,
        reader: &wechat_profile::ProfileReader,
        msg: &wechat_profile::Message,
        content: &str,
    ) -> Result<(bool, Vec<MediaPlan>)> {
        let quoted_image = crate::quotes::quoted_image_content(msg);
        let quoted_sticker = crate::quotes::quoted_sticker_content(msg);
        let link = message_card(msg);
        let sidecar_only = quoted_image.is_some()
            || quoted_sticker.is_some()
            || link.is_some()
            || crate::quotes::message_app(msg).is_some_and(|app| app.sticker.is_some());
        let mut quoted = msg.clone();
        let mut plans = if let Some((link, direct)) = link {
            card_plans(link, direct)
        } else if let Some(content) = &quoted_image {
            quoted.message_type = 3;
            discover(&quoted, content)?
        } else if let Some((kind, content)) = &quoted_sticker {
            quoted.message_type = i64::from(*kind);
            // Embedded subtype belongs to the quote, not the outer reply.
            quoted.local_type = kind.to_string();
            discover(&quoted, content)?
        } else if msg.message_type == 34 && self.streaming_voice_active(account, message_id)? {
            // In-progress streaming voice note (endflag="0") within its bounded settle
            // window: wait for endflag="1" (or fallback settlement) before creating assets.
            vec![]
        } else {
            discover(msg, content)?
        };
        if msg.message_type == 34 {
            if let Some(server) = &msg.server_message_id {
                // A plan keeps encoded audio only from a retained sync batch,
                // which the profile does not hold yet. When the profile holds
                // the note, a download reads that copy instead.
                let inline = if plan_compaction::profile_voice(reader, msg).is_some() {
                    None
                } else {
                    self.native_inline(account, msg)?
                };
                for (_, _, plan, _) in &mut plans {
                    if let DownloadPlan::Voice {
                        server_id,
                        inline: target,
                        ..
                    } = plan
                    {
                        *server_id = server.parse()?;
                        *target = inline.clone();
                    }
                }
            }
        }
        Ok((sidecar_only, plans))
    }

    /// The asset record for one planned variant, created on first listing.
    pub(super) fn list_planned_asset(
        &self,
        listing: AssetListing<'_>,
        kind: MediaKind,
        variant: MediaVariant,
        plan: DownloadPlan,
        filename: Option<String>,
    ) -> Result<MediaAsset> {
        let AssetListing {
            account,
            message_id,
            binding,
            content,
            item,
            sidecar_only,
            limit,
            ..
        } = listing;
        // An item's position joins the identity only for item assets, so every other asset keeps
        // the ID it always had.
        let identity = digest(&match item {
            None => serde_json::to_vec(&("bound-source-v1", account, binding, variant, content))?,
            Some(item) => serde_json::to_vec(&(
                "chat-history-item-v1",
                account,
                binding,
                item,
                variant,
                content,
            ))?,
        });
        let id = format!("asset_{}", &identity[..40]);
        let expires = match &plan {
            DownloadPlan::Cdn { descriptor } | DownloadPlan::ChatHistoryCdn { descriptor, .. } => {
                descriptor.expires_at
            }
            DownloadPlan::TpHttp { descriptor } => descriptor.expires_at,
            DownloadPlan::Sticker { descriptor } => descriptor.expires_at,
            _ => None,
        };
        // Listing restarts retention's idle clock for the row. A row
        // retention removed in between is recreated below with the same ID.
        let existing = self
            .store
            .media_asset(account, &id)
            .ok()
            .filter(|_| self.store.touch_media_asset(account, &id).unwrap_or(false));
        let mut asset = if let Some(existing) = existing {
            serde_json::from_value(existing.metadata)?
        } else {
            let asset = MediaAsset {
                id: id.clone(),
                account_id: account.into(),
                message_id: Some(message_id.into()),
                favorite_id: None,
                item_id: item.map(str::to_owned),
                kind,
                variant,
                actual_variant: None,
                state: "pending".into(),
                content_type: None,
                byte_length: None,
                advertised_byte_length: automatic::advertised_length(&plan),
                auto_download_allowed: None,
                sha256: None,
                filename,
                expires_at: expires,
                reason: None,
                retryable: true,
                job_id: None,
                content_url: None,
                animation_frames: None,
                preview: None,
                official_writeback: if !sidecar_only
                    && matches!(
                        kind,
                        MediaKind::Voice | MediaKind::Image | MediaKind::File | MediaKind::Video
                    ) {
                    "pending"
                } else {
                    "unsupported"
                }
                .into(),
            };
            let sealed = self.vault.seal(
                account,
                &format!("plan:{id}"),
                &serde_json::to_vec(&identity::AuthorizedPlan {
                    identity: Some(binding.clone()),
                    favorite: None,
                    plan: plan.clone(),
                })?,
            )?;
            self.store.put_media_asset(
                account,
                &MediaAssetRecord {
                    id: id.clone(),
                    message_id: Some(message_id.into()),
                    variant: serde_json::to_value(variant)?.as_str().unwrap().into(),
                    kind: serde_json::to_value(kind)?.as_str().unwrap().into(),
                    metadata: serde_json::to_value(&asset)?,
                    plan: sealed,
                    payload: None,
                },
            )?;
            asset
        };
        asset = self.profile_cached_asset(listing, &id, kind, variant, &plan, asset)?;
        if asset.state != "available"
            && expires
                .is_some_and(|t| t <= wechat_protocol::wire::unix_time().unwrap_or(u32::MAX) as u64)
        {
            asset.state = "expired".into();
            asset.reason = Some("media_expired".into());
            asset.retryable = false;
            self.store
                .save_media_asset(account, &id, &serde_json::to_value(&asset)?, None)?;
        }
        if asset.state == "available" && asset.official_writeback != "complete" {
            asset = self.repair_cached_asset(account, asset)?;
        }
        self.authorize_media_record(account, &self.store.media_asset(account, &id)?)?;
        asset.advertised_byte_length = automatic::advertised_length(&plan);
        asset.auto_download_allowed = Some(automatic::allowed(&asset, limit));
        report_renewal(&mut asset);
        Ok(asset)
    }

    /// Use bytes the official profile already holds for an asset that is not
    /// available yet.
    fn profile_cached_asset(
        &self,
        listing: AssetListing<'_>,
        id: &str,
        kind: MediaKind,
        variant: MediaVariant,
        plan: &DownloadPlan,
        mut asset: MediaAsset,
    ) -> Result<MediaAsset> {
        let AssetListing {
            account,
            reader,
            msg,
            sidecar_only,
            ..
        } = listing;
        if asset.state != "available" && kind == MediaKind::Image && !sidecar_only {
            let q = match variant {
                MediaVariant::Original => wechat_profile::ImageQuality::Original,
                MediaVariant::Thumbnail => wechat_profile::ImageQuality::Thumbnail,
                _ => wechat_profile::ImageQuality::Standard,
            };
            if let Ok(cached) = reader.cached_image(&msg.id, q) {
                asset = self.cache_asset(
                    account,
                    id,
                    &cached.media.bytes,
                    &cached.media.media_type,
                    match cached.quality {
                        wechat_profile::VerifiedImageQuality::Original => {
                            Some(MediaVariant::Original)
                        }
                        wechat_profile::VerifiedImageQuality::Standard => {
                            Some(MediaVariant::Standard)
                        }
                        wechat_profile::VerifiedImageQuality::Thumbnail => {
                            Some(MediaVariant::Thumbnail)
                        }
                        wechat_profile::VerifiedImageQuality::Unknown => None,
                    },
                    None,
                )?;
            }
        }
        if asset.state != "available" && matches!(kind, MediaKind::File | MediaKind::Video) {
            let expected_md5 = match plan {
                DownloadPlan::Cdn { descriptor } => descriptor.expected_md5.as_deref(),
                DownloadPlan::TpHttp { descriptor } => descriptor.expected_md5.as_deref(),
                _ => None,
            };
            if let Some(md5) = expected_md5 {
                let cache_kind = if kind == MediaKind::File {
                    wechat_profile::HardlinkKind::File
                } else {
                    wechat_profile::HardlinkKind::Video
                };
                if variant == MediaVariant::Thumbnail {
                    // A video thumbnail is a small JPEG, checked in memory.
                    if let Ok(cached) = reader.cached_hardlink_file(cache_kind, md5) {
                        if let Ok((mime, frames)) =
                            validate_asset_bytes(kind, variant, &cached.bytes)
                        {
                            asset = self.cache_asset(
                                account,
                                id,
                                &cached.bytes,
                                &mime,
                                Some(variant),
                                frames,
                            )?;
                        }
                    }
                } else if let Ok(cached) = reader.verified_hardlink_file(cache_kind, md5) {
                    // The profile already holds these bytes, for example after
                    // the same file was sent or received before. They are
                    // checked and sealed from the profile file in steps.
                    let file = PlainFile::existing(
                        cached.path,
                        cached.byte_length,
                        cached.md5,
                        cached.sha256,
                    );
                    if let Ok((mime, frames)) = validate_asset_file(kind, &file) {
                        asset = self.cache_asset_payload(
                            account,
                            id,
                            Payload::File(&file),
                            &mime,
                            Some(variant),
                            frames,
                        )?;
                    }
                }
            }
        }
        Ok(asset)
    }
}
