//! Automatic continuation of interrupted large-file uploads.
//!
//! When a reservation-backed file send stops during `uploading` (after its
//! reservation receipt is persisted and before `submitting` is persisted), no
//! final file message was submitted. Both graceful shutdown and crash recovery
//! may re-queue that job to finish using its saved reservation, bounded by the
//! existing 3-attempt cap, the 3-hour continuation window, and unchanged
//! prepared source bytes.
use super::*;
use wechat_error::codes;
use wechat_store::{JobKind, JobPhase, JobState, PauseOnStop};

/// Official recipients switch an unfinished upload notice to "interrupted"
/// after 3 hours; automatic continuation stops at the same age.
pub(super) const FILE_UPLOAD_CONTINUE_WINDOW_SECONDS: i64 = 3 * 60 * 60;
/// Small backward-clock allowance matching `recall_window`.
const CLOCK_TOLERANCE_SECONDS: i64 = 10;

pub(super) enum ReservedFileContinue {
    /// Not a continuable reserved file upload; fall back to existing handling.
    NotApplicable,
    /// Verified fresh reserved file upload whose final submission never started.
    Eligible,
    /// Reserved file upload that cannot safely continue; settle to `needs_review`.
    NeedsReview(wechat_error::ErrorCode),
}

pub(super) fn is_reserved_file_plan(plan: &SendPlan) -> bool {
    plan.request.kind == MediaKind::File
        && plan.reservation.is_some()
        && plan.reuse_completed_upload.is_none()
}

fn has_valid_reserved_file_plan(plan: &SendPlan) -> bool {
    is_reserved_file_plan(plan)
        && plan
            .reservation
            .as_ref()
            .is_some_and(|reservation| reservation.validate().is_ok())
        && plan
            .file_upload_progress_id
            .as_deref()
            .is_some_and(|value| !value.is_empty())
}

fn check_reservation_age(
    now: i64,
    created_at: u32,
) -> std::result::Result<(), wechat_error::ErrorCode> {
    let reserved_at = i64::from(created_at);
    if reserved_at == 0
        || now < reserved_at.saturating_sub(CLOCK_TOLERANCE_SECONDS)
        || now >= reserved_at.saturating_add(FILE_UPLOAD_CONTINUE_WINDOW_SECONDS)
    {
        return Err(codes::FILE_UPLOAD_CONTINUE_EXPIRED);
    }
    Ok(())
}

fn map_source_open_error(error: &anyhow::Error) -> Option<wechat_error::ErrorCode> {
    if codes::MEDIA_STORAGE_UNSAFE.is_in(error) {
        return None;
    }
    if codes::MEDIA_SOURCE_MISSING.is_in(error) || codes::MEDIA_NOT_CACHED.is_in(error) {
        return Some(codes::MEDIA_SOURCE_MISSING);
    }
    if codes::MEDIA_SOURCE_CHANGED.is_in(error) {
        return Some(codes::MEDIA_SOURCE_CHANGED);
    }
    if codes::SOURCE_INTEGRITY_FAILED.is_in(error) {
        return Some(codes::SOURCE_INTEGRITY_FAILED);
    }
    for cause in error.chain() {
        if cause
            .downcast_ref::<wechat_store::vault::VaultIntegrityError>()
            .is_some()
        {
            return Some(codes::SOURCE_INTEGRITY_FAILED);
        }
        if let Some(io_err) = cause.downcast_ref::<std::io::Error>() {
            if io_err.kind() == std::io::ErrorKind::NotFound {
                return Some(codes::MEDIA_SOURCE_MISSING);
            }
        }
    }
    None
}

impl Core {
    fn open_send_plan(&self, account: &str, row: &MediaJobRecord) -> Option<SendPlan> {
        let plain = self
            .vault
            .open_record(account, &format!("media-job:{}", row.id), &row.payload)
            .ok()?;
        serde_json::from_slice(&plain).ok()
    }

    pub(super) fn send_plan_has_reservation(&self, account: &str, row: &MediaJobRecord) -> bool {
        self.open_send_plan(account, row)
            .is_some_and(|plan| plan.request.kind == MediaKind::File && plan.reservation.is_some())
    }

    pub(super) fn is_retryable_reserved_uploading_failure(
        &self,
        account: &str,
        row: &MediaJobRecord,
        code: &str,
    ) -> bool {
        code == codes::MEDIA_STORAGE_FULL.as_str()
            && JobKind::of(&row.kind) == Some(JobKind::Send)
            && JobPhase::of(&row.phase) == Some(JobPhase::Uploading)
            && no_final_media_submission(row)
            && self
                .open_send_plan(account, row)
                .is_some_and(|plan| has_valid_reserved_file_plan(&plan))
    }

    pub(super) fn retry_reserved_or_ordinary_media_job(
        &self,
        account: &str,
        id: &str,
    ) -> Result<MediaJobRecord> {
        let row = self.store.media_job(account, id)?;
        if row.retryable
            && JobState::of(&row.state) == Some(JobState::Failed)
            && JobKind::of(&row.kind) == Some(JobKind::Send)
            && JobPhase::of(&row.phase) == Some(JobPhase::Uploading)
            && row.attempts < 3
            && no_final_media_submission(&row)
            && self
                .open_send_plan(account, &row)
                .is_some_and(|plan| has_valid_reserved_file_plan(&plan))
        {
            return self.store.retry_reserved_uploading_media_job(account, id);
        }
        self.store.retry_media_job(account, id)
    }

    pub(super) fn is_reserved_readback_uncertain(
        &self,
        account: &str,
        row: &MediaJobRecord,
        code: &str,
    ) -> bool {
        JobKind::of(&row.kind) == Some(JobKind::Send)
            && JobPhase::of(&row.phase) == Some(JobPhase::Readback)
            && (code == codes::MEDIA_SOURCE_MISSING.as_str()
                || code == codes::MEDIA_SOURCE_CHANGED.as_str()
                || code == codes::SOURCE_INTEGRITY_FAILED.as_str()
                || code == codes::MEDIA_STORAGE_UNSAFE.as_str()
                || code == codes::MEDIA_WORKER_STOPPING.as_str()
                || code == codes::AUTH_REQUIRED.as_str()
                || code == codes::MEDIA_CANCELLED.as_str())
            && self.send_plan_has_reservation(account, row)
    }

    fn check_reserved_file_source_binding(
        &self,
        account: &str,
        id: &str,
        plan: &SendPlan,
        source: &OwnedMediaSource,
    ) -> std::result::Result<(), wechat_error::ErrorCode> {
        let Ok(source_len) = usize::try_from(source.byte_length) else {
            return Err(codes::MEDIA_SOURCE_CHANGED);
        };
        if source_len <= MAX_ORDINARY_SOURCE_BYTES {
            return Err(codes::MEDIA_SOURCE_CHANGED);
        }
        // Quoted sends strip `request.quote` into `plan.media_quote` via
        // `request.sealed()` after admission, so only unquoted sends can
        // recompute the admission `request_hash`. For both, the encrypted
        // source file is AEAD-bound to `source:{id}` and checked against
        // `source.byte_length` and `source.sha256` in `source_file`.
        if plan.media_quote.is_none() {
            let Ok(expected_hash) = media_request_hash(
                &plan.request,
                &source.sha256,
                None,
                None,
                Some(&source.name),
            ) else {
                return Err(codes::MEDIA_SOURCE_CHANGED);
            };
            let Ok(stored_hash) = self.store.media_job_request_hash(account, id) else {
                return Err(codes::FILE_RESERVATION_NEEDS_REVIEW);
            };
            if expected_hash != stored_hash {
                return Err(codes::MEDIA_SOURCE_CHANGED);
            }
        }
        Ok(())
    }

    /// Fast metadata-and-handle check safe for shutdown and startup paths:
    /// verifies reservation validity, 3-hour age limit, source presence, and
    /// request-hash binding without reading or hashing large file bytes.
    fn check_reserved_file_metadata(
        &self,
        account: &str,
        id: &str,
        row: &MediaJobRecord,
        plan: &SendPlan,
    ) -> ReservedFileContinue {
        if !is_reserved_file_plan(plan) {
            return ReservedFileContinue::NotApplicable;
        }
        if !no_final_media_submission(row) || !has_valid_reserved_file_plan(plan) {
            return ReservedFileContinue::NeedsReview(codes::FILE_RESERVATION_NEEDS_REVIEW);
        }
        if let Err(code) = check_reservation_age(self.now_unix(), plan.created_at) {
            return ReservedFileContinue::NeedsReview(code);
        }
        let source = match self
            .store
            .media_source_reader(account, &plan.request.source_id)
        {
            Ok((source, reader)) => {
                drop(reader);
                source
            }
            Err(error) => {
                return match map_source_open_error(&error) {
                    Some(code) => ReservedFileContinue::NeedsReview(code),
                    None if codes::MEDIA_STORAGE_UNSAFE.is_in(&error) => {
                        ReservedFileContinue::NeedsReview(codes::MEDIA_STORAGE_UNSAFE)
                    }
                    None => ReservedFileContinue::NeedsReview(codes::FILE_RESERVATION_NEEDS_REVIEW),
                };
            }
        };
        if let Err(code) = self.check_reserved_file_source_binding(account, id, plan, &source) {
            return ReservedFileContinue::NeedsReview(code);
        }
        ReservedFileContinue::Eligible
    }

    /// Guard checked at the start of `perform_media_send_guarded` before
    /// decrypting large files or opening network connections.
    pub(super) fn preflight_reserved_file_continue(
        &self,
        row: &MediaJobRecord,
        plan: &SendPlan,
    ) -> Result<()> {
        if !is_reserved_file_plan(plan) {
            return Ok(());
        }
        ensure!(
            matches!(
                JobPhase::of(&row.phase),
                Some(
                    JobPhase::Queued
                        | JobPhase::Preparing
                        | JobPhase::Uploading
                        | JobPhase::Readback
                )
            ) && no_final_media_submission(row)
                && has_valid_reserved_file_plan(plan),
            codes::FILE_RESERVATION_NEEDS_REVIEW
        );
        if row.error_code.as_deref() == Some(wechat_store::WORKER_INTERRUPTED_ERROR_CODE) {
            if let Err(code) = check_reservation_age(self.now_unix(), plan.created_at) {
                bail!(code);
            }
        }
        Ok(())
    }

    /// Open and cryptographically verify a send job's prepared source. For a
    /// reserved file continuation, maps known missing/corrupted source errors
    /// while preserving the original error chain, and leaves unrelated errors
    /// (such as a full disk while decrypting) untouched.
    pub(super) fn load_send_source_file(
        &self,
        account: &str,
        id: &str,
        plan: &SendPlan,
    ) -> Result<(OwnedMediaSource, PlainFile)> {
        let reserved = is_reserved_file_plan(plan);
        let (source, file) = match self.source_file(account, &plan.request.source_id) {
            Ok(pair) => pair,
            Err(error) if reserved => {
                return Err(match map_source_open_error(&error) {
                    Some(code) => error.context(code),
                    None if super::error_codes::is_storage_full_error(&error) => {
                        error.context(codes::MEDIA_STORAGE_FULL)
                    }
                    None => error,
                });
            }
            Err(error) => return Err(error),
        };
        if reserved {
            if let Err(code) = self.check_reserved_file_source_binding(account, id, plan, &source) {
                bail!(code);
            }
        }
        Ok((source, file))
    }

    /// Graceful-stop pause hook for `run_media_worker`. Allows a verified fresh
    /// reserved `File` send in `uploading` or `readback` to pause to `queued`
    /// while keeping all other `uploading`, `reserving`, and `submitting` jobs
    /// in `needs_review`.
    pub(super) fn pause_media_job_on_stop(&self, account: &str, id: &str) -> Result<PauseOnStop> {
        let row = self.store.media_job(account, id)?;
        let phase = JobPhase::of(&row.phase);
        if JobState::of(&row.state) == Some(JobState::Running)
            && JobKind::of(&row.kind) == Some(JobKind::Send)
            && matches!(phase, Some(JobPhase::Uploading | JobPhase::Readback))
        {
            if let Some(plan) = self.open_send_plan(account, &row) {
                if is_reserved_file_plan(&plan) {
                    if self.store.runtime(account, "logged-out")?.is_some()
                        || self.store.runtime(account, "account-state")?.is_none()
                    {
                        return Ok(PauseOnStop::Settle(codes::AUTH_REQUIRED));
                    }
                    if row.cancel_requested {
                        return Ok(PauseOnStop::Settle(codes::MEDIA_CANCELLED));
                    }
                    return match self.check_reserved_file_metadata(account, id, &row, &plan) {
                        ReservedFileContinue::Eligible => {
                            self.store.pause_reserved_file_send_on_stop(account, id)
                        }
                        ReservedFileContinue::NeedsReview(code) => Ok(PauseOnStop::Settle(code)),
                        ReservedFileContinue::NotApplicable => {
                            Ok(PauseOnStop::Settle(codes::MEDIA_WORKER_STOPPING))
                        }
                    };
                }
            }
        }
        self.store.pause_media_job_on_stop(account, id)
    }

    /// Start-up crash recovery for one account's media jobs.
    ///
    /// Queries only `state='running'` rows through `media_jobs_queue` without
    /// reading or hashing large source payloads. Verified fresh reserved `File`
    /// sends interrupted in `uploading` or `readback` (before `submitting` was
    /// durably saved) are re-queued under the existing attempt, cancel, and
    /// logout guards; all other interrupted sends fall through to
    /// `Store::recover_media_jobs`.
    pub(crate) fn recover_media_jobs(&self, account: &str) -> Result<usize> {
        let mut handled = 0;
        for row in self.store.running_continuable_send_jobs(account)? {
            let Some(plan) = self.open_send_plan(account, &row) else {
                continue;
            };
            let settled = if plan.request.kind == MediaKind::File
                && plan.reservation.is_some()
                && plan.reuse_completed_upload.is_some()
                && JobPhase::of(&row.phase) == Some(JobPhase::Readback)
            {
                let needs_review = (!no_final_media_submission(&row))
                    .then_some(codes::FILE_RESERVATION_NEEDS_REVIEW);
                self.store
                    .recover_reserved_file_send_job(account, &row.id, needs_review)?
            } else {
                match self.check_reserved_file_metadata(account, &row.id, &row, &plan) {
                    ReservedFileContinue::Eligible => self
                        .store
                        .recover_reserved_file_send_job(account, &row.id, None)?,
                    ReservedFileContinue::NeedsReview(code) => self
                        .store
                        .recover_reserved_file_send_job(account, &row.id, Some(code))?,
                    ReservedFileContinue::NotApplicable => false,
                }
            };
            if settled {
                handled += 1;
            }
        }
        Ok(handled + self.store.recover_media_jobs(account)?)
    }
}

#[cfg(test)]
#[path = "media_file_continue_edge_tests.rs"]
mod edge_tests;
#[cfg(test)]
#[path = "media_file_continue_tests.rs"]
mod tests;
