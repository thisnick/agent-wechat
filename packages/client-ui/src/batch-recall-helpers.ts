import { NativeApiError, type NativeMessage, type NativeOperation, type RecallTarget } from "@agent-wechat/shared";
import { isDefiniteAdmissionRefusal } from "./admission-errors.ts";
import { t } from "./i18n.ts";
import { canRecall } from "./message-recall.ts";
import { readableError } from "./readable-error.ts";

export const MAX_BATCH_RECALL = 100;

export type BatchRecallAttempt = {
  key: string;
  operationIds?: string[];
};

export type BatchRecallItemState = "pending" | "succeeded" | "failed" | "expired" | "needs_review" | "not_submitted";

export type BatchRecallRowStatus = {
  messageId: string;
  serverId: string;
  state: BatchRecallItemState;
  operationId?: string;
  detail?: string;
};

/** Whether the current selection can be submitted for batch recall. */
export function canBatchRecallSelection(messages: readonly NativeMessage[]): boolean {
  return messages.length > 0 && messages.length <= MAX_BATCH_RECALL && messages.every(canRecall);
}

/** Concise hint explaining why batch recall is disabled for the current selection, or `null` when valid/empty. */
export function batchRecallDisabledReason(messages: readonly NativeMessage[]): string | null {
  if (messages.length === 0) return null;
  if (messages.length > MAX_BATCH_RECALL) return t("batchRecall.tooManySelected", { max: MAX_BATCH_RECALL });
  if (messages.some((m) => m.direction !== "outgoing")) return t("batchRecall.onlyOwnMessages");
  if (!messages.every(canRecall)) return t("batchRecall.someCannotRecall");
  return null;
}

/** Stable cache key for a batch recall attempt so retries reuse the same Idempotency-Key. */
export function batchRecallAttemptKey(accountId: string, threadId: string, targets: readonly RecallTarget[]): string {
  return JSON.stringify([accountId, threadId, targets.map((item) => `${item.messageId}:${item.serverId}`)]);
}

/** Human-readable recall window limit text matching `message-recall.ts`. */
export function formatRecallLimit(limit: unknown): string {
  if (limit === "within_2_minutes") return t("messageRecall.recallWithinTwoMinutes");
  if (limit === "within_3_hours") return t("messageRecall.recallFileWithinThreeHours");
  if (limit === "within_5_days") return t("messageRecall.recallStoppedUploadWithinFiveDays");
  return t("messageRecall.messageCanTRecalled");
}

/** Whether a terminal operation state has been reached. */
export function isRecallOperationEnded(operation: NativeOperation): boolean {
  return ["succeeded", "failed", "cancelled", "rejected", "needs_review", "expired"].includes(operation.state);
}

/** Map a `NativeOperation` from batch recall into a per-row status badge and detail text. */
export function classifyRecallOperation(messageId: string, serverId: string, operation: NativeOperation): BatchRecallRowStatus {
  const result = (operation.result ?? null) as Record<string, unknown> | null;
  if (operation.state === "succeeded") {
    return { messageId, serverId, operationId: operation.id, state: "succeeded" };
  }
  if (operation.state === "needs_review") {
    return {
      messageId,
      serverId,
      operationId: operation.id,
      state: "needs_review",
      detail: t("batchRecall.statusUncertainDetail"),
    };
  }
  if (isRecallOperationEnded(operation)) {
    if (result?.code === "recall_window_expired") {
      return {
        messageId,
        serverId,
        operationId: operation.id,
        state: "expired",
        detail: formatRecallLimit(result.reason),
      };
    }
    return {
      messageId,
      serverId,
      operationId: operation.id,
      state: "failed",
      detail: t("messageRecall.messageCouldnTRecalled"),
    };
  }
  return { messageId, serverId, operationId: operation.id, state: "pending" };
}

function isDefiniteBatchRecallRefusal(error: unknown): boolean {
  return isDefiniteAdmissionRefusal(error) || (error instanceof NativeApiError && error.code === "service_stopping");
}

/**
 * Only clear the saved idempotency key when the daemon definitively rejected the batch
 * before admitting any recalls (never on 408/429, idempotency/in-flight conflicts, other 5xx, or network uncertainty).
 */
export function shouldResetBatchRecallKey(error: unknown, submitted: boolean): boolean {
  if (submitted) return false;
  return isDefiniteBatchRecallRefusal(error);
}

/** Format a whole-batch pre-submission error into a clear user message plus any per-message expired map. */
export function parseBatchRecallError(error: unknown): {
  summary: string;
  expiredByMessageId: Map<string, string>;
  uncertain: boolean;
} {
  const expiredByMessageId = new Map<string, string>();
  if (error instanceof NativeApiError && error.code === "recall_window_expired") {
    if (error.expired?.length) {
      for (const item of error.expired) {
        expiredByMessageId.set(item.messageId, formatRecallLimit(item.limit));
      }
      return {
        summary: error.expired.length === 1 ? formatRecallLimit(error.expired[0].limit) : t("batchRecall.expiredSomeSummary", { count: error.expired.length }),
        expiredByMessageId,
        uncertain: false,
      };
    }
    return {
      summary: formatRecallLimit(error.reason),
      expiredByMessageId,
      uncertain: false,
    };
  }
  if (error instanceof NativeApiError && error.status === 403) {
    return { summary: t("batchRecall.permissionDenied"), expiredByMessageId, uncertain: false };
  }
  const uncertain = !isDefiniteBatchRecallRefusal(error);
  return { summary: readableError(error), expiredByMessageId, uncertain };
}
