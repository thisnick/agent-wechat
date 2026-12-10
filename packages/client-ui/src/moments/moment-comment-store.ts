import {
  isEventKind,
  NativeApiError,
  type MomentCommentBody,
  type MomentCommentOperation,
  type MomentCommentResult,
  type NativeEvent,
  type NativeOperation,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import type { BrowserCache } from "../browser-cache.ts";
import { t } from "../i18n.ts";
import { momentCodeMessage, momentErrorMessage } from "./moment-errors.ts";

export type MomentCommentReplyTarget = {
  id: string;
  user: string;
  name: string;
};

export type MomentCommentReceiptState = "submitting" | "queued" | "running" | "succeeded" | "failed" | "needs_review" | "expired" | "uncertain";

export type MomentCommentReceipt = {
  key: string;
  postId: string;
  text: string;
  replyTo?: MomentCommentReplyTarget;
  operationId?: string;
  state: MomentCommentReceiptState;
  error?: string;
  createdAt: number;
};

export type MomentCommentControllerSnapshot = {
  busy: boolean;
  receipt: MomentCommentReceipt | null;
  error: string;
};

export type MomentCommentClient = Pick<NativeWeChatClient, "commentMoment" | "operation">;
export type MomentCommentStorage = Pick<BrowserCache, "readState" | "writeState">;
export type MomentEventSubscribe = (listener: (event: NativeEvent, account: string) => void) => () => void;

/** Safety window below the daemon's 7-day idempotency retention for lost-admission lookup. */
const SAFE_KEY_REPLAY_WINDOW_MS = 6 * 24 * 60 * 60 * 1000;
const TERMINAL_STATES = new Set(["succeeded", "failed", "needs_review", "expired", "cancelled", "rejected"]);

export function commentReceiptStorageId(postId: string): string {
  return `moment-comment:${postId}`;
}

export function isValidCommentReceipt(value: unknown, postId: string): value is MomentCommentReceipt {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Partial<MomentCommentReceipt>;
  if (
    typeof candidate.key !== "string" ||
    candidate.key.length === 0 ||
    candidate.key.length > 200 ||
    /[\r\n]/.test(candidate.key) ||
    candidate.postId !== postId ||
    typeof candidate.text !== "string" ||
    typeof candidate.createdAt !== "number"
  ) {
    return false;
  }
  if (candidate.operationId !== undefined && typeof candidate.operationId !== "string") return false;
  if (candidate.replyTo !== undefined) {
    const reply = candidate.replyTo as Partial<MomentCommentReplyTarget>;
    if (!reply || typeof reply.id !== "string" || typeof reply.user !== "string" || typeof reply.name !== "string") return false;
  }
  return ["submitting", "queued", "running", "succeeded", "failed", "needs_review", "expired", "uncertain"].includes(String(candidate.state));
}

function asCommentResult(operation: NativeOperation | MomentCommentOperation): MomentCommentResult | null {
  const result = operation.result as Partial<MomentCommentResult> | null;
  if (!result || typeof result.momentId !== "string") return null;
  return result as MomentCommentResult;
}

function isRetiredReceiptError(error: unknown): boolean {
  return error instanceof NativeApiError && (error.status === 404 || error.code === "operation_expired" || error.code === "idempotency_key_expired");
}

/**
 * Manages persisted comment/reply submission with `Idempotency-Key` receipts in
 * `BrowserCache`, SSE `operation.updated` wakeup, and safe `needs_review`
 * status recovery without automatic resending.
 */
export class MomentCommentController {
  private readonly client: MomentCommentClient;
  private readonly storage: MomentCommentStorage;
  private readonly onEvent: MomentEventSubscribe;
  private readonly account: string;
  private readonly postId: string;
  private readonly onSettled: () => void;
  private readonly pollIntervalMs: number;
  private readonly now: () => number;
  private controller = new AbortController();
  private readonly listeners = new Set<() => void>();
  private stopEvents: (() => void) | null = null;
  private normalizedPersisted = false;
  private wakePoll: (() => void) | null = null;
  private value: MomentCommentControllerSnapshot;

  constructor(options: {
    client: MomentCommentClient;
    storage: MomentCommentStorage;
    onEvent: MomentEventSubscribe;
    account: string;
    postId: string;
    onSettled: () => void;
    pollIntervalMs?: number;
    now?: () => number;
    autoStart?: boolean;
  }) {
    this.client = options.client;
    this.storage = options.storage;
    this.onEvent = options.onEvent;
    this.account = options.account;
    this.postId = options.postId;
    this.onSettled = options.onSettled;
    this.pollIntervalMs = options.pollIntervalMs ?? 700;
    this.now = options.now ?? Date.now;

    const saved = this.storage.readState<unknown>(this.account, commentReceiptStorageId(this.postId), "receipts");
    let restored: MomentCommentReceipt | null = isValidCommentReceipt(saved, this.postId) ? saved : null;
    if (restored && restored.state === "submitting" && !restored.operationId) {
      // Interrupted before receiving the operation ID: require explicit user check, never auto-resend.
      restored = { ...restored, state: "uncertain" };
    }
    this.value = {
      busy: false,
      receipt: restored,
      error: restored?.error ?? "",
    };

    if (options.autoStart !== false) {
      this.start();
    }
  }

  /** Attach SSE listener and resume any in-flight comment operation (idempotent across StrictMode remounts). */
  start(): void {
    if (this.controller.signal.aborted) {
      this.controller = new AbortController();
    }
    if (!this.normalizedPersisted) {
      this.normalizedPersisted = true;
      const saved = this.storage.readState<unknown>(this.account, commentReceiptStorageId(this.postId), "receipts");
      if (isValidCommentReceipt(saved, this.postId) && saved.state === "submitting" && !saved.operationId && this.value.receipt) {
        this.persist(this.value.receipt);
      }
    }
    if (!this.stopEvents) {
      this.stopEvents = this.onEvent((event, eventAccount) => {
        if (eventAccount !== this.account || !isEventKind(event, "operation.updated")) return;
        const opId = this.value.receipt?.operationId;
        if (opId && event.data.id === opId) this.wakePoll?.();
      });
    }
    const receipt = this.value.receipt;
    if (receipt?.operationId && (receipt.state === "queued" || receipt.state === "running") && !this.value.busy) {
      queueMicrotask(() => {
        if (!this.controller.signal.aborted) void this.checkStatus();
      });
    }
  }

  snapshot = (): MomentCommentControllerSnapshot => this.value;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /** Submit a new comment or reply with a freshly persisted `Idempotency-Key`. */
  async submit(text: string, replyTo?: MomentCommentReplyTarget): Promise<{ ok: boolean; restoreDraft: boolean }> {
    const trimmed = text.trim();
    if (!trimmed || this.value.busy || this.controller.signal.aborted) {
      return { ok: false, restoreDraft: false };
    }
    // Block starting a second comment while an uncertain/needs_review receipt awaits resolution.
    if (this.value.receipt && (this.value.receipt.state === "needs_review" || this.value.receipt.state === "uncertain")) {
      return { ok: false, restoreDraft: false };
    }

    const receipt: MomentCommentReceipt = {
      key: crypto.randomUUID(),
      postId: this.postId,
      text: trimmed,
      ...(replyTo ? { replyTo } : {}),
      state: "submitting",
      createdAt: this.now(),
    };
    this.persist(receipt);
    this.publish({ busy: true, receipt, error: "" });

    let operation: MomentCommentOperation;
    try {
      const body: MomentCommentBody = {
        text: trimmed,
        ...(replyTo ? { replyTo: replyTo.id } : {}),
      };
      operation = await this.client.commentMoment(this.account, this.postId, body, receipt.key);
    } catch (error) {
      if (this.controller.signal.aborted) return { ok: false, restoreDraft: false };
      const message = momentErrorMessage(error);
      if (error instanceof NativeApiError && error.status < 500) {
        // Definite rejection before admission (e.g. 400 invalid, 403 moment_reply_not_allowed, 404).
        this.persist(null);
        this.publish({ busy: false, receipt: null, error: message });
        return { ok: false, restoreDraft: true };
      }
      // Network loss or 5xx before admission: outcome unknown — keep receipt & key for explicit Check status.
      const uncertain: MomentCommentReceipt = {
        ...receipt,
        state: "uncertain",
        error: message,
      };
      this.persist(uncertain);
      this.publish({ busy: false, receipt: uncertain, error: message });
      return { ok: false, restoreDraft: false };
    }

    if (this.controller.signal.aborted) return { ok: false, restoreDraft: false };
    const admitted: MomentCommentReceipt = {
      ...receipt,
      operationId: operation.id,
      state: normalizeState(operation.state),
    };
    this.persist(admitted);
    this.publish({ receipt: admitted });
    return await this.watchSafely(admitted, operation);
  }

  /**
   * Check the status of an existing receipt. Never starts a fresh comment:
   * - When `operationId` is known, polls `client.operation()` only.
   * - When `operationId` was lost on admission within the safe idempotency window,
   *   re-queries with the exact same `Idempotency-Key` so the daemon returns the original operation.
   */
  async checkStatus(): Promise<void> {
    const current = this.value.receipt;
    if (!current || this.value.busy || this.controller.signal.aborted) return;

    this.publish({ busy: true, error: "" });
    try {
      if (current.operationId) {
        const operation = await this.client.operation(this.account, current.operationId, this.controller.signal);
        if (this.controller.signal.aborted) return;
        const outcome = await this.watchSafely(current, operation);
        if (!outcome.ok) this.onSettled();
        return;
      }
      // No operationId was received before disconnect; only safe to probe with same key inside window.
      if (this.now() - current.createdAt > SAFE_KEY_REPLAY_WINDOW_MS) {
        const message = t("moments.commentReceiptExpired");
        const updated: MomentCommentReceipt = { ...current, state: "needs_review", error: message };
        this.persist(updated);
        this.publish({ busy: false, receipt: updated, error: message });
        this.onSettled();
        return;
      }
      const body: MomentCommentBody = {
        text: current.text,
        ...(current.replyTo ? { replyTo: current.replyTo.id } : {}),
      };
      const operation = await this.client.commentMoment(this.account, this.postId, body, current.key);
      if (this.controller.signal.aborted) return;
      const admitted: MomentCommentReceipt = {
        ...current,
        operationId: operation.id,
        state: normalizeState(operation.state),
      };
      this.persist(admitted);
      this.publish({ receipt: admitted });
      await this.watchSafely(admitted, operation);
    } catch (error) {
      if (this.controller.signal.aborted) return;
      const message = momentErrorMessage(error);
      if (isRetiredReceiptError(error) && (current.operationId || (error instanceof NativeApiError && error.code === "idempotency_key_expired"))) {
        const updated: MomentCommentReceipt = { ...current, state: "needs_review", error: t("moments.commentReceiptExpired") };
        this.persist(updated);
        this.publish({ busy: false, receipt: updated, error: updated.error ?? "" });
        this.onSettled();
        return;
      }
      if (current.state === "queued" || current.state === "running") {
        const uncertain: MomentCommentReceipt = { ...current, state: "uncertain", error: message };
        this.persist(uncertain);
        this.publish({ busy: false, receipt: uncertain, error: message });
        return;
      }
      this.publish({ busy: false, error: message });
    }
  }

  /** Dismiss a resolved or reviewed receipt banner and clear it from storage. */
  dismiss(): void {
    this.persist(null);
    this.publish({ busy: false, receipt: null, error: "" });
  }

  /** Clear transient non-receipt error feedback. */
  clearError(): void {
    if (this.value.error) this.publish({ error: "" });
  }

  /** Abort in-flight work and detach SSE listener without clearing store subscribers. */
  stop(): void {
    this.controller.abort();
    this.wakePoll?.();
    this.stopEvents?.();
    this.stopEvents = null;
    if (this.value.busy) {
      this.value = { ...this.value, busy: false };
    }
  }

  close(): void {
    this.stop();
    this.listeners.clear();
  }

  /**
   * Poll an admitted comment operation without ever discarding its persisted receipt on
   * post-admission errors (including 4xx token-rotation or 404/410 retirement responses).
   */
  private async watchSafely(
    admitted: MomentCommentReceipt,
    initial: NativeOperation | MomentCommentOperation,
  ): Promise<{ ok: boolean; restoreDraft: boolean }> {
    try {
      return await this.watch(admitted, initial);
    } catch (error) {
      if (this.controller.signal.aborted) return { ok: false, restoreDraft: false };
      const latest = this.value.receipt ?? admitted;
      const message = momentErrorMessage(error);
      if (isRetiredReceiptError(error)) {
        const expired: MomentCommentReceipt = {
          ...latest,
          operationId: admitted.operationId,
          state: "needs_review",
          error: t("moments.commentReceiptExpired"),
        };
        this.persist(expired);
        this.publish({ busy: false, receipt: expired, error: expired.error ?? "" });
        this.onSettled();
        return { ok: false, restoreDraft: false };
      }
      const uncertain: MomentCommentReceipt = {
        ...latest,
        operationId: admitted.operationId,
        state: "uncertain",
        error: message,
      };
      this.persist(uncertain);
      this.publish({ busy: false, receipt: uncertain, error: message });
      return { ok: false, restoreDraft: false };
    }
  }

  private async watch(receipt: MomentCommentReceipt, initial: NativeOperation | MomentCommentOperation): Promise<{ ok: boolean; restoreDraft: boolean }> {
    let operation = initial;
    for (;;) {
      if (this.controller.signal.aborted) return { ok: false, restoreDraft: false };
      const result = asCommentResult(operation);
      if (operation.accountId !== this.account || operation.kind !== "moment_comment" || (result && result.momentId !== this.postId)) {
        throw new Error("Invalid moment comment operation");
      }
      const state = normalizeState(operation.state);
      if (TERMINAL_STATES.has(operation.state)) {
        if (operation.state === "succeeded") {
          this.persist(null);
          this.publish({ busy: false, receipt: null, error: "" });
          this.onSettled();
          return { ok: true, restoreDraft: false };
        }
        if (operation.state === "needs_review" || operation.state === "expired" || result?.remoteOutcome === "unknown") {
          const message =
            operation.state === "expired" ? t("moments.commentReceiptExpired") : (momentCodeMessage(result?.code) ?? t("moments.commentNeedsReviewDetail"));
          const review: MomentCommentReceipt = {
            ...receipt,
            operationId: operation.id,
            state: "needs_review",
            error: message,
          };
          this.persist(review);
          this.publish({ busy: false, receipt: review, error: message });
          return { ok: false, restoreDraft: false };
        }
        // Definitely failed / rejected before remote comment: clear receipt and restore draft text.
        const message = momentCodeMessage(result?.code) ?? t("moments.commentFailed");
        this.persist(null);
        this.publish({ busy: false, receipt: null, error: message });
        return { ok: false, restoreDraft: true };
      }

      const nextReceipt: MomentCommentReceipt = { ...receipt, operationId: operation.id, state };
      this.persist(nextReceipt);
      this.publish({ receipt: nextReceipt });

      await this.waitForNextPoll();
      if (this.controller.signal.aborted) return { ok: false, restoreDraft: false };
      operation = await this.client.operation(this.account, operation.id, this.controller.signal);
    }
  }

  private waitForNextPoll(): Promise<void> {
    return new Promise((resolve) => {
      if (this.controller.signal.aborted) {
        resolve();
        return;
      }
      let settled = false;
      const done = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        this.controller.signal.removeEventListener("abort", done);
        if (this.wakePoll === done) this.wakePoll = null;
        resolve();
      };
      this.wakePoll = done;
      const timer = setTimeout(done, this.pollIntervalMs);
      this.controller.signal.addEventListener("abort", done, { once: true });
    });
  }

  private persist(receipt: MomentCommentReceipt | null): void {
    this.storage.writeState(this.account, commentReceiptStorageId(this.postId), receipt, "receipts");
  }

  private publish(change: Partial<MomentCommentControllerSnapshot>): void {
    if (this.controller.signal.aborted) return;
    this.value = { ...this.value, ...change };
    for (const listener of this.listeners) listener();
  }
}

function normalizeState(state: string): MomentCommentReceiptState {
  switch (state) {
    case "queued":
    case "running":
    case "succeeded":
    case "failed":
    case "needs_review":
    case "expired":
      return state;
    default:
      return "running";
  }
}
