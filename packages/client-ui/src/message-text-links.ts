import aliases from "./emoji-aliases.json" with { type: "json" };
import { sharedLinkTarget } from "./shared-link-target.ts";

export type MessageTextPart = { kind: "text"; start: number; text: string } | { kind: "link"; start: number; text: string; href: string };

// Linear, non-backtracking authority matcher (scheme + host + optional port).
// Path/query/fragment and authority-tail scanning are handled in `scanBalancedTail` so balanced
// delimiters stop at the first unmatched closing `)`, `]`, or `}` in strictly O(n) time.
// The host may be empty, so an address whose host starts with a non-ASCII letter is seen and refused.
const URL_AUTHORITY = /(?:https?:\/\/(?:\[[0-9a-fA-F:]+\]|[A-Za-z0-9.-]*)|www\.[A-Za-z0-9.-]*)(?::\d{1,5})?/gi;
// The authority of a message that is one address: also takes internationalized hosts.
const WHOLE_AUTHORITY =
  /^(?:https?:\/\/(?:\[[0-9a-f:]+\]|(?:[\p{L}\p{N}\p{M}\u00b7\u30fb._-]|(?![!-~])\p{S})+)|www\.(?:[\p{L}\p{N}\p{M}\u00b7\u30fb._-]|(?![!-~])\p{S})+)(?::\d{1,5})?(?=[/?#]|$)/iu;
// Non-ASCII letters, digits and marks, and the connectors that join them inside one name.
const ADDRESS_LETTER = /[\p{L}\p{N}\p{M}]|[\u00b7\u30fb\u2013\u200c\u200d](?=[\p{L}\p{N}])/uy;
// Accented Latin letters are always part of an address (`/café`): unlike Chinese text, a following word has a space before it.
const LATIN_LETTER = /(?![\uff00-\uffef])\p{Script=Latin}|[\u0300-\u036f]/uy;
// Emoji and other symbols, except CJK and fullwidth forms, which belong to the sentence.
const ADDRESS_SYMBOL = /(?![\u3000-\u303f\uff00-\uffef])\p{S}/uy;
// A symbol, middle dot or invisible character after a matched ASCII host, when another label after it
// shows that the real host goes on (`https://i❤.ws`, `https://col·legi.cat`, a soft hyphen in a name).
const HOST_CONTINUES = /(?![\u3000-\u303f\uff00-\uffef])[\p{S}\p{Cf}\u00b7\u30fb][\p{L}\p{N}\p{M}\p{S}\p{Cf}\u00b7\u30fb-]*\.[\p{L}\p{N}]/uy;
const HOST_RUN = /[\p{L}\p{N}\p{M}\p{S}\p{Cf}\u00b7\u30fb.-]+/uy;
// Scripts written without spaces after a link, so a letter of one may start the sentence and not belong to the host.
const CJK_LETTER = /(?=\p{L})[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/uy;
const HOST_LETTER = /[\p{L}\p{N}\p{M}]/uy;
const LABEL_RUN = /[\p{L}\p{N}\p{M}\p{S}\p{Cf}\u00b7\u30fb_-]+/uy;
// What after that run shows it was part of the address: another label, a port, a path or an `@`.
const ADDRESS_GOES_ON = /\.[\p{L}\p{N}\p{M}\p{S}\p{Cf}]|[/:?#@]/uy;
const COMPLETE_HOST = /^(?:https?:\/\/)?(?:[a-z0-9-]+\.)+(?:[a-z]{2,}|xn--[a-z0-9-]+)$/i;
// Where credentials before an `@` would have to end. Chinese and other sentence punctuation ends them too, so a
// sentence that mentions an `@` later keeps its link.
const USERINFO_STOP = /(?![\p{L}\p{N}])[\s/?#@\u2010-\u2027\u3000-\u303f\uff00-\uffef]/gu;
// Schemes that contain another address, unlike a label such as `Link:`.
const WRAPPING_SCHEME = /(?:^|[^a-z0-9])(?:blob|filesystem|jar|javascript|mailto|view-source):$/i;
// A path after a dotted name or another scheme, which an address after `-`, `.` or `:` belongs to
// (`example.com/a-https://…`), unlike a label such as `iOS/Android:`.
const INSIDE_PATH = /(?::\/|[a-z0-9]\.[a-z]{2,}(?::\d+)?)\/[a-z0-9._~%:/-]*[-.:]$/i;
// How far before an address its label, path or emphasis markers are looked for, which keeps the scan linear.
const LOOK_BEHIND = 48;
// `*`, `_` and `~~` directly before an address or its label, as in `**https://example.com**` and `**Link:https://example.com**`.
const OPENING_MARKERS = /((?:[*_]|~~){1,6})$|(?:^|[^a-z0-9*_~])((?:[*_]|~~){1,6})(?![:,.;!?)\u3001\u3002\uff01-\uff1f])[^\s*_~/@]+$/i;
// What after a closing marker shows that it is a character of the address.
const ADDRESS_AFTER_MARKER = /[/=&#%+_~*-]|[?.,:;!]?[a-z0-9]/iy;
// What after a marker can be more of the address (`/Foo_(bar)`, `/WeChat_应用`) or the sentence's.
const UNCLEAR_AFTER_MARKER = /[([{@$\p{L}\p{N}]/uy;
// A host with text glued to it: a later label, or the last one, that goes from Latin letters or digits into another script.
const GLUED_LATER_LABEL = /\.[\p{Script=Latin}\p{M}0-9_-]+[^\p{Script=Latin}\p{M}0-9._-]/u;
const GLUED_LABEL = /[\p{Script=Latin}\p{M}0-9_-][^\p{Script=Latin}\p{M}0-9._-]/u;
const ADDRESS_START = /https?:\/\/|www\./iy;
const EXPLICIT_START = /https?:\/\//iy;
const JOINED_START = /[*_~]{0,6}https?:\/\//iy;
const PORT = /:\d{1,5}/y;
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
    code === 124 || // |
    code === 125 // }
  );
}

function isColonTrailingBoundary(code: number): boolean {
  return (
    !isUrlBodyChar(code) || code === 41 || code === 93 || code === 125 || code === 44 || code === 59 || code === 46 || code === 33 || code === 63 || code === 39
  );
}

/** Whether an address may start at `start`, or is a part of the word, address or mention before it. */
function hasValidPrefixBoundary(text: string, start: number, isWww: boolean): boolean {
  if (start === 0) return true;
  const prev = text.charCodeAt(start - 1);
  if (isAsciiAlnum(prev) || prev === 47 || prev === 64) return false;
  const afterWord = start >= 2 && isAsciiAlnum(text.charCodeAt(start - 2));
  // `www.` alone is a weaker sign of an address: also refuse it after `_ + - .` and `word:`.
  if (isWww) return prev !== 95 && prev !== 43 && prev !== 45 && prev !== 46 && !(prev === 58 && afterWord);
  // `git+https://` and `snake_https://` are words, while `Link:https://`, `1.https://` and `_https://` are not.
  if (prev === 43) return !afterWord;
  if (prev === 95) {
    let run = start - 1;
    while (run > 0 && text.charCodeAt(run - 1) === 95) run--;
    return run === 0 || !isAsciiAlnum(text.charCodeAt(run - 1));
  }
  const before = text.slice(Math.max(0, start - LOOK_BEHIND), start);
  return !WRAPPING_SCHEME.test(before) && !INSIDE_PATH.test(before);
}

const ADDRESS_SEPARATORS = "/=#_-&";

const EMOJI_CODES = new Set(Object.keys(aliases).filter((alias) => alias.startsWith("[")));
const LONGEST_EMOJI_CODE = Math.max(...Array.from(EMOJI_CODES, (code) => code.length));

// Address text after an emoji code, which makes the code part of the address (`?a[666]=1`).
const ADDRESS_AFTER_CODE = /[/?=&#_-][\p{L}\p{N}]/uy;

/** Length of the emoji code that starts with the `[` at `index`, or 0. */
function emojiCodeLength(text: string, index: number): number {
  const code = text.slice(index, index + LONGEST_EMOJI_CODE);
  const length = code.indexOf("]") + 1;
  return EMOJI_CODES.has(code.slice(0, length)) ? length : 0;
}

/** Whether an emoji code comes after the address (`/docs[OK]`, `/[微笑]`) and is not a value in it (`?q=[OK]`). */
function codeEndsAddress(text: string, index: number, length: number): boolean {
  const before = text[index - 1];
  if (before !== "/" && ADDRESS_SEPARATORS.includes(before)) return false;
  return !matchLengthAt(ADDRESS_AFTER_CODE, text, index + length);
}

/**
 * Whether the ASCII text before `index` shows that the address goes on into a non-ASCII letter:
 * a separator, a percent escape, or a bracket that belongs to the address. A `(` does only after `_`
 * (`/wiki/WeChat_(应用)`): elsewhere it more often opens a note about the address.
 */
function continuesIntoLetters(text: string, index: number): boolean {
  const before = text[index - 1];
  if (before === "(") return text[index - 2] === "_";
  if (before === "[") return ADDRESS_SEPARATORS.includes(text[index - 2]);
  return ADDRESS_SEPARATORS.includes(before) || /^%[0-9a-f]{2}$/i.test(text.slice(index - 3, index));
}

/**
 * - `embedded`: an address inside other text. Non-ASCII letters belong to it once one directly
 *   follows a character that shows the address goes on; otherwise they are the sentence's, as is
 *   what follows a comma, semicolon, exclamation mark or full stop. Accented Latin letters always
 *   belong to it.
 * - `whole`: the message is only this address, so non-ASCII letters and symbols belong to it.
 */
type ScanMode = "embedded" | "whole";

/**
 * Scans an address's characters from `from` and stops before any unmatched closing `)`, `]` or `}`,
 * before whitespace and sentence punctuation, and before another address glued on after non-ASCII text or
 * after `,`, `;` or `|` (`https://a.com/x,https://b.com/y`), unless a query value starts with an address.
 */
function scanBalancedTail(text: string, from: number, mode: ScanMode): number {
  let parenDepth = 0;
  let bracketDepth = 0;
  let braceDepth = 0;
  let lettersBelong = mode === "whole";
  let afterNonAscii = false;
  let addressInValue = false;
  let i = from;
  while (i < text.length) {
    const ch = text.charCodeAt(i);
    if (ch > 127) {
      if (mode === "embedded" && ",;!.".includes(text[i - 1])) break;
      const letter = matchLengthAt(ADDRESS_LETTER, text, i);
      if (letter && !lettersBelong) lettersBelong = continuesIntoLetters(text, i);
      const length = lettersBelong ? letter || (mode === "whole" ? matchLengthAt(ADDRESS_SYMBOL, text, i) : 0) : matchLengthAt(LATIN_LETTER, text, i);
      if (!length) break;
      afterNonAscii = true;
      i += length;
      continue;
    }
    if (mode === "whole" ? ch <= 32 || ch === 127 : !isUrlBodyChar(ch)) break;
    if (afterNonAscii && matchLengthAt(ADDRESS_START, text, i)) break;
    afterNonAscii = false;
    if (ch === 61 || ch === 63) {
      addressInValue ||= matchLengthAt(EXPLICIT_START, text, i + 1) > 0;
    } else if ((ch === 44 || ch === 59 || ch === 124) && !addressInValue && matchLengthAt(JOINED_START, text, i + 1)) {
      break;
    }
    if (ch === 40) {
      parenDepth++;
    } else if (ch === 41) {
      if (parenDepth === 0) break;
      parenDepth--;
    } else if (ch === 91) {
      const code = emojiCodeLength(text, i);
      if (code && codeEndsAddress(text, i, code)) break;
      if (code) {
        i += code;
        continue;
      }
      bracketDepth++;
    } else if (ch === 93) {
      if (bracketDepth === 0) break;
      bracketDepth--;
    } else if (ch === 123) {
      braceDepth++;
    } else if (ch === 125) {
      if (braceDepth === 0) break;
      braceDepth--;
    }
    i++;
  }
  return i;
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

/** The host's end without trailing punctuation or hyphens, which no host name ends with (`https://example.com- text`). */
function trimHostEnd(text: string, start: number, initialEnd: number): number {
  let end = trimCandidateEnd(text, start, initialEnd);
  while (end > start && text[end - 1] === "-") end = trimCandidateEnd(text, start, end - 1);
  return end;
}

/** The markers that would close the ones before an address or its label: `_**` for `**_https://…`. */
function closingMarkers(text: string, start: number): string {
  const opening = OPENING_MARKERS.exec(text.slice(Math.max(0, start - LOOK_BEHIND), start));
  return (opening?.[1] ?? opening?.[2] ?? "").split("").reverse().join("");
}

/** Whether `markers` at `index` close the ones before the address and are not characters of it. */
function markersCloseAt(text: string, index: number, markers: string): boolean {
  return markers !== "" && text.startsWith(markers, index) && !matchLengthAt(ADDRESS_AFTER_MARKER, text, index + markers.length);
}

/**
 * The end of the address in `text`, or the place before `end` where the markers around the address close.
 * A place where they clearly close comes first. Without one, `*` and `~~` close at the first unclear place,
 * and `_`, which is common inside addresses, gives null: the address's end is unknown.
 */
function endBeforeMarkers(text: string, from: number, end: number, markers: string): number | null {
  if (!markers) return end;
  const tail = text.slice(from, end);
  let unclear = -1;
  for (let at = tail.indexOf(markers); at >= 0; at = tail.indexOf(markers, at + 1)) {
    if (!markersCloseAt(text, from + at, markers)) continue;
    if (!matchLengthAt(UNCLEAR_AFTER_MARKER, text, from + at + markers.length)) return from + at;
    if (unclear < 0) unclear = from + at;
  }
  if (unclear < 0) return end;
  return markers.endsWith("_") ? null : unclear;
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
  if (!/[a-z0-9]/.test(hostname) || hostname.startsWith(".") || hostname.includes("..") || hostname.endsWith("-")) return null;
  if (isWww) {
    const labels = hostname.split(".");
    if (labels[0] !== "www" || labels.length < 3 || !labels.every(Boolean)) return null;
    if (!VALID_WWW_TLD.test(labels[labels.length - 1])) return null;
  }
  return target.href;
}

/**
 * Whether a whole message's authority is more likely a host with text after it than one host: `example.com看看`,
 * `example.com😀`, `a.com和www.b.com`. No top-level domain mixes Latin letters with another script.
 * The message is then read like text around an address, which links `example.com` in the first two.
 * A mixed label under a subdomain (`m.58同城.com`) looks the same but has no complete host to link.
 */
function hasGluedHost(authority: string): boolean {
  if (authority.includes("[")) return false;
  const host = authority
    .replace(/^https?:\/\//i, "")
    .replace(WWW_PREFIX, "")
    .replace(/:\d+$/, "");
  const lastLabelEnd = trimCandidateEnd(host, 0, host.length);
  const lastLabel = host.slice(host.lastIndexOf(".", lastLabelEnd - 1) + 1, lastLabelEnd);
  return GLUED_LATER_LABEL.test(host) || GLUED_LABEL.test(lastLabel);
}

/**
 * The link for a message that is one address and nothing else, up to trailing ASCII punctuation.
 * Returns null when the text could be an address with a sentence around it.
 */
function wholeMessageLink(text: string): Extract<MessageTextPart, { kind: "link" }> | null {
  const trimmed = text.trim();
  const authority = WHOLE_AUTHORITY.exec(trimmed)?.[0];
  if (!authority) return null;
  if (hasGluedHost(authority)) return null;
  if (scanBalancedTail(trimmed, authority.length, "whole") !== trimmed.length) return null;
  const raw = trimmed.slice(0, trimCandidateEnd(trimmed, 0, trimmed.length));
  const href = validatedLinkHref(raw);
  return href ? { kind: "link", start: text.length - text.trimStart().length, text: raw, href } : null;
}

/**
 * Whether the ASCII host `authority`, matched up to `end`, is only the first part of the address's real
 * host. A complete host before Chinese, Japanese or Korean text that leads no further into an address
 * is the whole host, with the sentence after it (`https://example.com这个网站`).
 */
function isShortenedHost(text: string, authority: string, end: number): boolean {
  if (matchLengthAt(HOST_CONTINUES, text, end)) return true;
  if (!matchLengthAt(HOST_LETTER, text, end)) return false;
  if (!matchLengthAt(CJK_LETTER, text, end) || !COMPLETE_HOST.test(authority)) return true;
  let runEnd = end + matchLengthAt(LABEL_RUN, text, end);
  // `https` before `://` starts another address and ends the run.
  if (text.startsWith("://", runEnd)) runEnd -= /https?$/i.exec(text.slice(end, runEnd).slice(-5))?.[0].length ?? 0;
  return matchLengthAt(ADDRESS_GOES_ON, text, runEnd) > 0;
}

/**
 * The end of a refused address whose host ends at `hostEnd`, or 0 when no path or query follows the host.
 * An address in those is not an address of its own.
 */
function refusedAddressEnd(text: string, hostEnd: number): number {
  const from = hostEnd + matchLengthAt(PORT, text, hostEnd);
  return /[/?#]/.test(text[from] ?? "") ? scanBalancedTail(text, from, "embedded") : 0;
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
  // First `USERINFO_STOP` at or after the last matched authority. It only moves forward.
  let userinfoStop = -1;
  // End of a refused host, inside which a `www.` is not an address of its own.
  let refusedHostEnd = 0;
  // Where the last address ended and the markers around it, which an address joined to it shares.
  let lastEnd = -1;
  let markers = "";

  for (;;) {
    const match = matcher.exec(text);
    if (!match) break;
    const start = match.index;
    const authEnd = start + match[0].length;
    const isWww = WWW_PREFIX.test(match[0]);
    if (!hasValidPrefixBoundary(text, start, isWww)) {
      matcher.lastIndex = Math.max(authEnd, refusedAddressEnd(text, authEnd));
      continue;
    }
    if (start < refusedHostEnd && isWww) continue;
    // `https://user!密码@example.com`: the text up to an `@` is credentials, and the host comes after it.
    if (userinfoStop < authEnd) {
      USERINFO_STOP.lastIndex = authEnd;
      userinfoStop = USERINFO_STOP.exec(text)?.index ?? text.length;
    }
    if (text[userinfoStop] === "@") {
      matcher.lastIndex = scanBalancedTail(text, userinfoStop, "embedded");
      continue;
    }
    if (!/:\d+$/.test(match[0]) && isShortenedHost(text, match[0], authEnd)) {
      refusedHostEnd = authEnd + matchLengthAt(HOST_RUN, text, authEnd);
      matcher.lastIndex = Math.max(authEnd, refusedAddressEnd(text, refusedHostEnd));
      continue;
    }
    // Only a scheme, with no host this matcher knows.
    if (match[0].endsWith("/")) continue;

    markers = closingMarkers(text, start) || (start === lastEnd + 1 ? markers : "");
    let scannedEnd = authEnd;
    if (authEnd < text.length) {
      const next = text.charCodeAt(authEnd);
      if (next === 47 || next === 63 || next === 35) {
        // Path, query, or fragment starts directly after the matched authority.
        scannedEnd = scanBalancedTail(text, authEnd, "embedded");
      } else if (isUrlBodyChar(next) && !markersCloseAt(text, authEnd, markers)) {
        const badColon = next === 58 && authEnd + 1 < text.length && !isColonTrailingBoundary(text.charCodeAt(authEnd + 1));
        const badHostFollow = next !== 58 && !isAllowedHostBoundaryChar(next);
        if (badColon || badHostFollow) {
          matcher.lastIndex = scanBalancedTail(text, authEnd, "embedded");
          continue;
        }
      }
    }

    matcher.lastIndex = scannedEnd;
    lastEnd = scannedEnd;
    const addressEnd = endBeforeMarkers(text, authEnd, scannedEnd, markers);
    if (addressEnd === null) continue;
    const end = scannedEnd === authEnd ? trimHostEnd(text, start, authEnd) : trimCandidateEnd(text, start, addressEnd);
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
