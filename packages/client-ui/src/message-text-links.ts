import { sharedLinkTarget } from "./shared-link-target.ts";

export type MessageTextPart = { kind: "text"; start: number; text: string } | { kind: "link"; start: number; text: string; href: string };

// Linear, non-backtracking authority matcher (scheme + host + optional port).
// Path/query/fragment and authority-tail scanning are handled in `scanBalancedTail` so balanced
// delimiters stop at the first unmatched closing `)`, `]`, or `}` in strictly O(n) time.
// The host may be empty, so an address whose host starts with a non-ASCII letter is seen and refused.
const URL_AUTHORITY = /(?:https?:\/\/(?:\[[0-9a-fA-F:]+\]|[A-Za-z0-9.-]*)|www\.[A-Za-z0-9.-]*)(?::\d{1,5})?/gi;
// The authority of a message that is one address: also takes internationalized hosts.
const WHOLE_AUTHORITY =
  /^(?:https?:\/\/(?:\[[0-9a-f:]+\]|(?:[\p{L}\p{N}\p{M}._-]|(?![!-~])\p{S})+)|www\.(?:[\p{L}\p{N}\p{M}._-]|(?![!-~])\p{S})+)(?::\d{1,5})?(?=[/?#]|$)/iu;
// Non-ASCII letters, digits and marks, and the connectors that join them inside one name.
const ADDRESS_LETTER = /[\p{L}\p{N}\p{M}]|[\u00b7\u30fb\u2013\u200c\u200d](?=[\p{L}\p{N}])/uy;
// Emoji and other symbols, except CJK and fullwidth forms, which belong to the sentence.
const ADDRESS_SYMBOL = /(?![\u3000-\u303f\uff00-\uffef])\p{S}/uy;
// What follows a matched ASCII host when the real host goes on: a letter, or a symbol or invisible
// character with another label after it (`https://i❤.ws`, a soft hyphen inside a name).
const HOST_CONTINUES = /[\p{L}\p{N}\p{M}]|[\p{S}\p{M}\p{Cf}]+[\p{L}\p{N}\p{M}-]*\.[\p{L}\p{N}]/uy;
const HOST_RUN = /[\p{L}\p{N}\p{M}\p{S}\p{Cf}.-]+/uy;
const NON_ASCII_PASSWORD = /:[^\s/?#@]{0,128}@/uy;
const ADDRESS_START = /https?:\/\/|www\./iy;
const WWW_PREFIX = /^www\./i;
const VALID_WWW_TLD = /^(?:[a-z]{2,}|xn--[a-z0-9-]+)$/;

/** Length of the sticky `pattern` match at `index`, or 0. */
function matchLengthAt(pattern: RegExp, text: string, index: number): number {
  pattern.lastIndex = index;
  return pattern.exec(text)?.[0].length ?? 0;
}

function isAsciiAlnum(code: number): boolean {
  return (code >= 48 && code <= 57) || (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
}

function isUrlBodyChar(code: number): boolean {
  return code > 32 && code < 127 && code !== 34 && code !== 60 && code !== 62 && code !== 92 && code !== 96;
}

function isAllowedHostBoundaryChar(code: number): boolean {
  // Trailing punctuation or enclosing brackets that may directly follow a bare host
  // (`?` already routes into `scanBalancedTail` before this check).
  return (
    code === 46 || // .
    code === 44 || // ,
    code === 59 || // ;
    code === 33 || // !
    code === 39 || // '
    code === 40 || // (
    code === 41 || // )
    code === 91 || // [
    code === 93 || // ]
    code === 123 || // {
    code === 125 // }
  );
}

function isColonTrailingBoundary(code: number): boolean {
  return (
    !isUrlBodyChar(code) || code === 41 || code === 93 || code === 125 || code === 44 || code === 59 || code === 46 || code === 33 || code === 63 || code === 39
  );
}

function hasValidPrefixBoundary(text: string, start: number): boolean {
  if (start === 0) return true;
  const prev = text.charCodeAt(start - 1);
  // Reject addresses embedded in words, other schemes, paths, domains, or @mentions.
  if (isAsciiAlnum(prev) || prev === 95 || prev === 43 || prev === 45 || prev === 46 || prev === 47 || prev === 64) {
    return false;
  }
  // Reject `<ascii-scheme>:https://...` or `mailto:www....` while allowing `官网:https://...`.
  if (prev === 58 && start >= 2 && isAsciiAlnum(text.charCodeAt(start - 2))) {
    return false;
  }
  return true;
}

const ADDRESS_SEPARATORS = "/=#_-&";

/** Whether `[` before `index` opens an emoji code after the address (`/docs[微笑]`), not a value in it (`?q=[微笑]`). */
function opensEmojiCode(text: string, index: number): boolean {
  return text[index - 1] === "[" && !ADDRESS_SEPARATORS.includes(text[index - 2]);
}

/**
 * Whether the ASCII text before `index` shows that the address goes on into a non-ASCII letter:
 * a separator, a percent escape, or a bracket that belongs to the address. A `(` does only after `_`
 * (`/wiki/WeChat_(应用)`): elsewhere it more often opens a note about the address.
 */
function continuesIntoLetters(text: string, index: number): boolean {
  const before = text[index - 1];
  if (before === "(") return text[index - 2] === "_";
  if (before === "[") return !opensEmojiCode(text, index);
  return ADDRESS_SEPARATORS.includes(before) || /^%[0-9a-f]{2}$/i.test(text.slice(index - 3, index));
}

/**
 * - `authority`: ASCII only, and stops before `/`, `?` or `#`.
 * - `embedded`: an address inside other text. Non-ASCII letters belong to it once one directly
 *   follows a character that shows the address goes on; otherwise they are the sentence's.
 * - `whole`: the message is only this address, so non-ASCII letters and symbols belong to it.
 */
type ScanMode = "authority" | "embedded" | "whole";

/**
 * Scans an address's characters from `from` and stops before any unmatched closing `)`, `]` or `}`,
 * before whitespace and sentence punctuation, and before another address glued on after non-ASCII text.
 */
function scanBalancedTail(text: string, from: number, mode: ScanMode): { end: number; lastAt: number } {
  let parenDepth = 0;
  let bracketDepth = 0;
  let braceDepth = 0;
  let lastAt = -1;
  let lettersBelong = mode === "whole";
  let afterNonAscii = false;
  let i = from;
  while (i < text.length) {
    const ch = text.charCodeAt(i);
    if (ch > 127) {
      if (mode === "authority" || opensEmojiCode(text, i)) break;
      const letter = matchLengthAt(ADDRESS_LETTER, text, i);
      if (letter && !lettersBelong) lettersBelong = continuesIntoLetters(text, i);
      const length = letter || (mode === "whole" ? matchLengthAt(ADDRESS_SYMBOL, text, i) : 0);
      if (!length || !lettersBelong) break;
      afterNonAscii = true;
      i += length;
      continue;
    }
    if (mode === "whole" ? ch <= 32 || ch === 127 : !isUrlBodyChar(ch)) break;
    if (mode === "authority" && (ch === 47 || ch === 63 || ch === 35)) break;
    if (afterNonAscii && matchLengthAt(ADDRESS_START, text, i)) break;
    afterNonAscii = false;
    if (ch === 40) {
      parenDepth++;
    } else if (ch === 41) {
      if (parenDepth === 0) break;
      parenDepth--;
    } else if (ch === 91) {
      bracketDepth++;
    } else if (ch === 93) {
      if (bracketDepth === 0) break;
      bracketDepth--;
    } else if (ch === 123) {
      braceDepth++;
    } else if (ch === 125) {
      if (braceDepth === 0) break;
      braceDepth--;
    } else if (ch === 64) {
      lastAt = i;
    }
    i++;
  }
  return { end: i, lastAt };
}

function trimCandidateEnd(text: string, start: number, initialEnd: number): number {
  let end = initialEnd;
  while (end > start) {
    const ch = text.charCodeAt(end - 1);
    // Trim English trailing punctuation (. , ; : ! ? ') and unclosed trailing openers (( [ {).
    if (ch === 46 || ch === 44 || ch === 59 || ch === 58 || ch === 33 || ch === 63 || ch === 39 || ch === 40 || ch === 91 || ch === 123) {
      end--;
    } else {
      break;
    }
  }
  return end;
}

function validatedLinkHref(raw: string): string | null {
  const isWww = WWW_PREFIX.test(raw);
  const target = sharedLinkTarget(isWww ? `https://${raw}` : raw);
  if (!target) return null;
  let hostname: string;
  try {
    hostname = new URL(target.href).hostname.toLowerCase();
  } catch {
    return null;
  }
  if (!/[a-z0-9]/.test(hostname) || hostname.startsWith(".") || hostname.includes("..")) return null;
  if (isWww) {
    const labels = hostname.split(".");
    if (labels[0] !== "www" || labels.length < 3 || !labels.every(Boolean)) return null;
    if (!VALID_WWW_TLD.test(labels[labels.length - 1])) return null;
  }
  return target.href;
}

/**
 * The link for a message that is one address and nothing else, up to trailing ASCII punctuation.
 * Returns null when the text could be an address with a sentence around it.
 */
function wholeMessageLink(text: string): Extract<MessageTextPart, { kind: "link" }> | null {
  const trimmed = text.trim();
  const authority = WHOLE_AUTHORITY.exec(trimmed)?.[0];
  if (!authority) return null;
  // No top-level domain mixes ASCII letters with another script, so `example.com看看` is a host with text glued on.
  const lastLabel = authority.replace(/:\d*$/, "").split(".").pop() ?? "";
  if (/[a-z]/i.test(lastLabel) && /[^\p{Script=Latin}\p{Script=Common}\p{Script=Inherited}]/u.test(lastLabel)) return null;
  if (scanBalancedTail(trimmed, authority.length, "whole").end !== trimmed.length) return null;
  const raw = trimmed.slice(0, trimCandidateEnd(trimmed, 0, trimmed.length));
  const href = validatedLinkHref(raw);
  return href ? { kind: "link", start: text.length - text.trimStart().length, text: raw, href } : null;
}

/** Whether the host matched up to `end` is only the first part of the address's real host. */
function isShortenedHost(text: string, end: number): boolean {
  const next = text.charCodeAt(end);
  if (next > 127) return matchLengthAt(HOST_CONTINUES, text, end) > 0;
  return next === 58 && text.charCodeAt(end + 1) > 127 && matchLengthAt(NON_ASCII_PASSWORD, text, end) > 0;
}

/**
 * Splits message text into plain-text and validated web-link parts without altering visible text.
 * Matches only explicit `http://`, `https://`, and `www.` addresses (validated via `sharedLinkTarget`).
 */
export function splitMessageText(text: string): MessageTextPart[] {
  if (!text) return [];
  const parts: MessageTextPart[] = [];
  const whole = wholeMessageLink(text);
  if (whole) {
    if (whole.start > 0) parts.push({ kind: "text", start: 0, text: text.slice(0, whole.start) });
    parts.push(whole);
    const end = whole.start + whole.text.length;
    if (end < text.length) parts.push({ kind: "text", start: end, text: text.slice(end) });
    return parts;
  }
  const matcher = new RegExp(URL_AUTHORITY.source, "gi");
  let cursor = 0;
  // Monotonic high-water mark for detecting `@` in authority tails without O(n^2) rescanning.
  let authorityScanEnd = 0;
  let authorityLastAt = -1;
  // End of a refused host, inside which a `www.` is not an address of its own.
  let refusedHostEnd = 0;

  for (;;) {
    const match = matcher.exec(text);
    if (!match) break;
    const start = match.index;
    const authEnd = start + match[0].length;
    if (!hasValidPrefixBoundary(text, start)) continue;
    if (start < refusedHostEnd && WWW_PREFIX.test(match[0])) continue;
    if (isShortenedHost(text, authEnd)) {
      refusedHostEnd = authEnd + matchLengthAt(HOST_RUN, text, authEnd);
      continue;
    }
    // Only a scheme, with no host this matcher knows.
    if (match[0].endsWith("/")) continue;

    let scannedEnd = authEnd;
    if (authEnd < text.length) {
      const next = text.charCodeAt(authEnd);
      if (next === 47 || next === 63 || next === 35) {
        // Path, query, or fragment starts directly after the matched authority.
        scannedEnd = scanBalancedTail(text, authEnd, "embedded").end;
      } else if (isUrlBodyChar(next)) {
        if (authEnd >= authorityScanEnd) {
          const tail = scanBalancedTail(text, authEnd, "authority");
          authorityScanEnd = tail.end;
          authorityLastAt = tail.lastAt;
        }
        const hasAt = authorityLastAt >= authEnd;
        const badColon = next === 58 && authEnd + 1 < text.length && !isColonTrailingBoundary(text.charCodeAt(authEnd + 1));
        const badHostFollow = next !== 58 && !isAllowedHostBoundaryChar(next);
        if (hasAt || badColon || badHostFollow) {
          matcher.lastIndex = scanBalancedTail(text, authEnd, "embedded").end;
          continue;
        }
      }
    }

    matcher.lastIndex = scannedEnd;
    const end = trimCandidateEnd(text, start, scannedEnd);
    if (end <= start) continue;
    const raw = text.slice(start, end);
    const href = validatedLinkHref(raw);
    if (!href) continue;

    if (start > cursor) {
      parts.push({ kind: "text", start: cursor, text: text.slice(cursor, start) });
    }
    parts.push({ kind: "link", start, text: raw, href });
    cursor = end;
  }

  if (cursor < text.length) {
    parts.push({ kind: "text", start: cursor, text: text.slice(cursor) });
  }
  return parts;
}
