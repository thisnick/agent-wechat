import { randomUUID } from "node:crypto";
import { openAsBlob } from "node:fs";
import { mkdtemp, open, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, extname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  NATIVE_MAX_ORDINARY_SOURCE_BYTES,
  NATIVE_MAX_SOURCE_BYTES,
  NATIVE_MAX_VIDEO_SOURCE_BYTES,
  type MediaBatchItem,
  type MediaBatchItemOutcome,
  type MediaBatchResult,
  type MediaJob,
  type MediaSendRequest,
  type NativeWeChatClient,
  type QuoteSendReference,
} from "@agent-wechat/shared";
import { nativeOutboundDelivery, submitNativeText, type NativeOutboundDelivery } from "./native-send.ts";
import type { ResolvedWeChatAccount } from "./types.ts";

const terminalJobs = new Set(["accepted", "completed", "succeeded", "available", "failed", "partial", "cancelled", "expired", "needs_review"]);
const successfulSendJobs = new Set(["accepted", "completed", "succeeded"]);

export const FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR =
  "WeChat file and voice replies require message text; send a photo, video, sticker or text to quote directly";

export type NativeMediaSendOptions = { forceDocument?: boolean; videoQuality?: "normal" | "original" };
export type NativeAttachmentSendOptions = NativeMediaSendOptions & { quote?: QuoteSendReference };
export type OutboundMediaAccess = { readFile?: (path: string) => Promise<Buffer> };

export type StagedOutboundSource = {
  kind: MediaSendRequest["kind"];
  sourceId: string;
  sourceBytes: number;
};

export class NativeMediaJobInspectionError extends Error {
  readonly code = "native_media_job_inspection_required";
  readonly retryable = false;
  readonly jobId: string;
  readonly accountId: string;
  readonly threadId: string;
  readonly idempotencyKey: string;
  readonly state: string;
  readonly reason: "status_unavailable" | "job_not_completed";
  constructor(job: MediaJob, accountId: string, threadId: string, key: string, reason: "status_unavailable" | "job_not_completed") {
    super(`Native media job ${job.id} requires inspection (${job.state}); retain the original job and idempotency key and do not automatically resend`);
    this.name = "NativeMediaJobInspectionError";
    this.jobId = job.id;
    this.accountId = accountId;
    this.threadId = threadId;
    this.idempotencyKey = key;
    this.state = job.state;
    this.reason = reason;
  }
}

/** Completed parts remain inspectable if a later attachment cannot finish. */
export class NativeMediaPayloadInspectionError extends Error {
  readonly retryable = false;
  readonly code = "native_media_payload_inspection_required";
  readonly deliveries: readonly NativeOutboundDelivery[];
  readonly pendingJob?: { jobId: string; accountId: string; threadId: string; idempotencyKey: string };
  constructor(deliveries: readonly NativeOutboundDelivery[], pendingJob?: { jobId: string; accountId: string; threadId: string; idempotencyKey: string }) {
    super("WeChat attachment batch requires inspection; retain completed receipts and do not automatically resend");
    this.name = "NativeMediaPayloadInspectionError";
    this.deliveries = deliveries;
    this.pendingJob = pendingJob;
  }
}

function mediaSendResult(job: MediaJob): Record<string, unknown> {
  return job.result && typeof job.result === "object" && !Array.isArray(job.result) ? (job.result as Record<string, unknown>) : {};
}

function mediaSendReceiptIds(job: MediaJob, audioAsVoice: boolean): string[] | undefined {
  const result = mediaSendResult(job);
  const ids = result.messageIds;
  if (
    !successfulSendJobs.has(job.state) ||
    result.profileProjection === "unknown" ||
    !Array.isArray(ids) ||
    !ids.length ||
    ids.length > 256 ||
    ids.some((id) => typeof id !== "string" || !id || id.length > 4096) ||
    new Set(ids).size !== ids.length
  )
    return undefined;
  if (audioAsVoice) {
    const chunks = result.chunks;
    if (
      !Array.isArray(chunks) ||
      !chunks.length ||
      chunks.length !== ids.length ||
      chunks.some(
        (chunk) =>
          !chunk ||
          typeof chunk !== "object" ||
          (chunk as { state?: unknown }).state !== "accepted" ||
          typeof (chunk as { serverMessageId?: unknown }).serverMessageId !== "string",
      )
    )
      return undefined;
  } else if (ids.length !== 1) return undefined;
  return ids as string[];
}

/** Acceptance precedes local receipt projection. Inspect the submitted job only. */
export async function waitNativeMediaSendReceipts(
  client: NativeWeChatClient,
  accountId: string,
  threadId: string,
  initial: MediaJob,
  audioAsVoice: boolean,
  timeoutMs = 10000,
): Promise<MediaJob> {
  if (initial.accountId !== accountId || initial.threadId !== threadId || initial.kind !== "send")
    throw Error("Native media receipt job identity mismatch; inspect the submitted job and do not resend");
  const deadline = Date.now() + Math.max(0, Math.min(timeoutMs, 120000));
  let job = initial;
  let delay = 100;
  while (successfulSendJobs.has(job.state) && !mediaSendReceiptIds(job, audioAsVoice) && Date.now() < deadline) {
    const result = mediaSendResult(job);
    if (
      ["unknown", "not_applicable"].includes(String(result.profileProjection)) ||
      (audioAsVoice &&
        Array.isArray(result.chunks) &&
        result.chunks.some((chunk) => !chunk || typeof chunk !== "object" || (chunk as { state?: unknown }).state !== "accepted"))
    )
      break;
    await new Promise((resolve) => setTimeout(resolve, Math.min(delay, Math.max(0, deadline - Date.now()))));
    const remaining = deadline - Date.now();
    if (remaining <= 0) break;
    let next: MediaJob;
    try {
      next = await client.job(accountId, initial.id, AbortSignal.timeout(remaining));
    } catch {
      break;
    }
    if (
      next.id !== initial.id ||
      next.accountId !== accountId ||
      next.threadId !== threadId ||
      next.kind !== "send" ||
      next.sourceId !== initial.sourceId ||
      (initial.serverMessageId != null && next.serverMessageId !== initial.serverMessageId)
    )
      break;
    job = next;
    delay = Math.min(delay * 2, 1000);
  }
  return job;
}

export async function waitNativeMediaStatus(
  initial: MediaJob,
  timeoutMs: number,
  signal: AbortSignal | undefined,
  assertCurrent: (() => void) | undefined,
  readStatus: (job: MediaJob, signal: AbortSignal) => Promise<MediaJob | undefined>,
): Promise<MediaJob> {
  const deadline = Date.now() + timeoutMs;
  let job = initial;
  let delay = 250;
  while (!terminalJobs.has(job.state) && Date.now() < deadline) {
    signal?.throwIfAborted();
    assertCurrent?.();
    await new Promise((resolve) => setTimeout(resolve, Math.min(delay, Math.max(0, deadline - Date.now()))));
    const remaining = deadline - Date.now();
    if (remaining <= 0) break;
    signal?.throwIfAborted();
    assertCurrent?.();
    const next = await readStatus(job, signal ? AbortSignal.any([signal, AbortSignal.timeout(remaining)]) : AbortSignal.timeout(remaining));
    if (!next) break;
    job = next;
    delay = Math.min(delay * 2, 1000);
  }
  return job;
}

export async function waitNativeMediaJob(
  client: NativeWeChatClient,
  accountId: string,
  initial: MediaJob,
  timeoutMs = 65000,
  signal?: AbortSignal,
  assertCurrent?: () => void,
): Promise<MediaJob> {
  return waitNativeMediaStatus(initial, timeoutMs, signal, assertCurrent, (job, pollSignal) => client.job(accountId, job.id, pollSignal));
}

export function validateNativeMediaSendOptions(options: NativeMediaSendOptions, audioAsVoice = false): void {
  if (options.forceDocument != null && typeof options.forceDocument !== "boolean") throw new Error("Invalid WeChat document option");
  if (options.videoQuality != null && !["normal", "original"].includes(options.videoQuality)) throw new Error("Invalid WeChat video quality");
  if (options.forceDocument && (audioAsVoice || options.videoQuality != null)) throw new Error("Document sending cannot also request voice or video quality");
}

export function canDirectQuoteMediaKind(selectedKind: MediaSendRequest["kind"]): boolean {
  return selectedKind === "image" || selectedKind === "video";
}

// Names only choose the send kind; the daemon still validates the actual bytes.
const nameMediaTypes = new Map([
  [".png", "image/png"],
  [".jpg", "image/jpeg"],
  [".jpeg", "image/jpeg"],
  [".gif", "image/gif"],
  [".webp", "image/webp"],
  [".mp4", "video/mp4"],
  [".wav", "audio/wav"],
  [".mp3", "audio/mp3"],
  [".ogg", "audio/ogg"],
  [".oga", "audio/ogg"],
  [".opus", "audio/ogg"],
  [".m4a", "audio/m4a"],
  [".flac", "audio/flac"],
  [".aac", "audio/aac"],
  [".caf", "audio/x-caf"],
  [".amr", "audio/amr"],
]);

function mediaTypeForName(filename: string): string {
  return nameMediaTypes.get(extname(filename).toLowerCase()) ?? "application/octet-stream";
}

function outboundMediaKind(mime: string, audioAsVoice: boolean, options: NativeMediaSendOptions): MediaSendRequest["kind"] {
  if (options.forceDocument) return "file";
  if (audioAsVoice && !mime.startsWith("audio/")) throw new Error("Voice sending requires an explicit audio attachment");
  const selected = audioAsVoice ? "voice" : mime.startsWith("image/") ? "image" : mime.startsWith("video/") ? "video" : "file";
  if (options.videoQuality != null && selected !== "video") throw new Error("Video quality requires a video attachment");
  return selected;
}

function localOutboundSource(mediaUrl: string, audioAsVoice: boolean, options: NativeMediaSendOptions) {
  const path = mediaUrl.startsWith("file:") ? new URL(mediaUrl) : mediaUrl;
  const filename = basename(path instanceof URL ? path.pathname : path);
  const mime = mediaTypeForName(filename);
  return { path, filename, mime, kind: outboundMediaKind(mime, audioAsVoice, options) };
}

/** Classify a known local URL for reply validation without enforcing unrelated media option errors. */
export function classifyLocalReplyMediaKind(mediaUrl: string, audioAsVoice = false, forceDocument = false): MediaSendRequest["kind"] | undefined {
  if (forceDocument) return "file";
  if (audioAsVoice) return "voice";
  if (/^https?:/.test(mediaUrl)) return undefined;
  const path = mediaUrl.startsWith("file:") ? new URL(mediaUrl) : mediaUrl;
  const filename = basename(path instanceof URL ? path.pathname : path);
  const mime = mediaTypeForName(filename);
  return mime.startsWith("image/") ? "image" : mime.startsWith("video/") ? "video" : "file";
}

/** True when 2+ attachments can be staged and submitted as one photo/video media_batch. */
export function canBatchOutboundUrls(urls: readonly string[], audioAsVoice = false, options: NativeMediaSendOptions = {}): boolean {
  if (urls.length < 2 || options.forceDocument || audioAsVoice || options.videoQuality != null) return false;
  return urls.every((url) => {
    const localKind = classifyLocalReplyMediaKind(url, false, false);
    return localKind === undefined || canDirectQuoteMediaKind(localKind);
  });
}

function outboundSourceLimit(account: ResolvedWeChatAccount, selectedKind: MediaSendRequest["kind"]): number {
  return Math.min(
    account.mediaMaxMb * 1024 * 1024,
    selectedKind === "file" ? NATIVE_MAX_SOURCE_BYTES : selectedKind === "video" ? NATIVE_MAX_VIDEO_SOURCE_BYTES : NATIVE_MAX_ORDINARY_SOURCE_BYTES,
  );
}

async function stageNativeOutboundSource(
  client: NativeWeChatClient,
  account: ResolvedWeChatAccount,
  mediaUrl: string,
  audioAsVoice: boolean,
  options: NativeMediaSendOptions,
  beforeSend?: () => Promise<void>,
  mediaAccess?: OutboundMediaAccess,
  onKindResolved?: (selectedKind: MediaSendRequest["kind"]) => void,
): Promise<StagedOutboundSource> {
  const nativeAccount = account.native;
  if (!nativeAccount) throw new Error("No native daemon configured");
  // Classify local files before the dispatch mark, so an unsupported pairing fails as not sent.
  const local = /^https?:/.test(mediaUrl) ? undefined : localOutboundSource(mediaUrl, audioAsVoice, options);
  if (local) onKindResolved?.(local.kind);
  await beforeSend?.();
  let filename: string;
  let mime: string;
  let selectedKind: MediaSendRequest["kind"];
  let sourceBytes: number;
  let source: Awaited<ReturnType<NativeWeChatClient["upload"]>>;
  let temporary: string | undefined;
  const accountId = nativeAccount.accountId;
  try {
    let blob: Blob;
    if (!local) {
      const response = await fetch(mediaUrl, { redirect: "error", signal: AbortSignal.timeout(60 * 60000) });
      if (!response.ok) throw new Error(`Native outbound source unavailable (${response.status})`);
      filename = basename(new URL(mediaUrl).pathname) || "attachment";
      // Servers often label audio such as .opus generically; fall back to the name, as for local files.
      const declared = response.headers.get("content-type")?.split(";")[0].trim().toLowerCase();
      mime = declared && declared !== "application/octet-stream" ? declared : mediaTypeForName(filename);
      try {
        selectedKind = outboundMediaKind(mime, audioAsVoice, options);
        onKindResolved?.(selectedKind);
      } catch (error) {
        await response.body?.cancel();
        throw error;
      }
      const max = outboundSourceLimit(account, selectedKind);
      const length = response.headers.get("content-length");
      if (length && (!/^\d+$/.test(length) || Number(length) > max)) {
        await response.body?.cancel();
        throw new Error("Native outbound source exceeds configured size");
      }
      const reader = response.body?.getReader();
      if (!reader) throw new Error("Native outbound source has no bytes");
      let path: string;
      let file: Awaited<ReturnType<typeof open>> | undefined;
      let size = 0;
      try {
        temporary = await mkdtemp(join(tmpdir(), "wechat-outbound-"));
        path = join(temporary, "source");
        file = await open(path, "wx", 0o600);
        while (true) {
          const { value, done } = await reader.read();
          if (done) break;
          size += value.byteLength;
          if (size > max) throw new Error("Native outbound source exceeds configured size");
          await file.writeFile(value);
        }
        if (!size || (length && size !== Number(length))) throw new Error("Native outbound source length mismatch");
      } finally {
        await reader.cancel().catch(() => {});
        reader.releaseLock();
        await file?.close();
      }
      blob = await openAsBlob(path, { type: mime });
    } else if (mediaAccess?.readFile) {
      ({ filename, mime, kind: selectedKind } = local);
      // This host-bound reader owns the SSH/node path and its authorization.
      // A failure must propagate; the same path on the gateway is unrelated.
      const bytes = await mediaAccess.readFile(local.path instanceof URL ? fileURLToPath(local.path) : local.path);
      const max = outboundSourceLimit(account, selectedKind);
      if (!bytes.byteLength || bytes.byteLength > max) throw new Error("Native outbound source exceeds selected media kind size");
      blob = new Blob([new Uint8Array(bytes)], { type: mime });
    } else {
      ({ filename, mime, kind: selectedKind } = local);
      const max = outboundSourceLimit(account, selectedKind);
      const file = await open(local.path, "r");
      let size: number;
      try {
        const stat = await file.stat();
        if (!stat.isFile() || !stat.size || stat.size > max) throw new Error("Native outbound source must be a bounded regular file");
        size = stat.size;
      } finally {
        await file.close();
      }
      blob = await openAsBlob(local.path, { type: mime });
      if (blob.size !== size) throw new Error("Native outbound source changed before staging");
    }
    sourceBytes = blob.size;
    if (sourceBytes > outboundSourceLimit(account, selectedKind)) throw new Error("Native outbound source exceeds selected media kind size");
    await beforeSend?.();
    source = await client.upload(accountId, blob, filename, mime);
  } finally {
    if (temporary) await rm(temporary, { recursive: true, force: true });
  }
  return { kind: selectedKind, sourceId: source.id, sourceBytes };
}

async function submitStagedNativeAttachment(
  client: NativeWeChatClient,
  accountId: string,
  threadId: string,
  staged: StagedOutboundSource,
  audioAsVoice: boolean,
  key: string,
  beforeSend?: () => Promise<void>,
  options: NativeAttachmentSendOptions = {},
): Promise<NativeOutboundDelivery> {
  if (options.quote && !canDirectQuoteMediaKind(staged.kind)) throw new Error(FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR);
  const input: MediaSendRequest = {
    threadId,
    kind: staged.kind,
    sourceId: staged.sourceId,
    standardSourceId: null,
    thumbnailSourceId: null,
    playSeconds: null,
    durationMs: null,
    ...(staged.kind === "image" ? { imageQuality: "original" as const } : {}),
    ...(staged.kind === "video" ? { videoQuality: options.videoQuality ?? "normal" } : {}),
    ...(options.quote ? { quote: options.quote } : {}),
  };
  await beforeSend?.();
  const waitMs = audioAsVoice
    ? 25 * 60000
    : staged.kind === "image" || staged.kind === "video" || (staged.kind === "file" && staged.sourceBytes > NATIVE_MAX_ORDINARY_SOURCE_BYTES)
      ? 60 * 60000
      : 65000;
  const submitted = await client.sendMedia(accountId, input, key);
  let job: MediaJob;
  try {
    job = await waitNativeMediaJob(client, accountId, submitted, waitMs);
  } catch {
    // Keep only the known intent identity: transport errors may contain URLs,
    // response content or credentials, and cannot authorize another submission.
    throw new NativeMediaJobInspectionError(submitted, accountId, threadId, key, "status_unavailable");
  }
  if (successfulSendJobs.has(job.state))
    job = await waitNativeMediaSendReceipts(client, accountId, threadId, job, audioAsVoice, staged.kind === "image" ? 120000 : 10000);
  if (!successfulSendJobs.has(job.state)) throw new NativeMediaJobInspectionError(job, accountId, threadId, key, "job_not_completed");
  const result = mediaSendResult(job);
  const chunks = Array.isArray(result.chunks)
    ? (result.chunks.filter((chunk) => chunk && typeof chunk === "object") as Array<{ state?: string; serverMessageId?: string }>)
    : [];
  const serverIds = audioAsVoice
    ? chunks.flatMap((chunk) => (chunk.state === "accepted" && typeof chunk.serverMessageId === "string" ? [chunk.serverMessageId] : []))
    : job.serverMessageId
      ? [job.serverMessageId]
      : undefined;
  return nativeOutboundDelivery(client, accountId, threadId, mediaSendReceiptIds(job, audioAsVoice), { jobId: job.id, state: job.state, serverIds });
}

function batchSendReceipts(job: MediaJob, staged: readonly StagedOutboundSource[]): { messageIds: string[]; serverIds: string[] } | undefined {
  if (!successfulSendJobs.has(job.state) || !job.result || typeof job.result !== "object" || Array.isArray(job.result)) return undefined;
  const raw = job.result as Partial<MediaBatchResult>;
  if (!Array.isArray(raw.items) || raw.items.length !== staged.length) return undefined;
  const messageIds: string[] = [];
  const serverIds: string[] = [];
  for (const [index, entry] of raw.items.entries()) {
    const item = entry as Partial<MediaBatchItemOutcome> | null | undefined;
    if (
      !item ||
      typeof item !== "object" ||
      item.index !== index ||
      item.kind !== staged[index].kind ||
      item.state !== "accepted" ||
      typeof item.sourceId !== "string" ||
      !item.sourceId ||
      typeof item.messageId !== "string" ||
      !item.messageId ||
      item.messageId.length > 4096 ||
      typeof item.serverMessageId !== "string" ||
      !item.serverMessageId
    )
      return undefined;
    messageIds.push(item.messageId);
    serverIds.push(item.serverMessageId);
  }
  if (new Set(messageIds).size !== staged.length) return undefined;
  return { messageIds, serverIds };
}

async function submitStagedNativeMediaBatch(
  client: NativeWeChatClient,
  accountId: string,
  threadId: string,
  staged: readonly StagedOutboundSource[],
  key: string,
  beforeSend?: () => Promise<void>,
  quote?: QuoteSendReference,
): Promise<NativeOutboundDelivery> {
  if (staged.length < 2 || staged.some((item) => !canDirectQuoteMediaKind(item.kind))) {
    throw new Error("WeChat media batches require at least two photos or videos");
  }
  const items: MediaBatchItem[] = staged.map((item) => ({
    kind: item.kind,
    sourceId: item.sourceId,
    ...(item.kind === "image" ? { imageQuality: "original" as const } : {}),
    ...(item.kind === "video" ? { videoQuality: "normal" as const } : {}),
  }));
  await beforeSend?.();
  const submitted = await client.sendMediaBatch(accountId, { threadId, items, ...(quote ? { quote } : {}) }, key);
  if (submitted.accountId !== accountId || submitted.threadId !== threadId || submitted.kind !== "send_batch") {
    throw new NativeMediaJobInspectionError(submitted, accountId, threadId, key, "job_not_completed");
  }
  let job: MediaJob;
  try {
    job = await waitNativeMediaJob(client, accountId, submitted, 60 * 60000);
  } catch {
    throw new NativeMediaJobInspectionError(submitted, accountId, threadId, key, "status_unavailable");
  }
  if (job.id !== submitted.id || job.accountId !== accountId || job.threadId !== threadId || job.kind !== "send_batch") {
    throw new NativeMediaJobInspectionError(submitted, accountId, threadId, key, "status_unavailable");
  }
  if (!successfulSendJobs.has(job.state)) {
    throw new NativeMediaJobInspectionError(job, accountId, threadId, key, "job_not_completed");
  }
  const receipts = batchSendReceipts(job, staged);
  return nativeOutboundDelivery(client, accountId, threadId, receipts?.messageIds, {
    jobId: job.id,
    state: job.state,
    serverIds: receipts?.serverIds,
  });
}

export async function sendNativeAttachment(
  client: NativeWeChatClient,
  account: ResolvedWeChatAccount,
  threadId: string,
  mediaUrl: string,
  audioAsVoice = false,
  key: string = randomUUID(),
  beforeSend?: () => Promise<void>,
  options: NativeAttachmentSendOptions = {},
  mediaAccess?: OutboundMediaAccess,
): Promise<NativeOutboundDelivery> {
  validateNativeMediaSendOptions(options, audioAsVoice);
  const nativeAccount = account.native;
  if (!nativeAccount) throw new Error("No native daemon configured");
  const staged = await stageNativeOutboundSource(
    client,
    account,
    mediaUrl,
    audioAsVoice,
    options,
    beforeSend,
    mediaAccess,
    options.quote
      ? (selectedKind) => {
          if (!canDirectQuoteMediaKind(selectedKind)) throw new Error(FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR);
        }
      : undefined,
  );
  return submitStagedNativeAttachment(client, nativeAccount.accountId, threadId, staged, audioAsVoice, key, beforeSend, options);
}

/**
 * Stage and submit one or more attachments plus optional caption text, placing a resolved quote on
 * photo/video media (or on the first item of a photo/video media_batch) and falling back to quoting
 * the follow-up text for file or voice attachments.
 */
export async function deliverNativeMediaPayload(params: {
  client: NativeWeChatClient;
  account: ResolvedWeChatAccount;
  threadId: string;
  text: string;
  mediaUrls: readonly string[];
  audioAsVoice?: boolean;
  options?: NativeMediaSendOptions;
  quote?: QuoteSendReference;
  mediaKey: (index: number) => string;
  textKey: () => string;
  beforeAttachmentSend?: () => Promise<void>;
  beforeTextSend?: () => Promise<void>;
  onPartDelivered?: (delivery: NativeOutboundDelivery) => Promise<void> | void;
  mediaAccess?: OutboundMediaAccess;
}): Promise<NativeOutboundDelivery> {
  const nativeAccount = params.account.native;
  if (!nativeAccount) throw new Error("No native daemon configured");
  const accountId = nativeAccount.accountId;
  const audioAsVoice = params.audioAsVoice === true;
  const options = params.options ?? {};
  validateNativeMediaSendOptions(options, audioAsVoice);
  const urls = params.mediaUrls;
  if (!urls.length || urls.length > 16) throw new Error("Native reply media count exceeds its bound");
  const hasText = params.text.trim().length > 0;
  const rejectNonDirectQuote =
    params.quote && !hasText
      ? (selectedKind: MediaSendRequest["kind"]) => {
          if (!canDirectQuoteMediaKind(selectedKind)) throw new Error(FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR);
        }
      : undefined;

  // Validate all local URLs before the dispatch mark or typing begins.
  for (const url of urls) {
    if (!/^https?:/.test(url)) localOutboundSource(url, audioAsVoice, options);
  }

  if (urls.length === 1) {
    const staged = await stageNativeOutboundSource(
      params.client,
      params.account,
      urls[0],
      audioAsVoice,
      options,
      params.beforeAttachmentSend,
      params.mediaAccess,
      rejectNonDirectQuote,
    );
    const quoteMedia = Boolean(params.quote && canDirectQuoteMediaKind(staged.kind));
    const result = await submitStagedNativeAttachment(
      params.client,
      accountId,
      params.threadId,
      staged,
      audioAsVoice,
      params.mediaKey(0),
      params.beforeAttachmentSend,
      quoteMedia ? { ...options, quote: params.quote } : options,
    );
    if (hasText && result.meta.outcome !== "unknown") {
      await params.beforeTextSend?.();
      await submitNativeText(
        params.client,
        accountId,
        params.threadId,
        params.text,
        params.textKey(),
        !quoteMedia && params.quote ? { quote: params.quote } : undefined,
      );
    }
    return result;
  }

  if (canBatchOutboundUrls(urls, audioAsVoice, options)) {
    const staged: StagedOutboundSource[] = [];
    for (const url of urls) {
      staged.push(
        await stageNativeOutboundSource(
          params.client,
          params.account,
          url,
          false,
          options,
          params.beforeAttachmentSend,
          params.mediaAccess,
          rejectNonDirectQuote,
        ),
      );
    }
    if (staged.every((item) => canDirectQuoteMediaKind(item.kind))) {
      const result = await submitStagedNativeMediaBatch(
        params.client,
        accountId,
        params.threadId,
        staged,
        params.mediaKey(0),
        params.beforeAttachmentSend,
        params.quote,
      );
      if (hasText && result.meta.outcome !== "unknown") {
        await params.beforeTextSend?.();
        await submitNativeText(params.client, accountId, params.threadId, params.text, params.textKey());
      }
      return result;
    }
    if (params.quote && !hasText) throw new Error(FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR);
    return submitSequentialStagedAttachments(params, accountId, staged, audioAsVoice, options, hasText);
  }

  if (params.quote && !hasText) throw new Error(FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR);
  const deliveries: NativeOutboundDelivery[] = [];
  for (const [index, url] of urls.entries()) {
    let delivered: NativeOutboundDelivery;
    try {
      const staged = await stageNativeOutboundSource(
        params.client,
        params.account,
        url,
        audioAsVoice,
        options,
        params.beforeAttachmentSend,
        params.mediaAccess,
      );
      delivered = await submitStagedNativeAttachment(
        params.client,
        accountId,
        params.threadId,
        staged,
        audioAsVoice,
        params.mediaKey(index),
        params.beforeAttachmentSend,
        options,
      );
    } catch (error) {
      if (!deliveries.length) throw error;
      throw new NativeMediaPayloadInspectionError(
        deliveries,
        error instanceof NativeMediaJobInspectionError
          ? { jobId: error.jobId, accountId: error.accountId, threadId: error.threadId, idempotencyKey: error.idempotencyKey }
          : undefined,
      );
    }
    deliveries.push(delivered);
    if (params.onPartDelivered) {
      try {
        await params.onPartDelivered(delivered);
      } catch {
        throw new NativeMediaPayloadInspectionError(deliveries);
      }
    }
    if (delivered.meta.outcome === "unknown") break;
  }
  return finishSequentialDeliveries(params, accountId, deliveries, hasText);
}

async function submitSequentialStagedAttachments(
  params: Parameters<typeof deliverNativeMediaPayload>[0],
  accountId: string,
  staged: readonly StagedOutboundSource[],
  audioAsVoice: boolean,
  options: NativeMediaSendOptions,
  hasText: boolean,
): Promise<NativeOutboundDelivery> {
  const deliveries: NativeOutboundDelivery[] = [];
  for (const [index, item] of staged.entries()) {
    let delivered: NativeOutboundDelivery;
    try {
      delivered = await submitStagedNativeAttachment(
        params.client,
        accountId,
        params.threadId,
        item,
        audioAsVoice,
        params.mediaKey(index),
        params.beforeAttachmentSend,
        options,
      );
    } catch (error) {
      if (!deliveries.length) throw error;
      throw new NativeMediaPayloadInspectionError(
        deliveries,
        error instanceof NativeMediaJobInspectionError
          ? { jobId: error.jobId, accountId: error.accountId, threadId: error.threadId, idempotencyKey: error.idempotencyKey }
          : undefined,
      );
    }
    deliveries.push(delivered);
    if (params.onPartDelivered) {
      try {
        await params.onPartDelivered(delivered);
      } catch {
        throw new NativeMediaPayloadInspectionError(deliveries);
      }
    }
    if (delivered.meta.outcome === "unknown") break;
  }
  return finishSequentialDeliveries(params, accountId, deliveries, hasText);
}

async function finishSequentialDeliveries(
  params: Parameters<typeof deliverNativeMediaPayload>[0],
  accountId: string,
  deliveries: readonly NativeOutboundDelivery[],
  hasText: boolean,
): Promise<NativeOutboundDelivery> {
  const first = deliveries[0];
  const anyUnknown = deliveries.some((part) => part.meta.outcome === "unknown");
  if (hasText && !anyUnknown) {
    await params.beforeTextSend?.();
    await submitNativeText(params.client, accountId, params.threadId, params.text, params.textKey(), params.quote ? { quote: params.quote } : undefined);
  }
  return {
    ...first,
    ...(deliveries.length > 1
      ? {
          meta: {
            ...first.meta,
            parts: deliveries,
            retryable: false,
            ...(anyUnknown ? { outcome: "unknown", receiptState: "needs_review" } : {}),
          },
        }
      : {}),
  };
}
