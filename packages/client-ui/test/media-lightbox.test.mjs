import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, join, relative, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { getCenterPosition } from "react-zoom-pan-pinch";
import ts from "typescript";
import { evaluateLightboxIssues } from "../scenes/invariants.mjs";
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

/** Collect every `.css` file under `dir`. */
function listCssFiles(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) listCssFiles(full, out);
    else if (entry.isFile() && entry.name.endsWith(".css")) out.push(full);
  }
  return out;
}

/**
 * Minimal recursive CSS rule extractor that strips comments, descends into
 * nested at-rules (`@media`, `@supports`, `@layer`, ...), and returns flat
 * `{ context, selector, declarations }` entries.
 */
function parseCssRules(cssText, context = []) {
  const source = cssText.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules = [];
  let i = 0;
  let start = 0;

  while (i < source.length) {
    const ch = source[i];
    if (ch === '"' || ch === "'") {
      const quote = ch;
      i += 1;
      while (i < source.length && source[i] !== quote) {
        if (source[i] === "\\") i += 1;
        i += 1;
      }
      i += 1;
      continue;
    }
    if (ch === ";") {
      start = i + 1;
      i += 1;
      continue;
    }
    if (ch === "{") {
      const prelude = source.slice(start, i).trim();
      let depth = 1;
      let j = i + 1;
      while (j < source.length && depth > 0) {
        const c = source[j];
        if (c === '"' || c === "'") {
          const quote = c;
          j += 1;
          while (j < source.length && source[j] !== quote) {
            if (source[j] === "\\") j += 1;
            j += 1;
          }
        } else if (c === "{") {
          depth += 1;
        } else if (c === "}") {
          depth -= 1;
          if (depth === 0) break;
        }
        j += 1;
      }
      const body = source.slice(i + 1, j);
      if (prelude.startsWith("@")) {
        if (!/^@(keyframes|font-face|property)\b/i.test(prelude)) {
          rules.push(...parseCssRules(body, [...context, prelude]));
        }
      } else if (prelude) {
        const declarations = parseDeclarations(body);
        for (const selector of splitTopLevel(prelude, ",")) {
          if (selector) rules.push({ context, selector, declarations });
        }
      }
      i = j + 1;
      start = i;
      continue;
    }
    i += 1;
  }
  return rules;
}

function splitTopLevel(input, delimiter) {
  const parts = [];
  let paren = 0;
  let bracket = 0;
  let start = 0;
  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i];
    if (ch === "(") paren += 1;
    else if (ch === ")") paren = Math.max(0, paren - 1);
    else if (ch === "[") bracket += 1;
    else if (ch === "]") bracket = Math.max(0, bracket - 1);
    else if (ch === delimiter && paren === 0 && bracket === 0) {
      parts.push(input.slice(start, i).trim());
      start = i + 1;
    }
  }
  parts.push(input.slice(start).trim());
  return parts.filter(Boolean);
}

function parseDeclarations(body) {
  const decls = [];
  for (const part of splitTopLevel(body, ";")) {
    const colon = part.indexOf(":");
    if (colon <= 0) continue;
    const property = part.slice(0, colon).trim().toLowerCase();
    const value = part.slice(colon + 1).trim();
    if (property && value) decls.push({ property, value });
  }
  return decls;
}

/** Extract the subject (rightmost) compound selector after the last top-level combinator. */
function subjectCompoundSelector(selector) {
  let paren = 0;
  let bracket = 0;
  let lastSplit = -1;
  for (let i = 0; i < selector.length; i += 1) {
    const ch = selector[i];
    if (ch === "(") paren += 1;
    else if (ch === ")") paren = Math.max(0, paren - 1);
    else if (ch === "[") bracket += 1;
    else if (ch === "]") bracket = Math.max(0, bracket - 1);
    else if (paren === 0 && bracket === 0 && (ch === " " || ch === "\t" || ch === "\n" || ch === ">" || ch === "+" || ch === "~")) {
      lastSplit = i;
    }
  }
  return selector.slice(lastSplit + 1).trim();
}

function hasClassToken(compound, className) {
  const escaped = className.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`\\.${escaped}(?![A-Za-z0-9_-])`).test(compound);
}

/** True when a selector targets the `react-zoom-pan-pinch` TransformComponent wrapper element itself. */
function targetsImageTransformWrapper(selector) {
  const subject = subjectCompoundSelector(selector);
  if (hasClassToken(subject, "photo-image-stage") || hasClassToken(subject, "react-transform-wrapper")) {
    return true;
  }
  if (hasClassToken(subject, "photo-stage") && !hasClassToken(subject, "photo-video-stage")) {
    return true;
  }
  return false;
}

const FORBIDDEN_WRAPPER_BOX_PROPS = new Set([
  "padding",
  "padding-top",
  "padding-right",
  "padding-bottom",
  "padding-left",
  "padding-inline",
  "padding-inline-start",
  "padding-inline-end",
  "padding-block",
  "padding-block-start",
  "padding-block-end",
  "border",
  "border-width",
  "border-top",
  "border-right",
  "border-bottom",
  "border-left",
  "border-top-width",
  "border-right-width",
  "border-bottom-width",
  "border-left-width",
  "border-inline",
  "border-inline-width",
  "border-inline-start",
  "border-inline-start-width",
  "border-inline-end",
  "border-inline-end-width",
  "border-block",
  "border-block-width",
  "border-block-start",
  "border-block-start-width",
  "border-block-end",
  "border-block-end-width",
]);

function isZeroBoxDeclaration(property, value) {
  const cleaned = value
    .replace(/!important/gi, "")
    .trim()
    .toLowerCase();
  if (property.startsWith("padding")) {
    return cleaned.split(/\s+/).every((token) => /^0(?:[a-z%]+)?$/.test(token));
  }
  // border / border-*-width
  if (cleaned === "none" || cleaned === "0") return true;
  const tokens = cleaned.split(/\s+/);
  return tokens.includes("none") || tokens.every((token) => /^0(?:[a-z%]+)?$/.test(token));
}

function findTransformWrapperBoxViolations(cssText, label = "<inline>") {
  const violations = [];
  for (const rule of parseCssRules(cssText)) {
    if (!targetsImageTransformWrapper(rule.selector)) continue;
    for (const decl of rule.declarations) {
      if (!FORBIDDEN_WRAPPER_BOX_PROPS.has(decl.property)) continue;
      if (isZeroBoxDeclaration(decl.property, decl.value)) continue;
      const where = rule.context.length ? `${rule.context.join(" > ")} :: ${rule.selector}` : rule.selector;
      violations.push(`${label}: "${where}" sets ${decl.property}: ${decl.value}`);
    }
  }
  return violations;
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

function installLightboxDom(doc) {
  const FakeNodeProto = Object.getPrototypeOf(doc.body);
  if (typeof FakeNodeProto.querySelector !== "function") FakeNodeProto.querySelector = () => null;
  if (typeof FakeNodeProto.contains !== "function") FakeNodeProto.contains = () => false;
  if (typeof FakeNodeProto.focus !== "function") FakeNodeProto.focus = () => {};
  if (!Object.hasOwn(FakeNodeProto, "clientWidth")) {
    Object.defineProperties(FakeNodeProto, {
      clientWidth: { value: 1128, configurable: true },
      clientHeight: { value: 650, configurable: true },
      offsetWidth: { value: 1128, configurable: true },
      offsetHeight: { value: 650, configurable: true },
    });
  }
  if (!doc.head) {
    doc.head = doc.createElement("head");
    doc.documentElement.appendChild(doc.head);
  }
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  if (typeof doc.getElementsByTagName !== "function") {
    doc.getElementsByTagName = (tag) => (String(tag).toUpperCase() === "HEAD" ? [doc.head] : []);
  }
  if (typeof globalThis.window.addEventListener !== "function") {
    globalThis.window.addEventListener = () => {};
    globalThis.window.removeEventListener = () => {};
  }
  if (typeof globalThis.ResizeObserver !== "function") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof globalThis.matchMedia !== "function") {
    globalThis.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  }
}

test("CSS wrapper-box invariant checker catches padding/border on TransformComponent wrapper and permits zero or descendant rules", () => {
  const sample = `
    .photo-viewer-body.has-arrows .photo-stage { padding: 0 76px; }
    @media (max-width: 640px) {
      .photo-image-stage { padding-left: 46px; border: 1px solid #fff; }
    }
    .photo-stage.react-transform-wrapper { padding: 0; border: 0; }
    .photo-stage.photo-video-stage { padding: 0 12px; }
    .photo-stage .bubble.viewer-media { padding: 12px 16px; }
  `;
  const violations = findTransformWrapperBoxViolations(sample, "sample.css");
  assert.equal(violations.length, 3);
  assert.match(violations[0], /\.photo-viewer-body\.has-arrows \.photo-stage.*padding: 0 76px/);
  assert.match(violations[1], /max-width: 640px.*padding-left: 46px/);
  assert.match(violations[2], /max-width: 640px.*border: 1px solid #fff/);
});

test("no client-ui CSS rule applies non-zero padding or border to the react-zoom-pan-pinch wrapper (.photo-stage)", () => {
  const violations = [];
  for (const file of listCssFiles(SRC_ROOT)) {
    const rel = relative(SRC_ROOT, file);
    violations.push(...findTransformWrapperBoxViolations(readFileSync(file, "utf8"), rel));
  }
  assert.deepEqual(
    violations,
    [],
    "TransformComponent's wrapper (.photo-stage / .photo-image-stage / .react-transform-wrapper) must keep zero padding and border so react-zoom-pan-pinch centering and pan bounds stay aligned; apply arrow-clearance padding on .photo-viewer-body.has-arrows instead.",
  );
});

test("client.css places arrow-clearance padding on .photo-viewer-body.has-arrows for desktop, narrow, and coarse pointer", () => {
  const rules = parseCssRules(readFileSync(join(SRC_ROOT, "client.css"), "utf8"));
  const arrowBodyPadding = rules
    .filter((rule) => rule.selector === ".photo-viewer-body.has-arrows")
    .flatMap((rule) =>
      rule.declarations.filter((decl) => decl.property === "padding").map((decl) => ({ context: rule.context.join(" > "), value: decl.value })),
    );
  assert.deepEqual(arrowBodyPadding, [
    { context: "", value: "0 76px" },
    { context: "@media (max-width: 640px)", value: "0 46px" },
    { context: "@media (pointer: coarse)", value: "0" },
  ]);
});

test("react-zoom-pan-pinch getCenterPosition returns 0 offset only when wrapper.clientWidth === content.offsetWidth", () => {
  const unpadded = getCenterPosition(1, { clientWidth: 1128, clientHeight: 650 }, { offsetWidth: 1128, offsetHeight: 650 });
  assert.deepEqual(unpadded, { scale: 1, positionX: 0, positionY: 0 });

  // Regression reference: padding: 0 76px on the border-box wrapper makes clientWidth include
  // padding while content.offsetWidth is W - 152, causing a +76px translate on top of padding-left.
  const padded = getCenterPosition(1, { clientWidth: 1280, clientHeight: 650 }, { offsetWidth: 1128, offsetHeight: 650 });
  assert.equal(padded.positionX, 76);
});

test("MediaLightbox multi-image carousel mounts .has-arrows on .photo-viewer-body outside TransformComponent wrapper", async () => {
  const doc = ensureFakeDom();
  installLightboxDom(doc);
  const { MediaLightbox } = await import("../src/media-lightbox.tsx");

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(
        createElement(MediaLightbox, {
          open: true,
          items: [{ id: "img-1" }, { id: "img-2" }, { id: "img-3" }],
          index: 1,
          getKey: (item) => item.id,
          isImage: () => true,
          getItemLabel: (_item, position) => `Photo ${position + 1}`,
          headerInfo: createElement("strong", null, "Carousel"),
          renderStage: (item) => createElement("img", { className: "media-preview", src: `blob:${item.id}`, alt: "" }),
          renderThumbnail: (item) => createElement("img", { src: `blob:${item.id}`, alt: "" }),
          canPrevious: true,
          canNext: true,
          onMove: () => {},
          onSelect: () => {},
          onClose: () => {},
        }),
      );
    });

    const body = findByClass(doc.body, "photo-viewer-body");
    assert.equal(body.length, 1);
    assert.ok(
      String(body[0].getAttribute("class") ?? "")
        .split(/\s+/)
        .includes("has-arrows"),
    );
    assert.equal(findByClass(body[0], "photo-stage").length, 1);
    assert.equal(findByClass(body[0], "photo-image-stage").length, 1);
    assert.equal(findByClass(body[0], "photo-transform").length, 1);
    assert.equal(findByClass(body[0], "photo-previous").length, 1);
    assert.equal(findByClass(body[0], "photo-next").length, 1);
    assert.equal(findByClass(doc.body, "photo-thumbnail").length, 3);
  } finally {
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("evaluateLightboxIssues passes centered unpadded carousel and catches +76px wrapper-padding shift", () => {
  const centered = {
    head: { x: 0, y: 0, width: 1280, height: 60, right: 1280, bottom: 60 },
    body: { x: 0, y: 60, width: 1280, height: 648, right: 1280, bottom: 708 },
    thumbs: { x: 0, y: 708, width: 1280, height: 92, right: 1280, bottom: 800 },
    prev: { x: 24, y: 352, width: 44, height: 64, right: 68, bottom: 416 },
    next: { x: 1212, y: 352, width: 44, height: 64, right: 1256, bottom: 416 },
    media: { x: 154, y: 60, width: 972, height: 648, right: 1126, bottom: 708 },
    wrapper: {
      paddingTop: 0,
      paddingRight: 0,
      paddingBottom: 0,
      paddingLeft: 0,
      borderTop: 0,
      borderRight: 0,
      borderBottom: 0,
      borderLeft: 0,
      clientWidth: 1128,
      contentOffsetWidth: 1128,
      clientHeight: 648,
      contentOffsetHeight: 648,
      contentShiftX: 0,
      contentShiftY: 0,
    },
  };
  assert.deepEqual(evaluateLightboxIssues(centered), []);

  const shifted = {
    ...centered,
    media: { x: 230, y: 60, width: 972, height: 648, right: 1202, bottom: 708 },
    wrapper: {
      ...centered.wrapper,
      paddingLeft: 76,
      paddingRight: 76,
      clientWidth: 1280,
      contentOffsetWidth: 1128,
      contentShiftX: 76,
    },
  };
  const issues = evaluateLightboxIssues(shifted);
  assert.ok(issues.some((m) => m.includes("shifted +76.0px horizontally")));
  assert.ok(issues.some((m) => m.includes("non-zero padding")));
  assert.ok(issues.some((m) => m.includes("1280x648") && m.includes("1128x648")));

  // Video lightbox (wrapper: null) passes cleanly when centered.
  assert.deepEqual(evaluateLightboxIssues({ ...centered, wrapper: null }), []);

  // Missing .photo-transform, non-zero border, overlap, and vertical shift are caught.
  assert.ok(evaluateLightboxIssues({ ...centered, wrapper: { missingContent: true } }).some((m) => m.includes("missing .photo-transform")));
  const overlapping = {
    ...centered,
    media: { x: 50, y: 40, width: 1180, height: 680, right: 1230, bottom: 720 },
    wrapper: { ...centered.wrapper, borderLeft: 2 },
  };
  const overlapIssues = evaluateLightboxIssues(overlapping);
  assert.ok(overlapIssues.some((m) => m.includes("overlaps header")));
  assert.ok(overlapIssues.some((m) => m.includes("overlaps filmstrip")));
  assert.ok(overlapIssues.some((m) => m.includes("overlaps .photo-previous")));
  assert.ok(overlapIssues.some((m) => m.includes("overlaps .photo-next")));
  assert.ok(overlapIssues.some((m) => m.includes("vertically")));
  assert.ok(overlapIssues.some((m) => m.includes("non-zero border")));
});
