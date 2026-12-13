import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { join, relative } from "node:path";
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

const { Spinner } = await import("../src/primitives/spinner.tsx");

const SRC_ROOT = fileURLToPath(new URL("../src", import.meta.url));

function listFiles(dir, extension, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) listFiles(full, extension, out);
    else if (entry.name.endsWith(extension)) out.push(full);
  }
  return out;
}

/** Extract `@keyframes <name> { ... }` blocks with balanced brace matching. */
function extractKeyframes(css) {
  const blocks = [];
  const headerRe = /@keyframes\s+([A-Za-z0-9_-]+)\s*\{/g;
  for (let match = headerRe.exec(css); match; match = headerRe.exec(css)) {
    const name = match[1];
    let depth = 1;
    let index = match.index + match[0].length;
    while (index < css.length && depth > 0) {
      if (css[index] === "{") depth += 1;
      else if (css[index] === "}") depth -= 1;
      index += 1;
    }
    blocks.push({ name, body: css.slice(match.index + match[0].length, index - 1) });
  }
  return blocks;
}

async function renderSpinner(props) {
  const doc = ensureFakeDom();
  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(createElement(Spinner, props));
  });
  const span = host.childNodes[0];
  return {
    span,
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      doc.body.removeChild(host);
    },
  };
}

test("Spinner renders default size, tone, and decorative aria-hidden semantics", async () => {
  const view = await renderSpinner({});
  try {
    assert.equal(view.span.tagName, "SPAN");
    const classes = (view.span.getAttribute("class") ?? "").split(/\s+/);
    assert.ok(classes.includes("ui-spinner"));
    assert.ok(classes.includes("ui-spinner--sm"));
    assert.ok(classes.includes("ui-spinner--tone-current"));
    assert.equal(view.span.getAttribute("aria-hidden"), "true");
    assert.equal(view.span.getAttribute("role"), null);
    assert.equal(view.span.getAttribute("aria-label"), null);
  } finally {
    await view.unmount();
  }
});

test("Spinner supports every size, tone, custom className, and inline style", async () => {
  const sizes = ["xs", "sm", "md", "lg"];
  const tones = ["current", "accent", "light"];
  for (const size of sizes) {
    for (const tone of tones) {
      const view = await renderSpinner({
        size,
        tone,
        className: "custom-hook",
        style: { opacity: 0.5 },
      });
      try {
        const classes = (view.span.getAttribute("class") ?? "").split(/\s+/);
        assert.ok(classes.includes("ui-spinner"));
        assert.ok(classes.includes(`ui-spinner--${size}`), `missing size class for ${size}`);
        assert.ok(classes.includes(`ui-spinner--tone-${tone}`), `missing tone class for ${tone}`);
        assert.ok(classes.includes("custom-hook"));
        assert.equal(String(view.span.style.opacity), "0.5");
      } finally {
        await view.unmount();
      }
    }
  }
});

test("Spinner switches to role=status and aria-label when non-empty label is provided", async () => {
  const labeled = await renderSpinner({ label: "Loading messages" });
  try {
    assert.equal(labeled.span.getAttribute("role"), "status");
    assert.equal(labeled.span.getAttribute("aria-label"), "Loading messages");
    assert.equal(labeled.span.getAttribute("aria-hidden"), null);
  } finally {
    await labeled.unmount();
  }

  const blank = await renderSpinner({ label: "   " });
  try {
    assert.equal(blank.span.getAttribute("aria-hidden"), "true");
    assert.equal(blank.span.getAttribute("role"), null);
    assert.equal(blank.span.getAttribute("aria-label"), null);
  } finally {
    await blank.unmount();
  }
});

test("primitives/spinner.css defines single rotation keyframes, presets, and reduced-motion rule", () => {
  const css = readFileSync(join(SRC_ROOT, "primitives/spinner.css"), "utf8");
  assert.match(css, /@keyframes\s+ui-spinner-rotate\b/);
  for (const size of ["xs", "sm", "md", "lg"]) {
    assert.match(css, new RegExp(`\\.ui-spinner--${size}\\b`));
  }
  for (const tone of ["current", "accent", "light"]) {
    assert.match(css, new RegExp(`\\.ui-spinner--tone-${tone}\\b`));
  }
  assert.match(css, /@media\s*\(\s*prefers-reduced-motion:\s*reduce\s*\)/);
  assert.match(css, /animation:\s*none\s*;/);
});

test("client-ui CSS has no duplicate 360-degree spin keyframes or bespoke border-ring spinners", () => {
  const cssFiles = listFiles(SRC_ROOT, ".css");
  const spinKeyframes = [];
  const forbiddenSelectors = [];

  const legacyBorderRingRe =
    /(?:^|[\s,}])\.(media-spinner|pin-spinner|contact-save-spinner|group-qr-spinner|infinite-scroll-spinner|fav-spin|moments-spinner|spinner)\s*\{[^}]*(?:border-radius:\s*50%|animation:)/gm;
  const hookBorderRingRe = /(?:^|[\s,}])\.(media-frame-spinner|pull-to-refresh-spinner)\s*\{[^}]*(?:border-radius:\s*50%|border-top-color:)/gm;

  for (const file of cssFiles) {
    const rel = relative(SRC_ROOT, file).replace(/\\/g, "/");
    const content = readFileSync(file, "utf8");

    for (const kf of extractKeyframes(content)) {
      if (/\brotateZ?\s*\(\s*(?:360deg|1turn)\s*\)|\brotate:\s*(?:360deg|1turn)\b/.test(kf.body)) {
        spinKeyframes.push({ rel, name: kf.name, content });
      }
    }

    if (rel !== "primitives/spinner.css") {
      for (const match of content.matchAll(legacyBorderRingRe)) {
        forbiddenSelectors.push(`${rel}: .${match[1]}`);
      }
      for (const match of content.matchAll(hookBorderRingRe)) {
        forbiddenSelectors.push(`${rel}: .${match[1]}`);
      }
    }
  }

  // Only `primitives/spinner.css` (`ui-spinner-rotate`) may define a spin `@keyframes`,
  // plus the legacy `media-spin` in `client.css` solely while `.pending-ring.indeterminate` still uses it.
  const unexpectedKeyframes = spinKeyframes.filter(({ rel, name, content }) => {
    if (rel === "primitives/spinner.css" && name === "ui-spinner-rotate") return false;
    if (rel === "client.css" && name === "media-spin" && /\.pending-ring\.indeterminate\b/.test(content)) return false;
    return true;
  });

  assert.deepEqual(
    unexpectedKeyframes.map(({ rel, name }) => `${rel}: @keyframes ${name}`),
    [],
    "duplicate spin @keyframes found outside primitives/spinner.css",
  );
  assert.deepEqual(forbiddenSelectors, [], "bespoke border-ring spinner CSS rules found outside primitives/spinner.css");

  const tsxFiles = listFiles(SRC_ROOT, ".tsx");
  const loader2Usages = [];
  for (const file of tsxFiles) {
    const content = readFileSync(file, "utf8");
    if (/\bLoader2\b/.test(content)) {
      loader2Usages.push(relative(SRC_ROOT, file).replace(/\\/g, "/"));
    }
  }
  assert.deepEqual(loader2Usages, [], "Loader2 spinner icon usages should be migrated to <Spinner>");
});
