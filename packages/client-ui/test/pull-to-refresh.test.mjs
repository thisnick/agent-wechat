import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { MomentNoticesController } from "../src/moments/moment-notices-store.ts";
import {
  IDLE_PULL_GESTURE,
  PULL_MAX_PX,
  PULL_THRESHOLD_PX,
  dampedPullDistance,
  finishPullGesture,
  mergeRefreshedPage,
  movePullGesture,
  pullProgress,
  startPullGesture,
} from "../src/pull-to-refresh-state.ts";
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

const { PullToRefreshIndicator, usePullToRefresh } = await import("../src/pull-to-refresh.tsx");

function PullHarness({ error = null, refreshing = false, onRefresh, onRetry, onAttach }) {
  const ref = useRef(null);
  const pull = usePullToRefresh({
    containerRef: ref,
    refreshing,
    onRefresh,
  });
  return createElement(
    "div",
    {
      ref(node) {
        if (node) onAttach(node);
        ref.current = node;
      },
      className: "pull-to-refresh-container",
    },
    createElement(PullToRefreshIndicator, {
      pullDistance: pull.pullDistance,
      phase: pull.phase,
      refreshing: pull.refreshing,
      error,
      onRetry,
      retryLabel: "Retry",
    }),
  );
}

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

test("dampedPullDistance and pullProgress enforce deadzone, threshold, and cap", () => {
  assert.equal(dampedPullDistance(-10), 0);
  assert.equal(dampedPullDistance(8), 0);
  assert.ok(dampedPullDistance(40) > 0 && dampedPullDistance(40) < PULL_THRESHOLD_PX);
  assert.ok(dampedPullDistance(130) >= PULL_THRESHOLD_PX);
  assert.ok(dampedPullDistance(5000) <= PULL_MAX_PX);
  assert.equal(pullProgress(0), 0);
  assert.equal(pullProgress(PULL_THRESHOLD_PX), 1);
  assert.equal(pullProgress(PULL_MAX_PX), 1);
});

test("pull gesture state machine requires scrollTop <= 0, rejects horizontal swipes, and triggers only past threshold", () => {
  // Refuses to start when scrolled down, already refreshing, or disabled.
  assert.deepEqual(startPullGesture({ touchId: 1, clientX: 50, clientY: 100, scrollTop: 5, refreshing: false, disabled: false }), IDLE_PULL_GESTURE);
  assert.deepEqual(startPullGesture({ touchId: 1, clientX: 50, clientY: 100, scrollTop: 0, refreshing: true, disabled: false }), IDLE_PULL_GESTURE);
  assert.deepEqual(startPullGesture({ touchId: 1, clientX: 50, clientY: 100, scrollTop: 0, refreshing: false, disabled: true }), IDLE_PULL_GESTURE);

  // Horizontal swipe cancels gesture without preventing default.
  const started = startPullGesture({ touchId: 1, clientX: 50, clientY: 100, scrollTop: 0, refreshing: false, disabled: false });
  assert.equal(started.phase, "tracking");
  const horiz = movePullGesture(started, { touchId: 1, clientX: 90, clientY: 112, scrollTop: 0 });
  assert.equal(horiz.next.phase, "idle");
  assert.equal(horiz.shouldPreventDefault, false);

  // Partial downward pull does not trigger refresh on release.
  const partial = movePullGesture(started, { touchId: 1, clientX: 52, clientY: 150, scrollTop: 0 });
  assert.equal(partial.next.phase, "pulling");
  assert.equal(partial.shouldPreventDefault, true);
  assert.deepEqual(finishPullGesture(partial.next), { next: IDLE_PULL_GESTURE, shouldRefresh: false });

  // Pull past threshold enters ready and triggers refresh on release (unless cancelled).
  const ready = movePullGesture(partial.next, { touchId: 1, clientX: 52, clientY: 240, scrollTop: 0 });
  assert.equal(ready.next.phase, "ready");
  assert.equal(ready.shouldPreventDefault, true);
  assert.deepEqual(finishPullGesture(ready.next, true), { next: IDLE_PULL_GESTURE, shouldRefresh: false });
  assert.deepEqual(finishPullGesture(ready.next, false), { next: IDLE_PULL_GESTURE, shouldRefresh: true });
});

test("mergeRefreshedPage prepends new items, removes head deletions, preserves pages 2+, and respects incomingNext === null", () => {
  const id = (x) => x.id;
  // Two pages already loaded: [A, B, C] (page 1) + [D, E] (page 2), next = "c2".
  const existing = [
    { id: "A", v: 1 },
    { id: "B", v: 1 },
    { id: "C", v: 1 },
    { id: "D", v: 1 },
    { id: "E", v: 1 },
  ];
  // Refresh returns Z (new), A (updated), C (B deleted on page 1), with incomingNext = "c1".
  const incoming = [
    { id: "Z", v: 2 },
    { id: "A", v: 2 },
    { id: "C", v: 2 },
  ];
  const merged = mergeRefreshedPage(existing, incoming, id, "c2", "c1");
  assert.deepEqual(
    merged.items.map((x) => `${x.id}:${x.v}`),
    ["Z:2", "A:2", "C:2", "D:1", "E:1"],
  );
  assert.equal(merged.next, "c2");

  // Completely disjoint fresh page 1 (>1 page of new items arrived) replaces the list
  // and keeps incomingNext so intermediate items between incoming and old head stay reachable.
  const disjoint = mergeRefreshedPage(
    existing,
    [
      { id: "X", v: 3 },
      { id: "Y", v: 3 },
    ],
    id,
    "c2",
    "c1",
  );
  assert.deepEqual(
    disjoint.items.map((x) => x.id),
    ["X", "Y"],
  );
  assert.equal(disjoint.next, "c1");

  // When incomingNext is null, server confirmed the entire list fits on page 1.
  const shrunk = mergeRefreshedPage(existing, [{ id: "A", v: 2 }], id, "c2", null);
  assert.deepEqual(
    shrunk.items.map((x) => x.id),
    ["A"],
  );
  assert.equal(shrunk.next, null);
});

test("MomentNoticesController refresh preserves already-loaded older pages and enforces single-flight", async () => {
  let firstPageFetches = 0;
  let releaseSecondRefresh;
  const controller = new MomentNoticesController({
    account: "acc1",
    autoStart: false,
    onEvent: () => () => {},
    onEventGap: () => () => {},
    client: {
      async momentNotices(_account, params) {
        if (params?.unread) return { items: [], next: null };
        if (params?.before === "n2") {
          return {
            items: [{ id: "n1", momentId: "m1", kind: "like", from: "u1", fromName: "A", text: "", at: 100, unread: false }],
            next: "n1",
          };
        }
        firstPageFetches += 1;
        if (firstPageFetches === 1) {
          return {
            items: [
              { id: "n3", momentId: "m3", kind: "like", from: "u3", fromName: "C", text: "", at: 300, unread: false },
              { id: "n2", momentId: "m2", kind: "like", from: "u2", fromName: "B", text: "", at: 200, unread: false },
            ],
            next: "n2",
          };
        }
        await new Promise((resolve) => {
          releaseSecondRefresh = resolve;
        });
        return {
          items: [
            { id: "n4", momentId: "m4", kind: "comment", from: "u4", fromName: "D", text: "New!", at: 400, unread: true },
            { id: "n3", momentId: "m3", kind: "like", from: "u3", fromName: "C", text: "", at: 300, unread: false },
          ],
          next: "n3",
        };
      },
      async markMomentNoticesRead() {
        return { markedRead: 0, remoteSynced: true, upTo: null };
      },
    },
  });

  await controller.loadList("all");
  await controller.loadMore();
  assert.deepEqual(
    controller.snapshot().items.map((x) => x.id),
    ["n3", "n2", "n1"],
  );
  assert.equal(controller.snapshot().next, "n1");

  // Trigger two refreshes concurrently: only one list fetch runs (single-flight).
  const firstRefresh = controller.refresh();
  const secondRefresh = controller.refresh();
  assert.equal(firstPageFetches, 2);
  releaseSecondRefresh();
  await Promise.all([firstRefresh, secondRefresh]);

  // New notice n4 prepended; page 2 notice n1 and its next cursor are preserved!
  assert.deepEqual(
    controller.snapshot().items.map((x) => x.id),
    ["n4", "n3", "n2", "n1"],
  );
  assert.equal(controller.snapshot().next, "n1");
  controller.close();
});

function ConditionalPullHarness({ show, onRefresh, onAttach }) {
  const [node, setNode] = useState(null);
  const pull = usePullToRefresh({
    container: node,
    refreshing: false,
    onRefresh,
  });
  if (!show) return createElement("div", { className: "other-section" });
  return createElement(
    "div",
    {
      ref(el) {
        if (el) onAttach(el);
        setNode(el);
      },
      className: "pull-to-refresh-container",
    },
    createElement(PullToRefreshIndicator, {
      pullDistance: pull.pullDistance,
      phase: pull.phase,
      refreshing: pull.refreshing,
    }),
  );
}

test("usePullToRefresh fires once on touch pull past threshold and PullToRefreshIndicator renders retry on error", async () => {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }

  const listeners = new Map();
  let scrollTop = 0;
  let refreshCount = 0;
  let releaseRefresh = null;

  const handleRefresh = () => {
    refreshCount += 1;
    return new Promise((resolve) => {
      releaseRefresh = resolve;
    });
  };
  const handleRetry = () => {
    refreshCount += 1;
  };
  const handleAttach = (node) => {
    Object.defineProperty(node, "scrollTop", {
      configurable: true,
      get: () => scrollTop,
      set: (value) => {
        scrollTop = value;
      },
    });
    node.addEventListener = (type, fn) => listeners.set(type, fn);
    node.removeEventListener = (type) => listeners.delete(type);
  };

  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);

  await act(async () => {
    root.render(createElement(PullHarness, { onRefresh: handleRefresh, onRetry: handleRetry, onAttach: handleAttach }));
  });

  // Pull past threshold from scrollTop === 0 triggers one refresh.
  let prevented = false;
  await act(async () => {
    listeners.get("touchstart")({ touches: [{ identifier: 7, clientX: 40, clientY: 100 }], target: host });
    listeners.get("touchmove")({
      touches: [{ identifier: 7, clientX: 40, clientY: 250 }],
      cancelable: true,
      preventDefault() {
        prevented = true;
      },
    });
  });
  assert.equal(prevented, true);
  assert.equal(findByClass(host, "is-ready").length, 1);

  await act(async () => {
    listeners.get("touchend")({});
  });
  assert.equal(refreshCount, 1);
  assert.equal(findByClass(host, "is-refreshing").length, 1);

  // Second pull while refresh is still in flight is ignored.
  await act(async () => {
    listeners.get("touchstart")({ touches: [{ identifier: 8, clientX: 40, clientY: 100 }], target: host });
    listeners.get("touchmove")({ touches: [{ identifier: 8, clientX: 40, clientY: 260 }], cancelable: true, preventDefault() {} });
    listeners.get("touchend")({});
  });
  assert.equal(refreshCount, 1);

  await act(async () => {
    releaseRefresh();
    await Promise.resolve();
  });

  // Render error state with Retry button.
  await act(async () => {
    root.render(createElement(PullHarness, { error: "Refresh failed", onRefresh: handleRefresh, onRetry: handleRetry, onAttach: handleAttach }));
  });
  assert.equal(findByClass(host, "pull-to-refresh-error").length, 1);
  assert.equal(findByClass(host, "infinite-scroll-retry").length, 1);

  await act(async () => {
    root.unmount();
  });
  doc.body.removeChild(host);
});

test("usePullToRefresh reattaches listeners when container mounts conditionally and recovers from throwing onRefresh", async () => {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const listeners = new Map();
  let refreshCalls = 0;
  const handleRefresh = () => {
    refreshCalls += 1;
    if (refreshCalls === 1) throw new Error("sync boom");
    return Promise.reject(new Error("async boom"));
  };
  const handleAttach = (el) => {
    Object.defineProperty(el, "scrollTop", { configurable: true, value: 0 });
    el.addEventListener = (type, fn) => listeners.set(type, fn);
    el.removeEventListener = (type) => listeners.delete(type);
  };

  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);

  // Start unmounted (e.g. Contacts section active), then mount container (switch to Chats).
  await act(async () => {
    root.render(createElement(ConditionalPullHarness, { show: false, onRefresh: handleRefresh, onAttach: handleAttach }));
  });
  assert.equal(listeners.size, 0);

  await act(async () => {
    root.render(createElement(ConditionalPullHarness, { show: true, onRefresh: handleRefresh, onAttach: handleAttach }));
  });
  assert.equal(typeof listeners.get("touchstart"), "function");

  // First pull throws synchronously — should NOT wedge refreshing/inFlight.
  await act(async () => {
    listeners.get("touchstart")({ touches: [{ identifier: 1, clientX: 20, clientY: 100 }], target: host });
    listeners.get("touchmove")({ touches: [{ identifier: 1, clientX: 20, clientY: 260 }], cancelable: true, preventDefault() {} });
    listeners.get("touchend")({});
    await Promise.resolve();
  });
  assert.equal(refreshCalls, 1);
  assert.equal(findByClass(host, "is-refreshing").length, 0);

  // Second pull rejects asynchronously — should ALSO settle cleanly without wedging.
  await act(async () => {
    listeners.get("touchstart")({ touches: [{ identifier: 2, clientX: 20, clientY: 100 }], target: host });
    listeners.get("touchmove")({ touches: [{ identifier: 2, clientX: 20, clientY: 260 }], cancelable: true, preventDefault() {} });
    listeners.get("touchend")({});
    await Promise.resolve();
    await Promise.resolve();
  });
  assert.equal(refreshCalls, 2);
  assert.equal(findByClass(host, "is-refreshing").length, 0);

  await act(async () => {
    root.unmount();
  });
  doc.body.removeChild(host);
});
