import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, join, relative, resolve } from "node:path";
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

const SRC_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../src");

function listCssFiles(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) listCssFiles(full, out);
    else if (entry.isFile() && entry.name.endsWith(".css")) out.push(full);
  }
  return out;
}

function getClassString(node) {
  return String(node?.className ?? node?.getAttribute?.("class") ?? "");
}

function hasClass(node, className) {
  return getClassString(node).split(/\s+/).filter(Boolean).includes(className);
}

function readAttrOrProp(node, name) {
  const attr = node?.getAttribute?.(name);
  if (attr !== null && attr !== undefined) return attr;
  if (node && Object.hasOwn(node, name) && node[name] !== undefined && node[name] !== "") {
    return String(node[name]);
  }
  return null;
}

function walkNodes(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) {
    walkNodes(child, predicate, out);
  }
  return out;
}

function findByTag(root, tagName) {
  const upper = tagName.toUpperCase();
  return walkNodes(root, (node) => node.tagName === upper);
}

function findByClass(root, className) {
  return walkNodes(root, (node) => hasClass(node, className));
}

function clickReactNode(node) {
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

function installDomExtras() {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const proto = Object.getPrototypeOf(doc.body);
  if (typeof proto.hasAttribute !== "function") {
    proto.hasAttribute = function hasAttribute(name) {
      return this._attrs.has(name);
    };
  }
  if (typeof proto.append !== "function") {
    proto.append = function append(...nodes) {
      for (const item of nodes) {
        const child = typeof item === "string" ? this.ownerDocument.createTextNode(item) : item;
        this.appendChild(child);
      }
    };
  }
  if (typeof proto.remove !== "function") {
    proto.remove = function remove() {
      this.parentNode?.removeChild(this);
    };
  }
  if (!Object.getOwnPropertyDescriptor(proto, "dataset")) {
    Object.defineProperty(proto, "dataset", {
      get() {
        const element = this;
        return new Proxy(
          {},
          {
            get(_target, prop) {
              if (typeof prop !== "string") return undefined;
              const attr = `data-${prop.replace(/[A-Z]/g, (m) => `-${m.toLowerCase()}`)}`;
              return element.getAttribute(attr) ?? undefined;
            },
            set(_target, prop, value) {
              if (typeof prop !== "string") return false;
              const attr = `data-${prop.replace(/[A-Z]/g, (m) => `-${m.toLowerCase()}`)}`;
              element.setAttribute(attr, String(value));
              return true;
            },
          },
        );
      },
    });
  }
  return doc;
}

test("IconButton and CloseButton apply standardized size, shape, variant, title, and ref forwarding", async () => {
  const doc = installDomExtras();
  const { CloseButton, IconButton } = await import("../src/primitives/icon-button.tsx");
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  const btnRef = createRef();
  let clicks = 0;

  try {
    await act(async () => {
      root.render(
        createElement(
          "div",
          null,
          createElement(CloseButton, {
            ref: btnRef,
            size: "sm",
            shape: "circle",
            variant: "overlay",
            className: "call-self-hide",
            label: "Hide self view",
            onClick: () => {
              clicks += 1;
            },
          }),
          createElement(IconButton, {
            icon: "close",
            size: "2xs",
            shape: "circle",
            label: "Remove tag",
            title: false,
          }),
        ),
      );
    });

    const buttons = findByTag(container, "button");
    assert.equal(buttons.length, 2);
    assert.equal(btnRef.current, buttons[0]);
    assert.equal(readAttrOrProp(buttons[0], "type"), "button");
    assert.equal(readAttrOrProp(buttons[0], "aria-label"), "Hide self view");
    assert.equal(readAttrOrProp(buttons[0], "title"), "Hide self view");
    assert.equal(getClassString(buttons[0]), "icon-btn icon-btn-sm icon-btn-circle icon-btn-overlay call-self-hide");
    const svgs0 = walkNodes(buttons[0], (n) => n.tagName === "SVG" && hasClass(n, "icon"));
    assert.equal(svgs0.length, 1);

    clickReactNode(buttons[0]);
    assert.equal(clicks, 1);

    assert.equal(readAttrOrProp(buttons[1], "aria-label"), "Remove tag");
    assert.equal(readAttrOrProp(buttons[1], "title"), null);
    assert.equal(getClassString(buttons[1]), "icon-btn icon-btn-2xs icon-btn-circle");
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

test("ProgressRing and PendingMessage decouple the spinning SVG arc from the stationary cancel icon", async () => {
  const doc = installDomExtras();
  const { PendingMessage } = await import("../src/pending-send.tsx");
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let cancelled = 0;

  try {
    await act(async () => {
      root.render(
        createElement(
          PendingMessage,
          {
            status: {
              kind: "sending",
              cancel: () => {
                cancelled += 1;
              },
            },
          },
          createElement("div", { className: "bubble" }, "Hello"),
        ),
      );
    });

    const [ring] = findByClass(container, "progress-ring");
    assert.ok(ring, "renders ProgressRing");
    assert.ok(hasClass(ring, "is-indeterminate"), "indeterminate when progress is omitted");
    assert.equal(findByTag(ring, "circle").length, 2, "renders track + arc SVG circles");
    const [center] = findByClass(ring, "progress-ring-center");
    assert.ok(center, "renders stationary center wrapper outside the spinning SVG");
    assert.equal(walkNodes(center, (n) => n.tagName === "SVG" && hasClass(n, "icon")).length, 1, "renders stationary close icon inside .progress-ring-center");

    const [slot] = findByClass(container, "pending-slot");
    const [cancelBtn] = findByTag(slot, "button");
    assert.equal(readAttrOrProp(cancelBtn, "aria-disabled"), null);
    clickReactNode(cancelBtn);
    assert.equal(cancelled, 1);

    await act(async () => {
      root.render(
        createElement(
          PendingMessage,
          {
            status: {
              kind: "sending",
              progress: 50,
            },
          },
          createElement("div", { className: "bubble" }, "Uploading"),
        ),
      );
    });

    const [determinateRing] = findByClass(container, "progress-ring");
    assert.equal(hasClass(determinateRing, "is-indeterminate"), false);
    assert.equal(findByClass(determinateRing, "progress-ring-center").length, 0);
    const [nextSlot] = findByClass(container, "pending-slot");
    const [disabledBtn] = findByTag(nextSlot, "button");
    assert.equal(readAttrOrProp(disabledBtn, "aria-disabled"), "true");
    const [progressbar] = walkNodes(container, (n) => readAttrOrProp(n, "role") === "progressbar");
    assert.equal(readAttrOrProp(progressbar, "aria-valuenow"), "50");
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

test("mentionNode uses an SVG close icon without altering serialized draft text", async () => {
  const doc = installDomExtras();
  const { editorDraft, mentionNode } = await import("../src/mention-editor-dom.ts");
  const editor = doc.createElement("div");
  const chip = mentionNode({ userId: "wxid_mei", label: "Mei", start: 3, end: 8 }, (node) => node.remove());
  editor.append(doc.createTextNode("Hi "), chip, doc.createTextNode("!"));

  const [removeBtn] = walkNodes(editor, (n) => n.tagName === "BUTTON" && hasClass(n, "inline-mention-remove"));
  assert.ok(removeBtn);
  assert.equal(walkNodes(removeBtn, (n) => n.tagName === "SVG" && hasClass(n, "icon")).length, 1, "uses SVG close icon instead of raw × glyph");
  assert.equal(removeBtn.textContent, "");

  const draft = editorDraft(editor);
  assert.equal(draft.text, "Hi @Mei\u2005!");
  assert.deepEqual(draft.tokens, [{ userId: "wxid_mei", label: "Mei", start: 3, end: 8 }]);
});

test("global CSS keeps padding: 0 on .icon-btn, flex-shrink: 0 on button SVGs, and guards .icon-btn:hover against disabled state", () => {
  const styleCss = readFileSync(join(SRC_ROOT, "style.css"), "utf8");
  const onboardingCss = readFileSync(join(SRC_ROOT, "onboarding.css"), "utf8");
  const iconButtonCss = readFileSync(join(SRC_ROOT, "primitives/icon-button.css"), "utf8");

  assert.match(styleCss, /button\s+svg\s*\{[^}]*flex-shrink\s*:\s*0\s*;/, "style.css sets flex-shrink: 0 on button svg");
  assert.match(styleCss, /\.icon-btn\s*\{[^}]*padding\s*:\s*0\s*;/, "style.css resets padding: 0 on .icon-btn");
  assert.match(iconButtonCss, /\.icon-btn\s*\{[^}]*padding\s*:\s*0\s*;/, "icon-button.css resets padding: 0 on .icon-btn");
  assert.doesNotMatch(styleCss, /\.icon-btn:hover\s*[,{]/, "style.css guards .icon-btn:hover with :not(:disabled)");
  assert.doesNotMatch(onboardingCss, /\.icon-btn:hover\s*[,{]/, "onboarding.css guards .icon-btn:hover with :not(:disabled)");

  for (const file of listCssFiles(SRC_ROOT)) {
    const rel = relative(SRC_ROOT, file);
    const css = readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const re = /([^{}@]+)\{([^{}]+)\}/g;
    let match = re.exec(css);
    while (match !== null) {
      const selector = match[1].trim().replace(/\s+/g, " ");
      const body = match[2].trim();
      const widthMatch = body.match(/(?:^|;|\s)width\s*:\s*(\d+(?:\.\d+)?)px/);
      if (widthMatch && Number(widthMatch[1]) <= 44) {
        const centersContent = /place-items\s*:\s*center|justify-content\s*:\s*center/.test(body);
        const isStandaloneButtonRule =
          centersContent &&
          /(?:^|\s|>)(?:button|\.[a-z0-9-]+-(?:btn|close|remove|hide|clear|hangup|expand|add))(?:\s|:|$)/i.test(selector) &&
          !selector.includes(".icon-btn");
        if (isStandaloneButtonRule) {
          assert.match(body, /\bpadding(?:-inline|-left)?\s*:\s*0\b/, `${rel} ("${selector}") sets fixed width <= 44px without padding: 0 or .icon-btn`);
        }
      }
      match = re.exec(css);
    }
  }
});
