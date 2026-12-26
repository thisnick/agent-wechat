import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, relative, resolve } from "node:path";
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
const { Dialog } = await import("../src/primitives/dialog.tsx");

function walkFiles(dir, exts, out = []) {
  for (const entry of readdirSync(dir)) {
    const full = resolve(dir, entry);
    if (statSync(full).isDirectory()) {
      walkFiles(full, exts, out);
    } else if (exts.some((ext) => full.endsWith(ext))) {
      out.push(full);
    }
  }
  return out;
}

function findNodes(root, predicate, out = []) {
  if (!root) return out;
  if (predicate(root)) out.push(root);
  for (const child of root.childNodes ?? []) {
    findNodes(child, predicate, out);
  }
  return out;
}

function createDialogHarness({ dialogRect = { left: 100, top: 80, right: 500, bottom: 400, width: 400, height: 320 } } = {}) {
  const doc = ensureFakeDom();
  const prevCreateElement = doc.createElement;
  const containerListeners = new Map();

  const attachListenerMethods = (node, map) => {
    node.addEventListener = (type, fn) => {
      const list = map.get(type) ?? [];
      list.push(fn);
      map.set(type, list);
    };
    node.removeEventListener = (type, fn) => {
      const list = map.get(type);
      if (!list) return;
      const idx = list.indexOf(fn);
      if (idx >= 0) list.splice(idx, 1);
    };
  };

  // React caches portal root event delegation per container (document.body), so keep
  // one shared listener registry on document.body across tests in this process.
  if (!doc.body._portalListeners) {
    doc.body._portalListeners = new Map();
    attachListenerMethods(doc.body, doc.body._portalListeners);
  }
  const bodyListeners = doc.body._portalListeners;
  const host = doc.createElement("div");
  attachListenerMethods(host, containerListeners);
  doc.body.appendChild(host);

  const showModalCalls = [];
  const closeCalls = [];
  const focusedElements = [];

  doc.createElement = (tag) => {
    const node = prevCreateElement(tag);
    node.isConnected = true;
    const nodeListeners = new Map();
    attachListenerMethods(node, nodeListeners);
    node._listeners = nodeListeners;
    node.focus = () => {
      focusedElements.push(node);
      doc.activeElement = node;
    };
    if (tag.toLowerCase() === "dialog") {
      node.open = false;
      node.getBoundingClientRect = () => dialogRect;
      node.showModal = () => {
        showModalCalls.push(node);
        node.open = true;
        node.setAttribute("open", "");
      };
      node.close = () => {
        closeCalls.push(node);
        node.open = false;
        node.removeAttribute("open");
        dispatch(node, "close", { bubbles: false });
      };
    }
    return node;
  };

  function dispatch(target, type, init = {}) {
    const event = {
      type,
      target,
      currentTarget: target,
      bubbles: init.bubbles ?? true,
      cancelable: init.cancelable ?? true,
      clientX: init.clientX ?? 0,
      clientY: init.clientY ?? 0,
      defaultPrevented: false,
      propagationStopped: false,
      preventDefault() {
        this.defaultPrevented = true;
      },
      stopPropagation() {
        this.propagationStopped = true;
      },
      stopImmediatePropagation() {
        this.propagationStopped = true;
      },
      ...init,
    };
    // Dispatch direct node listeners (for non-bubbling events like dialog cancel/close)
    // and then React's delegated root listeners on doc.body / host.
    const nodeFns = [...(target._listeners?.get(type) ?? [])];
    for (const fn of nodeFns) {
      event.currentTarget = target;
      fn.call(target, event);
    }
    if (event.bubbles !== false || type === "cancel" || type === "close") {
      for (const root of [host, doc.body]) {
        const map = root === host ? containerListeners : bodyListeners;
        const isInside = root === doc.body ? findNodes(doc.body, (n) => n === target).length > 0 : findNodes(host, (n) => n === target).length > 0;
        if (!isInside) continue;
        for (const fn of [...(map.get(type) ?? [])]) {
          event.currentTarget = root;
          fn.call(root, event);
        }
      }
    }
    return event;
  }

  const root = createRoot(host);

  return {
    doc,
    host,
    showModalCalls,
    closeCalls,
    focusedElements,
    dispatch,
    findDialog() {
      const dialogs = findNodes(doc.body, (node) => node.tagName === "DIALOG");
      assert.equal(dialogs.length, 1, `expected 1 mounted <dialog>, found ${dialogs.length}`);
      return dialogs[0];
    },
    async render(element) {
      await act(async () => {
        root.render(element);
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      host.parentNode?.removeChild(host);
      doc.createElement = prevCreateElement;
    },
  };
}

test("Dialog portals to document.body, runs showModal/close lifecycle, forwards ref, focuses initialFocusRef, and restores prior focus without double-closing", async () => {
  const harness = createDialogHarness();
  const trigger = harness.doc.createElement("button");
  harness.doc.body.appendChild(trigger);
  trigger.focus();

  const dialogRef = createRef();
  const inputRef = createRef();
  let closeCalls = 0;

  try {
    await harness.render(
      createElement(
        Dialog,
        {
          ref: dialogRef,
          className: "custom-shell",
          size: "lg",
          padded: false,
          labelledBy: "dlg-title",
          describedBy: "dlg-desc",
          busy: true,
          initialFocusRef: inputRef,
          onClose: () => {
            closeCalls += 1;
          },
        },
        createElement("h2", { id: "dlg-title" }, "Title"),
        createElement("p", { id: "dlg-desc" }, "Description"),
        createElement("input", { ref: inputRef, type: "text" }),
      ),
    );

    const dialog = harness.findDialog();
    assert.equal(dialog.parentNode, harness.doc.body, "Dialog must portal directly into document.body");
    assert.equal(findNodes(harness.host, (n) => n.tagName === "DIALOG").length, 0, "Dialog must not mount inline inside host");
    assert.equal(dialogRef.current, dialog, "ref must forward to the <dialog> element");
    assert.equal(dialog.getAttribute("class"), "ui-dialog ui-dialog--lg ui-dialog--flush custom-shell");
    assert.equal(dialog.getAttribute("aria-labelledby"), "dlg-title");
    assert.equal(dialog.getAttribute("aria-describedby"), "dlg-desc");
    assert.equal(dialog.getAttribute("aria-busy"), "true");
    assert.equal(harness.showModalCalls.length, 1);
    assert.equal(dialog.open, true);
    assert.equal(harness.doc.activeElement, inputRef.current, "initialFocusRef must receive focus on open");

    await harness.unmount();
    assert.equal(harness.closeCalls.length, 1, "unmount must close the open <dialog>");
    assert.equal(closeCalls, 0, "cleanup dialog.close() must not re-invoke onClose");
    assert.equal(harness.doc.activeElement, trigger, "unmount must restore focus to the previously focused element");
  } finally {
    trigger.parentNode?.removeChild(trigger);
    await harness.unmount().catch(() => {});
  }
});

test("Dialog handles Escape, onEscape override, closeDisabled, and forced browser close recovery", async () => {
  const harness = createDialogHarness();
  let closeCalls = 0;
  let escapeCalls = 0;

  try {
    await harness.render(
      createElement(
        Dialog,
        {
          label: "Step viewer",
          onClose: () => {
            closeCalls += 1;
          },
          onEscape: () => {
            escapeCalls += 1;
          },
        },
        createElement("p", null, "Nested screen"),
      ),
    );

    const dialog = harness.findDialog();
    assert.equal(dialog.getAttribute("class"), "ui-dialog ui-dialog--md");
    assert.equal(dialog.getAttribute("aria-label"), "Step viewer");

    const cancelEvent = harness.dispatch(dialog, "cancel", { bubbles: false });
    assert.equal(cancelEvent.defaultPrevented, true, "cancel event must always call preventDefault()");
    assert.equal(escapeCalls, 1, "onEscape override must handle cancel events");
    assert.equal(closeCalls, 0);

    // Block dismissal while busy
    await harness.render(
      createElement(
        Dialog,
        {
          label: "Step viewer",
          closeDisabled: true,
          onClose: () => {
            closeCalls += 1;
          },
          onEscape: () => {
            escapeCalls += 1;
          },
        },
        createElement("p", null, "Saving..."),
      ),
    );

    harness.dispatch(dialog, "cancel", { bubbles: false });
    assert.equal(escapeCalls, 1, "closeDisabled must block Escape dismissal");
    assert.equal(closeCalls, 0);

    // Simulate Chromium CloseWatcher force-closing while closeDisabled is true
    dialog.open = false;
    harness.dispatch(dialog, "close", { bubbles: false });
    assert.equal(closeCalls, 0, "forced close while closeDisabled must not call onClose");
    assert.equal(dialog.open, true, "forced close while closeDisabled must re-open the modal");
    assert.equal(harness.showModalCalls.length, 2);

    // Allow dismissal again and verify unexpected native close syncs React
    await harness.render(
      createElement(
        Dialog,
        {
          label: "Step viewer",
          closeDisabled: false,
          onClose: () => {
            closeCalls += 1;
          },
        },
        createElement("p", null, "Ready"),
      ),
    );

    dialog.open = false;
    harness.dispatch(dialog, "close", { bubbles: false });
    assert.equal(closeCalls, 1, "unexpected native close while mounted must sync React via onClose");
  } finally {
    await harness.unmount();
  }
});

test("Dialog backdrop dismissal ignores clicks inside padded interior and drag-releases across the dialog edge", async () => {
  const harness = createDialogHarness({
    dialogRect: { left: 100, top: 80, right: 500, bottom: 400, width: 400, height: 320 },
  });
  let closeCalls = 0;

  try {
    await harness.render(
      createElement(
        Dialog,
        {
          label: "Padded dialog",
          onClose: () => {
            closeCalls += 1;
          },
        },
        createElement("button", { type: "button" }, "Inside"),
      ),
    );

    const dialog = harness.findDialog();
    const insideButton = findNodes(dialog, (n) => n.tagName === "BUTTON")[0];

    // 1. Clicking inside the dialog's own 24px padding (target === dialog, coords inside rect) must NOT dismiss.
    harness.dispatch(dialog, "pointerdown", { clientX: 112, clientY: 92 });
    harness.dispatch(dialog, "click", { clientX: 112, clientY: 92 });
    assert.equal(closeCalls, 0, "clicking inside padded dialog interior must not dismiss");

    // 2. Starting pointerdown inside the dialog and releasing on the backdrop must NOT dismiss.
    harness.dispatch(insideButton, "pointerdown", { clientX: 250, clientY: 200 });
    harness.dispatch(dialog, "click", { clientX: 20, clientY: 20 });
    assert.equal(closeCalls, 0, "drag-release from inside dialog to backdrop must not dismiss");

    // 3. Starting pointerdown on backdrop and releasing inside dialog must NOT dismiss.
    harness.dispatch(dialog, "pointerdown", { clientX: 20, clientY: 20 });
    harness.dispatch(dialog, "click", { clientX: 112, clientY: 92 });
    assert.equal(closeCalls, 0, "drag-release from backdrop into dialog interior must not dismiss");

    // 4. Clean backdrop pointerdown + click outside rect MUST dismiss.
    harness.dispatch(dialog, "pointerdown", { clientX: 20, clientY: 20 });
    harness.dispatch(dialog, "click", { clientX: 20, clientY: 20 });
    assert.equal(closeCalls, 1, "clean backdrop click outside dialog rect must invoke onClose");

    // 5. closeOnBackdrop={false} blocks backdrop clicks.
    await harness.render(
      createElement(
        Dialog,
        {
          label: "Strict dialog",
          closeOnBackdrop: false,
          onClose: () => {
            closeCalls += 1;
          },
        },
        createElement("p", null, "Confirm"),
      ),
    );
    harness.dispatch(dialog, "pointerdown", { clientX: 20, clientY: 20 });
    harness.dispatch(dialog, "click", { clientX: 20, clientY: 20 });
    assert.equal(closeCalls, 1, "closeOnBackdrop=false must block backdrop clicks");
  } finally {
    await harness.unmount();
  }
});

test("Dialog allows native bubble-phase click/pointerdown to reach document while isolating wheel/keydown/touch from React ancestors", async () => {
  const harness = createDialogHarness();
  const ancestorEvents = [];

  try {
    await harness.render(
      createElement(
        "div",
        {
          onKeyDown: () => ancestorEvents.push("keydown"),
          onWheel: () => ancestorEvents.push("wheel"),
          onTouchStart: () => ancestorEvents.push("touchstart"),
        },
        createElement(
          Dialog,
          {
            label: "Isolated dialog",
            onClose: () => {},
          },
          createElement("button", { type: "button" }, "Action"),
        ),
      ),
    );

    const dialog = harness.findDialog();
    const button = findNodes(dialog, (n) => n.tagName === "BUTTON")[0];
    const pointerDownEvent = harness.dispatch(button, "pointerdown", { clientX: 200, clientY: 200 });
    const clickEvent = harness.dispatch(button, "click", { clientX: 200, clientY: 200 });
    harness.dispatch(button, "keydown", { key: "a" });
    harness.dispatch(button, "wheel", { deltaY: 120 });
    harness.dispatch(button, "touchstart", {});

    assert.equal(pointerDownEvent.propagationStopped, false, "pointerdown inside Dialog must continue bubbling to document listeners");
    assert.equal(clickEvent.propagationStopped, false, "click inside Dialog must continue bubbling to document listeners (e.g. desktop link handler)");
    assert.deepEqual(ancestorEvents, [], "wheel/keydown/touch inside Dialog must not bubble to React ancestors");
  } finally {
    await harness.unmount();
  }
});

test("Dialog re-opens on next frame if parent declines a forced close, and cancels re-open on unmount", async () => {
  const harness = createDialogHarness();
  const prevRaf = globalThis.requestAnimationFrame;
  const prevCaf = globalThis.cancelAnimationFrame;
  let nextFrameId = 1;
  const scheduled = new Map();
  globalThis.requestAnimationFrame = (fn) => {
    const id = nextFrameId++;
    scheduled.set(id, fn);
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => {
    scheduled.delete(id);
  };

  let closeRequests = 0;

  try {
    await harness.render(
      createElement(
        Dialog,
        {
          label: "Dirty composer",
          onClose: () => {
            closeRequests += 1;
          },
        },
        createElement("p", null, "Unsaved draft"),
      ),
    );

    const dialog = harness.findDialog();
    assert.equal(harness.showModalCalls.length, 1);

    // Stale close event while dialog is already open is ignored.
    harness.dispatch(dialog, "close", { bubbles: false });
    assert.equal(closeRequests, 0, "stale close event while dialog.open is true must be ignored");

    // Simulate non-cancelable CloseWatcher double-Escape while parent keeps dialog mounted.
    dialog.open = false;
    harness.dispatch(dialog, "close", { bubbles: false });
    assert.equal(closeRequests, 1);
    assert.equal(scheduled.size, 1, "Dialog must schedule next-frame re-open if parent keeps it mounted");

    for (const [id, fn] of [...scheduled]) {
      scheduled.delete(id);
      fn(0);
    }
    assert.equal(dialog.open, true, "next-frame callback must re-open a still-mounted dialog");
    assert.equal(harness.showModalCalls.length, 2);

    // If the parent unmounts before the frame fires, the scheduled re-open is cancelled.
    dialog.open = false;
    harness.dispatch(dialog, "close", { bubbles: false });
    assert.equal(scheduled.size, 1);
    await harness.unmount();
    assert.equal(scheduled.size, 0, "unmounting must cancel any pending re-open frame");
  } finally {
    globalThis.requestAnimationFrame = prevRaf;
    globalThis.cancelAnimationFrame = prevCaf;
    await harness.unmount().catch(() => {});
  }
});

test("Guardrail: only src/primitives/dialog.tsx calls showModal() and modal <dialog> usage is standardized", () => {
  const allowedRawDialogFiles = new Set([
    "primitives/dialog.tsx",
    // Full-screen non-modal <dialog open> lightbox (explicitly avoids showModal() for fullscreen video).
    "media-lightbox.tsx",
  ]);

  const showModalViolations = [];
  const rawDialogViolations = [];

  for (const file of walkFiles(SRC_ROOT, [".ts", ".tsx"])) {
    const rel = relative(SRC_ROOT, file).replaceAll("\\", "/");
    const source = readFileSync(file, "utf8");
    // Strip block/line comments so JSDoc mentions like `<dialog>` are not flagged.
    const code = source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");

    if (rel !== "primitives/dialog.tsx" && /\.showModal\s*\(/.test(code)) {
      showModalViolations.push(rel);
    }
    if (!allowedRawDialogFiles.has(rel) && /<dialog(?:\s|>|$)/.test(code)) {
      rawDialogViolations.push(rel);
    }
  }

  assert.deepEqual(showModalViolations, [], `Modal dialogs must use <Dialog> instead of direct showModal(): ${showModalViolations.join(", ")}`);
  assert.deepEqual(rawDialogViolations, [], `Modal dialogs must use <Dialog> instead of raw <dialog>: ${rawDialogViolations.join(", ")}`);
});

test("Guardrail: modal ::backdrop styling is centralized in primitives/dialog.css", () => {
  const allowedBackdropFiles = new Set([
    "primitives/dialog.css",
    // Full-screen media lightbox uses a near-opaque dark backdrop independent of modal dialogs.
    "client.css",
  ]);
  const violations = [];

  for (const file of walkFiles(SRC_ROOT, [".css"])) {
    const rel = relative(SRC_ROOT, file).replaceAll("\\", "/");
    const css = readFileSync(file, "utf8");
    const matches = [...css.matchAll(/([^\n{}]*::backdrop)/g)].map((m) => m[1].trim());
    if (matches.length === 0) continue;

    if (!allowedBackdropFiles.has(rel)) {
      violations.push(`${rel}: ${matches.join(", ")}`);
    } else if (rel === "client.css") {
      for (const selector of matches) {
        if (!selector.includes(".photo-viewer::backdrop")) {
          violations.push(`${rel}: unexpected backdrop rule ${selector}`);
        }
      }
    }
  }

  assert.deepEqual(violations, [], `Modal ::backdrop styles belong in src/primitives/dialog.css: ${violations.join("; ")}`);
});

test("Guardrail: primitives/dialog.tsx stays domain-agnostic and dialog.css defines shell, dark, mobile, and reduced-motion rules", () => {
  const source = readFileSync(resolve(SRC_ROOT, "primitives/dialog.tsx"), "utf8");
  assert.doesNotMatch(source, /connection\.ts|session\.ts|@agent-wechat\/shared/);

  const css = readFileSync(resolve(SRC_ROOT, "primitives/dialog.css"), "utf8");
  assert.match(css, /dialog\.ui-dialog\s*\{/);
  assert.match(css, /\.dark\s+dialog\.ui-dialog\s*\{/);
  assert.match(css, /dialog\.ui-dialog:not\(\[open\]\)\s*\{\s*display:\s*none;/);
  assert.match(css, /dialog\.ui-dialog::backdrop\s*\{/);
  assert.match(css, /\.dark\s+dialog\.ui-dialog::backdrop\s*\{/);
  assert.match(css, /dialog\.ui-dialog\.ui-dialog--peeking::backdrop\s*\{/);
  assert.match(css, /@media \(max-width:\s*640px\)/);
  assert.match(css, /@media \(prefers-reduced-motion:\s*reduce\)/);
});

test("Dialog: peeking prop toggles ui-dialog--peeking class", async () => {
  const harness = createDialogHarness();
  try {
    await harness.render(createElement(Dialog, { open: true, onClose: () => {}, title: "Settings", peeking: false }, "Body"));
    const dialog = harness.findDialog();
    assert.ok(!dialog.getAttribute("class")?.includes("ui-dialog--peeking"));

    await harness.render(createElement(Dialog, { open: true, onClose: () => {}, title: "Settings", peeking: true }, "Body"));
    assert.ok(dialog.getAttribute("class")?.includes("ui-dialog--peeking"));
  } finally {
    await harness.unmount();
  }
});

test("Dialog ignores bubbling cancel events from descendant file inputs and isolates nested Dialog Escape/close", async () => {
  const harness = createDialogHarness();
  let outerClose = 0;
  let outerEscape = 0;
  let innerClose = 0;

  try {
    await harness.render(
      createElement(
        Dialog,
        {
          label: "Outer card",
          onClose: () => {
            outerClose += 1;
          },
          onEscape: () => {
            outerEscape += 1;
          },
        },
        createElement("input", { type: "file", "aria-label": "Choose file" }),
        createElement(
          Dialog,
          {
            label: "Inner image viewer",
            onClose: () => {
              innerClose += 1;
            },
          },
          createElement("p", null, "Full-size preview"),
        ),
      ),
    );

    const dialogs = findNodes(harness.doc.body, (node) => node.tagName === "DIALOG");
    assert.equal(dialogs.length, 2, "expected outer and inner <dialog> elements");
    const outerDialog = dialogs.find((node) => node.getAttribute("aria-label") === "Outer card");
    const innerDialog = dialogs.find((node) => node.getAttribute("aria-label") === "Inner image viewer");
    assert.ok(outerDialog && innerDialog, "both outer and inner dialogs must be mounted");
    const fileInput = findNodes(outerDialog, (node) => node.tagName === "INPUT" && (node.type === "file" || node.getAttribute("type") === "file"))[0];
    assert.ok(fileInput, "file input must be mounted inside outer dialog");

    // Cancelling the native file chooser fires a bubbling cancel event on the <input type="file">.
    const fileCancel = harness.dispatch(fileInput, "cancel", { bubbles: true });
    assert.equal(fileCancel.defaultPrevented, false, "file input cancel must not be prevented by Dialog");
    assert.equal(outerClose, 0, "cancelling a file chooser must not close the outer dialog");
    assert.equal(outerEscape, 0, "cancelling a file chooser must not trigger onEscape on the outer dialog");
    assert.equal(innerClose, 0);

    // Pressing Escape in the nested Dialog fires cancel on innerDialog; React portals bubble it up
    // through the React tree to outerDialog, which must ignore non-self targets.
    const innerCancel = harness.dispatch(innerDialog, "cancel", { bubbles: false });
    assert.equal(innerCancel.defaultPrevented, true, "inner Dialog must handle its own cancel event");
    assert.equal(innerClose, 1, "inner Dialog must close on its own Escape");
    assert.equal(outerClose, 0, "inner Dialog Escape must not close outer Dialog");
    assert.equal(outerEscape, 0, "inner Dialog Escape must not trigger outer onEscape");

    // Unexpected native close on innerDialog must also not bubble to outerDialog.
    innerDialog.open = false;
    harness.dispatch(innerDialog, "close", { bubbles: false });
    assert.equal(innerClose, 2);
    assert.equal(outerClose, 0, "inner Dialog close must not close outer Dialog");
  } finally {
    await harness.unmount().catch(() => {});
  }
});
