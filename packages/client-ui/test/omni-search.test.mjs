import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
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

function LocalSearchHarness({ connection, account, query, scope, composing, onState }) {
  const state = useOmniLocalSearch({ connection, account, query, scope, composing });
  onState?.(state);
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

test("WeChat error classification separates not-found from rate-limited failures", () => {
  const notFound = new NativeApiError(404, "official_account_not_found", "Not found");
  const rejected = new NativeApiError(400, "contact_discovery_rejected", "Rejected");
  const unavailable = new NativeApiError(503, "unavailable", "Offline");

  assert.equal(isWechatNotFoundError(notFound), true);
  assert.equal(isWechatRateLimitedError(notFound), false);
  assert.equal(isWechatNotFoundError(rejected), false);
  assert.equal(isWechatRateLimitedError(rejected), true);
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
          return Promise.reject(new NativeApiError(429, "contact_discovery_rejected", "Rate limited"));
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
