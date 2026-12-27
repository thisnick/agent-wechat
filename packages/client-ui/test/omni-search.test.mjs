import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { NativeApiError } from "@agent-wechat/shared";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";
import {
  classifyWechatLookupTargets,
  isWechatNotFoundError,
  isWechatRateLimitedError,
  normalizeOmniScope,
  OmniWechatCache,
  WECHAT_HIT_CACHE_MAX_MS,
  WECHAT_MISS_CACHE_MS,
  WECHAT_REF_SAFETY_MARGIN_MS,
} from "../src/omni-search/omni-search-types.ts";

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

const { useOmniLocalSearch } = await import("../src/omni-search/use-omni-local-search.ts");
const { useOmniWechatLookup } = await import("../src/omni-search/use-omni-wechat-lookup.ts");
const { useOmniCommandSelection } = await import("../src/omni-search/use-omni-command-selection.ts");

function LocalSearchHarness({ connection, account, query, scope, composing, onState }) {
  const state = useOmniLocalSearch({ connection, account, query, scope, composing });
  onState?.(state);
  return null;
}

function CombinedSelectionHarness({ connection, account, query, scope, onState }) {
  const local = useOmniLocalSearch({ connection, account, query, scope, composing: false });
  const selectableValues = local.stale
    ? ["wechat:person:find", "wechat:official_account:find"]
    : local.hits.length > 0
      ? local.hits.map((hit) => `${hit.kind}:${hit.id}`)
      : ["wechat:person:find", "wechat:official_account:find"];
  const selection = useOmniCommandSelection({
    queryKey: `${account}\0${scope}\0${query.trim()}`,
    pending: local.pending,
    selectableValues,
  });
  onState({ local, selection });
  return null;
}

function SelectionHarness({ queryKey, pending, selectableValues, wechatEntries, simulateCmdkMountAutoSelect = false, onState }) {
  const selection = useOmniCommandSelection({ queryKey, pending, selectableValues, wechatEntries });
  onState(selection);
  useLayoutEffect(() => {
    // Reproduces cmdk's layout-time fallback (`n.current.value || W()` on item mount,
    // or unmount fallback when the controlled value is not mounted), firing after the
    // new queryKey renders and before passive useEffect.
    if (simulateCmdkMountAutoSelect && selectableValues.length > 0 && (!selection.value || !selectableValues.includes(selection.value))) {
      selection.onValueChange(selectableValues[0]);
    }
  });
  return null;
}

function WechatLookupHarness({ connection, account, query, cache, onState }) {
  onState(useOmniWechatLookup({ connection, account, query, cache }));
  return null;
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 10));

test("classifyWechatLookupTargets narrows by query shape and scope, and hides multi-word prose", () => {
  assert.deepEqual(classifyWechatLookupTargets("", "all"), []);
  assert.deepEqual(classifyWechatLookupTargets("   ", "all"), []);
  assert.deepEqual(classifyWechatLookupTargets("coffee near station", "all"), []);
  assert.deepEqual(classifyWechatLookupTargets("a".repeat(65), "all"), []);

  // Ambiguous single token in All offers both distinct explicit targets (never combined).
  assert.deepEqual(classifyWechatLookupTargets("harbourweather", "all"), ["person", "official_account"]);
  assert.deepEqual(classifyWechatLookupTargets("avery.example", "all"), ["person", "official_account"]);

  // Auto-narrowed tokens in All.
  assert.deepEqual(classifyWechatLookupTargets("gh_sim_harbour", "all"), ["official_account"]);
  assert.deepEqual(classifyWechatLookupTargets("sim_wecom@openim", "all"), ["person"]);
  assert.deepEqual(classifyWechatLookupTargets("+14155551234", "all"), ["person"]);
  assert.deepEqual(classifyWechatLookupTargets("13800138000", "all"), ["person"]);

  // Single-type scopes.
  assert.deepEqual(classifyWechatLookupTargets("avery.example", "otherPeople"), ["person"]);
  assert.deepEqual(classifyWechatLookupTargets("gh_sim_harbour", "otherPeople"), []);
  assert.deepEqual(classifyWechatLookupTargets("harbourweather", "officialAccounts"), ["official_account"]);
  assert.deepEqual(classifyWechatLookupTargets("sim_wecom@openim", "officialAccounts"), []);
  assert.deepEqual(classifyWechatLookupTargets("13800138000", "officialAccounts"), []);

  // Local-only scopes never offer On WeChat lookups.
  for (const localScope of ["contacts", "groups", "messages", "favorites", "moments", "articles"]) {
    assert.deepEqual(classifyWechatLookupTargets("avery.example", localScope), [], localScope);
  }
});

test("normalizeOmniScope preserves known scopes and falls back to all", () => {
  assert.equal(normalizeOmniScope("favorites"), "favorites");
  assert.equal(normalizeOmniScope("officialAccounts"), "officialAccounts");
  assert.equal(normalizeOmniScope("articles"), "articles");
  assert.equal(normalizeOmniScope("unknown_scope"), "all");
});

test("OmniWechatCache respects hit/miss TTLs, server expiresAt safety margin, and account isolation", () => {
  const cache = new OmniWechatCache();
  const baseMs = 1_700_000_000_000;
  const personPayload = {
    target: "person",
    result: {
      displayName: "Avery",
      recipientRef: "ref-1",
      expiresAt: Math.floor(baseMs / 1000) + 120,
      source: "wechat",
      request: null,
      contactId: null,
    },
  };
  cache.setFound("acct1", personPayload, baseMs, "Avery.Example");
  // Case-insensitive query key, isolated per account.
  assert.equal(cache.get("acct1", "person", "avery.example", baseMs + 10_000)?.kind, "found");
  assert.equal(cache.get("acct2", "person", "avery.example", baseMs + 10_000), null);
  // Expires 30 s before server token expiry (90 s after baseMs, before the 5-minute ceiling).
  const expectedExpiry = baseMs + 120_000 - WECHAT_REF_SAFETY_MARGIN_MS;
  assert.equal(cache.get("acct1", "person", "avery.example", expectedExpiry - 1)?.kind, "found");
  assert.equal(cache.get("acct1", "person", "avery.example", expectedExpiry), null);

  // Misses cache for 60 s and clear cleanly per account.
  cache.setNotFound("acct1", "official_account", "missing_oa", baseMs);
  assert.equal(cache.get("acct1", "official_account", "missing_oa", baseMs + WECHAT_MISS_CACHE_MS - 1)?.kind, "not_found");
  assert.equal(cache.get("acct1", "official_account", "missing_oa", baseMs + WECHAT_MISS_CACHE_MS), null);

  // Long server expiry is capped by WECHAT_HIT_CACHE_MAX_MS (5 min).
  const longPayload = {
    target: "official_account",
    result: {
      displayName: "Harbour Weather",
      kind: "subscription",
      verified: true,
      hasMenu: false,
      menuItemCount: 0,
      followed: false,
      targetRef: "oa-ref",
      expiresAt: Math.floor(baseMs / 1000) + 3600,
    },
  };
  cache.setFound("acct1", longPayload, baseMs, "harbourweather");
  assert.equal(cache.get("acct1", "official_account", "harbourweather", baseMs + WECHAT_HIT_CACHE_MAX_MS - 1)?.kind, "found");
  assert.equal(cache.get("acct1", "official_account", "harbourweather", baseMs + WECHAT_HIT_CACHE_MAX_MS), null);

  cache.setFound("acct1", longPayload, baseMs, "harbourweather");
  cache.clearAccount("acct1");
  assert.equal(cache.get("acct1", "official_account", "harbourweather", baseMs + 100), null);
});

test("WeChat error classification separates not-found, discovery rejection, and rate-limited failures", () => {
  const notFound = new NativeApiError(404, "official_account_not_found", "Not found");
  const discoveryRejected = new NativeApiError(502, "contact_discovery_rejected", "Contact discovery rejected");
  const oaRejected = new NativeApiError(502, "official_account_upstream_rejected", "Upstream rejected");
  const rateLimited = new NativeApiError(429, "rate_limited", "Rate limited");
  const unavailable = new NativeApiError(503, "unavailable", "Offline");

  assert.equal(isWechatNotFoundError(notFound), true);
  assert.equal(isWechatRateLimitedError(notFound), false);
  // Daemon turns missing person into 502 contact_discovery_rejected; must NOT trigger rate-limit cooldown.
  assert.equal(isWechatNotFoundError(discoveryRejected), false);
  assert.equal(isWechatRateLimitedError(discoveryRejected), false);
  assert.equal(isWechatRateLimitedError(oaRejected), true);
  assert.equal(isWechatRateLimitedError(rateLimited), true);
  assert.equal(isWechatNotFoundError(unavailable), false);
  assert.equal(isWechatRateLimitedError(unavailable), false);
});

test("useOmniLocalSearch never calls unfiltered /favorites or /moments and pauses while IME composing", async () => {
  const doc = ensureFakeDom();
  const calls = [];
  const fakeConnection = {
    session: {
      snapshot: () => ({ account: "acct1", accounts: [], threads: [], contacts: [] }),
      client: {
        contacts: async (_a, opts) => {
          calls.push({ route: "contacts", opts });
          return { items: [], nextCursor: null };
        },
        groups: async (_a, opts) => {
          calls.push({ route: "groups", opts });
          return { items: [], nextCursor: null };
        },
        officialAccounts: async (_a, opts) => {
          calls.push({ route: "officialAccounts", opts });
          return { items: [], nextCursor: null, total: 0 };
        },
        officialAccountsFeed: async (_a, opts) => {
          calls.push({ route: "officialAccountsFeed", opts });
          return { items: [], nextCursor: null, scanComplete: true };
        },
        searchMessages: async (_a, opts) => {
          calls.push({ route: "messages", opts });
          return { items: [], nextCursor: null };
        },
        favorites: async (_a, opts) => {
          calls.push({ route: "favorites", opts });
          return { items: [], nextCursor: null, usage: null, scanComplete: true, synced: true, pendingDetailsCount: 0 };
        },
        moments: async (_a, opts) => {
          calls.push({ route: "moments", opts });
          return { items: [], next: null, notice: null, scanComplete: true, savedCount: 0, partial: true };
        },
      },
    },
  };

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  try {
    // Empty query in All, Favorites, and Moments must NEVER call /favorites or /moments.
    for (const scope of ["all", "favorites", "moments"]) {
      await act(async () => {
        root.render(createElement(LocalSearchHarness, { connection: fakeConnection, account: "acct1", query: "", scope, composing: false }));
      });
      await settle();
    }
    assert.equal(
      calls.some((c) => c.route === "favorites"),
      false,
    );
    assert.equal(
      calls.some((c) => c.route === "moments"),
      false,
    );

    // While composing IME input, no local search query fires.
    calls.length = 0;
    await act(async () => {
      root.render(createElement(LocalSearchHarness, { connection: fakeConnection, account: "acct1", query: "kafei", scope: "favorites", composing: true }));
    });
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.equal(calls.length, 0);

    // Once committed, local favorites search runs strictly with `search`.
    await act(async () => {
      root.render(createElement(LocalSearchHarness, { connection: fakeConnection, account: "acct1", query: "咖啡", scope: "favorites", composing: false }));
    });
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.equal(calls.length, 1);
    assert.equal(calls[0].route, "favorites");
    assert.equal(calls[0].opts.search, "咖啡");
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("useOmniWechatLookup never auto-fires while typing and caches hits and not-found misses", async () => {
  const doc = ensureFakeDom();
  let personCalls = 0;
  let oaCalls = 0;
  const fakeConnection = {
    session: {
      client: {
        searchContacts: async (_a, query) => {
          personCalls += 1;
          return {
            displayName: query,
            recipientRef: "ref-person",
            expiresAt: Math.floor(Date.now() / 1000) + 600,
            source: "wechat",
            request: null,
            contactId: null,
          };
        },
        searchOfficialAccounts: async () => {
          oaCalls += 1;
          throw new NativeApiError(404, "official_account_not_found", "Not found");
        },
      },
    },
  };

  const cache = new OmniWechatCache();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let latest;
  const onState = (state) => {
    latest = state;
  };

  try {
    await act(async () => {
      root.render(createElement(WechatLookupHarness, { connection: fakeConnection, account: "acct1", query: "avery.example", cache, onState }));
    });
    await new Promise((resolve) => setTimeout(resolve, 700));
    // Zero automatic requests after 700 ms (old 600 ms auto-fire is gone!).
    assert.equal(personCalls, 0);
    assert.equal(oaCalls, 0);
    assert.equal(latest.entries.person.status, "idle");

    // Explicit trigger runs once and caches.
    await act(async () => {
      latest.lookup("person");
    });
    await settle();
    assert.equal(personCalls, 1);
    assert.equal(latest.entries.person.status, "found");

    // Changing query and returning reuses cache without repeating CGI 106.
    await act(async () => {
      root.render(createElement(WechatLookupHarness, { connection: fakeConnection, account: "acct1", query: "other", cache, onState }));
    });
    await act(async () => {
      root.render(createElement(WechatLookupHarness, { connection: fakeConnection, account: "acct1", query: "avery.example", cache, onState }));
    });
    assert.equal(latest.entries.person.status, "found");
    assert.equal(personCalls, 1);
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("OmniWechatSection renders distinct Person and Official account tags on both Find rows and returned results", async () => {
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { Command } = await import("cmdk");
  const { OmniWechatSection } = await import("../src/omni-search/omni-wechat-section.tsx");

  const idleMarkup = renderToStaticMarkup(
    createElement(
      Command,
      null,
      createElement(
        Command.List,
        null,
        createElement(OmniWechatSection, {
          query: "harbourweather",
          targets: ["person", "official_account"],
          entries: { person: { status: "idle" }, official_account: { status: "idle" } },
          cooldownRemaining: { person: false, official_account: false },
          onLookup: () => {},
          onCancel: () => {},
          onSelectPerson: () => {},
          onSelectOfficialAccount: () => {},
        }),
      ),
    ),
  );
  assert.match(idleMarkup, /class="omni-kind-tag is-person"[^>]*>Person</);
  assert.match(idleMarkup, /class="omni-kind-tag is-official"[^>]*>Official account</);

  const foundMarkup = renderToStaticMarkup(
    createElement(
      Command,
      null,
      createElement(
        Command.List,
        null,
        createElement(OmniWechatSection, {
          query: "harbourweather",
          targets: ["person", "official_account"],
          entries: {
            person: {
              status: "found",
              payload: {
                target: "person",
                result: {
                  displayName: "Avery",
                  recipientRef: "ref-1",
                  expiresAt: 1_900_000_000,
                  source: "wechat",
                  request: null,
                  contactId: null,
                },
              },
            },
            official_account: {
              status: "found",
              payload: {
                target: "official_account",
                result: {
                  displayName: "Harbour Weather",
                  kind: "subscription",
                  verified: true,
                  hasMenu: false,
                  menuItemCount: 0,
                  followed: false,
                  targetRef: "oa-ref",
                  expiresAt: 1_900_000_000,
                },
              },
            },
          },
          cooldownRemaining: { person: false, official_account: false },
          onLookup: () => {},
          onCancel: () => {},
          onSelectPerson: () => {},
          onSelectOfficialAccount: () => {},
        }),
      ),
    ),
  );
  assert.match(foundMarkup, /class="omni-kind-tag is-person"[^>]*>Person</);
  assert.match(foundMarkup, /class="omni-kind-tag is-official"[^>]*>Official account</);
  assert.match(foundMarkup, /Harbour Weather/);
  assert.match(foundMarkup, /Avery/);
});

test("useOmniLocalSearch keeps anyLoading true during debounce, ignores trailing whitespace, and clears loading on mid-flight IME composition", async () => {
  const doc = ensureFakeDom();
  let callCount = 0;
  let resolvePending = null;
  const fakeConnection = {
    session: {
      snapshot: () => ({ account: "acct1", accounts: [], threads: [], contacts: [] }),
      client: {
        favorites: (_a, params, signal) => {
          callCount += 1;
          if (params.search === "hang") {
            return new Promise((resolve) => {
              resolvePending = resolve;
              signal?.addEventListener("abort", () => resolve({ items: [], nextCursor: null, scanComplete: true }));
            });
          }
          return Promise.resolve({ items: [], nextCursor: null, scanComplete: true, synced: true, pendingDetailsCount: 0 });
        },
      },
    },
  };

  let latest = null;
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(
        createElement(LocalSearchHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "coffee",
          scope: "favorites",
          composing: false,
          onState: (s) => {
            latest = s;
          },
        }),
      );
    });
    await settle();
    assert.equal(callCount, 1);
    assert.equal(latest.anyLoading, false);

    // Trailing space must NOT re-fetch.
    await act(async () => {
      root.render(
        createElement(LocalSearchHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "coffee   ",
          scope: "favorites",
          composing: false,
          onState: (s) => {
            latest = s;
          },
        }),
      );
    });
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.equal(callCount, 1);

    // Typing a new query sets anyLoading=true immediately during the 150 ms debounce window so empty state never flashes.
    await act(async () => {
      root.render(
        createElement(LocalSearchHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "hang",
          scope: "favorites",
          composing: false,
          onState: (s) => {
            latest = s;
          },
        }),
      );
    });
    assert.equal(latest.anyLoading, true);
    assert.equal(callCount, 1);

    // Wait past debounce so the in-flight request starts, then enter IME composition mid-flight.
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.equal(callCount, 2);
    assert.equal(latest.anyLoading, true);
    await act(async () => {
      root.render(
        createElement(LocalSearchHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "hang",
          scope: "favorites",
          composing: true,
          onState: (s) => {
            latest = s;
          },
        }),
      );
    });
    assert.equal(latest.anyLoading, false);
    resolvePending?.({ items: [], nextCursor: null, scanComplete: true });
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("useOmniWechatLookup shows cooldown notice after editing query during rejection cooldown and scopes target invalidation", async () => {
  const doc = ensureFakeDom();
  const cache = new OmniWechatCache();
  cache.setFound(
    "acct1",
    {
      target: "official_account",
      result: {
        displayName: "Harbour Weather",
        kind: "subscription",
        verified: true,
        hasMenu: false,
        menuItemCount: 0,
        followed: false,
        targetRef: "oa-ref",
        expiresAt: Math.floor(Date.now() / 1000) + 600,
      },
    },
    Date.now(),
    "harbourweather",
  );

  let personCalls = 0;
  const fakeConnection = {
    session: {
      client: {
        searchContacts: () => {
          personCalls += 1;
          return Promise.reject(new NativeApiError(429, "rate_limited", "Rate limited"));
        },
        searchOfficialAccounts: () => Promise.reject(new Error("unexpected OA call")),
      },
    },
  };

  let latest = null;
  const onState = (state) => {
    latest = state;
  };
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(createElement(WechatLookupHarness, { connection: fakeConnection, account: "acct1", query: "first.id", cache, onState }));
    });
    await act(async () => {
      latest.lookup("person");
    });
    await settle();
    assert.equal(personCalls, 1);
    assert.equal(latest.entries.person.status, "error");
    assert.equal(latest.cooldownRemaining.person, true);

    // Editing query resets to idle, and clicking Find person during cooldown shows cooldown notice instead of silent no-op.
    await act(async () => {
      root.render(createElement(WechatLookupHarness, { connection: fakeConnection, account: "acct1", query: "second.id", cache, onState }));
    });
    assert.equal(latest.entries.person.status, "idle");
    await act(async () => {
      latest.lookup("person");
    });
    assert.equal(personCalls, 1);
    assert.equal(latest.entries.person.status, "error");
    assert.equal(latest.cooldownRemaining.person, true);

    // Invalidating person target never evicts cached Official Accounts.
    await act(async () => {
      latest.invalidateTarget("person");
    });
    assert.equal(cache.get("acct1", "official_account", "harbourweather")?.kind, "found");
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("OmniLocalSections renders Search older instead of empty See all when scanComplete is false with zero page-1 hits", async () => {
  const doc = ensureFakeDom();
  if (!doc.getElementsByTagName) {
    const head = doc.createElement("head");
    doc.getElementsByTagName = () => [head];
  }
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { Command } = await import("cmdk");
  const { OmniLocalSections } = await import("../src/omni-search/omni-local-sections.tsx");

  const markup = renderToStaticMarkup(
    createElement(
      Command,
      null,
      createElement(
        Command.List,
        null,
        createElement(OmniLocalSections, {
          connection: {},
          account: "acct1",
          here: { server: "local", account: "acct1" },
          scope: "all",
          trimmed: "rare-term",
          visibleSections: ["favorites"],
          scopeLabel: () => "Favorites",
          sectionHits: () => [],
          sectionHasMore: () => true,
          sectionLoading: () => false,
          sectionNeedsScanOlder: () => true,
          pages: { favorites: { nextCursor: "cursor-1", loading: false, error: "", scanComplete: false } },
          favoritesCoverage: { synced: true, pendingDetailsCount: 0 },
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
      ),
    ),
  );
  assert.match(markup, /Search older/);
  assert.doesNotMatch(markup, /See all/);
});

test("useOmniLocalSearch clears an expired or invalid cursor on error so retry restarts from page 1 while preserving cursors on transient errors", async () => {
  const doc = ensureFakeDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);

  const cursorsSeen = [];
  let mode = "transient";
  let failNextCursorOnce = true;

  const client = {
    async searchMessages(_account, opts) {
      cursorsSeen.push(opts?.cursor ?? null);
      if (!opts?.cursor) {
        return {
          items: [{ id: "m1", threadId: "peer1", body: "alpha hit", createdAt: "2026-12-01T00:00:00Z" }],
          nextCursor: "cur-1",
          scanComplete: false,
        };
      }
      if (failNextCursorOnce) {
        failNextCursorOnce = false;
        if (mode === "transient") throw new Error("temporary network drop");
        throw new NativeApiError(409, "pagination_cursor_expired");
      }
      return {
        items: [{ id: "m2", threadId: "peer1", body: "alpha older hit", createdAt: "2026-11-01T00:00:00Z" }],
        nextCursor: null,
        scanComplete: true,
      };
    },
  };
  const connection = {
    session: {
      snapshot: () => ({ account: "acct1", accounts: [], threads: [], contacts: [] }),
      people: { named: async () => {}, knownName: () => undefined },
      client,
    },
  };
  let latest;
  const onState = (state) => {
    latest = state;
  };

  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(createElement(LocalSearchHarness, { connection, account: "acct1", scope: "messages", query: "alpha", composing: false, onState }));
    });
    await settle();
    assert.equal(latest.pages.messages.nextCursor, "cur-1");

    // 1. Transient error keeps cur-1 so readMore retries from cur-1.
    await act(async () => {
      latest.readMore("messages");
    });
    await settle();
    assert.equal(latest.pages.messages.nextCursor, "cur-1");
    assert.ok(latest.pages.messages.error);

    await act(async () => {
      latest.readMore("messages");
    });
    await settle();
    assert.deepEqual(cursorsSeen, [null, "cur-1", "cur-1"]);
    assert.equal(latest.pages.messages.error, "");
    assert.equal(latest.hits.length, 2);

    // 2. pagination_cursor_expired clears nextCursor so retry restarts from page 1 (cursor=null).
    cursorsSeen.length = 0;
    mode = "expired";
    failNextCursorOnce = true;
    await act(async () => {
      root.render(createElement(LocalSearchHarness, { connection, account: "acct1", scope: "messages", query: "beta", composing: false, onState }));
    });
    await new Promise((r) => setTimeout(r, 260));
    await act(async () => {});
    assert.equal(latest.pages.messages.nextCursor, "cur-1");

    await act(async () => {
      latest.readMore("messages");
    });
    await settle();
    assert.equal(latest.pages.messages.nextCursor, null);
    assert.equal(latest.pages.messages.scanComplete, undefined);
    assert.ok(latest.pages.messages.error);

    await act(async () => {
      latest.readMore("messages");
    });
    await settle();
    assert.deepEqual(cursorsSeen, [null, "cur-1", null]);
    assert.equal(latest.pages.messages.error, "");
    assert.equal(latest.pages.messages.nextCursor, "cur-1");
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("fetchLocalSourcePage excludes Official Accounts from Friends and Other people while advancing past all-OA pages", async () => {
  const { fetchLocalSourcePage } = await import("../src/omni-search/omni-local-fetch.ts");
  const requestedCursors = [];
  const connection = {
    session: {
      snapshot: () => ({ account: "acct1", accounts: [], threads: [], contacts: [] }),
      client: {
        contacts: async (_account, opts) => {
          requestedCursors.push({ relation: opts.relation, cursor: opts.cursor ?? null });
          if (opts.relation === "friend" && !opts.cursor) {
            return {
              items: [
                {
                  id: "gh_sim_harbour",
                  displayName: "Harbour Hiking Club",
                  relation: "friend",
                  classification: { category: "business", businessKind: "official_account" },
                },
                {
                  id: "weixin",
                  displayName: "WeChat Team",
                  relation: "friend",
                  classification: { category: "system" },
                },
              ],
              nextCursor: "page-2",
            };
          }
          if (opts.relation === "friend" && opts.cursor === "page-2") {
            return {
              items: [
                {
                  id: "custom_verified_biz",
                  displayName: "Verified Partner",
                  relation: "friend",
                  classification: { category: "business", businessKind: "service_account" },
                },
                {
                  id: "sim_alex",
                  displayName: "Alex Morgan",
                  relation: "friend",
                  classification: { category: "person" },
                },
              ],
              nextCursor: "page-3",
            };
          }
          if (opts.relation === "non_contact") {
            return {
              items: [
                {
                  id: "gh_sim_weather",
                  displayName: "Harbour Weather",
                  relation: "non_contact",
                  classification: { category: "business", businessKind: "official_account" },
                },
                {
                  id: "stranger_1",
                  displayName: "Taylor Brooks",
                  relation: "non_contact",
                  classification: { category: "person" },
                },
              ],
              nextCursor: null,
            };
          }
          return { items: [], nextCursor: null };
        },
        officialAccounts: async () => ({
          items: [
            {
              id: "gh_sim_harbour",
              displayName: "Harbour Hiking Club",
              kind: "subscription",
              verified: true,
              followed: true,
              starred: true,
              muted: false,
              pinned: false,
            },
          ],
          nextCursor: null,
          total: 1,
        }),
      },
    },
  };

  const controller = new AbortController();
  // Friends skips an all-OA page 1 and surfaces only personal friends from page 2.
  const friends = await fetchLocalSourcePage({
    connection,
    account: "acct1",
    source: "contacts",
    search: "",
    limit: 6,
    signal: controller.signal,
  });
  assert.deepEqual(
    friends.rows.map((row) => row.id),
    ["sim_alex"],
  );
  assert.equal(friends.nextCursor, "page-3");
  assert.deepEqual(requestedCursors, [
    { relation: "friend", cursor: null },
    { relation: "friend", cursor: "page-2" },
  ]);

  // Other people also excludes unfollowed Official Accounts.
  const nonContacts = await fetchLocalSourcePage({
    connection,
    account: "acct1",
    source: "non_contact",
    search: "",
    limit: 6,
    signal: controller.signal,
  });
  assert.deepEqual(
    nonContacts.rows.map((row) => row.id),
    ["stranger_1"],
  );

  // Official accounts still appear in their own group.
  const oas = await fetchLocalSourcePage({
    connection,
    account: "acct1",
    source: "officialAccounts",
    search: "",
    limit: 4,
    signal: controller.signal,
  });
  assert.deepEqual(
    oas.rows.map((row) => row.id),
    ["gh_sim_harbour"],
  );
});

test("stale results from an earlier query stay dimmed, disabled, and unselectable until the new query settles", async () => {
  const doc = ensureFakeDom();
  if (!doc.getElementsByTagName) {
    const head = doc.createElement("head");
    doc.getElementsByTagName = () => [head];
  }
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { Command } = await import("cmdk");
  const { OmniLocalSections } = await import("../src/omni-search/omni-local-sections.tsx");

  const pendingResolvers = [];
  const fakeConnection = {
    session: {
      snapshot: () => ({ account: "acct1", accounts: [], threads: [], contacts: [] }),
      people: { named: async () => {}, knownName: () => undefined },
      client: {
        contacts: async (_a, opts) => {
          if (!opts.query) {
            return {
              items: [
                { id: "sim_alex", displayName: "Alex Morgan", relation: "friend", classification: { category: "person" } },
                { id: "sim_daniel", displayName: "Daniel Park", relation: "friend", classification: { category: "person" } },
              ],
              nextCursor: null,
            };
          }
          return await new Promise((resolve) => {
            pendingResolvers.push(() => resolve({ items: [], nextCursor: null }));
          });
        },
        groups: async () => ({ items: [], nextCursor: null }),
        officialAccounts: async () => ({ items: [], nextCursor: null, total: 0 }),
        officialAccountsFeed: async () => ({ items: [], nextCursor: null, scanComplete: true }),
        searchMessages: async () => ({ items: [], nextCursor: null }),
        favorites: async () => ({ items: [], nextCursor: null, usage: null, scanComplete: true, synced: true, pendingDetailsCount: 0 }),
        moments: async () => ({ items: [], next: null, notice: null, scanComplete: true, savedCount: 0, partial: true }),
      },
    },
  };

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let localState;
  let selectionState;
  const onCombinedState = ({ local, selection }) => {
    localState = local;
    selectionState = selection;
  };

  try {
    // 1. Initial empty query loads friends and highlights the first friend.
    await act(async () => {
      root.render(createElement(CombinedSelectionHarness, { connection: fakeConnection, account: "acct1", query: "", scope: "all", onState: onCombinedState }));
    });
    await settle();
    assert.equal(localState.stale, false);
    assert.equal(localState.pending, false);
    assert.deepEqual(
      localState.hits.map((h) => h.id),
      ["sim_alex", "sim_daniel"],
    );
    assert.equal(selectionState.value, "contacts:sim_alex");

    // 2. Typing "harbourw" immediately marks previous hits stale and clears cmdk selection before debounce even finishes.
    await act(async () => {
      root.render(
        createElement(CombinedSelectionHarness, { connection: fakeConnection, account: "acct1", query: "harbourw", scope: "all", onState: onCombinedState }),
      );
    });
    assert.equal(localState.stale, true);
    assert.equal(localState.pending, true);
    assert.equal(localState.anyLoading, true);
    assert.match(selectionState.value, /^__pending__:/);

    // Automatic cmdk selection attempts while pending (e.g. Command.Input search effect) are blocked so Enter cannot activate stale rows or WeChat lookup.
    const previousSentinel = selectionState.value;
    await act(async () => {
      selectionState.onValueChange("wechat:person:find");
    });
    assert.match(selectionState.value, /^__pending__:/);
    assert.notEqual(selectionState.value, previousSentinel);
    assert.notEqual(selectionState.value, "contacts:sim_alex");
    assert.notEqual(selectionState.value, "wechat:person:find");

    // Rendered stale sections dim rows, disable every Command.Item, and hide See all / Load more.
    const staleGroupHit = { id: "room_1@chatroom", name: "Weekend trip", subtitle: "Group", kind: "groups", source: "groups" };
    const staleMarkup = renderToStaticMarkup(
      createElement(
        Command,
        null,
        createElement(
          Command.List,
          null,
          createElement(OmniLocalSections, {
            connection: fakeConnection,
            account: "acct1",
            here: { server: "local", account: "acct1" },
            scope: "all",
            trimmed: "harbourw",
            stale: true,
            visibleSections: ["groups"],
            scopeLabel: () => "Groups",
            sectionHits: () => [staleGroupHit],
            sectionHasMore: () => true,
            sectionLoading: () => false,
            sectionNeedsScanOlder: () => false,
            pages: {},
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
        ),
      ),
    );
    assert.match(staleMarkup, /omni-group-wrap[^"]*is-stale/);
    assert.match(staleMarkup, /aria-disabled="true"/);
    assert.match(staleMarkup, /data-disabled="true"/);
    assert.doesNotMatch(staleMarkup, /See all/);

    // 3. Even after debounce fires and contacts is still in-flight, old friends remain stale & unselectable.
    await new Promise((r) => setTimeout(r, 200));
    await act(async () => {});
    assert.equal(localState.stale, true);
    assert.equal(localState.pending, true);
    assert.match(selectionState.value, /^__pending__:/);

    // 4. Once the new query finishes with 0 matches, stale friends clear and selection resumes cleanly.
    await act(async () => {
      for (const resolve of pendingResolvers.splice(0)) resolve();
    });
    await settle();
    assert.equal(localState.stale, false);
    assert.equal(localState.pending, false);
    assert.deepEqual(localState.hits, []);
    assert.equal(selectionState.value, "wechat:person:find");
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("a single failing local source keeps pending true while other sources load, and capture-phase pointer hover still selects enabled items", async () => {
  const doc = ensureFakeDom();
  const pendingContacts = [];
  const fakeConnection = {
    session: {
      snapshot: () => ({ account: "acct1", accounts: [], threads: [], contacts: [] }),
      client: {
        contacts: async (_a, opts) => {
          if (!opts.query) {
            return {
              items: [{ id: "sim_alex", displayName: "Alex Morgan", relation: "friend", classification: { category: "person" } }],
              nextCursor: null,
            };
          }
          return await new Promise((resolve) => {
            pendingContacts.push(() =>
              resolve({
                items: opts.relation === "friend" ? [{ id: "sim_mei", displayName: "Mei Chen", relation: "friend" }] : [],
                nextCursor: null,
              }),
            );
          });
        },
        groups: async () => ({ items: [], nextCursor: null }),
        officialAccounts: async () => ({ items: [], nextCursor: null, total: 0 }),
        officialAccountsFeed: async () => ({ items: [], nextCursor: null, scanComplete: true }),
        searchMessages: async () => {
          throw new NativeApiError(503, "unavailable", "Offline");
        },
        favorites: async () => ({ items: [], nextCursor: null, usage: null, scanComplete: true, synced: true, pendingDetailsCount: 0 }),
        moments: async () => ({ items: [], next: null, notice: null, scanComplete: true, savedCount: 0, partial: true }),
      },
    },
  };

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let localState;
  let selectionState;
  const onState = ({ local, selection }) => {
    localState = local;
    selectionState = selection;
  };

  try {
    await act(async () => {
      root.render(createElement(CombinedSelectionHarness, { connection: fakeConnection, account: "acct1", query: "", scope: "all", onState }));
    });
    await settle();
    assert.equal(selectionState.value, "contacts:sim_alex");

    // Type "Mei": messages rejects immediately after debounce while contacts is still in flight.
    await act(async () => {
      root.render(createElement(CombinedSelectionHarness, { connection: fakeConnection, account: "acct1", query: "Mei", scope: "all", onState }));
    });
    await new Promise((r) => setTimeout(r, 200));
    await act(async () => {});

    // Stale hits cleared so the error banner is never mixed with old rows, yet pending stays true so On WeChat is NOT auto-selected.
    assert.ok(localState.pages.messages?.error);
    assert.equal(localState.stale, false);
    assert.equal(localState.pending, true);
    assert.match(selectionState.value, /^__pending__:/);

    // Explicit capture-phase pointer hover over an enabled On WeChat row works while pending.
    const fakeItem = doc.createElement("div");
    fakeItem.closest = (selector) => (selector.includes("[cmdk-item]") ? fakeItem : null);
    await act(async () => {
      selectionState.onListPointerMove({ target: fakeItem });
      selectionState.onValueChange("wechat:official_account:find");
    });
    assert.equal(selectionState.value, "wechat:official_account:find");

    // Once contacts resolves with Mei Chen, local search settles cleanly.
    await act(async () => {
      for (const resolve of pendingContacts.splice(0)) resolve();
    });
    await settle();
    assert.equal(localState.pending, false);
    assert.deepEqual(
      localState.hits.map((hit) => hit.id),
      ["sim_mei"],
    );
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("automatic cmdk fallback does not lock selection onto a later-ranked row when parallel sources resolve out of order", async () => {
  const doc = ensureFakeDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  let selection;
  const onState = (next) => {
    selection = next;
  };

  try {
    // 1. Start on an empty Friends query (`selectedValue === ""`), then switch to Other people.
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0contacts\0Mei",
          pending: false,
          selectableValues: [],
          simulateCmdkMountAutoSelect: true,
          onState,
        }),
      );
    });
    assert.equal(selection.value, "");

    // `non_contact` (Mei Rivera) returns before `unknown` (Mei Chen), so `pending` flips false
    // and cmdk's layout-time mount effect calls `onValueChange("otherPeople:sim_outsider")` on the
    // new queryKey with no user interaction.
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0otherPeople\0Mei",
          pending: false,
          selectableValues: ["otherPeople:sim_outsider"],
          simulateCmdkMountAutoSelect: true,
          onState,
        }),
      );
    });
    assert.equal(selection.value, "otherPeople:sim_outsider");

    // Moments later, `unknown` (Mei Chen) arrives and sorts ahead of Mei Rivera.
    // Because the prior onValueChange was automatic (not keyboard/pointer), highlight MUST move to row 1.
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0otherPeople\0Mei",
          pending: false,
          selectableValues: ["otherPeople:sim_mei", "otherPeople:sim_outsider"],
          simulateCmdkMountAutoSelect: true,
          onState,
        }),
      );
    });
    assert.equal(selection.value, "otherPeople:sim_mei");

    // 2. Same in All scope when a lower section (Groups) arrives before Friends.
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: true,
          selectableValues: [],
          simulateCmdkMountAutoSelect: true,
          onState,
        }),
      );
    });
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: false,
          selectableValues: ["groups:room_1"],
          simulateCmdkMountAutoSelect: true,
          onState,
        }),
      );
    });
    assert.equal(selection.value, "groups:room_1");
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: false,
          selectableValues: ["contacts:sim_alex", "groups:room_1"],
          simulateCmdkMountAutoSelect: true,
          onState,
        }),
      );
    });
    assert.equal(selection.value, "contacts:sim_alex");

    // 3. Explicit user navigation (ArrowDown or touch/click without hover) DOES lock selection against later arrivals above it.
    await act(async () => {
      selection.onDialogKeyDown({ key: "ArrowDown", ctrlKey: false, preventDefault() {} });
      selection.onValueChange("groups:room_1");
    });
    assert.equal(selection.value, "groups:room_1");
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: false,
          selectableValues: ["contacts:sim_0", "contacts:sim_alex", "groups:room_1"],
          onState,
        }),
      );
    });
    assert.equal(selection.value, "groups:room_1");

    // 4. An automatic fallback after the user's selected item unmounts unlocks `userSelectedKey`
    // so later higher-ranked results become row 1 again.
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: false,
          selectableValues: ["contacts:sim_alex"],
          onState,
        }),
      );
      selection.onValueChange("contacts:sim_alex");
    });
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: false,
          selectableValues: ["contacts:sim_0", "contacts:sim_alex"],
          onState,
        }),
      );
    });
    assert.equal(selection.value, "contacts:sim_0");

    // 5. Clicking a row without prior hover (e.g. touch tap) marks user-initiated selection,
    // while clicking a nested button does not, and `trackWechatLookup` clears the interaction flag
    // so an immediate unmount fallback cannot clobber the WeChat hold.
    const fakeItem = doc.createElement("div");
    fakeItem.closest = (selector) => (selector.includes("[cmdk-item]") ? fakeItem : null);
    const fakeButton = doc.createElement("button");
    fakeButton.closest = (selector) => (selector === "button" ? fakeButton : fakeItem);

    await act(async () => {
      selection.onListClick({ target: fakeButton });
      await Promise.resolve();
      selection.onValueChange("contacts:sim_alex");
      selection.clearListPointerInteraction();
    });
    // Button click was ignored, so selection was automatic and resets to row 1 on next update.
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: false,
          selectableValues: ["contacts:sim_0", "contacts:sim_alex"],
          onState,
        }),
      );
    });
    assert.equal(selection.value, "contacts:sim_0");

    // Real browsers drain microtasks between React's capture and bubble pointer listeners;
    // pointer hover and row click must still survive that microtask checkpoint and lock row 2.
    await act(async () => {
      selection.onListPointerMove({ target: fakeItem });
      await Promise.resolve();
      selection.onValueChange("contacts:sim_alex");
      selection.clearListPointerInteraction();
    });
    assert.equal(selection.value, "contacts:sim_alex");
    await act(async () => {
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: false,
          selectableValues: ["contacts:sim_top", "contacts:sim_0", "contacts:sim_alex"],
          onState,
        }),
      );
    });
    assert.equal(selection.value, "contacts:sim_alex");

    // Hovering an already-selected row (where cmdk skips onValueChange) must still clear
    // the flag in bubble cleanup so a later automatic fallback is not misclassified.
    await act(async () => {
      selection.onListPointerMove({ target: fakeItem });
      await Promise.resolve();
      selection.clearListPointerInteraction();
      selection.onValueChange("contacts:sim_0");
    });
    assert.equal(selection.value, "contacts:sim_top");

    // Click without prior hover survives the capture-to-bubble microtask checkpoint too.
    await act(async () => {
      selection.onListClick({ target: fakeItem });
      await Promise.resolve();
      selection.onValueChange("contacts:sim_alex");
      selection.clearListPointerInteraction();
    });
    assert.equal(selection.value, "contacts:sim_alex");

    // Clicking Find person and calling `trackWechatLookup` clears `userInteractingRef` so an
    // automatic fallback during loading stays held off local rows.
    const loadingEntries = { person: { status: "loading" }, official_account: { status: "idle" } };
    await act(async () => {
      selection.onListClick({ target: fakeItem });
      await Promise.resolve();
      selection.trackWechatLookup("person");
      selection.clearListPointerInteraction();
      root.render(
        createElement(SelectionHarness, {
          queryKey: "acct1\0all\0weekend",
          pending: false,
          selectableValues: ["contacts:sim_0", "contacts:sim_alex"],
          wechatEntries: loadingEntries,
          onState,
        }),
      );
    });
    await act(async () => {
      selection.onValueChange("contacts:sim_0");
    });
    assert.match(selection.value, /^__wechat_hold__:person:/);
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});
