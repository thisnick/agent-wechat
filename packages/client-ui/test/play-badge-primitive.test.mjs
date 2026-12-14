import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { join, relative } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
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

const { PlayBadge } = await import("../src/primitives/play-badge.tsx");

const SRC_ROOT = fileURLToPath(new URL("../src", import.meta.url));

function listFiles(dir, extension, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) listFiles(full, extension, out);
    else if (entry.name.endsWith(extension)) out.push(full);
  }
  return out;
}

async function renderPlayBadge(props) {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(createElement(PlayBadge, props));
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

test("PlayBadge renders default md size, decorative aria-hidden, and filled Lucide Play SVG", async () => {
  const view = await renderPlayBadge({});
  try {
    assert.equal(view.span.tagName, "SPAN");
    const classes = (view.span.getAttribute("class") ?? "").split(/\s+/);
    assert.ok(classes.includes("ui-play-badge"));
    assert.ok(classes.includes("ui-play-badge--md"));
    assert.equal(view.span.getAttribute("aria-hidden"), "true");

    const svg = view.span.childNodes.find((child) => child.tagName?.toUpperCase() === "SVG");
    assert.ok(svg, "PlayBadge must render a Lucide Play <svg>");
    assert.equal(svg.getAttribute("fill"), "currentColor");
    assert.equal(svg.getAttribute("width"), "18");
    assert.equal(svg.getAttribute("height"), "18");
    assert.equal(svg.getAttribute("aria-hidden"), "true");
  } finally {
    await view.unmount();
  }
});

test("PlayBadge supports xs, sm, md, and lg presets, custom className, and aria-hidden override", () => {
  const expectedIcons = {
    xs: 10,
    sm: 14,
    md: 18,
    lg: 22,
  };

  for (const [size, iconSize] of Object.entries(expectedIcons)) {
    const html = renderToStaticMarkup(createElement(PlayBadge, { size, className: "custom-hook" }));
    assert.match(html, new RegExp(`<span class="ui-play-badge ui-play-badge--${size} custom-hook" aria-hidden="true">`));
    assert.match(html, new RegExp(`<svg[^>]*width="${iconSize}"[^>]*height="${iconSize}"[^>]*fill="currentColor"`));
  }

  const visibleHtml = renderToStaticMarkup(createElement(PlayBadge, { "aria-hidden": false }));
  assert.match(visibleHtml, /<span class="ui-play-badge ui-play-badge--md" aria-hidden="false">/);
});

test("primitives/play-badge.css defines circular overlay geometry, dark mode, presets, optical shift, and reduced-motion", () => {
  const css = readFileSync(join(SRC_ROOT, "primitives/play-badge.css"), "utf8");
  assert.match(css, /\.ui-play-badge\s*\{[^}]*border-radius:\s*50%;/);
  assert.match(css, /\.ui-play-badge\s*\{[^}]*flex-shrink:\s*0;/);
  assert.match(css, /\.ui-play-badge\s*\{[^}]*pointer-events:\s*none;/);
  assert.match(css, /\.dark\s+\.ui-play-badge\s*\{/);
  assert.match(css, /\.dark\s+\.ui-play-badge\.ui-play-badge--xs\s*\{[^}]*background-color:/);

  for (const size of ["xs", "sm", "md", "lg"]) {
    assert.match(css, new RegExp(`\\.ui-play-badge\\.ui-play-badge--${size}\\s*\\{`));
    assert.match(css, new RegExp(`\\.ui-play-badge\\.ui-play-badge--${size}\\s*>\\s*svg\\s*\\{[^}]*translateX\\(`));
  }

  assert.match(
    css,
    /@media\s*\(\s*prefers-reduced-motion:\s*reduce\s*\)\s*\{\s*\.ui-play-badge\s*\{[^}]*--ui-play-badge-hover-scale:\s*1\s*;[^}]*transition:\s*none\s*;/,
  );
});

test("primitives/play-badge.tsx stays domain-agnostic", () => {
  const tsx = readFileSync(join(SRC_ROOT, "primitives/play-badge.tsx"), "utf8");
  assert.doesNotMatch(tsx, /@agent-wechat\/shared/);
  assert.doesNotMatch(tsx, /connection\.ts|session\.ts/);
});

test("client-ui stylesheets and components have no duplicate bespoke play-circle badges", () => {
  const cssFiles = listFiles(SRC_ROOT, ".css");
  const duplicateCssRules = [];
  const unguardedHoverRules = [];

  const migratedClassTokenRe = /\.(video-play|shared-link-play|moments-video-play|moments-notice-thumb-play|fav-video-play-btn|fav-row-thumb-play)\b/;
  const duplicatePropsRe = /(?:border-radius:\s*(?:50%|999px)|(?:^|[\s;])(?:width|height|padding-left)\s*:)/;
  const cssRuleRe = /([^{}@]+)\{([^{}]*)\}/g;

  for (const file of cssFiles) {
    const rel = relative(SRC_ROOT, file).replace(/\\/g, "/");
    if (rel === "primitives/play-badge.css") continue;
    const content = readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

    for (const match of content.matchAll(cssRuleRe)) {
      const selectorText = match[1].trim();
      const body = match[2];
      const selectors = selectorText
        .split(",")
        .map((part) => part.trim())
        .filter(Boolean);

      if (duplicatePropsRe.test(body)) {
        for (const selector of selectors) {
          const hit = selector.match(migratedClassTokenRe);
          if (hit) {
            duplicateCssRules.push(`${rel}: ${selector}`);
          }
        }
      }

      if (/var\(--ui-play-badge-hover-(?:scale|bg)\)/.test(body)) {
        for (const selector of selectors) {
          if (!/:hover:not\(:disabled\)/.test(selector)) {
            unguardedHoverRules.push(`${rel}: ${selector}`);
          }
        }
      }
    }
  }

  assert.deepEqual(duplicateCssRules, [], "bespoke circular play badge CSS rules found outside primitives/play-badge.css");
  assert.deepEqual(unguardedHoverRules, [], "play badge hover rules must guard with :hover:not(:disabled)");

  const tsxFiles = listFiles(SRC_ROOT, ".tsx");
  const legacyMarkup = [];
  const legacyElementRe =
    /<[a-z]+\b[^>]*className=(?:["'][^"']*|{`[^`]*)\b(video-play|shared-link-play|moments-video-play|moments-notice-thumb-play|fav-video-play-btn|fav-row-thumb-play)\b/g;

  for (const file of tsxFiles) {
    const rel = relative(SRC_ROOT, file).replace(/\\/g, "/");
    if (rel === "primitives/play-badge.tsx") continue;
    const content = readFileSync(file, "utf8");
    for (const match of content.matchAll(legacyElementRe)) {
      legacyMarkup.push(`${rel}: .${match[1]}`);
    }
  }

  assert.deepEqual(legacyMarkup, [], "bespoke play badge markup should use <PlayBadge>");
});
