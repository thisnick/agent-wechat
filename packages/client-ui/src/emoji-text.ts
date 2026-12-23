import aliases from "./emoji-aliases.json" with { type: "json" };

// Unicode approximations for display only. Never feed this text into a send,
// copy, search query, message receipt or cache: those retain the source text.
const escaped = Object.keys(aliases)
  .sort((a, b) => b.length - a.length)
  .map((alias) => alias.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
const tokens = new RegExp(`(?:[hH][tT][tT][pP][sS]?:\\/\\/|[wW][wW][wW]\\.)[^\\s<>]+|${escaped.join("|")}`, "g");
const catalog: Readonly<Record<string, string>> = aliases;

export function emojiText(text: string): string {
  return text.replace(tokens, (token) => catalog[token] ?? token);
}

/**
 * Map a UTF-16 selection range `[renderedStart, renderedEnd]` inside `emojiText(source)`
 * back to exact source offsets in `source`. Selecting any part of a display-only emoji glyph
 * expands cleanly to its full `[Alias]` source token.
 */
export function mapRenderedSelectionToSource(source: string, renderedStart: number, renderedEnd: number): { start: number; end: number; text: string } | null {
  if (!source || renderedStart < 0 || renderedEnd <= renderedStart) return null;
  type Segment = { dispStart: number; dispEnd: number; srcStart: number; srcEnd: number; atomic: boolean };
  const segments: Segment[] = [];
  let srcCursor = 0;
  let dispCursor = 0;
  const matcher = new RegExp(tokens.source, "g");
  for (const match of source.matchAll(matcher)) {
    const token = match[0];
    const index = match.index ?? 0;
    const replacement = catalog[token];
    if (replacement === undefined) continue;
    if (index > srcCursor) {
      const len = index - srcCursor;
      segments.push({ dispStart: dispCursor, dispEnd: dispCursor + len, srcStart: srcCursor, srcEnd: index, atomic: false });
      dispCursor += len;
    }
    segments.push({ dispStart: dispCursor, dispEnd: dispCursor + replacement.length, srcStart: index, srcEnd: index + token.length, atomic: true });
    dispCursor += replacement.length;
    srcCursor = index + token.length;
  }
  if (srcCursor < source.length) {
    const len = source.length - srcCursor;
    segments.push({ dispStart: dispCursor, dispEnd: dispCursor + len, srcStart: srcCursor, srcEnd: source.length, atomic: false });
    dispCursor += len;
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
