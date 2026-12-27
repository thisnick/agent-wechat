//! Turns a media job's error into the code stored on the job.

use super::*;

const EXACT_MEDIA_ERROR_CODES: &[&str] = &[
    "channels_post_unavailable",
    "channels_unsupported_media",
    "channels_route_unsupported",
    "channels_rejected",
    "channels_media_too_large",
    "channels_download_failed",
    "channels_integrity_failed",
    "channels_ticket_failed",
    "channels_page_failed",
    "channels_detail_failed",
    "channels_ticket_unreadable",
    "channels_page_unreadable",
    "channels_detail_unreadable",
    "sticker_pack_not_eligible",
    "sticker_pack_membership_rejected",
    "sticker_pack_readback_mismatch",
    "sticker_pack_list_restarted",
    "sticker_pack_list_invalid",
    "sticker_pack_list_rejected",
    "sticker_pack_detail_rejected",
    "sticker_pack_captions_rejected",
    "sticker_pack_acquisition_rejected",
    "sticker_pack_identity_mismatch",
    "sticker_pack_duplicate_item",
    "sticker_pack_item_limit",
    "sticker_pack_item_not_found",
    "sticker_pack_not_added",
    "sticker_caption_duplicate_language",
    "invalid_sticker_pack_id",
    "invalid_sticker_pack_record",
    "invalid_sticker_pack_scalar",
    "invalid_sticker_pack_locator",
    "sticker_submission_needs_review",
    "sticker_revision_mismatch",
    "sticker_readback_mismatch",
    "sticker_version_unavailable",
    "custom_stickers_rejected",
    "custom_sticker_mutation_rejected",
    "custom_sticker_not_found",
    "custom_sticker_anchor_not_found",
    "invalid_sticker_id",
    "invalid_sticker_ids",
    "invalid_sticker_cursor",
    "invalid_sticker_completion",
    "invalid_sticker_metadata",
    "invalid_sticker_placement",
    "invalid_sticker_source",
    "invalid_sticker_consumer",
    "sticker_cursor_limit",
    "sticker_cursor_missing",
    "sticker_cursor_not_advancing",
    "sticker_page_limit",
    "sticker_receipt_limit",
    "sticker_request_limit",
    "sticker_list_invalid",
    "sticker_metadata_limit",
    "sticker_metadata_incomplete",
    "unrequested_sticker_metadata",
    "sticker_preparation_not_available",
    "sticker_source_message_mismatch",
    "sticker_source_size_limit",
    "sticker_source_unavailable",
    "sticker_source_changed",
    "sticker_preview_size_limit",
    "sticker_projection_conflict",
    "sticker_archive_expansion_limit",
    "sticker_archive_pair_missing",
    "sticker_response_too_large",
    "sticker_content_encoding_refused",
    "unsupported_sticker_source",
    "sticker_send_rejected",
    "sticker_send_reply_mismatch",
    "sticker_send_final_id_missing",
    "invalid_sticker_send_source",
    "invalid_sticker_send_identity",
    "invalid_sticker_cache_month",
    "sticker_upload_rejected",
    "sticker_upload_item_rejected",
    "sticker_upload_reply_invalid",
    "sticker_upload_identity_mismatch",
    "sticker_upload_progress_invalid",
    "sticker_upload_offset_invalid",
    "sticker_cache_unreadable",
    "sticker_trim_invalid",
    "sticker_encoder_unavailable",
    "sticker_encoder_timeout",
    "sticker_encoder_failed",
    "sticker_encoder_output_limit",
    "sticker_duration_changed",
    "sticker_preparation_expired",
    "sticker_adjustment_required",
    "sticker_input_unsupported",
    "sticker_output_size_limit",
    "sticker_decoded_size_limit",
    "sticker_frame_limit",
    "sticker_timing_invalid",
    "file_reservation_needs_review",
    "file_upload_continue_expired",
    "file_upload_reservation_rejected",
    "media_authorization_changed",
    "media_source_missing",
    "media_storage_full",
    "source_size_limit",
    "image_size_limit",
    "image_decode_limit",
    "image_decode_failed",
    "image_no_frames",
    "jpeg_trailer_missing",
    "png_trailer_missing",
    "gif_trailer_missing",
    "webp_length_invalid",
    "wxgf_invalid",
    "wxgf_partition_missing",
    "wxgf_partition_limit",
    "wxgf_unsupported",
    "wxgf_key_picture_missing",
    "wxgf_decode_failed",
    "wxgf_decoder_unavailable",
    "wxgf_decode_timeout",
    "wxgf_preview_limit",
];

pub(super) fn classified_chain_codes(error: &anyhow::Error) -> Vec<&'static str> {
    let mut codes = Vec::new();
    for cause in error.chain() {
        let matched = cause
            .downcast_ref::<wechat_profile::ProfileError>()
            .map(profile_error_variant_code)
            .or_else(|| {
                let message = cause.to_string();
                EXACT_MEDIA_ERROR_CODES
                    .iter()
                    .copied()
                    .find(|&code| code == message)
            });
        if let Some(code) = matched {
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
    }
    codes
}

/// Whether `error` is a runtime-stop interruption (`media_worker_stopping`,
/// `account_runtime_stopped`, or `AccountInterrupted::Stopped`) anywhere in
/// its error chain. Callers must gate shutdown pausing on `core.stopping` so
/// disconnect or logout fences keep their existing behavior.
pub(super) fn is_stop_interruption(error: &anyhow::Error) -> bool {
    wechat_error::codes::MEDIA_WORKER_STOPPING.is_in(error)
        || wechat_error::codes::ACCOUNT_RUNTIME_STOPPED.is_in(error)
        || wechat_protocol::AccountInterrupted::find(error)
            == Some(wechat_protocol::AccountInterrupted::Stopped)
}

pub(crate) fn classify_error(error: &anyhow::Error) -> String {
    if wechat_error::codes::MEDIA_EXPIRED.is(error) {
        return wechat_error::codes::MEDIA_EXPIRED.as_str().into();
    }
    if wechat_error::codes::MEDIA_STORAGE_UNSAFE.is_in(error) {
        return wechat_error::codes::MEDIA_STORAGE_UNSAFE.as_str().into();
    }
    if wechat_error::codes::MEDIA_STORAGE_FULL.is_in(error) {
        return wechat_error::codes::MEDIA_STORAGE_FULL.as_str().into();
    }
    if wechat_error::codes::TRANSPORT_UNAVAILABLE.is(error) {
        return wechat_error::codes::TRANSPORT_UNAVAILABLE.as_str().into();
    }
    if let Some((stage, code)) = service_diagnostic(error) {
        if is_auth_rejected_service_diagnostic(stage, code) {
            return "auth_required".into();
        }
        if is_transient_http_service_diagnostic(stage, code) {
            return "transport_unavailable".into();
        }
        if stage.starts_with("channels") {
            return "channels_rejected".into();
        }
        return "media_service_rejected".into();
    }
    if let Some((_, code)) = sticker_service_diagnostic(error) {
        if code == wechat_protocol::ServiceRejected::SESSION_REJECTED {
            return "auth_required".into();
        }
    }
    if video_representation_mismatch(error).is_some() {
        return "media_integrity_failed".into();
    }
    if let Some(failure) = wechat_protocol::media::CdnDownloadFailure::find(error) {
        return classify_cdn_download_failure(failure).into();
    }
    for cause in error.chain() {
        let message = cause.to_string();
        if EXACT_MEDIA_ERROR_CODES.contains(&message.as_str()) {
            return message;
        }
    }
    let message = error
        .chain()
        .map(|cause| cause.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    for code in [
        "message_recalled",
        "media_identity_unavailable",
        "media_source_changed",
        "voice_cancelled",
        "media_cancelled",
        "media_disconnected",
        "auth_required",
        "media_expired",
        "media_worker_stopping",
        "media_integrity_failed",
        "media_metadata_invalid",
        "source_integrity_failed",
        "unsupported_media_transport",
        "voice_duration_limit",
        "media_encoder_unavailable",
        "sticker_source_not_allowed",
        "sticker_source_dns_not_public",
        "link_thumbnail_source_not_allowed",
        "link_thumbnail_dns_not_public",
        "link_thumbnail_size_limit",
        "link_thumbnail_encoding_refused",
        "link_source_not_allowed",
        "tp_media_source_not_allowed",
        "tp_media_dns_not_public",
        "tp_media_size_limit",
        "tp_media_encoding_refused",
    ] {
        if message.contains(code) {
            return code.into();
        }
    }
    if let Some(code) = profile_error_code(error) {
        return code.into();
    }
    // Delivered bytes or reply metadata disagree with the advertised tuple.
    if message.contains("checksum")
        || message.contains("length mismatch")
        || message.contains("size mismatch")
    {
        return "media_integrity_failed".into();
    }
    if message.contains("unsupported") || message.contains("Unsupported") {
        return "unsupported_media".into();
    }
    if wechat_protocol::media::is_unreadable_cdn_reply(error)
        || error.chain().any(|cause| {
            matches!(
                cause.downcast_ref::<wechat_protocol::transport::TransportError>(),
                Some(
                    wechat_protocol::transport::TransportError::Disconnected
                        | wechat_protocol::transport::TransportError::Timeout
                        | wechat_protocol::transport::TransportError::Interrupted
                )
            )
        })
    {
        return "transport_unavailable".into();
    }
    if message.contains("timed out")
        || message.contains("connection")
        || message.contains("fetch_failed")
        || message.contains("dns_failed")
        || message.contains("error sending request")
        || message.contains("incomplete message")
        || message.contains("unexpected end of file")
        || message.contains("HTTP status 5")
    {
        return "transport_unavailable".into();
    }
    "media_processing_failed".into()
}

pub(super) fn is_storage_full_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::StorageFull)
    })
}

fn classify_cdn_download_failure(
    failure: &wechat_protocol::media::CdnDownloadFailure,
) -> &'static str {
    use wechat_protocol::media::CdnDownloadFailureCause as Cause;
    match failure.cause {
        Cause::ReplyEmpty | Cause::ReplyUnreadable => "transport_unavailable",
        Cause::UnsupportedVideoControl => "unsupported_media",
        Cause::ReplyTooLarge | Cause::ReplyFieldInvalid => "media_processing_failed",
        Cause::SequenceMismatch
        | Cause::RangeStartMismatch
        | Cause::EmptyPayload
        | Cause::TotalSizeOutOfRange
        | Cause::TotalSizeExpectedMismatch
        | Cause::TotalSizeChanged
        | Cause::RangeBoundsInconsistent
        | Cause::ShortStrictChunk
        | Cause::MissingResponseDigest
        | Cause::VideoResponseSizeInvalid
        | Cause::VideoSelectionChanged
        | Cause::ResponseDigestChanged
        | Cause::RepresentationFieldChanged
        | Cause::PlaintextLimitExceeded
        | Cause::TransferIncomplete => "media_integrity_failed",
        _ => "media_processing_failed",
    }
}

pub(super) fn cdn_download_failure(error: &anyhow::Error) -> Option<serde_json::Value> {
    use wechat_protocol::media::{CdnDownloadFailure, LargeFileDownloadError, SourceEvidence};
    if let Some(mismatch) = video_representation_mismatch(error) {
        let evidence = |value: Option<SourceEvidence>| {
            value.map(|value| {
                json!({
                    "matchesAdvertised": value.matches_advertised,
                    "matchesDelivered": value.matches_delivered,
                })
            })
        };
        return Some(json!({
            "kind": "video_representation_mismatch",
            "advertisedBytes": mismatch.advertised_bytes,
            "deliveredBytes": mismatch.delivered_bytes,
            "advertisedDigestMatches": mismatch.advertised_digest_matches,
            "substituteftype": mismatch.substituted_filetype,
            "istrans": mismatch.istrans,
            "videoformat": mismatch.videoformat,
            "rawfilesize": evidence(mismatch.rawfilesize),
            "rawfilemd5": evidence(mismatch.rawfilemd5),
        }));
    }
    if let Some(failure) = CdnDownloadFailure::find(error) {
        return Some(cdn_download_failure_detail(failure));
    }
    let failure = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<LargeFileDownloadError>())?;
    Some(match failure {
        LargeFileDownloadError::UnknownField => json!({"kind": "unknown_field"}),
        LargeFileDownloadError::FixedControlMismatch { control, actual } => {
            json!({"kind": "fixed_control_mismatch", "field": control.field_name(), "actual": actual})
        }
    })
}

fn cdn_download_failure_detail(
    failure: &wechat_protocol::media::CdnDownloadFailure,
) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    map.insert("kind".into(), json!("cdn_download_failure"));
    map.insert("cause".into(), json!(failure.cause.as_str()));
    map.insert("position".into(), json!(failure.position));
    if let Some(field) = failure.field {
        map.insert("field".into(), json!(field));
    }
    if let Some(v) = failure.established_total {
        map.insert("establishedTotal".into(), json!(v));
    }
    if let Some(v) = failure.requested_end {
        map.insert("requestedEnd".into(), json!(v));
    }
    if let Some(v) = failure.reply_start {
        map.insert("replyStart".into(), json!(v));
    }
    if let Some(v) = failure.reply_end {
        map.insert("replyEnd".into(), json!(v));
    }
    if let Some(v) = failure.reply_total {
        map.insert("replyTotal".into(), json!(v));
    }
    if let Some(v) = failure.payload_bytes {
        map.insert("payloadBytes".into(), json!(v));
    }
    if let Some(v) = failure.established_server_selected {
        map.insert("establishedServerSelected".into(), json!(v));
    }
    if let Some(v) = failure.reply_server_selected {
        map.insert("replyServerSelected".into(), json!(v));
    }
    if let Some(v) = failure.istrans {
        map.insert("istrans".into(), json!(v));
    }
    if let Some(v) = failure.videoformat {
        map.insert("videoformat".into(), json!(v));
    }
    if let Some(v) = failure.substituteftype {
        map.insert("substituteftype".into(), json!(v));
    }
    if let Some(v) = failure.rsppicformat {
        map.insert("rsppicformat".into(), json!(v));
    }
    if let Some(v) = failure.ver {
        map.insert("ver".into(), json!(v));
    }
    if let Some(v) = failure.has_response_digest {
        map.insert("hasResponseDigest".into(), json!(v));
    }
    if let Some(v) = failure.actual {
        map.insert("actual".into(), json!(v));
    }
    serde_json::Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_storage_unsafe_classifies_directly_and_when_wrapped() {
        let direct = anyhow::anyhow!(codes::MEDIA_STORAGE_UNSAFE);
        assert_eq!(classify_error(&direct), "media_storage_unsafe");
        let wrapped = direct.context("cannot store media file");
        assert_eq!(classify_error(&wrapped), "media_storage_unsafe");
    }
}
