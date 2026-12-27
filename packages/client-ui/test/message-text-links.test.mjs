import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { emojiText, mapRenderedSelectionToSource } from "../src/emoji-text.ts";
import { splitMessageText } from "../src/message-text-links.ts";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";

registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith(".css")) {
      return { format: "module", shortCircuit: true, source: "export {};" };
    }
    if (url.endsWith(".tsx")) {
      const sourceText = readFileSync(fileURLToPath(url), "utf8");
      const transpiled = ts.transpileModule(sourceText, {
        fileName: fileURLToPath(url),
        compilerOptions: {
          jsx: ts.JsxEmit.ReactJSX,
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
        },
      });
      return { format: "module", shortCircuit: true, source: transpiled.outputText };
    }
    return nextLoad(url, context);
  },
});

const { MessageText } = await import("../src/message-text.tsx");
const { Message, Pending } = await import("../src/chat-message.tsx");
const { ChatHistoryCard, ChatHistoryViewer } = await import("../src/chat-history-viewer.tsx");
const { MessageTranslationPanel } = await import("../src/message-translation.tsx");
const { VoiceTranscriptPanel } = await import("../src/voice-transcript.tsx");

function walk(root, predicate, out = []) {
  if (!root) return out;
  if (predicate(root)) out.push(root);
  for (const child of root.childNodes ?? []) walk(child, predicate, out);
  return out;
}

function findByTag(root, tagName) {
  const upper = tagName.toUpperCase();
  return walk(root, (node) => node.tagName === upper);
}

function textOf(node) {
  if (!node) return "";
  if (node.nodeType === 3) return String(node.nodeValue ?? node._text ?? "");
  if (node.childNodes?.length) return node.childNodes.map((child) => textOf(child)).join("");
  return typeof node._text === "string" ? node._text : "";
}

function reactPropsOf(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  return key ? node[key] : undefined;
}

async function render(element) {
  const doc = ensureFakeDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    },
  };
}

function linkParts(text) {
  const parts = splitMessageText(text);
  assert.equal(parts.map((part) => part.text).join(""), text, `visible text must stay exact for ${JSON.stringify(text)}`);
  let expectedStart = 0;
  for (const part of parts) {
    assert.equal(part.start, expectedStart, `part.start mismatch for ${JSON.stringify(text)}`);
    expectedStart += part.text.length;
  }
  return parts.filter((part) => part.kind === "link").map(({ text: label, href }) => ({ text: label, href }));
}

test("splitMessageText matches http, https, and www addresses while keeping visible text exact", () => {
  assert.deepEqual(splitMessageText(""), []);
  assert.deepEqual(splitMessageText("Plain text only"), [{ kind: "text", start: 0, text: "Plain text only" }]);

  assert.deepEqual(linkParts("Visit https://example.com/docs today"), [{ text: "https://example.com/docs", href: "https://example.com/docs" }]);
  assert.deepEqual(linkParts("HTTP://example.com/path?a=1&b=2#top"), [
    { text: "HTTP://example.com/path?a=1&b=2#top", href: "http://example.com/path?a=1&b=2#top" },
  ]);
  assert.deepEqual(linkParts("Open www.example.com/guide now"), [{ text: "www.example.com/guide", href: "https://www.example.com/guide" }]);
  assert.deepEqual(linkParts("WWW.EXAMPLE.ORG"), [{ text: "WWW.EXAMPLE.ORG", href: "https://www.example.org/" }]);
  assert.deepEqual(linkParts("Local http://localhost:3000/api and http://127.0.0.1:6174/v1/health and http://[::1]:8080/"), [
    { text: "http://localhost:3000/api", href: "http://localhost:3000/api" },
    { text: "http://127.0.0.1:6174/v1/health", href: "http://127.0.0.1:6174/v1/health" },
    { text: "http://[::1]:8080/", href: "http://[::1]:8080/" },
  ]);
  assert.deepEqual(linkParts("WeChat article https://mp.weixin.qq.com/s/abc123"), [
    { text: "https://mp.weixin.qq.com/s/abc123", href: "https://mp.weixin.qq.com/s/abc123" },
  ]);
});

test("splitMessageText never links bare domains, filenames, disallowed schemes, or credentialed URLs", () => {
  const nonLinks = [
    "example.com",
    "Check example.com/docs and sub.example.org",
    "report.pdf notes.txt index.html main.ts archive.tar.gz",
    "www.",
    "www...",
    "笑死www.",
    "www.foo",
    "www.txt",
    "www.1.2",
    "www..com",
    "www.a.b..com",
    "javascript:alert(1)",
    "javascript://www.example.com",
    "javascript:https://example.com",
    "data:text/html,<script>alert(1)</script>",
    "file:///etc/passwd",
    "file:///www.example.com",
    "ftp://example.com/file",
    "ftp://www.example.com/file",
    "mailto:user@example.com",
    "mailto:user@www.example.com",
    "mailto:www.example.com",
    "blob:https://example.com/uuid",
    "view-source:https://example.com",
    "weixin://dl/chat",
    "tel:+15551234567",
    "https://",
    "http://",
    "https://.",
    "https://..",
    "https://.example.com",
    "https://.a/foo",
    "https://example..com",
    "at https://bad_host.example.com",
    "https://foo%20bar.com",
    "https://foo~bar.com",
    "http://http://example.com",
    "https://example.com::80",
    "https://example.com:/a",
    "https://example.com:99999",
    "https://example.com:999999",
    "https://user:pass@example.com/path",
    "https://user:!pass@example.com",
    "https://user:$ecret@example.com",
    "https://user%40name:pass@example.com/secret",
    "https://user+tag@example.com",
    "https://user!pass@example.com",
    "https://user:pass@www.example.com/path",
    "https://user@example.com",
    "www.user:pass@example.com",
    "foohttp://example.com",
    "git+https://example.com/repo",
    "sub.www.example.com",
    "@www.example.com",
    "@http://example.com",
  ];
  for (const input of nonLinks) {
    assert.deepEqual(linkParts(input), [], `must not link ${JSON.stringify(input)}`);
  }
});

test("splitMessageText handles English/Chinese punctuation, balanced parens, Chinese adjacency, mentions, and multiple URLs", () => {
  // English closing punctuation
  assert.deepEqual(linkParts("See https://example.com/a."), [{ text: "https://example.com/a", href: "https://example.com/a" }]);
  assert.deepEqual(linkParts("Check https://example.com/a, https://example.org/b; and www.example.net/c?!"), [
    { text: "https://example.com/a", href: "https://example.com/a" },
    { text: "https://example.org/b", href: "https://example.org/b" },
    { text: "www.example.net/c", href: "https://www.example.net/c" },
  ]);
  assert.deepEqual(linkParts("Did you visit https://example.com?"), [{ text: "https://example.com", href: "https://example.com/" }]);
  assert.deepEqual(linkParts("Look at 'https://example.com/page'..."), [{ text: "https://example.com/page", href: "https://example.com/page" }]);
  assert.deepEqual(linkParts("See https://example.com: details below"), [{ text: "https://example.com", href: "https://example.com/" }]);
  assert.deepEqual(linkParts("https://example.com's docs and https://example.com(note)"), [
    { text: "https://example.com", href: "https://example.com/" },
    { text: "https://example.com", href: "https://example.com/" },
  ]);

  // Balanced parentheses and brackets
  assert.deepEqual(linkParts("(https://example.com)"), [{ text: "https://example.com", href: "https://example.com/" }]);
  assert.deepEqual(linkParts("(see https://en.wikipedia.org/wiki/WeChat_(app))."), [
    { text: "https://en.wikipedia.org/wiki/WeChat_(app)", href: "https://en.wikipedia.org/wiki/WeChat_(app)" },
  ]);
  assert.deepEqual(linkParts("(https://en.wikipedia.org/wiki/Foo_(bar_(baz)))"), [
    { text: "https://en.wikipedia.org/wiki/Foo_(bar_(baz))", href: "https://en.wikipedia.org/wiki/Foo_(bar_(baz))" },
  ]);
  assert.deepEqual(linkParts("https://example.com/a_(1) and [https://example.com/q?a[0]=1]"), [
    { text: "https://example.com/a_(1)", href: "https://example.com/a_(1)" },
    { text: "https://example.com/q?a[0]=1", href: "https://example.com/q?a[0]=1" },
  ]);
  assert.deepEqual(linkParts("(https://example.com/foo.) and https://example.com/a)("), [
    { text: "https://example.com/foo", href: "https://example.com/foo" },
    { text: "https://example.com/a", href: "https://example.com/a" },
  ]);

  // Chinese punctuation and directly adjacent Chinese text
  assert.deepEqual(linkParts("看https://example.com/docs这个文档"), [{ text: "https://example.com/docs", href: "https://example.com/docs" }]);
  assert.deepEqual(linkParts("打开www.example.com/guide了解一下"), [{ text: "www.example.com/guide", href: "https://www.example.com/guide" }]);
  assert.deepEqual(linkParts("链接：https://example.com/a。，、）」》"), [{ text: "https://example.com/a", href: "https://example.com/a" }]);
  assert.deepEqual(
    linkParts("官网:https://example.com/a、https://example.org/b，还有（www.example.net/c）「https://example.edu/d」《https://example.io/e》！"),
    [
      { text: "https://example.com/a", href: "https://example.com/a" },
      { text: "https://example.org/b", href: "https://example.org/b" },
      { text: "www.example.net/c", href: "https://www.example.net/c" },
      { text: "https://example.edu/d", href: "https://example.edu/d" },
      { text: "https://example.io/e", href: "https://example.io/e" },
    ],
  );
  assert.deepEqual(linkParts("看看https://example.com/docs[微笑]和https://example.com/notes(说明)"), [
    { text: "https://example.com/docs", href: "https://example.com/docs" },
    { text: "https://example.com/notes", href: "https://example.com/notes" },
  ]);

  // Mentions with U+2005 four-per-em space and multiple links separated by punctuation
  assert.deepEqual(linkParts("@Alice\u2005https://example.com/a @Bob\u2005www.example.org/b"), [
    { text: "https://example.com/a", href: "https://example.com/a" },
    { text: "www.example.org/b", href: "https://www.example.org/b" },
  ]);
  assert.deepEqual(linkParts("(https://a.example);(https://b.example)"), [
    { text: "https://a.example", href: "https://a.example/" },
    { text: "https://b.example", href: "https://b.example/" },
  ]);
  assert.deepEqual(linkParts("(https://a.example/x);(https://b.example/y)"), [
    { text: "https://a.example/x", href: "https://a.example/x" },
    { text: "https://b.example/y", href: "https://b.example/y" },
  ]);
  assert.deepEqual(linkParts("[link](https://example.com/a)[next](https://example.com/b)"), [
    { text: "https://example.com/a", href: "https://example.com/a" },
    { text: "https://example.com/b", href: "https://example.com/b" },
  ]);
  assert.deepEqual(linkParts("(https://example.com/a)[Smile] and (https://example.com/b)(note) and (https://example.com/c).Next"), [
    { text: "https://example.com/a", href: "https://example.com/a" },
    { text: "https://example.com/b", href: "https://example.com/b" },
    { text: "https://example.com/c", href: "https://example.com/c" },
  ]);
  assert.deepEqual(linkParts("[https://example.com/a][Smile] and (https://example.com:) and https://example.com:说明"), [
    { text: "https://example.com/a", href: "https://example.com/a" },
    { text: "https://example.com", href: "https://example.com/" },
    { text: "https://example.com", href: "https://example.com/" },
  ]);
  assert.deepEqual(linkParts("(https://user:pass@a.example);(https://b.example)"), [{ text: "https://b.example", href: "https://b.example/" }]);
  assert.deepEqual(linkParts("[bad](https://bad_host.example)[good](https://good.example/a)"), [
    { text: "https://good.example/a", href: "https://good.example/a" },
  ]);
  assert.deepEqual(linkParts("(https://example.com::80);(https://b.example)"), [{ text: "https://b.example", href: "https://b.example/" }]);
});

test("splitMessageText links all of a message that is one address with non-ASCII characters", () => {
  for (const [address, href] of [
    ["https://zh.wikipedia.org/wiki/微信", "https://zh.wikipedia.org/wiki/%E5%BE%AE%E4%BF%A1"],
    ["https://zh.wikipedia.org/wiki/微信_(app)", "https://zh.wikipedia.org/wiki/%E5%BE%AE%E4%BF%A1_(app)"],
    ["https://zh.wikipedia.org/wiki/WeChat_(应用)", "https://zh.wikipedia.org/wiki/WeChat_(%E5%BA%94%E7%94%A8)"],
    ["https://bücher.example/", "https://xn--bcher-kva.example/"],
    ["https://例子.中国/", "https://xn--fsqu00a.xn--fiqs8s/"],
    ["https://例子.中国:8080/路径?键=值#节", "https://xn--fsqu00a.xn--fiqs8s:8080/%E8%B7%AF%E5%BE%84?%E9%94%AE=%E5%80%BC#%E8%8A%82"],
    ["www.例子.中国/a", "https://www.xn--fsqu00a.xn--fiqs8s/a"],
    ["https://i❤.ws/", "https://xn--i-7iq.ws/"],
    ["https://example.com/trail地图", "https://example.com/trail%E5%9C%B0%E5%9B%BE"],
    ["https://example.com/s?q=微信支付&lang=中文", "https://example.com/s?q=%E5%BE%AE%E4%BF%A1%E6%94%AF%E4%BB%98&lang=%E4%B8%AD%E6%96%87"],
    ["https://en.wikipedia.org/wiki/Mann–Whitney_U_test", "https://en.wikipedia.org/wiki/Mann%E2%80%93Whitney_U_test"],
    ['https://example.com/s?q="exact"', "https://example.com/s?q=%22exact%22"],
    ["https://example.com/files/[电影]/a.mkv", "https://example.com/files/[%E7%94%B5%E5%BD%B1]/a.mkv"],
    ["https://58同城.com/a", "https://xn--58-ln6co6l.com/a"],
    ["https://www.col·legi.cat/x", "https://www.xn--collegi-xma.cat/x"],
    ["https://my_host.example.com/a", "https://my_host.example.com/a"],
  ]) {
    assert.deepEqual(linkParts(address), [{ text: address, href }]);
    assert.deepEqual(linkParts(` \n${address}\n`), [{ text: address, href }], "surrounding whitespace is not part of the address");
  }

  // Sentence punctuation, an emoji code or a second address means there is more than one address here.
  const link = (address) => ({ text: address, href: new URL(address).href });
  assert.deepEqual(linkParts("https://example.com/微信."), [link("https://example.com/微信")]);
  assert.deepEqual(linkParts("https://example.com/trail地图。"), [link("https://example.com/trail")]);
  assert.deepEqual(linkParts("https://example.com/docs，很好"), [link("https://example.com/docs")]);
  assert.deepEqual(linkParts("https://example.com/docs[微笑]"), [link("https://example.com/docs")]);
  assert.deepEqual(linkParts("https://a.example/x和https://b.example/y"), [link("https://a.example/x"), link("https://b.example/y")]);

  assert.deepEqual(linkParts("https://example.com/[微笑]"), [link("https://example.com/")]);

  // Text glued to a host is not part of it, and the whole host is linked or nothing is.
  for (const glued of [
    "https://example看看",
    "https://example.com_看看",
    "https://m.58同城.com",
    "http://192.168.1.1看看",
    "https://example.com和www.example.org",
    "https://example.com或example.org",
    "https://abc.cn中文.com/",
    "www.a.com和www.b.com",
  ]) {
    assert.deepEqual(linkParts(glued), [], glued);
  }
  for (const glued of ["https://example.com看看", "https://example.com看看.", "https://example.com这个网站"]) {
    assert.deepEqual(linkParts(glued), [{ text: "https://example.com", href: "https://example.com/" }], glued);
  }
  assert.deepEqual(linkParts("www.example.org地图"), [{ text: "www.example.org", href: "https://www.example.org/" }]);
  assert.deepEqual(linkParts("https://www.café.com"), [{ text: "https://www.café.com", href: "https://www.xn--caf-dma.com/" }]);
  assert.deepEqual(linkParts("https://example.com😀"), [{ text: "https://example.com", href: "https://example.com/" }]);
  assert.deepEqual(linkParts("www.example.com👍"), [{ text: "www.example.com", href: "https://www.example.com/" }]);
  assert.deepEqual(linkParts("http://192.168.1.1:8080看看"), [{ text: "http://192.168.1.1:8080", href: "http://192.168.1.1:8080/" }]);
  assert.deepEqual(linkParts("https://用户:密码@example.com/a"), []);
  assert.deepEqual(linkParts("https://user:密码@example.com/a"), []);
});

test("splitMessageText follows an embedded address into non-ASCII text only where it clearly continues", () => {
  const link = (address) => ({ text: address, href: new URL(address).href });
  for (const address of [
    "https://zh.wikipedia.org/wiki/微信",
    "https://zh.wikipedia.org/wiki/微信_(app)",
    "https://zh.wikipedia.org/wiki/WeChat_(应用)",
    "https://zh.wikipedia.org/wiki/让·雷诺",
    "https://example.com/s?q=微信支付&lang=中文",
    "https://example.com/s?a=1&键=2",
    "https://example.com/docs#安装",
    "https://example.com#安装",
    "https://example.com/trail-地图/v2",
    "https://example.com/%E5%BE%AE信",
    "https://ja.wikipedia.org/wiki/東京タワー",
    "https://example.com/𠮷野家",
    "https://zh.wikipedia.org/wiki/分类:微信",
    "https://example.com/files/第1集[高清].mp4",
    "https://example.com/[字幕组]a.mkv",
    "https://example.com/café/menu",
    "https://en.wikipedia.org/wiki/Beyoncé",
    "https://example.com/cafe\u0301",
  ]) {
    for (const [before, after] of [
      ["见 ", " 好"],
      ["见", "。好"],
      ["见（", "）好"],
      ["见(", ")好"],
      ["《", "》、还有"],
      ["See ", ", ok"],
      ["看 ", "\u200b好"],
    ]) {
      assert.deepEqual(linkParts(before + address + after), [link(address)], before + address + after);
    }
  }

  // After an ordinary letter or digit the text is the sentence's.
  assert.deepEqual(linkParts("看https://example.com/trail地图 好"), [link("https://example.com/trail")]);
  assert.deepEqual(linkParts("看https://example.com/v2版本 好"), [link("https://example.com/v2")]);
  assert.deepEqual(linkParts("看https://example.com/(官网) 好"), [link("https://example.com/")]);
  assert.deepEqual(linkParts("看https://example.com/微信[微笑] 好"), [link("https://example.com/微信")]);
  assert.deepEqual(linkParts("看https://example.com/微信,很好 吧"), [link("https://example.com/微信")]);
  assert.deepEqual(linkParts("看https://example.com/café地图 吧"), [link("https://example.com/café")]);
  assert.deepEqual(linkParts("看https://example.com/[微笑] 好"), [link("https://example.com/")]);
  // A second address glued on after non-ASCII text is still its own link.
  assert.deepEqual(linkParts("https://a.example/微信https://b.example/支付 好"), [link("https://a.example/微信"), link("https://b.example/支付")]);

  // Never a link to the first part of a longer host.
  for (const input of [
    "见 https://bücher.example/ 好",
    "见 https://例子.中国/ 好",
    "见 https://www.bücher.example/ 好",
    "见 www.bücher.example 好",
    "见 https://büwww.example.com 好",
    "见 https://例子www.example.com 好",
    "见 https://i❤.ws 好",
    "见 https://exam\u00adple.com 好",
    "见 https://ex\u00adam\u00adple.com 好",
    "见 https://i❤ny❤.ws 好",
    "见 https://www.col·legi.cat/x 好",
    "见 https://user:密码@example.com 好",
    "见 https://user:123密码@example.com 好",
  ]) {
    assert.deepEqual(linkParts(input), [], input);
  }
  assert.deepEqual(linkParts("https://bücher.example/ 和 https://example.org/b"), [link("https://example.org/b")]);
  assert.deepEqual(linkParts("看https://example.com😀 好"), [{ text: "https://example.com", href: "https://example.com/" }]);
  for (const after of ["，有问题找小明", "。小明", "（内网）联系", "看看，找小明", "😀小明"]) {
    assert.deepEqual(linkParts(`地址http://10.0.0.1:8080${after} 好`), [{ text: "http://10.0.0.1:8080", href: "http://10.0.0.1:8080/" }], after);
  }
});

/** Characters read one at a time or matched by a pattern while `split` runs, to catch repeated rescanning. */
function countWork(split) {
  const { charCodeAt } = String.prototype;
  const { exec } = RegExp.prototype;
  let work = 0;
  String.prototype.charCodeAt = function (index) {
    work++;
    return charCodeAt.call(this, index);
  };
  RegExp.prototype.exec = function (text) {
    const match = exec.call(this, text);
    work += 1 + (match?.[0].length ?? 0);
    return match;
  };
  try {
    return { parts: split(), work };
  } finally {
    String.prototype.charCodeAt = charCodeAt;
    RegExp.prototype.exec = exec;
  }
}

test("splitMessageText links a complete ASCII host before Chinese, Japanese or Korean text only when the host ends there", () => {
  const host = (text, href) => ({ text, href });
  for (const [text, address] of [
    ["看https://example.com这个网站", "https://example.com"],
    ["https://example.com看看", "https://example.com"],
    ["https://example.com看看，很好", "https://example.com"],
    ["https://example.com看看...", "https://example.com"],
    ["https://example.com看看😀", "https://example.com"],
    ["https://example.comです。", "https://example.com"],
    ["https://example.comサイト", "https://example.com"],
    ["https://example.com에서", "https://example.com"],
    ["https://shop.xn--fiqs8s看看", "https://shop.xn--fiqs8s"],
  ]) {
    for (const input of [text, `${text} 好`, `见 ${text}\n好`]) {
      assert.deepEqual(linkParts(input), [host(address, `${address}/`)], input);
    }
  }
  for (const input of ["www.example.org地图", "见 www.example.org地图 好"]) {
    assert.deepEqual(linkParts(input), [host("www.example.org", "https://www.example.org/")]);
  }
  assert.deepEqual(linkParts("看https://a.example｜www.b.example 好"), [
    host("https://a.example", "https://a.example/"),
    host("www.b.example", "https://www.b.example/"),
  ]);
  // A second address with its own scheme ends the text after the first one.
  assert.deepEqual(linkParts("看https://a.example和https://b.example/x"), [
    host("https://a.example", "https://a.example/"),
    host("https://b.example/x", "https://b.example/x"),
  ]);

  // Not a complete host, not one of these scripts, or the address goes on.
  for (const address of [
    "https://m.58同城.com",
    "https://bücher.example/",
    "https://www.café.com",
    "https://abc.cn中文.com/",
    "https://例子.中国/",
    "https://localhost看看",
    "https://a.b看看",
    "https://example.com.看看",
    "https://example..com看看",
    "http://192.168.1.1看看",
    "https://[::1]看看",
    "https://example.comпривет",
    "https://example.com看看.org",
    "https://example.com看看/a",
    "https://example.com看看:80",
    "https://example.com看看?a",
    "https://example.com看看#a",
    "https://example.com看看@b",
    "https://example.com看-看x.org",
    "https://example.com看❤.ws",
    "https://example.com和www.example.org",
  ]) {
    assert.deepEqual(linkParts(`见 ${address} 好`), [], address);
  }
});

test("splitMessageText ends an address before an emoji code unless the code is part of it", () => {
  for (const code of ["[OK]", "[Smile]", "[666]", "[微笑]"]) {
    for (const address of ["https://example.com/docs", "https://example.com/", "https://example.com/微信", "https://example.com/s?q=a"]) {
      for (const input of [address + code, `看${address}${code} 好`, `看${address}${code}${code}，好`, `(${address}${code})`]) {
        assert.deepEqual(linkParts(input), [{ text: address, href: new URL(address).href }], input);
      }
    }
    for (const address of [`https://example.com/s?q=${code}`, `https://example.com/s?a${code}=1`, `https://example.com/${code}/a`]) {
      for (const input of [address, `看 ${address} 好`]) {
        assert.deepEqual(linkParts(input), [{ text: address, href: new URL(address).href }], input);
      }
    }
  }
  assert.deepEqual(linkParts("看 https://example.com/a[0] 好"), [{ text: "https://example.com/a[0]", href: "https://example.com/a[0]" }]);
});

test("splitMessageText never links the text before an @ as a host", () => {
  for (const after of ["!密码", ":密码", ":123密码", ",pass", ")pass", "密码", "Ａ", "々", "😀", ":80"]) {
    for (const input of [`https://user${after}@example.com`, `见 https://user.example${after}@example.com/a?b=www.example.org 好`]) {
      assert.deepEqual(linkParts(input), [], input);
    }
  }
  assert.deepEqual(linkParts("(https://example.com)@Alice"), []);
  // Chinese or other sentence punctuation ends what could be credentials.
  for (const input of [
    "官网https://example.com，有问题请联系help@example.org",
    "https://example.com。@小明",
    "https://example.com，找@小明",
    "https://example.com（联系help@example.org）",
    "https://example.com……@小明",
    "https://example.com——找@小明",
    "https://example.com这个网站，找@小明",
  ]) {
    assert.deepEqual(linkParts(input), [{ text: "https://example.com", href: "https://example.com/" }], input);
  }
  assert.deepEqual(linkParts("http://10.0.0.1:8080，找@小明"), [{ text: "http://10.0.0.1:8080", href: "http://10.0.0.1:8080/" }]);
  // An @ after a path, a query, a fragment or a space is not about the host.
  for (const input of ["https://example.com/a，@Alice", "https://example.com，找 @Alice", "https://example.com?a@b"]) {
    assert.equal(linkParts(input).length, 1, input);
  }
});

test("splitMessageText links an explicit address after a label or number but not inside another address", () => {
  const link = (address) => ({ text: address, href: new URL(address).href });
  for (const before of [
    "Link:",
    "url:",
    "链接1:",
    "1.",
    "2)",
    "3、",
    "-",
    "•",
    "Details...",
    "Docs-",
    "a+b: ",
    "+",
    "_",
    "x,",
    "#",
    "=",
    "|",
    "iOS/Android:",
    "12/27:",
    "v1.2/3:",
  ]) {
    for (const address of ["https://example.com/a", "http://example.com/a"]) {
      assert.deepEqual(linkParts(`${before}${address} ok`), [link(address)], before);
    }
  }
  assert.deepEqual(linkParts("1.https://example.com/a\n2.https://example.com/b"), [link("https://example.com/a"), link("https://example.com/b")]);

  for (const input of [
    "foo+https://example.com/a",
    "view-source:https://example.com/a",
    "(View-Source:https://example.com/a)",
    "blob:https://example.com/a",
    "foohttps://example.com/a",
    "foo_https://example.com/a",
    "foo__https://example.com/a",
    "example.com/https://example.org/a",
    "@https://example.com/a",
    "见 https://bücher.example/?u=https://example.com/a 好",
    "见 https://bücher.example/a.https://example.com/a 好",
    "见 https://bücher.example:8080/?u=https://example.com/a 好",
    "foo+https://example.com/x-https://example.org/a",
    "view-source:https://example.com/?u=https://example.org/a",
    "example.com/a-https://example.org/a",
    "weixin://dl/x:https://example.org/a",
    "example.com:8080/a/b-https://example.org/a",
    "Link:www.example.com/a",
    "1.www.example.com/a",
    "-www.example.com/a",
    "_www.example.com/a",
  ]) {
    assert.deepEqual(linkParts(input), [], input);
  }
  // An address glued on after a refused host is one of its own.
  for (const before of ["https://例子.中国和", "https://bücher.example看"]) {
    assert.deepEqual(linkParts(`${before}https://example.com/a`), [link("https://example.com/a")], before);
  }
  assert.deepEqual(linkParts("Link:www.example.com(https://example.org/a)"), [link("https://example.org/a")]);
  for (const address of ["https://example.com/?u=https://example.org/a", "https://example.com/web/https://example.org/a"]) {
    assert.deepEqual(linkParts(`见 ${address} 好`), [link(address)]);
  }
});

test("splitMessageText leaves emphasis markers around an address out of the link", () => {
  for (const address of ["https://example.com/a", "https://example.com/foo_bar", "https://example.com/*/b", "https://example.com/?a=*"]) {
    for (const marker of ["*", "**", "***", "_", "__", "~~", "**_"]) {
      const closing = marker.split("").reverse().join("");
      for (const after of ["", " ok", ".", "，好", ")", ", ok", ...(closing.endsWith("_") ? [] : ["很好"])]) {
        const input = `${marker}${address}${closing}${after}`;
        assert.deepEqual(linkParts(input), [{ text: address, href: address }], input);
      }
    }
  }
  for (const input of ["**https://example.com**", "_https://example.com_ ok", "~~https://example.com~~，好", "**https://example.com.**"]) {
    assert.deepEqual(linkParts(input), [{ text: "https://example.com", href: "https://example.com/" }], input);
  }
  // Without the same markers directly before the address, they are characters of it.
  for (const address of ["https://example.com/a_", "https://example.com/a**", "https://example.com/a~"]) {
    assert.deepEqual(linkParts(`see ${address} ok`), [{ text: address, href: address }]);
  }
  assert.deepEqual(linkParts("_https://my_host.example_ ok"), []);
  // Markers around a label and its address, or around joined addresses.
  for (const label of ["Link:", "1.", "官网：", "【官网】"]) {
    for (const marker of ["**", "_", "~~"]) {
      for (const address of ["https://example.com/a", "https://example.com/foo_bar"]) {
        const input = `${marker}${label}${address}${marker} ok`;
        assert.deepEqual(linkParts(input), [{ text: address, href: address }], input);
      }
    }
  }
  assert.deepEqual(linkParts("**Link:https://example.com** ok"), [{ text: "https://example.com", href: "https://example.com/" }]);
  for (const input of ["**https://example.com/a,https://example.com/b**", "**https://example.com/a**,**https://example.com/b**"]) {
    assert.deepEqual(
      linkParts(input).map((part) => part.text),
      ["https://example.com/a", "https://example.com/b"],
      input,
    );
  }
});

test("splitMessageText does not end an address at a marker inside it", () => {
  for (const address of [
    "https://example.org/wiki/Foo_(bar)",
    "https://example.org/wiki/WeChat_(应用)",
    "https://example.org/WeChat_应用",
    "https://example.org/a_@b",
  ]) {
    assert.deepEqual(
      linkParts(`_${address}_ ok`).map((part) => part.text),
      [address],
    );
    // One `_` that could be the address's or the closing one: no link rather than a shortened one.
    assert.deepEqual(linkParts(`_${address} ok`), [], address);
  }
  assert.deepEqual(
    linkParts("看~https://example.org/~(x) ok").map((part) => part.text),
    ["https://example.org/~(x)"],
  );
  assert.deepEqual(
    linkParts("**https://example.org/a**(note)").map((part) => part.text),
    ["https://example.org/a"],
  );
});

test("splitMessageText links two addresses joined by punctuation and never ends a host with a hyphen", () => {
  const link = (address) => ({ text: address, href: new URL(address).href });
  for (const separator of [",", ";", "|"]) {
    for (const [first, second] of [
      ["https://a.example/x", "https://b.example/y"],
      ["https://a.example/?id=1", "http://b.example/?id=2"],
      ["https://a.example", "https://b.example"],
    ]) {
      assert.deepEqual(linkParts(`${first}${separator}${second}`), [link(first), link(second)], `${first}${separator}`);
      assert.deepEqual(linkParts(`见 ${first}${separator}${second} 好`), [link(first), link(second)]);
    }
  }
  // An address in a query value, and what follows it in that value, is part of the first one.
  for (const address of [
    "https://a.example/?u=https://b.example/y",
    "https://a.example/?u=https://b.example,https://c.example",
    "https://a.example/?u=https://b.example&x=1,https://c.example",
    "https://a.example/?https://b.example,https://c.example",
  ]) {
    assert.deepEqual(linkParts(`见 ${address} 好`), [link(address)]);
  }

  for (const after of ["-", "- text", "-- text", "-, text", "-. text"]) {
    assert.deepEqual(linkParts(`https://example.com${after}`), [{ text: "https://example.com", href: "https://example.com/" }], after);
    assert.deepEqual(linkParts(`www.example.com${after}`), [{ text: "www.example.com", href: "https://www.example.com/" }], after);
  }
  assert.deepEqual(linkParts("https://example.com-/a"), []);
  assert.deepEqual(linkParts("https://example.com/a- text"), [link("https://example.com/a-")]);
});

test("splitMessageText handles very long URLs and very long hostile messages in linear time", () => {
  const longUrl = `https://example.com/${"segment/".repeat(60)}file?token=${"a".repeat(200)}`;
  assert.deepEqual(linkParts(`See ${longUrl} now`), [{ text: longUrl, href: longUrl }]);

  const hostileInputs = [
    `https://example.com/${")".repeat(80_000)}`,
    `${"(".repeat(40_000)}https://example.com/ok${")".repeat(40_000)}`,
    `${"https://a.example,".repeat(5_000)}`,
    `${"(https://a.example/x);".repeat(10_000)}`,
    `${"https://a.example!".repeat(10_000)}`,
    `${"https://user:pass@www.example.com ".repeat(3_000)}`,
    `${"www.notadomain. ".repeat(6_000)}`,
    `${"中文文本没有链接。".repeat(12_000)}https://example.com/end。`,
    `https://example.com/${"微信".repeat(50_000)}`,
    `https://${"例".repeat(100_000)}`,
    `https://${"❤".repeat(100_000)} `,
    // The count can't see a pattern's own backtracking: on these it would take minutes instead.
    `https://a${".".repeat(200_000)}看`,
    `https://a.example❤${"\u0301".repeat(100_000)} `,
    `https://example.com/${"微信(".repeat(30_000)} 好`,
    `${"https://例子".repeat(12_000)} 好`,
    `${"www.a例".repeat(20_000)} 好`,
    `${"www.a.com:中".repeat(12_000)} 好`,
    `${"www.a.com中".repeat(12_000)}@`,
    `${"https://a.com中".repeat(12_000)}`,
    `https://a.com${"中".repeat(100_000)}.com`,
    `${"www.a.com,".repeat(12_000)}@`,
    `${"https://a.example/b,".repeat(6_000)}`,
    `_https://a.example/${"a_".repeat(60_000)} `,
    `${"_https://a.example/b_c".repeat(5_000)} `,
    `${"_".repeat(100_000)}https://a.example/a`,
    `https://a.example${"-".repeat(100_000)} `,
    `**https://a.example/${"*".repeat(100_000)}a `,
    `${"https://a中/b/".repeat(10_000)} `,
    `${"**https://a.example/b**,".repeat(5_000)} `,
    `_https://a.example/${"a_(".repeat(40_000)} `,
    `${"x+https://a.example/b-".repeat(5_000)} `,
    `https://example.com/a${"[OK]=1".repeat(15_000)}`,
    `https://example.com/a${"[".repeat(80_000)} `,
    `${"https://a.example/微信".repeat(6_000)} 好`,
    `${"https://a.example/微_[信".repeat(5_000)}。`,
  ];
  for (const input of hostileInputs) {
    const { parts, work } = countWork(() => splitMessageText(input));
    assert.equal(parts.map((part) => part.text).join(""), input);
    assert.ok(work < input.length * 20, `${work} characters examined for ${input.length} in ${JSON.stringify(input.slice(0, 40))}`);
  }
});

test("MessageText preserves exact visible text, emoji aliases outside links, and partial-quote offset mapping", async () => {
  const cases = [
    {
      source: "看https://example.com/docs。[Smile] 明天见",
      expectedRendered: "看https://example.com/docs。🙂 明天见",
      tailRendered: "明天见",
      tailSource: "明天见",
    },
    {
      source: "Check https://example.com/path[Smile] and [Lol]!",
      expectedRendered: "Check https://example.com/path🙂 and 😂!",
      tailRendered: "😂!",
      tailSource: "[Lol]!",
    },
    {
      source: "(https://example.com/a)[Smile] ok",
      expectedRendered: "(https://example.com/a)🙂 ok",
      tailRendered: "🙂 ok",
      tailSource: "[Smile] ok",
    },
    {
      source: "Visit https://example.com[Smile] then [微笑]",
      expectedRendered: "Visit https://example.com🙂 then 🙂",
      tailRendered: "then 🙂",
      tailSource: "then [微笑]",
    },
    {
      source: "https://example.test/::) www.example.org/a[微笑] ok",
      expectedRendered: "https://example.test/::) www.example.org/a🙂 ok",
      tailRendered: "🙂 ok",
      tailSource: "[微笑] ok",
    },
    {
      source: "@Alice\u2005see www.example.com/guide_(v2). [Smile] Done",
      expectedRendered: "@Alice\u2005see www.example.com/guide_(v2). 🙂 Done",
      tailRendered: "Done",
      tailSource: "Done",
    },
  ];

  for (const { source, expectedRendered, tailRendered, tailSource } of cases) {
    const rendered = await render(createElement("p", { "data-partial-quote-message-id": "m1" }, createElement(MessageText, { text: source })));
    try {
      const p = rendered.container.firstChild;
      const domText = textOf(p);
      assert.equal(domText, expectedRendered, `rendered text mismatch for ${JSON.stringify(source)}`);

      // Every non-empty substring around links and emoji must map back to the exact source slice.
      const whole = mapRenderedSelectionToSource(source, 0, domText.length);
      assert.deepEqual(whole, { start: 0, end: source.length, text: source });

      // Trailing slice after link + emoji must map cleanly without offset drift.
      const tailStart = domText.lastIndexOf(tailRendered);
      assert.ok(tailStart >= 0, `expected ${JSON.stringify(tailRendered)} in ${JSON.stringify(domText)}`);
      const tailMapped = mapRenderedSelectionToSource(source, tailStart, tailStart + tailRendered.length);
      assert.equal(tailMapped?.text, tailSource);

      // Inside-link substring maps 1:1 back to the exact URL substring.
      const linkAnchor = findByTag(p, "a")[0];
      assert.ok(linkAnchor, `expected link in ${JSON.stringify(source)}`);
      assert.equal(linkAnchor.getAttribute("class"), "message-inline-link");
      assert.equal(linkAnchor.getAttribute("target"), "_blank");
      assert.equal(linkAnchor.getAttribute("rel"), "noopener noreferrer");
      const linkText = textOf(linkAnchor);
      const linkPos = domText.indexOf(linkText);
      const inner = mapRenderedSelectionToSource(source, linkPos + 4, linkPos + 10);
      assert.equal(inner?.text, linkText.slice(4, 10));
    } finally {
      await rendered.unmount();
    }
  }

  // Previews, the bubble and the selection mapping must agree on where an address ends.
  for (const source of [
    "https://zh.wikipedia.org/wiki/微信_(app)[微笑]",
    "见https://example.com/微信[微笑]。[Smile]好",
    "见 https://example.com/s?q=[微笑]&a=中文 [Smile]",
    "https://bücher.example/[Smile] [Lol]",
    "见 https://user:pass@example.com/a[OK]?q=[OK]",
    "看https://example.com/docs[OK] 好",
    "**https://example.com/a**[OK] 1.https://example.com/[OK]",
    "https://example.com，找@小明[OK] https://example.com/a,https://example.com/b[OK]",
    "https://example.com/[Smile]",
    "https://example.com/s?a[666]=1&q=[OK] [OK]",
    "https://example.com/trail地图[微笑]",
    "https://example.com看看[微笑]",
  ]) {
    const view = await render(createElement(MessageText, { text: source }));
    try {
      const shown = textOf(view.container);
      assert.equal(shown, emojiText(source));
      assert.deepEqual(mapRenderedSelectionToSource(source, 0, shown.length), { start: 0, end: source.length, text: source });
      const tail = mapRenderedSelectionToSource(source, shown.length - 1, shown.length);
      assert.equal(tail?.end, source.length);
      assert.ok(source.endsWith(tail.text) && tail.text.length < source.length);
    } finally {
      await view.unmount();
    }
  }

  // emojiText stops skipping URLs at CJK/fullwidth punctuation so previews stay consistent with MessageText.
  assert.equal(emojiText("…www.example.org/pack）。[Smile]"), "…www.example.org/pack）。🙂");

  // With `emoji={false}`, emoji codes remain raw text while URLs still become links.
  const noEmoji = await render(createElement(MessageText, { text: "See www.example.com [Smile]", emoji: false }));
  try {
    assert.equal(textOf(noEmoji.container), "See www.example.com [Smile]");
    const links = findByTag(noEmoji.container, "a");
    assert.equal(links.length, 1);
    assert.equal(links[0].getAttribute("href"), "https://www.example.com/");
  } finally {
    await noEmoji.unmount();
  }
});

test("MessageText link click allows normal and keyboard navigation to bubble, suppresses drag-selection clicks, and isolates contextmenu", async () => {
  const rendered = await render(createElement(MessageText, { text: "Open https://example.com/a now" }));
  try {
    const anchor = findByTag(rendered.container, "a")[0];
    assert.ok(anchor);
    const props = reactPropsOf(anchor);
    assert.equal(typeof props?.onClick, "function");
    assert.equal(typeof props?.onContextMenu, "function");

    const originalGetSelection = globalThis.window.getSelection;
    try {
      // Normal click (collapsed selection): neither preventDefault nor stopPropagation (desktop handler receives click).
      globalThis.window.getSelection = () => ({ isCollapsed: true, containsNode: () => true });
      let prevented = false;
      let stopped = false;
      props.onClick({
        detail: 1,
        currentTarget: anchor,
        preventDefault: () => {
          prevented = true;
        },
        stopPropagation: () => {
          stopped = true;
        },
      });
      assert.equal(prevented, false);
      assert.equal(stopped, false);

      // Drag selection inside link (non-collapsed selection containing anchor): suppresses navigation, still doesn't stopPropagation.
      globalThis.window.getSelection = () => ({ isCollapsed: false, containsNode: (node) => node === anchor });
      prevented = false;
      stopped = false;
      props.onClick({
        detail: 1,
        currentTarget: anchor,
        preventDefault: () => {
          prevented = true;
        },
        stopPropagation: () => {
          stopped = true;
        },
      });
      assert.equal(prevented, true);
      assert.equal(stopped, false);

      // Keyboard activation (`detail: 0`): opens even if a selection exists.
      prevented = false;
      props.onClick({
        detail: 0,
        currentTarget: anchor,
        preventDefault: () => {
          prevented = true;
        },
        stopPropagation: () => {},
      });
      assert.equal(prevented, false);

      // Context menu stops propagation to parent handlers without blocking native browser link menu.
      let ctxPrevented = false;
      let ctxStopped = false;
      props.onContextMenu({
        preventDefault: () => {
          ctxPrevented = true;
        },
        stopPropagation: () => {
          ctxStopped = true;
        },
      });
      assert.equal(ctxPrevented, false);
      assert.equal(ctxStopped, true);
    } finally {
      globalThis.window.getSelection = originalGetSelection;
    }
  } finally {
    await rendered.unmount();
  }
});

function stubConnection(readingEntry = {}) {
  if (typeof globalThis.IntersectionObserver !== "function") {
    globalThis.IntersectionObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  const sessionSnapshot = {
    account: "acct",
    selected: "sim_mei",
    opening: false,
    messages: [],
    capabilities: {},
  };
  const mediaSnapshot = { assets: [], loaded: true, error: null };
  const recallSnapshot = { busy: false, uncertain: false, operation: null, error: null };
  const entrySnapshot = {
    transcribing: false,
    transcriptHidden: false,
    transcriptError: null,
    transcriptRetryable: false,
    transcriptNoSpeechConfirmed: false,
    translatingTo: null,
    clearingTranslation: false,
    translationNotice: null,
    needsTranscriptForTranslation: null,
    ...readingEntry,
  };
  const mediaModel = {
    subscribe: () => () => {},
    snapshot: () => mediaSnapshot,
    load: async () => {},
    ensure: () => {},
    working: () => false,
  };
  const recallModel = {
    subscribe: () => () => {},
    snapshot: () => recallSnapshot,
  };
  return {
    avatars: {
      subscribeKey: () => () => {},
      get: () => undefined,
      show: () => () => {},
      ensure: async () => {},
    },
    incomingMedia: {
      get: () => mediaModel,
    },
    session: {
      subscribe: () => () => {},
      snapshot: () => sessionSnapshot,
      client: {},
    },
    messageRecall: () => recallModel,
    messageReading: {
      subscribe: () => () => {},
      entry: () => entrySnapshot,
      reconcileMessage: () => {},
    },
  };
}

test("Message, Pending, ChatHistoryViewer, MessageTranslationPanel, and VoiceTranscriptPanel link inline URLs while keeping previews plain", async () => {
  const connection = stubConnection();
  const baseMsg = {
    id: "m-1",
    accountId: "acct",
    threadId: "sim_mei",
    senderId: "sim_mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    appMessageType: null,
    body: "See https://example.com/a and www.example.org/b!",
    createdAt: "2026-12-26T10:00:00Z",
    serverId: "1001",
    quote: null,
    link: null,
    media: [],
  };

  // Incoming & outgoing text bubbles
  for (const direction of ["incoming", "outgoing"]) {
    const view = await render(createElement(Message, { message: { ...baseMsg, direction }, connection, name: () => "Mei" }));
    try {
      const links = findByTag(view.container, "a");
      assert.equal(links.length, 2);
      assert.equal(links[0].getAttribute("href"), "https://example.com/a");
      assert.equal(textOf(links[0]), "https://example.com/a");
      assert.equal(links[1].getAttribute("href"), "https://www.example.org/b");
      assert.equal(textOf(links[1]), "www.example.org/b");
      const paragraphs = findByTag(view.container, "p");
      assert.equal(paragraphs[0].getAttribute("data-partial-quote-message-id"), "m-1");
    } finally {
      await view.unmount();
    }
  }

  // Whole-message WeChat article link in plain text keeps opening as an external link (no article reader button)
  const articleTextMsg = { ...baseMsg, id: "m-article-text", body: "https://mp.weixin.qq.com/s/synthetic-article" };
  const articleTextView = await render(createElement(Message, { message: articleTextMsg, connection, name: () => "Mei" }));
  try {
    const links = findByTag(articleTextView.container, "a");
    assert.equal(links.length, 1);
    assert.equal(links[0].getAttribute("href"), "https://mp.weixin.qq.com/s/synthetic-article");
    assert.equal(textOf(links[0]), "https://mp.weixin.qq.com/s/synthetic-article");
  } finally {
    await articleTextView.unmount();
  }

  // A Group Note's own text links addresses, whether it is the message body or rebuilt from the summary.
  for (const body of ["Trip https://example.com/trip\n1. Mei", ""]) {
    const note = {
      ...baseMsg,
      id: "m-note",
      type: WECHAT_MESSAGE_TYPE.APP,
      appMessageType: WECHAT_APP_SUBTYPE.GROUP_NOTE,
      body,
      summary: { kind: "group_note", noteId: "n1", title: "Trip https://example.com/trip", format: "", extra: "", entries: [{ text: "Mei" }] },
    };
    const view = await render(createElement(Message, { message: note, connection, name: () => "Mei" }));
    try {
      const links = findByTag(view.container, "a");
      assert.deepEqual(
        links.map((link) => link.getAttribute("href")),
        ["https://example.com/trip"],
      );
    } finally {
      await view.unmount();
    }
  }

  // System notices and recalled messages never linkify
  for (const nonLinkMsg of [
    { ...baseMsg, id: "m-sys", type: 10000, body: "See https://example.com/sys" },
    { ...baseMsg, id: "m-recall", body: "See https://example.com/recalled", recall: { replacementText: "Message recalled" } },
  ]) {
    const view = await render(createElement(Message, { message: nonLinkMsg, connection, name: () => "Mei" }));
    try {
      assert.equal(findByTag(view.container, "a").length, 0);
    } finally {
      await view.unmount();
    }
  }

  // Reply's own text links inline URLs while its quoted preview stays plain text
  const replyMsg = {
    ...baseMsg,
    id: "m-reply",
    direction: "outgoing",
    type: WECHAT_MESSAGE_TYPE.APP,
    appMessageType: WECHAT_APP_SUBTYPE.QUOTE_REPLY,
    body: "Updated at https://example.com/reply",
    quote: {
      serverId: "1000",
      type: WECHAT_MESSAGE_TYPE.TEXT,
      state: "embedded",
      senderId: "sim_mei",
      embeddedText: "Original https://example.com/quoted",
    },
  };
  const replyView = await render(createElement(Message, { message: replyMsg, connection, name: () => "Mei" }));
  try {
    const links = findByTag(replyView.container, "a");
    assert.equal(links.length, 1, "only reply body should link, not quoted preview");
    assert.equal(links[0].getAttribute("href"), "https://example.com/reply");
    const quoteEl = findByTag(replyView.container, "blockquote")[0];
    assert.equal(findByTag(quoteEl, "a").length, 0);
    assert.ok(textOf(quoteEl).includes("Original https://example.com/quoted"));
  } finally {
    await replyView.unmount();
  }

  // Pending send links inline URLs while its pending quote preview stays plain text
  const pendingView = await render(
    createElement(Pending, {
      send: {
        key: "k1",
        threadId: "sim_mei",
        text: "Sending www.example.com/pending now",
        quote: { messageId: "m-0", serverId: "999" },
        quotePreview: { id: "m-0", type: 1, text: "Quoted https://example.com/not-linked", senderName: "Mei", direction: "incoming" },
      },
      check: async () => {},
      cancel: async () => {},
      dismiss: () => {},
    }),
  );
  try {
    const links = findByTag(pendingView.container, "a");
    assert.equal(links.length, 1);
    assert.equal(links[0].getAttribute("href"), "https://www.example.com/pending");
  } finally {
    await pendingView.unmount();
  }

  // ChatHistoryCard stays a plain button preview, while ChatHistoryViewer text items linkify
  const history = {
    title: "Chat History",
    truncated: false,
    items: [
      {
        id: "item-1",
        kind: "text",
        senderName: "Mei",
        sentAt: "2026-12-26T10:00:00Z",
        text: "Check https://example.com/forwarded。",
      },
    ],
  };
  const cardView = await render(createElement(ChatHistoryCard, { message: baseMsg, history, connection }));
  try {
    assert.equal(findByTag(cardView.container, "a").length, 0, "history card preview must not render nested anchors inside button");
  } finally {
    await cardView.unmount();
  }
  const viewerView = await render(createElement(ChatHistoryViewer, { message: baseMsg, history, connection, close: () => {} }));
  try {
    // Dialog renders via portal into document.body.
    const links = findByTag(viewerView.container.ownerDocument.body, "a");
    assert.equal(links.length, 1);
    assert.equal(links[0].getAttribute("href"), "https://example.com/forwarded");
    assert.equal(textOf(links[0]), "https://example.com/forwarded");
  } finally {
    await viewerView.unmount();
  }

  // MessageTranslationPanel and VoiceTranscriptPanel use MessageText
  const translatedMsg = {
    ...baseMsg,
    translation: { status: "done", to: "en", text: "See https://example.com/translated today" },
  };
  const translationView = await render(createElement(MessageTranslationPanel, { message: translatedMsg, connection }));
  try {
    const links = findByTag(translationView.container, "a");
    assert.equal(links.length, 1);
    assert.equal(links[0].getAttribute("href"), "https://example.com/translated");
  } finally {
    await translationView.unmount();
  }

  const voiceMsg = {
    ...baseMsg,
    id: "m-voice",
    type: WECHAT_MESSAGE_TYPE.VOICE,
    body: "",
    transcript: { status: "done", text: "Check www.example.com/voice [Smile]" },
  };
  const voiceView = await render(createElement(VoiceTranscriptPanel, { message: voiceMsg, connection }));
  try {
    const links = findByTag(voiceView.container, "a");
    assert.equal(links.length, 1);
    assert.equal(links[0].getAttribute("href"), "https://www.example.com/voice");
    assert.equal(textOf(findByTag(voiceView.container, "p")[0]), "Check www.example.com/voice [Smile]");
  } finally {
    await voiceView.unmount();
  }
});

test("message-text.css maintains contrast, visited, wrapping, and focus-visible invariants", () => {
  const css = readFileSync(new URL("../src/message-text.css", import.meta.url), "utf8");
  assert.match(css, /\.message-inline-link,\s*\.message-inline-link:visited\b/);
  assert.match(css, /\.own \.bubble \.message-inline-link,\s*\.own \.bubble \.message-inline-link:visited\b/);
  assert.match(css, /a\.message-inline-link:focus-visible\s*\{[^}]*--accent-ink/);
  assert.match(css, /overflow-wrap:\s*anywhere/);
  assert.match(css, /text-decoration:\s*underline/);
});
