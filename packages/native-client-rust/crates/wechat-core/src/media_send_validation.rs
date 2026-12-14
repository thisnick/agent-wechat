//! Validate optional media send parameters before queueing a job.
use super::*;

pub(super) fn validate_send_source_sizes(
    request: &MediaSendRequest,
    primary: u64,
    standard: Option<u64>,
    thumbnail: Option<u64>,
) -> Result<()> {
    ensure!(
        request.kind == MediaKind::Video || request.video_quality.is_none(),
        codes::INVALID_VIDEO_QUALITY
    );
    ensure!(
        request.kind == MediaKind::Image || request.image_quality.is_none(),
        codes::INVALID_IMAGE_QUALITY
    );
    if let Some(group) = &request.image_group {
        ensure!(
            request.kind == MediaKind::Image && crate::parse_image_group(group).is_ok(),
            codes::INVALID_IMAGE_GROUP
        );
    }
    ensure!(
        request.kind == MediaKind::Image || standard.is_none(),
        codes::UNSUPPORTED_STANDARD_VARIANT
    );
    ensure!(
        matches!(request.kind, MediaKind::Image | MediaKind::Video) || thumbnail.is_none(),
        codes::UNSUPPORTED_THUMBNAIL_VARIANT
    );
    ensure!(
        primary > 0 && primary <= request.kind.max_source_bytes() as u64,
        codes::SOURCE_SIZE_LIMIT
    );
    for size in [standard, thumbnail].into_iter().flatten() {
        ensure!(
            size > 0 && size <= MAX_ORDINARY_SOURCE_BYTES as u64,
            codes::SOURCE_SIZE_LIMIT
        );
    }
    Ok(())
}
