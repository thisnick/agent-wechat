//! Typed, privacy-safe diagnostics and reply-validation helpers for CDN downloads.
//!
//! Every field recorded on [`CdnDownloadFailure`] is a fixed cause, wire field
//! name, byte offset/length, boolean flag, or fixed numeric protocol control.
//! URLs, endpoints, keys, digests, unknown field names, and payload bytes are
//! never retained.
use super::*;

/// Fixed cause for a CDN download failure, suitable for privacy-safe job diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CdnDownloadFailureCause {
    /// The CDN returned an empty HTTP 200 body after transport retries were exhausted.
    ReplyEmpty,
    /// The CDN returned an unparseable HTTP 200 body after transport retries were exhausted.
    ReplyUnreadable,
    /// The CDN reply body exceeded the maximum allowed size.
    ReplyTooLarge,
    /// A required CDN reply field was missing or malformed.
    ReplyFieldInvalid,
    /// The reply `seq` field did not match the requested sequence number.
    SequenceMismatch,
    /// The reply `rangestart` did not match the expected ciphertext offset.
    RangeStartMismatch,
    /// The reply payload `filedata` was empty.
    EmptyPayload,
    /// The reply `totalsize` was zero or exceeded the transfer ciphertext limit.
    TotalSizeOutOfRange,
    /// The reply `totalsize` disagreed with the expected ciphertext size.
    TotalSizeExpectedMismatch,
    /// The reply `totalsize` changed between ranges of the same transfer.
    TotalSizeChanged,
    /// The reply `rangeend` or `filedata` length was inconsistent with the requested range or total size.
    RangeBoundsInconsistent,
    /// A strict transfer returned fewer bytes than the requested chunk size before EOF.
    ShortStrictChunk,
    /// A server-selected video reply omitted or returned a malformed `rawfilemd5`.
    MissingResponseDigest,
    /// A server-selected video reply reported an invalid or changing `rawfilesize`.
    VideoResponseSizeInvalid,
    /// Whether the CDN served a server-selected video representation changed mid-transfer.
    VideoSelectionChanged,
    /// The server-reported `rawfilemd5` changed between ranges of the same transfer.
    ResponseDigestChanged,
    /// A non-zero `substituteftype` or `rsppicformat` changed between ranges of the same transfer.
    RepresentationFieldChanged,
    /// A server-selected video reply carried an unknown field or unsupported control/representation value.
    UnsupportedVideoControl,
    /// Decrypted plaintext exceeded the transfer plaintext limit.
    PlaintextLimitExceeded,
    /// The transfer ended before reaching the reported ciphertext total or had invalid ciphertext framing.
    TransferIncomplete,
}

impl CdnDownloadFailureCause {
    /// Fixed snake_case name, as recorded in job diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReplyEmpty => "reply_empty",
            Self::ReplyUnreadable => "reply_unreadable",
            Self::ReplyTooLarge => "reply_too_large",
            Self::ReplyFieldInvalid => "reply_field_invalid",
            Self::SequenceMismatch => "sequence_mismatch",
            Self::RangeStartMismatch => "range_start_mismatch",
            Self::EmptyPayload => "empty_payload",
            Self::TotalSizeOutOfRange => "total_size_out_of_range",
            Self::TotalSizeExpectedMismatch => "total_size_expected_mismatch",
            Self::TotalSizeChanged => "total_size_changed",
            Self::RangeBoundsInconsistent => "range_bounds_inconsistent",
            Self::ShortStrictChunk => "short_strict_chunk",
            Self::MissingResponseDigest => "missing_response_digest",
            Self::VideoResponseSizeInvalid => "video_response_size_invalid",
            Self::VideoSelectionChanged => "video_selection_changed",
            Self::ResponseDigestChanged => "response_digest_changed",
            Self::RepresentationFieldChanged => "representation_field_changed",
            Self::UnsupportedVideoControl => "unsupported_video_control",
            Self::PlaintextLimitExceeded => "plaintext_limit_exceeded",
            Self::TransferIncomplete => "transfer_incomplete",
        }
    }
}

/// Where a CDN download stopped and why. Holds only fixed numeric controls,
/// byte offsets/lengths, and boolean flags: no URLs, keys, digests, or payload bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CdnDownloadFailure {
    /// Why the download stopped.
    pub cause: CdnDownloadFailureCause,
    /// Fixed wire field name involved, when the failure is tied to one known field.
    pub field: Option<&'static str>,
    /// Ciphertext byte offset expected for the failing range (`0` on the first chunk).
    pub position: u64,
    /// Previously established ciphertext `totalsize`, when known before this range.
    pub established_total: Option<u64>,
    /// Requested inclusive `rangeend` for this range, when applicable.
    pub requested_end: Option<u64>,
    /// Reply `rangestart`, when parsed.
    pub reply_start: Option<u64>,
    /// Reply `rangeend`, when parsed.
    pub reply_end: Option<u64>,
    /// Reply `totalsize`, when parsed.
    pub reply_total: Option<u64>,
    /// Reply `filedata` byte length, when present.
    pub payload_bytes: Option<u64>,
    /// Whether earlier ranges established a server-selected video response.
    pub established_server_selected: Option<bool>,
    /// Whether the failing range satisfied the server-selected video predicate.
    pub reply_server_selected: Option<bool>,
    /// Fixed `istrans` value from the failing reply, when parsed.
    pub istrans: Option<i64>,
    /// Fixed `videoformat` value from the failing reply, when parsed.
    pub videoformat: Option<i64>,
    /// Fixed `substituteftype` value from the failing reply, when parsed.
    pub substituteftype: Option<i64>,
    /// Fixed `rsppicformat` value from the failing reply, when parsed.
    pub rsppicformat: Option<i64>,
    /// Fixed `ver` value from the failing reply, when parsed.
    pub ver: Option<i64>,
    /// Whether `rawfilemd5` was present as a valid 32-hex digest on the failing reply.
    pub has_response_digest: Option<bool>,
    /// Fixed numeric value of the failing control or field, when applicable.
    pub actual: Option<i64>,
}

impl CdnDownloadFailure {
    /// Find this failure anywhere in an error and its causes.
    pub fn find(error: &anyhow::Error) -> Option<&Self> {
        crate::errors::find(error)
    }

    pub(super) fn minimal(
        cause: CdnDownloadFailureCause,
        position: u64,
        established_total: Option<u64>,
        requested_end: Option<u64>,
    ) -> Self {
        Self {
            cause,
            field: None,
            position,
            established_total,
            requested_end,
            reply_start: None,
            reply_end: None,
            reply_total: None,
            payload_bytes: None,
            established_server_selected: None,
            reply_server_selected: None,
            istrans: None,
            videoformat: None,
            substituteftype: None,
            rsppicformat: None,
            ver: None,
            has_response_digest: None,
            actual: None,
        }
    }

    pub(super) fn with_field(mut self, field: &'static str) -> Self {
        self.field = Some(field);
        self
    }

    pub(super) fn with_actual(mut self, actual: Option<i64>) -> Self {
        self.actual = actual;
        self
    }

    pub(super) fn with_reply_selected(mut self, selected: bool) -> Self {
        self.reply_server_selected = Some(selected);
        self
    }
}

impl fmt::Display for CdnDownloadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use CdnDownloadFailureCause as Cause;
        f.write_str(match self.cause {
            Cause::ReplyEmpty => "Empty CDN reply",
            Cause::ReplyUnreadable => "Unreadable CDN reply",
            Cause::ReplyTooLarge => "CDN reply exceeds limit",
            Cause::ReplyFieldInvalid => "Invalid CDN reply field",
            Cause::SequenceMismatch => "CDN download reply sequence mismatch",
            Cause::RangeStartMismatch
            | Cause::EmptyPayload
            | Cause::TotalSizeOutOfRange
            | Cause::TotalSizeExpectedMismatch
            | Cause::TotalSizeChanged
            | Cause::RangeBoundsInconsistent
            | Cause::ShortStrictChunk => "Inconsistent CDN range response",
            Cause::MissingResponseDigest => "media_integrity_failed",
            Cause::VideoResponseSizeInvalid => "Invalid video response size",
            Cause::VideoSelectionChanged
            | Cause::ResponseDigestChanged
            | Cause::RepresentationFieldChanged => "CDN representation changed during transfer",
            Cause::UnsupportedVideoControl => "Unsupported server_selected-video control",
            Cause::PlaintextLimitExceeded => "Decoded CDN body too large",
            Cause::TransferIncomplete => "CDN transfer did not finish within bound",
        })
    }
}

impl std::error::Error for CdnDownloadFailure {}

/// Returns true when the error chain contains an empty or unparseable HTTP 200
/// CDN reply that exhausted transport retries.
pub fn is_unreadable_cdn_reply(error: &anyhow::Error) -> bool {
    crate::errors::find::<UnreadableCdnReply>(error).is_some()
}

/// Attach a [`CdnDownloadFailure`] when a CDN download HTTP attempt failed with
/// an exhausted unreadable/empty reply or an oversized reply body.
pub(super) fn wrap_download_post_error(
    error: anyhow::Error,
    position: usize,
    established_total: usize,
    requested_end: usize,
    established_server_selected: Option<bool>,
) -> anyhow::Error {
    if CdnDownloadFailure::find(&error).is_some() {
        return error;
    }
    let total = (established_total > 0).then_some(established_total as u64);
    let cause = if let Some(unreadable) = crate::errors::find::<UnreadableCdnReply>(&error) {
        if unreadable.empty {
            CdnDownloadFailureCause::ReplyEmpty
        } else {
            CdnDownloadFailureCause::ReplyUnreadable
        }
    } else if crate::errors::find::<CdnReplyTooLarge>(&error).is_some()
        || find_transport_error(&error) == Some(TransportError::ResponseTooLarge)
    {
        CdnDownloadFailureCause::ReplyTooLarge
    } else {
        return error;
    };
    let mut failure =
        CdnDownloadFailure::minimal(cause, position as u64, total, Some(requested_end as u64));
    failure.established_server_selected = established_server_selected;
    error.context(failure)
}

pub(super) struct VerifiedVideoReply {
    pub(super) server_selected: bool,
    pub(super) may_select_next: bool,
    pub(super) response_md5: Option<String>,
    pub(super) response_bytes: Option<u64>,
}

pub(super) struct VerifiedRepresentation {
    pub(super) substituted_filetype: Option<u32>,
    pub(super) picture_format: Option<u32>,
}

/// Whether `descriptor` is an eligible small, non-strict normal video whose CDN
/// transfer may alternate `istrans=12` and `istrans=13` on `substituteftype=9`.
/// Strict originals and large (> 25 MiB) transfers keep their stricter checks.
pub(super) fn allows_normal_type9_selection(
    descriptor: &MediaDescriptor,
    strict_transfer: bool,
) -> bool {
    descriptor.quality == MediaQuality::Video
        && !strict_transfer
        && !descriptor.strict_size
        && descriptor.expected_bytes.is_none_or(|size| size > 0)
        && descriptor
            .expected_md5
            .as_ref()
            .is_none_or(|hash| hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether `reply` carries a verified server-selected video representation
/// marker (`istrans=13|999`, or `istrans=12` with explicit `substituteftype=9`
/// on eligible small non-strict normal videos), alongside `videoformat=1` and
/// `ver=0`. Shared between sequential downloads and HTTP range streaming.
pub(super) fn is_server_selected_video_reply(
    descriptor: &MediaDescriptor,
    strict_transfer: bool,
    reply: &CdnFields,
) -> bool {
    if descriptor.quality != MediaQuality::Video || descriptor.strict_size {
        return false;
    }
    let selected_control = match integer(reply, "istrans").ok() {
        Some(13 | 999) => true,
        Some(12) => {
            allows_normal_type9_selection(descriptor, strict_transfer)
                && integer(reply, "substituteftype").ok() == Some(9)
        }
        _ => false,
    };
    selected_control
        && integer(reply, "videoformat").ok() == Some(1)
        && integer(reply, "ver").ok() == Some(0)
}

pub(super) fn parse_response_digest(reply: &CdnFields) -> Option<String> {
    reply
        .get("rawfilemd5")
        .and_then(|v| std::str::from_utf8(v).ok())
        .filter(|v| v.len() == 32 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|v| v.to_ascii_lowercase())
}

impl<'a> DownloadState<'a> {
    pub(super) fn failure_from_reply(
        &self,
        cause: CdnDownloadFailureCause,
        requested_end: usize,
        reply: &CdnFields,
    ) -> CdnDownloadFailure {
        let mut failure = CdnDownloadFailure::minimal(
            cause,
            self.position as u64,
            (self.total > 0).then_some(self.total as u64),
            Some(requested_end as u64),
        );
        failure.reply_start = integer(reply, "rangestart")
            .ok()
            .and_then(|v| u64::try_from(v).ok());
        failure.reply_end = integer(reply, "rangeend")
            .ok()
            .and_then(|v| u64::try_from(v).ok());
        failure.reply_total = integer(reply, "totalsize")
            .ok()
            .and_then(|v| u64::try_from(v).ok());
        failure.payload_bytes = reply.get("filedata").map(|v| v.len() as u64);
        failure.established_server_selected = self.video_selected_response;
        failure.istrans = integer(reply, "istrans").ok();
        failure.videoformat = integer(reply, "videoformat").ok();
        failure.substituteftype = integer(reply, "substituteftype").ok();
        failure.rsppicformat = integer(reply, "rsppicformat").ok();
        failure.ver = integer(reply, "ver").ok();
        if self.descriptor.quality == MediaQuality::Video || reply.contains_key("rawfilemd5") {
            failure.has_response_digest = Some(parse_response_digest(reply).is_some());
        }
        failure
    }

    pub(super) fn failure_at_finalize(&self, cause: CdnDownloadFailureCause) -> CdnDownloadFailure {
        let mut failure = CdnDownloadFailure::minimal(
            cause,
            self.position as u64,
            (self.total > 0).then_some(self.total as u64),
            None,
        );
        failure.established_server_selected = self.video_selected_response;
        failure
    }

    pub(super) fn parse_reply_i64(
        &self,
        reply: &CdnFields,
        field: &'static str,
        requested_end: usize,
    ) -> Result<i64> {
        self.parse_reply_i64_with_selected(reply, field, requested_end, None)
    }

    fn parse_reply_i64_with_selected(
        &self,
        reply: &CdnFields,
        field: &'static str,
        requested_end: usize,
        reply_server_selected: Option<bool>,
    ) -> Result<i64> {
        integer(reply, field).map_err(|error| {
            let mut f = self
                .failure_from_reply(
                    CdnDownloadFailureCause::ReplyFieldInvalid,
                    requested_end,
                    reply,
                )
                .with_field(field);
            if let Some(selected) = reply_server_selected {
                f.reply_server_selected = Some(selected);
            }
            error.context(f)
        })
    }

    pub(super) fn parse_reply_usize(
        &self,
        reply: &CdnFields,
        field: &'static str,
        requested_end: usize,
    ) -> Result<usize> {
        let raw = self.parse_reply_i64(reply, field, requested_end)?;
        usize::try_from(raw).map_err(|error| {
            anyhow::Error::new(error).context(
                self.failure_from_reply(
                    CdnDownloadFailureCause::ReplyFieldInvalid,
                    requested_end,
                    reply,
                )
                .with_field(field)
                .with_actual(Some(raw)),
            )
        })
    }

    /// An unmarked range 0 of a forwarded normal video (`expected_md5` absent)
    /// may provisionally precede a type-9 server-selected range 1 only when
    /// range 0 is a full chunk with valid `ver=0`, no conflicting selection
    /// markers, and clean video controls. Any digest or size present on range 0
    /// still binds later ranges.
    fn provisional_video_range(
        &self,
        reply: &CdnFields,
        requested_end: usize,
        digest: Option<&str>,
    ) -> Option<Option<u64>> {
        let marker = |key, allowed: &[i64]| {
            !reply.contains_key(key) || integer(reply, key).is_ok_and(|v| allowed.contains(&v))
        };
        if self.position != 0
            || self.descriptor.expected_md5.is_some()
            || !allows_normal_type9_selection(self.descriptor, self.strict_transfer)
            || reply.get("filedata")?.len() != self.chunk_bytes
            || integer(reply, "ver").ok()? != 0
            || !marker("istrans", &[0])
            || !marker("videoformat", &[0, 1])
            || !marker("substituteftype", &[0, 9])
            || (reply.contains_key("rawfilemd5") && digest.is_none())
        {
            return None;
        }
        self.validate_video_controls(reply, requested_end).ok()
    }

    pub(super) fn validate_video_selection_reply(
        &self,
        reply: &CdnFields,
        requested_end: usize,
    ) -> Result<VerifiedVideoReply> {
        let response_digest = parse_response_digest(reply);
        let server_selected =
            is_server_selected_video_reply(self.descriptor, self.strict_transfer, reply);
        let late_selection = self.first_range_allows_selection
            && self.position == self.chunk_bytes
            && server_selected
            && integer(reply, "substituteftype").ok() == Some(9);
        if self.descriptor.quality == MediaQuality::Video
            && !late_selection
            && self
                .video_selected_response
                .is_some_and(|prev| prev != server_selected)
        {
            return Err(self
                .failure_from_reply(
                    CdnDownloadFailureCause::VideoSelectionChanged,
                    requested_end,
                    reply,
                )
                .with_reply_selected(server_selected)
                .into());
        }
        let (may_select_next, response_bytes) = if server_selected {
            if response_digest.is_none() {
                return Err(self
                    .failure_from_reply(
                        CdnDownloadFailureCause::MissingResponseDigest,
                        requested_end,
                        reply,
                    )
                    .with_field("rawfilemd5")
                    .with_reply_selected(true)
                    .into());
            }
            (false, self.validate_video_controls(reply, requested_end)?)
        } else if let Some(size) =
            self.provisional_video_range(reply, requested_end, response_digest.as_deref())
        {
            (true, size)
        } else {
            (false, None)
        };
        let mut response_md5 = None;
        if self.descriptor.quality == MediaQuality::Video {
            if let Some(value) = response_digest {
                if self
                    .video_response_md5
                    .as_ref()
                    .is_some_and(|v| v != &value)
                {
                    return Err(self
                        .failure_from_reply(
                            CdnDownloadFailureCause::ResponseDigestChanged,
                            requested_end,
                            reply,
                        )
                        .with_field("rawfilemd5")
                        .with_reply_selected(server_selected)
                        .into());
                }
                response_md5 = Some(value);
            }
        }
        Ok(VerifiedVideoReply {
            server_selected,
            may_select_next,
            response_md5,
            response_bytes,
        })
    }

    fn validate_video_controls(
        &self,
        reply: &CdnFields,
        requested_end: usize,
    ) -> Result<Option<u64>> {
        if validate_large_video_reply_fields(reply).is_err() {
            return Err(self
                .failure_from_reply(
                    CdnDownloadFailureCause::UnsupportedVideoControl,
                    requested_end,
                    reply,
                )
                .with_reply_selected(true)
                .into());
        }
        let mut response_bytes = None;
        if reply.contains_key("rawfilesize") {
            let raw = self.parse_reply_i64_with_selected(
                reply,
                "rawfilesize",
                requested_end,
                Some(true),
            )?;
            let size = u64::try_from(raw).ok();
            let valid = size.is_some_and(|s| {
                s > 0
                    && s <= self.plaintext_limit as u64
                    && self
                        .video_response_bytes
                        .is_none_or(|previous| previous == s)
            });
            if !valid {
                return Err(self
                    .failure_from_reply(
                        CdnDownloadFailureCause::VideoResponseSizeInvalid,
                        requested_end,
                        reply,
                    )
                    .with_field("rawfilesize")
                    .with_reply_selected(true)
                    .with_actual(Some(raw))
                    .into());
            }
            response_bytes = size;
        }
        for key in [
            "retrysec",
            "isretry",
            "isoverload",
            "isgetcdn",
            "backsrcnum",
            "rsppicformat",
        ] {
            if reply.contains_key(key) {
                let value =
                    self.parse_reply_i64_with_selected(reply, key, requested_end, Some(true))?;
                let allowed = value == 0 || (key == "backsrcnum" && matches!(value, 0..=2));
                if !allowed {
                    return Err(self
                        .failure_from_reply(
                            CdnDownloadFailureCause::UnsupportedVideoControl,
                            requested_end,
                            reply,
                        )
                        .with_field(key)
                        .with_reply_selected(true)
                        .with_actual(Some(value))
                        .into());
                }
            }
        }
        if reply.contains_key("substituteftype") {
            let value = self.parse_reply_i64_with_selected(
                reply,
                "substituteftype",
                requested_end,
                Some(true),
            )?;
            if !matches!(value, 0 | 4 | 9) {
                return Err(self
                    .failure_from_reply(
                        CdnDownloadFailureCause::UnsupportedVideoControl,
                        requested_end,
                        reply,
                    )
                    .with_field("substituteftype")
                    .with_reply_selected(true)
                    .with_actual(Some(value))
                    .into());
            }
        }
        Ok(response_bytes)
    }

    pub(super) fn validate_range_reply<'r>(
        &self,
        reply: &'r CdnFields,
        requested_end: usize,
        server_selected: bool,
    ) -> Result<(usize, &'r [u8])> {
        let start = self.parse_reply_usize(reply, "rangestart", requested_end)?;
        let end = self.parse_reply_usize(reply, "rangeend", requested_end)?;
        let size = self.parse_reply_usize(reply, "totalsize", requested_end)?;
        let Some(data) = reply.get("filedata") else {
            return Err(self
                .failure_from_reply(
                    CdnDownloadFailureCause::ReplyFieldInvalid,
                    requested_end,
                    reply,
                )
                .with_field("filedata")
                .into());
        };
        let fail = |cause: CdnDownloadFailureCause| -> anyhow::Error {
            let mut f = self.failure_from_reply(cause, requested_end, reply);
            if self.descriptor.quality == MediaQuality::Video {
                f.reply_server_selected = Some(server_selected);
            }
            f.into()
        };
        if start != self.position {
            return Err(fail(CdnDownloadFailureCause::RangeStartMismatch));
        }
        if data.is_empty() {
            return Err(fail(CdnDownloadFailureCause::EmptyPayload));
        }
        if size == 0 || size > self.ciphertext_limit {
            return Err(fail(CdnDownloadFailureCause::TotalSizeOutOfRange));
        }
        if !server_selected && self.expected_ciphertext.is_some_and(|e| e != size) {
            return Err(fail(CdnDownloadFailureCause::TotalSizeExpectedMismatch));
        }
        if self.total != 0 && self.total != size {
            return Err(fail(CdnDownloadFailureCause::TotalSizeChanged));
        }
        if size < self.position
            || data.len() > size - self.position
            || end > requested_end
            || end != start + data.len() - 1
        {
            return Err(fail(CdnDownloadFailureCause::RangeBoundsInconsistent));
        }
        if self.strict_transfer
            && !server_selected
            && data.len() != (size - self.position).min(self.chunk_bytes)
        {
            return Err(fail(CdnDownloadFailureCause::ShortStrictChunk));
        }
        Ok((size, data.as_slice()))
    }

    pub(super) fn validate_representation_fields(
        &self,
        reply: &CdnFields,
        requested_end: usize,
        server_selected: bool,
    ) -> Result<VerifiedRepresentation> {
        let mut next_sub = self.substituted_filetype;
        let mut next_pic = self.picture_format;
        if self.large {
            return Ok(VerifiedRepresentation {
                substituted_filetype: next_sub,
                picture_format: next_pic,
            });
        }
        // `0` is WeChat CDN's wire sentinel for "unset / no substitution"
        // (matching `cdn_range.rs`). Ignore `0` so ranges that omit or zero
        // these optional markers do not conflict with earlier non-zero values,
        // while still rejecting any conflict between distinct non-zero values.
        let reply_selected =
            (self.descriptor.quality == MediaQuality::Video).then_some(server_selected);
        for key in ["substituteftype", "rsppicformat"] {
            if !reply.contains_key(key) {
                continue;
            }
            let raw =
                self.parse_reply_i64_with_selected(reply, key, requested_end, reply_selected)?;
            let value = u32::try_from(raw).map_err(|error| {
                let mut f = self
                    .failure_from_reply(
                        CdnDownloadFailureCause::ReplyFieldInvalid,
                        requested_end,
                        reply,
                    )
                    .with_field(key)
                    .with_actual(Some(raw));
                if let Some(selected) = reply_selected {
                    f.reply_server_selected = Some(selected);
                }
                anyhow::Error::new(error).context(f)
            })?;
            if value == 0 {
                continue;
            }
            let previous = match key {
                "substituteftype" => next_sub,
                _ => next_pic,
            };
            if previous.is_some_and(|prev| prev != value) {
                let mut f = self
                    .failure_from_reply(
                        CdnDownloadFailureCause::RepresentationFieldChanged,
                        requested_end,
                        reply,
                    )
                    .with_field(key)
                    .with_actual(Some(raw));
                if let Some(selected) = reply_selected {
                    f.reply_server_selected = Some(selected);
                }
                return Err(f.into());
            }
            match key {
                "substituteftype" => next_sub = Some(value),
                _ => next_pic = Some(value),
            }
        }
        Ok(VerifiedRepresentation {
            substituted_filetype: next_sub,
            picture_format: next_pic,
        })
    }
}
