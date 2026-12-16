import { NativeApiError, type MediaKind, type NativeMessage, type QuoteSendReference } from "@agent-wechat/shared";
import type { BrowserCache } from "./browser-cache.ts";
import { t } from "./i18n.ts";
import type { PendingMediaQuote } from "./media-outbox.ts";
import type { MentionToken } from "./mentions.ts";
import { pendingQuotePreview } from "./quote-preview.ts";

export type ComposerQuoteCarrier = "none" | "text" | "media" | "sticker";

/** True for attachment kinds that can carry a quoted reply (`image`, `video`, `voice`). */
export function isQuotableMediaAttachmentKind(kind: MediaKind): boolean {
  return kind === "image" || kind === "video" || kind === "voice";
}

export type ComposerReplyPlan = {
  carrier: ComposerQuoteCarrier;
  /** True when the active reply prevents sending the current draft as-is. */
  blocked: boolean;
  /** Localized help text explaining why text is required or how the reply attaches. */
  helpText: string | null;
};

export function canQuoteTextCapability(capabilities: Record<string, unknown>): boolean {
  return capabilities.quotedTextSend === true;
}

export function canQuoteMediaCapability(capabilities: Record<string, unknown>): boolean {
  return capabilities.quotedMediaSend === true;
}

/**
 * Decide which composer payload carries an active reply, whether sending is blocked,
 * and which composer help text (if any) to display.
 *
 * - With text, text carries the quote and attachments/stickers send separately.
 * - Without text, photos, videos, voice notes, or a staged sticker carry the quote when the hub
 *   advertises `quotedMediaSend`.
 * - Plain files and contact cards cannot carry a quote and still require text.
 */
export function planComposerReply({
  hasReply,
  hasText,
  files,
  hasSticker,
  hasContactCard,
  quotedTextSend,
  quotedMediaSend,
}: {
  hasReply: boolean;
  hasText: boolean;
  files: readonly { kind: MediaKind }[];
  hasSticker: boolean;
  hasContactCard: boolean;
  quotedTextSend: boolean;
  quotedMediaSend: boolean;
}): ComposerReplyPlan {
  if (!hasReply) return { carrier: "none", blocked: false, helpText: null };
  if (hasText) {
    return quotedTextSend ? { carrier: "text", blocked: false, helpText: null } : { carrier: "none", blocked: true, helpText: null };
  }
  const hasFiles = files.some((item) => !isQuotableMediaAttachmentKind(item.kind));
  const hasQuotableMedia = files.length > 0 && !hasFiles;
  if (hasFiles) {
    return {
      carrier: "none",
      blocked: true,
      helpText: quotedMediaSend ? t("main.writeTextQuotedReplyNonMedia") : t("main.writeTextQuotedReplyFiles"),
    };
  }
  if (quotedMediaSend && hasSticker) {
    return { carrier: "sticker", blocked: false, helpText: null };
  }
  if (quotedMediaSend && hasQuotableMedia) {
    return {
      carrier: "media",
      blocked: false,
      helpText: files.length > 1 ? t("main.firstMediaCarriesReply") : null,
    };
  }
  if (!quotedMediaSend && files.length > 0) {
    return { carrier: "none", blocked: true, helpText: t("main.writeTextQuotedReplyFiles") };
  }
  if (!quotedMediaSend && hasSticker) {
    return { carrier: "none", blocked: true, helpText: t("main.writeTextQuotedReplyStickers") };
  }
  if (hasContactCard) {
    return { carrier: "none", blocked: true, helpText: t("main.writeTextQuotedReplyContactCard") };
  }
  return { carrier: "none", blocked: true, helpText: null };
}

/** Build the quote reference and local preview payload for a pending media reply. */
export function buildMediaQuote(reply: NativeMessage | undefined, name: (id: string) => string): PendingMediaQuote | undefined {
  if (!reply?.serverId) return undefined;
  const quote: QuoteSendReference = { messageId: reply.id, serverId: reply.serverId };
  const sender = reply.direction === "outgoing" ? t("main.you") : name(reply.senderId || reply.threadId);
  return { quote, preview: pendingQuotePreview(reply, sender) };
}

/** Remove a sent quote reference from persisted draft state if it still points to `messageId`. */
export function clearCachedReplyQuote(cache: Pick<BrowserCache, "readState" | "writeState">, accountId: string, threadId: string, messageId: string): void {
  const saved = cache.readState<{
    text: string;
    quote?: { messageId: string; serverId: string };
    mentionTokens?: MentionToken[];
  }>(accountId, threadId, "drafts");
  if (saved?.quote?.messageId !== messageId) return;
  const { quote: _removed, ...rest } = saved;
  cache.writeState(accountId, threadId, rest.text || rest.mentionTokens?.length ? rest : null, "drafts");
}

/** True when a sticker send failed definitively before creating a hub job and may rotate its key. */
export function shouldResetStickerSendKey(error: unknown, hadJobId: boolean): boolean {
  return (
    !hadJobId &&
    error instanceof NativeApiError &&
    error.status >= 400 &&
    error.status < 500 &&
    error.status !== 408 &&
    error.status !== 429 &&
    error.code !== "idempotency_conflict" &&
    error.code !== "operation_in_progress"
  );
}

/**
 * Resolve the quote reference bound to a sticker send attempt. Once an attempt begins on a draft
 * key, retries reuse its original quote (or `null` for unquoted) so the request body matches the
 * idempotency key hash and clears only the message actually replied to.
 */
export function resolveStickerAttemptQuote(draft: { attemptedQuote?: QuoteSendReference | null }, quote?: QuoteSendReference): QuoteSendReference | undefined {
  return draft.attemptedQuote !== undefined ? (draft.attemptedQuote ?? undefined) : quote;
}

export type StickerSendOutcome = {
  sent: boolean;
  /** The message ID this sticker actually replied to, when sent as a reply. */
  quotedMessageId?: string;
};
