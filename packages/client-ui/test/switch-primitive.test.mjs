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
const { Switch } = await import("../src/primitives/switch.tsx");

function listFiles(dir, extension, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) listFiles(full, extension, out);
    else if (entry.isFile() && entry.name.endsWith(extension)) out.push(full);
  }
  return out;
}

function getClasses(node) {
  return String(node?.className ?? node?.getAttribute?.("class") ?? "")
    .split(/\s+/)
    .filter(Boolean);
}

function walkNodes(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) {
    walkNodes(child, predicate, out);
  }
  return out;
}

function clickReactNode(node) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const onClick = propsKey ? node[propsKey]?.onClick : undefined;
  assert.equal(typeof onClick, "function", "expected React onClick handler on button");
  onClick({
    type: "click",
    target: node,
    currentTarget: node,
    defaultPrevented: false,
    preventDefault() {
      this.defaultPrevented = true;
    },
    stopPropagation() {},
  });
}

async function mountSwitch(props) {
  const doc = ensureFakeDom();
  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(createElement(Switch, props));
  });
  return {
    host,
    button() {
      return host.childNodes[0];
    },
    async rerender(nextProps) {
      await act(async () => {
        root.render(createElement(Switch, nextProps));
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      doc.body.removeChild(host);
    },
  };
}

test("Switch renders accessible role=switch, aria-checked, id, label, and triggers onChange/onToggle", async () => {
  const changes = [];
  let toggles = 0;
  const view = await mountSwitch({
    id: "mute-switch",
    label: "Mute notifications",
    checked: false,
    className: "custom-switch",
    onChange: (next) => changes.push(next),
    onToggle: () => {
      toggles += 1;
    },
  });
  try {
    const btn = view.button();
    assert.equal(btn.tagName, "BUTTON");
    assert.equal(btn.getAttribute("type"), "button");
    assert.equal(btn.getAttribute("id"), "mute-switch");
    assert.equal(btn.getAttribute("role"), "switch");
    assert.equal(btn.getAttribute("aria-checked"), "false");
    assert.equal(btn.getAttribute("aria-label"), "Mute notifications");
    assert.ok(getClasses(btn).includes("ui-switch"));
    assert.ok(getClasses(btn).includes("custom-switch"));
    assert.ok(!getClasses(btn).includes("is-checked"));

    const tracks = walkNodes(btn, (n) => getClasses(n).includes("ui-switch-track"));
    assert.equal(tracks.length, 1);
    assert.equal(tracks[0].getAttribute("aria-hidden"), "true");
    assert.equal(walkNodes(tracks[0], (n) => getClasses(n).includes("ui-switch-thumb")).length, 1);

    await act(async () => {
      clickReactNode(btn);
    });
    assert.deepEqual(changes, [true]);
    assert.equal(toggles, 1);

    await view.rerender({
      id: "mute-switch",
      label: "Mute notifications",
      checked: true,
      className: "custom-switch",
      onChange: (next) => changes.push(next),
      onToggle: () => {
        toggles += 1;
      },
    });
    assert.equal(btn.getAttribute("aria-checked"), "true");
    assert.ok(getClasses(btn).includes("is-checked"));

    await act(async () => {
      clickReactNode(btn);
    });
    assert.deepEqual(changes, [true, false]);
    assert.equal(toggles, 2);
  } finally {
    await view.unmount();
  }
});

test("Switch supports tone=destructive, disabled, and ref forwarding", async () => {
  const ref = createRef();
  let changed = 0;
  const view = await mountSwitch({
    ref,
    checked: true,
    tone: "destructive",
    disabled: true,
    "aria-labelledby": "block-label",
    onChange: () => {
      changed += 1;
    },
    onToggle: () => {
      changed += 1;
    },
  });
  try {
    const btn = view.button();
    assert.equal(ref.current, btn, "ref must forward directly to the underlying button element");
    assert.equal(btn.getAttribute("role"), "switch");
    assert.equal(btn.getAttribute("aria-checked"), "true");
    assert.equal(btn.getAttribute("aria-labelledby"), "block-label");
    assert.notEqual(btn.getAttribute("disabled"), null);
    assert.ok(getClasses(btn).includes("ui-switch--destructive"));
    assert.ok(getClasses(btn).includes("is-checked"));

    await act(async () => {
      clickReactNode(btn);
    });
    assert.equal(changed, 0, "disabled switch must not fire onChange or onToggle");
  } finally {
    await view.unmount();
  }
});

test("Switch preserves aria-disabled click passthrough while suppressing onChange/onToggle", async () => {
  const ref = createRef();
  let popoverToggles = 0;
  let stateChanges = 0;
  const view = await mountSwitch({
    ref,
    checked: false,
    "aria-disabled": "true",
    "aria-labelledby": "fold-label",
    "aria-describedby": "fold-reason",
    onClick: () => {
      popoverToggles += 1;
    },
    onChange: () => {
      stateChanges += 1;
    },
    onToggle: () => {
      stateChanges += 1;
    },
  });
  try {
    const btn = view.button();
    assert.equal(ref.current, btn);
    assert.equal(btn.getAttribute("role"), "switch");
    assert.equal(btn.getAttribute("aria-checked"), "false");
    assert.equal(btn.getAttribute("aria-disabled"), "true");
    assert.equal(btn.getAttribute("disabled"), null);

    await act(async () => {
      clickReactNode(btn);
    });
    assert.equal(popoverToggles, 1, "onClick still runs for aria-disabled switches (e.g. help popover)");
    assert.equal(stateChanges, 0, "aria-disabled switch must not fire onChange or onToggle");
  } finally {
    await view.unmount();
  }
});

test("Switch supports unknown state, role=null, row children, and inline loading Spinner", async () => {
  let toggles = 0;
  const view = await mountSwitch({
    checked: true,
    unknown: true,
    label: "Pin chat (state unavailable)",
    disabled: true,
    onToggle: () => {
      toggles += 1;
    },
    children: createElement("span", null, "Pin chat"),
  });
  try {
    const btn = view.button();
    assert.equal(btn.getAttribute("role"), null, "unknown switch omits role=switch");
    assert.equal(btn.getAttribute("aria-checked"), null, "unknown switch omits aria-checked");
    assert.ok(getClasses(btn).includes("ui-switch--row"));
    assert.ok(getClasses(btn).includes("is-unknown"));
    assert.ok(!getClasses(btn).includes("is-checked"), "unknown switch does not apply is-checked");
    const unknownGlyph = walkNodes(btn, (n) => getClasses(n).includes("ui-switch-unknown"));
    assert.equal(unknownGlyph.length, 1);
    assert.equal(unknownGlyph[0].textContent, "−");

    await act(async () => {
      clickReactNode(btn);
    });
    assert.equal(toggles, 0);

    // Known row switch with loading Spinner grouped beside the track inside .ui-switch-control
    await view.rerender({
      checked: true,
      loading: true,
      label: "Pin chat",
      children: createElement("span", null, "Pin chat"),
    });
    assert.equal(btn.getAttribute("role"), "switch");
    assert.equal(btn.getAttribute("aria-checked"), "true");
    assert.equal(btn.childNodes.length, 2, "row switch keeps label and trailing .ui-switch-control as two flex children");
    const control = btn.childNodes[1];
    assert.ok(getClasses(control).includes("ui-switch-control"));
    assert.equal(walkNodes(control, (n) => getClasses(n).includes("ui-spinner")).length, 1);
    assert.equal(walkNodes(control, (n) => getClasses(n).includes("ui-switch-thumb")).length, 1);

    // Unsupported switch with role=null renders non-unknown thumb track without switch ARIA role
    await view.rerender({
      checked: false,
      unknown: false,
      role: null,
      "aria-disabled": "true",
      "aria-labelledby": "fold-label",
    });
    assert.equal(btn.getAttribute("role"), null);
    assert.equal(btn.getAttribute("aria-checked"), null);
    assert.ok(!getClasses(btn).includes("is-unknown"));
    assert.equal(walkNodes(btn, (n) => getClasses(n).includes("ui-switch-thumb")).length, 1);
  } finally {
    await view.unmount();
  }
});

test("primitives/switch.css covers tokens, dark mode, destructive tone, coarse touch targets, and reduced motion", () => {
  const css = readFileSync(join(SRC_ROOT, "primitives/switch.css"), "utf8");
  assert.match(css, /\.ui-switch-track\s*\{[\s\S]*?background:\s*var\(--line\)/);
  assert.match(css, /\.ui-switch\.is-checked\s+\.ui-switch-track\s*\{[\s\S]*?background:\s*var\(--accent\)/);
  assert.match(css, /\.ui-switch\.ui-switch--destructive\.is-checked\s+\.ui-switch-track\b/);
  assert.match(css, /\.dark\s+\.ui-switch\.ui-switch--destructive\.is-checked\s+\.ui-switch-track\b/);
  assert.match(css, /\.dark\s+\.ui-switch-thumb\b/);
  assert.match(css, /:hover:not\(:disabled\):not\(\[aria-disabled="true"\]\)/);
  assert.match(css, /@media\s*\(\s*pointer:\s*coarse\s*\)[\s\S]*?min-width:\s*44px;[\s\S]*?min-height:\s*44px;/);
  assert.match(css, /@media\s*\(\s*prefers-reduced-motion:\s*reduce\s*\)[\s\S]*?transition:\s*none;/);
});

test("client-ui has no duplicate bespoke switch track CSS or direct role=switch controls outside primitives/switch", () => {
  const cssFiles = listFiles(SRC_ROOT, ".css");
  const forbiddenCss = [];
  const bespokeSwitchCssPatterns = [
    { label: ".toggle-track", re: /(?:^|[^a-zA-Z0-9_-])\.toggle-track(?=$|[^a-zA-Z0-9_-])/m },
    { label: ".switch", re: /(?:^|[^a-zA-Z0-9_-])\.switch(?=$|[^a-zA-Z0-9_-])/m },
    { label: 'input[role="switch"]', re: /input\[role=["']switch["']\]/m },
    { label: ".contact-switch-destructive", re: /\.contact-switch-destructive\b/m },
    { label: ".contact-moments-options input", re: /\.contact-moments-options\s+input\b/m },
  ];

  for (const file of cssFiles) {
    const rel = relative(SRC_ROOT, file).replace(/\\/g, "/");
    if (rel === "primitives/switch.css") continue;
    const content = readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    for (const { label, re } of bespokeSwitchCssPatterns) {
      if (re.test(content)) {
        forbiddenCss.push(`${rel}: ${label}`);
      }
    }
  }
  assert.deepEqual(forbiddenCss, [], "bespoke switch track/thumb CSS found outside primitives/switch.css");

  const tsxFiles = listFiles(SRC_ROOT, ".tsx");
  const nonSwitchRoleSwitch = [];
  for (const file of tsxFiles) {
    const rel = relative(SRC_ROOT, file).replace(/\\/g, "/");
    if (rel === "primitives/switch.tsx") continue;
    const sourceText = readFileSync(file, "utf8");
    const sourceFile = ts.createSourceFile(file, sourceText, ts.ScriptTarget.ES2022, true, ts.ScriptKind.TSX);
    const containsSwitchRole = (node) => {
      if (ts.isStringLiteralLike(node) && node.text === "switch") return true;
      let found = false;
      ts.forEachChild(node, (child) => {
        if (!found && containsSwitchRole(child)) found = true;
      });
      return found;
    };
    const visit = (node) => {
      if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
        const tag = node.tagName.getText(sourceFile);
        if (tag !== "Switch") {
          for (const attr of node.attributes.properties) {
            if (ts.isJsxAttribute(attr) && attr.name.getText(sourceFile) === "role" && attr.initializer && containsSwitchRole(attr.initializer)) {
              nonSwitchRoleSwitch.push(`${rel}: <${tag} role="switch">`);
            }
          }
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(sourceFile);
  }
  assert.deepEqual(nonSwitchRoleSwitch, [], 'direct role="switch" elements outside primitives/switch.tsx should use <Switch>');
});
