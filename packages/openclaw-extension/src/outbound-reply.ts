import type { NativeMessage, NativeWeChatClient, QuoteSendReference } from "@agent-wechat/shared";
import { canDirectQuoteMediaKind, classifyLocalReplyMediaKind, FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR } from "./native-media-send.ts";
import { nativeSourceMessageSid } from "./native-prepared-boundary.ts";

export function parseWeChatReplyTo(value: unknown): string | undefined {
  if (value == null) return undefined;
  if (typeof value !== "string" || !value || value.length > 4096 || value === "." || value === ".." || /[\u0000-\u001f\u007f]/.test(value))
    throw Error("Use an exact stored WeChat message ID for replyTo");
  return value;
}

/** Host reply-to-current IDs include an account and source fingerprint. */
export function nativeReplyMessageId(replyToId: string, accountId: string): string {
  if (!replyToId.startsWith("wechat-native:")) return replyToId;
  const prefix = `wechat-native:${accountId}:`;
  const end = replyToId.lastIndexOf(":");
  const id = replyToId.slice(prefix.length, end);
  if (!replyToId.startsWith(prefix) || !/^[a-f0-9]{64}$/.test(replyToId.slice(end + 1)) || !parseWeChatReplyTo(id))
    throw Error("WeChat reply target identity is invalid for this account");
  return id;
}

export function validateWeChatReplySend(
  replyToId: unknown,
  input: {
    text?: string;
    mediaUrl?: string;
    mediaUrls?: string[];
    audioAsVoice?: boolean;
    forceDocument?: boolean;
    videoQuality?: string;
  },
): void {
  if (parseWeChatReplyTo(replyToId) === undefined) return;
  const urls = [...new Set([...(input.mediaUrls ?? []), input.mediaUrl].filter((url): url is string => typeof url === "string" && !!url))];
  const hasText = typeof input.text === "string" && input.text.trim().length > 0;
  if (!urls.length) {
    if (input.audioAsVoice || input.forceDocument || input.videoQuality != null) {
      throw Error("WeChat media options require an attachment");
    }
    if (!hasText) throw Error("WeChat quoted replies require message text");
    return;
  }
  if (input.forceDocument || input.audioAsVoice) {
    if (!hasText) throw Error(FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR);
    return;
  }
  const hasNonDirectLocal = urls.some((url) => {
    const localKind = classifyLocalReplyMediaKind(url, false, false);
    return localKind !== undefined && !canDirectQuoteMediaKind(localKind);
  });
  if (hasNonDirectLocal && !hasText) throw Error(FILE_VOICE_REPLY_REQUIRES_TEXT_ERROR);
}

/** Resolve the exact server ID from the authenticated hub, never from model-supplied quote content. */
export function nativeReplyReference(message: NativeMessage, accountId: string, threadId: string, replyToId: string): QuoteSendReference {
  const messageId = nativeReplyMessageId(replyToId, accountId);
  if (
    message.id !== messageId ||
    message.accountId !== accountId ||
    message.threadId !== threadId ||
    typeof message.serverId !== "string" ||
    !/^[1-9]\d{0,19}$/.test(message.serverId) ||
    BigInt(message.serverId) > 18446744073709551615n ||
    (replyToId.startsWith("wechat-native:") && nativeSourceMessageSid(message) !== replyToId)
  )
    throw Error("WeChat reply target is unavailable or outside this conversation");
  return { messageId, serverId: message.serverId };
}

/** Fetch and verify the quoted original from the authenticated hub, refusing recalled targets. */
export async function resolveWeChatReplyQuote(
  client: Pick<NativeWeChatClient, "message">,
  accountId: string,
  threadId: string,
  replyToId: string,
): Promise<QuoteSendReference> {
  const messageId = nativeReplyMessageId(replyToId, accountId);
  const original = await client.message(accountId, messageId);
  const quote = nativeReplyReference(original, accountId, threadId, replyToId);
  if (original.recall) throw Error("The WeChat reply target has been recalled; choose another message");
  return quote;
}
