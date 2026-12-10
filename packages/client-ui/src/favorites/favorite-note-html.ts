import type { FavoriteDataItem } from "@agent-wechat/shared";
import { noteVisibleAttachments } from "./favorites-helpers.ts";

export type SafeNoteTag =
  | "p"
  | "div"
  | "span"
  | "strong"
  | "b"
  | "em"
  | "i"
  | "u"
  | "s"
  | "del"
  | "h1"
  | "h2"
  | "h3"
  | "h4"
  | "h5"
  | "h6"
  | "ul"
  | "ol"
  | "li"
  | "blockquote"
  | "pre"
  | "code"
  | "a";

export type SafeNoteNode =
  | { kind: "text"; text: string }
  | { kind: "break" }
  | { kind: "hr" }
  | { kind: "element"; tag: SafeNoteTag; href?: string; children: SafeNoteNode[] }
  | { kind: "attachment"; htmlId: string; dataId: string | null };

export type ParsedFavoriteNoteHtml = {
  nodes: SafeNoteNode[];
  referencedHtmlIds: Set<string>;
  referencedDataIds: Set<string>;
  trailingAttachments: FavoriteDataItem[];
  hasVisibleContent: boolean;
};

const MAX_HTML_CHARS = 2 * 1024 * 1024;
const MAX_NODES = 5_000;
const MAX_DEPTH = 32;

const ALLOWED_TAGS = new Set<SafeNoteTag>([
  "p",
  "div",
  "span",
  "strong",
  "b",
  "em",
  "i",
  "u",
  "s",
  "del",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "ul",
  "ol",
  "li",
  "blockquote",
  "pre",
  "code",
  "a",
]);

/** Elements whose entire subtree is stripped unconditionally (never rendered or executed). */
const STRIPPED_SUBTREE_TAGS = new Set([
  "script",
  "style",
  "iframe",
  "svg",
  "math",
  "noscript",
  "template",
  "head",
  "title",
  "meta",
  "link",
  "form",
  "input",
  "button",
  "textarea",
  "select",
  "option",
  "embed",
  "applet",
  "audio",
  "video",
  "source",
  "canvas",
  "img",
  "object",
  "wx-object",
]);

const RAW_TEXT_TAGS = new Set(["script", "style", "textarea", "title", "xmp"]);

const VOID_TAGS = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);

const NAMED_ENTITIES: Record<string, string> = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
  nbsp: "\u00a0",
  ndash: "\u2013",
  mdash: "\u2014",
  hellip: "\u2026",
  lsquo: "\u2018",
  rsquo: "\u2019",
  ldquo: "\u201c",
  rdquo: "\u201d",
  bull: "\u2022",
  middot: "\u00b7",
  copy: "\u00a9",
};

/** Decode standard named and numeric HTML character references safely. */
export function decodeHtmlEntities(input: string): string {
  if (!input.includes("&")) return input;
  return input.replace(/&(?:#x([0-9a-fA-F]{1,6})|#(\d{1,7})|([a-zA-Z]{2,10}));/g, (match, hex?: string, dec?: string, named?: string) => {
    if (hex) {
      const code = Number.parseInt(hex, 16);
      return isSafeCodePoint(code) ? String.fromCodePoint(code) : "";
    }
    if (dec) {
      const code = Number.parseInt(dec, 10);
      return isSafeCodePoint(code) ? String.fromCodePoint(code) : "";
    }
    if (named) {
      const mapped = NAMED_ENTITIES[named.toLowerCase()];
      if (mapped !== undefined) return mapped;
    }
    return match;
  });
}

function isSafeCodePoint(code: number): boolean {
  if (!Number.isInteger(code) || code <= 0 || code > 0x10ffff) return false;
  // Reject UTF-16 surrogates.
  if (code >= 0xd800 && code <= 0xdfff) return false;
  return true;
}

/** Validate an `<a href>` value, admitting only `http:` and `https:` URLs after entity decoding. */
export function safeNoteHref(raw: string | undefined): string | null {
  if (!raw) return null;
  const decoded = decodeHtmlEntities(raw)
    .replace(/[\u0000-\u001f\u007f]+/g, "")
    .trim();
  if (!decoded) return null;
  try {
    const parsed = new URL(decoded);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    return parsed.href;
  } catch {
    return null;
  }
}

type ParsedTag = {
  kind: "open" | "close";
  name: string;
  attrs: Record<string, string>;
  selfClosing: boolean;
  nextIndex: number;
};

function parseTagAt(html: string, start: number): ParsedTag | null {
  const len = html.length;
  let pos = start + 1;
  if (pos >= len) return null;

  const isClose = html[pos] === "/";
  if (isClose) pos += 1;

  const nameStart = pos;
  while (pos < len && /[A-Za-z0-9:-]/.test(html[pos])) pos += 1;
  const name = html.slice(nameStart, pos).toLowerCase();
  if (!name) return null;

  const attrs: Record<string, string> = {};
  let selfClosing = false;

  while (pos < len) {
    while (pos < len && /\s/.test(html[pos])) pos += 1;
    if (pos >= len) return null;
    if (html[pos] === ">") {
      return { kind: isClose ? "close" : "open", name, attrs, selfClosing, nextIndex: pos + 1 };
    }
    if (html[pos] === "/" && html[pos + 1] === ">") {
      selfClosing = true;
      return { kind: isClose ? "close" : "open", name, attrs, selfClosing, nextIndex: pos + 2 };
    }

    const attrStart = pos;
    while (pos < len && !/[\s=/>]/.test(html[pos])) pos += 1;
    const attrName = html.slice(attrStart, pos).toLowerCase();
    if (!attrName) {
      pos += 1;
      continue;
    }

    while (pos < len && /\s/.test(html[pos])) pos += 1;
    let attrValue = "";
    if (pos < len && html[pos] === "=") {
      pos += 1;
      while (pos < len && /\s/.test(html[pos])) pos += 1;
      if (pos < len && (html[pos] === '"' || html[pos] === "'")) {
        const quote = html[pos];
        pos += 1;
        const valueStart = pos;
        while (pos < len && html[pos] !== quote) pos += 1;
        attrValue = html.slice(valueStart, pos);
        if (pos < len && html[pos] === quote) pos += 1;
      } else {
        const valueStart = pos;
        while (pos < len && !/[\s>]/.test(html[pos]) && !(html[pos] === "/" && html[pos + 1] === ">")) pos += 1;
        attrValue = html.slice(valueStart, pos);
      }
    }
    if (!isClose && !(attrName in attrs)) {
      attrs[attrName] = attrValue;
    }
  }
  return null;
}

function findRawCloseTag(html: string, htmlLower: string, tagName: string, fromIndex: number): number {
  const needle = `</${tagName}`;
  let searchFrom = fromIndex;
  while (searchFrom < htmlLower.length) {
    const idx = htmlLower.indexOf(needle, searchFrom);
    if (idx < 0) return html.length;
    const after = idx + needle.length;
    const nextChar = htmlLower[after];
    if (nextChar === ">" || (nextChar !== undefined && /\s/.test(nextChar))) {
      const end = html.indexOf(">", after);
      return end >= 0 ? end + 1 : html.length;
    }
    searchFrom = after;
  }
  return html.length;
}

type StackFrame =
  | { kind: "root"; children: SafeNoteNode[] }
  | { kind: "element"; tag: SafeNoteTag; node: Extract<SafeNoteNode, { kind: "element" }> }
  | { kind: "transparent"; tag: string };

function pushChild(stack: StackFrame[], node: SafeNoteNode): void {
  for (let i = stack.length - 1; i >= 0; i -= 1) {
    const frame = stack[i];
    if (frame.kind === "element") {
      frame.node.children.push(node);
      return;
    }
    if (frame.kind === "root") {
      frame.children.push(node);
      return;
    }
  }
}

function isInAnchor(stack: readonly StackFrame[]): boolean {
  for (let i = stack.length - 1; i >= 1; i -= 1) {
    const frame = stack[i];
    if (frame.kind === "element" && frame.tag === "a") return true;
  }
  return false;
}

function resolveAttachmentPlaceholder(tag: ParsedTag, byHtmlId: ReadonlyMap<string, FavoriteDataItem>): { htmlId: string; item: FavoriteDataItem } | null {
  const rawId = decodeHtmlEntities(tag.attrs.id ?? "").trim();
  if (rawId) {
    const found = byHtmlId.get(rawId);
    if (found) return { htmlId: rawId, item: found };
  }
  if (tag.name === "object" || tag.name === "wx-object") {
    const rawName = decodeHtmlEntities(tag.attrs.name ?? "").trim();
    if (rawName) {
      const found = byHtmlId.get(rawName);
      if (found) return { htmlId: rawName, item: found };
    }
  }
  return null;
}

function containsVisibleContent(nodes: readonly SafeNoteNode[]): boolean {
  for (const node of nodes) {
    if (node.kind === "attachment" || node.kind === "hr") return true;
    if (node.kind === "text" && node.text.trim().length > 0) return true;
    if (node.kind === "element" && containsVisibleContent(node.children)) return true;
  }
  return false;
}

/** True when a sanitized node list contains an inline attachment placeholder at any depth. */
export function containsSafeNoteAttachment(nodes: readonly SafeNoteNode[]): boolean {
  for (const node of nodes) {
    if (node.kind === "attachment") return true;
    if (node.kind === "element" && containsSafeNoteAttachment(node.children)) return true;
  }
  return false;
}

/** Resolve the rendered HTML tag for a sanitized element, avoiding interactive/block nesting inside `<a>`/`<p>`. */
export function resolvedSafeNoteTag(node: Extract<SafeNoteNode, { kind: "element" }>): SafeNoteTag {
  const hasAttachment = containsSafeNoteAttachment(node.children);
  if (node.tag === "p" && hasAttachment) return "div";
  if (node.tag === "a" && (!node.href || hasAttachment)) return "span";
  return node.tag;
}

type HtmlParseContext = {
  html: string;
  htmlLower: string;
  stack: StackFrame[];
  skipStack: string[];
  skipTagCounts: Map<string, number>;
  byHtmlId: ReadonlyMap<string, FavoriteDataItem>;
  referencedHtmlIds: Set<string>;
  referencedDataIds: Set<string>;
  nodeCount: number;
};

function pushSkip(ctx: HtmlParseContext, tagName: string): void {
  ctx.skipStack.push(tagName);
  ctx.skipTagCounts.set(tagName, (ctx.skipTagCounts.get(tagName) ?? 0) + 1);
}

function closeSkip(ctx: HtmlParseContext, tagName: string): void {
  if (!ctx.skipTagCounts.get(tagName)) return;
  while (ctx.skipStack.length > 0) {
    const popped = ctx.skipStack.pop();
    if (popped === undefined) break;
    const remaining = (ctx.skipTagCounts.get(popped) ?? 1) - 1;
    if (remaining > 0) ctx.skipTagCounts.set(popped, remaining);
    else ctx.skipTagCounts.delete(popped);
    if (popped === tagName) break;
  }
}

function applyOpenTag(ctx: HtmlParseContext, tag: ParsedTag, pos: number): number {
  const { html, htmlLower, stack, byHtmlId, referencedHtmlIds, referencedDataIds } = ctx;
  if (ctx.skipStack.length > 0) {
    if (RAW_TEXT_TAGS.has(tag.name) && !tag.selfClosing) return findRawCloseTag(html, htmlLower, tag.name, pos);
    if (!tag.selfClosing && !VOID_TAGS.has(tag.name)) pushSkip(ctx, tag.name);
    return pos;
  }

  const attachment = resolveAttachmentPlaceholder(tag, byHtmlId);
  if (attachment) {
    if (!referencedHtmlIds.has(attachment.htmlId)) {
      referencedHtmlIds.add(attachment.htmlId);
      if (attachment.item.dataId) referencedDataIds.add(attachment.item.dataId);
      ctx.nodeCount += 1;
      pushChild(stack, { kind: "attachment", htmlId: attachment.htmlId, dataId: attachment.item.dataId });
    }
    if (!tag.selfClosing && !VOID_TAGS.has(tag.name)) pushSkip(ctx, tag.name);
    return pos;
  }

  if (STRIPPED_SUBTREE_TAGS.has(tag.name)) {
    if (RAW_TEXT_TAGS.has(tag.name) && !tag.selfClosing) return findRawCloseTag(html, htmlLower, tag.name, pos);
    if (!tag.selfClosing && !VOID_TAGS.has(tag.name)) pushSkip(ctx, tag.name);
    return pos;
  }

  if (tag.name === "br") {
    ctx.nodeCount += 1;
    pushChild(stack, { kind: "break" });
    return pos;
  }
  if (tag.name === "hr") {
    ctx.nodeCount += 1;
    pushChild(stack, { kind: "hr" });
    return pos;
  }
  if (VOID_TAGS.has(tag.name)) return pos;

  if (ALLOWED_TAGS.has(tag.name as SafeNoteTag)) {
    const safeTag = tag.name as SafeNoteTag;
    if (safeTag === "a") {
      const href = safeNoteHref(tag.attrs.href);
      if (!href || isInAnchor(stack)) {
        if (!tag.selfClosing && stack.length < MAX_DEPTH) stack.push({ kind: "transparent", tag: tag.name });
        return pos;
      }
      const node: Extract<SafeNoteNode, { kind: "element" }> = { kind: "element", tag: "a", href, children: [] };
      ctx.nodeCount += 1;
      pushChild(stack, node);
      if (!tag.selfClosing && stack.length < MAX_DEPTH) stack.push({ kind: "element", tag: "a", node });
      return pos;
    }
    const node: Extract<SafeNoteNode, { kind: "element" }> = { kind: "element", tag: safeTag, children: [] };
    ctx.nodeCount += 1;
    pushChild(stack, node);
    if (!tag.selfClosing && stack.length < MAX_DEPTH) stack.push({ kind: "element", tag: safeTag, node });
    return pos;
  }

  if (!tag.selfClosing && stack.length < MAX_DEPTH) stack.push({ kind: "transparent", tag: tag.name });
  return pos;
}

/**
 * Parse and sanitize a WeChat `WeNoteHtmlFile` HTML document into a safe structured
 * tree with inline attachment placeholders mapped to `dataItems[].htmlId`.
 * Never uses `DOMParser` or `dangerouslySetInnerHTML`.
 */
export function parseFavoriteNoteHtml(rawHtml: string, dataItems: readonly FavoriteDataItem[]): ParsedFavoriteNoteHtml {
  const html = rawHtml.length > MAX_HTML_CHARS ? rawHtml.slice(0, MAX_HTML_CHARS) : rawHtml;
  const lowered = html.toLowerCase();
  const htmlLower = lowered.length === html.length ? lowered : html.replace(/[A-Z]/g, (ch) => ch.toLowerCase());
  const visibleAttachments = noteVisibleAttachments({ dataItems: [...dataItems] });
  const byHtmlId = new Map<string, FavoriteDataItem>();
  for (const item of visibleAttachments) {
    if (item.htmlId && !byHtmlId.has(item.htmlId)) byHtmlId.set(item.htmlId, item);
  }

  const root: StackFrame = { kind: "root", children: [] };
  const ctx: HtmlParseContext = {
    html,
    htmlLower,
    stack: [root],
    skipStack: [],
    skipTagCounts: new Map<string, number>(),
    byHtmlId,
    referencedHtmlIds: new Set<string>(),
    referencedDataIds: new Set<string>(),
    nodeCount: 0,
  };
  let pos = 0;

  const appendText = (chunk: string) => {
    if (!chunk || ctx.skipStack.length > 0 || ctx.nodeCount >= MAX_NODES) return;
    const decoded = decodeHtmlEntities(chunk);
    if (!decoded) return;
    ctx.nodeCount += 1;
    pushChild(ctx.stack, { kind: "text", text: decoded });
  };

  while (pos < html.length && ctx.nodeCount < MAX_NODES) {
    const lt = html.indexOf("<", pos);
    if (lt < 0) {
      appendText(html.slice(pos));
      break;
    }
    if (lt > pos) appendText(html.slice(pos, lt));

    if (html.startsWith("<!--", lt)) {
      const end = html.indexOf("-->", lt + 4);
      pos = end >= 0 ? end + 3 : html.length;
      continue;
    }
    if (html.startsWith("<!", lt) || html.startsWith("<?", lt)) {
      const end = html.indexOf(">", lt + 2);
      pos = end >= 0 ? end + 1 : html.length;
      continue;
    }

    const tag = parseTagAt(html, lt);
    if (!tag) {
      appendText("<");
      pos = lt + 1;
      continue;
    }
    pos = tag.nextIndex;

    if (tag.kind === "close") {
      if (ctx.skipStack.length > 0) {
        closeSkip(ctx, tag.name);
        continue;
      }
      for (let i = ctx.stack.length - 1; i >= 1; i -= 1) {
        const frame = ctx.stack[i];
        if (frame.kind !== "root" && frame.tag === tag.name) {
          ctx.stack.length = i;
          break;
        }
      }
      continue;
    }
    pos = applyOpenTag(ctx, tag, pos);
  }

  const trailingAttachments = visibleAttachments.filter((item) => {
    if (item.htmlId && ctx.referencedHtmlIds.has(item.htmlId)) return false;
    if (item.dataId && ctx.referencedDataIds.has(item.dataId)) return false;
    return true;
  });

  return {
    nodes: root.children,
    referencedHtmlIds: ctx.referencedHtmlIds,
    referencedDataIds: ctx.referencedDataIds,
    trailingAttachments,
    hasVisibleContent: containsVisibleContent(root.children),
  };
}
