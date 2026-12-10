import { NativeApiError } from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { readableError } from "../session.ts";

/** Map a known Moments API error code (such as `NativeApiError.code` or `MomentCommentResult.code`) to localized text. */
export function momentCodeMessage(code: string | null | undefined): string | null {
  switch (code) {
    case "moment_not_found":
      return t("moments.errorNotFound");
    case "moment_media_unavailable":
    case "moments_media_source_invalid":
    case "moments_media_source_not_allowed":
      return t("moments.errorMediaUnavailable");
    case "moment_media_full_not_offered":
      return t("moments.errorMediaFullNotOffered");
    case "moments_media_certificate_mismatch":
      return t("moments.errorMediaCertificateMismatch");
    case "moments_media_download_failed":
    case "moments_media_key_missing":
      return t("moments.errorMediaDownloadFailed");
    case "moments_media_integrity_failed":
      return t("moments.errorMediaIntegrityFailed");
    case "moments_media_too_large":
      return t("moments.errorMediaTooLarge");
    case "moment_reply_not_allowed":
      return t("moments.errorReplyNotAllowed");
    case "moment_comment_not_found":
      return t("moments.errorCommentNotFound");
    case "moment_comment_not_own":
      return t("moments.errorCommentNotOwn");
    case "moment_comment_not_deletable":
      return t("moments.errorCommentNotDeletable");
    case "invalid_moments_request":
      return t("moments.errorInvalidRequest");
    case "moments_rejected":
      return t("moments.errorRejected");
    case "moments_reply_invalid":
      return t("moments.errorReplyInvalid");
    case "moments_request_failed":
      return t("moments.errorRequestFailed");
    case "submission_outcome_unknown":
      return t("moments.commentNeedsReviewDetail");
    default:
      return null;
  }
}

/** Map an unknown error thrown by a Moments API call to localized text without branching on error message text. */
export function momentErrorMessage(error: unknown): string {
  if (error instanceof NativeApiError) {
    return momentCodeMessage(error.code) ?? readableError(error);
  }
  return readableError(error);
}

/** Whether the error reports that a Moments post no longer exists (`moment_not_found`). */
export function isMomentNotFoundError(error: unknown): boolean {
  return error instanceof NativeApiError && error.code === "moment_not_found";
}

/** Whether the error reports a friend-only reply restriction (`moment_reply_not_allowed`). */
export function isMomentReplyNotAllowedError(error: unknown): boolean {
  return error instanceof NativeApiError && error.code === "moment_reply_not_allowed";
}

/** Whether a media error should offer a Retry action to the user. */
export function isRetryableMediaError(error: unknown): boolean {
  if (!(error instanceof NativeApiError)) return true;
  return error.code !== "moment_media_full_not_offered" && error.code !== "moment_not_found";
}
