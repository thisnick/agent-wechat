import type { MediaKind } from "@agent-wechat/shared";
import { isMediaQuoteRefusalCode } from "./admission-errors.ts";
import type { MediaOutbox, PendingMediaQuote, SendQuality } from "./media-outbox.ts";
import { MAX_COMPOSER_ATTACHMENTS, reviewAttachments, type ReviewedAttachment, type AttachmentLimits } from "./composer-attachments.ts";
import { isQuotableMediaAttachmentKind } from "./composer-reply.ts";
import { t } from "./i18n.ts";

export const MIN_MEDIA_SET_ITEMS = 3;
export const MAX_MEDIA_SET_ITEMS = 99;

export type StagedAttachment = ReviewedAttachment & { id: string };
export type AttachmentDraft = {
  files: readonly StagedAttachment[];
  /** One choice for every staged image and video, as in the official client. */
  quality: SendQuality;
  /** Send 3 or more staged photos and videos together as one set. Resets after sending. */
  asSet: boolean;
  submission?: string;
};
export type AttachmentBatch = AttachmentDraft & {
  account: string;
  thread: string;
  submission: string;
};
export type MediaSetEligibility = {
  mediaCount: number;
  hasOtherFiles: boolean;
  visible: boolean;
  enabled: boolean;
};

/** Whether the staged files can be sent together as one photo/video set (`asSet: true`). */
export function mediaSetEligibility(files: readonly ReviewedAttachment[]): MediaSetEligibility {
  let mediaCount = 0;
  let hasOtherFiles = false;
  for (const item of files) {
    if (item.kind === "image" || item.kind === "video") mediaCount += 1;
    else hasOtherFiles = true;
  }
  return {
    mediaCount,
    hasOtherFiles,
    visible: mediaCount >= MIN_MEDIA_SET_ITEMS,
    enabled: mediaCount >= MIN_MEDIA_SET_ITEMS && mediaCount <= MAX_MEDIA_SET_ITEMS && !hasOtherFiles,
  };
}

const empty: AttachmentDraft = { files: [], quality: "normal", asSet: false };
const key = (account: string, thread: string) => JSON.stringify([account, thread]);

/** Unsent File handles stay in memory on this connection, never in receipt storage. */
export class AttachmentDrafts {
  private value: Record<string, AttachmentDraft> = {};
  private listeners = new Set<() => void>();
  snapshot = () => this.value;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  get(account: string, thread: string): AttachmentDraft {
    return this.value[key(account, thread)] ?? empty;
  }
  private put(account: string, thread: string, draft?: AttachmentDraft) {
    this.value = { ...this.value };
    if (draft) this.value[key(account, thread)] = draft;
    else delete this.value[key(account, thread)];
    for (const listener of this.listeners) listener();
  }
  add(account: string, thread: string, files: readonly File[], supported: readonly string[], limits?: AttachmentLimits) {
    const draft = this.get(account, thread);
    if (draft.submission) throw new Error(t("attachmentDrafts.waitForCurrentMessageQueued"));
    const reviewed = reviewAttachments(files, supported, limits);
    if (draft.files.length + reviewed.length > MAX_COMPOSER_ATTACHMENTS)
      throw new Error(t("attachmentDrafts.stageUpToFiles", { limit: MAX_COMPOSER_ATTACHMENTS }));
    const nextFiles = [...draft.files, ...reviewed.map((item) => ({ ...item, id: crypto.randomUUID() }))];
    this.put(account, thread, {
      ...draft,
      files: nextFiles,
      asSet: draft.asSet && mediaSetEligibility(nextFiles).enabled,
    });
  }
  remove(account: string, thread: string, id: string) {
    const draft = this.get(account, thread);
    if (draft.submission) return;
    const files = draft.files.filter((item) => item.id !== id);
    this.put(
      account,
      thread,
      files.length
        ? {
            ...draft,
            files,
            asSet: draft.asSet && mediaSetEligibility(files).enabled,
          }
        : undefined,
    );
  }
  quality(account: string, thread: string, quality: SendQuality) {
    const draft = this.get(account, thread);
    if (!draft.submission && draft.files.length) this.put(account, thread, { ...draft, quality });
  }
  asSet(account: string, thread: string, value: boolean) {
    const draft = this.get(account, thread);
    if (draft.submission || !draft.files.length) return;
    if (value && !mediaSetEligibility(draft.files).enabled) return;
    this.put(account, thread, { ...draft, asSet: value });
  }
  claim(account: string, thread: string): AttachmentBatch | null {
    const draft = this.get(account, thread);
    if (!draft.files.length || draft.submission) return null;
    const batch = {
      ...draft,
      asSet: draft.asSet && mediaSetEligibility(draft.files).enabled,
      account,
      thread,
      submission: crypto.randomUUID(),
    };
    this.put(account, thread, batch);
    return batch;
  }
  finish(batch: AttachmentBatch, consumed: boolean): boolean {
    if (this.get(batch.account, batch.thread).submission !== batch.submission) return false; // Sign-out/connection cleanup must not resurrect a draft.
    this.put(
      batch.account,
      batch.thread,
      consumed || !batch.files.length
        ? undefined
        : {
            files: batch.files,
            quality: batch.quality,
            asSet: batch.asSet && mediaSetEligibility(batch.files).enabled,
          },
    );
    return true;
  }
  clear(account?: string) {
    this.value = account === undefined ? {} : Object.fromEntries(Object.entries(this.value).filter(([target]) => JSON.parse(target)[0] !== account));
    for (const listener of this.listeners) listener();
  }
}

export type AttachmentBatchSendResult = {
  /** True when a quoted media or media-set send reached hub submission (or became uncertain). */
  quoteSubmitted: boolean;
  /** True when the hub refused the quoted carrier specifically because of its quote target. */
  quoteRefused: boolean;
};

/**
 * Sends a staged draft as one `media_batch` set when `asSet` is checked, or individually otherwise.
 * If a quoted carrier fails before submission or is refused for a non-quote reason, the quote moves
 * to the next quotable item. If the hub refuses the quote target itself, the quote is dropped so
 * remaining items in an individual send still go out unquoted.
 */
export async function sendAttachmentBatch(
  outbox: Pick<MediaOutbox, "send"> & Partial<Pick<MediaOutbox, "sendBatch">>,
  batch: {
    thread: string;
    quality: SendQuality;
    asSet: boolean;
    files: readonly { file: File; kind: MediaKind }[];
  },
  reply?: PendingMediaQuote,
): Promise<AttachmentBatchSendResult> {
  const canSendSet =
    batch.asSet &&
    batch.files.every((item): item is { file: File; kind: "image" | "video" } => item.kind === "image" || item.kind === "video") &&
    batch.files.length >= MIN_MEDIA_SET_ITEMS;
  if (canSendSet && outbox.sendBatch) {
    const items = batch.files.filter((item): item is { file: File; kind: "image" | "video" } => item.kind === "image" || item.kind === "video");
    const outcome = await outbox.sendBatch(batch.thread, items, batch.quality, true, reply);
    if (!reply) return { quoteSubmitted: false, quoteRefused: false };
    if (outcome.status === "submitted") return { quoteSubmitted: true, quoteRefused: false };
    if (outcome.status === "refused" && isMediaQuoteRefusalCode(outcome.code)) {
      return { quoteSubmitted: false, quoteRefused: true };
    }
    return { quoteSubmitted: false, quoteRefused: false };
  }
  let pendingReply = reply;
  let quoteSubmitted = false;
  let quoteRefused = false;
  for (const item of batch.files) {
    const itemReply = pendingReply && isQuotableMediaAttachmentKind(item.kind) ? pendingReply : undefined;
    const outcome = await outbox.send(batch.thread, item.file, item.kind, batch.quality, itemReply);
    if (!itemReply) continue;
    if (outcome.status === "submitted") {
      pendingReply = undefined;
      quoteSubmitted = true;
    } else if (outcome.status === "refused" && isMediaQuoteRefusalCode(outcome.code)) {
      pendingReply = undefined;
      quoteRefused = true;
    }
  }
  return { quoteSubmitted, quoteRefused };
}
