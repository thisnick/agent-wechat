import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { computeMessageMenuPosition, isMessageAnchorVisible } from "../src/message-menu-position.ts";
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

const { MessageMenu } = await import("../src/message-menu.tsx");

test("computeMessageMenuPosition opens below when room fits above composer", () => {
  const pos = computeMessageMenuPosition(
    { top: 150, left: 600, width: 28, height: 28 },
    { width: 170, height: 180 },
    { width: 1280, height: 800 },
    { preferredBottom: 680 },
  );
  assert.equal(pos.side, "bottom");
  assert.equal(pos.top, 183);
  assert.equal(pos.left, 458);
});

test("computeMessageMenuPosition flips upward for the last message above the composer", () => {
  const pos = computeMessageMenuPosition(
    { top: 610, left: 600, width: 28, height: 28 },
    { width: 170, height: 180 },
    { width: 1280, height: 800 },
    { preferredBottom: 680 },
  );
  assert.equal(pos.side, "top");
  assert.equal(pos.top, 425);
  assert.ok(pos.top >= 8);
  assert.ok(pos.top + 180 <= 680);
});

test("computeMessageMenuPosition shifts and stays inside a short window above the composer", () => {
  const shortViewport = { width: 1280, height: 360 };
  const panel = { width: 170, height: 210 };
  const pos = computeMessageMenuPosition({ top: 190, left: 500, width: 28, height: 28 }, panel, shortViewport, {
    preferredBottom: 245,
  });
  assert.ok(pos.top >= 8, `menu top (${pos.top}) must stay inside viewport`);
  assert.ok(pos.top + panel.height <= shortViewport.height - 8, `menu bottom (${pos.top + panel.height}) must stay inside short viewport`);
});

test("computeMessageMenuPosition clamps horizontally on narrow phone viewports", () => {
  const nearLeft = computeMessageMenuPosition(
    { top: 200, left: 40, width: 28, height: 28 },
    { width: 180, height: 140 },
    { width: 320, height: 700 },
    { preferredBottom: 560 },
  );
  assert.equal(nearLeft.left, 8);
  assert.ok(nearLeft.left + 180 <= 320 - 8);

  const nearRight = computeMessageMenuPosition(
    { top: 200, left: 300, width: 28, height: 28 },
    { width: 180, height: 140 },
    { width: 320, height: 700 },
    { preferredBottom: 560 },
  );
  assert.ok(nearRight.left + 180 <= 320 - 8);
  assert.ok(nearRight.left >= 8);
});

test("MessageMenu promotes the open menu to top layer via popover and closes cleanly", async () => {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const prevWinAdd = globalThis.window.addEventListener;
  const prevWinRemove = globalThis.window.removeEventListener;
  globalThis.window.addEventListener = () => {};
  globalThis.window.removeEventListener = () => {};
  globalThis.window.innerWidth = 1280;
  globalThis.window.innerHeight = 800;
  const prevCreateElement = doc.createElement;
  let showPopoverCalls = 0;
  let hidePopoverCalls = 0;
  let openPopover = false;

  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);

  doc.createElement = (tag) => {
    const node = prevCreateElement(tag);
    node.dataset = {};
    node.getBoundingClientRect = () => ({ left: 400, top: 620, width: 160, height: 160, right: 560, bottom: 780 });
    node.closest = () => null;
    node.matches = (sel) => sel === ":popover-open" && openPopover;
    node.showPopover = () => {
      showPopoverCalls += 1;
      openPopover = true;
    };
    node.hidePopover = () => {
      hidePopoverCalls += 1;
      openPopover = false;
    };
    return node;
  };

  let clicked = 0;
  try {
    await act(async () => {
      root.render(
        createElement(MessageMenu, null, (close) =>
          createElement(
            "button",
            {
              type: "button",
              role: "menuitem",
              onClick: () => {
                clicked += 1;
                close();
              },
            },
            "Pin in group",
          ),
        ),
      );
    });

    const details = host.childNodes[0];
    assert.equal(details.tagName, "DETAILS");
    assert.equal(details.childNodes.length, 1, "closed menu renders only <summary>");

    const propsKey = Object.keys(details).find((key) => key.startsWith("__reactProps$"));
    await act(async () => {
      details.open = true;
      details[propsKey].onToggle({ currentTarget: details });
    });

    assert.equal(showPopoverCalls, 1, "opening menu promotes panel with showPopover()");
    const panel = details.childNodes[1];
    assert.equal(panel.getAttribute("role"), "menu");
    assert.equal(panel.getAttribute("popover"), "manual");

    const itemBtn = panel.childNodes[0];
    assert.equal(itemBtn.getAttribute("role"), "menuitem");
    const btnPropsKey = Object.keys(itemBtn).find((key) => key.startsWith("__reactProps$"));
    await act(async () => {
      itemBtn[btnPropsKey].onClick({ preventDefault() {}, stopPropagation() {} });
    });
    assert.equal(clicked, 1);
    assert.equal(details.open, false);
    assert.equal(hidePopoverCalls, 1, "closing menu calls hidePopover()");
  } finally {
    await act(async () => root.unmount());
    host.parentNode?.removeChild(host);
    doc.createElement = prevCreateElement;
    globalThis.window.addEventListener = prevWinAdd;
    globalThis.window.removeEventListener = prevWinRemove;
  }
});

test("isMessageAnchorVisible checks .messages bounds and MessageMenu closes when scrolled out of .messages", async () => {
  const scroller = { getBoundingClientRect: () => ({ top: 120, bottom: 640, left: 320, right: 1280, width: 960, height: 520 }) };
  const makeAnchor = (rect, connected = true) => ({
    isConnected: connected,
    getBoundingClientRect: () => rect,
    closest: (selector) => (selector === ".messages" ? scroller : null),
  });

  assert.equal(isMessageAnchorVisible(makeAnchor({ top: 200, bottom: 224, left: 400, right: 428, width: 28, height: 24 })), true);
  assert.equal(isMessageAnchorVisible(makeAnchor({ top: 100, bottom: 124, left: 400, right: 428, width: 28, height: 24 })), true, "partially visible at top");
  assert.equal(
    isMessageAnchorVisible(makeAnchor({ top: 96, bottom: 120, left: 400, right: 428, width: 28, height: 24 })),
    false,
    "fully scrolled above .messages",
  );
  assert.equal(
    isMessageAnchorVisible(makeAnchor({ top: 640, bottom: 664, left: 400, right: 428, width: 28, height: 24 })),
    false,
    "fully scrolled below .messages",
  );
  assert.equal(isMessageAnchorVisible(makeAnchor({ top: 200, bottom: 200, left: 400, right: 400, width: 0, height: 0 })), false, "zero-sized anchor");
  assert.equal(
    isMessageAnchorVisible(makeAnchor({ top: 200, bottom: 224, left: 400, right: 428, width: 28, height: 24 }, false)),
    false,
    "disconnected anchor",
  );

  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const prevWinAdd = globalThis.window.addEventListener;
  const prevWinRemove = globalThis.window.removeEventListener;
  const prevDocAdd = doc.addEventListener;
  const prevDocRemove = doc.removeEventListener;
  const prevCreateElement = doc.createElement;
  const docListeners = new Map();
  const winListeners = new Map();
  globalThis.window.addEventListener = (type, fn) => {
    const set = winListeners.get(type) ?? new Set();
    set.add(fn);
    winListeners.set(type, set);
  };
  globalThis.window.removeEventListener = (type, fn) => {
    winListeners.get(type)?.delete(fn);
  };
  doc.addEventListener = (type, fn) => {
    const set = docListeners.get(type) ?? new Set();
    set.add(fn);
    docListeners.set(type, set);
  };
  doc.removeEventListener = (type, fn) => {
    docListeners.get(type)?.delete(fn);
  };
  globalThis.window.innerWidth = 1280;
  globalThis.window.innerHeight = 800;

  let summaryRect = { left: 400, top: 300, width: 28, height: 28, right: 428, bottom: 328 };
  let openPopover = false;
  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);

  doc.createElement = (tag) => {
    const node = prevCreateElement(tag);
    node.dataset = {};
    node.getBoundingClientRect = () => (tag === "summary" ? summaryRect : { left: 400, top: 333, width: 160, height: 160, right: 560, bottom: 493 });
    node.closest = (selector) => (selector === ".messages" ? scroller : null);
    node.matches = (sel) => sel === ":popover-open" && openPopover;
    node.showPopover = () => {
      openPopover = true;
    };
    node.hidePopover = () => {
      openPopover = false;
    };
    const origContains = node.contains.bind(node);
    node.contains = (target) => {
      if (target != null && !(target instanceof globalThis.Node)) {
        throw new TypeError("Failed to execute 'contains' on 'Node': parameter 1 is not of type 'Node'.");
      }
      return origContains(target);
    };
    return node;
  };

  try {
    await act(async () => {
      root.render(createElement(MessageMenu, null, (close) => createElement("button", { type: "button", role: "menuitem", onClick: close }, "Copy")));
    });
    const details = host.childNodes[0];
    const propsKey = Object.keys(details).find((key) => key.startsWith("__reactProps$"));
    await act(async () => {
      details.open = true;
      details[propsKey].onToggle({ currentTarget: details });
    });
    assert.equal(details.childNodes.length, 2);

    // Window resize passes window (a non-Node EventTarget) and must not throw in contains().
    await act(async () => {
      for (const fn of [...(winListeners.get("resize") ?? [])]) fn({ target: globalThis.window });
    });
    assert.equal(details.open, true);

    // Scrolling the summary above .messages dismisses the menu.
    summaryRect = { left: 400, top: 80, width: 28, height: 28, right: 428, bottom: 108 };
    await act(async () => {
      for (const fn of [...(docListeners.get("scroll") ?? [])]) fn({ target: scroller });
    });
    assert.equal(details.open, false);
    assert.equal(details.childNodes.length, 1);
  } finally {
    await act(async () => root.unmount());
    host.parentNode?.removeChild(host);
    doc.createElement = prevCreateElement;
    globalThis.window.addEventListener = prevWinAdd;
    globalThis.window.removeEventListener = prevWinRemove;
    doc.addEventListener = prevDocAdd;
    doc.removeEventListener = prevDocRemove;
  }
});

test("MessageMenu follows its button and dismisses when content above changes height without scrolling", async () => {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const saved = {
    winAdd: globalThis.window.addEventListener,
    winRem: globalThis.window.removeEventListener,
    docAdd: doc.addEventListener,
    docRem: doc.removeEventListener,
    createElement: doc.createElement,
    ResizeObserver: globalThis.ResizeObserver,
    MutationObserver: globalThis.MutationObserver,
  };
  const scrollerListeners = new Map();
  const resizeObservers = [];
  const mutationObservers = [];
  globalThis.window.addEventListener = () => {};
  globalThis.window.removeEventListener = () => {};
  doc.addEventListener = () => {};
  doc.removeEventListener = () => {};
  globalThis.window.innerWidth = 1280;
  globalThis.window.innerHeight = 800;

  globalThis.ResizeObserver = class FakeResizeObserver {
    constructor(cb) {
      this.cb = cb;
      this.targets = new Set();
      this.disconnected = false;
      resizeObservers.push(this);
    }
    observe(target) {
      this.targets.add(target);
    }
    disconnect() {
      this.disconnected = true;
      this.targets.clear();
    }
  };
  globalThis.MutationObserver = class FakeMutationObserver {
    constructor(cb) {
      this.cb = cb;
      this.disconnected = false;
      mutationObservers.push(this);
    }
    observe() {}
    disconnect() {
      this.disconnected = true;
    }
  };

  const scroller = saved.createElement("div");
  scroller.setAttribute("class", "messages");
  scroller.getBoundingClientRect = () => ({ top: 120, bottom: 640, left: 320, right: 1280, width: 960, height: 520 });
  scroller.addEventListener = (type, fn) => {
    const set = scrollerListeners.get(type) ?? new Set();
    set.add(fn);
    scrollerListeners.set(type, set);
  };
  scroller.removeEventListener = (type, fn) => {
    scrollerListeners.get(type)?.delete(fn);
  };
  const log = saved.createElement("div");
  log.setAttribute("role", "log");
  scroller.appendChild(log);
  doc.body.appendChild(scroller);

  let summaryRect = { left: 400, top: 300, width: 28, height: 28, right: 428, bottom: 328 };
  let openPopover = false;
  const root = createRoot(log);

  doc.createElement = (tag) => {
    const node = saved.createElement(tag);
    node.dataset = {};
    node.getBoundingClientRect = () => (tag === "summary" ? summaryRect : { left: 400, top: 333, width: 160, height: 160, right: 560, bottom: 493 });
    node.closest = (selector) => (selector === ".messages" ? scroller : null);
    node.matches = (sel) => sel === ":popover-open" && openPopover;
    node.showPopover = () => {
      openPopover = true;
    };
    node.hidePopover = () => {
      openPopover = false;
    };
    return node;
  };

  try {
    await act(async () => {
      root.render(createElement(MessageMenu, null, (close) => createElement("button", { type: "button", role: "menuitem", onClick: close }, "Copy")));
    });
    const details = log.childNodes[0];
    const propsKey = Object.keys(details).find((key) => key.startsWith("__reactProps$"));
    await act(async () => {
      details.open = true;
      details[propsKey].onToggle({ currentTarget: details });
    });

    const panel = details.childNodes[1];
    assert.equal(panel.style.top, "333px");

    const observer = resizeObservers.at(-1);
    const mutationObserver = mutationObservers.at(-1);
    assert.ok(observer, "expected ResizeObserver while MessageMenu is open");
    assert.equal(observer.targets.has(panel), true, "must observe panel size changes");
    assert.equal(observer.targets.has(log), true, "must observe .messages content for layout shifts above");

    // Photo above loads (+54px) without firing scroll: panel follows +54px down with <summary>.
    summaryRect = { left: 400, top: 354, width: 28, height: 28, right: 428, bottom: 382 };
    await act(async () => observer.cb());
    assert.equal(panel.style.top, "387px", "menu must follow summary +54px down on content resize");

    // Capture-phase load inside .messages also repositions the open menu.
    summaryRect = { left: 400, top: 374, width: 28, height: 28, right: 428, bottom: 402 };
    await act(async () => {
      for (const fn of [...(scrollerListeners.get("load") ?? [])]) fn();
    });
    assert.equal(panel.style.top, "407px", "menu must follow summary on capture-phase load inside .messages");

    // Layout shift pushing <summary> below .messages closes the menu and disconnects observers.
    summaryRect = { left: 400, top: 660, width: 28, height: 28, right: 428, bottom: 688 };
    await act(async () => observer.cb());
    assert.equal(details.open, false, "menu must close when pushed below .messages by layout shift");
    assert.equal(details.childNodes.length, 1, "closed menu must unmount panel");
    assert.equal(observer.disconnected, true, "closing menu must disconnect ResizeObserver");
    assert.equal(mutationObserver?.disconnected, true, "closing menu must disconnect MutationObserver");
  } finally {
    await act(async () => root.unmount());
    scroller.parentNode?.removeChild(scroller);
    doc.createElement = saved.createElement;
    globalThis.window.addEventListener = saved.winAdd;
    globalThis.window.removeEventListener = saved.winRem;
    doc.addEventListener = saved.docAdd;
    doc.removeEventListener = saved.docRem;
    globalThis.ResizeObserver = saved.ResizeObserver;
    globalThis.MutationObserver = saved.MutationObserver;
  }
});
