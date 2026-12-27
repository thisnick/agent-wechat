import { sharedLinkTarget } from "./shared-link-target.ts";

export type MessageTextPart = { kind: "text"; start: number; text: string } | { kind: "link"; start: number; text: string; href: string };

// Linear, non-backtracking authority matcher (scheme + host + optional port).
// Path/query/fragment and authority-tail scanning are handled in `scanBalancedTail` so balanced
// delimiters stop at the first unmatched closing `)`, `]`, or `}` in strictly O(n) time.
const URL_AUTHORITY = /(?:https?:\/\/(?:\[[0-9a-fA-F:]+\]|[A-Za-z0-9.-]+)|www\.[A-Za-z0-9.-]+)(?::\d{1,5})?/gi;
const WWW_PREFIX = /^www\./i;
const VALID_WWW_TLD = /^(?:[a-z]{2,}|xn--[a-z0-9-]+)$/;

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

/**
 * Scans URL-body characters starting at `from` and stops immediately before any unmatched
 * closing `)`, `]`, or `}`. When `stopAtPathDelimiter` is true, also stops before `/`, `?`, `#`.
 */
function scanBalancedTail(text: string, from: number, stopAtPathDelimiter: boolean): { end: number; lastAt: number } {
  let parenDepth = 0;
  let bracketDepth = 0;
  let braceDepth = 0;
  let lastAt = -1;
  let i = from;
  while (i < text.length) {
    const ch = text.charCodeAt(i);
    if (!isUrlBodyChar(ch) || (stopAtPathDelimiter && (ch === 47 || ch === 63 || ch === 35))) break;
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
 * Splits message text into plain-text and validated web-link parts without altering visible text.
 * Matches only explicit `http://`, `https://`, and `www.` addresses (validated via `sharedLinkTarget`).
 */
export function splitMessageText(text: string): MessageTextPart[] {
  if (!text) return [];
  const parts: MessageTextPart[] = [];
  const matcher = new RegExp(URL_AUTHORITY.source, "gi");
  let cursor = 0;
  // Monotonic high-water mark for detecting `@` in authority tails without O(n^2) rescanning.
  let authorityScanEnd = 0;
  let authorityLastAt = -1;

  for (;;) {
    const match = matcher.exec(text);
    if (!match) break;
    const start = match.index;
    const authEnd = start + match[0].length;
    if (!hasValidPrefixBoundary(text, start)) continue;

    let scannedEnd = authEnd;
    if (authEnd < text.length) {
      const next = text.charCodeAt(authEnd);
      if (next === 47 || next === 63 || next === 35) {
        // Path, query, or fragment starts directly after the matched authority.
        scannedEnd = scanBalancedTail(text, authEnd, false).end;
      } else if (isUrlBodyChar(next)) {
        if (authEnd >= authorityScanEnd) {
          const tail = scanBalancedTail(text, authEnd, true);
          authorityScanEnd = tail.end;
          authorityLastAt = tail.lastAt;
        }
        const hasAt = authorityLastAt >= authEnd;
        const badColon = next === 58 && authEnd + 1 < text.length && !isColonTrailingBoundary(text.charCodeAt(authEnd + 1));
        const badHostFollow = next !== 58 && !isAllowedHostBoundaryChar(next);
        if (hasAt || badColon || badHostFollow) {
          matcher.lastIndex = scanBalancedTail(text, authEnd, false).end;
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
