import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement, createRef } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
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

const HERE = dirname(fileURLToPath(import.meta.url));
const SRC_ROOT = resolve(HERE, "../src");
const { HorizontalScroller } = await import("../src/primitives/horizontal-scroller.tsx");

function getClassTokens(node) {
  return String(node?.className ?? node?.getAttribute?.("class") ?? "")
    .split(/\s+/)
    .filter(Boolean);
}

function hasClass(node, className) {
  return getClassTokens(node).includes(className);
}

function walkNodes(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) {
    walkNodes(child, predicate, out);
  }
  return out;
}

function invokeReactProp(node, propName, event = {}) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const handler = propsKey ? node[propsKey]?.[propName] : undefined;
  assert.equal(typeof handler, "function", `expected React ${propName} handler on node`);
  handler({
    target: node,
    currentTarget: node,
    preventDefault() {},
    stopPropagation() {},
    ...event,
  });
}

function setupEnvironment({ reducedMotion = false } = {}) {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const prevResizeObserver = globalThis.ResizeObserver;
  const prevMatchMedia = globalThis.window.matchMedia;
  const observers = [];

  class FakeResizeObserver {
    constructor(callback) {
      this.callback = callback;
      this.observed = new Set();
      this.disconnected = false;
      observers.push(this);
    }
    observe(target) {
      this.observed.add(target);
    }
    unobserve(target) {
      this.observed.delete(target);
    }
    disconnect() {
      this.disconnected = true;
      this.observed.clear();
    }
    trigger() {
      if (!this.disconnected) {
        this.callback([], this);
      }
    }
  }

  let isReducedMotion = reducedMotion;
  globalThis.ResizeObserver = FakeResizeObserver;
  globalThis.window.matchMedia = (query) => ({
    matches: query === "(prefers-reduced-motion: reduce)" ? isReducedMotion : false,
    media: query,
    addEventListener() {},
    removeEventListener() {},
  });

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  return {
    container,
    observers,
    setReducedMotion(value) {
      isReducedMotion = value;
    },
    async render(element) {
      await act(async () => {
        root.render(element);
      });
    },
    async triggerResize() {
      await act(async () => {
        for (const observer of [...observers]) {
          observer.trigger();
        }
      });
    },
    async cleanup() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
      globalThis.ResizeObserver = prevResizeObserver;
      globalThis.window.matchMedia = prevMatchMedia;
    },
  };
}

test("HorizontalScroller tracks overflow, edges, disabled states, ref forwarding, and pull-to-refresh classes", async () => {
  const env = setupEnvironment();
  const scrollerRef = createRef();

  try {
    await env.render(
      createElement(
        HorizontalScroller,
        {
          className: "filter-track",
          scrollerClassName: "custom-viewport",
          contentClassName: "custom-row",
          scrollLeftLabel: "Scroll filters left",
          scrollRightLabel: "Scroll filters right",
          scrollerRef,
        },
        createElement("button", { type: "button", className: "filter-chip" }, "Notes"),
        createElement("button", { type: "button", className: "filter-chip" }, "Photos"),
      ),
    );

    const [track] = walkNodes(env.container, (node) => hasClass(node, "ui-horizontal-scroller"));
    const [viewport] = walkNodes(env.container, (node) => hasClass(node, "ui-horizontal-scroller-viewport"));
    const [content] = walkNodes(env.container, (node) => hasClass(node, "ui-horizontal-scroller-content"));

    assert.ok(track, "renders .ui-horizontal-scroller track");
    assert.ok(hasClass(track, "filter-track"), "forwards className to outer track");
    assert.ok(viewport, "renders .ui-horizontal-scroller-viewport");
    assert.ok(hasClass(viewport, "filter-scroller"), "preserves .filter-scroller hook for pull-to-refresh");
    assert.ok(hasClass(viewport, "custom-viewport"), "forwards scrollerClassName to viewport");
    assert.equal(scrollerRef.current, viewport, "forwards scrollerRef to scroll viewport");
    assert.ok(content, "renders .ui-horizontal-scroller-content");
    assert.ok(hasClass(content, "custom-row"), "forwards contentClassName to content row");

    // Initially no overflow: buttons hidden and both edge attributes false.
    assert.equal(walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-btn")).length, 0);
    assert.equal(viewport.getAttribute("data-can-scroll-left"), "false");
    assert.equal(viewport.getAttribute("data-can-scroll-right"), "false");
    assert.equal(env.observers.length, 1);
    assert.equal(env.observers[0].observed.size, 3, "observes track, viewport, and content");

    // Simulate horizontal overflow at left edge.
    track.clientWidth = 200;
    content.offsetWidth = 420;
    viewport.clientWidth = 166;
    viewport.scrollWidth = 420;
    viewport.scrollLeft = 0;
    await env.triggerResize();

    const scrollBtns = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-btn"));
    assert.equal(scrollBtns.length, 2, "renders left and right scroll buttons when overflowing");
    const [leftBtn, rightBtn] = scrollBtns;
    assert.equal(leftBtn.getAttribute("type"), "button");
    assert.equal(rightBtn.getAttribute("type"), "button");
    assert.equal(leftBtn.getAttribute("aria-label"), "Scroll filters left");
    assert.equal(rightBtn.getAttribute("aria-label"), "Scroll filters right");
    assert.ok(hasClass(leftBtn, "previous"));
    assert.equal(hasClass(rightBtn, "previous"), false);
    assert.notEqual(leftBtn.getAttribute("disabled"), null, "left button disabled at left edge");
    assert.equal(rightBtn.getAttribute("disabled"), null, "right button enabled at left edge");
    for (const btn of scrollBtns) {
      const [svg] = walkNodes(btn, (n) => n.tagName === "SVG");
      assert.ok(svg, "scroll button renders an SVG icon");
      assert.ok(hasClass(svg, "icon"), "chevron SVG carries .icon class");
      assert.equal(svg.getAttribute("aria-hidden"), "true", "chevron SVG is aria-hidden");
    }
    assert.equal(viewport.getAttribute("data-can-scroll-left"), "false");
    assert.equal(viewport.getAttribute("data-can-scroll-right"), "true");

    // Scroll to middle: both edges active and both buttons enabled.
    viewport.scrollLeft = 100;
    await act(async () => {
      invokeReactProp(viewport, "onScroll");
    });
    assert.equal(viewport.getAttribute("data-can-scroll-left"), "true");
    assert.equal(viewport.getAttribute("data-can-scroll-right"), "true");
    assert.equal(leftBtn.getAttribute("disabled"), null);
    assert.equal(rightBtn.getAttribute("disabled"), null);

    // Scroll to right edge: right button disabled, left button enabled.
    viewport.scrollLeft = 254;
    await act(async () => {
      invokeReactProp(viewport, "onScroll");
    });
    assert.equal(viewport.getAttribute("data-can-scroll-left"), "true");
    assert.equal(viewport.getAttribute("data-can-scroll-right"), "false");
    assert.equal(leftBtn.getAttribute("disabled"), null);
    assert.notEqual(rightBtn.getAttribute("disabled"), null);

    // Widen track past content width while viewport is still narrower due to mounted buttons (scrollWidth=420 > clientWidth=406).
    // Overflow must clear immediately without latching, then post-unmount viewport resize clears edges.
    track.clientWidth = 440;
    viewport.clientWidth = 406;
    viewport.scrollWidth = 420;
    viewport.scrollLeft = 0;
    await env.triggerResize();
    assert.equal(walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-btn")).length, 0);

    viewport.clientWidth = 440;
    viewport.scrollWidth = 440;
    await env.triggerResize();
    assert.equal(viewport.getAttribute("data-can-scroll-left"), "false");
    assert.equal(viewport.getAttribute("data-can-scroll-right"), "false");
  } finally {
    await env.cleanup();
  }
  assert.equal(env.observers[0].disconnected, true, "disconnects ResizeObserver on unmount");
  assert.equal(scrollerRef.current, null, "clears scrollerRef on unmount");
});

test("HorizontalScroller scrolls by viewport width, fixed/proportional scrollStep, and respects prefers-reduced-motion", async () => {
  const env = setupEnvironment({ reducedMotion: false });
  const calls = [];
  let viewportNode = null;

  try {
    await env.render(
      createElement(
        HorizontalScroller,
        {
          scrollLeftLabel: "Left",
          scrollRightLabel: "Right",
          scrollerRef: (node) => {
            viewportNode = node;
          },
        },
        createElement("span", null, "Items"),
      ),
    );

    assert.ok(viewportNode, "callback scrollerRef receives viewport node");
    const [track] = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller"));
    const [content] = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-content"));
    track.clientWidth = 220;
    content.offsetWidth = 600;
    viewportNode.clientWidth = 186;
    viewportNode.scrollWidth = 600;
    viewportNode.scrollLeft = 90;
    viewportNode.scrollBy = (options) => {
      calls.push(options);
    };
    await env.triggerResize();

    let [leftBtn, rightBtn] = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-btn"));
    await act(async () => {
      invokeReactProp(rightBtn, "onClick");
      invokeReactProp(leftBtn, "onClick");
    });
    assert.deepEqual(calls, [
      { left: 186, behavior: "smooth" },
      { left: -186, behavior: "smooth" },
    ]);

    // Fixed numeric scrollStep + prefers-reduced-motion: reduce -> behavior: "auto".
    calls.length = 0;
    env.setReducedMotion(true);
    await env.render(
      createElement(
        HorizontalScroller,
        {
          scrollLeftLabel: "Left",
          scrollRightLabel: "Right",
          scrollStep: 140,
          scrollerRef: (node) => {
            viewportNode = node;
          },
        },
        createElement("span", null, "Items"),
      ),
    );
    [leftBtn, rightBtn] = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-btn"));
    await act(async () => {
      invokeReactProp(rightBtn, "onClick");
      invokeReactProp(leftBtn, "onClick");
    });
    assert.deepEqual(calls, [
      { left: 140, behavior: "auto" },
      { left: -140, behavior: "auto" },
    ]);

    // Proportional step callback (used by Favorites sidebar).
    calls.length = 0;
    env.setReducedMotion(false);
    await env.render(
      createElement(
        HorizontalScroller,
        {
          scrollLeftLabel: "Left",
          scrollRightLabel: "Right",
          scrollStep: (width) => Math.max(120, width * 0.75),
          scrollerRef: (node) => {
            viewportNode = node;
          },
        },
        createElement("span", null, "Items"),
      ),
    );
    [leftBtn, rightBtn] = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-btn"));
    await act(async () => {
      invokeReactProp(rightBtn, "onClick");
    });
    assert.deepEqual(calls, [{ left: 186 * 0.75, behavior: "smooth" }]);
  } finally {
    await env.cleanup();
  }
});

test("HorizontalScroller re-measures overflow and edges when contentKey changes", async () => {
  const env = setupEnvironment();

  try {
    await env.render(
      createElement(
        HorizontalScroller,
        {
          scrollLeftLabel: "Left",
          scrollRightLabel: "Right",
          contentKey: 1,
        },
        createElement("span", null, "One"),
      ),
    );
    const [track] = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller"));
    const [viewport] = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-viewport"));
    const [content] = walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-content"));

    assert.equal(walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-btn")).length, 0);

    // Update layout dimensions and bump contentKey without triggering ResizeObserver.
    track.clientWidth = 200;
    content.offsetWidth = 350;
    viewport.clientWidth = 200;
    viewport.scrollWidth = 350;
    viewport.scrollLeft = 0;

    await env.render(
      createElement(
        HorizontalScroller,
        {
          scrollLeftLabel: "Left",
          scrollRightLabel: "Right",
          contentKey: 2,
        },
        createElement("span", null, "One"),
        createElement("span", null, "Two"),
      ),
    );

    assert.equal(walkNodes(env.container, (n) => hasClass(n, "ui-horizontal-scroller-btn")).length, 2);
    assert.equal(viewport.getAttribute("data-can-scroll-right"), "true");
  } finally {
    await env.cleanup();
  }
});

test("HorizontalScroller supports React 19 ref cleanup callbacks and mounts cleanly without ResizeObserver", async () => {
  const env = setupEnvironment();
  let cleanupCount = 0;
  let attachedNode = null;

  try {
    globalThis.ResizeObserver = undefined;
    await env.render(
      createElement(
        HorizontalScroller,
        {
          scrollLeftLabel: "Left",
          scrollRightLabel: "Right",
          scrollerRef: (node) => {
            attachedNode = node;
            return () => {
              cleanupCount += 1;
            };
          },
        },
        createElement("span", null, "One"),
      ),
    );
    assert.ok(attachedNode, "ref callback receives viewport node when ResizeObserver is unavailable");
    assert.equal(cleanupCount, 0);
  } finally {
    await env.cleanup();
  }
  assert.equal(cleanupCount, 1, "invokes React 19 ref cleanup callback on unmount");
});

test("HorizontalScroller CSS, pull-to-refresh safety, and filter bar migrations hold", () => {
  const scrollerCss = readFileSync(resolve(SRC_ROOT, "primitives/horizontal-scroller.css"), "utf8");
  const styleCss = readFileSync(resolve(SRC_ROOT, "style.css"), "utf8");
  const pullToRefresh = readFileSync(resolve(SRC_ROOT, "pull-to-refresh.tsx"), "utf8");
  const conversationFilterBar = readFileSync(resolve(SRC_ROOT, "conversation-filter-bar.tsx"), "utf8");
  const favoritesSidebar = readFileSync(resolve(SRC_ROOT, "favorites/favorites-sidebar.tsx"), "utf8");

  // Primitive CSS invariants: centered zero-padding button, hover guard, dark hover, edge masks, coarse pointer & reduced motion.
  const btnMatch = scrollerCss.match(/\.ui-horizontal-scroller-btn\s*\{([^}]*)\}/);
  assert.ok(btnMatch, "horizontal-scroller.css must define .ui-horizontal-scroller-btn");
  assert.match(btnMatch[1], /display:\s*grid;/);
  assert.match(btnMatch[1], /place-items:\s*center;/);
  assert.match(btnMatch[1], /padding:\s*0;/);
  assert.match(scrollerCss, /\.ui-horizontal-scroller-btn:hover:not\(:disabled\)/);
  assert.match(scrollerCss, /\.dark\s+\.ui-horizontal-scroller-btn:hover:not\(:disabled\)/);
  assert.match(scrollerCss, /\.ui-horizontal-scroller-btn:disabled\s*\{[^}]*visibility:\s*hidden;/);
  assert.match(scrollerCss, /\.ui-horizontal-scroller-viewport\[data-can-scroll-left="true"\]/);
  assert.match(scrollerCss, /\.ui-horizontal-scroller-viewport\[data-can-scroll-right="true"\]/);
  assert.match(scrollerCss, /mask-image:\s*linear-gradient/);
  assert.match(scrollerCss, /@media \(pointer: coarse\)[\s\S]*?\.ui-horizontal-scroller-btn[\s\S]*?display:\s*none;/);
  assert.match(scrollerCss, /@media \(prefers-reduced-motion: reduce\)/);

  // Deduplicated CSS: style.css must not keep duplicate .filter-scroller or .filter-scroll rules.
  assert.doesNotMatch(styleCss, /\.filter-scroller\b/, "style.css must not duplicate .filter-scroller styles");
  assert.doesNotMatch(styleCss, /\.filter-scroll\b/, "style.css must not duplicate .filter-scroll styles");
  assert.doesNotMatch(styleCss, /\.filter-chips\b/, "style.css must not duplicate .filter-chips styles");

  // Pull-to-refresh must continue ignoring horizontal scrollers.
  assert.match(pullToRefresh, /IGNORED_TARGET_SELECTOR\s*=\s*"[^"]*\.filter-scroller[^"]*"/);
  assert.match(pullToRefresh, /IGNORED_TARGET_SELECTOR\s*=\s*"[^"]*\.ui-horizontal-scroller[^"]*"/);

  // Both filter bars must delegate to HorizontalScroller instead of duplicating scrollBy / ResizeObserver.
  for (const [name, source] of [
    ["conversation-filter-bar.tsx", conversationFilterBar],
    ["favorites-sidebar.tsx", favoritesSidebar],
  ]) {
    assert.match(
      source,
      /import\s+\{\s*HorizontalScroller\s*\}\s+from\s+"(?:\.|\.\.)\/primitives\/horizontal-scroller\.tsx"/,
      `${name} must import HorizontalScroller`,
    );
    assert.match(source, /<HorizontalScroller\b/, `${name} must render <HorizontalScroller>`);
    assert.doesNotMatch(source, /\.scrollBy\(/, `${name} must not duplicate scrollBy()`);
    assert.doesNotMatch(source, /new ResizeObserver\(/, `${name} must not duplicate ResizeObserver`);
    assert.doesNotMatch(source, /data-can-scroll-left/, `${name} must not duplicate edge tracking attributes`);
  }
});
