import type { MediaKind, NativeMessage, QuoteSendReference } from "@agent-wechat/shared";
import { isDefiniteAdmissionRefusal } from "./admission-errors.ts";
import type { BrowserCache } from "./browser-cache.ts";
import { t } from "./i18n.ts";
import type { PendingMediaQuote } from "./media-outbox.ts";
import type { MentionToken } from "./mentions.ts";
import { pendingQuotePreview } from "./quote-preview.ts";
import { buildQuoteSendReference, sameQuoteSendReference, type ReplyDraft } from "./selection-quote.ts";

export type ComposerQuoteCarrier = "none" | "text" | "media" | "sticker";

/** True for attachment kinds that can carry a quoted reply (`image`, `video`, `voice`). */
export function isQuotableMediaAttachmentKind(kind: MediaKind): boolean {
  return kind === "image" || kind === "video" || kind === "voice";
}

export type StickerAttemptBinding = {
  attemptedQuote?: QuoteSendReference | null;
  attemptedQuoteLabel?: string;
};

export type ComposerReplyPlan = {
  carrier: ComposerQuoteCarrier;
  /** True when the active reply or bound sticker retry prevents sending the current draft as-is. */
  blocked: boolean;
  /** Localized help text explaining why text is required or how the reply attaches. */
  helpText: string | null;
  /** Localized notice shown on the staged sticker when its bound retry quote differs from the composer. */
  stickerMismatch: string | null;
};

export function canQuoteTextCapability(capabilities: Record<string, unknown>): boolean {
  return capabilities.quotedTextSend === true;
}

export function canQuoteMediaCapability(capabilities: Record<string, unknown>): boolean {
  return capabilities.quotedMediaSend === true;
}

export function canQuotePartialTextCapability(capabilities: Record<string, unknown>): boolean {
  return capabilities.quotedPartialTextSend === true;
}

/**
 * Returns a localized blocking message when a sticker draft already attempted submission on its
 * idempotency key with a different quote binding (including unquoted vs. quoted) than the composer
 * would send now.
 */
export function stickerAttemptQuoteMismatch(draft: StickerAttemptBinding | undefined, intendedQuote: QuoteSendReference | undefined): string | null {
  if (!draft || draft.attemptedQuote === undefined) return null;
  const bound = draft.attemptedQuote;
  if (bound === null) {
    return intendedQuote ? t("stickers.boundUnquotedMismatch") : null;
  }
  if (intendedQuote && sameQuoteSendReference(bound, intendedQuote)) {
    return null;
  }
  return draft.attemptedQuoteLabel ? t("stickers.boundReplyMismatch", { target: draft.attemptedQuoteLabel }) : t("stickers.boundReplyMismatchFallback");
}

function baseComposerReplyPlan({
  hasReply,
  hasPartialQuote,
  hasText,
  files,
  hasSticker,
  hasContactCard,
  quotedTextSend,
  quotedMediaSend,
}: {
  hasReply: boolean;
  hasPartialQuote: boolean;
  hasText: boolean;
  files: readonly { kind: MediaKind }[];
  hasSticker: boolean;
  hasContactCard: boolean;
  quotedTextSend: boolean;
  quotedMediaSend: boolean;
}): Omit<ComposerReplyPlan, "stickerMismatch"> {
  if (!hasReply) return { carrier: "none", blocked: false, helpText: null };
  if (hasText) {
    return quotedTextSend ? { carrier: "text", blocked: false, helpText: null } : { carrier: "none", blocked: true, helpText: null };
  }
  const hasFiles = files.some((item) => !isQuotableMediaAttachmentKind(item.kind));
  const hasVoice = files.some((item) => item.kind === "voice");
  const hasQuotableMedia = files.length > 0 && !hasFiles;
  if (hasFiles) {
    return {
      carrier: "none",
      blocked: true,
      helpText: quotedMediaSend ? t("main.writeTextQuotedReplyNonMedia") : t("main.writeTextQuotedReplyFiles"),
    };
  }
  if (hasPartialQuote && hasVoice) {
    return {
      carrier: "none",
      blocked: true,
      helpText: t("main.writeTextPartialQuoteVoice"),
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

/**
 * Decide which composer payload carries an active reply, whether sending is blocked,
 * and which composer help text (if any) to display.
 *
 * - With text, text carries the quote and attachments/stickers send separately.
 * - Without text, photos, videos, voice notes (whole-message only), or a staged sticker carry the
 *   quote when the hub advertises `quotedMediaSend`.
 * - Plain files, contact cards, and voice notes with a partial-text excerpt cannot carry the quote
 *   and require text.
 * - If a staged sticker already attempted submission on its key with a different quote binding,
 *   sending is blocked until the composer matches or the user removes the sticker draft.
 */
export function planComposerReply({
  hasReply,
  hasPartialQuote = false,
  hasText,
  files,
  hasSticker,
  hasContactCard,
  quotedTextSend,
  quotedMediaSend,
  replyQuote,
  stickerAttempt,
}: {
  hasReply: boolean;
  hasPartialQuote?: boolean;
  hasText: boolean;
  files: readonly { kind: MediaKind }[];
  hasSticker: boolean;
  hasContactCard: boolean;
  quotedTextSend: boolean;
  quotedMediaSend: boolean;
  replyQuote?: QuoteSendReference;
  stickerAttempt?: StickerAttemptBinding;
}): ComposerReplyPlan {
  const base = baseComposerReplyPlan({ hasReply, hasPartialQuote, hasText, files, hasSticker, hasContactCard, quotedTextSend, quotedMediaSend });
  const intendedStickerQuote = base.carrier === "sticker" ? replyQuote : undefined;
  const stickerMismatch = hasSticker ? stickerAttemptQuoteMismatch(stickerAttempt, intendedStickerQuote) : null;
  if (stickerMismatch) {
    return { carrier: "none", blocked: true, helpText: null, stickerMismatch };
  }
  return { ...base, stickerMismatch: null };
}

/** Format a compact sender label for a quoted reply target. */
export function replyTargetLabel(reply: NativeMessage | undefined, name: (id: string) => string): string | undefined {
  if (!reply) return undefined;
  return reply.direction === "outgoing" ? t("main.you") : name(reply.senderId || reply.threadId);
}

/** Build the quote reference and local preview payload for a pending media reply. */
export function buildMediaQuote(reply: ReplyDraft | undefined, name: (id: string) => string): PendingMediaQuote | undefined {
  if (!reply) return undefined;
  const quote = buildQuoteSendReference(reply);
  if (!quote) return undefined;
  const sender = replyTargetLabel(reply.message, name) ?? t("main.you");
  return { quote, preview: pendingQuotePreview(reply.message, sender, reply.partial) };
}

/** Remove a sent quote reference from persisted draft state if it still points to `messageId`. */
export function clearCachedReplyQuote(cache: Pick<BrowserCache, "readState" | "writeState">, accountId: string, threadId: string, messageId: string): void {
  const saved = cache.readState<{
    text: string;
    quote?: QuoteSendReference;
    mentionTokens?: MentionToken[];
  }>(accountId, threadId, "drafts");
  if (saved?.quote?.messageId !== messageId) return;
  const { quote: _removed, ...rest } = saved;
  cache.writeState(accountId, threadId, rest.text || rest.mentionTokens?.length ? rest : null, "drafts");
}

/** True when a sticker send failed definitively before creating a hub job and may rotate its key. */
export function shouldResetStickerSendKey(error: unknown, hadJobId: boolean): boolean {
  return !hadJobId && isDefiniteAdmissionRefusal(error);
}

/** Remove `target` from `replies` only when it still points to `messageId`. */
export function removeReplyDraftIfMatches(replies: Record<string, ReplyDraft>, target: string, messageId: string): Record<string, ReplyDraft> {
  if (replies[target]?.message.id !== messageId) return replies;
  const updated = { ...replies };
  delete updated[target];
  return updated;
}

/**
 * True when a reply that was cleared on Send should be restored to the composer because no
 * carrier submitted, nothing was refused for the quote target, and the same mounted active
 * account/thread is still open with no other reply selected/restoring or conflicting draft.
 */
export function shouldRestoreUnsentMediaReply({
  hadReply,
  quoteSubmitted,
  quoteRefused,
  mounted,
  sameTarget,
  sameSession,
  hasPendingQuote,
  hasCurrentReply,
  hasComposerDraft = false,
}: {
  hadReply: boolean;
  quoteSubmitted: boolean;
  quoteRefused: boolean;
  mounted: boolean;
  sameTarget: boolean;
  sameSession: boolean;
  hasPendingQuote: boolean;
  hasCurrentReply: boolean;
  hasComposerDraft?: boolean;
}): boolean {
  return hadReply && !quoteSubmitted && !quoteRefused && mounted && sameTarget && sameSession && !hasPendingQuote && !hasCurrentReply && !hasComposerDraft;
}

export type StickerSendOutcome = {
  sent: boolean;
  /** The message ID this sticker actually replied to, when sent as a reply. */
  quotedMessageId?: string;
  /** True when the hub definitively refused the sticker because of its quote target. */
  quoteRefused?: boolean;
};
