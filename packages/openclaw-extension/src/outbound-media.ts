import { createHash, randomUUID } from "node:crypto";
import type { NativeWeChatClient } from "@agent-wechat/shared";
import { ensureNativeHost } from "./native-host.ts";
import { deliverNativeMediaPayload, validateNativeMediaSendOptions, type NativeMediaSendOptions, type OutboundMediaAccess } from "./native-media-send.ts";
import { nativeOutboundDelivery, submitNativeText, type NativeOutboundDelivery } from "./native-send.ts";
import { isOpenClawTypingDisabled, sendNativeTyping } from "./native-typing.ts";
import { validateWeChatMentionSend, type WeChatTextMentions } from "./outbound-mentions.ts";
import { parseWeChatReplyTo, resolveWeChatReplyQuote, validateWeChatReplySend } from "./outbound-reply.ts";
import { resolveWeChatAccount, type ResolvedWeChatAccount } from "./types.ts";

export type WeChatOutboundSendOptions = NativeMediaSendOptions & { mentions?: WeChatTextMentions; replyToId?: string };

export type NativeReplyDeliveryPayload = {
  text?: string;
  mediaUrl?: string;
  mediaUrls?: string[];
  audioAsVoice?: boolean;
  forceDocument?: boolean;
  replyToId?: string;
};

function captionIdempotencyKey(key: string): string {
  return createHash("sha256").update(`${key}\0caption`).digest("hex");
}

function batchFallbackItemKey(key: string, index: number): string {
  return createHash("sha256").update(`${key}\0item\0${index}`).digest("hex");
}

async function withAttachmentTyping<T>(
  cfg: unknown,
  client: Parameters<typeof sendNativeTyping>[0],
  nativeAccountId: string,
  to: string,
  audioAsVoice: boolean,
  beforeSend: (() => Promise<void>) | undefined,
  run: (startTypingBeforeUpload: () => Promise<void>) => Promise<T>,
): Promise<T> {
  const mode = audioAsVoice ? "recording" : "typing";
  const typingDisabled = isOpenClawTypingDisabled(cfg);
  let typingAttempted = false;
  let typingStarted = false;
  const startTypingBeforeUpload = async () => {
    await beforeSend?.();
    if (!typingDisabled && !typingAttempted) {
      typingAttempted = true;
      typingStarted = await sendNativeTyping(client, nativeAccountId, to, true, { mode });
    }
  };
  try {
    return await run(startTypingBeforeUpload);
  } finally {
    if (typingStarted) {
      await sendNativeTyping(client, nativeAccountId, to, false, { mode });
    }
  }
}

export async function sendWeChatMedia(
  cfg: unknown,
  to: string,
  text: string,
  mediaUrl: string | undefined,
  audioAsVoice = false,
  idempotencyKey?: string,
  options: WeChatOutboundSendOptions = {},
  beforeSend?: () => Promise<void>,
  mediaAccess?: OutboundMediaAccess,
  accountId?: string | null,
): Promise<NativeOutboundDelivery> {
  validateWeChatMentionSend(options.mentions, { to, text, mediaUrl, audioAsVoice, ...options });
  const replyToId = parseWeChatReplyTo(options.replyToId);
  validateWeChatReplySend(replyToId, { text, mediaUrl, audioAsVoice, ...options });
  validateNativeMediaSendOptions(options, audioAsVoice);
  if (!mediaUrl && (options.forceDocument || options.videoQuality != null)) throw new Error("WeChat media options require an attachment");
  const account = resolveWeChatAccount(cfg as Record<string, unknown>, accountId);
  if (!account?.enabled || !account.native) throw new Error("No native daemon configured");
  const nativeAccountId = account.native.accountId;
  const { client } = await ensureNativeHost(account.native);
  const key = idempotencyKey ?? randomUUID();
  if (!mediaUrl) {
    if (audioAsVoice) throw new Error("Voice sending requires an audio attachment");
    const quote = replyToId ? await resolveWeChatReplyQuote(client, nativeAccountId, to, replyToId) : undefined;
    await beforeSend?.();
    const send = await submitNativeText(client, nativeAccountId, to, text, key, { mentions: options.mentions, quote });
    return nativeOutboundDelivery(client, nativeAccountId, to, send.localMessageId ? [send.localMessageId] : [], {
      sendId: send.id,
      state: send.state,
      serverIds: send.serverId ? [send.serverId] : undefined,
    });
  }
  const quote = replyToId ? await resolveWeChatReplyQuote(client, nativeAccountId, to, replyToId) : undefined;
  return withAttachmentTyping(cfg, client, nativeAccountId, to, audioAsVoice, beforeSend, (startTypingBeforeUpload) =>
    deliverNativeMediaPayload({
      client,
      account,
      threadId: to,
      text,
      mediaUrls: [mediaUrl],
      audioAsVoice,
      options,
      quote,
      mediaKey: () => key,
      textKey: () => captionIdempotencyKey(key),
      beforeAttachmentSend: startTypingBeforeUpload,
      beforeTextSend: beforeSend,
      mediaAccess,
    }),
  );
}

export type WeChatMediaBatchHooks = {
  audioAsVoice?: boolean;
  itemKey?: (index: number) => string;
  onPartDelivered?: (delivery: NativeOutboundDelivery) => Promise<void> | void;
};

export async function sendWeChatMediaBatch(
  cfg: unknown,
  to: string,
  text: string,
  mediaUrls: string[],
  idempotencyKey?: string,
  options: WeChatOutboundSendOptions = {},
  beforeSend?: () => Promise<void>,
  mediaAccess?: OutboundMediaAccess,
  hooks?: WeChatMediaBatchHooks,
  accountId?: string | null,
): Promise<NativeOutboundDelivery> {
  const audioAsVoice = hooks?.audioAsVoice === true;
  validateWeChatMentionSend(options.mentions, { to, text, mediaUrls, audioAsVoice, ...options });
  const replyToId = parseWeChatReplyTo(options.replyToId);
  validateWeChatReplySend(replyToId, { text, mediaUrls, audioAsVoice, ...options });
  validateNativeMediaSendOptions(options, audioAsVoice);
  if (mediaUrls.length < 2 || mediaUrls.length > 16) throw new Error("WeChat media batch requires 2 to 16 attachments");
  if (options.videoQuality != null) throw new Error("WeChat video quality requires one attachment per send");
  const account = resolveWeChatAccount(cfg as Record<string, unknown>, accountId);
  if (!account?.enabled || !account.native) throw new Error("No native daemon configured");
  const nativeAccountId = account.native.accountId;
  const { client } = await ensureNativeHost(account.native);
  const baseKey = idempotencyKey ?? randomUUID();
  const mediaKey = hooks?.itemKey ?? ((index: number) => (index === 0 ? baseKey : batchFallbackItemKey(baseKey, index)));
  const quote = replyToId ? await resolveWeChatReplyQuote(client, nativeAccountId, to, replyToId) : undefined;
  return withAttachmentTyping(cfg, client, nativeAccountId, to, audioAsVoice, beforeSend, (startTypingBeforeUpload) =>
    deliverNativeMediaPayload({
      client,
      account,
      threadId: to,
      text,
      mediaUrls,
      audioAsVoice,
      options,
      quote,
      mediaKey,
      textKey: () => captionIdempotencyKey(mediaKey(0)),
      beforeAttachmentSend: startTypingBeforeUpload,
      beforeTextSend: beforeSend,
      onPartDelivered: hooks?.onPartDelivered,
      mediaAccess,
    }),
  );
}

/** Validate and deliver one buffered monitor reply payload (text, media, or quoted photo/video batch). */
export async function deliverNativeReplyPayload(params: {
  client: NativeWeChatClient;
  account: ResolvedWeChatAccount;
  threadId: string;
  payload: NativeReplyDeliveryPayload;
  options: Omit<WeChatOutboundSendOptions, "replyToId">;
  nextKey: () => string;
  beforeSend: () => Promise<void>;
  beforeAttachmentSend: (audioAsVoice: boolean) => () => Promise<void>;
}): Promise<boolean> {
  await params.beforeSend();
  const nativeAccount = params.account.native;
  if (!nativeAccount) throw new Error("No native daemon configured");
  const audioAsVoice = params.payload.audioAsVoice === true;
  const options: WeChatOutboundSendOptions = {
    ...params.options,
    ...(params.payload.forceDocument != null ? { forceDocument: params.payload.forceDocument } : {}),
  };
  const replyToId = parseWeChatReplyTo(params.payload.replyToId);
  validateWeChatMentionSend(options.mentions, { ...params.payload, ...options, to: params.threadId });
  validateWeChatReplySend(replyToId, { ...params.payload, ...options });
  validateNativeMediaSendOptions(options, audioAsVoice);
  const urls = [...new Set([...(params.payload.mediaUrls ?? []), params.payload.mediaUrl].filter((url): url is string => typeof url === "string" && !!url))];
  if (urls.length > 16) throw new Error("Native reply media count exceeds its bound");
  if (audioAsVoice && !urls.length) throw new Error("Native voice reply requires an audio attachment");
  if (!urls.length && (options.forceDocument || options.videoQuality != null)) throw new Error("WeChat media options require an attachment");
  if (options.videoQuality != null && urls.length !== 1) throw new Error("WeChat video quality requires one attachment per send");
  const quote = replyToId ? await resolveWeChatReplyQuote(params.client, nativeAccount.accountId, params.threadId, replyToId) : undefined;
  const text = typeof params.payload.text === "string" ? params.payload.text : "";
  if (urls.length) {
    await deliverNativeMediaPayload({
      client: params.client,
      account: params.account,
      threadId: params.threadId,
      text,
      mediaUrls: urls,
      audioAsVoice,
      options,
      quote,
      mediaKey: () => params.nextKey(),
      textKey: () => params.nextKey(),
      beforeAttachmentSend: params.beforeAttachmentSend(audioAsVoice),
      beforeTextSend: params.beforeSend,
    });
    return true;
  }
  if (text) {
    await params.beforeSend();
    await submitNativeText(params.client, nativeAccount.accountId, params.threadId, text, params.nextKey(), { mentions: options.mentions, quote });
    return true;
  }
  return false;
}
