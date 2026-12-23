import { type NativeMessage, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { formatNativeSummary, summaryQuoteLabel } from "./native-summary.ts";

type Quote = NonNullable<NativeMessage["quote"]>;
const MEDIA_REPLY_TYPES: ReadonlySet<number> = new Set([
  WECHAT_MESSAGE_TYPE.IMAGE,
  WECHAT_MESSAGE_TYPE.VOICE,
  WECHAT_MESSAGE_TYPE.VIDEO,
  WECHAT_MESSAGE_TYPE.STICKER,
]);
const MEDIA_REPLY_FIELDS: ReadonlySet<string> = new Set(["serverId", "type", "state", "senderId", "direction", "partial"]);

function formatPartialQuoteExcerpt(partial: Quote["partial"]): string | undefined {
  if (
    !partial ||
    typeof partial !== "object" ||
    typeof partial.text !== "string" ||
    !partial.text ||
    partial.text.length > 16384 ||
    typeof partial.truncatedBefore !== "boolean" ||
    typeof partial.truncatedAfter !== "boolean"
  ) {
    return undefined;
  }
  return `${partial.truncatedBefore ? "…" : ""}${partial.text}${partial.truncatedAfter ? "…" : ""}`;
}

/**
 * A photo, voice note, video or sticker sent as a reply. WeChat carries only the original's server ID and
 * time; the daemon adds the original's type and author when it finds that message in the same
 * chat. Nothing of the original's content is included, so the quote is attribution only and is
 * not part of what the reply itself shows or forwards.
 */
export function isMediaReplyReference(message: Pick<NativeMessage, "type" | "quote">): boolean {
  const { quote } = message;
  return (
    !!quote &&
    MEDIA_REPLY_TYPES.has(message.type) &&
    (quote.state === "missing" || quote.state === "recalled") &&
    Object.entries(quote).every(([key, value]) => value == null || MEDIA_REPLY_FIELDS.has(key))
  );
}

/** True when a compact media reply carries a verified partial-text excerpt of the original. */
export function hasMediaReplyPartial(message: Pick<NativeMessage, "type" | "quote">): boolean {
  return isMediaReplyReference(message) && message.quote?.partial != null;
}

/**
 * The daemon looks the attribution up when the message is read, so it can disappear later, for
 * example when the original is deleted locally. Only attribution-only loss is accepted on a
 * re-read; a changed target or a quote carrying original content (including a verified partial
 * excerpt) still holds the input.
 */
export function lostMediaReplyAttribution(stored: NativeMessage, current: NativeMessage): boolean {
  return current.type === stored.type && current.quote == null && isMediaReplyReference(stored) && !hasMediaReplyPartial(stored);
}

/** Server ID of the quoted message whose content this message carries; none for an attribution-only media reply. */
export function quotedContentServerId(message: NativeMessage): string | undefined {
  return message.quote && (!isMediaReplyReference(message) || hasMediaReplyPartial(message)) ? message.quote.serverId : undefined;
}

/** The line that tells the model which message a photo, voice note, video or sticker replies to. */
export function renderMediaReplyAttribution(message: NativeMessage, permitted: boolean): string | undefined {
  const quote = message.quote;
  if (!quote || !isMediaReplyReference(message)) return undefined;
  if (quote.state === "recalled") return "[Reply to a recalled message]";
  if (!permitted) return "[Reply to a message; quoted sender not permitted]";
  const author = quote.direction === "outgoing" ? "this account" : (quote.senderId ?? "unknown sender");
  const partialExcerpt = formatPartialQuoteExcerpt(quote.partial);
  if (partialExcerpt) {
    return `[Reply to excerpt from ${author}]\n${partialExcerpt}\n[/Quoted excerpt]`;
  }
  const label = quote.type === WECHAT_MESSAGE_TYPE.STICKER ? "sticker" : quotedLabel(quote);
  return `[Reply to ${label} from ${author}]`;
}

/** Add the reply line to a prepared photo, voice note, video or sticker, after checking the quoted author. */
export async function withMediaReplyAttribution<T extends { body: string; reason?: string }>(
  params: {
    message: NativeMessage;
    allowQuotedMessage?: (author: Pick<NativeMessage, "senderId" | "direction">) => Promise<boolean>;
    signal?: AbortSignal;
    assertCurrent?: () => void;
  },
  prepared: T,
): Promise<T> {
  const { message } = params;
  const quote = message.quote;
  if (!quote || !isMediaReplyReference(message) || prepared.reason === "message_recalled") return prepared;
  const author = { senderId: quote.senderId ?? null, direction: quote.direction ?? null };
  const permitted = quote.state === "recalled" || !params.allowQuotedMessage || (await params.allowQuotedMessage(author));
  params.signal?.throwIfAborted();
  params.assertCurrent?.();
  const line = renderMediaReplyAttribution(message, permitted);
  return line ? { ...prepared, body: `${line}\n${prepared.body}` } : prepared;
}

function quotedLabel(source: Quote): string {
  if (source.embeddedSummary) return summaryQuoteLabel(source.embeddedSummary);
  switch (source.type) {
    case WECHAT_MESSAGE_TYPE.TEXT:
      return "text";
    case WECHAT_MESSAGE_TYPE.IMAGE:
      return "image";
    case WECHAT_MESSAGE_TYPE.VOICE:
      return "voice";
    case WECHAT_MESSAGE_TYPE.VIDEO:
      return "video";
    case WECHAT_MESSAGE_TYPE.APP:
      break;
    default:
      return "message";
  }
  switch (source.appMessageType) {
    case WECHAT_APP_SUBTYPE.TEXT:
      return "text";
    case WECHAT_APP_SUBTYPE.CHANNELS_VIDEO:
      return "Channels card";
    case WECHAT_APP_SUBTYPE.FILE_UPLOAD_NOTICE:
      return "file upload notice";
    case WECHAT_APP_SUBTYPE.GROUP_ANNOUNCEMENT:
      return "group announcement";
    case WECHAT_APP_SUBTYPE.MUSIC:
    case WECHAT_APP_SUBTYPE.VIDEO_LINK:
    case WECHAT_APP_SUBTYPE.LINK:
      return "link";
    case WECHAT_APP_SUBTYPE.FILE:
      return "file";
    default:
      return "message";
  }
}

export function sameEmbeddedQuote(stored: NonNullable<NativeMessage["quote"]>, current: NonNullable<NativeMessage["quote"]>): boolean {
  // An input saved while the daemon couldn't read this quote type was rendered
  // as "[Quoted message unsupported]". A later daemon that reads the same
  // source message changes only its own rendering, not the saved input.
  if (stored.state === "unsupported" && current.state === "embedded")
    return (["serverId", "type", "appMessageType", "senderId", "direction"] as const).every((field) => (stored[field] ?? null) === (current[field] ?? null));
  const compared = { ...current };
  // Older queued inputs do not consume these additive display fields. Keep
  // comparing every field they did receive; never replace their saved excerpt.
  for (const field of ["embeddedLink", "embeddedSticker", "embeddedSummary", "senderName", "partial"] as const) {
    if (!Object.hasOwn(stored, field)) delete compared[field];
  }
  return JSON.stringify(stored) === JSON.stringify(compared);
}

export function renderEmbeddedQuote(message: NativeMessage, permitted = true, imageBody?: string) {
  const comment = (message.body ?? "").slice(0, 16384);
  const source = message.quote;
  const unavailable = (state: string) => ({
    body: `${comment}${comment ? "\n\n" : ""}[Quoted message ${state}]`,
    image: false,
    // A sender the policy does not admit is not named.
    quote: { state, type: source?.type, senderId: (permitted && source?.senderId) || undefined },
  });
  if (!source) return unavailable("unavailable");
  if (!permitted) return unavailable("not permitted");
  const state = source.state ?? "missing";
  if (state === "recalled") return unavailable("recalled");
  if (
    !["embedded", "missing", "unsupported"].includes(state) ||
    (source.embeddedText != null && (typeof source.embeddedText !== "string" || source.embeddedText.length > 16384)) ||
    (source.embeddedImage != null && typeof source.embeddedImage !== "boolean")
  )
    return unavailable("invalid");
  const label = quotedLabel(source);
  const image = state === "embedded" && source.type === 3 && source.embeddedImage === true;
  const partialExcerpt = state === "embedded" && !image ? formatPartialQuoteExcerpt(source.partial) : undefined;
  if (state === "embedded" && !image && !source.embeddedText && !source.embeddedSummary && !partialExcerpt) return unavailable("invalid");
  const content =
    state === "missing"
      ? ""
      : image
        ? (imageBody ?? "[Image metadata embedded in quote; image not retrieved]")
        : source.embeddedSummary
          ? formatNativeSummary(source.embeddedSummary, source.embeddedText).slice(0, 16384)
          : (source.embeddedText ?? "");
  const status =
    state === "unsupported" ? `[${label} attachment unavailable from embedded quote]` : state === "missing" ? "[Embedded quote content unavailable]" : "";
  const suppliedName = source.senderName;
  const author =
    typeof suppliedName === "string" && suppliedName.trim() && suppliedName.length <= 4096 && !/[\u0000-\u001f\u007f-\u009f]/.test(suppliedName)
      ? suppliedName
      : (source.senderId ?? "unknown sender");
  if (partialExcerpt) {
    return {
      body: `${comment}${comment ? "\n\n" : ""}[Quoted excerpt from ${author}; embedded in reply]\n${partialExcerpt}\n[/Quoted excerpt]`,
      image: false,
      quote: { state, type: source.type, senderId: source.senderId ?? undefined },
    };
  }
  return {
    body: `${comment}${comment ? "\n\n" : ""}[Quoted ${label} from ${author}; embedded in reply]\n${[content, status].filter(Boolean).join("\n")}\n[/Quoted message]`,
    image,
    quote: { state, type: source.type, senderId: source.senderId ?? undefined },
  };
}
