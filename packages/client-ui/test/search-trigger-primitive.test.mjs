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
const SRC_ROOT = resolve(HERE, "../src");
const { SearchTrigger } = await import("../src/primitives/search-trigger.tsx");
const { ChatsSidebar } = await import("../src/chat-sidebar.tsx");
const { FavoritesSidebar } = await import("../src/favorites/favorites-sidebar.tsx");
const { OfficialAccountsSidebar } = await import("../src/official-accounts/official-accounts-sidebar.tsx");

function walkNodes(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) {
    walkNodes(child, predicate, out);
  }
  return out;
}

function getClasses(node) {
  return String(node?.className ?? node?.getAttribute?.("class") ?? "")
    .split(/\s+/)
    .filter(Boolean);
}

function reactPropsOf(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  return key ? node[key] : undefined;
}

function invokeReactEvent(node, handlerName) {
  const props = reactPropsOf(node);
  assert.equal(typeof props?.[handlerName], "function", `expected React ${handlerName} handler on node`);
  props[handlerName]({
    type: handlerName.slice(2).toLowerCase(),
    target: node,
    currentTarget: node,
    preventDefault() {},
    stopPropagation() {},
  });
}

function mount(element) {
  const doc = ensureFakeDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  return {
    container,
    async render(next = element) {
      await act(async () => {
        root.render(next);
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

function fakeSidebarConnection() {
  return {
    serverId: "local",
    avatars: {
      subscribe: () => () => {},
      snapshot: () => 0,
      get: () => "",
      observe: () => () => {},
    },
    session: {
      refreshConversations: async () => {},
    },
  };
}

function fakeSessionState() {
  return {
    account: "acc-1",
    accounts: [{ id: "acc-1", alias: "Demo", authenticated: true }],
    threads: [],
    contacts: [],
    selected: null,
    loading: false,
    connected: true,
    reconnecting: false,
  };
}

test("SearchTrigger renders semantic button, icon, default label, ref forwarding, focus/click activation, and disabled guard", async () => {
  const html = renderToStaticMarkup(createElement(SearchTrigger, { title: "Search favorites", onOpen: () => {} }));
  assert.match(html, /^<button type="button" title="Search favorites" class="search search-trigger" aria-label="Search everything">/);
  assert.match(html, /lucide-search/);
  assert.match(html, /<span>Search everything<\/span><\/button>$/);

  const customHtml = renderToStaticMarkup(createElement(SearchTrigger, { label: "Custom search", className: "extra-trigger", onOpen: () => {} }));
  assert.match(customHtml, /class="search search-trigger extra-trigger"/);
  assert.match(customHtml, /aria-label="Custom search"/);
  assert.match(customHtml, /<span>Custom search<\/span>/);

  let opens = 0;
  const triggerRef = createRef();
  const mounted = mount(
    createElement(SearchTrigger, {
      ref: triggerRef,
      title: "Search favorites",
      onOpen: () => {
        opens += 1;
      },
    }),
  );
  try {
    await mounted.render();
    const [button] = walkNodes(mounted.container, (node) => node.tagName === "BUTTON");
    assert.ok(button, "renders <button>");
    assert.equal(triggerRef.current, button, "forwards ref to button element");
    assert.equal(button.getAttribute("type"), "button");

    await act(async () => {
      invokeReactEvent(button, "onFocus");
    });
    assert.equal(opens, 1, "onFocus opens search");

    await act(async () => {
      invokeReactEvent(button, "onClick");
    });
    assert.equal(opens, 2, "onClick opens search");

    await mounted.render(
      createElement(SearchTrigger, {
        ref: triggerRef,
        disabled: true,
        onOpen: () => {
          opens += 1;
        },
      }),
    );
    await act(async () => {
      invokeReactEvent(button, "onFocus");
      invokeReactEvent(button, "onClick");
    });
    assert.equal(opens, 2, "disabled trigger ignores focus and click");
  } finally {
    await mounted.unmount();
  }
});

test("all four sidebar tabs render the shared SearchTrigger and open their matching OmniSearch scope", async () => {
  const connection = fakeSidebarConnection();
  const state = fakeSessionState();
  const account = state.accounts[0];
  const here = { server: "local", account: "acc-1" };
  const requests = { count: 0, items: [], loading: false, error: "", refresh: () => {} };

  const cases = [
    {
      tab: "Messages",
      expectedScope: "all",
      expectedTitle: "Search conversations",
      render: (setOmniScope) =>
        createElement(ChatsSidebar, {
          connection,
          state,
          account,
          simulator: true,
          here,
          section: "chats",
          minimized: false,
          openMinimized: () => {},
          closeMinimized: () => {},
          activeView: "chats",
          labelsCount: 0,
          categories: [],
          setCategories: () => {},
          unreadCounts: { total: 0, dm: 0, group: 0, official: 0, service: 0 },
          shownNotice: "",
          dismissNotice: () => {},
          routeThread: null,
          requests,
          threads: [],
          foldedThreads: [],
          callState: null,
          name: (id) => id,
          select: () => {},
          selectMinimized: () => {},
          query: "",
          setOmniScope,
          setRequestSelection: () => {},
          localHubBanner: null,
          localHubStatus: null,
          setFocusTroubleshoot: () => {},
        }),
    },
    {
      tab: "Contacts",
      expectedScope: "contacts",
      expectedTitle: "Search contacts",
      render: (setOmniScope) =>
        createElement(ChatsSidebar, {
          connection,
          state,
          account,
          simulator: true,
          here,
          section: "contacts",
          minimized: false,
          openMinimized: () => {},
          closeMinimized: () => {},
          activeView: "contacts",
          labelsCount: 0,
          categories: [],
          setCategories: () => {},
          unreadCounts: { total: 0, dm: 0, group: 0, official: 0, service: 0 },
          shownNotice: "",
          dismissNotice: () => {},
          routeThread: null,
          requests,
          threads: [],
          foldedThreads: [],
          callState: null,
          name: (id) => id,
          select: () => {},
          selectMinimized: () => {},
          query: "",
          setOmniScope,
          setRequestSelection: () => {},
          localHubBanner: null,
          localHubStatus: null,
          setFocusTroubleshoot: () => {},
        }),
    },
    {
      tab: "Favorites",
      expectedScope: "favorites",
      expectedTitle: "Search favorites",
      render: (setOmniScope) =>
        createElement(FavoritesSidebar, {
          connection,
          state,
          account,
          simulator: true,
          here,
          selectedId: null,
          favorites: {
            items: [],
            nextCursor: null,
            usage: null,
            tags: [{ id: 1, name: "Travel", itemCount: 2 }],
            loading: false,
            refreshing: false,
            loadingMore: false,
            error: null,
            refreshError: null,
            loadMoreError: null,
            securityCheckRequired: false,
            filter: "all",
            selectedTagId: null,
            detailsById: {},
            activeDetail: null,
            detailLoading: false,
            detailError: null,
            notice: null,
            clearNotice: () => {},
            setFilter: () => {},
            setSelectedTagId: () => {},
            refresh: async () => {},
            loadMore: async () => {},
            retry: () => {},
            ensureDetail: () => {},
            refreshItem: async () => null,
            addFavorite: async () => ({ result: { outcome: "applied" }, tagError: null }),
            editFavoriteNote: async () => ({ outcome: "applied" }),
            deleteFavorite: async () => ({ outcome: "applied" }),
            updateItemTags: async () => ({ outcome: "applied" }),
            setFavoriteStarred: async () => ({ outcome: "applied", starred: true }),
            renameTag: async () => ({ outcome: "applied" }),
            deleteTag: async () => ({ outcome: "applied" }),
          },
          setOmniScope,
          localHubBanner: null,
          localHubStatus: null,
          setFocusTroubleshoot: () => {},
        }),
    },
    {
      tab: "Official Accounts",
      expectedScope: "officialAccounts",
      expectedTitle: "Search Official Accounts",
      render: (setOmniScope) =>
        createElement(OfficialAccountsSidebar, {
          connection,
          state,
          account,
          simulator: true,
          here,
          selectedId: null,
          officialAccounts: {
            accounts: [],
            accountsLoading: false,
            accountsError: null,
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
          },
          setOmniScope,
          onOpenFeed: () => {},
          localHubBanner: null,
          localHubStatus: null,
          setFocusTroubleshoot: () => {},
        }),
    },
  ];

  for (const item of cases) {
    const openedScopes = [];
    const mounted = mount(item.render((scope) => openedScopes.push(scope)));
    try {
      await mounted.render();
      const triggers = walkNodes(mounted.container, (node) => node.tagName === "BUTTON" && getClasses(node).includes("search-trigger"));
      assert.equal(triggers.length, 1, `${item.tab} must render exactly one .search-trigger button`);
      const trigger = triggers[0];
      assert.equal(trigger.getAttribute("type"), "button", `${item.tab} trigger must have type="button"`);
      assert.equal(trigger.getAttribute("aria-label"), "Search everything", `${item.tab} trigger aria-label`);
      assert.equal(trigger.getAttribute("title"), item.expectedTitle, `${item.tab} trigger title`);
      assert.equal(trigger.textContent, "Search everything", `${item.tab} trigger visible label`);

      const searchInputs = walkNodes(mounted.container, (node) => node.tagName === "INPUT" && node.getAttribute("type") === "search");
      assert.equal(searchInputs.length, 0, `${item.tab} sidebar must not render a local <input type="search">`);

      await act(async () => {
        invokeReactEvent(trigger, "onFocus");
      });
      await act(async () => {
        invokeReactEvent(trigger, "onClick");
      });
      assert.deepEqual(openedScopes, [item.expectedScope, item.expectedScope], `${item.tab} trigger opens ${item.expectedScope} on focus and click`);

      if (item.tab === "Favorites") {
        const chips = walkNodes(mounted.container, (node) => node.tagName === "BUTTON" && getClasses(node).includes("filter-chip"));
        assert.ok(chips.length >= 2, "Favorites sidebar preserves type/starred filter chips");
        const tagRows = walkNodes(mounted.container, (node) => getClasses(node).includes("fav-tag-row"));
        assert.equal(tagRows.length, 1, "Favorites sidebar preserves tags list");
      }
      if (item.tab === "Official Accounts") {
        const chips = walkNodes(mounted.container, (node) => node.tagName === "BUTTON" && getClasses(node).includes("filter-chip"));
        assert.equal(chips.length, 4, "Official Accounts sidebar preserves All/Subscriptions/Service/Starred filter chips");
      }
    } finally {
      await mounted.unmount();
    }
  }
});

test("all sidebar tabs share SearchTrigger without duplicate button markup, local search inputs, or stale CSS", () => {
  const triggerCss = readFileSync(resolve(SRC_ROOT, "primitives/search-trigger.css"), "utf8");
  const contactRequestsCss = readFileSync(resolve(SRC_ROOT, "contact-requests.css"), "utf8");
  const favoritesCss = readFileSync(resolve(SRC_ROOT, "favorites/favorites-sidebar.css"), "utf8");
  const oaCss = readFileSync(resolve(SRC_ROOT, "official-accounts/official-accounts.css"), "utf8");

  assert.match(triggerCss, /\.search-trigger\s*\{[\s\S]*?width:\s*100%;[\s\S]*?text-align:\s*left;/);
  assert.match(triggerCss, /\.search-trigger\s*>\s*span\s*\{[\s\S]*?text-overflow:\s*ellipsis;/);
  assert.match(triggerCss, /\.search-trigger:disabled\s*\{/);

  assert.doesNotMatch(contactRequestsCss, /\.search-trigger\b/, "contact-requests.css must not duplicate .search-trigger");
  assert.doesNotMatch(favoritesCss, /\.fav-search(?:-clear)?\b/, "favorites-sidebar.css must not retain unused .fav-search rules");
  assert.doesNotMatch(oaCss, /\.oa-search(?:\s|\.|,|\{)|\.oa-search-clear\b/, "official-accounts.css must not retain unused .oa-search sidebar rules");

  for (const [name, relPath] of [
    ["chat-sidebar.tsx", "chat-sidebar.tsx"],
    ["favorites-sidebar.tsx", "favorites/favorites-sidebar.tsx"],
    ["official-accounts-sidebar.tsx", "official-accounts/official-accounts-sidebar.tsx"],
  ]) {
    const source = readFileSync(resolve(SRC_ROOT, relPath), "utf8");
    assert.match(source, /import\s+\{\s*SearchTrigger\s*\}\s+from\s+"(?:\.|\.\.)\/primitives\/search-trigger\.tsx"/, `${name} must import SearchTrigger`);
    assert.match(source, /<SearchTrigger\b/, `${name} must render <SearchTrigger>`);
    assert.doesNotMatch(source, /className="search search-trigger"/, `${name} must not hand-roll .search-trigger buttons`);
    assert.doesNotMatch(source, /type="search"/, `${name} must not render a local sidebar <input type="search">`);
  }
});
