import { createHash } from "node:crypto";
import { basename } from "node:path";
import { saveMediaStream } from "openclaw/plugin-sdk/media-store";
import { NATIVE_MAX_SOURCE_BYTES, NativeApiError, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import type { MediaJob, MediaVariant, NativeMessage, NativeWeChatClient } from "@agent-wechat/shared";
import { saveManagedAttachment, saveManagedAttachmentBytes, saveVerifiedManagedAttachmentStream } from "./attachment-store.ts";
import { renderAttachmentBody, type WeChatAttachment } from "./media-delivery.ts";
import type { NativeSuppliedAsset } from "./native-consumer-state.ts";
import type { ResolvedWeChatAccount } from "./types.ts";
import { nativeRecallInfo } from "./native-recall-state.ts";
import { renderEmbeddedQuote, withMediaReplyAttribution } from "./native-quote.ts";
import { formatNativeSummary } from "./native-summary.ts";
import { kind, prepareImageRepresentation, select } from "./native-media-select.ts";
import { waitNativeMediaStatus } from "./native-media-send.ts";

const terminalIdentityErrors = new Set(["media_identity_unavailable", "media_source_changed"]);
async function incomingMediaJobStatus(
  client: NativeWeChatClient,
  accountId: string,
  jobId: string,
  assetId: string | undefined,
  signal: AbortSignal | undefined,
  assertCurrent: () => void,
): Promise<MediaJob | undefined> {
  let job: MediaJob;
  // Only this known job's read may become pending. Scope, identity and integrity
  // failures stay outside the transport catch, and no transfer is resubmitted.
  assertCurrent();
  try {
    job = await client.job(accountId, jobId, signal);
  } catch (error) {
    assertCurrent();
    if (
      error instanceof NativeApiError
        ? error.retryable && !terminalIdentityErrors.has(error.code) && error.code !== "message_recalled"
        : error instanceof TypeError || (error instanceof DOMException && ["TimeoutError", "NetworkError", "AbortError"].includes(error.name))
    )
      return undefined;
    throw error;
  }
  assertCurrent();
  if (job.id !== jobId || job.accountId !== accountId || job.kind !== "download" || (assetId != null && job.assetId != null && job.assetId !== assetId))
    throw Error("Native download job identity does not match its attachment");
  return job;
}
export type NativePreparedMedia = {
  body: string;
  attachment?: WeChatAttachment;
  mediaPath?: string;
  mediaMime?: string;
  suppliedAssets?: NativeSuppliedAsset[];
  pending: boolean;
  jobId?: string;
  retryable?: boolean;
  reason?: string;
  variant?: MediaVariant;
  quote?: { state: string; messageId?: string; senderId?: string; type?: number };
};
export type NativePrepareMediaParams = {
  client: NativeWeChatClient;
  account: ResolvedWeChatAccount;
  message: NativeMessage;
  core: any;
  cfg?: any;
  waitMs?: number;
  download?: boolean;
  quality?: MediaVariant;
  signal?: AbortSignal;
  assertCurrent?: () => void;
  beforeMediaAccess?: () => Promise<void>;
  allowQuotedMessage?: (message: Pick<NativeMessage, "senderId" | "direction">) => Promise<boolean>;
  saveMediaStream?: typeof saveMediaStream;
  /** The media tools set this to retrieve a Channels card's video instead of its cover. Inbound delivery never does. */
  channelsVideo?: boolean;
  /** The media tools set this so a failed download the hub can renew starts one fresh transfer. Inbound delivery never
   * does: it reports the earlier failure instead of fetching again on every delivery. */
  renewFailed?: boolean;
};
async function prepareNativeLink(params: NativePrepareMediaParams, summaryBody?: string): Promise<NativePreparedMedia> {
  const { message } = params;
  const link = message.link!;
  // A Channels card's own title and address are WeChat's upgrade notice; the daemon's body
  // describes the post instead. Its video is fetched only when the agent asks for it.
  const channels = message.appMessageType === 51;
  const body = (
    summaryBody
      ? [summaryBody]
      : channels
        ? [
            message.body?.trim() || "[Channels]",
            message.body?.startsWith("[Channels video]") ? "[Video not downloaded: call wechat_media with this message's ID to retrieve it]" : undefined,
          ]
        : [`[Link]${link.title ? ` ${link.title}` : ""}`, link.description, link.url]
  )
    .filter(Boolean)
    .join("\n")
    .slice(0, 65536);
  const unavailable = (status: "unsupported" | "unavailable", reason?: string): NativePreparedMedia => ({
    body: `${body}\n[Link preview ${status}]`,
    pending: false,
    retryable: false,
    reason,
    attachment: { kind: "image", status, filename: "link-preview" },
  });
  if (params.quality && !["best", "thumbnail"].includes(params.quality)) return unavailable("unsupported", "unsupported_media_variant");
  let prepared: NativePreparedMedia;
  try {
    // Only the renderer changes. The daemon re-parses the stored card using
    // this parent message ID and owns its thumbnail transfer plan.
    prepared = await prepareNativeAttachment({
      ...params,
      quality: "thumbnail",
      message: { ...message, type: 3, appMessageType: undefined, quote: undefined, link: undefined, summary: undefined },
    });
  } catch (error) {
    params.signal?.throwIfAborted();
    params.assertCurrent?.();
    if (!(error instanceof NativeApiError)) throw error;
    if (terminalIdentityErrors.has(error.code) || error.code === "message_recalled") throw error;
    return { ...unavailable("unavailable", error.code), retryable: error.retryable };
  }
  if (prepared.reason === "message_recalled" || terminalIdentityErrors.has(prepared.reason ?? "")) return prepared;
  // A thumbnail is optional: a queued or failed preview must not hold the
  // card's title, description and URL behind media retries.
  return {
    ...prepared,
    body: `${body}\n[Link preview]\n${prepared.body}`,
    pending: false,
    ...(prepared.pending ? { attachment: { kind: "image" as const, status: "pending" as const, filename: "link-preview" } } : {}),
  };
}
/**
 * A shared sticker (49/8) reaches the model as an image, like a sticker message. The daemon
 * re-reads the stored card by message ID and owns its sticker's transfer plan. A card whose
 * sticker the daemon can't plan is an unavailable image rather than a failed turn.
 */
async function prepareNativeSharedSticker(params: NativePrepareMediaParams): Promise<NativePreparedMedia> {
  const sticker = { ...params.message, type: WECHAT_MESSAGE_TYPE.STICKER, appMessageType: undefined, quote: undefined, link: undefined, summary: undefined };
  try {
    return await prepareNativeAttachment({ ...params, message: sticker });
  } catch (error) {
    params.signal?.throwIfAborted();
    params.assertCurrent?.();
    if (!(error instanceof NativeApiError) || terminalIdentityErrors.has(error.code) || error.code === "message_recalled") throw error;
    const attachment: WeChatAttachment = { kind: "image", status: error.retryable ? "unavailable" : "unsupported", filename: "shared-sticker" };
    return { body: renderAttachmentBody("", attachment), attachment, pending: false, retryable: error.retryable, reason: error.code };
  }
}
async function prepareNativeQuote(params: NativePrepareMediaParams): Promise<NativePreparedMedia> {
  const { message } = params;
  const guard = () => {
    params.signal?.throwIfAborted();
    params.assertCurrent?.();
  };
  guard();
  const author = { senderId: message.quote?.senderId ?? null, direction: message.quote?.direction ?? null };
  const permitted = !message.quote || !params.allowQuotedMessage || (await params.allowQuotedMessage(author));
  guard();
  const rendered = renderEmbeddedQuote(message, permitted);
  if (!rendered.image)
    return {
      body: rendered.body,
      quote: rendered.quote,
      pending: false,
      retryable: false,
      ...(rendered.quote.state === "recalled" ? { reason: "message_recalled" } : {}),
    };
  const beforeMediaAccess = async () => {
    await params.beforeMediaAccess?.();
    guard();
    if (params.allowQuotedMessage && !(await params.allowQuotedMessage(author))) throw Error("Quoted message is no longer permitted");
    guard();
  };
  // The received parent owns the descriptor, cache identity and transfer plan.
  const prepared = await prepareNativeAttachment({
    ...params,
    message: { ...message, type: 3, appMessageType: undefined, quote: undefined, link: undefined, summary: undefined },
    beforeMediaAccess,
  });
  if (prepared.reason === "message_recalled" || terminalIdentityErrors.has(prepared.reason ?? "")) return prepared;
  return {
    ...prepared,
    body: renderEmbeddedQuote(message, true, prepared.body).body,
    quote: rendered.quote,
    pending: false,
    ...(prepared.pending ? { attachment: { kind: "image" as const, status: "pending" as const, filename: "quoted-image" } } : {}),
  };
}
export async function prepareNativeAttachment(params: NativePrepareMediaParams): Promise<NativePreparedMedia> {
  try {
    return await withMediaReplyAttribution(params, await prepareNativeAttachmentInput(params));
  } catch (error) {
    params.signal?.throwIfAborted();
    params.assertCurrent?.();
    if (!(error instanceof NativeApiError) || !terminalIdentityErrors.has(error.code)) throw error;
    if (params.message.type === 49 && params.message.appMessageType === 57)
      return {
        body: `${(params.message.body ?? "").slice(0, 16384)}\n[Quoted message unavailable: stored source identity could not be verified]`,
        quote: { state: "unavailable" },
        pending: false,
        retryable: false,
        reason: error.code,
      };
    const attachment: WeChatAttachment = { kind: kind(params.message.type) ?? "file", filename: "attachment", status: "unavailable" };
    return { body: renderAttachmentBody("", attachment), attachment, pending: false, retryable: false, reason: error.code };
  }
}
async function prepareNativeAttachmentInput(params: NativePrepareMediaParams): Promise<NativePreparedMedia> {
  const { client, account, message, core } = params;
  const attachmentKind = kind(message.type);
  const guard = () => {
    params.signal?.throwIfAborted();
    params.assertCurrent?.();
  };
  guard();
  if (nativeRecallInfo(message)) return { body: "[Message recalled]", pending: false, retryable: false, reason: "message_recalled" };
  const authorize = async () => {
    guard();
    await params.beforeMediaAccess?.();
    guard();
  };
  if (message.type === 49 && message.appMessageType === 57) return prepareNativeQuote(params);
  if (message.type === 48) return { body: message.location && message.body ? message.body.slice(0, 32768) : "[Location unavailable]", pending: false };
  if (message.summary) {
    const formatted = formatNativeSummary(message.summary, message.body);
    if (
      (message.summary.kind === "official_account_articles" || message.summary.kind === "template_notification") &&
      message.type === 49 &&
      [3, 4, 5, 51].includes(message.appMessageType ?? 0) &&
      message.link
    ) {
      return prepareNativeLink(params, formatted);
    }
    return { body: formatted.slice(0, 32768), pending: false };
  }
  if (message.type === 49 && [1, 17, 74, 87].includes(message.appMessageType ?? 0))
    return { body: message.body?.slice(0, 32768) || "[Shared text unavailable]", pending: false };
  if (message.type === 49 && (message.appMessageType === 19 || (message.appMessageType === 40 && message.body?.trim())))
    return { body: message.body?.slice(0, 65536) || "[Forwarded chat history unavailable]", pending: false };
  if (message.type === 49 && message.appMessageType === 51 && message.link && params.channelsVideo && (params.quality ?? "best") !== "thumbnail") {
    // The daemon re-reads the stored card by message ID and owns the video's transfer plan.
    // "best" would accept the already-cached cover; the video is the normal-quality asset.
    const prepared = await prepareNativeAttachment({
      ...params,
      channelsVideo: false,
      quality: "normal",
      message: { ...message, type: 43, appMessageType: undefined, quote: undefined, link: undefined },
    });
    return { ...prepared, body: `${message.body?.trim() || "[Channels video]"}\n${prepared.body}`.slice(0, 65536) };
  }
  if (message.type === 49 && [3, 4, 5, 51].includes(message.appMessageType ?? 0) && message.link) return prepareNativeLink(params);
  if (message.type === WECHAT_MESSAGE_TYPE.APP && message.appMessageType === WECHAT_APP_SUBTYPE.STICKER) return prepareNativeSharedSticker(params);
  if (message.type === 49 && message.appMessageType != null && message.appMessageType !== 6)
    return { body: `[Unsupported WeChat app message subtype ${message.appMessageType}]`, pending: false, retryable: false };
  if (!attachmentKind) return { body: message.type === 1 ? (message.body ?? "") : `[Unsupported WeChat message type ${message.type}]`, pending: false };
  const accountId = account.native!.accountId;
  const maxBytes = Math.min(
    account.mediaMaxMb * 1024 * 1024,
    attachmentKind === "file" ? Math.max(NATIVE_MAX_SOURCE_BYTES, 128 * 1024 * 1024) : 128 * 1024 * 1024,
  );
  const scopedAssets = async () => {
    await authorize();
    const items = (await client.mediaAssets(accountId, message.id)).items;
    guard();
    if (items.some((asset) => asset.accountId !== accountId || asset.messageId !== message.id))
      throw Error("Native attachment identity does not match its message");
    return items;
  };
  const quality = params.quality ?? "best";
  const transferQuality = quality === "best" && (message.type === 34 || message.type === 43) ? "normal" : quality;
  let assets = await scopedAssets();
  let asset = select(assets, message.type, quality);
  const relevant = () => assets.filter((value) => transferQuality === "best" || value.variant === transferQuality);
  const transferCandidate = () => {
    const order = ["original", "normal", "standard", "thumbnail", "encoded"];
    return [...relevant()].sort((a, b) => order.indexOf(a.variant) - order.indexOf(b.variant))[0];
  };
  const initialCandidate = transferCandidate();
  if (!asset && initialCandidate?.byteLength != null && initialCandidate.byteLength > maxBytes) {
    const attachment: WeChatAttachment = { kind: attachmentKind, filename: basename(initialCandidate.filename ?? "attachment"), status: "too_large" };
    return { body: renderAttachmentBody("", attachment), attachment, pending: false, retryable: false };
  }
  let job: MediaJob | undefined;
  let transferError: NativeApiError | undefined;
  // The hub marks a failed download it can renew as a retryable asset.
  let renewable = false;
  if (!asset && initialCandidate?.jobId && initialCandidate.state !== "recalled") {
    await authorize();
    job = await incomingMediaJobStatus(client, accountId, initialCandidate.jobId, initialCandidate.id, params.signal, guard);
    guard();
    if (!job) return { body: `[${attachmentKind} pending: retrieval is unavailable]`, pending: true, jobId: initialCandidate.jobId, retryable: true };
    assets = await scopedAssets();
    asset = select(assets, message.type, quality);
    if (!asset && transferCandidate()?.state === "recalled")
      return { body: "[Message recalled]", pending: false, retryable: false, reason: "message_recalled" };
    if (!asset && ["queued", "running"].includes(job.state)) return { body: `[${attachmentKind} pending]`, pending: true, jobId: job.id, retryable: true };
    // When a media tool asks, a new transfer request below starts a fresh
    // attempt instead of reporting the old job.
    const known = assets.find((value) => value.id === initialCandidate.id);
    renewable = job.state === "failed" && known?.state === "failed" && known.retryable;
    if (params.renewFailed && params.download !== false && !asset && renewable) job = undefined;
  }
  if (!asset && !job && params.download !== false && !["expired", "unsupported", "recalled"].includes(transferCandidate()?.state ?? "")) {
    await authorize();
    try {
      job = await client.transferMedia(accountId, { messageId: message.id, assetId: null, quality: transferQuality });
      guard();
      job = await waitNativeMediaStatus(job, params.waitMs ?? 20000, params.signal, guard, (known, pollSignal) =>
        incomingMediaJobStatus(client, accountId, known.id, initialCandidate?.id, pollSignal, guard),
      );
      guard();
    } catch (error) {
      guard();
      if (!(error instanceof NativeApiError) || terminalIdentityErrors.has(error.code)) throw error;
      if (error.retryable) return { body: `[${attachmentKind} pending: retrieval is unavailable]`, pending: true, jobId: job?.id, retryable: true };
      transferError = error;
    }
    // Refresh even while queued: a cached copy may have arrived during the wait.
    // Identity/integrity errors must propagate rather than becoming pending.
    assets = await scopedAssets();
    asset = select(assets, message.type, quality);
    if (!asset && transferCandidate()?.state === "recalled")
      return { body: "[Message recalled]", pending: false, retryable: false, reason: "message_recalled" };
    if (!asset && job && ["queued", "running"].includes(job.state))
      return { body: `[${attachmentKind} pending]`, pending: true, jobId: job.id, retryable: true };
  }
  const candidate = transferCandidate();
  const filename = basename(
    asset?.filename ?? candidate?.filename ?? `message-${createHash("sha256").update(message.id).digest("hex").slice(0, 12)}.bin`,
  ).replace(/[\r\n\0]/g, "_");
  if (!asset) {
    if (candidate?.state === "recalled" || transferError?.code === "message_recalled")
      return { body: "[Message recalled]", pending: false, retryable: false, reason: "message_recalled" };
    const state = candidate?.state === "expired" ? "expired" : candidate?.state === "unsupported" ? "unsupported" : "unavailable";
    const attachment: WeChatAttachment = { kind: attachmentKind, filename, status: state, expiresAt: candidate?.expiresAt ?? undefined };
    return {
      body: renderAttachmentBody("", attachment),
      attachment,
      pending: false,
      jobId: job?.id,
      retryable:
        state === "expired" || state === "unsupported"
          ? false
          : transferError
            ? false
            : (params.renewFailed === true && renewable) || (job?.retryable ?? params.download === false),
      reason: transferError?.code ?? (job?.reason && /^[a-z0-9_]{1,80}$/.test(job.reason) ? job.reason : undefined),
    };
  }
  if (asset.byteLength != null && asset.byteLength > maxBytes) {
    const attachment: WeChatAttachment = { kind: attachmentKind, filename, status: "too_large" };
    return { body: renderAttachmentBody("", attachment), attachment, pending: false };
  }
  await authorize();
  // Files and videos are streamed from the daemon into managed storage, so the
  // gateway never holds one whole: the stream is hashed as it is written and
  // only an attachment whose size and SHA-256 match is kept. Images, voice and
  // stickers stay in memory because they are decoded or converted for the model.
  if ((attachmentKind === "file" || attachmentKind === "video") && asset.byteLength != null && asset.sha256) {
    const content = await client.mediaContentStream(accountId, asset.id, { maxBytes, signal: params.signal });
    const mime = content.contentType.split(";", 1)[0].trim().toLowerCase();
    if (!/^[a-z0-9.+-]+\/[a-z0-9.+-]+$/.test(mime)) {
      await content.cancel();
      throw Error("Native attachment MIME type is unsupported");
    }
    let saved;
    try {
      saved = await saveVerifiedManagedAttachmentStream({
        stream: content.stream,
        mime,
        filename,
        maxBytes,
        expectedBytes: asset.byteLength,
        expectedSha256: asset.sha256,
        assertCurrent: guard,
        saveMediaStream: params.saveMediaStream ?? saveMediaStream,
      });
    } finally {
      await content.cancel();
    }
    await authorize();
    guard();
    const actual = asset.actualVariant ?? asset.variant;
    const attachment: WeChatAttachment = {
      kind: attachmentKind,
      filename,
      status: "ready",
      path: saved.path,
      mime,
      quality: actual === "original" ? "full" : actual === "standard" ? "standard" : actual === "thumbnail" ? "thumbnail" : undefined,
    };
    const video = attachmentKind === "video";
    return {
      body: renderAttachmentBody("", attachment),
      attachment,
      mediaMime: mime,
      pending: false,
      jobId: job?.id,
      retryable: false,
      variant: actual,
      suppliedAssets: [
        {
          id: asset.id,
          contextRole: "trigger",
          role: "file_reference",
          kind: attachmentKind,
          path: saved.path,
          mime,
          sha256: saved.sha256,
          byteLength: saved.size,
          runtimeMedia: video,
          sourceSha256: saved.sha256,
          sourceByteLength: saved.size,
          sourceMime: mime,
          sourcePath: saved.path,
        },
      ],
      mediaPath: video ? saved.path : undefined,
    };
  }
  const content = await client.mediaContent(accountId, asset.id, { maxBytes, signal: params.signal });
  guard();
  const mime = content.contentType.split(";", 1)[0].trim().toLowerCase();
  if (!/^[a-z0-9.+-]+\/[a-z0-9.+-]+$/.test(mime)) throw Error("Native attachment MIME type is unsupported");
  const hash = createHash("sha256").update(content.bytes).digest("hex");
  if (!asset.sha256 || hash !== asset.sha256 || (asset.byteLength != null && asset.byteLength !== content.bytes.length))
    throw new Error("Native attachment integrity did not verify");
  await authorize();
  const saved = await saveManagedAttachmentBytes({ bytes: content.bytes, mime, filename, maxBytes, saveMediaBuffer: core.channel.media.saveMediaBuffer });
  const actual = asset.actualVariant ?? asset.variant;
  const attachment: WeChatAttachment = {
    kind: attachmentKind,
    filename,
    status: "ready",
    path: saved.path,
    mime: mime,
    quality: actual === "original" ? "full" : actual === "standard" ? "standard" : actual === "thumbnail" ? "thumbnail" : undefined,
  };
  let suppliedPath = saved.path,
    suppliedMime = mime,
    suppliedHash = hash,
    suppliedLength = content.bytes.length;
  let body = renderAttachmentBody("", attachment);
  if (attachmentKind === "image" && (params.cfg || mime === "image/x-wxgf")) {
    let imageBytes = Buffer.from(content.bytes),
      imageMime = mime;
    const wxgf = mime === "image/x-wxgf";
    if (wxgf) {
      const preview = asset.preview;
      if (
        !preview ||
        preview.sourceSha256 !== hash ||
        !/^[a-f0-9]{64}$/.test(preview.sha256) ||
        !Number.isInteger(preview.byteLength) ||
        preview.byteLength <= 0 ||
        preview.byteLength > 16 * 1024 * 1024 ||
        !["image/jpeg", "image/png"].includes(preview.contentType)
      )
        throw Error("Native WXGF preview metadata did not verify");
      await authorize();
      const derived = await client.mediaContent(accountId, asset.id, { maxBytes: preview.byteLength, representation: "preview", signal: params.signal });
      guard();
      const derivedMime = derived.contentType.split(";", 1)[0].trim().toLowerCase();
      if (
        derived.sourceSha256 !== hash ||
        derivedMime !== preview.contentType ||
        derived.bytes.length !== preview.byteLength ||
        createHash("sha256").update(derived.bytes).digest("hex") !== preview.sha256
      )
        throw Error("Native WXGF preview integrity did not verify");
      imageBytes = Buffer.from(derived.bytes);
      imageMime = derivedMime;
    }
    const representation = await prepareImageRepresentation(imageBytes, imageMime, params.cfg);
    if (wxgf || representation.preview) {
      const extension = representation.mime === "image/png" ? "png" : "jpg";
      const normalized = await saveManagedAttachment({
        data: representation.bytes.toString("base64"),
        mime: representation.mime,
        filename: `${filename}.model.${extension}`,
        maxBytes: 5 * 1024 * 1024,
        saveMediaBuffer: core.channel.media.saveMediaBuffer,
      });
      suppliedPath = normalized.path;
      suppliedMime = representation.mime;
      suppliedHash = normalized.sha256;
      suppliedLength = normalized.size;
      body += wxgf
        ? `\n[Model image: WXGF still preview; original attached separately; animation and transparency are not represented]`
        : `\n[Model image: prepared still preview; original attached separately]`;
    }
  }
  guard();
  return {
    body,
    attachment,
    jobId: job?.id,
    retryable: false,
    variant: actual,
    suppliedAssets: [
      {
        id: asset.id,
        sha256: suppliedHash,
        byteLength: suppliedLength,
        mime: suppliedMime,
        path: suppliedPath,
        role: attachmentKind === "image" ? "model_image" : "file_reference",
        kind: attachmentKind,
        runtimeMedia: attachmentKind === "image" || attachmentKind === "video",
        contextRole: "trigger",
        sourceSha256: hash,
        sourceByteLength: content.bytes.length,
        sourceMime: mime,
        sourcePath: saved.path,
      },
    ],
    mediaPath: attachmentKind === "image" || attachmentKind === "video" ? suppliedPath : undefined,
    mediaMime: suppliedMime,
    pending: false,
  };
}
