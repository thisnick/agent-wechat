import { NativeApiError } from "@agent-wechat/shared";

/**
 * True when an HTTP admission request failed definitively with a non-retryable 4xx
 * before creating a server-side job or operation (never 408/429 or in-flight key conflicts).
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
    error.code !== "operation_in_progress"
  );
}
