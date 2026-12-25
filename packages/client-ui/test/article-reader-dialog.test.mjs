import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { NativeApiError } from "@agent-wechat/shared";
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

const { ArticleReaderDialog } = await import("../src/article-reader.tsx");

function walk(node, visit) {
  visit(node);
  for (const child of node.childNodes ?? []) walk(child, visit);
}

function textContent(node) {
  if (node.nodeType === 3) return node.nodeValue ?? "";
  if (node.childNodes?.length) return node.childNodes.map(textContent).join("");
  return typeof node._text === "string" ? node._text : "";
}

function findAll(root, predicate) {
  const out = [];
  walk(root, (node) => {
    if (predicate(node)) out.push(node);
  });
  return out;
}

function clickNode(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  assert.ok(key, "expected React props on button");
  node[key].onClick?.({ preventDefault() {}, stopPropagation() {}, currentTarget: node, target: node });
}

test("ArticleReaderDialog shows blocked-page notice with primary Open original action and no Try again button", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  let readCalls = 0;
  const blockedConnection = {
    session: {
      client: {
        async messageArticle() {
          readCalls += 1;
          throw new NativeApiError(502, "article_blocked", false);
        },
      },
    },
  };

  try {
    // 1) Blocked article with a valid original URL promotes Open original and hides Try again.
    await act(async () => {
      root.render(
        createElement(ArticleReaderDialog, {
          key: "blocked-url",
          source: { kind: "message", accountId: "alex", messageId: "m-blocked-1" },
          fallbackTitle: "Summer timetable changes",
          fallbackUrl: "http://mp.weixin.qq.com/s/simulator-blocked",
          connection: blockedConnection,
          close: () => {},
        }),
      );
      await new Promise((r) => setImmediate(r));
    });

    assert.equal(readCalls, 1);
    const alert = findAll(doc.body, (n) => n.getAttribute?.("role") === "alert")[0];
    assert.ok(alert, "expected alert status");
    assert.match(textContent(alert), /WeChat blocked this article from being read here\./);
    assert.doesNotMatch(textContent(alert), /browser/i);
    const primaryOpen = findAll(alert, (n) => n.tagName === "A" && (n.getAttribute?.("class") ?? "").includes("article-open-primary"));
    assert.equal(primaryOpen.length, 1);
    assert.equal(findAll(doc.body, (n) => n.tagName === "A" && textContent(n).includes("Open original")).length, 1);
    assert.equal(primaryOpen[0].getAttribute("href"), "http://mp.weixin.qq.com/s/simulator-blocked");
    assert.equal(primaryOpen[0].getAttribute("target"), "_blank");
    assert.equal(primaryOpen[0].getAttribute("rel"), "noopener noreferrer");
    assert.equal(findAll(alert, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "Try again").length, 0);

    // 2) Blocked article without a valid original URL avoids promising a browser link and still hides Try again.
    await act(async () => {
      root.render(
        createElement(ArticleReaderDialog, {
          key: "blocked-no-url",
          source: { kind: "message", accountId: "alex", messageId: "m-blocked-no-url" },
          fallbackTitle: "Blocked notice",
          fallbackUrl: null,
          connection: blockedConnection,
          close: () => {},
        }),
      );
      await new Promise((r) => setImmediate(r));
    });
    const noUrlAlert = findAll(doc.body, (n) => n.getAttribute?.("role") === "alert")[0];
    assert.ok(noUrlAlert);
    assert.match(textContent(noUrlAlert), /WeChat blocked this article from being read here\./);
    assert.doesNotMatch(textContent(noUrlAlert), /browser/i);
    assert.equal(findAll(noUrlAlert, (n) => n.tagName === "A").length, 0);
    assert.equal(findAll(noUrlAlert, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "Try again").length, 0);

    // 3) Non-blocked upstream refusal keeps Try again and retries on click.
    let refusedCalls = 0;
    const refusedConnection = {
      session: {
        client: {
          async messageArticle() {
            refusedCalls += 1;
            if (refusedCalls === 1) throw new NativeApiError(502, "article_upstream_rejected", false);
            return {
              url: "http://mp.weixin.qq.com/s/simulator-refused",
              title: "Recovered article",
              markdown: "Body after retry",
            };
          },
        },
      },
    };
    await act(async () => {
      root.render(
        createElement(ArticleReaderDialog, {
          key: "refused",
          source: { kind: "message", accountId: "alex", messageId: "m-refused" },
          fallbackTitle: "Members-only trail notes",
          fallbackUrl: "http://mp.weixin.qq.com/s/simulator-refused",
          connection: refusedConnection,
          close: () => {},
        }),
      );
      await new Promise((r) => setImmediate(r));
    });
    const refusedAlert = findAll(doc.body, (n) => n.getAttribute?.("role") === "alert")[0];
    assert.ok(refusedAlert);
    assert.match(textContent(refusedAlert), /WeChat didn’t open this article for this account\./);
    const retryBtn = findAll(refusedAlert, (n) => n.tagName === "BUTTON" && textContent(n).trim() === "Try again")[0];
    assert.ok(retryBtn, "expected Try again button for refused article");
    assert.equal(findAll(refusedAlert, (n) => n.tagName === "A" && (n.getAttribute?.("class") ?? "").includes("article-open-primary")).length, 0);

    await act(async () => {
      clickNode(retryBtn);
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(refusedCalls, 2);
    assert.match(textContent(doc.body), /Body after retry/);
  } finally {
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});
