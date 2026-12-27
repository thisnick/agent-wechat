import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { Command } from "cmdk";
import ts from "typescript";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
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

const { isUnsupportedHubRoute } = await import("../src/readable-error.ts");
const { OfficialAccountsSidebar } = await import("../src/official-accounts/official-accounts-sidebar.tsx");
const { OfficialAccountsWorkspace } = await import("../src/official-accounts/official-accounts-workspace.tsx");
const { MeStatusCard } = await import("../src/me/me-status-card.tsx");
const { MessageRemindersStore } = await import("../src/message-reminders-helpers.ts");
const { RemindersHeaderButton, SetReminderDialog } = await import("../src/message-reminders.tsx");
const { isWechatNotFoundError, OmniWechatCache } = await import("../src/omni-search/omni-search-types.ts");
const { useOmniLocalSearch } = await import("../src/omni-search/use-omni-local-search.ts");
const { useOmniWechatLookup } = await import("../src/omni-search/use-omni-wechat-lookup.ts");
const { useOmniCommandSelection } = await import("../src/omni-search/use-omni-command-selection.ts");
const { OmniLocalSections } = await import("../src/omni-search/omni-local-sections.tsx");
const { OmniWechatSection } = await import("../src/omni-search/omni-wechat-section.tsx");

const settle = (ms = 25) => new Promise((resolve) => setTimeout(resolve, ms));

function clickNode(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  assert.ok(key, "expected React props on interactive node");
  node[key].onClick?.({ preventDefault() {}, stopPropagation() {}, currentTarget: node, target: node });
}

function findAll(node, predicate, out = []) {
  if (!node) return out;
  if (node.nodeType === 1 && predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) findAll(child, predicate, out);
  return out;
}

function textOf(node) {
  if (!node) return "";
  if (node.nodeType === 3) return node.nodeValue ?? node._text ?? "";
  if (node.childNodes?.length) return node.childNodes.map(textOf).join("");
  return node._text ?? "";
}

function classList(node) {
  return (node.getAttribute("class") ?? "").split(/\s+/).filter(Boolean);
}

async function renderNode(t, element) {
  const doc = ensureFakeDom();
  if (typeof globalThis.addEventListener !== "function") globalThis.addEventListener = () => {};
  if (typeof globalThis.removeEventListener !== "function") globalThis.removeEventListener = () => {};
  if (typeof globalThis.IntersectionObserver !== "function") {
    globalThis.IntersectionObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
    container.parentNode?.removeChild(container);
  });
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    async rerender(next) {
      await act(async () => {
        root.render(next);
      });
    },
  };
}

function fakeOfficialAccountsState(overrides = {}) {
  return {
    accounts: [],
    accountsLoading: false,
    accountsError: null,
    routeUnsupported: false,
    selectedAccount: null,
    selectedAccountLoading: false,
    filter: "all",
    setFilter: () => {},
    feedItems: [],
    feedNextCursor: null,
    feedLoading: false,
    feedLoadingMore: false,
    feedError: null,
    feedLoadMoreError: null,
    refreshingAccountId: null,
    refreshNotice: null,
    refreshError: null,
    mutatingAction: null,
    mutationError: null,
    followDialogOpen: false,
    membershipVersion: 0,
    setFollowDialogOpen: () => {},
    clearRefreshFeedback: () => {},
    clearMutationError: () => {},
    reloadAll: () => {},
    loadMoreFeed: async () => {},
    refreshAccount: async () => {},
    searchAccount: async () => {
      throw new Error("unused");
    },
    followAccount: async () => null,
    unfollowAccount: async () => false,
    toggleStarAccount: async () => {},
    ...overrides,
  };
}

const dummyConnection = {
  serverId: "srv-1",
  session: {
    client: {},
    subscribe: () => () => {},
    snapshot: () => ({ opening: false }),
  },
  avatars: {
    get: () => "",
    subscribeKey: () => () => {},
    pin: () => () => {},
    request: () => {},
  },
};

const here = { server: "srv-1", account: "acc-1" };

function LocalProbe({ connection, account, scope, query, connected = true, onState }) {
  onState(useOmniLocalSearch({ connection, account, query, scope, composing: false, connected }));
  return null;
}

function WechatProbe({ connection, account, query, cache, now, connected = true, onState }) {
  onState(useOmniWechatLookup({ connection, account, query, cache, now, connected }));
  return null;
}

function SelectionHoldProbe({ queryKey, pending, selectableValues, wechatEntries, onState }) {
  onState(useOmniCommandSelection({ queryKey, pending, selectableValues, wechatEntries }));
  return null;
}

test("isUnsupportedHubRoute matches only plain 404 request_failed responses", () => {
  assert.equal(isUnsupportedHubRoute(new NativeApiError(404, "request_failed")), true);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(404, "official_account_not_found")), false);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(404, "account_not_found")), false);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(500, "request_failed")), false);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(503, "service_unavailable")), false);
  assert.equal(isUnsupportedHubRoute(new TypeError("Failed to fetch")), false);
  assert.equal(isUnsupportedHubRoute(null), false);
});

test("OfficialAccountsWorkspace and OfficialAccountsSidebar render one calm notice on older hubs and hide empty counts", async (t) => {
  let reloaded = 0;
  const unsupportedState = fakeOfficialAccountsState({
    routeUnsupported: true,
    reloadAll: () => {
      reloaded += 1;
    },
  });

  // Workspace feed view
  const ws = await renderNode(
    t,
    createElement(OfficialAccountsWorkspace, {
      connection: dummyConnection,
      here,
      view: { name: "official-accounts", ...here },
      officialAccounts: unsupportedState,
      onOpenChat: () => {},
    }),
  );
  const wsNotices = findAll(ws.container, (n) => classList(n).includes("notice"));
  assert.equal(wsNotices.length, 1);
  assert.equal(wsNotices[0].getAttribute("role"), "status");
  assert.ok(classList(wsNotices[0]).includes("notice-neutral"));
  assert.match(textOf(wsNotices[0]), /Official Accounts need a newer agent-wechat hub/);
  assert.match(textOf(wsNotices[0]), /Update the hub to 4\.17\.0 or later\./);
  assert.equal(findAll(ws.container, (n) => n.getAttribute("role") === "alert").length, 0);
  assert.equal(findAll(ws.container, (n) => n.tagName === "BUTTON" && /Try again/.test(textOf(n))).length, 0);
  assert.doesNotMatch(textOf(ws.container), /No saved articles yet/);

  // Deep-linked official-account detail route on older hub must not show "accountNotFound" alert.
  await ws.rerender(
    createElement(OfficialAccountsWorkspace, {
      connection: dummyConnection,
      here,
      view: { name: "official-account", ...here, officialAccount: "gh_test" },
      officialAccounts: unsupportedState,
      onOpenChat: () => {},
    }),
  );
  assert.equal(findAll(ws.container, (n) => n.getAttribute("role") === "alert").length, 0);
  assert.match(textOf(ws.container), /Official Accounts need a newer agent-wechat hub/);

  // Sidebar omits "0 accounts", empty text, Follow (+), search, filters, and All articles; keeps Refresh and narrow-viewport notice.
  const sb = await renderNode(
    t,
    createElement(OfficialAccountsSidebar, {
      connection: dummyConnection,
      state: { connected: true, reconnecting: false },
      account: { id: "acc-1", alias: "Demo" },
      simulator: false,
      here,
      selectedId: null,
      officialAccounts: unsupportedState,
      setOmniScope: () => {},
      onOpenFeed: () => {},
      localHubBanner: null,
      localHubStatus: null,
      setFocusTroubleshoot: () => {},
    }),
  );
  assert.doesNotMatch(textOf(sb.container), /0 accounts/);
  assert.doesNotMatch(textOf(sb.container), /No followed Official Accounts saved yet/);
  assert.doesNotMatch(textOf(sb.container), /All articles/);
  assert.equal(findAll(sb.container, (n) => n.getAttribute("aria-label") === "Follow Official Account").length, 0);
  assert.equal(findAll(sb.container, (n) => classList(n).includes("search-trigger")).length, 0);
  assert.equal(findAll(sb.container, (n) => classList(n).includes("filter-chip")).length, 0);
  const refreshButtons = findAll(sb.container, (n) => n.tagName === "BUTTON" && n.getAttribute("aria-label") === "Refresh");
  assert.equal(refreshButtons.length, 1);
  assert.equal(refreshButtons[0].getAttribute("disabled"), null);
  const mobileNoticeWrap = findAll(sb.container, (n) => classList(n).includes("oa-sidebar-unsupported"));
  assert.equal(mobileNoticeWrap.length, 1);
  assert.match(textOf(mobileNoticeWrap[0]), /Official Accounts need a newer agent-wechat hub/);
  assert.equal(reloaded, 0);
  await act(async () => {
    clickNode(refreshButtons[0]);
  });
  assert.equal(reloaded, 1);
});

test("OfficialAccountsWorkspace collapses identical ordinary list/feed errors into one alert card and keeps distinct errors separate", async (t) => {
  const sharedError = "Couldn't reach the agent-wechat hub. Check the connection and try again.";
  const ws = await renderNode(
    t,
    createElement(OfficialAccountsWorkspace, {
      connection: dummyConnection,
      here,
      view: { name: "official-accounts", ...here },
      officialAccounts: fakeOfficialAccountsState({
        accountsError: sharedError,
        feedError: sharedError,
      }),
      onOpenChat: () => {},
    }),
  );
  const sameAlerts = findAll(ws.container, (n) => n.getAttribute("role") === "alert");
  assert.equal(sameAlerts.length, 1);
  assert.match(textOf(sameAlerts[0]), /Couldn’t load Official Accounts/);
  assert.match(textOf(sameAlerts[0]), /Try again/);
  assert.doesNotMatch(textOf(ws.container), /No saved articles yet/);

  // Distinct list and feed errors render both alert cards.
  await ws.rerender(
    createElement(OfficialAccountsWorkspace, {
      connection: dummyConnection,
      here,
      view: { name: "official-accounts", ...here },
      officialAccounts: fakeOfficialAccountsState({
        accountsError: "agent-wechat hub request failed (account_not_found).",
        feedError: "agent-wechat hub request failed (service_unavailable).",
      }),
      onOpenChat: () => {},
    }),
  );
  const distinctAlerts = findAll(ws.container, (n) => n.getAttribute("role") === "alert");
  assert.equal(distinctAlerts.length, 2);
  assert.match(textOf(distinctAlerts[0]), /Couldn’t load Official Accounts/);
  assert.match(textOf(distinctAlerts[1]), /Couldn’t load articles/);

  // Deep-linked account profile card still renders below an ordinary list error.
  await ws.rerender(
    createElement(OfficialAccountsWorkspace, {
      connection: dummyConnection,
      here,
      view: { name: "official-account", ...here, officialAccount: "gh_deeplink" },
      officialAccounts: fakeOfficialAccountsState({
        accountsError: "agent-wechat hub request failed (service_unavailable).",
        selectedAccount: {
          id: "gh_deeplink",
          displayName: "Deep Linked OA",
          kind: "subscription",
          followed: true,
          starred: false,
          pinned: false,
          muted: false,
          hasMenu: false,
          menuItemCount: 0,
        },
      }),
      onOpenChat: () => {},
    }),
  );
  assert.equal(findAll(ws.container, (n) => n.getAttribute("role") === "alert").length, 1);
  assert.match(textOf(ws.container), /Deep Linked OA/);
  assert.match(textOf(ws.container), /Open chat/);
});

test("MeStatusCard renders a calm notice without Set status or Retry when status route is unsupported", async (t) => {
  const view = await renderNode(
    t,
    createElement(MeStatusCard, {
      ownStatus: {
        status: null,
        loading: false,
        refreshing: false,
        saving: false,
        clearing: false,
        error: "",
        routeUnsupported: true,
        refresh: async () => ({ ok: false, error: "" }),
        setStatus: async () => {
          throw new Error("unused");
        },
        clearStatus: async () => {},
      },
      contacts: [],
      labels: [],
      onOpenEditor: () => {},
    }),
  );
  const notices = findAll(view.container, (n) => classList(n).includes("notice"));
  assert.equal(notices.length, 1);
  assert.equal(notices[0].getAttribute("role"), "status");
  assert.match(textOf(notices[0]), /Status needs a newer agent-wechat hub/);
  assert.match(textOf(notices[0]), /Update the hub to 4\.17\.0 or later\./);
  assert.equal(findAll(view.container, (n) => n.getAttribute("role") === "alert").length, 0);
  assert.doesNotMatch(textOf(view.container), /Set status/);
  assert.doesNotMatch(textOf(view.container), /Share what you’re up to/);
});

test("MessageRemindersStore and RemindersHeaderButton show a calm notice on older hubs and recover after upgrade", async (t) => {
  let mode = "old_hub";
  const client = {
    async messageReminders() {
      if (mode === "old_hub") throw new NativeApiError(404, "request_failed");
      if (mode === "coded_404") throw new NativeApiError(404, "account_not_found");
      if (mode === "server_500") throw new NativeApiError(500, "request_failed");
      return {
        items: [
          {
            id: "r1",
            threadId: "wxid_mei",
            threadName: "Mei",
            serverId: "1001",
            text: "Call back",
            remindAt: "2099-01-01T10:00:00Z",
            createdAt: "2026-12-25T00:00:00Z",
          },
        ],
      };
    },
    async addMessageReminder(_account, input) {
      return {
        id: "r2",
        threadId: "wxid_mei",
        threadName: "Mei",
        serverId: "1002",
        text: "Added after upgrade",
        remindAt: input.remindAt,
        createdAt: "2026-12-26T00:00:00Z",
      };
    },
    async removeMessageReminder() {},
  };

  const store = new MessageRemindersStore(client);
  t.after(() => store.close());

  // 1. Plain 404 -> routeUnsupported, no error string.
  await store.refresh("acc-1");
  assert.equal(store.state("acc-1").routeUnsupported, true);
  assert.equal(store.state("acc-1").error, "");

  // Popover renders neutral Notice (no alert, no Try again).
  const pop = await renderNode(
    t,
    createElement(RemindersHeaderButton, {
      connection: { messageReminders: store },
      accountId: "acc-1",
      open: true,
      onOpenChange: () => {},
      resolveName: (id) => id,
      onSelectReminder: () => {},
    }),
  );
  const notices = findAll(pop.container, (n) => classList(n).includes("notice"));
  assert.equal(notices.length, 1);
  assert.equal(notices[0].getAttribute("role"), "status");
  assert.match(textOf(notices[0]), /Reminders need a newer agent-wechat hub/);
  assert.match(textOf(notices[0]), /Update the hub to 4\.15\.0 or later\./);
  assert.equal(findAll(pop.container, (n) => n.getAttribute("role") === "alert").length, 0);
  assert.equal(findAll(pop.container, (n) => n.tagName === "BUTTON" && /Try again/.test(textOf(n))).length, 0);

  // 2. Coded 404 and 5xx produce ordinary error state and alert in popover.
  mode = "coded_404";
  await act(async () => {
    await store.refresh("acc-1");
  });
  assert.equal(store.state("acc-1").routeUnsupported, false);
  assert.ok(store.state("acc-1").error.length > 0);
  assert.equal(findAll(pop.container, (n) => n.getAttribute("role") === "alert").length, 1);

  mode = "server_500";
  await act(async () => {
    await store.refresh("acc-1");
  });
  assert.equal(store.state("acc-1").routeUnsupported, false);
  assert.ok(store.state("acc-1").error.length > 0);
  assert.equal(findAll(pop.container, (n) => n.getAttribute("role") === "alert").length, 1);

  // 3. Upgrade recovery loads items and clears routeUnsupported (via refresh and via add).
  mode = "old_hub";
  await act(async () => {
    await store.refresh("acc-1");
  });
  assert.equal(store.state("acc-1").routeUnsupported, true);

  await act(async () => {
    await store.add("acc-1", "m-2", "2099-02-01T10:00:00Z");
  });
  assert.equal(store.state("acc-1").routeUnsupported, false);
  assert.equal(store.state("acc-1").items.length, 1);

  mode = "old_hub";
  await act(async () => {
    await store.refresh("acc-1");
  });
  assert.equal(store.state("acc-1").routeUnsupported, true);

  mode = "upgraded";
  await act(async () => {
    await store.refresh("acc-1");
  });
  assert.equal(store.state("acc-1").routeUnsupported, false);
  assert.equal(store.state("acc-1").error, "");
  assert.equal(store.state("acc-1").items.length, 1);
  assert.match(textOf(pop.container), /Call back/);
});

test("SetReminderDialog shows a calm notice on plain 404 and keeps alerts for coded 404 and 5xx", async (t) => {
  let addError = new NativeApiError(404, "request_failed");
  const store = new MessageRemindersStore({
    async messageReminders() {
      return { items: [] };
    },
    async addMessageReminder() {
      throw addError;
    },
    async removeMessageReminder() {},
  });
  t.after(() => store.close());

  const message = {
    id: "m-1",
    accountId: "acc-1",
    threadId: "wxid_mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    body: "Submit receipts",
    serverId: "1001",
    createdAt: "2026-12-25T10:00:00Z",
  };
  await renderNode(
    t,
    createElement(SetReminderDialog, {
      connection: { messageReminders: store },
      accountId: "acc-1",
      message,
      senderName: "Mei",
      onClose: () => {},
      onSaved: () => {},
      onOpenReminders: () => {},
    }),
  );
  const doc = ensureFakeDom();
  const saveButton = () => findAll(doc.body, (n) => n.tagName === "BUTTON" && textOf(n).trim() === "Set reminder")[0];

  // Plain 404 -> calm neutral notice, no alert.
  await act(async () => {
    clickNode(saveButton());
    await settle();
  });
  assert.equal(findAll(doc.body, (n) => n.getAttribute("role") === "alert").length, 0);
  const notices = findAll(doc.body, (n) => classList(n).includes("notice"));
  assert.equal(notices.length, 1);
  assert.match(textOf(notices[0]), /Reminders need a newer agent-wechat hub/);

  // Coded 404 -> alert, no neutral hub-update notice.
  addError = new NativeApiError(404, "message_not_found");
  await act(async () => {
    clickNode(saveButton());
    await settle();
  });
  assert.equal(findAll(doc.body, (n) => classList(n).includes("notice")).length, 0);
  assert.equal(findAll(doc.body, (n) => n.getAttribute("role") === "alert").length, 1);

  // 5xx -> uncertain alert with Check reminders, no neutral notice.
  addError = new NativeApiError(500, "request_failed");
  await act(async () => {
    clickNode(saveButton());
    await settle();
  });
  assert.equal(findAll(doc.body, (n) => classList(n).includes("notice")).length, 0);
  const alerts = findAll(doc.body, (n) => n.getAttribute("role") === "alert");
  assert.equal(alerts.length, 1);
  assert.match(textOf(alerts[0]), /Check reminders/);
});

test("OmniSearch suppresses older-hub 404/400 errors in All scope, shows calm notes in single scope, holds selection, and recovers", async (t) => {
  // Plain 404 must not be misclassified as a WeChat lookup miss.
  assert.equal(isWechatNotFoundError(new NativeApiError(404, "request_failed")), false);
  assert.equal(isWechatNotFoundError(new NativeApiError(404, "official_account_not_found")), true);

  let oaError = new NativeApiError(404, "request_failed");
  let contactsError = null;
  let favoritesError = new NativeApiError(400, "request_failed");
  let momentsError = new NativeApiError(400, "request_failed");
  const fakeConnection = {
    session: {
      snapshot: () => ({ account: "acc-1", accounts: [], threads: [], contacts: [] }),
      client: {
        contacts: async () => {
          if (contactsError) throw contactsError;
          return { items: [], nextCursor: null };
        },
        groups: async () => ({ items: [], nextCursor: null }),
        officialAccounts: async () => {
          if (oaError) throw oaError;
          return {
            items: [{ id: "gh_harbour", displayName: "Harbour Weather", kind: "subscription", starred: false }],
            nextCursor: null,
          };
        },
        officialAccountsFeed: async () => {
          if (oaError) throw oaError;
          return { items: [], nextCursor: null };
        },
        searchMessages: async () => ({ items: [], nextCursor: null }),
        favorites: async () => {
          if (favoritesError) throw favoritesError;
          return { items: [], nextCursor: null };
        },
        moments: async () => {
          if (momentsError) throw momentsError;
          return { items: [], next: null };
        },
        searchContacts: async () => {
          throw new NativeApiError(404, "contact_not_found");
        },
        searchOfficialAccounts: async () => {
          if (oaError) throw oaError;
          return {
            id: "gh_harbour",
            displayName: "Harbour Weather",
            kind: "subscription",
            followed: false,
            expiresAt: 1_900_000_000,
          };
        },
      },
    },
  };

  let localLatest = null;
  const onLocalState = (next) => {
    localLatest = next;
  };

  // Plain 404 on officialAccounts in All scope -> unsupported=true, error=""
  const probe = await renderNode(
    t,
    createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "all", query: "", onState: onLocalState }),
  );
  await act(async () => {
    await settle();
  });
  assert.equal(localLatest.pages.officialAccounts?.unsupported, true);
  assert.equal(localLatest.pages.officialAccounts?.error, "");

  // 4.1.0–4.16.0 hubs reject ?search= on /favorites and /moments with plain 400 (request_failed) -> unsupported=true.
  await probe.rerender(createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "all", query: "harbour", onState: onLocalState }));
  await act(async () => {
    await settle(210);
  });
  assert.equal(localLatest.pages.favorites?.unsupported, true);
  assert.equal(localLatest.pages.favorites?.error, "");
  assert.equal(localLatest.pages.moments?.unsupported, true);
  assert.equal(localLatest.pages.moments?.error, "");

  // Coded 400 (e.g. invalid_argument) on favorites is NOT treated as an older hub.
  favoritesError = new NativeApiError(400, "invalid_argument");
  await probe.rerender(
    createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "favorites", query: "harbour", onState: onLocalState }),
  );
  await act(async () => {
    await settle(210);
  });
  assert.equal(localLatest.pages.favorites?.unsupported, false);
  assert.ok(localLatest.pages.favorites?.error.length > 0);
  favoritesError = null;
  momentsError = null;

  // Plain 404 on contacts (a 4.0.0 route) is NOT marked unsupported; keeps error.
  contactsError = new NativeApiError(404, "request_failed");
  await probe.rerender(createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "contacts", query: "", onState: onLocalState }));
  await act(async () => {
    await settle();
  });
  assert.equal(localLatest.pages.contacts?.unsupported, false);
  assert.ok(localLatest.pages.contacts?.error.length > 0);
  contactsError = null;

  // Coded 404 and 5xx on officialAccounts keep error (not unsupported).
  oaError = new NativeApiError(404, "account_not_found");
  await probe.rerender(
    createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "officialAccounts", query: "", onState: onLocalState }),
  );
  await act(async () => {
    await settle();
  });
  assert.equal(localLatest.pages.officialAccounts?.unsupported, false);
  assert.ok(localLatest.pages.officialAccounts?.error.length > 0);

  oaError = new NativeApiError(500, "request_failed");
  await act(async () => {
    localLatest.readMore("officialAccounts");
    await settle();
  });
  assert.equal(localLatest.pages.officialAccounts?.unsupported, false);
  assert.ok(localLatest.pages.officialAccounts?.error.length > 0);

  // Hub upgrade recovery on officialAccounts: retry clears unsupported and loads hits.
  oaError = new NativeApiError(404, "request_failed");
  await act(async () => {
    localLatest.readMore("officialAccounts");
    await settle();
  });
  assert.equal(localLatest.pages.officialAccounts?.unsupported, true);

  oaError = null;
  await act(async () => {
    localLatest.readMore("officialAccounts");
    await settle();
  });
  assert.equal(localLatest.pages.officialAccounts?.unsupported, undefined);
  assert.equal(localLatest.pages.officialAccounts?.error, "");
  assert.equal(localLatest.hits.length, 1);

  // OmniLocalSections shows a calm role="status" note with 4.17.0 for unsupported single scopes.
  const sections = await renderNode(
    t,
    createElement(OmniLocalSections, {
      connection: fakeConnection,
      account: "acc-1",
      here,
      scope: "favorites",
      trimmed: "harbour",
      visibleSections: [],
      scopeLabel: () => "Favorites",
      sectionHits: () => [],
      sectionHasMore: () => false,
      sectionLoading: () => false,
      sectionNeedsScanOlder: () => false,
      pages: { favorites: { nextCursor: null, loading: false, error: "", unsupported: true } },
      favoritesCoverage: null,
      momentsCoverage: null,
      onSelectScope: () => {},
      onActivateHit: () => {},
      onDetailsHit: () => {},
      onOpenChat: () => {},
      onOpenOfficialAccount: () => {},
      onLoadMoreSection: () => {},
      onRetrySource: () => {},
      onClose: () => {},
    }),
  );
  const notes = findAll(sections.container, (n) => classList(n).includes("omni-section-note"));
  assert.equal(notes.length, 1);
  assert.equal(notes[0].getAttribute("role"), "status");
  assert.match(textOf(notes[0]), /Searching Favorites needs a newer agent-wechat hub\. Update the hub to 4\.17\.0 or later\./);
  assert.equal(findAll(sections.container, (n) => n.getAttribute("role") === "alert").length, 0);

  // useOmniWechatLookup + OmniWechatSection on plain 404 -> calm status, not cached, recovers after upgrade.
  oaError = new NativeApiError(404, "request_failed");
  let fakeNow = 1_700_000_000_000;
  const cache = new OmniWechatCache();
  let wechatLatest = null;
  await renderNode(
    t,
    createElement(WechatProbe, {
      connection: fakeConnection,
      account: "acc-1",
      query: "harbour",
      cache,
      now: () => fakeNow,
      onState: (next) => {
        wechatLatest = next;
      },
    }),
  );
  await act(async () => {
    wechatLatest.lookup("official_account");
    await settle();
  });
  assert.equal(wechatLatest.entries.official_account.status, "unsupported");
  assert.equal(cache.get("acc-1", "official_account", "harbour"), null);

  const remoteMarkup = renderToStaticMarkup(
    createElement(
      Command,
      { shouldFilter: false },
      createElement(
        Command.List,
        null,
        createElement(OmniWechatSection, {
          query: "harbour",
          targets: ["official_account"],
          entries: wechatLatest.entries,
          cooldownRemaining: { person: false, official_account: false },
          onLookup: () => {},
          onCancel: () => {},
          onSelectPerson: () => {},
          onSelectOfficialAccount: () => {},
        }),
      ),
    ),
  );
  assert.doesNotMatch(remoteMarkup, /role="alert"/);
  assert.doesNotMatch(remoteMarkup, /Try again/);
  assert.match(remoteMarkup, /class="omni-remote-status"/);
  assert.match(remoteMarkup, /Official Accounts need a newer agent-wechat hub/);
  assert.match(remoteMarkup, /Update the hub to 4\.17\.0 or later\./);

  // useOmniCommandSelection keeps holding off local rows when official_account settles to "unsupported".
  let selLatest = null;
  const onSelState = (next) => {
    selLatest = next;
  };
  const selProbe = await renderNode(
    t,
    createElement(SelectionHoldProbe, {
      queryKey: "all:harbour",
      pending: false,
      selectableValues: ["contacts:sim_alex", "wechat:person:find", "wechat:official_account:find"],
      wechatEntries: { person: { status: "idle" }, official_account: { status: "loading" } },
      onState: onSelState,
    }),
  );
  await act(async () => {
    selLatest.trackWechatLookup("official_account");
  });
  assert.match(selLatest.value, /^__wechat_hold__:official_account:/);
  await selProbe.rerender(
    createElement(SelectionHoldProbe, {
      queryKey: "all:harbour",
      pending: false,
      selectableValues: ["contacts:sim_alex", "wechat:person:find"],
      wechatEntries: { person: { status: "idle" }, official_account: { status: "unsupported" } },
      onState: onSelState,
    }),
  );
  assert.match(selLatest.value, /^__wechat_hold__:official_account:/);

  // Upgrade recovery on useOmniWechatLookup: lookup succeeds once hub supports /official-accounts/search.
  oaError = null;
  fakeNow += 5_000;
  await act(async () => {
    wechatLatest.lookup("official_account");
    await settle();
  });
  assert.equal(wechatLatest.entries.official_account.status, "found");
});

test("OmniSearch clears stale unsupported state on reconnect after a hub upgrade without looping", async (t) => {
  let upgraded = false;
  let oaCalls = 0;
  let favCalls = 0;
  let lookupCalls = 0;
  const fakeConnection = {
    session: {
      snapshot: () => ({ account: "acc-1", accounts: [], threads: [], contacts: [] }),
      client: {
        contacts: async () => ({ items: [], nextCursor: null }),
        groups: async () => ({ items: [], nextCursor: null }),
        officialAccounts: async () => {
          oaCalls += 1;
          if (!upgraded) throw new NativeApiError(404, "request_failed");
          return {
            items: [{ id: "gh_harbour", displayName: "Harbour Weather", kind: "subscription", starred: false }],
            nextCursor: null,
          };
        },
        officialAccountsFeed: async () => ({ items: [], nextCursor: null }),
        searchMessages: async () => ({ items: [], nextCursor: null }),
        favorites: async () => {
          favCalls += 1;
          if (!upgraded) throw new NativeApiError(400, "request_failed");
          return {
            items: [{ id: 7, type: "note", title: "Harbour notes", updatedAt: "2026-12-25T00:00:00Z" }],
            nextCursor: null,
          };
        },
        moments: async () => ({ items: [], next: null }),
        searchContacts: async () => {
          throw new NativeApiError(404, "contact_not_found");
        },
        searchOfficialAccounts: async () => {
          lookupCalls += 1;
          if (!upgraded) throw new NativeApiError(404, "request_failed");
          return {
            id: "gh_harbour",
            displayName: "Harbour Weather",
            kind: "subscription",
            followed: false,
            expiresAt: 1_900_000_000,
          };
        },
      },
    },
  };

  // 1. Local search: unsupported on old hub -> reconnect to still-old hub rechecks once (no loop) -> reconnect after upgrade populates hits.
  let localLatest = null;
  const onLocalState = (next) => {
    localLatest = next;
  };
  const localProbe = await renderNode(
    t,
    createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "all", query: "harbour", connected: true, onState: onLocalState }),
  );
  await act(async () => {
    await settle();
  });
  assert.equal(localLatest.pages.officialAccounts?.unsupported, true);
  assert.equal(localLatest.pages.favorites?.unsupported, true);
  assert.equal(oaCalls, 1);
  assert.equal(favCalls, 1);

  // Disconnect -> no requests.
  await localProbe.rerender(
    createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "all", query: "harbour", connected: false, onState: onLocalState }),
  );
  assert.equal(oaCalls, 1);
  assert.equal(favCalls, 1);

  // Reconnect to still-old hub -> rechecks once each, stays unsupported, no loop.
  await localProbe.rerender(
    createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "all", query: "harbour", connected: true, onState: onLocalState }),
  );
  await act(async () => {
    await settle(40);
  });
  assert.equal(localLatest.pages.officialAccounts?.unsupported, true);
  assert.equal(localLatest.pages.favorites?.unsupported, true);
  assert.equal(oaCalls, 2);
  assert.equal(favCalls, 2);

  // Disconnect, upgrade hub, reconnect -> rechecks once, clears unsupported, populates hits.
  await localProbe.rerender(
    createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "all", query: "harbour", connected: false, onState: onLocalState }),
  );
  upgraded = true;
  await localProbe.rerender(
    createElement(LocalProbe, { connection: fakeConnection, account: "acc-1", scope: "all", query: "harbour", connected: true, onState: onLocalState }),
  );
  await act(async () => {
    await settle();
  });
  assert.equal(localLatest.pages.officialAccounts?.unsupported, undefined);
  assert.equal(localLatest.pages.favorites?.unsupported, undefined);
  assert.equal(oaCalls, 3);
  assert.equal(favCalls, 3);
  assert.ok(localLatest.hits.some((hit) => hit.kind === "officialAccounts" && hit.id === "gh_harbour"));
  assert.ok(localLatest.hits.some((hit) => hit.kind === "favorites" && hit.id === "7"));

  // 2. WeChat lookup: "unsupported" resets to "idle" on reconnect without firing an automatic WeChat API call.
  upgraded = false;
  let fakeNow = 1_700_000_000_000;
  const cache = new OmniWechatCache();
  let wechatLatest = null;
  const onWechatState = (next) => {
    wechatLatest = next;
  };
  const wechatProbe = await renderNode(
    t,
    createElement(WechatProbe, {
      connection: fakeConnection,
      account: "acc-1",
      query: "harbour",
      cache,
      now: () => fakeNow,
      connected: true,
      onState: onWechatState,
    }),
  );
  await act(async () => {
    wechatLatest.lookup("official_account");
    await settle();
  });
  assert.equal(wechatLatest.entries.official_account.status, "unsupported");
  assert.equal(lookupCalls, 1);

  await wechatProbe.rerender(
    createElement(WechatProbe, {
      connection: fakeConnection,
      account: "acc-1",
      query: "harbour",
      cache,
      now: () => fakeNow,
      connected: false,
      onState: onWechatState,
    }),
  );
  upgraded = true;
  await wechatProbe.rerender(
    createElement(WechatProbe, {
      connection: fakeConnection,
      account: "acc-1",
      query: "harbour",
      cache,
      now: () => fakeNow,
      connected: true,
      onState: onWechatState,
    }),
  );
  assert.equal(wechatLatest.entries.official_account.status, "idle");
  assert.equal(lookupCalls, 1);

  fakeNow += 5_000;
  await act(async () => {
    wechatLatest.lookup("official_account");
    await settle();
  });
  assert.equal(wechatLatest.entries.official_account.status, "found");
  assert.equal(lookupCalls, 2);
});
