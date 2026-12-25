/** Translated user-facing error from an Official Account mutation operation. */
export class OfficialAccountActionError extends Error {
  readonly operationState?: string;

  constructor(message: string, operationState?: string) {
    super(message);
    this.name = "OfficialAccountActionError";
    this.operationState = operationState;
  }
}

/**
 * Only clear a retained follow idempotency key after a definitive terminal
 * rejection (`failed` or `cancelled`); keep the same key after timeouts,
 * dropped responses, and `needs_review` so retries inspect rather than duplicate.
 */
export function shouldResetFollowAttemptKey(error: unknown): boolean {
  return error instanceof OfficialAccountActionError && (error.operationState === "failed" || error.operationState === "cancelled");
}
