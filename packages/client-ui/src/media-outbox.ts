import {
  type ImageSendQuality,
  type MediaJob,
  type MediaKind,
  type NativeMessage,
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
export type MediaOutboxHooks = { onMessageCommitted?: (messageId: string) => void };
type FileSource = {
  name: string;
  type: string;
  size: number;
  arrayBuffer(): Promise<ArrayBuffer>;
};
type Storage = { read(): PendingMedia[]; write(value: PendingMedia[]): void };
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
]);
const committedIdLimit = 512;

function pendingMediaMessageIds(job: MediaJob): readonly string[] {
  const ids = (job.result as { messageIds?: string[] } | null)?.messageIds;
  return Array.isArray(ids) ? ids : [];
}

export function isPendingMediaCommitted(
  item: PendingMedia,
  messages: readonly Pick<NativeMessage, "id" | "serverId">[],
): boolean {
  const job = item.job;
  if (job?.state !== "accepted") return false;
  const ids = pendingMediaMessageIds(job);
  return ids.length > 0
    ? ids.every((id) => messages.some((message) => message.id === id))
    : !!job.serverMessageId &&
        messages.some((message) => message.serverId === job.serverMessageId);
}

/** One account owns each queue. Checking an uncertain submission never sends it again. */
export class MediaOutbox {
  private client: NativeWeChatClient;
  private account: string;
  private storage: Storage;
  private hooks?: MediaOutboxHooks;
  private value: PendingMedia[];
  private listeners = new Set<() => void>();
  private controller = new AbortController();
  private uploads = new Map<string, AbortController>();
  private watching = new Set<string>();
  private committedIds = new Set<string>();
  constructor(
    client: NativeWeChatClient,
    account: string,
    storage: Storage,
    hooks?: MediaOutboxHooks,
  ) {
    this.client = client;
    this.account = account;
    this.storage = storage;
    this.hooks = hooks;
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
    const index = this.value.findIndex((item) => item.key === key);
    if (index < 0) return;
    const next = this.value.slice();
    next[index] = { ...next[index], ...patch };
    this.value = next;
    this.persist();
  }
  private persist(): void {
    this.storage.write(this.value);
    for (const listener of this.listeners) listener();
  }
  close(): void {
    this.controller.abort();
    this.listeners.clear();
    this.committedIds.clear();
  }
  dismiss(key: string): void {
    this.prune((item) => item.key === key);
  }
  private prune(matches: (item: PendingMedia) => boolean): void {
    if (this.controller.signal.aborted || !this.value.length) return;
    const next = this.value.filter((item) => !matches(item));
    if (next.length === this.value.length) return;
    this.value = next;
    this.persist();
  }
  reconcileMessages(
    messages: readonly Pick<NativeMessage, "id" | "serverId">[],
  ): void {
    this.prune((item) => isPendingMediaCommitted(item, messages));
  }
  markMessageCommitted(messageId: string): void {
    if (!messageId || this.controller.signal.aborted) return;
    this.committedIds.delete(messageId);
    this.committedIds.add(messageId);
    if (this.committedIds.size > committedIdLimit) {
      const oldest = this.committedIds.values().next();
      if (!oldest.done) this.committedIds.delete(oldest.value);
    }
    this.prune((item) => this.isKnownCommitted(item.job));
  }
  private isKnownCommitted(job: MediaJob | undefined): boolean {
    if (job?.state !== "accepted") return false;
    const ids = pendingMediaMessageIds(job);
    return ids.length > 0 && ids.every((id) => this.committedIds.has(id));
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
    if (this.isKnownCommitted(job)) {
      this.dismiss(key);
      return;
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
      if (job.state === "accepted") await this.pruneIfProjected(key, job);
      else void this.watch(key);
    } catch (error) {
      this.update(key, { error: readableError(error) });
    }
  }
  private async pruneIfProjected(key: string, job: MediaJob): Promise<void> {
    const ids = pendingMediaMessageIds(job);
    if (
      !ids.length ||
      typeof this.client.message !== "function" ||
      this.controller.signal.aborted ||
      !this.value.some((item) => item.key === key && item.job === job)
    ) return;
    const confirmed = await Promise.all(
      ids.map(async (id) => {
        try {
          await this.client.message(this.account, id);
        } catch {
          // An accepted send may not be visible in message history yet.
          return false;
        }
        if (!this.controller.signal.aborted) this.hooks?.onMessageCommitted?.(id);
        return true;
      }),
    );
    if (this.controller.signal.aborted) return;
    // A lookup started for an older receipt must not remove a newer one.
    if (confirmed.every(Boolean))
      this.prune((item) => item.key === key && item.job === job);
  }
  private async watch(key: string): Promise<void> {
    if (this.watching.has(key)) return;
    this.watching.add(key);
    try {
      while (!this.controller.signal.aborted) {
        const item = this.value.find((item) => item.key === key);
        if (!item?.job) return;
        if (item.job.state === "accepted") {
          // Request a thread refresh; an accepted job alone is not proof.
          for (const id of pendingMediaMessageIds(item.job))
            this.hooks?.onMessageCommitted?.(id);
          return;
        }
        if (ended.has(item.job.state)) return;
        await pause(800, this.controller.signal);
        if (this.controller.signal.aborted) return;
        const job = await this.client.job(
          this.account,
          item.job.id,
          this.controller.signal,
        );
        this.accept(key, job);
      }
    } catch (error) {
      this.update(key, { error: readableError(error) });
    } finally {
      this.watching.delete(key);
    }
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
