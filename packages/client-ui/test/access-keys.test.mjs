import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { NativeApiError } from "@agent-wechat/shared";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import {
  buildCliSnippet,
  buildCurlSnippet,
  classifyTokenStatus,
  computeExpiresAt,
  describeTokenAccounts,
  isTokenActive,
  maskTokenSecret,
  matchingPreset,
  orderScopes,
  slugifyTokenName,
  tokenFileName,
  validateTokenNameInput,
} from "../src/access-keys.ts";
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

const { SettingsAccessKeysTab } = await import("../src/settings-access-keys-tab.tsx");

function findNodes(root, predicate, out = []) {
  if (!root) return out;
  if (predicate(root)) out.push(root);
  for (const child of root.childNodes ?? []) {
    findNodes(child, predicate, out);
  }
  return out;
}

function reactProps(node) {
  const key = Object.keys(node).find((name) => name.startsWith("__reactProps$"));
  return key ? node[key] : undefined;
}

function createHarness() {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const prevCreateElement = doc.createElement;
  const prevClipboard = globalThis.navigator?.clipboard;

  const copied = [];
  if (!globalThis.navigator) {
    globalThis.navigator = {};
  }
  Object.defineProperty(globalThis.navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: async (value) => {
        copied.push(String(value));
      },
    },
  });

  const attachListeners = (node, map) => {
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

  const host = doc.createElement("div");
  const hostListeners = new Map();
  attachListeners(host, hostListeners);
  doc.body.appendChild(host);

  doc.createElement = (tag) => {
    const node = prevCreateElement(tag);
    node.isConnected = true;
    const listeners = new Map();
    attachListeners(node, listeners);
    node._listeners = listeners;
    node.focus = () => {
      doc.activeElement = node;
    };
    if (tag.toLowerCase() === "input") {
      node.type = "text";
      node.value = "";
      node.checked = false;
    }
    if (tag.toLowerCase() === "select") {
      node.value = "";
      Object.defineProperty(node, "options", {
        get() {
          return findNodes(node, (child) => child.tagName === "OPTION");
        },
      });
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
    for (const fn of [...(target._listeners?.get(type) ?? [])]) {
      event.currentTarget = target;
      fn.call(target, event);
    }
    if (event.bubbles !== false) {
      for (const fn of [...(hostListeners.get(type) ?? [])]) {
        event.currentTarget = host;
        fn.call(host, event);
      }
    }
    return event;
  }

  const root = createRoot(host);
  return {
    host,
    copied,
    dispatch,
    text() {
      return host.childNodes.map((child) => child.textContent).join("");
    },
    async render(element) {
      await act(async () => {
        root.render(element);
      });
    },
    async flush() {
      await act(async () => {
        await Promise.resolve();
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      host.parentNode?.removeChild(host);
      doc.createElement = prevCreateElement;
      Object.defineProperty(globalThis.navigator, "clipboard", {
        configurable: true,
        value: prevClipboard,
      });
    },
  };
}

function makeBaseProps(overrides = {}) {
  const accounts = [
    { id: "acc-1", alias: "Lin Wei", wxid: "wxid_linwei", nickname: "Lin Wei", authenticated: true, status: "ready" },
    { id: "acc-2", alias: "Work", wxid: "wxid_work", nickname: "Work", authenticated: false, status: "logged_out" },
  ];
  const calls = {
    tokens: 0,
    issue: [],
    revoke: [],
    switchHubs: 0,
    activeCounts: [],
  };
  const client = {
    tokens: async () => {
      calls.tokens += 1;
      return { items: [] };
    },
    issueToken: async (body) => {
      calls.issue.push(body);
      const now = Math.floor(Date.now() / 1000);
      return {
        token: `wxk_${"a".repeat(64)}`,
        grant: {
          id: "tok-new-1",
          name: body.name,
          accounts: body.accounts,
          scopes: body.scopes,
          expiresAt: body.expiresAt ?? null,
          revoked: false,
          tokenPrefix: "wxk_aaaaaaaa",
          createdAt: now,
        },
      };
    },
    revokeToken: async (id) => {
      calls.revoke.push(id);
      return { id, revoked: true };
    },
    ...(overrides.client ?? {}),
  };
  const connection = {
    endpoint: "http://127.0.0.1:6174",
    serverId: "srv-1",
    auth:
      overrides.auth === undefined
        ? { kind: "owner", canManageTokens: true, accounts: ["*"], scopes: ["read", "media", "send", "read-state", "login", "calls", "admin"] }
        : overrides.auth,
    session: { client },
  };
  const desktopStore = {
    settings: null,
    notice: "",
    error: "",
    busy: false,
    revealedKeyFor: () => null,
    toggleRevealKey: () => {},
    copyKey: () => {},
    exportKey: () => {},
  };
  return {
    calls,
    props: {
      connection,
      state: { connected: true, error: "", accounts, serverId: "srv-1" },
      hubLabel: "This device",
      activeAccountId: "acc-1",
      isLocalActive: false,
      desktopStore,
      onSwitchToHubs: () => {
        calls.switchHubs += 1;
      },
      onActiveCountChange: (count) => {
        calls.activeCounts.push(count);
      },
      ...(overrides.props ?? {}),
    },
  };
}

test("access-keys pure helpers classify status, match presets, compute expiry, validate names, and keep snippets secret-free", () => {
  const now = 1_800_000_000;
  assert.equal(classifyTokenStatus({ revoked: true, expiresAt: null }, now), "revoked");
  assert.equal(classifyTokenStatus({ revoked: false, expiresAt: now - 1 }, now), "expired");
  assert.equal(classifyTokenStatus({ revoked: false, expiresAt: now + 3 * 86400 }, now), "expiring_soon");
  assert.equal(classifyTokenStatus({ revoked: false, expiresAt: now + 30 * 86400 }, now), "active");
  assert.equal(classifyTokenStatus({ revoked: false, expiresAt: null }, now), "active");
  assert.equal(isTokenActive({ revoked: false, expiresAt: now + 3 * 86400 }, now), true);
  assert.equal(isTokenActive({ revoked: true, expiresAt: null }, now), false);

  assert.equal(matchingPreset(["read"]), "read");
  assert.equal(matchingPreset(["media", "read"]), "read-media");
  assert.equal(matchingPreset(["login", "media", "read", "read-state", "send"]), "agent");
  assert.equal(matchingPreset(["calls"]), "calls");
  assert.equal(matchingPreset(["read", "admin"]), "custom");
  assert.deepEqual(orderScopes(["admin", "read", "send", "read"]), ["read", "send", "admin"]);

  assert.equal(slugifyTokenName("  Webhook Reader #1  "), "webhook-reader-1");
  assert.equal(slugifyTokenName("!!!"), "access-key");
  assert.equal(tokenFileName("Daily Digest"), "agent-wechat-daily-digest.token");
  assert.equal(maskTokenSecret(`wxk_${"f".repeat(64)}`, "wxk_ffffffff"), `wxk_ffffffff${"•".repeat(32)}`);

  assert.deepEqual(computeExpiresAt("never", "", now), {});
  assert.equal(computeExpiresAt("7d", "", now).expiresAt, now + 7 * 86400);
  assert.equal(computeExpiresAt("30d", "", now).expiresAt, now + 30 * 86400);
  assert.equal(computeExpiresAt("90d", "", now).expiresAt, now + 90 * 86400);
  assert.equal(computeExpiresAt("1y", "", now).expiresAt, now + 365 * 86400);
  assert.ok(computeExpiresAt("custom", "2020-01-01", now).error);
  assert.ok(computeExpiresAt("custom", "bad-date", now).error);
  assert.ok((computeExpiresAt("custom", "2035-06-15", now).expiresAt ?? 0) > now);

  assert.ok(validateTokenNameInput("   "));
  assert.ok(validateTokenNameInput("a".repeat(129)));
  assert.ok(validateTokenNameInput("bad\u0007name"));
  assert.equal(validateTokenNameInput("Valid Key 名称"), null);

  const accounts = [{ id: "acc-1", alias: "Lin Wei" }];
  assert.equal(describeTokenAccounts(["*"], accounts), "All accounts (*)");
  assert.equal(describeTokenAccounts(["acc-1", "gone"], accounts), "Lin Wei, gone (removed)");

  const cli = buildCliSnippet("https://hub.example:6174", "Webhook Reader", ["acc-1"], ["read", "media"], accounts);
  assert.match(cli, /wx config servers add webhook-reader/);
  assert.match(cli, /--token-file \/path\/to\/agent-wechat-webhook-reader\.token/);
  assert.match(cli, /events watch --account acc-1/);
  assert.doesNotMatch(cli, /wxk_/);

  const curl = buildCurlSnippet("https://hub.example:6174/", "Webhook Reader", ["acc-1"], ["read"], accounts);
  assert.match(curl, /printf 'header = "Authorization: Bearer %s"\\n'/);
  assert.match(curl, /curl -K - "https:\/\/hub\.example:6174\/v1\/accounts\/acc-1\/events\/stream\?newest=true"/);
  assert.doesNotMatch(curl, /curl -H/);
  assert.doesNotMatch(curl, /[?&]token=/i);
  assert.doesNotMatch(curl, /wxk_/);

  const callsCli = buildCliSnippet("https://hub.example:6174", "Calls Bot", ["acc-1"], ["calls"], accounts);
  assert.match(callsCli, /calls status --account acc-1/);
  const callsCurl = buildCurlSnippet("https://hub.example:6174", "Calls Bot", ["acc-1"], ["calls"], accounts);
  assert.match(callsCurl, /curl -K - "https:\/\/hub\.example:6174\/v1\/accounts\/acc-1\/calls\/current"/);

  const sendOnlyCli = buildCliSnippet("https://hub.example:6174", "Notifier", ["acc-1"], ["send"], accounts);
  assert.match(sendOnlyCli, /wx config servers add notifier/);
  assert.doesNotMatch(sendOnlyCli, /\bstatus\b/);
  const sendOnlyCurl = buildCurlSnippet("https://hub.example:6174", "Notifier", ["acc-1"], ["send"], accounts);
  assert.doesNotMatch(sendOnlyCurl, /\/v1\/status/);
  assert.match(sendOnlyCurl, /curl -K - "https:\/\/hub\.example:6174\/v1\/accounts\/acc-1\/<endpoint>"/);
});

test("SettingsAccessKeysTab lists active and collapsed inactive keys and revokes with inline confirmation", async () => {
  const harness = createHarness();
  const now = Math.floor(Date.now() / 1000);
  const { props, calls } = makeBaseProps({
    client: {
      tokens: async () => ({
        items: [
          {
            id: "tok-active",
            name: "Webhook reader",
            accounts: ["acc-1"],
            scopes: ["read", "media"],
            expiresAt: null,
            revoked: false,
            tokenPrefix: "wxk_1a2b3c4d",
            createdAt: now - 3600,
            lastUsedAt: now - 120,
          },
          {
            id: "legacy-12345678",
            name: "Old script",
            accounts: ["*"],
            scopes: ["read"],
            expiresAt: null,
            revoked: true,
            revokedAt: now - 7200,
          },
        ],
      }),
    },
  });
  try {
    await harness.render(createElement(SettingsAccessKeysTab, props));
    await harness.flush();

    assert.ok(harness.text().includes("Webhook reader"));
    assert.ok(harness.text().includes("wxk_1a2b3c4d…"));
    assert.ok(harness.text().includes("Lin Wei"));
    assert.equal(harness.text().includes("Old script"), false, "revoked keys stay collapsed initially");
    assert.equal(calls.activeCounts.at(-1), 1);

    // Expanding inactive disclosure reveals legacy revoked token.
    const toggleBtn = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.includes("Show revoked & expired keys (1)"))[0];
    assert.ok(toggleBtn);
    await act(async () => {
      harness.dispatch(toggleBtn, "click");
    });
    assert.ok(harness.text().includes("Old script"));
    assert.ok(harness.text().includes("id:legacy-1…"));

    // Clicking Revoke opens inline confirmation; confirming revokes and decrements active count.
    const revokeBtn = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Revoke")[0];
    assert.ok(revokeBtn);
    await act(async () => {
      harness.dispatch(revokeBtn, "click");
    });
    assert.ok(harness.text().includes("Revoke “Webhook reader”?"));

    const confirmBtn = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Revoke key")[0];
    assert.ok(confirmBtn);
    await act(async () => {
      harness.dispatch(confirmBtn, "click");
    });
    await harness.flush();

    assert.deepEqual(calls.revoke, ["tok-active"]);
    assert.equal(calls.activeCounts.at(-1), 0);
    assert.ok(harness.text().includes("Revoked “Webhook reader”."));
  } finally {
    await harness.unmount();
  }
});

test("SettingsAccessKeysTab creates a scoped key, warns on admin scope, reveals secret once with unsaved-dismiss guard, and clears on Done", async () => {
  const harness = createHarness();
  const { props, calls } = makeBaseProps();
  try {
    await harness.render(createElement(SettingsAccessKeysTab, props));
    await harness.flush();

    assert.ok(harness.text().includes("No scoped access keys yet"));

    const openBtn = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.includes("New access key"))[0];
    assert.ok(openBtn);
    await act(async () => {
      harness.dispatch(openBtn, "click");
    });

    const form = findNodes(harness.host, (node) => node.tagName === "FORM")[0];
    assert.ok(form);

    // Submitting with empty name surfaces validation error without API call.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.ok(harness.text().includes("Enter a name for this access key."));
    assert.equal(calls.issue.length, 0);

    // Toggling admin checkbox displays warning banner.
    const adminLabel = findNodes(form, (node) => node.tagName === "LABEL" && node.textContent.includes("Account admin"))[0];
    const adminCheckbox = findNodes(adminLabel, (node) => node.tagName === "INPUT")[0];
    assert.ok(adminCheckbox);
    await act(async () => {
      adminCheckbox.checked = true;
      reactProps(adminCheckbox).onChange({ target: adminCheckbox });
    });
    assert.ok(harness.text().includes("Account admin includes all non-owner permissions"));

    // Selecting "Read & media" preset clears admin warning and sets [read, media].
    const presetBtn = findNodes(form, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Read & media")[0];
    assert.ok(presetBtn);
    await act(async () => {
      harness.dispatch(presetBtn, "click");
    });
    assert.equal(harness.text().includes("Account admin includes all non-owner permissions"), false);

    // Fill name and submit.
    const nameInput = findNodes(form, (node) => node.tagName === "INPUT" && node.getAttribute("placeholder")?.includes("Webhook reader"))[0];
    assert.ok(nameInput);
    await act(async () => {
      nameInput.value = "  Digest bot  ";
      reactProps(nameInput).onChange({ target: nameInput });
    });
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    await harness.flush();

    assert.equal(calls.issue.length, 1);
    assert.deepEqual(calls.issue[0], {
      name: "Digest bot",
      accounts: ["acc-1"],
      scopes: ["read", "media"],
    });
    assert.equal(calls.activeCounts.at(-1), 1);

    // Reveal card masks secret by default and does not leak secret into snippet.
    const secretInput = findNodes(harness.host, (node) => node.tagName === "INPUT" && node.getAttribute("aria-label") === "New access key")[0];
    assert.ok(secretInput);
    const fullSecret = `wxk_${"a".repeat(64)}`;
    assert.notEqual(secretInput.value, fullSecret);
    assert.ok(secretInput.value.startsWith("wxk_aaaaaaaa"));

    const snippetPre = findNodes(harness.host, (node) => node.tagName === "PRE")[0];
    assert.ok(snippetPre);
    assert.equal(snippetPre.textContent.includes(fullSecret), false);

    // Clicking Show reveals full secret; clicking Done before copy/save triggers dismiss guard.
    const showBtn = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Show")[0];
    await act(async () => {
      harness.dispatch(showBtn, "click");
    });
    assert.equal(secretInput.value, fullSecret);

    const doneBtn = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Done")[0];
    await act(async () => {
      harness.dispatch(doneBtn, "click");
    });
    assert.ok(harness.text().includes("Close without saving this key?"));

    const keepOpenBtn = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Keep open")[0];
    await act(async () => {
      harness.dispatch(keepOpenBtn, "click");
    });

    // Copy key via clipboard, then Done closes immediately without prompt and clears secret.
    const copyBtn = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.includes("Copy key"))[0];
    await act(async () => {
      harness.dispatch(copyBtn, "click");
    });
    await harness.flush();
    assert.deepEqual(harness.copied, [fullSecret]);

    const doneAfterCopy = findNodes(harness.host, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Done")[0];
    await act(async () => {
      harness.dispatch(doneAfterCopy, "click");
    });
    assert.equal(findNodes(harness.host, (node) => node.tagName === "INPUT" && node.getAttribute("aria-label") === "New access key").length, 0);
    assert.ok(harness.text().includes("Digest bot"));
  } finally {
    await harness.unmount();
  }
});

test("SettingsAccessKeysTab renders non-owner session view without calling GET /v1/tokens and degrades cleanly on 403", async () => {
  const harness = createHarness();
  try {
    const nonOwner = makeBaseProps({
      auth: {
        kind: "scoped",
        canManageTokens: false,
        tokenId: "tok-1",
        tokenName: "Read-only monitor",
        accounts: ["acc-1"],
        scopes: ["read"],
        expiresAt: null,
      },
    });
    await harness.render(createElement(SettingsAccessKeysTab, nonOwner.props));
    await harness.flush();

    assert.equal(nonOwner.calls.tokens, 0, "must not probe GET /v1/tokens when status.auth already says non-owner");
    assert.ok(harness.text().includes("Read-only monitor"));
    assert.ok(harness.text().includes("Owner access key required"));
    assert.equal(harness.text().includes("New access key"), false);

    // Older hub without status.auth that responds 403 degrades cleanly to non-owner notice.
    const legacy403 = makeBaseProps({
      auth: undefined,
      client: {
        tokens: async () => {
          throw new NativeApiError(403, "owner_token_required", "owner token required");
        },
      },
    });
    await harness.render(createElement(SettingsAccessKeysTab, legacy403.props));
    await harness.flush();

    assert.ok(harness.text().includes("Owner access key required"));
    assert.equal(harness.text().includes("Couldn’t load access keys"), false);
  } finally {
    await harness.unmount();
  }
});
