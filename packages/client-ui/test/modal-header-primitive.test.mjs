import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement, createRef } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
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
const { ModalHeader } = await import("../src/primitives/modal-header.tsx");

function findNodes(root, predicate, out = []) {
  if (!root) return out;
  if (predicate(root)) out.push(root);
  for (const child of root.childNodes ?? []) {
    findNodes(child, predicate, out);
  }
  return out;
}

function mountHeader(props) {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const container = doc.createElement("div");
  const listeners = new Map();
  container.addEventListener = (type, fn) => {
    const list = listeners.get(type) ?? [];
    list.push(fn);
    listeners.set(type, list);
  };
  container.removeEventListener = (type, fn) => {
    const list = listeners.get(type);
    if (!list) return;
    const idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
  };
  doc.body.appendChild(container);
  const root = createRoot(container);

  function clickNode(target) {
    if (target.getAttribute("disabled") !== null) return;
    const event = {
      type: "click",
      target,
      currentTarget: container,
      bubbles: true,
      cancelable: true,
      defaultPrevented: false,
      preventDefault() {
        this.defaultPrevented = true;
      },
      stopPropagation() {},
      stopImmediatePropagation() {},
    };
    for (const fn of [...(listeners.get("click") ?? [])]) {
      fn.call(container, event);
    }
  }

  return {
    container,
    clickNode,
    async render(nextProps = props) {
      await act(async () => {
        root.render(createElement(ModalHeader, nextProps));
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    },
  };
}

test("ModalHeader renders title, titleId, default h2, and optional h3 headingLevel", () => {
  const defaultHtml = renderToStaticMarkup(createElement(ModalHeader, { title: "Settings", titleId: "settings-heading" }));
  assert.match(defaultHtml, /<header class="modal-header">/);
  assert.match(defaultHtml, /<h2 id="settings-heading" class="modal-header-title">Settings<\/h2>/);
  assert.doesNotMatch(defaultHtml, /modal-header-close/);
  assert.doesNotMatch(defaultHtml, /modal-header-subtitle/);
  assert.doesNotMatch(defaultHtml, /modal-header-actions/);

  const h3Html = renderToStaticMarkup(
    createElement(ModalHeader, { title: "Nested section", titleId: "nested-heading", headingLevel: "h3", className: "custom-head" }),
  );
  assert.match(h3Html, /<header class="modal-header custom-head">/);
  assert.match(h3Html, /<h3 id="nested-heading" class="modal-header-title">Nested section<\/h3>/);
});

test("ModalHeader renders subtitle, leading, and actions slots cleanly", () => {
  const html = renderToStaticMarkup(
    createElement(ModalHeader, {
      title: "Sticker packs",
      subtitle: "Preview or add curated packs",
      leading: createElement("button", { type: "button", className: "icon-btn", "aria-label": "Back" }, "Back"),
      actions: createElement("button", { type: "button", className: "extra-action" }, "Copy"),
      onClose: () => {},
      closeLabel: "Close stickers",
    }),
  );

  assert.match(html, /class="modal-header has-subtitle"/);
  assert.match(html, /<div class="modal-header-leading"><button type="button" class="icon-btn" aria-label="Back">Back<\/button><\/div>/);
  assert.match(html, /<div class="modal-header-subtitle">Preview or add curated packs<\/div>/);
  assert.match(
    html,
    /<div class="modal-header-actions"><button type="button" class="extra-action">Copy<\/button><button type="button" class="icon-btn modal-header-close" aria-label="Close stickers" title="Close stickers">/,
  );

  // Empty subtitle should not render an empty subtitle container or has-subtitle class.
  const emptySubtitleHtml = renderToStaticMarkup(createElement(ModalHeader, { title: "Only title", subtitle: "" }));
  assert.doesNotMatch(emptySubtitleHtml, /has-subtitle/);
  assert.doesNotMatch(emptySubtitleHtml, /modal-header-subtitle/);
});

test("ModalHeader wires onClose, closeDisabled, and closeButtonRef", async () => {
  let closeCount = 0;
  const closeRef = createRef();
  const mounted = mountHeader({
    title: "Group QR code",
    titleId: "qr-title",
    onClose: () => {
      closeCount += 1;
    },
    closeLabel: "Close group QR code",
    closeButtonRef: closeRef,
  });

  try {
    await mounted.render();
    const buttons = findNodes(mounted.container, (node) => node.tagName === "BUTTON");
    assert.equal(buttons.length, 1);
    const closeBtn = buttons[0];

    assert.equal(closeRef.current, closeBtn, "closeButtonRef must forward to the close button element");
    assert.equal(closeBtn.getAttribute("type"), "button");
    assert.equal(closeBtn.getAttribute("class"), "icon-btn modal-header-close");
    assert.equal(closeBtn.getAttribute("aria-label"), "Close group QR code");
    assert.equal(closeBtn.getAttribute("disabled"), null);

    await act(async () => {
      mounted.clickNode(closeBtn);
    });
    assert.equal(closeCount, 1);

    await mounted.render({
      title: "Group QR code",
      titleId: "qr-title",
      onClose: () => {
        closeCount += 1;
      },
      closeLabel: "Close group QR code",
      closeDisabled: true,
      closeButtonRef: closeRef,
    });
    assert.notEqual(closeBtn.getAttribute("disabled"), null);

    await act(async () => {
      mounted.clickNode(closeBtn);
    });
    assert.equal(closeCount, 1, "disabled close button must not invoke onClose");
  } finally {
    await mounted.unmount();
  }
});

test("ModalHeader close button CSS enforces centered 32x32 icon geometry", () => {
  const css = readFileSync(resolve(HERE, "../src/primitives/modal-header.css"), "utf8");
  const match = css.match(/\.icon-btn\.modal-header-close\s*\{([^}]*)\}/);
  assert.ok(match, "modal-header.css must define .icon-btn.modal-header-close");
  const body = match[1];
  assert.match(body, /display:\s*grid;/);
  assert.match(body, /place-items:\s*center;/);
  assert.match(body, /width:\s*32px;/);
  assert.match(body, /height:\s*32px;/);
  assert.match(body, /padding:\s*0;/);
  assert.match(body, /border-radius:\s*8px;/);
  assert.match(css, /\.icon-btn\.modal-header-close:disabled:hover[\s\S]*?background:\s*transparent;/);
  assert.match(css, /@media \(pointer: coarse\)[\s\S]*?\.icon-btn\.modal-header-close[\s\S]*?width:\s*44px;[\s\S]*?height:\s*44px;/);
});
