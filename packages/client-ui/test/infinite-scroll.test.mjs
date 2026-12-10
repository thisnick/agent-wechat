import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { nextCursorGuard, shouldTriggerInfiniteLoad } from "../src/infinite-scroll-state.ts";
import { MomentNoticesController } from "../src/moments/moment-notices-store.ts";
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

function walkNodes(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) walkNodes(child, predicate, out);
  return out;
}

function findByClass(root, className) {
  return walkNodes(root, (node) => {
    const cls = node.getAttribute?.("class") ?? node.className ?? "";
    return cls.split(/\s+/).includes(className);
  });
}

function clickNode(node) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const onClick = propsKey ? node[propsKey]?.onClick : undefined;
  assert.equal(typeof onClick, "function", "expected React onClick handler on node");
  onClick({
    type: "click",
    target: node,
    currentTarget: node,
    preventDefault() {},
    stopPropagation() {},
  });
}

test("shouldTriggerInfiniteLoad enforces single-flight, error pause, and cursor deduplication", () => {
  const base = {
    hasMore: true,
    cursor: "cursor-2",
    loading: false,
    error: null,
    intersecting: true,
    inFlight: false,
    lastAutoCursor: null,
  };
  assert.equal(shouldTriggerInfiniteLoad(base), true);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, hasMore: false }), false);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, cursor: null }), false);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, cursor: "" }), false);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, loading: true }), false);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, inFlight: true }), false);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, error: "Temporary network error" }), false);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, intersecting: false }), false);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, lastAutoCursor: "cursor-2" }), false);
  assert.equal(shouldTriggerInfiniteLoad({ ...base, lastAutoCursor: "cursor-1" }), true);
});

test("nextCursorGuard stops pagination if server repeats the current cursor", () => {
  assert.equal(nextCursorGuard("c1", "c2"), "c2");
  assert.equal(nextCursorGuard("c1", "c1"), null);
  assert.equal(nextCursorGuard("c1", null), null);
  assert.equal(nextCursorGuard("c1", undefined), null);
  assert.equal(nextCursorGuard(null, "c1"), "c1");
});

test("MomentNoticesController isolates loadMoreError from initial error and clears on retry", async () => {
  let pageCalls = 0;
  let failSecondPage = true;
  const controller = new MomentNoticesController({
    account: "acc1",
    autoStart: false,
    onEvent: () => () => {},
    onEventGap: () => () => {},
    client: {
      async momentNotices(_account, params) {
        pageCalls += 1;
        if (!params?.before) {
          return {
            items: [{ id: "n1", momentId: "m1", kind: "like", from: "u1", fromName: "A", text: "", at: 100, unread: true }],
            next: "n1",
          };
        }
        if (failSecondPage) {
          throw new Error("Upstream busy");
        }
        return {
          items: [{ id: "n0", momentId: "m0", kind: "like", from: "u2", fromName: "B", text: "", at: 90, unread: false }],
          next: null,
        };
      },
      async markMomentNoticesRead() {
        return { markedRead: 0, remoteSynced: true, upTo: null };
      },
    },
  });

  await controller.loadList("all");
  assert.equal(controller.snapshot().items.length, 1);
  assert.equal(controller.snapshot().next, "n1");
  assert.equal(controller.snapshot().loadMoreError, "");

  await controller.loadMore();
  assert.equal(controller.snapshot().error, "");
  assert.ok(controller.snapshot().loadMoreError.length > 0);
  assert.equal(controller.snapshot().next, "n1");

  failSecondPage = false;
  await controller.loadMore();
  assert.equal(controller.snapshot().loadMoreError, "");
  assert.equal(controller.snapshot().next, null);
  assert.deepEqual(
    controller.snapshot().items.map((item) => item.id),
    ["n1", "n0"],
  );
  assert.equal(pageCalls, 3);
  controller.stop();
});

test("InfiniteScrollSentinel triggers once on intersection, renders loading row, and retries inline on error", async () => {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const originalIO = globalThis.IntersectionObserver;
  const originalGetComputedStyle = globalThis.window.getComputedStyle;
  let ioCallback = null;
  globalThis.window.getComputedStyle = () => ({ overflowY: "visible" });
  globalThis.IntersectionObserver = class FakeIntersectionObserver {
    constructor(cb) {
      ioCallback = cb;
    }
    observe() {}
    disconnect() {}
  };

  try {
    const { InfiniteScrollSentinel } = await import("../src/infinite-scroll.tsx");
    const container = doc.createElement("div");
    doc.body.appendChild(container);
    const root = createRoot(container);

    let loads = 0;
    const onLoadMore = async () => {
      loads += 1;
    };

    // 1. No next cursor -> renders nothing.
    await act(async () => {
      root.render(createElement(InfiniteScrollSentinel, { hasMore: false, cursor: null, loading: false, onLoadMore }));
    });
    assert.equal(findByClass(container, "infinite-scroll-sentinel").length, 0);

    // 2. Has cursor -> intersecting triggers exactly once for that cursor.
    await act(async () => {
      root.render(createElement(InfiniteScrollSentinel, { hasMore: true, cursor: "p2", loading: false, onLoadMore }));
    });
    assert.equal(typeof ioCallback, "function");
    await act(async () => {
      ioCallback([{ isIntersecting: true }]);
      ioCallback([{ isIntersecting: true }]);
    });
    assert.equal(loads, 1);

    // 3. Loading state renders compact spinner row with role="status".
    await act(async () => {
      root.render(createElement(InfiniteScrollSentinel, { hasMore: true, cursor: "p2", loading: true, onLoadMore }));
    });
    assert.equal(findByClass(container, "infinite-scroll-spinner").length, 1);

    // 4. Error state pauses auto-trigger and exposes inline Retry button.
    await act(async () => {
      root.render(createElement(InfiniteScrollSentinel, { hasMore: true, cursor: "p2", loading: false, error: "Network offline", onLoadMore }));
    });
    await act(async () => {
      ioCallback([{ isIntersecting: true }]);
    });
    assert.equal(loads, 1);
    const retryButtons = findByClass(container, "infinite-scroll-retry");
    assert.equal(retryButtons.length, 1);
    await act(async () => {
      clickNode(retryButtons[0]);
    });
    assert.equal(loads, 2);

    await act(async () => {
      root.unmount();
    });
    doc.body.removeChild(container);
  } finally {
    globalThis.IntersectionObserver = originalIO;
    globalThis.window.getComputedStyle = originalGetComputedStyle;
  }
});
