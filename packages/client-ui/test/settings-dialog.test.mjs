import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, relative, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { SKIP_PREVIEW_STORAGE_KEY } from "../src/calls/call-preferences.ts";
import { CHAT_FONT_SIZE_STORAGE_KEY, setChatFontSize } from "../src/chat-font-size.ts";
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
const { SettingsDialog } = await import("../src/settings-dialog.tsx");
const { HubAccessKeyCard, LocalHubTroubleshootBlock } = await import("../src/settings-local-daemon-card.tsx");

function walkFiles(dir, exts, out = []) {
  for (const entry of readdirSync(dir)) {
    const full = resolve(dir, entry);
    if (statSync(full).isDirectory()) walkFiles(full, exts, out);
    else if (exts.some((ext) => full.endsWith(ext))) out.push(full);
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

function createSettingsHarness() {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const prevCreateElement = doc.createElement;
  const prevGetElementById = doc.getElementById;
  const prevStorage = globalThis.localStorage;
  const prevIO = globalThis.IntersectionObserver;
  const prevAddListener = globalThis.addEventListener;
  const prevRemoveListener = globalThis.removeEventListener;
  doc.getElementById = (id) => findNodes(doc.body, (node) => node.getAttribute("id") === id)[0] ?? null;
  if (!("oninput" in doc)) doc.oninput = null;
  if (typeof globalThis.addEventListener !== "function") globalThis.addEventListener = () => {};
  if (typeof globalThis.removeEventListener !== "function") globalThis.removeEventListener = () => {};
  if (typeof globalThis.IntersectionObserver !== "function") {
    globalThis.IntersectionObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  const storageMap = new Map();
  globalThis.localStorage = {
    getItem: (key) => storageMap.get(String(key)) ?? null,
    setItem: (key, value) => {
      storageMap.set(String(key), String(value));
    },
    removeItem: (key) => {
      storageMap.delete(String(key));
    },
    clear: () => storageMap.clear(),
  };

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

  if (!doc.body._portalListeners) {
    doc.body._portalListeners = new Map();
    attachListenerMethods(doc.body, doc.body._portalListeners);
  }
  const bodyListeners = doc.body._portalListeners;
  const host = doc.createElement("div");
  const containerListeners = new Map();
  attachListenerMethods(host, containerListeners);
  doc.body.appendChild(host);

  doc.createElement = (tag) => {
    const node = prevCreateElement(tag);
    node.isConnected = true;
    const nodeListeners = new Map();
    attachListenerMethods(node, nodeListeners);
    node._listeners = nodeListeners;
    node.focus = () => {
      doc.activeElement = node;
    };
    node.scrollIntoView = () => {};
    node.scrollTo = () => {};
    if (tag.toLowerCase() === "input") {
      node.type = "text";
      node.value = "";
    }
    if (tag.toLowerCase() === "select") {
      Object.defineProperty(node, "options", {
        get() {
          return findNodes(node, (child) => child.tagName === "OPTION");
        },
      });
    }
    if (tag.toLowerCase() === "dialog") {
      node.open = false;
      node.getBoundingClientRect = () => ({ left: 80, top: 40, right: 860, bottom: 680, width: 780, height: 640 });
      node.showModal = () => {
        node.open = true;
        node.setAttribute("open", "");
      };
      node.close = () => {
        node.open = false;
        node.removeAttribute("open");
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
      for (const root of [host, doc.body]) {
        const map = root === host ? containerListeners : bodyListeners;
        const isInside = findNodes(root, (n) => n === target).length > 0;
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
    storageMap,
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
      doc.getElementById = prevGetElementById;
      if (prevStorage === undefined) delete globalThis.localStorage;
      else globalThis.localStorage = prevStorage;
      if (prevIO === undefined) delete globalThis.IntersectionObserver;
      else globalThis.IntersectionObserver = prevIO;
      if (prevAddListener === undefined) delete globalThis.addEventListener;
      else globalThis.addEventListener = prevAddListener;
      if (prevRemoveListener === undefined) delete globalThis.removeEventListener;
      else globalThis.removeEventListener = prevRemoveListener;
    },
  };
}

function makeSettingsProps(overrides = {}) {
  const accounts = [
    {
      id: "acc-1",
      alias: "Lin Wei",
      wxid: "wxid_linwei",
      nickname: "Lin Wei",
      authenticated: true,
      status: "ready",
    },
    {
      id: "acc-2",
      alias: "Spare",
      wxid: "wxid_spare",
      nickname: "Spare",
      authenticated: false,
      status: "logged_out",
    },
  ];
  const state = {
    connected: true,
    error: "",
    accounts,
    serverId: "srv-1",
    version: { backend: "native", version: "3.14.0" },
  };
  const calls = {
    clearCache: [],
    deactivate: [],
    removeAccount: [],
    logout: [],
  };
  const client = {
    accountSettings: async (accountId) => ({
      autoDownloadMaxBytes: accountId === "acc-1" ? 20 * 1024 * 1024 : 0,
    }),
    updateAccountSettings: async (_accountId, body) => ({
      autoDownloadMaxBytes: body.autoDownloadMaxBytes ?? 0,
    }),
    updateAccount: async () => ({}),
    operation: async () => ({ id: "op-logout", state: "succeeded" }),
    removeAccount: async (id, confirm) => {
      calls.removeAccount.push([id, confirm]);
      return {};
    },
    avatarUrl: () => "",
    tokens: async () => ({ items: [] }),
    issueToken: async (body) => ({
      token: `wxk_${"b".repeat(64)}`,
      grant: {
        id: "tok-settings-1",
        name: body.name,
        accounts: body.accounts,
        scopes: body.scopes,
        expiresAt: body.expiresAt ?? null,
        revoked: false,
        tokenPrefix: "wxk_bbbbbbbb",
        createdAt: Math.floor(Date.now() / 1000),
      },
    }),
  };
  const session = {
    client,
    subscribe: () => () => {},
    snapshot: () => ({ opening: false }),
    accounts: async () => accounts,
    deactivate: (id) => {
      calls.deactivate.push(id);
    },
    avatarUrl: () => "",
    tokens: async () => ({ items: [] }),
    issueToken: async (body) => ({
      token: `wxk_${"b".repeat(64)}`,
      grant: {
        id: "tok-settings-1",
        name: body.name,
        accounts: body.accounts,
        scopes: body.scopes,
        expiresAt: body.expiresAt ?? null,
        revoked: false,
        tokenPrefix: "wxk_bbbbbbbb",
        createdAt: Math.floor(Date.now() / 1000),
      },
    }),
  };
  const connection = {
    endpoint: "http://127.0.0.1:6174",
    serverId: "srv-1",
    name: "Local Hub",
    simulator: false,
    devHubs: [],
    token: "tok",
    local: false,
    connectionId: undefined,
    session,
    incomingMedia: { clear: () => {} },
    cache: {
      namespace: ["http://127.0.0.1:6174", "srv-1"],
      stats: async () => ({ bytes: 0, messages: 0, chats: 0, available: true }),
      clearAccount: async () => {},
    },
    clearCache: async (id) => {
      calls.clearCache.push(id);
    },
    logout: async (id) => {
      calls.logout.push(id);
      return { id: "op-logout" };
    },
    avatars: {
      subscribeKey: () => () => {},
      get: () => undefined,
      request: () => {},
      clear: () => {},
    },
    client,
  };
  return {
    calls,
    props: {
      connection,
      session,
      state,
      account: accounts[0],
      simulator: false,
      theme: "system",
      setTheme: () => {},
      onClose: () => {},
      onOpenAccount: () => {},
      onAddAccount: () => {},
      onConnect: () => {},
      disconnect: () => {},
      isLocalActive: false,
      localHubStatus: null,
      supportIssueUrl: "https://github.com/thisnick/agent-wechat/issues/new",
      ...overrides,
    },
  };
}

test("SettingsDialog renders a single 4-tab tablist, defaults to General with Calls preview switch, and supports arrow navigation", async () => {
  const harness = createSettingsHarness();
  try {
    await harness.render(createElement(SettingsDialog, makeSettingsProps().props));

    const dialog = harness.findDialog();
    assert.ok(dialog.getAttribute("class")?.includes("ui-dialog"));
    assert.ok(dialog.getAttribute("class")?.includes("settings-dialog"));
    assert.ok(dialog.getAttribute("aria-labelledby"), "SettingsDialog must bind aria-labelledby via ModalHeader");

    const tablists = findNodes(dialog, (node) => node.getAttribute("role") === "tablist");
    assert.equal(tablists.length, 1, "SettingsDialog must render exactly one role=tablist");

    const tabs = findNodes(tablists[0], (node) => node.getAttribute("role") === "tab");
    assert.equal(tabs.length, 4);
    assert.equal(tabs[0].getAttribute("aria-selected"), "true");
    assert.equal(tabs[1].getAttribute("aria-selected"), "false");
    assert.equal(tabs[2].getAttribute("aria-selected"), "false");
    assert.equal(tabs[3].getAttribute("aria-selected"), "false");

    // Calls preview switch defaults to ON (skipVideoPreview === false) and toggles localStorage.
    const previewSwitch = findNodes(
      dialog,
      (node) => node.getAttribute("role") === "switch" && node.getAttribute("aria-label") === "Camera preview before video calls",
    )[0];
    assert.ok(previewSwitch, "General tab must render the Camera preview before video calls switch");
    assert.equal(previewSwitch.getAttribute("aria-checked"), "true");

    await act(async () => {
      harness.dispatch(previewSwitch, "click");
    });
    assert.equal(previewSwitch.getAttribute("aria-checked"), "false");
    assert.equal(harness.storageMap.get(SKIP_PREVIEW_STORAGE_KEY), "1");

    await act(async () => {
      harness.dispatch(previewSwitch, "click");
    });
    assert.equal(previewSwitch.getAttribute("aria-checked"), "true");
    assert.equal(harness.storageMap.has(SKIP_PREVIEW_STORAGE_KEY), false);

    // About & support links live inside General.
    assert.ok(dialog.textContent.includes("Docs"));
    assert.ok(dialog.textContent.includes("Star on GitHub"));

    // Keyboard navigation advances tabs cleanly.
    await act(async () => {
      harness.dispatch(tabs[0], "keydown", { key: "ArrowDown" });
    });
    assert.equal(tabs[1].getAttribute("aria-selected"), "true");
    assert.equal(harness.doc.activeElement, tabs[1]);

    await act(async () => {
      harness.dispatch(tabs[1], "keydown", { key: "End" });
    });
    assert.equal(tabs[3].getAttribute("aria-selected"), "true");
    assert.equal(harness.doc.activeElement, tabs[3]);
    // Web Hubs tab always exposes Switch hub and a valid Connect hub form without nested buttons inside labels.
    assert.ok(dialog.textContent.includes("Switch hub"));
    const connectBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.includes("Connect hub"))[0];
    assert.ok(connectBtn, "Hubs tab must expose Connect hub toggle");
    await act(async () => {
      harness.dispatch(connectBtn, "click");
    });
    const labels = findNodes(dialog, (node) => node.tagName === "LABEL");
    for (const label of labels) {
      assert.equal(findNodes(label, (child) => child.tagName === "BUTTON").length, 0, "ConnectHubForm must never nest a <button> inside a <label>");
    }
  } finally {
    await harness.unmount();
  }
});

test("SettingsDialog opens Accounts tab pre-selected to any hub account and lets users switch inspected accounts", async () => {
  const harness = createSettingsHarness();
  try {
    await harness.render(
      createElement(
        SettingsDialog,
        makeSettingsProps({
          initialSection: "accounts",
          initialAccountId: "acc-2",
        }).props,
      ),
    );

    const dialog = harness.findDialog();
    const tabs = findNodes(dialog, (node) => node.getAttribute("role") === "tab");
    assert.equal(tabs[1].getAttribute("aria-selected"), "true");

    // Both accounts on the hub appear in the selectable list, with acc-2 selected.
    const accountButtons = findNodes(dialog, (node) => node.getAttribute("class")?.includes("settings-selectable-trigger"));
    assert.equal(accountButtons.length, 2);
    assert.equal(accountButtons[0].getAttribute("aria-pressed"), "false");
    assert.equal(accountButtons[1].getAttribute("aria-pressed"), "true");
    assert.ok(dialog.textContent.includes("Remove profile"), "signed-out selected account must expose Remove profile");
    assert.ok(dialog.textContent.includes("Local cache"));
    assert.equal(findNodes(dialog, (node) => node.getAttribute("class")?.includes("settings-group-scope")).length, 0);
    assert.equal(findNodes(dialog, (node) => node.getAttribute("class")?.includes("settings-rail-context")).length, 0);
    assert.ok(dialog.textContent.includes("Changes the account name used by the CLI and API"));
    assert.ok(dialog.textContent.includes("Runs on this hub."));

    // Clicking the first account switches the detail view to Lin Wei (signed in).
    await act(async () => {
      harness.dispatch(accountButtons[0], "click");
    });
    assert.equal(accountButtons[0].getAttribute("aria-pressed"), "true");
    assert.ok(dialog.textContent.includes("Sign out of WeChat"));
  } finally {
    await harness.unmount();
  }
});

test("SettingsDialog focusTroubleshoot opens directly on Hubs tab", async () => {
  const harness = createSettingsHarness();
  try {
    await harness.render(
      createElement(
        SettingsDialog,
        makeSettingsProps({
          focusTroubleshoot: true,
        }).props,
      ),
    );

    const dialog = harness.findDialog();
    const tabs = findNodes(dialog, (node) => node.getAttribute("role") === "tab");
    assert.equal(tabs[3].getAttribute("aria-selected"), "true");
  } finally {
    await harness.unmount();
  }
});

test("AccountSettings invokes sign-out handoff before session.accounts() refreshes and clears cache on removal", async () => {
  const harness = createSettingsHarness();
  const events = [];
  const { props, calls } = makeSettingsProps({
    initialSection: "accounts",
    initialAccountId: "acc-1",
    onActiveAccountSignOutPending: (account, pending) => events.push(["pending", account.id, pending]),
    onActiveAccountLeft: (account, reason) => events.push(["left", account.id, reason]),
  });
  props.session.accounts = async () => {
    events.push(["accounts-refresh"]);
    return props.state.accounts;
  };
  try {
    await harness.render(createElement(SettingsDialog, props));
    const dialog = harness.findDialog();

    const signOutBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Sign out")[0];
    assert.ok(signOutBtn, "signed-in account must render Sign out button");
    await act(async () => {
      harness.dispatch(signOutBtn, "click");
    });

    const confirmBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Sign out")[0];
    assert.ok(confirmBtn, "sign-out confirmation must render Sign out submit button");
    await act(async () => {
      harness.dispatch(confirmBtn, "click");
    });

    assert.deepEqual(events, [["pending", "acc-1", true], ["left", "acc-1", "signedOut"], ["accounts-refresh"]]);
    assert.deepEqual(calls.deactivate, ["acc-1"]);
  } finally {
    await harness.unmount();
  }
});

test("AccountSettings clears local cache before session.accounts() refreshes on profile removal", async () => {
  const harness = createSettingsHarness();
  const events = [];
  const { props, calls } = makeSettingsProps({
    initialSection: "accounts",
    initialAccountId: "acc-2",
  });
  props.connection.clearCache = async (id) => {
    calls.clearCache.push(id);
    events.push(["clear-cache", id]);
  };
  props.session.accounts = async () => {
    events.push(["accounts-refresh"]);
    return props.state.accounts.filter((item) => item.id !== "acc-2");
  };
  try {
    await harness.render(createElement(SettingsDialog, props));
    const dialog = harness.findDialog();

    const removeToggle = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Remove profile")[0];
    assert.ok(removeToggle, "signed-out account must render Remove profile button");
    await act(async () => {
      harness.dispatch(removeToggle, "click");
    });

    const reactProps = (node) => node[Object.keys(node).find((key) => key.startsWith("__reactProps$"))];
    const form = findNodes(dialog, (node) => node.tagName === "FORM" && node.textContent.includes("Remove Spare?"))[0];
    assert.ok(form, "Remove profile confirmation form must be mounted");
    const confirmInput = findNodes(form, (node) => node.tagName === "INPUT")[0];
    assert.ok(confirmInput, "Remove profile form must render confirmation input");
    confirmInput.value = "Spare";
    await act(async () => {
      reactProps(confirmInput).onChange({ target: confirmInput });
    });

    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });

    assert.deepEqual(calls.removeAccount, [["acc-2", "acc-2"]]);
    assert.deepEqual(events, [["clear-cache", "acc-2"], ["accounts-refresh"]]);
  } finally {
    await harness.unmount();
  }
});

test("AccountSettings clears onSignOutPending when unmounted mid-sign-out", async () => {
  const harness = createSettingsHarness();
  const pendingEvents = [];
  let resolveLogout;
  const { props } = makeSettingsProps({
    initialSection: "accounts",
    initialAccountId: "acc-1",
    onActiveAccountSignOutPending: (account, pending) => pendingEvents.push([account.id, pending]),
  });
  props.connection.logout = () =>
    new Promise((resolve) => {
      resolveLogout = resolve;
    });
  try {
    await harness.render(createElement(SettingsDialog, props));
    const dialog = harness.findDialog();

    const signOutBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Sign out")[0];
    await act(async () => {
      harness.dispatch(signOutBtn, "click");
    });

    const confirmBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Sign out")[0];
    await act(async () => {
      harness.dispatch(confirmBtn, "click");
    });
    assert.deepEqual(pendingEvents, [["acc-1", true]]);

    // Switching tabs unmounts AccountSettings while logout is still pending.
    const tabs = findNodes(dialog, (node) => node.getAttribute("role") === "tab");
    await act(async () => {
      harness.dispatch(tabs[0], "click");
    });
    assert.deepEqual(pendingEvents, [
      ["acc-1", true],
      ["acc-1", false],
    ]);

    resolveLogout?.({ id: "op-logout" });
  } finally {
    await harness.unmount();
  }
});

test("HubAccessKeyCard renders documentation link and LocalHubTroubleshootBlock shows Status when healthy and Troubleshoot when unhealthy", async () => {
  const harness = createSettingsHarness();
  const baseStore = {
    settings: { localPort: 6174 },
    localPort: 6174,
    localStatus: { state: "running", reason: null, leftover: false, portInUseByOther: false },
    hasLocal: true,
    showTroubleshootNotice: false,
    showReport: false,
    busy: false,
    cancelling: false,
    hubAction: null,
    revealedKeyFor: () => null,
    toggleRevealKey: () => {},
    copyKey: () => {},
    exportKey: () => {},
    restartLocal: async () => {},
    stopLocal: async () => {},
    cancelStart: async () => {},
    stopLeftover: async () => {},
  };
  try {
    await harness.render(
      createElement("div", null, [
        createElement(HubAccessKeyCard, {
          key: "key",
          credentialId: "remote-1",
          title: "Owner access key",
          badge: "Full access",
          helpText: "The API token this app uses to authenticate with this hub.",
          docsUrl: "https://thisnick.github.io/agent-wechat/api/tokens/",
          docsLabel: "Token docs",
          desktopStore: baseStore,
        }),
        createElement(LocalHubTroubleshootBlock, {
          key: "healthy",
          desktopStore: baseStore,
          supportIssueUrl: "https://github.com/thisnick/agent-wechat/issues/new",
          className: "settings-local-troubleshoot",
        }),
      ]),
    );
    const links = findNodes(harness.doc.body, (node) => node.tagName === "A");
    assert.equal(links.length, 1);
    assert.equal(links[0].getAttribute("href"), "https://thisnick.github.io/agent-wechat/api/tokens/");
    assert.ok(links[0].textContent.includes("Token docs"));
    const keyRow = findNodes(harness.doc.body, (node) => node.getAttribute("class")?.includes("settings-key-row"))[0];
    assert.ok(keyRow?.textContent.includes("Full access"));
    const healthyBlock = findNodes(harness.doc.body, (node) => node.getAttribute("class")?.includes("settings-local-troubleshoot"))[0];
    assert.ok(healthyBlock);
    assert.ok(healthyBlock.textContent.includes("Status"));
    assert.ok(!healthyBlock.textContent.includes("Troubleshoot"));

    const crashedStore = {
      ...baseStore,
      localStatus: { state: "crashed", reason: "signal 9", leftover: false, portInUseByOther: false },
      showTroubleshootNotice: true,
      showReport: true,
    };
    await harness.render(
      createElement(LocalHubTroubleshootBlock, {
        desktopStore: crashedStore,
        supportIssueUrl: "https://github.com/thisnick/agent-wechat/issues/new",
        className: "settings-local-troubleshoot",
      }),
    );
    const crashedBlock = findNodes(harness.doc.body, (node) => node.getAttribute("class")?.includes("settings-local-troubleshoot"))[0];
    assert.ok(crashedBlock);
    assert.ok(crashedBlock.textContent.includes("Troubleshoot"));
  } finally {
    await harness.unmount();
  }
});

test("SettingsDialog General Display renders Chat font size slider, updates storage, shows fallback without live chat, and peeks when a chat is behind", async () => {
  const harness = createSettingsHarness();
  const prevAdd = globalThis.addEventListener;
  const prevRemove = globalThis.removeEventListener;
  const windowListeners = new Map();
  globalThis.addEventListener = (type, fn) => {
    const list = windowListeners.get(type) ?? [];
    list.push(fn);
    windowListeners.set(type, list);
  };
  globalThis.removeEventListener = (type, fn) => {
    const list = windowListeners.get(type);
    if (!list) return;
    const idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
  };
  const reactProps = (node) => node[Object.keys(node).find((key) => key.startsWith("__reactProps$"))];
  try {
    setChatFontSize("default");
    await harness.render(createElement(SettingsDialog, makeSettingsProps({ canPeekChat: false }).props));
    const dialog = harness.findDialog();

    const slider = findNodes(dialog, (node) => node.tagName === "INPUT" && (node.type === "range" || node.getAttribute("type") === "range"))[0];
    assert.ok(slider, "General -> Display must render a range slider for Chat font size");
    assert.equal(slider.getAttribute("aria-valuetext"), "Default (13px)");
    assert.equal(
      findNodes(dialog, (node) => node.getAttribute("class")?.includes("font-size-fallback-preview")).length,
      1,
      "must show minimal fallback sample bubble when no live chat is behind Settings",
    );
    assert.equal(
      findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Reset").length,
      0,
      "Reset button stays hidden at Default",
    );

    // Without a live chat behind, pointerdown must not enter peek-through mode.
    await act(async () => {
      reactProps(slider).onPointerDown({ isPrimary: true, pointerType: "mouse", button: 0 });
    });
    assert.ok(!dialog.getAttribute("class")?.includes("ui-dialog--peeking"));

    // Clicking a step stop updates font size, persists to storage, and reveals Reset.
    const largeStop = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.getAttribute("aria-label") === "Large (16px)")[0];
    assert.ok(largeStop, "slider must expose clickable Large (16px) stop");
    await act(async () => {
      harness.dispatch(largeStop, "click");
    });
    assert.equal(slider.getAttribute("aria-valuetext"), "Large (16px)");
    assert.equal(harness.storageMap.get(CHAT_FONT_SIZE_STORAGE_KEY), "large");

    let sliderFocused = false;
    slider.focus = () => {
      sliderFocused = true;
    };
    const resetBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Reset")[0];
    assert.ok(resetBtn, "non-default font size must reveal Reset button");
    await act(async () => {
      harness.dispatch(resetBtn, "click");
    });
    assert.equal(slider.getAttribute("aria-valuetext"), "Default (13px)");
    assert.equal(harness.storageMap.has(CHAT_FONT_SIZE_STORAGE_KEY), false);
    assert.equal(sliderFocused, true, "Reset must move keyboard focus back to the slider");

    // With a live chat visible behind Settings, fallback disappears and drag toggles peek-through.
    await harness.render(createElement(SettingsDialog, makeSettingsProps({ canPeekChat: true }).props));
    assert.equal(
      findNodes(dialog, (node) => node.getAttribute("class")?.includes("font-size-fallback-preview")).length,
      0,
      "must omit fallback sample when live chat can be peeked behind Settings",
    );

    // Right-click or non-primary pointers must not enter peek-through mode.
    await act(async () => {
      reactProps(slider).onPointerDown({ isPrimary: true, pointerType: "mouse", button: 2 });
      reactProps(slider).onPointerDown({ isPrimary: false, pointerType: "touch", button: 0 });
    });
    assert.ok(!dialog.getAttribute("class")?.includes("ui-dialog--peeking"), "right-click and secondary touches must not peek");

    await act(async () => {
      reactProps(slider).onPointerDown({ isPrimary: true, pointerType: "mouse", button: 0 });
    });
    assert.ok(dialog.getAttribute("class")?.includes("ui-dialog--peeking"), "primary pointerdown on slider must yield Settings dialog");

    // Non-primary pointerup must not end the active drag peek.
    await act(async () => {
      for (const fn of [...(windowListeners.get("pointerup") ?? [])]) fn({ isPrimary: false });
    });
    assert.ok(dialog.getAttribute("class")?.includes("ui-dialog--peeking"));

    await act(async () => {
      for (const fn of [...(windowListeners.get("pointerup") ?? [])]) fn({ isPrimary: true });
    });
    assert.ok(!dialog.getAttribute("class")?.includes("ui-dialog--peeking"), "primary pointerup must restore Settings dialog");

    // Tabbing outside the font-size control cancels an active pulse peek immediately.
    await act(async () => {
      harness.dispatch(largeStop, "click");
    });
    assert.ok(dialog.getAttribute("class")?.includes("ui-dialog--peeking"), "stop click enters pulse peek");
    // Blurring to another control inside font-size-setting keeps the pulse peek alive.
    await act(async () => {
      reactProps(largeStop).onBlur({ relatedTarget: slider });
    });
    assert.ok(dialog.getAttribute("class")?.includes("ui-dialog--peeking"), "moving focus within font-size-setting keeps pulse peek");
    await act(async () => {
      reactProps(slider).onBlur({ relatedTarget: dialog });
    });
    assert.ok(!dialog.getAttribute("class")?.includes("ui-dialog--peeking"), "blurring out of font-size-setting cancels pulse peek");
  } finally {
    if (prevAdd === undefined) delete globalThis.addEventListener;
    else globalThis.addEventListener = prevAdd;
    if (prevRemove === undefined) delete globalThis.removeEventListener;
    else globalThis.removeEventListener = prevRemove;
    setChatFontSize("default");
    await harness.unmount();
  }
});

test("Guardrail: ProfileDialog is retired, CLI tool lives in General, settings alignment/copy invariants hold across stylesheets and components", () => {
  for (const file of walkFiles(SRC_ROOT, [".ts", ".tsx", ".css"])) {
    const rel = relative(SRC_ROOT, file).replaceAll("\\", "/");
    const content = readFileSync(file, "utf8");
    assert.doesNotMatch(content, /\bProfileDialog\b/, `${rel} must not reintroduce ProfileDialog`);
    assert.doesNotMatch(content, /\.profile-dialog\b/, `${rel} must not reintroduce .profile-dialog styles`);
    assert.doesNotMatch(content, /wx config server add\b/, `${rel} must use plural "wx config servers add"`);
  }

  const generalSrc = readFileSync(resolve(SRC_ROOT, "settings-general-tab.tsx"), "utf8");
  const hubsSrc = readFileSync(resolve(SRC_ROOT, "settings-hubs-tab.tsx"), "utf8");
  const accountSrc = readFileSync(resolve(SRC_ROOT, "account-settings.tsx"), "utf8");
  const notificationsSrc = readFileSync(resolve(SRC_ROOT, "account-notifications.tsx"), "utf8");
  const updatesSrc = readFileSync(resolve(SRC_ROOT, "desktop-updates.tsx"), "utf8");
  assert.match(generalSrc, /desktopUi\.commandLineTool/);
  assert.match(generalSrc, /wx config servers add/);
  assert.match(generalSrc, /DOCS_CONNECT_WX_URL/);
  assert.doesNotMatch(hubsSrc, /desktopUi\.commandLineTool/);
  assert.match(hubsSrc, /settings-hub-actions/);
  assert.match(hubsSrc, /settings-hub-action-spacer/);
  assert.match(hubsSrc, /icon="trash"/);
  assert.doesNotMatch(accountSrc, /className="danger-text"/);
  assert.match(notificationsSrc, /<strong>\{t\("accountNotifications\.messageNotifications"\)\}<\/strong>/);
  assert.match(updatesSrc, /<strong>\{t\("desktopUpdates\.appUpdates"\)\}<\/strong>/);

  for (const src of [generalSrc, hubsSrc, accountSrc]) {
    assert.doesNotMatch(src, /settings-group-scope/, "settings section headers must not render right-hand scope clutter");
  }

  const css = readFileSync(resolve(SRC_ROOT, "settings-dialog.css"), "utf8");
  const sectionsCss = readFileSync(resolve(SRC_ROOT, "settings-sections.css"), "utf8");
  assert.match(css, /dialog\.ui-dialog\.settings-dialog\[open\]/);
  assert.match(css, /\.settings-dialog\s+\.settings-card\s+\.setting\s*>\s*select\s*\{[^}]*\bwidth:\s*200px;[^}]*\bmax-width:\s*100%;/);
  assert.match(css, /\.dark\s+\.settings-inline-doc-link:hover/);
  assert.match(css, /\.dark\s+\.settings-/);
  assert.match(css, /@media \(max-width:\s*720px\)/);
  assert.match(css, /@media \(pointer:\s*coarse\)/);
  assert.match(css, /@media \(prefers-reduced-motion:\s*reduce\)/);
  assert.match(sectionsCss, /\.settings-selectable-actions\.settings-hub-actions\s*\{[^}]*display:\s*grid;/);
  assert.match(sectionsCss, /\.settings-dialog\s+\.settings-hub-forget-btn\.icon-btn\s*\{[^}]*padding:\s*0;/);
});

test("SettingsDialog guards tab switching and dialog close while an unsaved new access key is revealed", async () => {
  const harness = createSettingsHarness();
  let closed = 0;
  const { props } = makeSettingsProps({
    initialSection: "access-keys",
    onClose: () => {
      closed += 1;
    },
  });
  const reactProps = (node) => node[Object.keys(node).find((key) => key.startsWith("__reactProps$"))];
  try {
    await harness.render(createElement(SettingsDialog, props));
    await act(async () => {
      await Promise.resolve();
    });
    const dialog = harness.findDialog();

    const newKeyBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.includes("New access key"))[0];
    assert.ok(newKeyBtn);
    await act(async () => {
      harness.dispatch(newKeyBtn, "click");
    });

    const form = findNodes(dialog, (node) => node.tagName === "FORM")[0];
    const nameInput = findNodes(form, (node) => node.tagName === "INPUT" && node.getAttribute("placeholder")?.includes("Webhook reader"))[0];
    await act(async () => {
      nameInput.value = "Guard test";
      reactProps(nameInput).onChange({ target: nameInput });
    });
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    await act(async () => {
      await Promise.resolve();
    });
    assert.ok(dialog.textContent.includes("Save “Guard test” now"));

    // Switching tabs intercepts and prompts without leaving Access keys.
    const tabs = findNodes(dialog, (node) => node.getAttribute("role") === "tab");
    await act(async () => {
      harness.dispatch(tabs[0], "click");
    });
    assert.equal(tabs[2].getAttribute("aria-selected"), "true");
    assert.ok(dialog.textContent.includes("Close without saving this key?"));

    // Keep open clears prompt and stays on reveal card.
    const keepOpenBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Keep open")[0];
    await act(async () => {
      harness.dispatch(keepOpenBtn, "click");
    });
    assert.equal(dialog.textContent.includes("Close without saving this key?"), false);

    // Closing Settings via header close button also prompts before closing.
    const closeHeaderBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.getAttribute("aria-label") === "Close settings")[0];
    assert.ok(closeHeaderBtn);
    await act(async () => {
      harness.dispatch(closeHeaderBtn, "click");
    });
    assert.equal(closed, 0);
    assert.ok(dialog.textContent.includes("Close without saving this key?"));

    // Confirming "Close anyway" clears secret and completes the pending close.
    const closeAnywayBtn = findNodes(dialog, (node) => node.tagName === "BUTTON" && node.textContent.trim() === "Close anyway")[0];
    await act(async () => {
      harness.dispatch(closeAnywayBtn, "click");
    });
    assert.equal(closed, 1);
  } finally {
    await harness.unmount();
  }
});
