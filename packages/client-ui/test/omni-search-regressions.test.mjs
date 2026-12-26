import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement, useCallback, useRef } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { QueryClientProvider } from "@tanstack/react-query";
import { NativeApiError } from "@agent-wechat/shared";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";
import { ContactQueries } from "../src/contact-queries.ts";
import { OfficialAccountActionError } from "../src/official-accounts/official-account-error.ts";
import { OmniWechatCache, WECHAT_MIN_LOOKUP_INTERVAL_MS } from "../src/omni-search/omni-search-types.ts";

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

const { useOmniWechatLookup } = await import("../src/omni-search/use-omni-wechat-lookup.ts");
const { useOmniCommandSelection } = await import("../src/omni-search/use-omni-command-selection.ts");
const { nextOmniContactSendEvent, useOmniPersonSync } = await import("../src/omni-search/omni-wechat-sync.ts");
const { OmniSearchHost } = await import("../src/omni-search.tsx");
const { useOfficialAccountFollow } = await import("../src/official-accounts/official-account-dialogs.tsx");
const { useContactCardState } = await import("../src/contact-card-state.ts");

const settle = () => new Promise((resolve) => setTimeout(resolve, 10));

function WechatClockHarness({ connection, account, query, cache, now, onState }) {
  onState(useOmniWechatLookup({ connection, account, query, cache, now }));
  return null;
}

function PersonSyncHarness({
  connection,
  account,
  query,
  cache,
  requests,
  contacts,
  personTargetVisible,
  suspended = false,
  contactSendEvent,
  localValues = [],
  onState,
}) {
  const wechat = useOmniWechatLookup({ connection, account, query, cache });
  const pendingPersonRefreshQueryRef = useRef(null);
  const cardOpenedForQueryRef = useRef(null);
  const lookupKey = `${account}\0${query.trim()}`;
  const personEntry = wechat.entries.person;
  const foundPerson = personEntry.status === "found" && personEntry.payload.target === "person" ? personEntry.payload.result : null;
  const selectableValues = [...localValues];
  for (const target of ["person", "official_account"]) {
    const entry = wechat.entries[target];
    if (entry.status === "idle") selectableValues.push(`wechat:${target}:find`);
    else if (entry.status === "found") selectableValues.push(`wechat:${target}:found`);
  }
  const selection = useOmniCommandSelection({
    queryKey: `${account}\0all\0${query.trim()}`,
    pending: false,
    selectableValues,
    wechatEntries: wechat.entries,
  });
  const selectionValueRef = useRef(selection.value);
  selectionValueRef.current = selection.value;
  const onRefreshStart = useCallback(() => {
    if (selectionValueRef.current === "wechat:person:found") {
      selection.trackWechatLookup("person");
    }
  }, [selection.trackWechatLookup]);
  useOmniPersonSync({
    connection,
    account,
    requests,
    contacts,
    foundPerson,
    lookupKey,
    personTargetVisible,
    suspended,
    contactSendEvent,
    pendingPersonRefreshQueryRef,
    cardOpenedForQueryRef,
    onRefreshStart,
    refreshFound: wechat.refreshFound,
    invalidateTarget: wechat.invalidateTarget,
  });
  onState({
    wechat,
    selection,
    markPendingDialog: () => {
      pendingPersonRefreshQueryRef.current = lookupKey;
      cardOpenedForQueryRef.current = lookupKey;
    },
  });
  return null;
}

function ContactCardStateHarness({ connection, account, selection, changed, onSendOperation, onState }) {
  onState(useContactCardState({ connection, account, selection, changed, onSendOperation, review: () => {} }));
  return null;
}

function WechatSelectionHarness({ connection, account, query, scope, cache, localValues, pending = false, onState }) {
  const wechat = useOmniWechatLookup({ connection, account, query, cache });
  const selectableValues = [...localValues];
  for (const target of ["person", "official_account"]) {
    const entry = wechat.entries[target];
    if (entry.status === "idle") selectableValues.push(`wechat:${target}:find`);
    else if (entry.status === "found") selectableValues.push(`wechat:${target}:found`);
  }
  const selection = useOmniCommandSelection({
    queryKey: `${account}\0${scope}\0${query.trim()}`,
    pending,
    selectableValues,
    wechatEntries: wechat.entries,
  });
  onState({ wechat, selection, selectableValues });
  return null;
}

function OfficialAccountFollowHarness({ onFollow, onOpenExisting, onClose, onState }) {
  onState(useOfficialAccountFollow({ onFollow, onOpenExisting, onClose }));
  return null;
}

function makeRequest(overrides = {}) {
  return {
    id: "fr_1",
    peerId: "v3_avery@stranger",
    displayName: "v3_avery@stranger",
    direction: "outgoing",
    message: "Hello!",
    updatedAt: 1_700_000_000,
    version: "v1",
    isContact: false,
    actionable: false,
    history: [{ direction: "outgoing", message: "Hello!", timestamp: 1_700_000_000 }],
    ...overrides,
  };
}

test("502 contact_discovery_rejected shows truthful message without a 10-second cooldown so a corrected ID searches right away", async () => {
  const doc = ensureFakeDom();
  let clockMs = 1_700_000_000_000;
  const calls = [];
  const fakeConnection = {
    session: {
      client: {
        searchContacts: async (_account, query) => {
          calls.push(query);
          if (query === "typo.id") {
            throw new NativeApiError(502, "contact_discovery_rejected", "Contact discovery rejected");
          }
          return {
            displayName: query,
            recipientRef: "ref-real",
            expiresAt: Math.floor(clockMs / 1000) + 600,
            source: "wechat",
            request: null,
            contactId: null,
          };
        },
        searchOfficialAccounts: async () => {
          throw new Error("unexpected OA lookup");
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
  const now = () => clockMs;

  try {
    await act(async () => {
      root.render(createElement(WechatClockHarness, { connection: fakeConnection, account: "acct1", query: "typo.id", cache, now, onState }));
    });
    await act(async () => {
      latest.lookup("person");
    });
    await settle();

    assert.deepEqual(calls, ["typo.id"]);
    assert.equal(latest.entries.person.status, "error");
    assert.match(latest.entries.person.message, /didn’t return a person/i);
    assert.equal(latest.entries.person.cooldownUntilMs, undefined);
    assert.equal(latest.cooldownRemaining.person, false);

    // Advance just past the 1.5 s minimum interval (well inside the 10 s rate-limit cooldown)
    // and verify the corrected WeChat ID searches immediately.
    clockMs += WECHAT_MIN_LOOKUP_INTERVAL_MS + 100;
    await act(async () => {
      root.render(createElement(WechatClockHarness, { connection: fakeConnection, account: "acct1", query: "avery.example", cache, now, onState }));
    });
    assert.equal(latest.entries.person.status, "idle");
    await act(async () => {
      latest.lookup("person");
    });
    await settle();

    assert.deepEqual(calls, ["typo.id", "avery.example"]);
    assert.equal(latest.entries.person.status, "found");
    assert.equal(latest.entries.person.payload.result.displayName, "avery.example");
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("friend-request reloads leave in-flight lookups alone, ignore unrelated/no-op reloads, and preserve refreshed results across two-reload sends", async () => {
  const doc = ensureFakeDom();
  let resolveLookup = null;
  let searchCalls = 0;
  let nextResult = {
    displayName: "avery.example",
    recipientRef: "ref-1",
    expiresAt: Math.floor(Date.now() / 1000) + 600,
    source: "wechat",
    request: null,
    contactId: null,
  };
  const fakeConnection = {
    session: {
      client: {
        searchContacts: (_account, _query, signal) => {
          searchCalls += 1;
          return new Promise((resolve, reject) => {
            const onAbort = () => reject(Object.assign(new Error("aborted"), { name: "AbortError" }));
            signal?.addEventListener("abort", onAbort, { once: true });
            resolveLookup = (override) => {
              signal?.removeEventListener("abort", onAbort);
              resolve(override ?? nextResult);
            };
          });
        },
        searchOfficialAccounts: async () => {
          throw new Error("unexpected OA lookup");
        },
      },
    },
  };

  const cache = new OmniWechatCache();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let state;
  const onState = (next) => {
    state = next;
  };
  const renderWith = async (requests, contacts = []) => {
    await act(async () => {
      root.render(
        createElement(PersonSyncHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "avery.example",
          cache,
          requests,
          contacts,
          personTargetVisible: true,
          onState,
        }),
      );
    });
  };

  try {
    // 1. Start a person lookup and trigger a friend-request reload while it is still loading:
    // the in-flight lookup must NOT be aborted.
    await renderWith([]);
    await act(async () => {
      state.wechat.lookup("person");
    });
    assert.equal(state.wechat.entries.person.status, "loading");
    assert.equal(searchCalls, 1);

    const unrelatedIncoming = makeRequest({
      id: "fr_bob",
      peerId: "wxid_bob",
      displayName: "Bob",
      direction: "incoming",
      actionable: true,
    });
    await renderWith([unrelatedIncoming]);
    assert.equal(state.wechat.entries.person.status, "loading");

    await act(async () => {
      resolveLookup();
    });
    await settle();
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(searchCalls, 1);

    // 2. Identical reload (new array reference) and another unrelated incoming request leave the found person intact.
    await renderWith([{ ...unrelatedIncoming }]);
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(searchCalls, 1);

    const secondUnrelated = makeRequest({
      id: "fr_carol",
      peerId: "wxid_carol",
      displayName: "Carol",
      direction: "incoming",
      actionable: true,
    });
    await renderWith([unrelatedIncoming, secondUnrelated]);
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(searchCalls, 1);

    // 3. Two-reload sequence after sending a friend request from ContactDetailDialog:
    // Reload #1 (SSE friend_request.updated) adds the outgoing request and triggers refreshFound once.
    // Reload #2 (ContactDetailDialog changed() -> requests.refresh()) delivers a new array with identical items
    // after refreshFound finishes and MUST NOT wipe the refreshed result.
    state.markPendingDialog();
    const sentAvery = makeRequest({
      id: "fr_avery",
      peerId: "v3_avery@stranger",
      displayName: "v3_avery@stranger",
      direction: "outgoing",
      version: "v1",
      isContact: false,
      actionable: false,
    });
    nextResult = {
      displayName: "avery.example",
      recipientRef: "ref-2",
      expiresAt: Math.floor(Date.now() / 1000) + 600,
      source: "wechat",
      request: sentAvery,
      contactId: null,
    };
    await renderWith([unrelatedIncoming, secondUnrelated, sentAvery]);
    assert.equal(searchCalls, 2);
    assert.equal(state.wechat.entries.person.status, "loading");

    await act(async () => {
      resolveLookup();
    });
    await settle();
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(state.wechat.entries.person.payload.result.request?.id, "fr_avery");

    // Reload #2: new array reference, same request content -> refreshed result stays on screen!
    await renderWith([{ ...unrelatedIncoming }, { ...secondUnrelated }, { ...sentAvery }]);
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(state.wechat.entries.person.payload.result.request?.id, "fr_avery");
    assert.equal(searchCalls, 2);

    // 4. Genuine state change on Avery's own request (accepted -> isContact: true) DOES refresh once,
    // and the staggered contacts reload arriving 50 ms later (when found.contactId is already "wxid_avery")
    // MUST NOT trigger a duplicate CGI 106 lookup.
    const acceptedAvery = { ...sentAvery, version: "v2", isContact: true };
    nextResult = {
      displayName: "avery.example",
      recipientRef: null,
      expiresAt: Math.floor(Date.now() / 1000) + 600,
      source: "wechat",
      request: acceptedAvery,
      contactId: "wxid_avery",
    };
    // First reload: requests updates before debounced session.contacts reload.
    await renderWith([unrelatedIncoming, secondUnrelated, acceptedAvery], []);
    assert.equal(searchCalls, 3);
    assert.equal(state.wechat.entries.person.status, "loading");
    await act(async () => {
      resolveLookup();
    });
    await settle();
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(state.wechat.entries.person.payload.result.contactId, "wxid_avery");

    // Second (staggered) reload: contacts now catches up with wxid_avery -> zero extra lookup!
    await renderWith([unrelatedIncoming, secondUnrelated, acceptedAvery], [{ id: "wxid_avery", displayName: "Avery", relation: "friend" }]);
    assert.equal(searchCalls, 3);
    assert.equal(state.wechat.entries.person.status, "found");

    // 5. Removing Avery from saved contacts refreshes the found contact row.
    nextResult = {
      displayName: "avery.example",
      recipientRef: "ref-3",
      expiresAt: Math.floor(Date.now() / 1000) + 600,
      source: "wechat",
      request: null,
      contactId: null,
    };
    await renderWith([unrelatedIncoming, secondUnrelated, acceptedAvery], []);
    assert.equal(searchCalls, 4);
    await act(async () => {
      resolveLookup();
    });
    await settle();
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(state.wechat.entries.person.payload.result.contactId, null);
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("keyboard selection holds off unrelated rows while Find person loads and lands on the found row, with and without local matches", async () => {
  const doc = ensureFakeDom();

  for (const localValues of [["contacts:sim_alex"], []]) {
    let resolvePerson = null;
    let oaCalls = 0;
    const fakeConnection = {
      session: {
        client: {
          searchContacts: () =>
            new Promise((resolve) => {
              resolvePerson = () =>
                resolve({
                  displayName: "avery.example",
                  recipientRef: "ref-1",
                  expiresAt: Math.floor(Date.now() / 1000) + 600,
                  source: "wechat",
                  request: null,
                  contactId: null,
                });
            }),
          searchOfficialAccounts: async () => {
            oaCalls += 1;
            throw new Error("unexpected OA lookup");
          },
        },
      },
    };

    const cache = new OmniWechatCache();
    const container = doc.createElement("div");
    doc.body.appendChild(container);
    const root = createRoot(container);
    let state;
    const onState = (next) => {
      state = next;
    };

    try {
      await act(async () => {
        root.render(
          createElement(WechatSelectionHarness, {
            connection: fakeConnection,
            account: "acct1",
            query: "avery.example",
            scope: "all",
            cache,
            localValues,
            onState,
          }),
        );
      });

      // Arrow down to "Find person" when local matches exist; otherwise it is already selected.
      if (localValues.length > 0) {
        assert.equal(state.selection.value, "contacts:sim_alex");
        await act(async () => {
          state.selection.onDialogKeyDown({ key: "ArrowDown", ctrlKey: false, preventDefault() {} });
          state.selection.onValueChange("wechat:person:find");
        });
      }
      assert.equal(state.selection.value, "wechat:person:find");

      // Activate "Find person" via keyboard Enter.
      await act(async () => {
        state.selection.trackWechatLookup("person");
        state.wechat.lookup("person");
      });
      assert.equal(state.wechat.entries.person.status, "loading");
      assert.match(state.selection.value, /^__wechat_hold__:person:/);
      assert.equal(state.selectableValues.includes(state.selection.value), false);

      // cmdk's automatic fallback when `wechat:person:find` unmounts tries to jump to the first
      // remaining row (`contacts:sim_alex` or `wechat:official_account:find`); it MUST be blocked
      // so a second Enter does nothing.
      const fallbackCandidate = localValues[0] ?? "wechat:official_account:find";
      await act(async () => {
        state.selection.onValueChange(fallbackCandidate);
      });
      assert.match(state.selection.value, /^__wechat_hold__:person:/);
      assert.notEqual(state.selection.value, fallbackCandidate);
      assert.equal(oaCalls, 0);

      // Once the person lookup resolves, selection moves directly to `wechat:person:found`.
      await act(async () => {
        resolvePerson();
      });
      await settle();
      assert.equal(state.wechat.entries.person.status, "found");
      assert.equal(state.selection.value, "wechat:person:found");

      // Cancelling a fresh lookup restores selection back to `wechat:official_account:find`.
      let resolveOa = null;
      fakeConnection.session.client.searchOfficialAccounts = (_a, _q, signal) =>
        new Promise((resolve, reject) => {
          signal?.addEventListener("abort", () => reject(Object.assign(new Error("aborted"), { name: "AbortError" })), { once: true });
          resolveOa = resolve;
        });
      await act(async () => {
        state.selection.onDialogKeyDown({ key: "ArrowDown", ctrlKey: false, preventDefault() {} });
        state.selection.onValueChange("wechat:official_account:find");
      });
      await act(async () => {
        state.selection.trackWechatLookup("official_account");
        state.wechat.lookup("official_account");
      });
      assert.match(state.selection.value, /^__wechat_hold__:official_account:/);
      await act(async () => {
        state.wechat.cancel("official_account");
      });
      assert.equal(state.wechat.entries.official_account.status, "idle");
      assert.equal(state.selection.value, "wechat:official_account:find");
      assert.equal(resolveOa !== null || state.wechat.entries.official_account.status === "idle", true);
    } finally {
      await act(async () => root.unmount());
      doc.body.removeChild(container);
    }
  }
});

test("OmniSearchHost invalidates cached WeChat results while search is closed on request, contact, follow/unfollow, and SSE events", async () => {
  const doc = ensureFakeDom();
  const eventListeners = new Set();
  const gapListeners = new Set();
  const signOutListeners = new Set();
  const fakeConnection = {
    session: {
      onEvent: (fn) => {
        eventListeners.add(fn);
        return () => eventListeners.delete(fn);
      },
      onEventGap: (fn) => {
        gapListeners.add(fn);
        return () => gapListeners.delete(fn);
      },
      onSignedOut: (fn) => {
        signOutListeners.add(fn);
        return () => signOutListeners.delete(fn);
      },
      client: {},
    },
  };

  const cache = new OmniWechatCache();
  const seedBoth = () => {
    const now = Date.now();
    cache.setFound(
      "acct1",
      {
        target: "person",
        result: {
          displayName: "avery.example",
          recipientRef: "ref-1",
          expiresAt: Math.floor(now / 1000) + 600,
          source: "wechat",
          request: null,
          contactId: null,
        },
      },
      now,
      "avery.example",
    );
    cache.setFound(
      "acct1",
      {
        target: "official_account",
        result: {
          displayName: "Harbour Hiking Club",
          kind: "subscription",
          verified: true,
          hasMenu: true,
          menuItemCount: 3,
          followed: true,
          existingAccountId: "gh_sim_harbour",
          targetRef: "oa-ref",
          expiresAt: Math.floor(now / 1000) + 600,
        },
      },
      now,
      "harbourhiking",
    );
  };

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const initialOa = {
    id: "gh_sim_harbour",
    displayName: "Harbour Hiking Club",
    kind: "subscription",
    verified: true,
    followed: true,
    starred: false,
    muted: false,
    pinned: false,
  };
  const renderHost = async ({ requests = [], contacts = [], officialAccounts = [initialOa], officialAccountsVersion = 0 } = {}) => {
    await act(async () => {
      root.render(
        createElement(OmniSearchHost, {
          connection: fakeConnection,
          account: "acct1",
          here: { server: "local", account: "acct1" },
          scope: null, // Dialog stays CLOSED throughout!
          requests,
          contacts,
          officialAccounts,
          officialAccountsVersion,
          suspended: false,
          wechatCache: cache,
          onFollowOfficialAccount: async () => null,
          close: () => {},
          open: () => {},
          review: () => {},
        }),
      );
    });
  };

  try {
    seedBoth();
    await renderHost();
    assert.equal(cache.get("acct1", "person", "avery.example")?.kind, "found");
    assert.equal(cache.get("acct1", "official_account", "harbourhiking")?.kind, "found");

    // 1. Unfollowing an Official Account on the Official Accounts page removes it from `officialAccounts`
    // and bumps `officialAccountsVersion`, clearing the cached OA while search is closed.
    await renderHost({ officialAccounts: [], officialAccountsVersion: 1 });
    assert.equal(cache.get("acct1", "official_account", "harbourhiking"), null);
    assert.equal(cache.get("acct1", "person", "avery.example")?.kind, "found");

    // 2. Following/unfollowing bumping version alone (e.g. account outside loaded page) also clears cached OA.
    seedBoth();
    await renderHost({ officialAccounts: [], officialAccountsVersion: 2 });
    assert.equal(cache.get("acct1", "official_account", "harbourhiking"), null);

    // 3. Friend request list change clears cached person while leaving Official Account cache intact;
    // identical-content reload (new array ref) does NOT clear cache.
    seedBoth();
    const req = makeRequest({ id: "fr_new", peerId: "wxid_avery" });
    await renderHost({ requests: [req], officialAccounts: [], officialAccountsVersion: 2 });
    assert.equal(cache.get("acct1", "person", "avery.example"), null);
    assert.equal(cache.get("acct1", "official_account", "harbourhiking")?.kind, "found");

    seedBoth();
    await renderHost({ requests: [{ ...req }], officialAccounts: [], officialAccountsVersion: 2 });
    assert.equal(cache.get("acct1", "person", "avery.example")?.kind, "found");

    // 4. Contact list membership change while closed clears the account cache.
    await renderHost({
      requests: [req],
      contacts: [{ id: "wxid_avery", displayName: "Avery", relation: "friend" }],
      officialAccounts: [],
      officialAccountsVersion: 2,
    });
    assert.equal(cache.get("acct1", "person", "avery.example"), null);
    assert.equal(cache.get("acct1", "official_account", "harbourhiking"), null);

    // 5. SSE `friend_request.updated`, `contact.updated`, event gap, and sign-out all invalidate while closed.
    seedBoth();
    await act(async () => {
      for (const listener of eventListeners) listener({ kind: "friend_request.updated", data: {} }, "acct1");
    });
    assert.equal(cache.get("acct1", "person", "avery.example"), null);
    assert.equal(cache.get("acct1", "official_account", "harbourhiking")?.kind, "found");

    seedBoth();
    await act(async () => {
      for (const listener of eventListeners) listener({ kind: "contact.updated", data: {} }, "acct1");
    });
    assert.equal(cache.get("acct1", "person", "avery.example"), null);
    assert.equal(cache.get("acct1", "official_account", "harbourhiking"), null);

    seedBoth();
    await act(async () => {
      for (const listener of gapListeners) listener("acct1");
    });
    assert.equal(cache.get("acct1", "person", "avery.example"), null);

    seedBoth();
    await act(async () => {
      for (const listener of signOutListeners) listener("acct1");
    });
    assert.equal(cache.get("acct1", "official_account", "harbourhiking"), null);
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("shared useOfficialAccountFollow reuses idempotency keys on uncertain errors and resets on terminal failure", async () => {
  const doc = ensureFakeDom();
  const keys = [];
  let attempt = 0;
  let closed = 0;
  const opened = [];

  const onFollow = async (_input, key) => {
    keys.push(key);
    attempt += 1;
    if (attempt === 1) throw new OfficialAccountActionError("Needs review", "needs_review");
    if (attempt === 2) throw new OfficialAccountActionError("Rejected", "failed");
    return "gh_sim_weather";
  };

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let state;
  const onState = (next) => {
    state = next;
  };

  try {
    await act(async () => {
      root.render(
        createElement(OfficialAccountFollowHarness, {
          onFollow,
          onOpenExisting: (id) => opened.push(id),
          onClose: () => {
            closed += 1;
          },
          onState,
        }),
      );
    });

    await act(async () => {
      await state.handleFollow({ targetRef: "oa-ref-1" });
    });
    assert.equal(state.followError, "Needs review");

    // Retry after `needs_review` reuses the exact same idempotency key.
    await act(async () => {
      await state.handleFollow({ targetRef: "oa-ref-1" });
    });
    assert.equal(keys[1], keys[0]);
    assert.equal(state.followError, "Rejected");

    // Terminal `failed` clears the key so the next attempt uses a fresh key and opens the canonical OA.
    await act(async () => {
      await state.handleFollow({ targetRef: "oa-ref-1" });
    });
    assert.notEqual(keys[2], keys[1]);
    assert.equal(closed, 1);
    assert.deepEqual(opened, ["gh_sim_weather"]);
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("useOmniCommandSelection clears stale holds and userSelectedKey across queryKey round-trips", async () => {
  const doc = ensureFakeDom();
  const fakeConnection = {
    session: {
      client: {
        searchContacts: async () => {
          throw new NativeApiError(502, "contact_discovery_rejected", "Rejected");
        },
        searchOfficialAccounts: async () => {
          throw new Error("unexpected OA lookup");
        },
      },
    },
  };
  const cache = new OmniWechatCache();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let state;
  const onState = (next) => {
    state = next;
  };
  const renderSel = async ({ query, scope = "all", localValues = ["contacts:sim_alex"], pending = false }) => {
    await act(async () => {
      root.render(
        createElement(WechatSelectionHarness, {
          connection: fakeConnection,
          account: "acct1",
          query,
          scope,
          cache,
          localValues,
          pending,
          onState,
        }),
      );
    });
  };

  try {
    // 1. Trigger a 502 error on Find person in All scope -> selection holds off local hits.
    await renderSel({ query: "harbour", scope: "all", localValues: ["contacts:sim_alex"] });
    await act(async () => {
      state.selection.trackWechatLookup("person");
      state.wechat.lookup("person");
    });
    await settle();
    assert.equal(state.wechat.entries.person.status, "error");
    assert.match(state.selection.value, /^__wechat_hold__:person:/);

    // Switch scope to Contacts and back to All -> stale hold MUST NOT resurrect!
    await renderSel({ query: "harbour", scope: "contacts", localValues: ["contacts:sim_alex"] });
    await renderSel({ query: "harbour", scope: "all", localValues: ["contacts:sim_alex"] });
    assert.equal(state.selection.value, "contacts:sim_alex");

    // 2. User manually selects `wechat:person:find` on "ab", types "abc", then backspaces to "ab" while pending:
    // stale userSelectedKey MUST NOT bypass `__pending__` during debounce!
    await renderSel({ query: "ab", scope: "all", localValues: ["contacts:sim_alex"], pending: false });
    await act(async () => {
      state.selection.onDialogKeyDown({ key: "ArrowDown", ctrlKey: false, preventDefault() {} });
      state.selection.onValueChange("wechat:person:find");
    });
    assert.equal(state.selection.value, "wechat:person:find");

    await renderSel({ query: "abc", scope: "all", localValues: [], pending: false });
    assert.equal(state.selection.value, "wechat:person:find");

    await renderSel({ query: "ab", scope: "all", localValues: [], pending: true });
    assert.match(state.selection.value, /^__pending__:/);
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("closing a stranger card without sending clears pending refresh, while closing during a queued send keeps refresh armed until the outgoing request arrives", async () => {
  const doc = ensureFakeDom();
  let searchCalls = 0;
  let changedCalls = 0;
  const sendStates = [];
  const savedStates = new Map();
  const discovery = {
    displayName: "avery.example",
    recipientRef: "ref-1",
    expiresAt: Math.floor(Date.now() / 1000) + 600,
    source: "wechat",
    request: null,
    contactId: null,
  };
  const snapshot = { account: "acct1", accounts: [], threads: [], contacts: [], capabilities: {} };
  const fakeClient = {
    searchContacts: async () => {
      searchCalls += 1;
      return discovery;
    },
    searchOfficialAccounts: async () => {
      throw new Error("unexpected OA lookup");
    },
    sendContactRequest: async () => ({
      id: "op_send_1",
      accountId: "acct1",
      kind: "contact_mutation",
      state: "queued",
      result: { action: "send_request" },
    }),
  };
  const contactQueries = new ContactQueries(fakeClient);
  const eventListeners = new Set();
  const fakeConnection = {
    cache: {
      readState: (_account, key) => savedStates.get(key),
      writeState: (_account, key, value) => {
        if (value == null) savedStates.delete(key);
        else savedStates.set(key, value);
      },
      flush: async () => {},
    },
    session: {
      subscribe: () => () => {},
      snapshot: () => snapshot,
      onEvent: (fn) => {
        eventListeners.add(fn);
        return () => eventListeners.delete(fn);
      },
      contactQueries,
      client: fakeClient,
    },
  };

  const cache = new OmniWechatCache();
  const container = doc.createElement("div");
  const cardContainer = doc.createElement("div");
  doc.body.appendChild(container);
  doc.body.appendChild(cardContainer);
  const root = createRoot(container);
  let cardRoot = createRoot(cardContainer);
  let state;
  let cardState;
  const onState = (next) => {
    state = next;
  };
  const renderSync = async ({ requests = [], contacts = [], suspended = false, contactSendEvent } = {}) => {
    await act(async () => {
      root.render(
        createElement(PersonSyncHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "avery.example",
          cache,
          requests,
          contacts,
          personTargetVisible: true,
          suspended,
          contactSendEvent,
          onState,
        }),
      );
    });
  };

  try {
    await renderSync();
    await act(async () => {
      state.wechat.lookup("person");
    });
    await settle();
    assert.equal(searchCalls, 1);
    assert.equal(state.wechat.entries.person.status, "found");

    // 1. Open the stranger's contact card (suspended=true), then close it WITHOUT sending anything.
    state.markPendingDialog();
    await renderSync({ suspended: true });
    await renderSync({ suspended: false });

    // Later an unrelated person becomes a friend AND an unrelated outgoing request updates:
    // neither may trigger an unasked-for WeChat lookup.
    const unrelatedContacts = [{ id: "wxid_unrelated", displayName: "Someone Else", relation: "friend" }];
    const unrelatedRequests = [makeRequest({ id: "fr_other", peerId: "wxid_other", displayName: "Other", direction: "outgoing" })];
    await renderSync({
      suspended: false,
      contacts: unrelatedContacts,
      requests: unrelatedRequests,
    });
    assert.equal(searchCalls, 1);

    // 2. Open the card, submit a send that returns HTTP 202 `queued`, and close the card BEFORE the 800 ms poll finishes:
    // `useContactCardState` must report `onSendOperation("queued")` even though `changed()` did not run yet,
    // and closing the card while `queued` must keep the refresh armed across unrelated incoming reloads until
    // the new outgoing request arrives via `friend_request.updated`.
    state.markPendingDialog();
    await renderSync({ suspended: true, contacts: unrelatedContacts, requests: unrelatedRequests });
    await act(async () => {
      cardRoot.render(
        createElement(
          QueryClientProvider,
          { client: contactQueries.client },
          createElement(ContactCardStateHarness, {
            connection: fakeConnection,
            account: "acct1",
            selection: { discovery },
            changed: () => {
              changedCalls += 1;
            },
            onSendOperation: (op) => {
              sendStates.push({ id: op.id, state: op.state });
            },
            onState: (next) => {
              cardState = next;
            },
          }),
        ),
      );
    });
    await act(async () => {
      await cardState.change("send");
    });
    assert.deepEqual(sendStates, [{ id: "op_send_1", state: "queued" }]);
    assert.equal(changedCalls, 0);

    // Unmount (close) the contact card while the operation is still `queued` (cancelling the 800 ms poll).
    const acceptedEvent = { version: 1, account: "acct1", operationId: "op_send_1", outcome: "accepted" };
    await renderSync({ suspended: true, contactSendEvent: acceptedEvent, contacts: unrelatedContacts, requests: unrelatedRequests });
    await act(async () => {
      cardRoot?.unmount();
      cardRoot = null;
    });
    await renderSync({ suspended: false, contactSendEvent: acceptedEvent, contacts: unrelatedContacts, requests: unrelatedRequests });

    // An unrelated incoming friend request arriving while the queued send is still in flight must NOT drop the flag or query WeChat.
    const withUnrelatedIncoming = [
      ...unrelatedRequests,
      makeRequest({ id: "fr_bob", peerId: "wxid_bob", displayName: "Bob", direction: "incoming", actionable: true }),
    ];
    await renderSync({ suspended: false, contactSendEvent: acceptedEvent, contacts: unrelatedContacts, requests: withUnrelatedIncoming });
    assert.equal(searchCalls, 1);

    // Once the queued send completes and `friend_request.updated` adds the outgoing request, the row refreshes once.
    const sentRequests = [
      ...withUnrelatedIncoming,
      makeRequest({ id: "fr_avery_sent", peerId: "v3_avery@stranger", displayName: "v3_avery@stranger", direction: "outgoing" }),
    ];
    await renderSync({ suspended: false, contactSendEvent: acceptedEvent, contacts: unrelatedContacts, requests: sentRequests });
    await settle();
    assert.equal(searchCalls, 2);

    // 3. A terminal `failed` send (after an accepted send) clears the pending flag immediately so later unrelated friends do not query WeChat.
    state.markPendingDialog();
    const secondAcceptedEvent = { version: 2, account: "acct1", operationId: "op_send_2", outcome: "accepted" };
    await renderSync({ suspended: true, contactSendEvent: secondAcceptedEvent, contacts: unrelatedContacts, requests: sentRequests });
    const rejectedEvent = { version: 3, account: "acct1", operationId: "op_send_2", outcome: "rejected" };
    await renderSync({ suspended: true, contactSendEvent: rejectedEvent, contacts: unrelatedContacts, requests: sentRequests });
    await renderSync({ suspended: false, contactSendEvent: rejectedEvent, contacts: unrelatedContacts, requests: sentRequests });
    const withThirdFriend = [...unrelatedContacts, { id: "wxid_third", displayName: "Third Person", relation: "friend" }];
    await renderSync({
      suspended: false,
      contactSendEvent: rejectedEvent,
      contacts: withThirdFriend,
      requests: sentRequests,
    });
    assert.equal(searchCalls, 2);

    // 4. A queued send that later fails on the server after the card closed disarms via SSE `operation.updated`.
    state.markPendingDialog();
    const thirdAcceptedEvent = { version: 4, account: "acct1", operationId: "op_send_3", outcome: "accepted" };
    await renderSync({ suspended: true, contactSendEvent: thirdAcceptedEvent, contacts: withThirdFriend, requests: sentRequests });
    await renderSync({ suspended: false, contactSendEvent: thirdAcceptedEvent, contacts: withThirdFriend, requests: sentRequests });
    await act(async () => {
      for (const listener of eventListeners) {
        listener({ kind: "operation.updated", data: { id: "op_send_3", kind: "contact_mutation", state: "failed" } }, "acct1");
      }
    });
    await renderSync({
      suspended: false,
      contactSendEvent: thirdAcceptedEvent,
      contacts: [...withThirdFriend, { id: "wxid_fourth", displayName: "Fourth Person", relation: "friend" }],
      requests: sentRequests,
    });
    assert.equal(searchCalls, 2);
  } finally {
    if (cardRoot) {
      await act(async () => cardRoot.unmount());
    }
    await act(async () => root.unmount());
    doc.body.removeChild(container);
    doc.body.removeChild(cardContainer);
  }
});

test("automatic refreshFound keeps keyboard selection on wechat:person:found when local matches are present", async () => {
  const doc = ensureFakeDom();
  let resolveSearch = null;
  let searchCalls = 0;
  let nextResult = {
    displayName: "Alex",
    recipientRef: "ref-alex-1",
    expiresAt: Math.floor(Date.now() / 1000) + 600,
    source: "wechat",
    request: null,
    contactId: null,
  };
  const fakeConnection = {
    session: {
      client: {
        searchContacts: () => {
          searchCalls += 1;
          return new Promise((resolve) => {
            resolveSearch = () => resolve(nextResult);
          });
        },
        searchOfficialAccounts: async () => {
          throw new Error("unexpected OA lookup");
        },
      },
    },
  };

  const cache = new OmniWechatCache();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let state;
  const onState = (next) => {
    state = next;
  };
  const renderSync = async ({ requests = [], suspended = false, contactSendEvent } = {}) => {
    await act(async () => {
      root.render(
        createElement(PersonSyncHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "Alex",
          cache,
          requests,
          contacts: [],
          personTargetVisible: true,
          suspended,
          contactSendEvent,
          localValues: ["contacts:sim_alex"],
          onState,
        }),
      );
    });
  };

  try {
    await renderSync();
    assert.equal(state.selection.value, "contacts:sim_alex");

    // Arrow to Find person and look up Alex; selection lands on `wechat:person:found`.
    await act(async () => {
      state.selection.trackWechatLookup("person");
      state.wechat.lookup("person");
    });
    await act(async () => {
      resolveSearch();
    });
    await settle();
    assert.equal(searchCalls, 1);
    assert.equal(state.selection.value, "wechat:person:found");

    // Open contact card via Enter on `wechat:person:found` and send a friend request.
    state.markPendingDialog();
    await renderSync({ suspended: true });
    const sentReq = makeRequest({ id: "fr_alex", peerId: "v3_alex@stranger", displayName: "v3_alex@stranger", direction: "outgoing" });
    nextResult = {
      displayName: "Alex",
      recipientRef: "ref-alex-2",
      expiresAt: Math.floor(Date.now() / 1000) + 600,
      source: "wechat",
      request: sentReq,
      contactId: null,
    };
    const acceptedEvent = { version: 1, outcome: "accepted" };
    await renderSync({ suspended: true, contactSendEvent: acceptedEvent, requests: [sentReq] });
    assert.equal(searchCalls, 2);
    assert.equal(state.wechat.entries.person.status, "loading");
    // While automatic refreshFound is loading, selection MUST hold off `contacts:sim_alex`.
    assert.match(state.selection.value, /^__wechat_hold__:person:/);
    await act(async () => {
      state.selection.onValueChange("contacts:sim_alex");
    });
    assert.match(state.selection.value, /^__wechat_hold__:person:/);

    // Once the refreshed person resolves and the card closes, selection lands back on `wechat:person:found`.
    await act(async () => {
      resolveSearch();
    });
    await settle();
    await renderSync({ suspended: false, contactSendEvent: acceptedEvent, requests: [sentReq] });
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(state.selection.value, "wechat:person:found");
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});

test("succeeded send operation refreshes the active found person once even when requests reload unchanged, without double-refreshing", async () => {
  assert.equal(nextOmniContactSendEvent(undefined, "acct1", { id: "op1", state: "queued" }).outcome, "accepted");
  assert.equal(nextOmniContactSendEvent(undefined, "acct1", { id: "op2", state: "succeeded" }).outcome, "succeeded");
  assert.equal(nextOmniContactSendEvent(undefined, "acct1", { id: "op3", state: "failed" }).outcome, "rejected");

  const doc = ensureFakeDom();
  let resolveSearch = null;
  let searchCalls = 0;
  const sentReq = makeRequest({ id: "fr_scene_sent", peerId: "opaque_alias@stranger", displayName: "opaque_alias@stranger", direction: "outgoing" });
  let nextResult = {
    displayName: "avery.example",
    recipientRef: "scene-ref-1",
    expiresAt: Math.floor(Date.now() / 1000) + 600,
    source: "wechat",
    request: null,
    contactId: null,
  };
  const fakeConnection = {
    session: {
      client: {
        searchContacts: () => {
          searchCalls += 1;
          return new Promise((resolve) => {
            resolveSearch = () => resolve(nextResult);
          });
        },
        searchOfficialAccounts: async () => {
          throw new Error("unexpected OA lookup");
        },
      },
    },
  };

  const cache = new OmniWechatCache();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  let state;
  const onState = (next) => {
    state = next;
  };
  const initialReq = makeRequest({ id: "fr_existing", peerId: "wxid_existing", displayName: "Existing", direction: "incoming" });
  const renderSync = async ({ requests = [initialReq], suspended = false, contactSendEvent } = {}) => {
    await act(async () => {
      root.render(
        createElement(PersonSyncHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "avery.example",
          cache,
          requests,
          contacts: [],
          personTargetVisible: true,
          suspended,
          contactSendEvent,
          localValues: ["contacts:sim_alex"],
          onState,
        }),
      );
    });
  };

  try {
    await renderSync();
    await act(async () => {
      state.selection.trackWechatLookup("person");
      state.wechat.lookup("person");
    });
    await act(async () => resolveSearch());
    await settle();
    assert.equal(searchCalls, 1);
    assert.equal(state.selection.value, "wechat:person:found");

    // 1. Open stranger card, send returns `succeeded` while `requests` reloads with identical unchanged items.
    state.markPendingDialog();
    await renderSync({ suspended: true });
    nextResult = { ...nextResult, request: sentReq };
    let sendEvent = nextOmniContactSendEvent(undefined, "acct1", { id: "scene-send", state: "succeeded" });
    await renderSync({ suspended: true, requests: [{ ...initialReq }], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 2);
    assert.equal(state.wechat.entries.person.status, "loading");
    assert.match(state.selection.value, /^__wechat_hold__:person:/);
    await act(async () => resolveSearch());
    await settle();
    assert.equal(state.wechat.entries.person.status, "found");
    assert.equal(state.wechat.entries.person.payload.result.request?.id, "fr_scene_sent");

    // Closing the card and later receiving `sentReq` in `requests` must NOT trigger a duplicate lookup.
    await renderSync({ suspended: false, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 2);
    assert.equal(state.selection.value, "wechat:person:found");

    // 2. Unrelated `succeeded` event when no card was opened for this lookup must NOT trigger a lookup.
    sendEvent = nextOmniContactSendEvent(sendEvent, "acct1", { id: "other-send", state: "succeeded" }, "scene-ref-1");
    await renderSync({ suspended: false, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 2);

    // 3. Mismatched `recipientRef` or `account` while a card is open (or closed without sending)
    // must NOT refresh or disarm the active OmniSearch person.
    state.markPendingDialog();
    await renderSync({ suspended: true, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    sendEvent = nextOmniContactSendEvent(sendEvent, "acct1", { id: "card-a-send", state: "succeeded" }, "other-card-ref");
    await renderSync({ suspended: true, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 2);
    sendEvent = nextOmniContactSendEvent(sendEvent, "acct1", { id: "card-a-fail", state: "failed" }, "other-card-ref");
    await renderSync({ suspended: true, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    sendEvent = nextOmniContactSendEvent(sendEvent, "acct2", { id: "other-acct", state: "succeeded" }, "scene-ref-1");
    await renderSync({ suspended: true, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 2);

    // Close Card B without sending, then receive a late `succeeded` from Card A (wrong recipientRef) — ignored;
    // then receive a late `succeeded` from THIS card's own recipientRef via `cardOpenedForQueryRef` — refreshes once.
    await renderSync({ suspended: false, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    sendEvent = nextOmniContactSendEvent(sendEvent, "acct1", { id: "card-a-late", state: "succeeded" }, "other-card-ref");
    await renderSync({ suspended: false, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 2);
    sendEvent = nextOmniContactSendEvent(sendEvent, "acct1", { id: "card-b-late", state: "succeeded" }, "scene-ref-1");
    await renderSync({ suspended: false, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 3);
    await act(async () => resolveSearch());
    await settle();

    // 4. Reverse order: if `requests` updates and triggers refresh FIRST during a queued send,
    // a later `succeeded` poll from the card must NOT double-refresh.
    const sentReq2 = makeRequest({ id: "fr_scene_sent_2", peerId: "opaque_alias_2@stranger", displayName: "opaque_alias_2@stranger", direction: "outgoing" });
    nextResult = { ...nextResult, request: null };
    cache.clearAccount("acct1");
    await act(async () => state.wechat.refreshFound("person"));
    await act(async () => resolveSearch());
    await settle();
    assert.equal(searchCalls, 4);

    state.markPendingDialog();
    sendEvent = nextOmniContactSendEvent(sendEvent, "acct1", { id: "op_queued", state: "queued" }, "scene-ref-1");
    await renderSync({ suspended: true, requests: [initialReq, sentReq], contactSendEvent: sendEvent });
    nextResult = { ...nextResult, request: sentReq2 };
    await renderSync({ suspended: true, requests: [initialReq, sentReq, sentReq2], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 5);
    await act(async () => resolveSearch());
    await settle();

    sendEvent = nextOmniContactSendEvent(sendEvent, "acct1", { id: "op_queued", state: "succeeded" }, "scene-ref-1");
    await renderSync({ suspended: true, requests: [initialReq, sentReq, sentReq2], contactSendEvent: sendEvent });
    assert.equal(searchCalls, 5);

    // 5. When `personTargetVisible` is false, `succeeded` invalidates instead of starting a live lookup.
    state.markPendingDialog();
    sendEvent = nextOmniContactSendEvent(sendEvent, "acct1", { id: "op_hidden", state: "succeeded" }, "scene-ref-1");
    await act(async () => {
      root.render(
        createElement(PersonSyncHarness, {
          connection: fakeConnection,
          account: "acct1",
          query: "avery.example",
          cache,
          requests: [initialReq, sentReq, sentReq2],
          contacts: [],
          personTargetVisible: false,
          suspended: true,
          contactSendEvent: sendEvent,
          localValues: ["contacts:sim_alex"],
          onState,
        }),
      );
    });
    assert.equal(searchCalls, 5);
    assert.equal(state.wechat.entries.person.status, "idle");
  } finally {
    await act(async () => root.unmount());
    doc.body.removeChild(container);
  }
});
