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

/** True when `sendByKey` confirmed the hub has no live or retired record for this key. */
export function isUnreceivedSendNotFound(error: unknown): boolean {
  return error instanceof NativeApiError && error.status === 404 && error.code === "not_found";
}

/** True when resubmitting a media/batch send failed because an uploaded `sourceId` is gone. */
export function isUploadedSourceMissing(error: unknown): boolean {
  return error instanceof NativeApiError && ((error.status === 404 && error.code === "not_found") || error.code === "media_source_missing");
}
