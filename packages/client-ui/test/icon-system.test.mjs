import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";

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

const { Button, ICON_NAMES, Icon, LUCIDE_ICONS, Logo, MOMENTS_ICON_PATH, Story } = await import("../src/ui.tsx");

function classTokens(markup) {
  const match = markup.match(/<svg\b[^>]*\bclass="([^"]*)"/);
  assert.ok(match, `expected <svg> with class attribute, got: ${markup}`);
  return match[1].split(/\s+/).filter(Boolean);
}

test("every IconName renders an accessible <svg> with the .icon class", () => {
  assert.ok(ICON_NAMES.length >= 60, `expected full icon registry, got ${ICON_NAMES.length}`);

  // All keys supported before the Lucide migration (plus heart/heart-filled) must remain supported.
  const requiredKeys = [
    "chat",
    "people",
    "moments",
    "search",
    "plus",
    "more",
    "panel",
    "bell",
    "check",
    "chevron",
    "down",
    "back",
    "close",
    "attach",
    "smile",
    "image",
    "image-off",
    "send",
    "file",
    "download",
    "reply",
    "play",
    "pause",
    "logout",
    "leaf",
    "refresh",
    "sun",
    "server",
    "help",
    "settings",
    "recall",
    "zoom-in",
    "zoom-out",
    "reset-zoom",
    "cloud-download",
    "bell-off",
    "unpin",
    "pin",
    "mention",
    "info",
    "alert",
    "phone",
    "phone-off",
    "phone-incoming",
    "video",
    "video-off",
    "mic",
    "mic-off",
    "volume",
    "volume-off",
    "maximize",
    "minimize",
    "pip",
    "user-plus",
    "sliders",
    "message-square",
    "eye",
    "forward",
    "list-ordered",
    "qr-code",
    "copy",
    "folder",
    "folder-output",
    "bookmark",
    "heart",
    "heart-filled",
  ];
  for (const key of requiredKeys) {
    assert.ok(ICON_NAMES.includes(key), `missing expected IconName key: ${key}`);
  }

  for (const name of ICON_NAMES) {
    const markup = renderToStaticMarkup(createElement(Icon, { name }));
    assert.match(markup, /^<svg\b/, `expected <svg> root for "${name}"`);
    assert.match(markup, /<\/svg>$/, `expected closing </svg> for "${name}"`);
    assert.match(markup, /\baria-hidden="true"/, `expected aria-hidden="true" for "${name}"`);
    const tokens = classTokens(markup);
    assert.ok(tokens.includes("icon"), `expected .icon class on "${name}", got: ${tokens.join(" ")}`);
  }
});

test("every LUCIDE_ICONS entry renders a Lucide SVG with stroke-based styling", () => {
  for (const name of Object.keys(LUCIDE_ICONS)) {
    const markup = renderToStaticMarkup(createElement(Icon, { name }));
    const tokens = classTokens(markup);
    assert.ok(tokens.includes("lucide"), `expected lucide class on "${name}"`);
    assert.match(markup, /\bfill="none"/, `expected outline fill="none" on "${name}"`);
    assert.match(markup, /\bstroke-width="1\.7"/, `expected stroke-width="1.7" on "${name}"`);
  }
});

test("Icon preserves optional extra className alongside .icon", () => {
  const lucideMarkup = renderToStaticMarkup(createElement(Icon, { name: "refresh", className: "is-spinning" }));
  assert.ok(classTokens(lucideMarkup).includes("icon"));
  assert.ok(classTokens(lucideMarkup).includes("is-spinning"));

  const momentsMarkup = renderToStaticMarkup(createElement(Icon, { name: "moments", className: "rail-mark" }));
  assert.ok(classTokens(momentsMarkup).includes("icon"));
  assert.ok(classTokens(momentsMarkup).includes("rail-mark"));
});

test("heart-filled preserves filled appearance while heart stays outlined", () => {
  const filled = renderToStaticMarkup(createElement(Icon, { name: "heart-filled" }));
  assert.ok(classTokens(filled).includes("icon"));
  assert.ok(classTokens(filled).includes("lucide-heart"));
  assert.match(filled, /\baria-hidden="true"/);
  assert.match(filled, /\bfill="currentColor"/);

  const outline = renderToStaticMarkup(createElement(Icon, { name: "heart" }));
  assert.match(outline, /\bfill="none"/);

  const styleCss = readFileSync(new URL("../src/style.css", import.meta.url), "utf8");
  assert.match(styleCss, /svg\.icon\[fill="currentColor"\]\s*\{\s*fill:\s*currentColor;/);
});

test("moments keeps the bespoke WeChat camera-aperture SVG mark", () => {
  const markup = renderToStaticMarkup(createElement(Icon, { name: "moments" }));
  const tokens = classTokens(markup);
  assert.deepEqual(tokens, ["icon"]);
  assert.match(markup, /\baria-hidden="true"/);
  assert.match(markup, /\bviewBox="0 0 24 24"/);
  assert.ok(markup.includes(`d="${MOMENTS_ICON_PATH}"`), "expected bespoke Moments aperture path");
  assert.equal(Object.hasOwn(LUCIDE_ICONS, "moments"), false);
});

test("Logo remains the bespoke brand mark and Story uses Lucide arrows for external links", () => {
  const logoMarkup = renderToStaticMarkup(createElement(Logo));
  assert.match(logoMarkup, /\bviewBox="0 0 32 32"/);
  assert.match(logoMarkup, /\baria-hidden="true"/);
  assert.doesNotMatch(logoMarkup, /\blucide\b/);

  const storyMarkup = renderToStaticMarkup(createElement(Story));
  const linkArrows = storyMarkup.match(/lucide-arrow-up-right/g) ?? [];
  assert.equal(linkArrows.length, 2);
  assert.doesNotMatch(storyMarkup, /viewBox="0 0 16 16"/);
});

test("Button preserves its props signature and unknown icons fall back to chat", () => {
  const buttonMarkup = renderToStaticMarkup(
    createElement(Button, {
      icon: "close",
      label: "Close panel",
      className: "extra-btn",
      disabled: true,
      onClick: () => {},
    }),
  );
  assert.match(buttonMarkup, /^<button\b[^>]*class="icon-btn extra-btn"/);
  assert.match(buttonMarkup, /\baria-label="Close panel"/);
  assert.match(buttonMarkup, /\bdisabled=""/);
  assert.match(buttonMarkup, /lucide-x/);

  const fallbackMarkup = renderToStaticMarkup(createElement(Icon, { name: "unknown-legacy-icon" }));
  const chatMarkup = renderToStaticMarkup(createElement(Icon, { name: "chat" }));
  assert.equal(fallbackMarkup, chatMarkup);
  // Prototype keys must not resolve to inherited Object.prototype properties.
  assert.equal(renderToStaticMarkup(createElement(Icon, { name: "constructor" })), chatMarkup);
  assert.equal(renderToStaticMarkup(createElement(Icon, { name: "toString" })), chatMarkup);
});

test("every static Icon and Button name referenced across client-ui src exists in ICON_NAMES", () => {
  const srcRoot = fileURLToPath(new URL("../src", import.meta.url));
  const known = new Set(ICON_NAMES);
  const stack = [srcRoot];
  while (stack.length > 0) {
    const dir = stack.pop();
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        stack.push(full);
      } else if (/\.(ts|tsx)$/.test(entry.name)) {
        const source = readFileSync(full, "utf8");
        for (const match of source.matchAll(/<(?:Icon|Button)\b[^>]*\b(?:name|icon)="([^"]+)"/g)) {
          assert.ok(known.has(match[1]), `unknown icon "${match[1]}" referenced in ${full}`);
        }
      }
    }
  }
});

test("sticker keyboard move buttons use Lucide icons instead of raw arrow glyphs", () => {
  const stickersSource = readFileSync(new URL("../src/stickers.tsx", import.meta.url), "utf8");
  const moveSectionMatch = stickersSource.match(/<div className="sticker-keyboard-move">[\s\S]*?<\/div>/);
  assert.ok(moveSectionMatch, "expected .sticker-keyboard-move container in stickers.tsx");
  const moveSection = moveSectionMatch[0];
  assert.doesNotMatch(moveSection, /[←→]/);
  assert.match(moveSection, /<Icon name="back" \/>/);
  assert.match(moveSection, /<Icon name="chevron" \/>/);
});
