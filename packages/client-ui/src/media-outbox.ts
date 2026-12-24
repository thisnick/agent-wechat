import {
  NativeApiError,
  type ImageSendQuality,
  type MediaBatchItem,
  type MediaBatchItemOutcome,
  type MediaBatchResult,
  type MediaJob,
  type MediaKind,
  type NativeMessage,
  type NativeThreadMessage,
  type NativeWeChatClient,
  type QuoteSendReference,
  type VideoSendQuality,
} from "@agent-wechat/shared";
import { isDefiniteAdmissionRefusal, isDefiniteRetrySubmissionRefusal, isUnreceivedSendNotFound, isUploadedSourceMissing } from "./admission-errors.ts";
import { validateAttachmentSource } from "./composer-attachments.ts";
import { t } from "./i18n.ts";
import {
  buildBatchMediaRequest,
  buildSingleMediaRequest,
  canRetryMediaSubmission,
  clearedUploadPatch,
  hasUploadedSources,
  uploadGoneError,
} from "./media-retry.ts";
import { pause, readableError } from "./session.ts";

export { canRetryMediaSubmission };

export type PendingBatchItem = {
  id?: string;
  name: string;
  kind: "image" | "video";
  size: number;
  sourceId?: string;
};

export type PendingMediaBatch = {
  asSet: boolean;
  items: PendingBatchItem[];
  uploadedCount: number;
};

export type PendingMediaQuote = {
  quote: QuoteSendReference;
  preview?: NativeThreadMessage;
};

export type MediaSendOutcome = { status: "submitted" } | { status: "failed_before_submission" } | { status: "refused"; code: string };

export type PendingMedia = {
  key: string;
  threadId: string;
  name: string;
  kind: MediaKind;
  size: number;
  videoQuality?: VideoSendQuality;
  imageQuality?: ImageSendQuality;
  quote?: QuoteSendReference;
  quotePreview?: NativeThreadMessage;
  stage: "uploading" | "submitting" | "checking" | "failed" | "cancelled" | "job";
  sourceId?: string;
  job?: MediaJob;
  batch?: PendingMediaBatch;
  uncertain?: boolean;
  /** True after a `404 not_found` status check confirmed the hub has no record for this key. */
  retrySubmission?: boolean;
  /** Accepted, but its message still can't be loaded after several attempts. */
  unloaded?: boolean;
  error?: string;
};
type FileSource = {
  name: string;
  type: string;
  size: number;
  arrayBuffer(): Promise<ArrayBuffer>;
};
type Storage = { read(): PendingMedia[]; write(value: PendingMedia[]): void };
/** Loads a sent message into the conversation; rejects while the hub can't return it. */
type LoadMessage = (messageId: string) => Promise<unknown>;
/** `original` also offers an image's full-resolution copy or a video's unchanged file. */
export type SendQuality = "normal" | "original";
/** Image sends name a quality only for originals, so standard requests stay as before. */
function qualityFields(kind: MediaKind, quality: SendQuality) {
  if (kind === "video") return { videoQuality: quality };
  if (kind === "image" && quality === "original") return { imageQuality: "original" as const };
  return {};
}
const ended = new Set(["accepted", "failed", "cancelled", "needs_review", "partial", "unsupported"]);
/** Pauses between checks of a send, which grow while the hub can't answer. */
const firstWait = 800;
const waitLimit = 60_000;
/** Attempts to load an accepted send's messages before the bubble offers Dismiss. */
const unloadedAfter = 5;
const sentPreviewLimit = 50;
const EMPTY_PREVIEWS: readonly (string | undefined)[] = [];

const refused = (error: unknown) => error instanceof NativeApiError && !error.retryable;

function messageIds(job: MediaJob): string[] {
  const ids = (job.result as { messageIds?: unknown } | null)?.messageIds;
  return Array.isArray(ids) ? ids.filter((id): id is string => typeof id === "string") : [];
}

/** Validate and extract a typed `MediaBatchResult` from a `send_batch` job's `result`. */
export function parseMediaBatchResult(job: MediaJob | undefined): MediaBatchResult | null {
  if (job?.kind !== "send_batch" || !job.result || typeof job.result !== "object" || Array.isArray(job.result)) {
    return null;
  }
  const raw = job.result as Partial<MediaBatchResult>;
  if (!Array.isArray(raw.items)) return null;
  const ids = Array.isArray(raw.messageIds) ? raw.messageIds.filter((id): id is string => typeof id === "string") : [];
  const mediaGroup =
    typeof raw.mediaGroup?.id === "string" && typeof raw.mediaGroup?.count === "number" ? { id: raw.mediaGroup.id, count: raw.mediaGroup.count } : null;
  const items: MediaBatchItemOutcome[] = raw.items.filter(
    (entry): entry is MediaBatchItemOutcome => typeof entry?.index === "number" && typeof entry.kind === "string" && typeof entry.state === "string",
  );
  return { messageIds: ids, mediaGroup, items };
}

/** True when an accepted outbox entry has all of its sent messages present in `messages`. */
export function pendingMediaCommitted(item: PendingMedia, messages: readonly NativeMessage[]): boolean {
  if (item.job?.state !== "accepted") return false;
  const batchResult = parseMediaBatchResult(item.job);
  if (batchResult) {
    const accepted = batchResult.items.filter((outcome) => outcome.state === "accepted");
    if (accepted.length > 0) {
      return accepted.every(
        (outcome) =>
          (Boolean(outcome.messageId) && messages.some((message) => message.id === outcome.messageId)) ||
          (Boolean(outcome.serverMessageId) && messages.some((message) => message.serverId === outcome.serverMessageId)),
      );
    }
  }
  const ids = messageIds(item.job);
  return ids.length > 0
    ? ids.every((id) => messages.some((message) => message.id === id))
    : !!item.job.serverMessageId && messages.some((message) => message.serverId === item.job?.serverMessageId);
}

/**
 * Message IDs and server IDs already represented by a still-visible `send_batch` outbox
 * collage in `threadId`, so partial/in-flight batch sends do not duplicate above the outbox card.
 */
export function activeBatchSuppressedIds(
  pending: readonly PendingMedia[],
  threadId: string | null,
  messages: readonly NativeMessage[],
): { ids: Set<string>; serverIds: Set<string> } {
  const ids = new Set<string>();
  const serverIds = new Set<string>();
  if (!threadId) return { ids, serverIds };
  for (const item of pending) {
    if (item.threadId !== threadId || !item.batch || pendingMediaCommitted(item, messages)) continue;
    const result = parseMediaBatchResult(item.job);
    if (!result) continue;
    for (const id of result.messageIds) ids.add(id);
    for (const outcome of result.items) {
      if (outcome.messageId) ids.add(outcome.messageId);
      if (outcome.serverMessageId) serverIds.add(outcome.serverMessageId);
    }
  }
  return { ids, serverIds };
}

/** Validate a stored `PendingMediaBatch` record restored from persistence. */
export function validPendingMediaBatch(value: unknown): value is PendingMediaBatch {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const batch = value as Partial<PendingMediaBatch>;
  return (
    typeof batch.asSet === "boolean" &&
    typeof batch.uploadedCount === "number" &&
    Array.isArray(batch.items) &&
    batch.items.length >= 2 &&
    batch.items.every(
      (item) =>
        Boolean(item) &&
        typeof item === "object" &&
        typeof item.name === "string" &&
        (item.kind === "image" || item.kind === "video") &&
        typeof item.size === "number" &&
        (item.sourceId === undefined || typeof item.sourceId === "string"),
    )
  );
}

function batchItemFailureText(reason: string | null | undefined): string | undefined {
  if (reason === "image_decode_limit") return t("mediaOutbox.imageTooLargeProcessResize");
  if (reason === "image_decode_failed") return t("mediaOutbox.couldnTReadImageTry");
  return undefined;
}

/** One account owns each queue. Checking an uncertain submission never sends it again. */
export class MediaOutbox {
  private client: NativeWeChatClient;
  private account: string;
  private storage: Storage;
  private loadMessage?: LoadMessage;
  private value: PendingMedia[];
  private listeners = new Set<() => void>();
  private controller = new AbortController();
  private uploads = new Map<string, AbortController>();
  private watching = new Set<string>();
  private retrying = new Set<string>();
  private retryEpoch = new Map<string, number>();
  /** Object URLs of picked files. They stay in memory and never reach storage. */
  private files = new Map<string, string>();
  /** Object URLs of picked files for `send_batch` entries, indexed by batch item position. */
  private batchFiles = new Map<string, (string | undefined)[]>();
  /** The same URLs by message, for showing a sent photo while it loads its own copy. */
  private sent = new Map<string, string>();
  constructor(client: NativeWeChatClient, account: string, storage: Storage, loadMessage?: LoadMessage) {
    this.client = client;
    this.account = account;
    this.storage = storage;
    this.loadMessage = loadMessage;
    this.value = storage
      .read()
      .filter((item) => item.stage !== "cancelled" && item.job?.state !== "cancelled")
      .map((item) =>
        item.stage === "uploading"
          ? {
              ...item,
              stage: "failed",
              error: t("mediaOutbox.uploadInterruptedChooseFileAgain"),
            }
          : item,
      );
    queueMicrotask(() => {
      for (const item of this.value) if (item.sourceId || item.job) void this.check(item.key);
    });
  }
  snapshot = (): PendingMedia[] => this.value;
  preview = (key: string): string | undefined => this.files.get(key);
  batchPreviews = (key: string): readonly (string | undefined)[] => this.batchFiles.get(key) ?? EMPTY_PREVIEWS;
  sentPreview = (messageId: string): string | undefined => this.sent.get(messageId);
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private update(key: string, patch: Partial<PendingMedia>): void {
    if (this.controller.signal.aborted) return;
    this.value = this.value.map((item) => (item.key === key ? { ...item, ...patch } : item));
    this.storage.write(this.value.slice(-50));
    for (const listener of this.listeners) listener();
  }
  close(): void {
    this.controller.abort();
    this.listeners.clear();
    const urls = new Set<string>();
    for (const url of this.files.values()) urls.add(url);
    for (const list of this.batchFiles.values()) for (const url of list) if (url) urls.add(url);
    for (const url of this.sent.values()) urls.add(url);
    for (const url of urls) URL.revokeObjectURL(url);
    this.files.clear();
    this.batchFiles.clear();
    this.sent.clear();
    this.retryEpoch.clear();
  }
  dismiss(key: string): void {
    if (this.controller.signal.aborted) return;
    this.retryEpoch.delete(key);
    const existing = this.value.find((item) => item.key === key);
    if (existing?.batch && existing.job && (existing.job.state === "partial" || existing.job.state === "needs_review")) {
      this.rememberBatchSentPreviews(key, existing.job);
      const load = this.loadMessage;
      const ids = messageIds(existing.job);
      if (load && ids.length > 0) void Promise.all(ids.map((id) => load(id).catch(() => {})));
    }
    const url = this.files.get(key);
    this.files.delete(key);
    this.release(url);
    const batchUrls = this.batchFiles.get(key);
    this.batchFiles.delete(key);
    if (batchUrls) for (const entry of batchUrls) this.release(entry);
    this.value = this.value.filter((item) => item.key !== key);
    this.storage.write(this.value.slice(-50));
    for (const listener of this.listeners) listener();
  }
  private rememberBatchSentPreviews(key: string, job: MediaJob): void {
    const batchResult = parseMediaBatchResult(job);
    const urls = this.batchFiles.get(key);
    if (!batchResult || !urls) return;
    for (const outcome of batchResult.items) {
      const url = urls[outcome.index];
      if (url && outcome.kind === "image" && outcome.state === "accepted" && outcome.messageId) {
        this.rememberSentPreview(outcome.messageId, url);
      }
    }
  }
  private rememberSentPreview(messageId: string, url: string): void {
    this.sent.set(messageId, url);
    if (this.sent.size > sentPreviewLimit) {
      const [oldest, oldestUrl] = this.sent.entries().next().value!;
      this.sent.delete(oldest);
      this.release(oldestUrl);
    }
  }
  /** Frees a picked file's URL once neither its bubble nor its message can show it. */
  private release(url: string | undefined): void {
    if (!url) return;
    for (const active of this.files.values()) if (active === url) return;
    for (const list of this.batchFiles.values()) for (const active of list) if (active === url) return;
    for (const active of this.sent.values()) if (active === url) return;
    URL.revokeObjectURL(url);
  }
  /** Reports whether a hub send job was created (or became uncertain), failed before submission, or was definitively refused. */
  async send(threadId: string, file: FileSource, kind: MediaKind, quality: SendQuality = "normal", reply?: PendingMediaQuote): Promise<MediaSendOutcome> {
    if (this.controller.signal.aborted) return { status: "failed_before_submission" };
    if (!threadId || !["file", "image", "video", "voice"].includes(kind)) throw new Error("Choose a conversation and attachment type.");
    if (reply && kind !== "image" && kind !== "video" && kind !== "voice") throw new Error(t("session.unsupportedQuoteSendKind"));
    validateAttachmentSource(file, kind === "voice" ? "image" : (kind as "image" | "video" | "file"));
    const key = crypto.randomUUID();
    if (file instanceof Blob && (kind === "image" || kind === "video")) this.files.set(key, URL.createObjectURL(file));
    this.value = [
      ...this.value,
      {
        key,
        threadId,
        name: file.name,
        kind,
        size: file.size,
        ...qualityFields(kind, quality),
        ...(reply ? { quote: reply.quote, ...(reply.preview ? { quotePreview: reply.preview } : {}) } : {}),
        stage: "uploading",
      },
    ];
    this.update(key, {});
    const upload = new AbortController();
    this.uploads.set(key, upload);
    let submitted = false;
    try {
      const source = await this.client.upload(
        this.account,
        file instanceof Blob ? file : new Uint8Array(await file.arrayBuffer()),
        file.name,
        file.type || "application/octet-stream",
        AbortSignal.any([upload.signal, this.controller.signal]),
      );
      if (upload.signal.aborted || this.controller.signal.aborted) return { status: "failed_before_submission" };
      this.update(key, { sourceId: source.id, stage: "submitting" });
      submitted = true;
      const job = await this.client.sendMedia(
        this.account,
        {
          threadId,
          kind,
          sourceId: source.id,
          standardSourceId: null,
          thumbnailSourceId: null,
          playSeconds: null,
          durationMs: null,
          ...qualityFields(kind, quality),
          ...(reply ? { quote: reply.quote } : {}),
        },
        key,
      );
      this.accept(key, job);
      void this.watch(key);
      return { status: "submitted" };
    } catch (error) {
      if (upload.signal.aborted) return { status: "failed_before_submission" };
      const definiteRefusal = submitted && isDefiniteAdmissionRefusal(error);
      const uncertain = submitted && !definiteRefusal;
      this.update(key, {
        stage: uncertain ? "checking" : "failed",
        uncertain,
        retrySubmission: undefined,
        ...(definiteRefusal ? { sourceId: undefined } : {}),
        error: readableError(error),
      });
      if (definiteRefusal && error instanceof NativeApiError) return { status: "refused", code: error.code };
      return uncertain ? { status: "submitted" } : { status: "failed_before_submission" };
    } finally {
      this.uploads.delete(key);
    }
  }
  /** Reports whether a hub batch send job was created (or became uncertain), failed before submission, or was definitively refused. */
  async sendBatch(
    threadId: string,
    items: readonly { file: FileSource; kind: "image" | "video" }[],
    quality: SendQuality = "normal",
    asSet = true,
    reply?: PendingMediaQuote,
  ): Promise<MediaSendOutcome> {
    if (this.controller.signal.aborted) return { status: "failed_before_submission" };
    const minItems = asSet ? 3 : 2;
    if (!threadId || items.length < minItems || items.length > 99) {
      throw new Error("Choose a conversation and valid photo/video set.");
    }
    for (const item of items) validateAttachmentSource(item.file, item.kind);
    const key = crypto.randomUUID();
    const previewUrls = items.map(({ file }) => (file instanceof Blob ? URL.createObjectURL(file) : undefined));
    if (previewUrls.some(Boolean)) this.batchFiles.set(key, previewUrls);
    const pendingItems: PendingBatchItem[] = items.map(({ file, kind }) => ({
      id: crypto.randomUUID(),
      name: file.name,
      kind,
      size: file.size,
    }));
    const totalSize = items.reduce((sum, item) => sum + item.file.size, 0);
    const hasVideo = items.some((item) => item.kind === "video");
    const hasImage = items.some((item) => item.kind === "image");
    this.value = [
      ...this.value,
      {
        key,
        threadId,
        name: items[0].file.name,
        kind: items[0].kind,
        size: totalSize,
        ...(hasVideo ? { videoQuality: quality } : {}),
        ...(hasImage && quality === "original" ? { imageQuality: "original" as const } : {}),
        ...(reply ? { quote: reply.quote, ...(reply.preview ? { quotePreview: reply.preview } : {}) } : {}),
        stage: "uploading",
        batch: {
          asSet,
          items: pendingItems,
          uploadedCount: 0,
        },
      },
    ];
    this.update(key, {});
    const upload = new AbortController();
    this.uploads.set(key, upload);
    let submitted = false;
    try {
      const requestItems: MediaBatchItem[] = [];
      const updatedItems = [...pendingItems];
      for (let index = 0; index < items.length; index += 1) {
        const { file, kind } = items[index];
        const source = await this.client.upload(
          this.account,
          file instanceof Blob ? file : new Uint8Array(await file.arrayBuffer()),
          file.name,
          file.type || "application/octet-stream",
          AbortSignal.any([upload.signal, this.controller.signal]),
        );
        if (upload.signal.aborted || this.controller.signal.aborted) return { status: "failed_before_submission" };
        updatedItems[index] = { ...updatedItems[index], sourceId: source.id };
        requestItems.push({
          kind,
          sourceId: source.id,
          ...qualityFields(kind, quality),
        });
        this.update(key, {
          batch: {
            asSet,
            items: [...updatedItems],
            uploadedCount: index + 1,
          },
        });
      }
      this.update(key, { sourceId: requestItems[0].sourceId, stage: "submitting" });
      submitted = true;
      const job = await this.client.sendMediaBatch(
        this.account,
        {
          threadId,
          asSet,
          ...(reply ? { quote: reply.quote } : {}),
          items: requestItems,
        },
        key,
      );
      this.accept(key, job);
      void this.watch(key);
      return { status: "submitted" };
    } catch (error) {
      if (upload.signal.aborted) return { status: "failed_before_submission" };
      const definiteRefusal = submitted && isDefiniteAdmissionRefusal(error);
      const uncertain = submitted && !definiteRefusal;
      this.update(key, {
        stage: uncertain ? "checking" : "failed",
        uncertain,
        retrySubmission: undefined,
        ...(definiteRefusal ? { sourceId: undefined } : {}),
        error: readableError(error),
      });
      if (definiteRefusal && error instanceof NativeApiError) return { status: "refused", code: error.code };
      return uncertain ? { status: "submitted" } : { status: "failed_before_submission" };
    } finally {
      this.uploads.delete(key);
    }
  }
  private accept(key: string, job: MediaJob): void {
    const existing = this.value.find((item) => item.key === key);
    const expectedKind = existing?.batch ? "send_batch" : "send";
    if (!job || job.accountId !== this.account || job.kind !== expectedKind || !job.id) {
      throw new Error("Attachment receipt belongs to another account.");
    }
    if (job.state === "cancelled") {
      if (existing?.batch) {
        this.rememberBatchSentPreviews(key, job);
        const load = this.loadMessage;
        const ids = messageIds(job);
        if (load && ids.length > 0) void Promise.all(ids.map((id) => load(id).catch(() => {})));
      }
      this.dismiss(key);
      return;
    }
    if (existing?.batch) {
      this.rememberBatchSentPreviews(key, job);
    } else {
      const file = this.files.get(key);
      const [messageId, ...others] = job.state === "accepted" ? messageIds(job) : [];
      const image = existing?.kind === "image";
      if (file && image && messageId && !others.length) {
        this.rememberSentPreview(messageId, file);
      }
    }
    this.update(key, {
      job,
      stage: "job",
      uncertain: job.state === "needs_review",
      retrySubmission: undefined,
      error: job.state === "failed" ? batchItemFailureText(job.reason) : undefined,
    });
  }
  /** Asks about a conversation's unfinished sends at once, for example when a sent message appears. */
  refresh(threadId: string): void {
    for (const item of this.value) if (item.threadId === threadId && item.job && !ended.has(item.job.state)) void this.poll(item.key);
  }
  private async poll(key: string): Promise<void> {
    const item = this.value.find((entry) => entry.key === key);
    if (!item?.job) return;
    const job = await this.client.job(this.account, item.job.id, this.controller.signal).catch(() => undefined);
    // Its watch keeps asking, and may have moved on meanwhile.
    if (job && this.value.includes(item) && !this.controller.signal.aborted) this.accept(key, job);
    void this.watch(key);
  }
  async check(key: string): Promise<void> {
    const item = this.value.find((entry) => entry.key === key);
    if (!item || this.controller.signal.aborted || this.retrying.has(key)) return;
    const epoch = this.retryEpoch.get(key) ?? 0;
    const hadJob = item.job;
    try {
      const job = hadJob ? await this.client.job(this.account, hadJob.id, this.controller.signal) : await this.client.sendByKey(this.account, key);
      if (this.controller.signal.aborted || this.retrying.has(key) || (this.retryEpoch.get(key) ?? 0) !== epoch) return;
      if (!this.value.some((entry) => entry.key === key)) return;
      if (!("phase" in job)) throw new Error("Expected an attachment receipt.");
      this.accept(key, job);
      // A watch may be pausing between attempts; a check tries again at once.
      const current = this.value.find((entry) => entry.key === key);
      if (this.watching.has(key) && current?.job?.state === "accepted") await this.settle(current);
      else void this.watch(key);
    } catch (error) {
      if (this.controller.signal.aborted || this.retrying.has(key) || (this.retryEpoch.get(key) ?? 0) !== epoch) return;
      const latest = this.value.find((entry) => entry.key === key);
      if (!latest || (latest.job && !hadJob)) return;
      // An accepted send stays accepted, and the hub keeps working on an unfinished one.
      const unfinished = latest.job && !ended.has(latest.job.state);
      if (latest.job?.state === "accepted" || (unfinished && !refused(error))) {
        void this.watch(key);
        return;
      }
      if (!latest.job) {
        if (isUnreceivedSendNotFound(error)) {
          if (latest.stage === "failed" && !latest.uncertain && !latest.retrySubmission) return;
          const retryable = hasUploadedSources(latest);
          this.update(key, {
            stage: "failed",
            uncertain: false,
            retrySubmission: retryable ? true : undefined,
            error: retryable ? t("session.sendNotReceivedTryAgain") : uploadGoneError(latest),
          });
          return;
        }
        this.update(key, {
          stage: "checking",
          uncertain: true,
          retrySubmission: undefined,
          error: readableError(error),
        });
        return;
      }
      this.update(key, { error: readableError(error) });
    }
  }
  private async watch(key: string): Promise<void> {
    if (this.watching.has(key)) return;
    this.watching.add(key);
    let wait = firstWait;
    let attempts = 0;
    try {
      while (!this.controller.signal.aborted) {
        const item = this.value.find((item) => item.key === key);
        if (!item?.job) return;
        if (item.job.state === "accepted") {
          if (await this.settle(item)) return;
          if (++attempts === unloadedAfter) this.update(key, { unloaded: true });
        } else if (ended.has(item.job.state)) return;
        await pause(wait, this.controller.signal);
        if (this.controller.signal.aborted) return;
        if (item.job.state === "accepted") {
          wait = Math.min(wait * 2, waitLimit);
          continue;
        }
        try {
          this.accept(key, await this.client.job(this.account, item.job.id, this.controller.signal));
          wait = firstWait;
        } catch (error) {
          // The hub keeps sending while it can't be reached, so ask again later.
          if (refused(error)) throw error;
          wait = Math.min(wait * 2, waitLimit);
        }
      }
    } catch (error) {
      this.update(key, { error: readableError(error) });
    } finally {
      this.watching.delete(key);
    }
  }
  /**
   * Removes an accepted receipt once its messages are loaded. The hub saves them
   * after it accepts the send, so a receipt without them, or a message it can't
   * return, stays and is tried again.
   */
  private async settle(item: PendingMedia): Promise<boolean> {
    if (!this.loadMessage) return true;
    try {
      const job = messageIds(item.job!).length ? item.job! : await this.client.job(this.account, item.job!.id, this.controller.signal);
      const ids = messageIds(job);
      if (!ids.length) return false;
      if (job !== item.job) this.accept(item.key, job);
      await Promise.all(ids.map((id) => this.loadMessage!(id)));
    } catch {
      return false;
    }
    if (!this.controller.signal.aborted) this.dismiss(item.key);
    return true;
  }
  async cancel(key: string): Promise<void> {
    const item = this.value.find((item) => item.key === key);
    if (!item) return;
    const upload = this.uploads.get(key);
    if (upload && !item.sourceId) {
      upload.abort();
      this.dismiss(key);
      return;
    }
    if (!item.job) return;
    try {
      this.accept(key, await this.client.cancelJob(this.account, item.job.id));
    } catch {
      // The send may have finished first, or the answer was lost.
      await this.check(key);
    }
  }
  async retry(key: string): Promise<void> {
    const item = this.value.find((entry) => entry.key === key);
    if (!item || this.controller.signal.aborted || this.retrying.has(key)) return;
    if (item.job) {
      if (!item.job.retryable || item.uncertain || item.job.state === "needs_review") return;
      try {
        this.accept(key, await this.client.retryJob(this.account, item.job.id));
        void this.watch(key);
      } catch (error) {
        // The hub may have started it and the answer was lost; asking never resends.
        await this.check(key);
        const current = this.value.find((entry) => entry.key === key);
        if (refused(error) && (current?.job?.state === "failed" || current?.job?.state === "partial")) {
          this.update(key, { error: readableError(error) });
        }
      }
      return;
    }
    if (!canRetryMediaSubmission(item)) return;
    const batchRequest = item.batch ? buildBatchMediaRequest(item) : null;
    const singleRequest = item.batch ? null : buildSingleMediaRequest(item);
    if (!batchRequest && !singleRequest) return;
    this.retryEpoch.set(key, (this.retryEpoch.get(key) ?? 0) + 1);
    this.retrying.add(key);
    this.update(key, {
      stage: "submitting",
      uncertain: false,
      retrySubmission: undefined,
      error: undefined,
    });
    try {
      const job = batchRequest
        ? await this.client.sendMediaBatch(this.account, batchRequest, key)
        : singleRequest
          ? await this.client.sendMedia(this.account, singleRequest, key)
          : undefined;
      if (!job || this.controller.signal.aborted || !this.value.some((entry) => entry.key === key)) return;
      this.accept(key, job);
      void this.watch(key);
    } catch (error) {
      if (this.controller.signal.aborted) return;
      const latest = this.value.find((entry) => entry.key === key);
      if (!latest || latest.job) return;
      if (isUploadedSourceMissing(error)) {
        await this.resolveMissingUploadOnRetry(key, error);
        return;
      }
      const definiteRefusal = isDefiniteRetrySubmissionRefusal(error, "media");
      const uncertain = !definiteRefusal;
      this.update(key, {
        stage: uncertain ? "checking" : "failed",
        uncertain,
        retrySubmission: undefined,
        ...(definiteRefusal ? clearedUploadPatch(latest) : {}),
        error: readableError(error),
      });
    } finally {
      this.retrying.delete(key);
    }
  }
  private async resolveMissingUploadOnRetry(key: string, submitError: unknown): Promise<void> {
    try {
      const existing = await this.client.sendByKey(this.account, key);
      if (this.controller.signal.aborted) return;
      const current = this.value.find((entry) => entry.key === key);
      if (!current || current.job) return;
      if ("phase" in existing) {
        this.accept(key, existing);
        void this.watch(key);
        return;
      }
      this.update(key, {
        stage: "checking",
        uncertain: true,
        retrySubmission: undefined,
        error: readableError(submitError),
      });
    } catch (checkError) {
      if (this.controller.signal.aborted) return;
      const current = this.value.find((entry) => entry.key === key);
      if (!current || current.job) return;
      if (isUnreceivedSendNotFound(checkError)) {
        this.update(key, {
          stage: "failed",
          uncertain: false,
          retrySubmission: undefined,
          ...clearedUploadPatch(current),
          error: uploadGoneError(current),
        });
        return;
      }
      this.update(key, {
        stage: "checking",
        uncertain: true,
        retrySubmission: undefined,
        error: readableError(checkError),
      });
    }
  }
}
