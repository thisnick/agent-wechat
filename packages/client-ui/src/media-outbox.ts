import {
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
/** The longest pause between attempts to load an accepted send's messages. */
const settleWaitLimit = 60_000;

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
    this.value = storage.read().map((item) =>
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
  }
  dismiss(key: string): void {
    this.value = this.value.filter((item) => item.key !== key);
    this.storage.write(this.value.slice(-50));
    for (const listener of this.listeners) listener();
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
      // An accepted send stays accepted; only its message is still to come.
      if (item.job?.state === "accepted") void this.watch(key);
      else this.update(key, { error: readableError(error) });
    }
  }
  private async watch(key: string): Promise<void> {
    if (this.watching.has(key)) return;
    this.watching.add(key);
    let wait = 800;
    try {
      while (!this.controller.signal.aborted) {
        const item = this.value.find((item) => item.key === key);
        if (!item?.job) return;
        if (item.job.state === "accepted") {
          if (await this.settle(item)) return;
        } else if (ended.has(item.job.state)) return;
        await pause(wait, this.controller.signal);
        if (this.controller.signal.aborted) return;
        if (item.job.state !== "accepted") {
          this.accept(
            key,
            await this.client.job(
              this.account,
              item.job.id,
              this.controller.signal,
            ),
          );
        } else wait = Math.min(wait * 2, settleWaitLimit);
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
      this.update(key, { stage: "cancelled" });
      return;
    }
    if (!item.job) return;
    try {
      this.accept(key, await this.client.cancelJob(this.account, item.job.id));
    } catch (error) {
      this.update(key, { error: readableError(error) });
    }
  }
  async retry(key: string): Promise<void> {
    const item = this.value.find((item) => item.key === key);
    if (!item?.job?.retryable || item.uncertain) return;
    try {
      this.accept(key, await this.client.retryJob(this.account, item.job.id));
      void this.watch(key);
    } catch (error) {
      this.update(key, { error: readableError(error) });
    }
  }
}
