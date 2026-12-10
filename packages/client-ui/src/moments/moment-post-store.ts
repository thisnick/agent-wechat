import {
  isEventKind,
  NativeApiError,
  type MomentContent,
  type MomentPostJob,
  type MomentPostPhase,
  type MomentPostRequest,
  type MomentPostResult,
  type NativeEvent,
  type NativeOperation,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import type { BrowserCache } from "../browser-cache.ts";
import { t } from "../i18n.ts";
import { sanitizeUploadFilename, summarizeMomentPostRequest } from "./moment-composer-state.ts";
import { momentCodeMessage, momentErrorMessage } from "./moment-errors.ts";

export type MomentPostReceiptState = "uploading" | "submitting" | "queued" | "running" | "succeeded" | "failed" | "needs_review" | "expired" | "uncertain";

export type MomentPostReceipt = {
  key: string;
  kind: MomentContent["kind"];
  summary: string;
  /** Retained only until `operationId` is assigned so lost-admission lookup can reuse the exact key & body. */
  request?: MomentPostRequest;
  operationId?: string;
  state: MomentPostReceiptState;
  phase?: MomentPostPhase;
  uploaded?: number;
  media?: number;
  momentId?: string;
  profileError?: string;
  error?: string;
  createdAt: number;
};

export type MomentPostUploadFile = {
  file: Blob;
  name: string;
  contentType: string;
  fallbackName: string;
};

export type MomentPostSubmission =
  | {
      kind: "direct";
      request: MomentPostRequest;
    }
  | {
      kind: "with_uploads";
      contentKind: MomentContent["kind"];
      files: readonly MomentPostUploadFile[];
      buildRequest: (sourceIds: readonly string[]) => MomentPostRequest;
    };

export type MomentPostUploadProgress = {
  uploaded: number;
  total: number;
};

export type MomentPostControllerSnapshot = {
  busy: boolean;
  uploadProgress: MomentPostUploadProgress | null;
  receipt: MomentPostReceipt | null;
  error: string;
};

export type MomentPostOutcomeResult = {
  ok: boolean;
  keepDraft: boolean;
  momentId?: string;
  profileError?: string;
};

export type MomentPostClient = Pick<NativeWeChatClient, "postMoment" | "operation" | "upload" | "releaseUpload">;
export type MomentPostStorage = Pick<BrowserCache, "readState" | "writeState">;
export type MomentPostEventSubscribe = (listener: (event: NativeEvent, account: string) => void) => () => void;

export const MOMENT_POST_RECEIPT_ID = "moment-post";
/** Safety window below the daemon's idempotency retention for lost-admission lookup. */
const SAFE_KEY_REPLAY_WINDOW_MS = 6 * 24 * 60 * 60 * 1000;
const TERMINAL_STATES = new Set(["succeeded", "failed", "needs_review", "expired", "cancelled", "rejected"]);

export function isValidMomentPostReceipt(value: unknown): value is MomentPostReceipt {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Partial<MomentPostReceipt>;
  if (
    typeof candidate.key !== "string" ||
    candidate.key.length === 0 ||
    candidate.key.length > 200 ||
    !/^[\x20-\x7e]{1,200}$/.test(candidate.key) ||
    typeof candidate.kind !== "string" ||
    typeof candidate.summary !== "string" ||
    typeof candidate.createdAt !== "number"
  ) {
    return false;
  }
  if (candidate.operationId !== undefined && typeof candidate.operationId !== "string") return false;
  return ["uploading", "submitting", "queued", "running", "succeeded", "failed", "needs_review", "expired", "uncertain"].includes(String(candidate.state));
}

function asPostResult(operation: NativeOperation | MomentPostJob): MomentPostResult | null {
  const result = operation.result as Partial<MomentPostResult> | null;
  if (!result || typeof result !== "object") return null;
  if (typeof result.phase !== "string" || typeof result.remoteOutcome !== "string") return null;
  return result as MomentPostResult;
}

function isRetiredReceiptError(error: unknown): boolean {
  return error instanceof NativeApiError && (error.status === 404 || error.code === "operation_expired" || error.code === "idempotency_key_expired");
}

/**
 * Manages persisted Moments post submissions (`moment_post`) with `Idempotency-Key`
 * receipts in `BrowserCache` scoped to `[origin, hubId, account]`, staged uploads via
 * `POST /uploads` only on submit, SSE `operation.updated` wakeups, and safe `needs_review`
 * recovery without automatic resending.
 */
export class MomentPostController {
  private readonly client: MomentPostClient;
  private readonly storage: MomentPostStorage;
  private readonly onEvent: MomentPostEventSubscribe;
  private readonly account: string;
  private readonly onPublished: (info: { momentId?: string; profileError?: string }) => void;
  private readonly pollIntervalMs: number;
  private readonly now: () => number;
  private controller = new AbortController();
  private readonly listeners = new Set<() => void>();
  private stopEvents: (() => void) | null = null;
  private normalizedPersisted = false;
  private wakePoll: (() => void) | null = null;
  private value: MomentPostControllerSnapshot;

  constructor(options: {
    client: MomentPostClient;
    storage: MomentPostStorage;
    onEvent: MomentPostEventSubscribe;
    account: string;
    onPublished: (info: { momentId?: string; profileError?: string }) => void;
    pollIntervalMs?: number;
    now?: () => number;
    autoStart?: boolean;
  }) {
    this.client = options.client;
    this.storage = options.storage;
    this.onEvent = options.onEvent;
    this.account = options.account;
    this.onPublished = options.onPublished;
    this.pollIntervalMs = options.pollIntervalMs ?? 700;
    this.now = options.now ?? Date.now;

    const saved = this.storage.readState<unknown>(this.account, MOMENT_POST_RECEIPT_ID, "receipts");
    let restored: MomentPostReceipt | null = isValidMomentPostReceipt(saved) ? saved : null;
    if (restored?.state === "uploading") {
      // Interrupted while staging uploads before `postMoment` was sent; safe to clear.
      restored = null;
    } else if (restored && restored.state === "submitting" && !restored.operationId) {
      // Interrupted before receiving the job ID: require explicit status check, never auto-resend.
      restored = { ...restored, state: "uncertain", error: restored.error || t("moments.postNeedsReviewDetail") };
    }

    this.value = {
      busy: false,
      uploadProgress: null,
      receipt: restored,
      error: restored?.error ?? "",
    };

    if (options.autoStart !== false) {
      this.start();
    }
  }

  /** Attach SSE listener and resume any in-flight job (idempotent across React StrictMode remounts). */
  start(): void {
    if (this.controller.signal.aborted) {
      this.controller = new AbortController();
    }
    if (!this.normalizedPersisted) {
      this.normalizedPersisted = true;
      const saved = this.storage.readState<unknown>(this.account, MOMENT_POST_RECEIPT_ID, "receipts");
      if (isValidMomentPostReceipt(saved)) {
        if (saved.state === "uploading") {
          this.persist(null);
        } else if (saved.state === "submitting" && !saved.operationId && this.value.receipt) {
          this.persist(this.value.receipt);
        }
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

  snapshot = (): MomentPostControllerSnapshot => this.value;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /** Whether an unconfirmed receipt currently blocks starting a new post. */
  hasBlockingRecovery(): boolean {
    const state = this.value.receipt?.state;
    return state === "needs_review" || state === "uncertain";
  }

  /** Stage any selected uploads via `POST /uploads` and publish with a persisted `Idempotency-Key`. */
  async submit(submission: MomentPostSubmission): Promise<MomentPostOutcomeResult> {
    if (this.value.busy || this.controller.signal.aborted || this.hasBlockingRecovery()) {
      return { ok: false, keepDraft: false };
    }

    const uploadedIds: string[] = [];
    let request: MomentPostRequest;

    if (submission.kind === "with_uploads") {
      this.publish({
        busy: true,
        uploadProgress: { uploaded: 0, total: submission.files.length },
        error: "",
      });
      try {
        for (let i = 0; i < submission.files.length; i += 1) {
          if (this.controller.signal.aborted) {
            await this.releaseBestEffort(uploadedIds);
            return { ok: false, keepDraft: true };
          }
          const item = submission.files[i];
          const safeName = sanitizeUploadFilename(item.name, item.fallbackName);
          const source = await this.client.upload(this.account, item.file, safeName, item.contentType || "application/octet-stream", this.controller.signal);
          uploadedIds.push(source.id);
          this.publish({ uploadProgress: { uploaded: i + 1, total: submission.files.length } });
        }
        request = submission.buildRequest(uploadedIds);
      } catch (error) {
        await this.releaseBestEffort(uploadedIds);
        if (this.controller.signal.aborted) return { ok: false, keepDraft: true };
        this.publish({ busy: false, uploadProgress: null, error: momentErrorMessage(error) });
        return { ok: false, keepDraft: true };
      }
    } else {
      request = submission.request;
    }

    const receipt: MomentPostReceipt = {
      key: crypto.randomUUID(),
      kind: request.content.kind,
      summary: summarizeMomentPostRequest(request),
      request,
      state: "submitting",
      phase: "pending",
      createdAt: this.now(),
    };
    this.persist(receipt);
    this.publish({ busy: true, uploadProgress: null, receipt, error: "" });

    let job: MomentPostJob;
    try {
      job = await this.client.postMoment(this.account, request, receipt.key);
    } catch (error) {
      if (this.controller.signal.aborted) return { ok: false, keepDraft: false };
      const message = momentErrorMessage(error);
      if (error instanceof NativeApiError && error.status < 500) {
        // Definite rejection before admission: clear receipt and release any newly staged uploads.
        this.persist(null);
        await this.releaseBestEffort(uploadedIds);
        this.publish({ busy: false, uploadProgress: null, receipt: null, error: message });
        return { ok: false, keepDraft: true };
      }
      // Network loss or 5xx on admission: outcome unknown — keep receipt & key for explicit Check status.
      const uncertain: MomentPostReceipt = {
        ...receipt,
        state: "uncertain",
        error: t("moments.postNeedsReviewDetail"),
      };
      this.persist(uncertain);
      this.publish({ busy: false, uploadProgress: null, receipt: uncertain, error: message });
      return { ok: false, keepDraft: false };
    }

    if (this.controller.signal.aborted) return { ok: false, keepDraft: false };
    const admitted: MomentPostReceipt = {
      key: receipt.key,
      kind: receipt.kind,
      summary: receipt.summary,
      operationId: job.id,
      state: normalizeState(job.state),
      phase: job.result.phase,
      uploaded: job.result.uploaded,
      media: job.result.media,
      createdAt: receipt.createdAt,
    };
    this.persist(admitted);
    this.publish({ receipt: admitted });
    return await this.watchSafely(admitted, job);
  }

  /**
   * Check the status of an existing receipt without ever starting a new post:
   * - With `operationId`, polls `client.operation()` only.
   * - Without `operationId` (lost admission reply inside the safe idempotency window),
   *   re-queries with the exact same `Idempotency-Key` and request body.
   */
  async checkStatus(): Promise<MomentPostOutcomeResult> {
    const current = this.value.receipt;
    if (!current || this.value.busy || this.controller.signal.aborted) {
      return { ok: false, keepDraft: false };
    }

    this.publish({ busy: true, uploadProgress: null, error: "" });
    try {
      if (current.operationId) {
        const operation = await this.client.operation(this.account, current.operationId, this.controller.signal);
        if (this.controller.signal.aborted) return { ok: false, keepDraft: false };
        return await this.watchSafely(current, operation);
      }

      if (!current.request || this.now() - current.createdAt > SAFE_KEY_REPLAY_WINDOW_MS) {
        const message = t("moments.postReceiptExpired");
        const updated: MomentPostReceipt = { ...current, request: undefined, state: "needs_review", error: message };
        this.persist(updated);
        this.publish({ busy: false, receipt: updated, error: message });
        return { ok: false, keepDraft: false };
      }

      const job = await this.client.postMoment(this.account, current.request, current.key);
      if (this.controller.signal.aborted) return { ok: false, keepDraft: false };
      const admitted: MomentPostReceipt = {
        key: current.key,
        kind: current.kind,
        summary: current.summary,
        operationId: job.id,
        state: normalizeState(job.state),
        phase: job.result.phase,
        uploaded: job.result.uploaded,
        media: job.result.media,
        createdAt: current.createdAt,
      };
      this.persist(admitted);
      this.publish({ receipt: admitted });
      return await this.watchSafely(admitted, job);
    } catch (error) {
      if (this.controller.signal.aborted) return { ok: false, keepDraft: false };
      const message = momentErrorMessage(error);
      if (isRetiredReceiptError(error) && (current.operationId || (error instanceof NativeApiError && error.code === "idempotency_key_expired"))) {
        const updated: MomentPostReceipt = {
          ...current,
          request: undefined,
          state: "needs_review",
          error: t("moments.postReceiptExpired"),
        };
        this.persist(updated);
        this.publish({ busy: false, receipt: updated, error: updated.error ?? "" });
        return { ok: false, keepDraft: false };
      }
      this.publish({ busy: false, error: message });
      return { ok: false, keepDraft: false };
    }
  }

  /** Dismiss a reviewed recovery banner and clear the persisted receipt. */
  dismiss(): void {
    this.persist(null);
    this.publish({ busy: false, uploadProgress: null, receipt: null, error: "" });
  }

  /** Clear transient non-receipt error feedback. */
  clearError(): void {
    if (this.value.error) this.publish({ error: "" });
  }

  /** Abort in-flight work and detach SSE subscription without clearing store subscribers. */
  stop(): void {
    this.controller.abort();
    this.wakePoll?.();
    this.stopEvents?.();
    this.stopEvents = null;
    if (this.value.busy || this.value.uploadProgress) {
      this.value = { ...this.value, busy: false, uploadProgress: null };
    }
  }

  close(): void {
    this.stop();
    this.listeners.clear();
  }

  private async watchSafely(admitted: MomentPostReceipt, initial: NativeOperation | MomentPostJob): Promise<MomentPostOutcomeResult> {
    try {
      return await this.watch(admitted, initial);
    } catch (error) {
      if (this.controller.signal.aborted) return { ok: false, keepDraft: false };
      const latest = this.value.receipt ?? admitted;
      if (isRetiredReceiptError(error)) {
        const expired: MomentPostReceipt = {
          ...latest,
          request: undefined,
          operationId: admitted.operationId,
          state: "needs_review",
          error: t("moments.postReceiptExpired"),
        };
        this.persist(expired);
        this.publish({ busy: false, uploadProgress: null, receipt: expired, error: expired.error ?? "" });
        return { ok: false, keepDraft: false };
      }
      const uncertain: MomentPostReceipt = {
        ...latest,
        operationId: admitted.operationId,
        state: "uncertain",
        error: t("moments.postNeedsReviewDetail"),
      };
      this.persist(uncertain);
      this.publish({ busy: false, uploadProgress: null, receipt: uncertain, error: momentErrorMessage(error) });
      return { ok: false, keepDraft: false };
    }
  }

  private async watch(receipt: MomentPostReceipt, initial: NativeOperation | MomentPostJob): Promise<MomentPostOutcomeResult> {
    let operation = initial;
    for (;;) {
      if (this.controller.signal.aborted) return { ok: false, keepDraft: false };
      if (operation.accountId !== this.account || operation.kind !== "moment_post") {
        throw new Error("Invalid moment post operation");
      }
      const result = asPostResult(operation);
      const state = normalizeState(operation.state);
      if (TERMINAL_STATES.has(operation.state)) {
        if (operation.state === "succeeded") {
          this.persist(null);
          this.publish({ busy: false, uploadProgress: null, receipt: null, error: "" });
          this.onPublished({ momentId: result?.momentId, profileError: result?.profileError });
          return { ok: true, keepDraft: false, momentId: result?.momentId, profileError: result?.profileError };
        }
        if (operation.state === "needs_review" || operation.state === "expired" || result?.remoteOutcome === "unknown" || result?.reviewExpired === true) {
          const message =
            operation.state === "expired" || result?.reviewExpired === true
              ? t("moments.postReceiptExpired")
              : (momentCodeMessage(result?.code) ?? t("moments.postNeedsReviewDetail"));
          const review: MomentPostReceipt = {
            ...receipt,
            request: undefined,
            operationId: operation.id,
            state: "needs_review",
            phase: "needs_review",
            error: message,
          };
          this.persist(review);
          this.publish({ busy: false, uploadProgress: null, receipt: review, error: message });
          return { ok: false, keepDraft: false };
        }
        // Definitely failed / rejected before remote publish: clear receipt and keep composer draft.
        const message = momentCodeMessage(result?.code) ?? t("moments.postFailed");
        this.persist(null);
        this.publish({ busy: false, uploadProgress: null, receipt: null, error: message });
        return { ok: false, keepDraft: true };
      }

      const nextReceipt: MomentPostReceipt = {
        ...receipt,
        operationId: operation.id,
        state,
        phase: result?.phase,
        uploaded: result?.uploaded,
        media: result?.media,
      };
      this.persist(nextReceipt);
      this.publish({ receipt: nextReceipt });

      await this.waitForNextPoll();
      if (this.controller.signal.aborted) return { ok: false, keepDraft: false };
      operation = await this.client.operation(this.account, operation.id, this.controller.signal);
    }
  }

  private async releaseBestEffort(sourceIds: readonly string[]): Promise<void> {
    for (const sourceId of sourceIds) {
      try {
        await this.client.releaseUpload(this.account, sourceId);
      } catch {
        // Best-effort cleanup only; daemon retention also expires unattached uploads.
      }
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

  private persist(receipt: MomentPostReceipt | null): void {
    this.storage.writeState(this.account, MOMENT_POST_RECEIPT_ID, receipt, "receipts");
  }

  private publish(change: Partial<MomentPostControllerSnapshot>): void {
    if (this.controller.signal.aborted) return;
    this.value = { ...this.value, ...change };
    for (const listener of this.listeners) listener();
  }
}

function normalizeState(state: string): MomentPostReceiptState {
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
