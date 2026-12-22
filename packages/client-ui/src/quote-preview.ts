import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE, type NativeMessage, type NativeThreadMessage } from "@agent-wechat/shared";
import { t } from "./i18n.ts";
import { messagePresentation } from "./message-presentation.ts";
import { formatSummaryQuote, isKnownSummaryKind } from "./message-summary-text.ts";
import { formatPartialQuoteText, type PartialQuoteDraft } from "./selection-quote.ts";
import { messageSummary } from "./thread-preview.ts";

const MEDIA_REPLY_TYPES: readonly number[] = [
  WECHAT_MESSAGE_TYPE.IMAGE,
  WECHAT_MESSAGE_TYPE.VOICE,
  WECHAT_MESSAGE_TYPE.VIDEO,
  WECHAT_MESSAGE_TYPE.SHORT_VIDEO,
  WECHAT_MESSAGE_TYPE.STICKER,
];

/** Whether a photo, voice note, video or sticker carries a compact reply reference. */
export function isMediaReply(message: Pick<NativeMessage, "type" | "quote" | "recall">): boolean {
  return !message.recall && !!message.quote && MEDIA_REPLY_TYPES.includes(message.type);
}

/** Compact local summary of a reply target while a text or media reply is sending. */
export function pendingQuotePreview(target: NativeMessage, senderName: string | null, partial?: PartialQuoteDraft): NativeThreadMessage {
  const preview = messageSummary(target, senderName);
  if (partial) {
    preview.text = formatPartialQuoteText(partial).replace(/\s+/g, " ").slice(0, 240);
    return preview;
  }
  if (target.type === WECHAT_MESSAGE_TYPE.APP && target.appMessageType === WECHAT_APP_SUBTYPE.CHAT_HISTORY) {
    preview.text = quotedText(target).replace(/\s+/g, " ").slice(0, 240);
  }
  return preview;
}

export function localQuote(parent: NativeMessage, messages: NativeMessage[]): NativeMessage | undefined {
  const found = messages.filter((message) => quoteTargetMatches(parent, message));
  return found.length === 1 ? found[0] : undefined;
}

// A stored original is used for navigation and recall suppression, never to
// replace the excerpt delivered inside the reply.
export function quoteTargetMatches(parent: NativeMessage, message: NativeMessage): boolean {
  return (
    !!parent.quote &&
    message.id !== parent.id &&
    message.accountId === parent.accountId &&
    message.threadId === parent.threadId &&
    message.serverId === parent.quote.serverId &&
    (message.type === parent.quote.type || !!message.recall)
  );
}

export function embeddedQuotePreview(parent: NativeMessage, original?: NativeMessage) {
  const quote = parent.quote;
  const recalled = !!parent.recall || quote?.state === "recalled" || (!!original?.recall && quoteTargetMatches(parent, original));
  const state = quote?.state ?? "missing";
  const senderName =
    !recalled && typeof quote?.senderName === "string" && quote.senderName.length <= 4096 && !/[\u0000-\u001f\u007f-\u009f]/.test(quote.senderName)
      ? quote.senderName.trim() || undefined
      : undefined;
  if (MEDIA_REPLY_TYPES.includes(parent.type) && state !== "embedded") {
    const matchedOriginal = !recalled && original && quoteTargetMatches(parent, original) ? original : undefined;
    const partialText = !recalled && quote?.partial?.text ? formatPartialQuoteText(quote.partial) : undefined;
    return {
      text: recalled ? t("quotePreview.messageRecalled") : partialText ? partialText : matchedOriginal ? quotedText(matchedOriginal) : "",
      senderId: recalled ? undefined : (quote?.senderId ?? matchedOriginal?.senderId ?? undefined),
      senderName,
      own: !recalled && (matchedOriginal?.direction ? matchedOriginal.direction === "outgoing" : quote?.direction === "outgoing"),
      content: undefined,
      isPartial: !!partialText,
    };
  }
  const valid = ["embedded", "missing", "unsupported"].includes(state);
  const partialText = !recalled && valid && state === "embedded" && quote?.partial?.text ? formatPartialQuoteText(quote.partial) : undefined;
  const image = !recalled && state === "embedded" && quote?.type === 3 && quote.embeddedImage === true;
  const sticker =
    !recalled && state === "embedded" && (quote?.type === 47 || (quote?.type === 49 && quote.appMessageType === 8)) && quote.embeddedSticker === true;
  const link = !recalled && state === "embedded" && quote?.type === 49 && [3, 4, 5, 51].includes(quote.appMessageType ?? 0) ? quote.embeddedLink : undefined;
  const text = recalled
    ? t("quotePreview.messageRecalled")
    : partialText
      ? partialText
      : valid && state !== "missing" && isKnownSummaryKind(quote?.embeddedSummary)
        ? formatSummaryQuote(quote!.embeddedSummary!, quote?.direction)
        : valid && state !== "missing" && quote?.embeddedText
          ? quote.embeddedText
          : quote?.type === 3
            ? t("quotePreview.imageUnavailable")
            : quote?.type === 34
              ? t("quotePreview.voiceMessageUnavailable")
              : [43, 62].includes(quote?.type ?? 0)
                ? t("quotePreview.videoUnavailable")
                : quote?.type === 47 || (quote?.type === 49 && quote.appMessageType === 8)
                  ? t("quotePreview.stickerUnavailable")
                  : quote?.type === 49 && quote.appMessageType === 6
                    ? t("quotePreview.fileUnavailable")
                    : quote?.type === 48
                      ? t("quotePreview.locationUnavailable")
                      : [42, 66, 67].includes(quote?.type ?? 0)
                        ? t("quotePreview.sharedContactUnavailable")
                        : quote?.type === 49 && quote.appMessageType === 19
                          ? t("quotePreview.forwardedMessagesUnavailable")
                          : t("quotePreview.quotedMessageUnavailable");
  return {
    text,
    senderId: recalled ? undefined : quote?.senderId,
    senderName,
    own: !recalled && quote?.direction === "outgoing",
    isPartial: !!partialText,
    // Assets belong to the reply carrying the embedded descriptor. Changing
    // the renderer does not change the account/message sent to the media API.
    content:
      image || sticker || link
        ? {
            ...parent,
            type: image ? 3 : sticker ? 47 : 49,
            appMessageType: link ? quote?.appMessageType : undefined,
            quote: undefined,
            link: link || undefined,
            body: quote?.embeddedText ?? null,
          }
        : undefined,
  };
}
export function quotedText(message: NativeMessage): string {
  const kind = messagePresentation(message);
  if (kind === "recalled") return t("quotePreview.messageRecalled");
  if ((kind === "summary" || kind === "group_note") && message.summary) return formatSummaryQuote(message.summary, message.direction);
  if (kind === "forwarded")
    return (
      message.body
        ?.split(/\r\n|\r|\n/)
        .map((line) => line.trim())
        .find(Boolean) || t("quotePreview.forwardedMessages")
    );
  if (["text", "reply"].includes(kind)) return message.body || t("quotePreview.messageTextUnavailable");
  if (kind === "link") return message.link?.title || t("quotePreview.link");
  if (message.type === 48 && message.location) return message.location.name || message.location.address || t("quotePreview.location");
  if ([42, 66, 67].includes(message.type)) return t("quotePreview.sharedContact");
  if (message.type === 49 && message.appMessageType === 8) return t("quotePreview.sticker");
  return (
    (
      {
        3: t("quotePreview.image"),
        34: t("quotePreview.voiceMessage"),
        43: t("quotePreview.video"),
        47: t("quotePreview.sticker"),
        48: t("quotePreview.location"),
        49: t("quotePreview.attachment"),
        62: t("quotePreview.video"),
      } as Record<number, string>
    )[message.type] || t("quotePreview.messagePreviewUnavailable")
  );
}
