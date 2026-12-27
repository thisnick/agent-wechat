import aliases from "./emoji-aliases.json" with { type: "json" };
import { splitMessageText } from "./message-text-links.ts";

// Unicode approximations for display only. Never feed this text into a send,
// copy, search query, message receipt or cache: those retain the source text.
const escaped = Object.keys(aliases)
  .sort((a, b) => b.length - a.length)
  .map((alias) => alias.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
// An address that is not linked, such as one with credentials, keeps the codes that are part of it and
// ends before any other code, by the rule `splitMessageText` uses for links.
const codeAfterAddress = `(?:${escaped.filter((alias) => alias.startsWith("\\[")).join("|")})(?![/?=&#_-][\\p{L}\\p{N}])`;
const addressCharacter = "[^\\s<>\\u3000-\\u303f\\uff00-\\uffef\\u2018-\\u2027]";
const unlinkedAddress = `(?:[hH][tT][tT][pP][sS]?://|[wW][wW][wW]\\.)(?:[=#_&-]\\[|(?!${codeAfterAddress})${addressCharacter})+`;
const tokens = new RegExp(`${unlinkedAddress}|${escaped.join("|")}`, "gu");
const catalog: Readonly<Record<string, string>> = aliases;

const mayHaveAddress = /https?:\/\/|www\./i;

/** Replaces emoji codes in one plain-text part of `splitMessageText`. */
export function emojiTextPart(text: string): string {
  return text.replace(tokens, (token) => catalog[token] ?? token);
}

/** Replaces emoji codes outside web addresses, which end where `MessageText` ends its links. */
export function emojiText(text: string): string {
  if (!mayHaveAddress.test(text)) return emojiTextPart(text);
  return splitMessageText(text)
    .map((part) => (part.kind === "link" ? part.text : emojiTextPart(part.text)))
    .join("");
}

/**
 * Map a UTF-16 selection range `[renderedStart, renderedEnd]` inside a rendered `MessageText`
 * (`splitMessageText` + `emojiTextPart` on plain-text segments) back to exact source offsets in `source`.
 * Selecting any part of a display-only emoji glyph expands cleanly to its full `[Alias]` source token.
 */
export function mapRenderedSelectionToSource(source: string, renderedStart: number, renderedEnd: number): { start: number; end: number; text: string } | null {
  if (!source || renderedStart < 0 || renderedEnd <= renderedStart) return null;
  type Segment = { dispStart: number; dispEnd: number; srcStart: number; srcEnd: number; atomic: boolean };
  const segments: Segment[] = [];
  const matcher = new RegExp(tokens.source, tokens.flags);
  let dispCursor = 0;

  for (const part of splitMessageText(source)) {
    if (part.kind === "link") {
      const len = part.text.length;
      segments.push({ dispStart: dispCursor, dispEnd: dispCursor + len, srcStart: part.start, srcEnd: part.start + len, atomic: false });
      dispCursor += len;
      continue;
    }
    let localCursor = 0;
    for (const match of part.text.matchAll(matcher)) {
      const token = match[0];
      const index = match.index ?? 0;
      const replacement = catalog[token];
      if (replacement === undefined) continue;
      if (index > localCursor) {
        const len = index - localCursor;
        segments.push({
          dispStart: dispCursor,
          dispEnd: dispCursor + len,
          srcStart: part.start + localCursor,
          srcEnd: part.start + index,
          atomic: false,
        });
        dispCursor += len;
      }
      segments.push({
        dispStart: dispCursor,
        dispEnd: dispCursor + replacement.length,
        srcStart: part.start + index,
        srcEnd: part.start + index + token.length,
        atomic: true,
      });
      dispCursor += replacement.length;
      localCursor = index + token.length;
    }
    if (localCursor < part.text.length) {
      const len = part.text.length - localCursor;
      segments.push({
        dispStart: dispCursor,
        dispEnd: dispCursor + len,
        srcStart: part.start + localCursor,
        srcEnd: part.start + part.text.length,
        atomic: false,
      });
      dispCursor += len;
    }
  }
  const clampedStart = Math.min(renderedStart, dispCursor);
  const clampedEnd = Math.min(renderedEnd, dispCursor);
  if (clampedEnd <= clampedStart) return null;

  let srcStart: number | undefined;
  let srcEnd: number | undefined;
  for (const seg of segments) {
    if (srcStart === undefined && clampedStart < seg.dispEnd) {
      srcStart = seg.atomic ? seg.srcStart : seg.srcStart + Math.max(0, clampedStart - seg.dispStart);
    }
    if (clampedEnd <= seg.dispEnd) {
      srcEnd = seg.atomic ? seg.srcEnd : seg.srcStart + Math.max(0, clampedEnd - seg.dispStart);
      break;
    }
  }
  if (srcStart === undefined || srcEnd === undefined || srcEnd <= srcStart) return null;
  return { start: srcStart, end: srcEnd, text: source.slice(srcStart, srcEnd) };
}
