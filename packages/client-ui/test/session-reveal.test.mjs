import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { HubSession } from "../src/session.ts";
import { MAX_REVEAL_PAGES } from "../src/session-reveal.ts";

function page(items, nextCursor = null, sourceGeneration = "1") {
  return { items, nextCursor, asOfEventCursor: "10", coverage: {}, sourceGeneration };
}

function msg(id, serverId, threadId, createdAt, extra = {}) {
  return {
    id,
    accountId: "alex",
    threadId,
    peerId: threadId,
    senderId: threadId,
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    appMessageType: null,
    serverId,
    body: `Message ${id}`,
    createdAt,
    ...extra,
  };
}

function makeQuoteParent(threadId, targetServerId, id = "m-quote-parent") {
  return msg(id, "900", threadId, "2026-12-25T11:00:00Z", {
    quote: { serverId: targetServerId, type: WECHAT_MESSAGE_TYPE.TEXT, state: "present", content: "Old target" },
  });
}

function createHarness(handlers) {
  return new HubSession({
    threads: async (account) => {
      if (handlers.threadsFn) return handlers.threadsFn(account);
      return page(
        (handlers.threads ?? ["cached", "cached-end", "cold", "expired", "other"]).map((entry) => {
          if (typeof entry === "string") {
            return { id: entry, accountId: account, peerId: entry, kind: "direct", displayName: entry, unreadCount: 0, readStateVersion: "1", history: {} };
          }
          return { accountId: account, peerId: entry.id, kind: "direct", displayName: entry.id, unreadCount: 0, readStateVersion: "1", history: {}, ...entry };
        }),
      );
    },
    thread: async (account, id) => {
      if (handlers.thread) return handlers.thread(id, account);
      return { id, accountId: account, peerId: id, kind: "direct", displayName: id, unreadCount: 0, readStateVersion: "1", history: {} };
    },
    markRead: async (_account, id) => {
      if (handlers.markRead) return handlers.markRead(id);
      return {};
    },
    sendText: async (_account, thread, body) => {
      if (handlers.sendText) return handlers.sendText(thread, body);
      throw new Error("Send failed");
    },
    contacts: async () => page([]),
    capabilities: async () => ({ mediaKinds: [] }),
    accounts: async () => ({
      items: (handlers.accounts ?? ["alex", "ben"]).map((id) => ({ id, authenticated: true })),
    }),
    messages: (account, thread, query = {}, signal) => handlers.messages(account, thread, query, signal),
    async *watch(_account, _after, signal, opts) {
      if (handlers.watch) {
        yield* handlers.watch(_account, _after, signal, opts);
        return;
      }
      if (handlers.connected) opts?.onActivity?.();
      await new Promise((done) => {
        if (signal.aborted) done();
        else signal.addEventListener("abort", done, { once: true });
      });
    },
  });
}

test("cases 1 & 2: loaded hit makes 0 fetches (connected fast path and disconnected stale cache); unawaited fast-path select pages cleanly", async (t) => {
  const loadedTarget = msg("m-loaded-target", "901", "cached", "2026-12-25T10:30:00Z");
  const loadedQuote = makeQuoteParent("cached", "901", "m-loaded-quote");
  const olderQuote = makeQuoteParent("cached", "101", "m-older-quote");
  const olderTarget = msg("m-old-target", "101", "cached", "2026-12-25T08:00:00Z");
  let olderFetches = 0;
  let sourceGen = 1;

  // 1a) Connected fresh-cache fast path (both awaited and unawaited select, all 3 entry points).
  const hub = createHarness({
    connected: true,
    threads: [
      { id: "other", lastMessage: { id: "m-other-top" } },
      { id: "cached", lastMessage: { id: olderQuote.id } },
    ],
    messages: async (_account, thread, query = {}) => {
      if (thread === "other") return page([msg("m-other-top", "50", "other", "2026-12-25T10:00:00Z")], null);
      if (!query.cursor) return page([loadedTarget, loadedQuote, olderQuote], "c-old", String(sourceGen));
      olderFetches += 1;
      if (query.cursor === "c-old") return page([olderTarget], null, String(sourceGen));
      return page([], null, String(sourceGen));
    },
  });
  t.after(() => hub.close());
  await hub.activate("alex");
  assert.equal(hub.snapshot().connected, true);

  await hub.select("cached");
  await hub.select("other");
  // Unawaited fast-path select (mirrors ReminderJumpController.start).
  void hub.select("cached");

  assert.equal((await hub.revealMessageByServerId("901", new AbortController().signal)).status, "found");
  assert.equal((await hub.revealMessage(loadedTarget.id, new AbortController().signal)).status, "found");
  assert.equal((await hub.revealQuote(loadedQuote, new AbortController().signal)).status, "found");
  assert.equal(olderFetches, 0);

  // Older-page jumps after synchronous fast-path select never spin on stale selectFlight.
  const remFound = await hub.revealMessageByServerId("101", new AbortController().signal);
  assert.equal(remFound.status, "found");
  assert.equal(remFound.message.id, "m-old-target");
  assert.equal(olderFetches, 1);

  // Reset cached thread with a fresh sourceGeneration so revealMessage and revealQuote each fetch an older page on unawaited fast-path select.
  sourceGen += 1;
  await hub.select("cached", true);
  await hub.select("other");
  void hub.select("cached");
  assert.equal((await hub.revealMessage("m-old-target", new AbortController().signal)).status, "found");
  assert.equal(olderFetches, 2);

  sourceGen += 1;
  await hub.select("cached", true);
  await hub.select("other");
  void hub.select("cached");
  assert.equal((await hub.revealQuote(olderQuote, new AbortController().signal)).status, "found");
  assert.equal(olderFetches, 3);

  // 1b) Disconnected/stale cached chat with non-null nextMessages cursor: already-loaded target makes 0 older fetches.
  let staleOlder = 0;
  const staleHub = createHarness({
    connected: false,
    messages: async (_account, thread, query = {}) => {
      if (thread !== "cached") return page([]);
      if (!query.cursor) return page([loadedTarget, loadedQuote], "c-unused", "1");
      staleOlder += 1;
      return page([], null, "1");
    },
  });
  t.after(() => staleHub.close());
  await staleHub.activate("alex");
  await staleHub.select("cached");
  assert.equal(staleHub.snapshot().connected, false);
  assert.equal(staleHub.snapshot().nextMessages, "c-unused");
  assert.equal((await staleHub.revealMessageByServerId("901", new AbortController().signal)).status, "found");
  assert.equal((await staleHub.revealMessage(loadedTarget.id, new AbortController().signal)).status, "found");
  assert.equal((await staleHub.revealQuote(loadedQuote, new AbortController().signal)).status, "found");
  assert.equal(staleOlder, 0);
});

test("cases 3, 4, 5 & 11: cached chat refresh failing before/during/after jump and unrelated send errors mid-jump", async (t) => {
  let failRefresh = false;
  let failOlder = false;
  let slowRefresh = false;
  let rejectSlowRefresh = null;
  let holdOlder = false;
  let releaseOlder = null;
  let sourceGen = 1;
  let failWatch = null;
  let olderFetches = 0;

  const olderTarget = msg("m-old-target", "101", "cached", "2026-12-25T08:00:00Z");
  const olderTarget2 = msg("m-old-target-2", "102", "cached", "2026-12-25T07:00:00Z");
  const quoteParent = makeQuoteParent("cached", "101");

  const hub = createHarness({
    async *watch(_account, _after, signal) {
      await new Promise((resolve, reject) => {
        if (signal.aborted) resolve();
        signal.addEventListener("abort", resolve, { once: true });
        failWatch = () => reject(new Error("Transient stream error"));
      });
    },
    messages: async (_account, thread, query = {}, signal) => {
      if (thread !== "cached") return page([]);
      if (!query.cursor) {
        if (slowRefresh) {
          return new Promise((_resolve, reject) => {
            signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
            rejectSlowRefresh = () => reject(new Error("Refresh timed out"));
          });
        }
        if (failRefresh) throw new Error("Refresh failed");
        return page([quoteParent], "c-old-1", String(sourceGen));
      }
      olderFetches += 1;
      if (failOlder) throw new Error("Older page offline");
      const result = query.cursor === "c-old-1" ? page([olderTarget], "c-old-2", String(sourceGen)) : page([olderTarget2], null, String(sourceGen));
      if (holdOlder) {
        return new Promise((resolve) => {
          releaseOlder = () => resolve(result);
        });
      }
      return result;
    },
  });
  t.after(() => hub.close());
  await hub.activate("alex");

  const resetCached = async () => {
    failRefresh = false;
    failOlder = false;
    slowRefresh = false;
    holdOlder = false;
    sourceGen += 1;
    await hub.select("cached", true);
    assert.equal(hub.snapshot().nextMessages, "c-old-1");
  };

  // Case 3: Refresh fails BEFORE jump -> quote, link, and reminder jumps all page from cached cursor.
  for (const kind of ["quote", "link", "reminder"]) {
    await resetCached();
    failRefresh = true;
    await hub.select("cached", true);
    assert.ok(hub.snapshot().error);
    const before = olderFetches;
    const outcome =
      kind === "quote"
        ? await hub.revealQuote(quoteParent, new AbortController().signal)
        : kind === "link"
          ? await hub.revealMessage("m-old-target", new AbortController().signal)
          : await hub.revealMessageByServerId("101", new AbortController().signal);
    assert.equal(outcome.status, "found", `${kind} should find older target after failed refresh`);
    assert.equal(outcome.message.id, "m-old-target");
    assert.equal(olderFetches, before + 1);
  }

  // Case 4: Refresh fails DURING jump -> finds older target if present; returns failed (not not_found) when missing or hitting maxPages.
  await resetCached();
  slowRefresh = true;
  const inflightFound = hub.select("cached", true);
  const jumpFound = hub.revealMessageByServerId("101", new AbortController().signal);
  await new Promise((r) => setImmediate(r));
  rejectSlowRefresh();
  await inflightFound;
  assert.equal((await jumpFound).status, "found");

  await resetCached();
  slowRefresh = true;
  const inflightMissing = hub.select("cached", true);
  const jumpMissing = hub.revealMessageByServerId("999", new AbortController().signal);
  await new Promise((r) => setImmediate(r));
  rejectSlowRefresh();
  await inflightMissing;
  assert.deepEqual(await jumpMissing, { status: "failed" });

  // Case 4 + 8: Hitting maxPages after a refresh failed during the jump also returns failed (not not_found).
  await resetCached();
  slowRefresh = true;
  const inflightBounded = hub.select("cached", true);
  const jumpBounded = hub.revealMessageByServerId("102", new AbortController().signal, 1);
  await new Promise((r) => setImmediate(r));
  rejectSlowRefresh();
  await inflightBounded;
  assert.deepEqual(await jumpBounded, { status: "failed" });
  slowRefresh = false;

  // Case 5: Refresh fails AFTER jump -> does not corrupt jump or block a subsequent older-page jump.
  await resetCached();
  assert.equal((await hub.revealMessage("m-old-target", new AbortController().signal)).status, "found");
  assert.equal(hub.snapshot().nextMessages, "c-old-2");
  failRefresh = true;
  await hub.select("cached", true);
  const afterLater = await hub.revealMessage("m-old-target-2", new AbortController().signal);
  assert.equal(afterLater.status, "found");
  assert.equal(afterLater.message.id, "m-old-target-2");

  // Case 11: Unrelated SSE stream error injected mid-jump while paging older does not abort or fail the jump.
  await resetCached();
  holdOlder = true;
  const midErrorJump = hub.revealMessageByServerId("101", new AbortController().signal);
  await new Promise((r) => setImmediate(r));
  failWatch();
  await new Promise((r) => setImmediate(r));
  assert.ok(hub.snapshot().error, "unrelated watch error sets session error mid-jump");
  releaseOlder();
  const midErrorOutcome = await midErrorJump;
  assert.equal(midErrorOutcome.status, "found");
  assert.equal(midErrorOutcome.message.id, "m-old-target");
});

test("cases 4 & 6: uncached chat offline -> back online (quote/link/reminder) and read_state_conflict retry failure", async (t) => {
  const oldMsg = msg("m-cold-old", "301", "cold", "2026-12-25T08:00:00Z");
  const newMsg = makeQuoteParent("cold", "301");

  // 1) Uncached chat: cold open fails during jump, next jump offline retries first load once, back online succeeds.
  let offline = true;
  let firstPageFetches = 0;
  const hub = createHarness({
    messages: async (_account, thread, query = {}) => {
      if (thread !== "cold") return page([]);
      if (!query.cursor) {
        firstPageFetches += 1;
        if (offline) throw new Error("Network down");
        return page([newMsg], "cold-older");
      }
      if (offline) throw new Error("Network down");
      return page([oldMsg], null);
    },
  });
  t.after(() => hub.close());
  await hub.activate("alex");

  const openFail = hub.select("cold");
  const jumpDuringFail = hub.revealMessageByServerId("301", new AbortController().signal);
  await openFail;
  assert.deepEqual(await jumpDuringFail, { status: "failed" });
  assert.equal(firstPageFetches, 1);

  assert.deepEqual(await hub.revealMessageByServerId("301", new AbortController().signal), { status: "failed" });
  assert.equal(firstPageFetches, 2);

  offline = false;
  assert.equal((await hub.revealMessageByServerId("301", new AbortController().signal)).status, "found");

  // Link and quote jumps recover from offline cold open once back online.
  for (const kind of ["link", "quote"]) {
    let down = true;
    const h = createHarness({
      messages: async (_account, thread, query = {}) => {
        if (thread !== "cold") return page([]);
        if (down) throw new Error("Network down");
        return query.cursor ? page([oldMsg], null) : page([newMsg], "cold-older");
      },
    });
    t.after(() => h.close());
    await h.activate("alex");
    await h.select("cold");
    down = false;
    const res = kind === "link" ? await h.revealMessage("m-cold-old", new AbortController().signal) : await h.revealQuote(newMsg, new AbortController().signal);
    assert.equal(res.status, "found", `${kind} should recover on uncached chat`);
    assert.equal(res.message.id, "m-cold-old");
  }

  // 2) openCurrentThread failing on attempt 1 after read_state_conflict (historyLoaded became true on attempt 0) reports failed, not not_found.
  let coldAttempts = 0;
  const conflictHub = createHarness({
    threads: [{ id: "other" }, { id: "cold", unreadCount: 1, readStateVersion: "v1" }],
    thread: async (id) => ({
      id,
      accountId: "alex",
      peerId: id,
      kind: "direct",
      displayName: id,
      unreadCount: id === "cold" ? 1 : 0,
      readStateVersion: "v1",
      history: {},
    }),
    markRead: async () => {
      throw new NativeApiError(409, "read_state_conflict", false);
    },
    messages: async (_account, thread, query = {}) => {
      if (thread !== "cold" || query.cursor) return page([]);
      coldAttempts += 1;
      if (coldAttempts === 1) throw new Error("Initial offline");
      if (coldAttempts === 2) return page([newMsg], null); // attempt 0 succeeds -> sets historyLoaded = true -> markRead conflicts
      throw new Error("Attempt 1 network failure"); // attempt 1 fails -> openThread returns "failed" with historyLoaded = true
    },
  });
  t.after(() => conflictHub.close());
  await conflictHub.activate("alex"); // selects "other" first
  await conflictHub.select("cold"); // coldAttempts = 1 (fails, historyLoaded = false)
  assert.deepEqual(await conflictHub.revealMessageByServerId("999", new AbortController().signal), { status: "failed" });
  assert.equal(coldAttempts, 3);
});

test("case 7: cursor expired recovers once for quote/link/reminder, avoids redundant reload on repeat, and handles mid-reload abort/switch", async (t) => {
  const runExpiredCase = async ({ alwaysExpire = false, holdOnReload = false, failReload = false } = {}) => {
    let expireCount = 0;
    let firstPageLoads = 0;
    let holdReload = false;
    let releaseReload = null;
    const target = msg("m-exp-target", "401", "expired", "2026-12-25T08:00:00Z");
    const parent = makeQuoteParent("expired", "401");

    const hub = createHarness({
      connected: true,
      threads: [
        { id: "cached", lastMessage: { id: "m-other" } },
        { id: "expired", lastMessage: { id: parent.id } },
      ],
      messages: async (_account, thread, query = {}, signal) => {
        if (thread !== "expired") return page([msg("m-other", "999", thread, "2026-12-25T10:00:00Z")], null, "1");
        if (!query.cursor) {
          firstPageLoads += 1;
          if (failReload && expireCount > 0) throw new Error("Recovery reload network error");
          if (holdReload) {
            return new Promise((resolve, reject) => {
              signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
              releaseReload = () => resolve(page([parent], "fresh-cursor", "1"));
            });
          }
          return page([parent], expireCount === 0 || alwaysExpire ? "stale-cursor" : "fresh-cursor", "1");
        }
        if (query.cursor === "stale-cursor") {
          expireCount += 1;
          if (holdOnReload) holdReload = true;
          throw new NativeApiError(410, "pagination_cursor_expired", false);
        }
        if (query.cursor === "fresh-cursor") return page([target], null, "1");
        return page([], null, "1");
      },
    });
    t.after(() => hub.close());
    await hub.activate("alex");
    await hub.select("expired");
    return {
      hub,
      parent,
      getExpireCount: () => expireCount,
      getFirstPageLoads: () => firstPageLoads,
      releaseReload: () => releaseReload?.(),
    };
  };

  for (const kind of ["reminder", "link", "quote"]) {
    const c = await runExpiredCase();
    const res =
      kind === "reminder"
        ? await c.hub.revealMessageByServerId("401", new AbortController().signal)
        : kind === "link"
          ? await c.hub.revealMessage("m-exp-target", new AbortController().signal)
          : await c.hub.revealQuote(c.parent, new AbortController().signal);
    assert.equal(res.status, "found", `${kind} should recover from expired cursor`);
    assert.equal(res.message.id, "m-exp-target");
    assert.equal(c.getExpireCount(), 1);
  }

  // Repeated expiry stops as failed without triggering a redundant second reload.
  {
    const c = await runExpiredCase({ alwaysExpire: true });
    assert.deepEqual(await c.hub.revealMessageByServerId("401", new AbortController().signal), { status: "failed" });
    assert.equal(c.getExpireCount(), 2);
    assert.equal(c.getFirstPageLoads(), 2, "initial open + exactly one recovery reload");
  }

  // Recovery reload failing with a network error returns failed (not cancelled).
  {
    const c = await runExpiredCase({ failReload: true });
    assert.deepEqual(await c.hub.revealMessageByServerId("401", new AbortController().signal), { status: "failed" });
    assert.equal(c.getExpireCount(), 1);
  }

  // Switching chats mid-reload cancels immediately.
  {
    const c = await runExpiredCase({ holdOnReload: true });
    const jumpPromise = c.hub.revealMessageByServerId("401", new AbortController().signal);
    await new Promise((r) => setImmediate(r));
    await c.hub.select("cached");
    assert.deepEqual(await jumpPromise, { status: "cancelled" });
    c.releaseReload();
  }

  // Aborting AbortSignal mid-expiry-reload cancels immediately and a subsequent jump still works.
  {
    const c = await runExpiredCase({ holdOnReload: true });
    const ac = new AbortController();
    const jumpPromise = c.hub.revealMessageByServerId("401", ac.signal);
    await new Promise((r) => setImmediate(r));
    ac.abort();
    assert.deepEqual(await jumpPromise, { status: "cancelled" });
    c.releaseReload();
    await new Promise((r) => setImmediate(r));
    const retry = await c.hub.revealMessageByServerId("401", new AbortController().signal);
    assert.equal(retry.status, "found");
    assert.equal(retry.message.id, "m-exp-target");
  }
});

test("case 8: normal jumps are unlimited past 20 pages, bounded reminder jumps return limit_reached, cursor cycles stop, and ambiguous quotes stop immediately", async (t) => {
  assert.equal(MAX_REVEAL_PAGES, 20);
  const deepPage = MAX_REVEAL_PAGES + 5; // 25 older pages back (> 20).
  let pageCount = 0;
  let sourceGen = 1;
  const deepQuoteParent = makeQuoteParent("deep", String(deepPage), "m-deep-quote");
  const ambigQuoteParent = makeQuoteParent("ambig", undefined, "m-ambig-quote");
  let ambigOlderCalls = 0;

  const hub = createHarness({
    threads: ["deep", "bounded-end", "cycle", "ambig"],
    messages: async (_account, thread, query = {}) => {
      if (thread === "deep") {
        if (!query.cursor) return page([msg("m-top", "0", thread, "2026-12-25T10:00:00Z"), deepQuoteParent], "p-1", String(sourceGen));
        pageCount += 1;
        const n = Number(query.cursor.slice(2));
        return page(
          [msg(`m-${n}`, String(n), thread, new Date(Date.parse("2026-12-25T09:59:00Z") - n * 60_000).toISOString())],
          n < deepPage + 5 ? `p-${n + 1}` : null,
          String(sourceGen),
        );
      }
      if (thread === "bounded-end") {
        if (!query.cursor) return page([msg("m-end-top", "0", thread, "2026-12-25T10:00:00Z")], "e-1", String(sourceGen));
        const n = Number(query.cursor.slice(2));
        return page(
          [msg(`m-e-${n}`, String(n), thread, new Date(Date.parse("2026-12-25T09:59:00Z") - n * 60_000).toISOString())],
          n < MAX_REVEAL_PAGES ? `e-${n + 1}` : null,
          String(sourceGen),
        );
      }
      if (thread === "ambig") {
        if (!query.cursor) {
          return page(
            [ambigQuoteParent, msg("m-dup-1", undefined, thread, "2026-12-25T09:50:00Z"), msg("m-dup-2", undefined, thread, "2026-12-25T09:49:00Z")],
            "ambig-older",
            "1",
          );
        }
        ambigOlderCalls += 1;
        return page([], null, "1");
      }
      // Multi-step cursor cycle A -> B -> A.
      if (!query.cursor) return page([msg("m-cycle-top", "1", thread, "2026-12-25T10:00:00Z")], "A");
      if (query.cursor === "A") return page([msg("m-cycle-a", "2", thread, "2026-12-25T09:00:00Z")], "B");
      if (query.cursor === "B") return page([msg("m-cycle-b", "3", thread, "2026-12-25T08:00:00Z")], "A");
      return page([]);
    },
  });
  t.after(() => hub.close());
  await hub.activate("alex");

  // 1) Normal revealMessage finds a message 25 pages back (> MAX_REVEAL_PAGES).
  await hub.select("deep");
  const deepMsgOutcome = await hub.revealMessage(`m-${deepPage}`, new AbortController().signal);
  assert.equal(deepMsgOutcome.status, "found");
  assert.equal(deepMsgOutcome.message.id, `m-${deepPage}`);
  assert.equal(pageCount, deepPage);

  // 2) Normal revealQuote also finds a quoted message 25 pages back.
  pageCount = 0;
  sourceGen += 1;
  await hub.select("deep", true);
  const deepQuoteOutcome = await hub.revealQuote(deepQuoteParent, new AbortController().signal);
  assert.equal(deepQuoteOutcome.status, "found");
  assert.equal(deepQuoteOutcome.message.id, `m-${deepPage}`);
  assert.equal(pageCount, deepPage);

  // 3) Bounded reminder jump (passing MAX_REVEAL_PAGES) stops at 20 pages with limit_reached (NOT not_found) when more history remains.
  pageCount = 0;
  sourceGen += 1;
  await hub.select("deep", true);
  assert.deepEqual(await hub.revealMessageByServerId(String(deepPage), new AbortController().signal, MAX_REVEAL_PAGES), {
    status: "limit_reached",
  });
  assert.equal(pageCount, MAX_REVEAL_PAGES);

  // 4) When history actually ends on page 20 (nextCursor: null), bounded reminder jump accurately returns not_found.
  await hub.select("bounded-end");
  assert.deepEqual(await hub.revealMessageByServerId("999", new AbortController().signal, MAX_REVEAL_PAGES), { status: "not_found" });

  // 5) Unbounded jump still stops cleanly on multi-step cursor cycles A -> B -> A.
  await hub.select("cycle");
  assert.deepEqual(await hub.revealMessage("m-missing", new AbortController().signal), { status: "not_found" });

  // 6) Ambiguous quote match (>1 matches on current page) stops immediately with not_found without paging older history.
  await hub.select("ambig");
  assert.deepEqual(await hub.revealQuote(ambigQuoteParent, new AbortController().signal), { status: "not_found" });
  assert.equal(ambigOlderCalls, 0);
});

test("case 9: aborting caller signal, chat switch, account switch, deactivate, and close all abort in-flight older-page HTTP requests", async (t) => {
  const makeSlowOlderSession = async () => {
    let olderAborted = false;
    let firstPageReloads = 0;
    const hub = createHarness({
      threadsFn: async (account) => {
        if (account === "ben") return page([]);
        return page([
          { id: "other", accountId: "alex", peerId: "other", kind: "direct", displayName: "Other", unreadCount: 0, readStateVersion: "1", history: {} },
          { id: "cached", accountId: "alex", peerId: "cached", kind: "direct", displayName: "Cached", unreadCount: 0, readStateVersion: "1", history: {} },
        ]);
      },
      messages: async (_account, thread, query = {}, signal) => {
        if (!query.cursor) {
          if (thread === "cached") firstPageReloads += 1;
          return page([msg(`m-top-${thread}`, "1", thread, "2026-12-25T10:00:00Z")], thread === "cached" ? "slow-older" : null);
        }
        return new Promise((_resolve, reject) => {
          signal?.addEventListener(
            "abort",
            () => {
              olderAborted = true;
              reject(new DOMException("Aborted", "AbortError"));
            },
            { once: true },
          );
        });
      },
    });
    t.after(() => hub.close());
    await hub.activate("alex");
    await hub.select("cached");
    return { hub, wasAborted: () => olderAborted, getFirstPageReloads: () => firstPageReloads };
  };

  // 1) Caller AbortSignal mid-older-page aborts the HTTP request, clears loading without error, and runs no reload.
  {
    const s = await makeSlowOlderSession();
    const ac = new AbortController();
    const p = s.hub.revealMessageByServerId("2", ac.signal);
    await new Promise((r) => setImmediate(r));
    ac.abort();
    assert.deepEqual(await p, { status: "cancelled" });
    await new Promise((r) => setImmediate(r));
    assert.equal(s.wasAborted(), true);
    assert.equal(s.hub.snapshot().loading, false);
    assert.equal(s.hub.snapshot().error, null);
    assert.equal(s.getFirstPageReloads(), 1);
  }

  // 2) Switching chat, switching account, deactivating, and closing each abort the in-flight HTTP older-page request.
  for (const trigger of ["select", "activate", "deactivate", "close"]) {
    const s = await makeSlowOlderSession();
    const p = s.hub.revealMessage("m-old", new AbortController().signal);
    await new Promise((r) => setImmediate(r));
    if (trigger === "select") await s.hub.select("other");
    else if (trigger === "activate") await s.hub.activate("ben");
    else if (trigger === "deactivate") s.hub.deactivate();
    else s.hub.close();
    assert.deepEqual(await p, { status: "cancelled" }, `trigger=${trigger}`);
    assert.equal(s.wasAborted(), true, `trigger=${trigger} must abort HTTP request`);
  }

  // 3) Starting a same-chat revealMessage/revealQuote cancels an in-flight revealMessageByServerId (and aborts its HTTP request) without contention.
  {
    const s = await makeSlowOlderSession();
    const remJump = s.hub.revealMessageByServerId("2", new AbortController().signal, MAX_REVEAL_PAGES);
    await new Promise((r) => setImmediate(r));
    const override = await s.hub.revealMessage("m-top-cached", new AbortController().signal);
    assert.equal(override.status, "found");
    assert.deepEqual(await remJump, { status: "cancelled" });
    assert.equal(s.wasAborted(), true, "same-chat jump must abort prior reminder older-page HTTP fetch");
  }
});
