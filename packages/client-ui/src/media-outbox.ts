import {
  NativeApiError,
  type ImageSendQuality,
  type MediaJob,
  type MediaKind,
  type NativeWeChatClient,
  type VideoSendQuality,
} from "@agent-wechat/shared";
import { pause, readableError } from "./session.ts";
import { validateAttachmentSource } from "./composer-attachments.ts";
import { t } from "./i18n.ts";

export type PendingMedia = {
  key: string;
  threadId: string;
  name: string;
  kind: MediaKind;
  size: number;
  videoQuality?: VideoSendQuality;
  imageQuality?: ImageSendQuality;
  stage:
    | "uploading"
    | "submitting"
    | "checking"
    | "failed"
    | "cancelled"
    | "job";
  sourceId?: string;
  job?: MediaJob;
  uncertain?: boolean;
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
  if (kind === "image" && quality === "original")
    return { imageQuality: "original" as const };
  return {};
}
const ended = new Set([
  "accepted",
  "failed",
  "cancelled",
  "needs_review",
  "partial",
  "unsupported",
]);
/** Pauses between checks of a send, which grow while the hub can't answer. */
const firstWait = 800;
const waitLimit = 60_000;
/** Attempts to load an accepted send's messages before the bubble offers Dismiss. */
const unloadedAfter = 5;
const sentPreviewLimit = 20;

const refused = (error: unknown) =>
  error instanceof NativeApiError && !error.retryable;

function messageIds(job: MediaJob): string[] {
  const ids = (job.result as { messageIds?: unknown } | null)?.messageIds;
  return Array.isArray(ids) ? ids : [];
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
  /** Object URLs of picked files. They stay in memory and never reach storage. */
  private files = new Map<string, string>();
  /** The same URLs by message, for showing a sent photo while it loads its own copy. */
  private sent = new Map<string, string>();
  constructor(
    client: NativeWeChatClient,
    account: string,
    storage: Storage,
    loadMessage?: LoadMessage,
  ) {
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
      for (const item of this.value)
        if (item.sourceId || item.job) void this.check(item.key);
    });
  }
  snapshot = (): PendingMedia[] => this.value;
  preview = (key: string): string | undefined => this.files.get(key);
  sentPreview = (messageId: string): string | undefined => this.sent.get(messageId);
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private update(key: string, patch: Partial<PendingMedia>): void {
    if (this.controller.signal.aborted) return;
    this.value = this.value.map((item) =>
      item.key === key ? { ...item, ...patch } : item,
    );
    this.storage.write(this.value.slice(-50));
    for (const listener of this.listeners) listener();
  }
  close(): void {
    this.controller.abort();
    this.listeners.clear();
    for (const url of [...this.files.values(), ...this.sent.values()])
      URL.revokeObjectURL(url);
    this.files.clear();
    this.sent.clear();
  }
  dismiss(key: string): void {
    if (this.controller.signal.aborted) return;
    const url = this.files.get(key);
    this.files.delete(key);
    this.release(url);
    this.value = this.value.filter((item) => item.key !== key);
    this.storage.write(this.value.slice(-50));
    for (const listener of this.listeners) listener();
  }
  /** Frees a picked file's URL once neither its bubble nor its message can show it. */
  private release(url: string | undefined): void {
    if (url && ![...this.files.values(), ...this.sent.values()].includes(url))
      URL.revokeObjectURL(url);
  }
  async send(
    threadId: string,
    file: FileSource,
    kind: MediaKind,
    quality: SendQuality = "normal",
  ): Promise<void> {
    if (this.controller.signal.aborted) return;
    if (!threadId || !["file", "image", "video", "voice"].includes(kind))
      throw new Error("Choose a conversation and attachment type.");
    validateAttachmentSource(file, kind === "voice" ? "image" : kind as "image" | "video" | "file");
    const key = crypto.randomUUID();
    if (file instanceof Blob && (kind === "image" || kind === "video"))
      this.files.set(key, URL.createObjectURL(file));
    this.value = [
      ...this.value,
      {
        key,
        threadId,
        name: file.name,
        kind,
        size: file.size,
        ...qualityFields(kind, quality),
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
      if (upload.signal.aborted || this.controller.signal.aborted) return;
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
        },
        key,
      );
      this.accept(key, job);
      void this.watch(key);
    } catch (error) {
      if (!upload.signal.aborted)
        this.update(key, {
          stage: submitted ? "checking" : "failed",
          uncertain: submitted,
          error: readableError(error),
        });
    } finally {
      this.uploads.delete(key);
    }
  }
  private accept(key: string, job: MediaJob): void {
    if (
      !job ||
      job.accountId !== this.account ||
      job.kind !== "send" ||
      !job.id
    )
      throw new Error("Attachment receipt belongs to another account.");
    if (job.state === "cancelled") {
      this.dismiss(key);
      return;
    }
    const file = this.files.get(key);
    const [messageId, ...others] = job.state === "accepted" ? messageIds(job) : [];
    const image = this.value.find((item) => item.key === key)?.kind === "image";
    if (file && image && messageId && !others.length) {
      this.sent.set(messageId, file);
      if (this.sent.size > sentPreviewLimit) {
        const [oldest, url] = this.sent.entries().next().value!;
        this.sent.delete(oldest);
        this.release(url);
      }
    }
    this.update(key, {
      job,
      stage: "job",
      uncertain: job.state === "needs_review",
      error: job.state === "failed"
        ? job.reason === "image_decode_limit"
          ? t("mediaOutbox.imageTooLargeProcessResize")
          : job.reason === "image_decode_failed"
            ? t("mediaOutbox.couldnTReadImageTry")
            : undefined
        : undefined,
    });
  }
  /** Asks about a conversation's unfinished sends at once, for example when a sent message appears. */
  refresh(threadId: string): void {
    for (const item of this.value)
      if (item.threadId === threadId && item.job && !ended.has(item.job.state))
        void this.poll(item.key);
  }
  private async poll(key: string): Promise<void> {
    const item = this.value.find((entry) => entry.key === key);
    if (!item?.job) return;
    const job = await this.client
      .job(this.account, item.job.id, this.controller.signal)
      .catch(() => undefined);
    // Its watch keeps asking, and may have moved on meanwhile.
    if (job && this.value.includes(item) && !this.controller.signal.aborted)
      this.accept(key, job);
    void this.watch(key);
  }
  async check(key: string): Promise<void> {
    const item = this.value.find((item) => item.key === key);
    if (!item || this.controller.signal.aborted) return;
    try {
      const job = item.job
        ? await this.client.job(
            this.account,
            item.job.id,
            this.controller.signal,
          )
        : await this.client.sendByKey(this.account, key);
      if (!("phase" in job)) throw new Error("Expected an attachment receipt.");
      this.accept(key, job);
      // A watch may be pausing between attempts; a check tries again at once.
      const current = this.value.find((entry) => entry.key === key);
      if (this.watching.has(key) && current?.job?.state === "accepted")
        await this.settle(current);
      else void this.watch(key);
    } catch (error) {
      // An accepted send stays accepted, and the hub keeps working on an unfinished one.
      const unfinished = item.job && !ended.has(item.job.state);
      if (item.job?.state === "accepted" || (unfinished && !refused(error)))
        void this.watch(key);
      else this.update(key, { error: readableError(error) });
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
          this.accept(
            key,
            await this.client.job(
              this.account,
              item.job.id,
              this.controller.signal,
            ),
          );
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
      const job = messageIds(item.job!).length
        ? item.job!
        : await this.client.job(
            this.account,
            item.job!.id,
            this.controller.signal,
          );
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
    const item = this.value.find((item) => item.key === key);
    if (!item?.job?.retryable || item.uncertain) return;
    try {
      this.accept(key, await this.client.retryJob(this.account, item.job.id));
      void this.watch(key);
    } catch (error) {
      // The hub may have started it and the answer was lost; asking never resends.
      await this.check(key);
      const current = this.value.find((entry) => entry.key === key);
      if (refused(error) && current?.job?.state === "failed")
        this.update(key, { error: readableError(error) });
    }
  }
}
