//! Writing an accepted outgoing send into the official profile, with its
//! media written back where the profile has a place for it.
use super::*;
use wechat_error::codes;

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
