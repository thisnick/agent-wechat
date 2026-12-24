import { NativeApiError } from "@agent-wechat/shared";

/**
 * Quote-target admission refusal codes shared by text and media sends (from `quote_target` and
 * `resolve_media_quote` in `wechat-core/src/quote_send.rs`). Excludes item-kind errors
 * (`unsupported_quote_send_kind`) and text-only codes (`invalid_quote_request`,
 * `quote_sender_unavailable`).
 */
export const MEDIA_QUOTE_REFUSAL_CODES = [
  "invalid_quote_reference",
  "invalid_quote_partial_text",
  "quote_partial_text_ambiguous",
  "quote_partial_text_not_found",
  "quote_partial_text_unsupported",
  "unsupported_quote_type",
  "quote_target_unavailable",
  "quote_target_mismatch",
  "quote_target_ambiguous",
  "quote_content_unavailable",
  "message_recalled",
] as const;

const MEDIA_QUOTE_REFUSAL_CODE_SET: ReadonlySet<string> = new Set(MEDIA_QUOTE_REFUSAL_CODES);

/** True when a hub admission refusal code indicates the quoted target itself cannot be quoted. */
export function isMediaQuoteRefusalCode(code: string | undefined): boolean {
  return typeof code === "string" && MEDIA_QUOTE_REFUSAL_CODE_SET.has(code);
}

/**
 * True when an HTTP admission request failed definitively with a non-retryable 4xx
 * before creating a server-side job or operation (never 408/429 or idempotency/in-flight conflicts).
 */
export function isDefiniteAdmissionRefusal(error: unknown): boolean {
  return (
    error instanceof NativeApiError &&
    !error.retryable &&
    error.status >= 400 &&
    error.status < 500 &&
    error.status !== 408 &&
    error.status !== 429 &&
    error.code !== "idempotency_conflict" &&
    error.code !== "idempotency_key_expired" &&
    error.code !== "operation_in_progress"
  );
}

/**
 * Post-lookup quote-target refusal codes emitted only after the hub has checked the
 * idempotency key (`resolve_quote` / `resolve_media_quote`). Excludes `invalid_quote_reference`
 * and `invalid_quote_partial_text`, which `QuoteSendReference::validate` can return before lookup.
 */
export const POST_LOOKUP_MEDIA_QUOTE_REFUSAL_CODES = [
  "message_recalled",
  "quote_target_unavailable",
  "quote_target_mismatch",
  "quote_target_ambiguous",
  "quote_content_unavailable",
  "unsupported_quote_type",
  "quote_partial_text_ambiguous",
  "quote_partial_text_not_found",
  "quote_partial_text_unsupported",
] as const;

/**
 * Post-lookup text refusal codes emitted only after `send_by_key` in `queue_message_send`
 * (`resolve_quote` and `resolve_mentions`). Excludes every code the hub or middleware can
 * return before looking up the key (`auth_required`, 401, 403 `forbidden`, `account_not_found`,
 * profile/identity/key errors, static request validation, etc.).
 */
export const POST_LOOKUP_TEXT_RETRY_REFUSAL_CODES = [
  ...POST_LOOKUP_MEDIA_QUOTE_REFUSAL_CODES,
  "quote_sender_unavailable",
  "invalid_quote_request",
  "mention_all_forbidden",
  "mention_all_permission_unavailable",
  "mention_group_membership_unavailable",
  "mention_member_unavailable",
  "invalid_mention_text",
] as const;

const POST_LOOKUP_MEDIA_QUOTE_REFUSAL_SET: ReadonlySet<string> = new Set(POST_LOOKUP_MEDIA_QUOTE_REFUSAL_CODES);
const POST_LOOKUP_TEXT_RETRY_REFUSAL_SET: ReadonlySet<string> = new Set(POST_LOOKUP_TEXT_RETRY_REFUSAL_CODES);

/**
 * True when a same-key Retry failed with a non-retryable 4xx code that the hub can emit
 * only after looking up the idempotency key and confirming no prior send exists.
 *
 * Any error that can occur before key lookup stays uncertain on Retry so a delayed first
 * request that already landed is never mislabeled as failed and uploads stay reusable.
 */
export function isDefiniteRetrySubmissionRefusal(error: unknown, kind: "text" | "media"): boolean {
  if (!isDefiniteAdmissionRefusal(error) || !(error instanceof NativeApiError)) return false;
  return kind === "media" ? POST_LOOKUP_MEDIA_QUOTE_REFUSAL_SET.has(error.code) : POST_LOOKUP_TEXT_RETRY_REFUSAL_SET.has(error.code);
}

/** True when `sendByKey` confirmed the hub has no live or retired record for this key. */
export function isUnreceivedSendNotFound(error: unknown): boolean {
  return error instanceof NativeApiError && error.status === 404 && error.code === "not_found";
}

/** True when resubmitting a media/batch send failed because an uploaded `sourceId` is gone. */
export function isUploadedSourceMissing(error: unknown): boolean {
  return error instanceof NativeApiError && error.status === 404 && error.code === "not_found";
}
