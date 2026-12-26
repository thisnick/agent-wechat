import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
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

const { ConversationItem, ConversationScroll } = await import("../src/conversation-scroll.tsx");

function walk(node, visit) {
  visit(node);
  for (const child of node.childNodes ?? []) walk(child, visit);
}

function findFirst(root, predicate) {
  let found = null;
  walk(root, (node) => {
    if (!found && predicate(node)) found = node;
  });
  return found;
}

function installEventDom(doc) {
  const FakeNodeProto = Object.getPrototypeOf(doc);
  const saved = {
    addEventListener: FakeNodeProto.addEventListener,
    removeEventListener: FakeNodeProto.removeEventListener,
    dispatchEvent: FakeNodeProto.dispatchEvent,
    hasAttribute: FakeNodeProto.hasAttribute,
    toggleAttribute: FakeNodeProto.toggleAttribute,
    getBoundingClientRect: FakeNodeProto.getBoundingClientRect,
    scrollTo: FakeNodeProto.scrollTo,
    blur: FakeNodeProto.blur,
    childrenDesc: Object.getOwnPropertyDescriptor(FakeNodeProto, "children"),
    parentElementDesc: Object.getOwnPropertyDescriptor(FakeNodeProto, "parentElement"),
    isConnectedDesc: Object.getOwnPropertyDescriptor(FakeNodeProto, "isConnected"),
    datasetDesc: Object.getOwnPropertyDescriptor(FakeNodeProto, "dataset"),
    winAdd: globalThis.window.addEventListener,
    winRem: globalThis.window.removeEventListener,
    getComputedStyle: globalThis.window.getComputedStyle,
    raf: globalThis.requestAnimationFrame,
    caf: globalThis.cancelAnimationFrame,
    ResizeObserver: globalThis.ResizeObserver,
    MutationObserver: globalThis.MutationObserver,
    IntersectionObserver: globalThis.IntersectionObserver,
  };

  const listenerTable = new WeakMap();
  const winListeners = new Map();
  const getListeners = (target, type, capture) => {
    let map = listenerTable.get(target);
    if (!map) {
      map = new Map();
      listenerTable.set(target, map);
    }
    const key = `${type}:${capture ? 1 : 0}`;
    let set = map.get(key);
    if (!set) {
      set = new Set();
      map.set(key, set);
    }
    return set;
  };

  FakeNodeProto.addEventListener = function addEventListener(type, fn, opts) {
    const capture = typeof opts === "boolean" ? opts : Boolean(opts?.capture);
    getListeners(this, type, capture).add(fn);
  };
  FakeNodeProto.removeEventListener = function removeEventListener(type, fn, opts) {
    const capture = typeof opts === "boolean" ? opts : Boolean(opts?.capture);
    getListeners(this, type, capture).delete(fn);
  };
  FakeNodeProto.hasAttribute = function hasAttribute(name) {
    return this._attrs.has(name);
  };
  FakeNodeProto.toggleAttribute = function toggleAttribute(name, force) {
    const present = this._attrs.has(name);
    const next = force === undefined ? !present : Boolean(force);
    if (next) this._attrs.set(name, "");
    else this._attrs.delete(name);
    return next;
  };
  FakeNodeProto.getBoundingClientRect = function getBoundingClientRect() {
    return { top: 0, bottom: 0, left: 0, right: 0, width: 0, height: 0 };
  };
  FakeNodeProto.scrollTo = function scrollTo({ top = 0 } = {}) {
    this.scrollTop = top;
  };
  FakeNodeProto.blur = function blur() {};
  Object.defineProperty(FakeNodeProto, "children", {
    configurable: true,
    get() {
      return this.childNodes.filter((n) => n.nodeType === 1);
    },
  });
  Object.defineProperty(FakeNodeProto, "parentElement", {
    configurable: true,
    get() {
      return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null;
    },
  });
  Object.defineProperty(FakeNodeProto, "isConnected", {
    configurable: true,
    get() {
      let cursor = this;
      while (cursor) {
        if (cursor === doc) return true;
        cursor = cursor.parentNode;
      }
      return false;
    },
  });
  Object.defineProperty(FakeNodeProto, "dataset", {
    configurable: true,
    get() {
      const out = {};
      for (const [k, v] of this._attrs.entries()) {
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          out[camel] = v;
        }
      }
      return out;
    },
  });

  // Minimal capture + bubble DOM event dispatch so React 19's delegated listeners fire cleanly.
  FakeNodeProto.dispatchEvent = function dispatchEvent(event) {
    const chain = [];
    let cur = this;
    while (cur) {
      chain.push(cur);
      cur = cur.parentNode;
    }
    if (chain.at(-1) !== doc && this !== doc) chain.push(doc);
    Object.defineProperty(event, "target", { configurable: true, value: this });
    let stopped = false;
    const origStop = event.stopPropagation?.bind(event);
    event.stopPropagation = () => {
      stopped = true;
      origStop?.();
    };
    const invoke = (node, capture) => {
      Object.defineProperty(event, "currentTarget", { configurable: true, value: node });
      for (const fn of [...getListeners(node, event.type, capture)]) {
        fn.call(node, event);
      }
    };
    for (let i = chain.length - 1; i >= 0 && !stopped; i--) invoke(chain[i], true);
    if (event.bubbles) {
      for (let i = 0; i < chain.length && !stopped; i++) invoke(chain[i], false);
    } else if (!stopped) {
      invoke(this, false);
    }
    return !event.defaultPrevented;
  };

  globalThis.window.addEventListener = (type, fn) => {
    const set = winListeners.get(type) ?? new Set();
    set.add(fn);
    winListeners.set(type, set);
  };
  globalThis.window.removeEventListener = (type, fn) => {
    winListeners.get(type)?.delete(fn);
  };
  globalThis.window.getComputedStyle = () => ({
    paddingBlockStart: "0px",
    paddingBlockEnd: "0px",
    paddingTop: "0px",
    paddingBottom: "0px",
    rowGap: "0px",
    gap: "0px",
  });

  let nextFrameId = 1;
  const frames = new Map();
  globalThis.requestAnimationFrame = (cb) => {
    const id = nextFrameId++;
    frames.set(id, cb);
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => {
    frames.delete(id);
  };
  const flushFrames = () => {
    let safety = 0;
    while (frames.size > 0 && safety++ < 20) {
      const batch = [...frames.entries()];
      frames.clear();
      for (const [, cb] of batch) cb(performance.now());
    }
  };

  const resizeObservers = [];
  globalThis.ResizeObserver = class FakeResizeObserver {
    constructor(cb) {
      this.cb = cb;
      this.targets = new Set();
      resizeObservers.push(this);
    }
    observe(target) {
      this.targets.add(target);
    }
    disconnect() {
      this.targets.clear();
    }
  };
  globalThis.MutationObserver = class FakeMutationObserver {
    observe() {}
    disconnect() {}
  };
  globalThis.IntersectionObserver = undefined;

  return {
    flushFrames,
    fireWindowEvent(type, event = new Event(type)) {
      for (const fn of [...(winListeners.get(type) ?? [])]) fn(event);
    },
    triggerResizeFor(target) {
      for (const obs of resizeObservers) {
        if (obs.targets.has(target)) obs.cb();
      }
      flushFrames();
    },
    restore() {
      FakeNodeProto.addEventListener = saved.addEventListener;
      FakeNodeProto.removeEventListener = saved.removeEventListener;
      FakeNodeProto.dispatchEvent = saved.dispatchEvent;
      FakeNodeProto.hasAttribute = saved.hasAttribute;
      FakeNodeProto.toggleAttribute = saved.toggleAttribute;
      FakeNodeProto.getBoundingClientRect = saved.getBoundingClientRect;
      FakeNodeProto.scrollTo = saved.scrollTo;
      FakeNodeProto.blur = saved.blur;
      if (saved.childrenDesc) Object.defineProperty(FakeNodeProto, "children", saved.childrenDesc);
      else delete FakeNodeProto.children;
      if (saved.parentElementDesc) Object.defineProperty(FakeNodeProto, "parentElement", saved.parentElementDesc);
      else delete FakeNodeProto.parentElement;
      if (saved.isConnectedDesc) Object.defineProperty(FakeNodeProto, "isConnected", saved.isConnectedDesc);
      else delete FakeNodeProto.isConnected;
      if (saved.datasetDesc) Object.defineProperty(FakeNodeProto, "dataset", saved.datasetDesc);
      else delete FakeNodeProto.dataset;
      globalThis.window.addEventListener = saved.winAdd;
      globalThis.window.removeEventListener = saved.winRem;
      globalThis.window.getComputedStyle = saved.getComputedStyle;
      globalThis.requestAnimationFrame = saved.raf;
      globalThis.cancelAnimationFrame = saved.caf;
      globalThis.ResizeObserver = saved.ResizeObserver;
      globalThis.MutationObserver = saved.MutationObserver;
      globalThis.IntersectionObserver = saved.IntersectionObserver;
    },
  };
}

function wireScrollGeometry(viewport, content, itemHeights) {
  viewport.clientHeight = 500;
  viewport.scrollTop = 0;
  Object.defineProperty(viewport, "scrollHeight", {
    configurable: true,
    get() {
      return itemHeights.reduce((sum, h) => sum + h, 0);
    },
  });
  viewport.scrollTo = ({ top }) => {
    viewport.scrollTop = Math.max(0, Math.min(top, Math.max(0, viewport.scrollHeight - viewport.clientHeight)));
  };
  viewport.getBoundingClientRect = () => ({ top: 0, bottom: viewport.clientHeight, height: viewport.clientHeight, left: 0, right: 500, width: 500 });

  const items = content.children.filter((el) => el.getAttribute("data-message-id"));
  items.forEach((el, idx) => {
    el.getBoundingClientRect = () => {
      let offsetTop = 0;
      for (let i = 0; i < idx; i++) offsetTop += itemHeights[i];
      const top = offsetTop - viewport.scrollTop;
      const height = itemHeights[idx];
      return { top, bottom: top + height, height, left: 0, right: 500, width: 500 };
    };
  });
}

async function mountConversationScroll(heights) {
  const doc = ensureFakeDom();
  const env = installEventDom(doc);
  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);

  await act(async () => {
    root.render(
      createElement(
        ConversationScroll,
        { searching: false, history: { hasMore: false, loading: false, load: async () => {} } },
        createElement(ConversationItem, { messageId: "m1" }, createElement("button", { type: "button", id: "btn-top" }, "Top message")),
        createElement(ConversationItem, { messageId: "m2" }, createElement("div", null, "Middle photo")),
        createElement(ConversationItem, { messageId: "m3" }, createElement("button", { type: "button", id: "btn-bottom" }, "Bottom message")),
      ),
    );
  });

  const viewport = findFirst(host, (n) => (n.getAttribute?.("class") ?? "").split(/\s+/).includes("messages"));
  const content = findFirst(host, (n) => n.getAttribute?.("role") === "log");
  const jumpBtn = findFirst(host, (n) => (n.getAttribute?.("class") ?? "").split(/\s+/).includes("jump-to-latest"));
  const topBtn = findFirst(host, (n) => n.getAttribute?.("id") === "btn-top");
  const bottomBtn = findFirst(host, (n) => n.getAttribute?.("id") === "btn-bottom");
  assert.ok(viewport && content && jumpBtn && topBtn && bottomBtn);
  wireScrollGeometry(viewport, content, heights);

  return {
    doc,
    env,
    viewport,
    content,
    jumpBtn,
    topBtn,
    bottomBtn,
    async unmount() {
      await act(async () => root.unmount());
      host.parentNode?.removeChild(host);
      env.restore();
    },
  };
}

test("ConversationScroll releases follow-the-bottom on scrollbar drag during the 180 ms autoscroll window", async () => {
  const heights = [400, 400, 400];
  const ctx = await mountConversationScroll(heights);
  try {
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 700);
    assert.equal(ctx.viewport.hasAttribute("data-autoscrolling"), true);
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "false");

    // Clicking empty space at the bottom without scrolling up keeps following-bottom.
    await act(async () => {
      ctx.viewport.dispatchEvent(new Event("pointerdown", { bubbles: true, cancelable: true }));
      ctx.env.fireWindowEvent("pointerup");
    });
    heights[2] = 440;
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 740);
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "false");

    // Dragging the scrollbar upward during the 180 ms autoscroll window releases following-bottom.
    await act(async () => {
      ctx.viewport.dispatchEvent(new Event("pointerdown", { bubbles: true, cancelable: true }));
      ctx.viewport.scrollTop = 300;
      ctx.viewport.dispatchEvent(new Event("scroll"));
    });
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "true", "Latest messages button must appear after scrollbar drag");

    // A content resize (photo load) both inside and after the 180 ms window must not yank back to bottom.
    heights[1] = 460;
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 300);
    await new Promise((r) => setTimeout(r, 220));
    heights[1] = 500;
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 300);
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "true");

    // Dragging back down to the bottom re-engages following-bottom cleanly.
    await act(async () => {
      ctx.env.fireWindowEvent("pointerup");
      ctx.viewport.scrollTop = 840;
      ctx.viewport.dispatchEvent(new Event("scroll"));
    });
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "false");
  } finally {
    await ctx.unmount();
  }
});

test("ConversationScroll releases follow-the-bottom on upward Tab focus during the 180 ms autoscroll window", async () => {
  const heights = [400, 400, 400];
  const ctx = await mountConversationScroll(heights);
  try {
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 700);
    assert.equal(ctx.viewport.hasAttribute("data-autoscrolling"), true);

    // Tabbing to an element already at the bottom keeps following-bottom.
    await act(async () => {
      const tabDown = new Event("keydown", { bubbles: true, cancelable: true });
      tabDown.key = "Tab";
      ctx.doc.dispatchEvent(tabDown);
      ctx.doc.activeElement = ctx.bottomBtn;
      ctx.bottomBtn.dispatchEvent(new Event("focusin", { bubbles: true }));
    });
    heights[2] = 460;
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 760);
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "false");

    // Shift+Tab moving focus to an earlier message (scrolling upward) during the 180 ms window releases following-bottom.
    await act(async () => {
      const shiftTab = new Event("keydown", { bubbles: true, cancelable: true });
      shiftTab.key = "Tab";
      shiftTab.shiftKey = true;
      ctx.doc.dispatchEvent(shiftTab);
      ctx.doc.activeElement = ctx.topBtn;
      ctx.viewport.scrollTop = 180;
      ctx.topBtn.dispatchEvent(new Event("focusin", { bubbles: true }));
      ctx.viewport.dispatchEvent(new Event("scroll"));
    });
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "true", "Latest messages button must appear after upward Tab focus");

    // Subsequent content resizes inside and after the 180 ms window must not yank back to bottom.
    heights[1] = 460;
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 180);
    await new Promise((r) => setTimeout(r, 220));
    heights[1] = 520;
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 180);
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "true");
  } finally {
    await ctx.unmount();
  }
});

test("ConversationScroll handles scroll arriving after focusin and does not abort smooth downward jump-to-latest", async () => {
  const heights = [400, 400, 400];
  const ctx = await mountConversationScroll(heights);
  try {
    // 1. Focusin fires BEFORE scrollTop decreases (exercises onScroll's scrolledUpByTab branch).
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 700);
    assert.equal(ctx.viewport.hasAttribute("data-autoscrolling"), true);
    await act(async () => {
      const shiftTab = new Event("keydown", { bubbles: true, cancelable: true });
      shiftTab.key = "Tab";
      shiftTab.shiftKey = true;
      ctx.doc.dispatchEvent(shiftTab);
      ctx.doc.activeElement = ctx.topBtn;
      // focusin fires while scrollTop is still 700; scroll arrives next at 220.
      ctx.topBtn.dispatchEvent(new Event("focusin", { bubbles: true }));
      ctx.viewport.scrollTop = 220;
      ctx.viewport.dispatchEvent(new Event("scroll"));
    });
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "true", "onScroll tab branch must release following-bottom");
    heights[1] = 460;
    await act(async () => ctx.env.triggerResizeFor(ctx.content));
    assert.equal(ctx.viewport.scrollTop, 220);

    // 2. Right-clicking viewport (button: 2) or non-upward smooth jump-to-latest frames
    //    must NOT falsely release following-bottom.
    await new Promise((r) => setTimeout(r, 220));
    await act(async () => {
      const rightClick = new Event("pointerdown", { bubbles: true, cancelable: true });
      rightClick.button = 2;
      ctx.viewport.dispatchEvent(rightClick);
    });
    // Simulate smooth jump-to-latest starting from scrollTop=220 toward 760:
    // keep scrollTo moving incrementally like a smooth animation.
    ctx.viewport.scrollTo = () => {
      ctx.viewport.scrollTop = 420;
    };
    await act(async () => {
      ctx.jumpBtn.dispatchEvent(new Event("click", { bubbles: true, cancelable: true }));
    });
    assert.equal(ctx.viewport.hasAttribute("data-autoscrolling"), true);
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "false");

    // A downward smooth-scroll frame (420 -> 580) + Tab onto a visible element without upward
    // scroll must NOT abort following-bottom.
    await act(async () => {
      const tabDown = new Event("keydown", { bubbles: true, cancelable: true });
      tabDown.key = "Tab";
      ctx.doc.dispatchEvent(tabDown);
      ctx.doc.activeElement = ctx.bottomBtn;
      ctx.bottomBtn.dispatchEvent(new Event("focusin", { bubbles: true }));
      ctx.viewport.scrollTop = 580;
      ctx.viewport.dispatchEvent(new Event("scroll"));
    });
    assert.equal(ctx.jumpBtn.getAttribute("data-active"), "false", "downward smooth scroll must stay in following-bottom");
  } finally {
    await ctx.unmount();
  }
});
