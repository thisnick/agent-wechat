import {
  WECHAT_APP_SUBTYPE,
  WECHAT_MESSAGE_TYPE,
  type NativeMessage,
  type NativePartialQuote,
  type QuotePartialSelection,
  type QuoteSendReference,
} from "@agent-wechat/shared";
import { mapRenderedSelectionToSource } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import { canReply, validQuotePartialText, validQuoteReference } from "./reply.ts";

/** Local composer state for a highlighted substring within a quoted message. */
export type PartialQuoteDraft = {
  text: string;
  occurrence?: number;
  truncatedBefore: boolean;
  truncatedAfter: boolean;
};

/** Composer reply target, optionally narrowed to a highlighted excerpt of the message. */
export type ReplyDraft = {
  message: NativeMessage;
  partial?: PartialQuoteDraft;
};

/** Normalize a whole-message or partial-text reply argument into its message and optional excerpt. */
export function unwrapReplyDraft(reply: NativeMessage | ReplyDraft | undefined): { message?: NativeMessage; partial?: PartialQuoteDraft } {
  if (!reply) return {};
  return "message" in reply ? { message: reply.message, partial: reply.partial } : { message: reply };
}

/** Localized error copy for partial-quote admission failures from the hub. */
export function partialQuoteErrorMessages(): Record<string, string> {
  return {
    invalid_quote_partial_text: t("session.invalidQuotePartialText"),
    quote_partial_text_ambiguous: t("session.quotePartialTextAmbiguous"),
    quote_partial_text_not_found: t("session.quotePartialTextNotFound"),
    quote_partial_text_unsupported: t("session.quotePartialTextUnsupported"),
  };
}

/** Format a partial-quote excerpt with leading/trailing ellipsis markers. */
export function formatPartialQuoteText(partial: Pick<NativePartialQuote, "text" | "truncatedBefore" | "truncatedAfter">): string {
  return `${partial.truncatedBefore ? "…" : ""}${partial.text}${partial.truncatedAfter ? "…" : ""}`;
}

/** True when a message's rendered text body supports highlighting a partial-text quote. */
export function canPartialQuoteMessage(message: NativeMessage): boolean {
  if (!canReply(message) || !message.body) return false;
  if (message.type === WECHAT_MESSAGE_TYPE.TEXT) return true;
  if (message.type === WECHAT_MESSAGE_TYPE.APP) {
    const subtype = message.appMessageType ?? (message.quote ? WECHAT_APP_SUBTYPE.QUOTE_REPLY : 0);
    return subtype === WECHAT_APP_SUBTYPE.TEXT || subtype === WECHAT_APP_SUBTYPE.QUOTE_REPLY;
  }
  return false;
}

/** Build the API `QuoteSendReference` for a whole-message or partial-text reply draft. */
export function buildQuoteSendReference(reply: ReplyDraft): QuoteSendReference | undefined {
  if (!reply.message.serverId) return undefined;
  const partial: QuotePartialSelection | undefined = reply.partial
    ? {
        text: reply.partial.text,
        ...(reply.partial.occurrence !== undefined ? { occurrence: reply.partial.occurrence } : {}),
      }
    : undefined;
  const ref: QuoteSendReference = {
    messageId: reply.message.id,
    serverId: reply.message.serverId,
    ...(partial ? { partial } : {}),
  };
  return validQuoteReference(ref) ? ref : undefined;
}

/** True when two `QuoteSendReference` values target the exact same message and excerpt. */
export function sameQuoteSendReference(a: QuoteSendReference | undefined | null, b: QuoteSendReference | undefined | null): boolean {
  if (!a && !b) return true;
  if (!a || !b) return false;
  return a.messageId === b.messageId && a.serverId === b.serverId && a.partial?.text === b.partial?.text && a.partial?.occurrence === b.partial?.occurrence;
}

/**
 * Scan all char-boundary matches of `needle` inside `source`, mirroring Rust's
 * `str::char_indices()` scan (so overlapping matches and astral surrogate pairs agree).
 */
export function findPartialOccurrences(source: string, needle: string): number[] {
  if (!needle) return [];
  const matches: number[] = [];
  for (let i = 0; i <= source.length - needle.length; ) {
    if (source.startsWith(needle, i)) matches.push(i);
    const code = source.charCodeAt(i);
    i += code >= 0xd800 && code <= 0xdbff && i + 1 < source.length ? 2 : 1;
  }
  return matches;
}

/**
 * Resolve a source-text UTF-16 range `[start, end]` into a `PartialQuoteDraft`.
 * Returns `null` for empty/whitespace selections, or `undefined` when the trimmed
 * selection spans the entire message (callers downgrade cleanly to a whole-message quote).
 */
export function buildPartialSelectionFromSource(source: string, start: number, end: number): PartialQuoteDraft | null | undefined {
  if (!source || start < 0 || end <= start || end > source.length) return null;
  let trimmedStart = start;
  let trimmedEnd = end;
  while (trimmedStart < trimmedEnd && (source[trimmedStart] === "\r" || source[trimmedStart] === "\n")) {
    trimmedStart++;
  }
  while (trimmedEnd > trimmedStart && (source[trimmedEnd - 1] === "\r" || source[trimmedEnd - 1] === "\n")) {
    trimmedEnd--;
  }
  if (trimmedEnd <= trimmedStart) return null;
  const selected = source.slice(trimmedStart, trimmedEnd);
  if (!selected.trim()) return null;
  let contentStart = 0;
  let contentEnd = source.length;
  while (contentStart < contentEnd && (source[contentStart] === "\r" || source[contentStart] === "\n")) {
    contentStart++;
  }
  while (contentEnd > contentStart && (source[contentEnd - 1] === "\r" || source[contentEnd - 1] === "\n")) {
    contentEnd--;
  }
  if (trimmedStart <= contentStart && trimmedEnd >= contentEnd) return undefined;
  if (!validQuotePartialText(selected)) return null;
  const occurrences = findPartialOccurrences(source, selected);
  const index = occurrences.indexOf(trimmedStart);
  if (index < 0) return null;
  return {
    text: selected,
    ...(occurrences.length > 1 ? { occurrence: index } : {}),
    truncatedBefore: trimmedStart > 0,
    truncatedAfter: trimmedEnd < source.length,
  };
}

/** Rehydrate a persisted `QuotePartialSelection` against a restored message's body. */
export function resolveRestoredPartialSelection(message: NativeMessage, partial: QuotePartialSelection | undefined): PartialQuoteDraft | undefined {
  if (!partial || !canPartialQuoteMessage(message) || !message.body) return undefined;
  const occurrences = findPartialOccurrences(message.body, partial.text);
  const idx = partial.occurrence ?? 0;
  if (occurrences.length === 0 || (occurrences.length > 1 && partial.occurrence === undefined) || idx >= occurrences.length) {
    return undefined;
  }
  const start = occurrences[idx];
  if (start === undefined) return undefined;
  const end = start + partial.text.length;
  if (start === 0 && end === message.body.length) return undefined;
  return {
    text: partial.text,
    ...(occurrences.length > 1 ? { occurrence: idx } : {}),
    truncatedBefore: start > 0,
    truncatedAfter: end < message.body.length,
  };
}

export type DomSelectionQuote = {
  message: NativeMessage;
  messageElement: HTMLElement;
  partial?: PartialQuoteDraft;
  rect: { top: number; bottom: number; left: number; right: number; lastLeft: number; lastRight: number };
};

function partialQuoteContainer(node: Node | null): HTMLElement | null {
  const element = node instanceof Element ? node : node?.parentElement;
  return element?.closest<HTMLElement>("[data-partial-quote-message-id]") ?? null;
}

function offsetInside(root: Node, target: Node, offset: number): number | null {
  try {
    const probe = document.createRange();
    probe.setStart(root, 0);
    probe.setEnd(target, offset);
    return probe.toString().length;
  } catch {
    return null;
  }
}

/** Inspect the browser DOM `Selection` and return a single-message quote target, or `null`. */
export function resolveDomSelectionQuote(selection: Selection | null, messages: readonly NativeMessage[]): DomSelectionQuote | null {
  if (!selection || selection.isCollapsed || selection.rangeCount !== 1) return null;
  const range = selection.getRangeAt(0);
  const startContainer = partialQuoteContainer(range.startContainer);
  const endContainer = partialQuoteContainer(range.endContainer);
  if (!startContainer || startContainer !== endContainer) return null;
  const messageId = startContainer.dataset.partialQuoteMessageId;
  if (!messageId) return null;
  const message = messages.find((item) => item.id === messageId);
  if (!message || !canPartialQuoteMessage(message) || !message.body) return null;

  const renderedStart = offsetInside(startContainer, range.startContainer, range.startOffset);
  const renderedEnd = offsetInside(startContainer, range.endContainer, range.endOffset);
  if (renderedStart === null || renderedEnd === null || renderedEnd <= renderedStart) return null;
  const mapped = mapRenderedSelectionToSource(message.body, renderedStart, renderedEnd);
  if (!mapped) return null;
  const partial = buildPartialSelectionFromSource(message.body, mapped.start, mapped.end);
  if (partial === null) return null;

  const rects = Array.from(range.getClientRects()).filter((r) => r.width > 0 || r.height > 0);
  const first = rects[0] ?? range.getBoundingClientRect();
  const last = rects[rects.length - 1] ?? first;
  if (first.width === 0 && first.height === 0) return null;
  const messageElement = startContainer.closest<HTMLElement>("article.message") ?? startContainer;
  return {
    message,
    messageElement,
    partial,
    rect: {
      top: first.top,
      bottom: last.bottom,
      left: first.left,
      right: first.right,
      lastLeft: last.left,
      lastRight: last.right,
    },
  };
}
