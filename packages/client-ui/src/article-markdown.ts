// Reads the Markdown the daemon's article reader returns into a tree the reader view draws.
//
// It covers what that converter writes and nothing more: headings, paragraphs with line
// breaks, emphasis, inline code, links, images, lists, quotes, fenced code, simple tables
// and rules. There is no HTML in the result: a `<` is text like any other character, and an
// address that is not plain http or https is dropped, leaving its text.
import { sharedLinkTarget } from "./shared-link-target.ts";

export type Inline =
  | { kind: "text"; text: string }
  | { kind: "break" }
  | { kind: "code"; text: string }
  | { kind: "strong" | "emphasis"; children: Inline[] }
  | { kind: "link"; href: string; children: Inline[] }
  | { kind: "image"; src: string; alt: string };

export type Block =
  | { kind: "heading"; level: number; children: Inline[] }
  | { kind: "paragraph"; children: Inline[] }
  | { kind: "rule" }
  | { kind: "code"; language: string; text: string }
  | { kind: "quote"; children: Block[] }
  | { kind: "list"; ordered: boolean; items: Block[][] }
  | { kind: "table"; head: Inline[][]; rows: Inline[][][] };

/** Lists and quotes nested deeper than this are shown as plain paragraphs. */
export const MAX_BLOCK_DEPTH = 12;
/** Links nested deeper than this keep their text and lose the link. */
export const MAX_INLINE_DEPTH = 6;

const WECHAT_ARTICLE_IMAGE_HOSTS = new Set(["mmbiz.qpic.cn", "mmbiz.qlogo.cn"]);

/** A web address a link or image may use, or null. */
export function webAddress(raw: string): string | null {
  return sharedLinkTarget(raw)?.href ?? null;
}

/**
 * Normalizes an article image address: upgrades older http:// WeChat article image
 * hosts to https:// so they load under the desktop app's HTTPS-only img-src CSP.
 */
export function articleImageAddress(raw: string): string | null {
  const href = webAddress(raw);
  if (!href) return null;
  try {
    const url = new URL(href);
    if (url.protocol === "http:" && !url.port && WECHAT_ARTICLE_IMAGE_HOSTS.has(url.hostname.toLowerCase())) {
      url.protocol = "https:";
      return url.toString();
    }
  } catch {
    return href;
  }
  return href;
}

type Token =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "break" }
  | { kind: "stars"; count: number; opens: boolean; closes: boolean }
  /** `[` or `![`; `end` is its closing token when that one carries an address. */
  | { kind: "open"; image: boolean; end: number }
  /** `]`, with the address in the parentheses after it, when there is one. */
  | { kind: "close"; address: string | null; raw: string };

const PUNCTUATION = /[!-/:-@[-`{-~]/;
const SPECIAL = /[\\\n`*![\]]/g;
const ADDRESS = /\(([^\s()]*)\)/y;

function tokens(source: string): Token[] {
  const out: Token[] = [];
  let text = "";
  const flush = () => {
    if (text) out.push({ kind: "text", text });
    text = "";
  };
  // A run of backticks with no later run of the same length never closes.
  const unclosed = new Set<number>();
  let at = 0;
  while (at < source.length) {
    SPECIAL.lastIndex = at;
    const next = SPECIAL.exec(source)?.index ?? source.length;
    text += source.slice(at, next);
    at = next;
    if (at >= source.length) break;
    const char = source[at];
    if (char === "\\") {
      const escaped = source[at + 1];
      if (escaped !== undefined && PUNCTUATION.test(escaped)) {
        text += escaped;
        at += 2;
      } else {
        text += char;
        at += 1;
      }
    } else if (char === "\n") {
      flush();
      out.push({ kind: "break" });
      at += 1;
    } else if (char === "`") {
      const length = run(source, at, "`");
      const end = unclosed.has(length) ? -1 : closingRun(source, at + length, length);
      if (end < 0) {
        unclosed.add(length);
        text += source.slice(at, at + length);
        at += length;
      } else {
        flush();
        out.push({ kind: "code", text: codeText(source.slice(at + length, end)) });
        at = end + length;
      }
    } else if (char === "*") {
      const count = run(source, at, "*");
      const before = source[at - 1];
      const after = source[at + count];
      flush();
      out.push({ kind: "stars", count, opens: after !== undefined && !/\s/.test(after), closes: before !== undefined && !/\s/.test(before) });
      at += count;
    } else if (char === "!" && source[at + 1] !== "[") {
      text += char;
      at += 1;
    } else if (char === "]") {
      ADDRESS.lastIndex = at + 1;
      const match = ADDRESS.exec(source);
      flush();
      out.push({ kind: "close", address: match ? match[1] : null, raw: match ? `]${match[0]}` : "]" });
      at += 1 + (match ? match[0].length : 0);
    } else {
      const image = char === "!";
      flush();
      out.push({ kind: "open", image, end: -1 });
      at += image ? 2 : 1;
    }
  }
  flush();
  pair(out);
  return out;
}

function run(source: string, at: number, char: string): number {
  let end = at;
  while (source[end] === char) end += 1;
  return end - at;
}

/** Where the next run of exactly `length` backticks starts, or -1. */
function closingRun(source: string, from: number, length: number): number {
  let at = source.indexOf("`", from);
  while (at >= 0) {
    const found = run(source, at, "`");
    if (found === length) return at;
    at = source.indexOf("`", at + found);
  }
  return -1;
}

/** Code between longer fences is padded with one space on each side. */
function codeText(text: string): string {
  const flat = text.replace(/\n/g, " ");
  return flat.length > 2 && flat.startsWith(" ") && flat.endsWith(" ") ? flat.slice(1, -1) : flat;
}

/** Match each opening bracket with its closing one. Only a pair with an address is a link. */
function pair(list: Token[]) {
  const open: number[] = [];
  list.forEach((token, index) => {
    if (token.kind === "open") open.push(index);
    else if (token.kind === "close") {
      const start = open.pop();
      if (start === undefined || token.address === null) return;
      const opening = list[start];
      if (opening.kind === "open") opening.end = index;
    }
  });
}

/** The text of tokens as written, for an image's description or a link nested too deep. */
function plain(list: Token[], from: number, to: number): string {
  let text = "";
  for (let index = from; index < to; index += 1) {
    const token = list[index];
    if (token.kind === "text" || token.kind === "code") text += token.text;
    else if (token.kind === "break") text += " ";
    else if (token.kind === "stars") text += "*".repeat(token.count);
    else if (token.kind === "open") text += token.image ? "![" : "[";
    else text += token.raw;
  }
  return text;
}

type Frame = { size: number; nodes: Inline[] };

function add(nodes: Inline[], text: string) {
  if (!text) return;
  const last = nodes[nodes.length - 1];
  if (last?.kind === "text") last.text += text;
  else nodes.push({ kind: "text", text });
}

function append(nodes: Inline[], more: Inline[]) {
  for (const node of more) {
    if (node.kind === "text") add(nodes, node.text);
    else nodes.push(node);
  }
}

function build(list: Token[], from: number, to: number, depth: number): Inline[] {
  // The first frame is the result; each later one is an emphasis still open.
  const result: Inline[] = [];
  const frames: Frame[] = [{ size: 0, nodes: result }];
  const top = () => frames[frames.length - 1];
  for (let index = from; index < to; index += 1) {
    const token = list[index];
    if (token.kind === "text") add(top().nodes, token.text);
    else if (token.kind === "code") top().nodes.push({ kind: "code", text: token.text });
    else if (token.kind === "break") top().nodes.push({ kind: "break" });
    else if (token.kind === "close") add(top().nodes, token.raw);
    else if (token.kind === "stars") {
      let left = token.count;
      while (token.closes && left > 0 && frames.length > 1 && top().size <= left) {
        const done = frames.pop();
        if (!done) break;
        left -= done.size;
        top().nodes.push({ kind: done.size === 2 ? "strong" : "emphasis", children: done.nodes });
      }
      while (token.opens && left > 0) {
        const size = left >= 2 ? 2 : 1;
        frames.push({ size, nodes: [] });
        left -= size;
      }
      // The converter escapes every star that is text, so a run beside text that pairs with
      // nothing is what an empty bold element left behind. Stars standing alone stay.
      if (!token.opens && !token.closes) add(top().nodes, "*".repeat(left));
    } else if (token.end < 0) add(top().nodes, token.image ? "![" : "[");
    else {
      const close = list[token.end];
      const address = close.kind === "close" && close.address !== null ? (token.image ? articleImageAddress(close.address) : webAddress(close.address)) : null;
      if (token.image) {
        const alt = plain(list, index + 1, token.end).trim();
        if (address) top().nodes.push({ kind: "image", src: address, alt });
        else add(top().nodes, alt);
      } else {
        const children: Inline[] =
          depth < MAX_INLINE_DEPTH ? build(list, index + 1, token.end, depth + 1) : [{ kind: "text", text: plain(list, index + 1, token.end) }];
        if (address && children.length) top().nodes.push({ kind: "link", href: address, children });
        else append(top().nodes, children);
      }
      index = token.end;
    }
  }
  // An emphasis that never closed is its marker and its content as written.
  for (let open = frames.pop(); open && frames.length > 0; open = frames.pop()) {
    add(top().nodes, "*".repeat(open.size));
    append(top().nodes, open.nodes);
  }
  return result;
}

/** Inline Markdown: text, line breaks, emphasis, code, links and images. */
export function parseInline(source: string): Inline[] {
  const list = tokens(source);
  return build(list, 0, list.length, 0);
}

const FENCE = /^(`{3,})([A-Za-z0-9+#-]*)$/;
const HEADING = /^(#{1,6}) +(.*)$/;
const ITEM = /^(- |\d{1,9}\. )/;
const DIVIDER = /^\|(?: *:?-+:? *\|)+$/;

function cells(line: string): string[] {
  const found: string[] = [];
  let cell = "";
  for (let at = 0; at < line.length; at += 1) {
    if (line[at] === "\\" && line[at + 1] === "\\") {
      cell += "\\\\";
      at += 1;
    } else if (line[at] === "\\" && line[at + 1] === "|") {
      cell += "|";
      at += 1;
    } else if (line[at] === "|") {
      found.push(cell.trim());
      cell = "";
    } else cell += line[at];
  }
  // The text before the first bar is empty; the text after the last is dropped.
  return found.slice(1);
}

function startsBlock(lines: string[], at: number): boolean {
  const line = lines[at];
  return (
    FENCE.test(line) ||
    HEADING.test(line) ||
    line === "---" ||
    line.startsWith(">") ||
    ITEM.test(line) ||
    (line.startsWith("|") && DIVIDER.test(lines[at + 1] ?? ""))
  );
}

function blocks(lines: string[], depth: number): Block[] {
  const out: Block[] = [];
  if (depth > MAX_BLOCK_DEPTH) {
    const text = lines.filter((line) => line.trim()).join("\n");
    return text ? [{ kind: "paragraph", children: parseInline(text) }] : [];
  }
  let at = 0;
  while (at < lines.length) {
    const line = lines[at];
    if (!line.trim()) {
      at += 1;
      continue;
    }
    const fence = FENCE.exec(line);
    const heading = HEADING.exec(line);
    const item = ITEM.exec(line);
    if (fence) {
      let end = at + 1;
      while (end < lines.length && lines[end] !== fence[1]) end += 1;
      out.push({ kind: "code", language: fence[2], text: lines.slice(at + 1, end).join("\n") });
      at = end + 1;
    } else if (heading) {
      out.push({ kind: "heading", level: heading[1].length, children: parseInline(heading[2].trim()) });
      at += 1;
    } else if (line === "---") {
      out.push({ kind: "rule" });
      at += 1;
    } else if (line.startsWith(">")) {
      const quoted: string[] = [];
      while (at < lines.length && lines[at].startsWith(">")) {
        quoted.push(lines[at].replace(/^> ?/, ""));
        at += 1;
      }
      out.push({ kind: "quote", children: blocks(quoted, depth + 1) });
    } else if (item) {
      const ordered = item[1] !== "- ";
      const items: Block[][] = [];
      for (let marker: RegExpExecArray | null = item; marker && (marker[1] !== "- ") === ordered; marker = ITEM.exec(lines[at] ?? "")) {
        const indent = " ".repeat(marker[1].length);
        const body = [lines[at].slice(indent.length)];
        at += 1;
        for (;;) {
          // Blank lines belong to the item only when its indented text continues after them.
          let next = at;
          while (next < lines.length && !lines[next].trim()) next += 1;
          if (next >= lines.length || !lines[next].startsWith(indent)) break;
          for (; at < next; at += 1) body.push("");
          body.push(lines[at].slice(indent.length));
          at += 1;
        }
        items.push(blocks(body, depth + 1));
      }
      out.push({ kind: "list", ordered, items });
    } else if (line.startsWith("|") && DIVIDER.test(lines[at + 1] ?? "")) {
      const head = cells(line);
      const rows: Inline[][][] = [];
      at += 2;
      while (at < lines.length && lines[at].startsWith("|")) {
        const row = cells(lines[at]);
        rows.push(head.map((_, column) => parseInline(row[column] ?? "")));
        at += 1;
      }
      out.push({ kind: "table", head: head.map(parseInline), rows });
    } else {
      const start = at;
      at += 1;
      while (at < lines.length && lines[at].trim() && !startsBlock(lines, at)) at += 1;
      out.push({ kind: "paragraph", children: parseInline(lines.slice(start, at).join("\n")) });
    }
  }
  return out;
}

/** The article body as blocks, in order. */
export function parseArticleMarkdown(markdown: string): Block[] {
  return blocks(markdown.replace(/\r\n?/g, "\n").split("\n"), 0);
}
