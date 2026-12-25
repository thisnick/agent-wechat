//! Check a media send request and its uploads before queueing a job.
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

/// A send request that passed every check made before its job is queued.
pub(super) struct CheckedMediaSend {
    /// The request, with a video's default quality filled in.
    pub(super) request: MediaSendRequest,
    /// Size of the primary upload.
    pub(super) primary_bytes: u64,
    /// The request hash that an idempotency key is bound to.
    pub(super) hash: String,
}

impl Core {
    /// Check that `key` may name a new media send: the account is signed in, no text send uses
    /// the key, and the key is valid.
    pub(super) fn admit_send_key(&self, account: &str, key: &str) -> Result<()> {
        self.account_state(account)?;
        if self.store.send_by_key(account, key).is_ok() {
            bail!(codes::IDEMPOTENCY_CONFLICT);
        }
        ensure!(
            !key.is_empty() && key.len() <= 200 && !key.chars().any(char::is_control),
            codes::INVALID_MEDIA_IDEMPOTENCY_KEY
        );
        Ok(())
    }

    /// Check one send request and its uploads. Only the uploads' metadata rows are read; their
    /// bytes are checked when the job runs, before any network request.
    pub(super) fn check_media_send(
        &self,
        account: &str,
        mut request: MediaSendRequest,
    ) -> Result<CheckedMediaSend> {
        if request.kind == MediaKind::Video {
            request.video_quality = Some(request.video_quality.unwrap_or_default());
        }
        ensure!(
            request.play_seconds.is_none_or(|n| n > 0 && n <= 3600),
            codes::INVALID_VIDEO_DURATION
        );
        ensure!(
            request.kind == MediaKind::Image || request.standard_source_id.is_none(),
            codes::UNSUPPORTED_STANDARD_VARIANT
        );
        ensure!(
            matches!(request.kind, MediaKind::Image | MediaKind::Video)
                || request.thumbnail_source_id.is_none(),
            codes::UNSUPPORTED_THUMBNAIL_VARIANT
        );
        validate_destination(&request.thread_id)?;
        ensure!(
            request.kind != MediaKind::Sticker,
            codes::STICKER_SEND_UNSUPPORTED
        );
        if let Some(quote) = &request.quote {
            ensure!(
                matches!(
                    request.kind,
                    MediaKind::Image | MediaKind::Video | MediaKind::Voice
                ) && !(request.kind == MediaKind::Voice && quote.partial.is_some()),
                codes::UNSUPPORTED_QUOTE_SEND_KIND
            );
            quote.validate()?;
        }
        let source = self
            .store
            .media_source_metadata(account, &request.source_id)?;
        let extra_source = |id: &Option<String>| -> Result<Option<OwnedMediaSource>> {
            id.as_ref()
                .map(|id| self.store.media_source_metadata(account, id))
                .transpose()
        };
        let standard = extra_source(&request.standard_source_id)?;
        let thumbnail = extra_source(&request.thumbnail_source_id)?;
        validate_send_source_sizes(
            &request,
            source.byte_length,
            standard.as_ref().map(|source| source.byte_length),
            thumbnail.as_ref().map(|source| source.byte_length),
        )?;
        // A larger file needs a reservation the ClawBot send service lacks.
        crate::runtime::clawbot_sync::ensure_supported(
            &request.thread_id,
            request.quote.is_none()
                && (request.kind != MediaKind::File
                    || source.byte_length <= MAX_ORDINARY_SOURCE_BYTES as u64),
        )?;
        let hash = media_request_hash(
            &request,
            &source.sha256,
            standard.as_ref().map(|source| source.sha256.as_str()),
            thumbnail.as_ref().map(|source| source.sha256.as_str()),
            (request.kind == MediaKind::File).then_some(source.name.as_str()),
        )?;
        Ok(CheckedMediaSend {
            request,
            primary_bytes: source.byte_length,
            hash,
        })
    }
}
