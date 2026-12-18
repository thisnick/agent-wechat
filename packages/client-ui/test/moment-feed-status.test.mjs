import assert from "node:assert/strict";
import test from "node:test";
import {
  EMPTY_MOMENT_FEED_STATUS_STATE,
  isFeedIndicatorShownInItems,
  MAX_MOMENT_FEED_READ_UP_TO,
  MomentFeedStatusController,
  planFeedLoadMarkRead,
  validMomentFeedReadCutoff,
} from "../src/moments/moment-feed-status-store.ts";

function makeEventBus() {
  const eventListeners = new Set();
  const gapListeners = new Set();
  return {
    onEvent(listener) {
      eventListeners.add(listener);
      return () => eventListeners.delete(listener);
    },
    onEventGap(listener) {
      gapListeners.add(listener);
      return () => gapListeners.delete(listener);
    },
    emit(event, account = "acc-1") {
      for (const listener of eventListeners) listener(event, account);
    },
    emitGap(account = "acc-1") {
      for (const listener of gapListeners) listener(account);
    },
  };
}

function makeEvent(kind, data) {
  return { cursor: "1", kind, data, createdAt: "2026-12-17T00:00:00Z" };
}

test("hydrates from GET /moments/status, reacts to moment_feed.* events, and clears on remote/local read", async () => {
  const bus = makeEventBus();
  let statusCalls = 0;
  const markReadCalls = [];
  const client = {
    async momentsStatus() {
      statusCalls += 1;
      return {
        feed: {
          hasUnread: true,
          latestMomentId: "15078812808890716707",
          author: "wxid_friend",
          createdAt: 1_790_000_500n,
          lastReadAt: null,
        },
        unreadNoticeCount: 0,
      };
    },
    async markMomentsRead(_account, request) {
      markReadCalls.push(request);
      return { cleared: true, upTo: 1_790_000_500, remoteSync: "not_supported" };
    },
  };

  const ctrl = new MomentFeedStatusController({
    client,
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });

  await ctrl.refresh();
  assert.equal(statusCalls, 1);
  assert.deepEqual(ctrl.snapshot(), {
    hasUnread: true,
    latestMomentId: "15078812808890716707",
    author: "wxid_friend",
    authorName: null,
    createdAt: 1_790_000_500,
    lastReadAt: null,
    loaded: true,
  });

  // Mark read locally clears hasUnread and records lastReadAt.
  await ctrl.markRead();
  assert.equal(markReadCalls.length, 1);
  assert.equal(ctrl.snapshot().hasUnread, false);
  assert.equal(ctrl.snapshot().lastReadAt, 1_790_000_500);

  // An older or equal moment_feed.updated is ignored once already read past it.
  bus.emit(
    makeEvent("moment_feed.updated", {
      latestMomentId: "15078812808890716700",
      author: "wxid_old",
      authorName: "Old",
      createdAt: 1_790_000_450,
    }),
  );
  assert.equal(ctrl.snapshot().hasUnread, false);

  // A newer moment_feed.updated flips hasUnread true and keeps authorName.
  bus.emit(
    makeEvent("moment_feed.updated", {
      latestMomentId: "15078812808890716800",
      author: "wxid_alice",
      authorName: "Alice",
      createdAt: 1_790_000_600,
    }),
  );
  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().latestMomentId, "15078812808890716800");
  assert.equal(ctrl.snapshot().authorName, "Alice");

  // Delayed older remote read advances lastReadAt without clearing newer post.
  bus.emit(makeEvent("moment_feed.read", { origin: "remote", upTo: 1_790_000_550, cleared: false }));
  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().lastReadAt, 1_790_000_550);

  // Remote read covering createdAt clears immediately.
  bus.emit(makeEvent("moment_feed.read", { origin: "remote", upTo: 1_790_000_600, cleared: true }));
  assert.equal(ctrl.snapshot().hasUnread, false);
  assert.equal(ctrl.snapshot().lastReadAt, 1_790_000_600);

  // Other account events are ignored.
  bus.emit(
    makeEvent("moment_feed.updated", {
      latestMomentId: "999",
      author: "wxid_other",
      authorName: "Other",
      createdAt: 1_790_000_999,
    }),
    "acc-2",
  );
  assert.equal(ctrl.snapshot().hasUnread, false);

  ctrl.stop();
});

test("buffers live moment_feed.updated while refresh is in flight and re-hydrates on event gap", async () => {
  const bus = makeEventBus();
  let resolveFirst;
  let calls = 0;
  const client = {
    momentsStatus() {
      calls += 1;
      if (calls === 1) {
        return new Promise((resolve) => {
          resolveFirst = resolve;
        });
      }
      return Promise.resolve({
        feed: {
          hasUnread: true,
          latestMomentId: "200",
          author: "wxid_alice",
          createdAt: 1_790_000_700,
          lastReadAt: null,
        },
        unreadNoticeCount: 0,
      });
    },
    async markMomentsRead() {
      return { cleared: false, upTo: null, remoteSync: "not_needed" };
    },
  };

  const ctrl = new MomentFeedStatusController({
    client,
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });

  const pending = ctrl.refresh();
  bus.emit(
    makeEvent("moment_feed.updated", {
      latestMomentId: "200",
      author: "wxid_alice",
      authorName: "Alice",
      createdAt: 1_790_000_700,
    }),
  );
  resolveFirst({ feed: null, unreadNoticeCount: 0 });
  await pending;

  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().latestMomentId, "200");
  assert.equal(ctrl.snapshot().authorName, "Alice");

  // Event gap triggers refresh and preserves authorName for the same latestMomentId.
  bus.emitGap();
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(calls, 2);
  assert.equal(ctrl.snapshot().authorName, "Alice");

  ctrl.stop();
});

test("tolerates older daemons returning errors from momentsStatus", async () => {
  const bus = makeEventBus();
  const client = {
    async momentsStatus() {
      throw new Error("404 Not Found");
    },
    async markMomentsRead() {
      throw new Error("404 Not Found");
    },
  };
  const ctrl = new MomentFeedStatusController({
    client,
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });
  await ctrl.refresh();
  assert.equal(ctrl.snapshot().hasUnread, false);
  assert.equal(await ctrl.markRead(), null);
  ctrl.stop();
});

test("markRead does not falsely clear newer SSE posts, fences stale refresh, and survives stop->start", async () => {
  const bus = makeEventBus();
  let resolveRefresh;
  let resolveMarkRead;
  let markReadResponse = { cleared: false, upTo: null, remoteSync: "not_needed" };
  let refreshCount = 0;
  const client = {
    momentsStatus(_account, signal) {
      refreshCount += 1;
      return new Promise((resolve) => {
        resolveRefresh = () => resolve({ feed: null, unreadNoticeCount: 0 });
        signal?.addEventListener("abort", () => resolve({ feed: null, unreadNoticeCount: 0 }), { once: true });
      });
    },
    markMomentsRead() {
      return new Promise((resolve) => {
        resolveMarkRead = () => resolve(markReadResponse);
      });
    },
  };

  const ctrl = new MomentFeedStatusController({
    client,
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
    autoStart: false,
  });

  // StrictMode stop() -> start() cycle must remain functional.
  ctrl.start();
  ctrl.stop();
  ctrl.start();

  // Case A: empty markRead ({ cleared: false, upTo: null }) does not clear a concurrent SSE update.
  const markEmpty = ctrl.markRead();
  bus.emit(
    makeEvent("moment_feed.updated", {
      latestMomentId: "1001",
      author: "wxid_a",
      authorName: "Alice",
      createdAt: 1_000,
    }),
  );
  resolveMarkRead();
  await markEmpty;
  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().latestMomentId, "1001");

  // Case B: markRead clearing post A (upTo=1000) does not clear a newer post B (createdAt=2000)
  // that arrived via SSE while POST /moments/read was in flight.
  markReadResponse = { cleared: true, upTo: 1_000, remoteSync: "not_supported" };
  const markA = ctrl.markRead();
  bus.emit(
    makeEvent("moment_feed.updated", {
      latestMomentId: "1002",
      author: "wxid_b",
      authorName: "Bob",
      createdAt: 2_000,
    }),
  );
  resolveMarkRead();
  await markA;
  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().latestMomentId, "1002");
  assert.equal(ctrl.snapshot().lastReadAt, 1_000);

  // Case C: markRead fences a pre-existing in-flight refresh() while replaying buffered SSE events.
  const staleRefresh = ctrl.refresh();
  assert.equal(refreshCount, 1);
  markReadResponse = { cleared: true, upTo: 2_000, remoteSync: "not_supported" };
  const markB = ctrl.markRead();
  bus.emit(
    makeEvent("moment_feed.updated", {
      latestMomentId: "1003",
      author: "wxid_c",
      authorName: "Carol",
      createdAt: 3_000,
    }),
  );
  resolveMarkRead();
  await markB;
  resolveRefresh();
  await staleRefresh;
  assert.equal(ctrl.snapshot().lastReadAt, 2_000);
  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().latestMomentId, "1003");
  assert.equal(ctrl.snapshot().authorName, "Carol");

  ctrl.stop();
});

test("isFeedIndicatorShownInItems checks post ID and max createdAt across page 1", () => {
  const unread = { hasUnread: true, latestMomentId: "200", createdAt: 1_000 };
  assert.equal(isFeedIndicatorShownInItems({ ...unread, hasUnread: false }, [{ id: "200", createdAt: 1_000n }]), false);
  assert.equal(isFeedIndicatorShownInItems(unread, []), false);
  assert.equal(isFeedIndicatorShownInItems(unread, [{ id: "200", createdAt: 1_000n }]), true);
  // Same-second post with a different ID is not enough to prove the notified post is already visible.
  assert.equal(isFeedIndicatorShownInItems(unread, [{ id: "201", createdAt: 1_000n }]), false);
  // Newer post anywhere on page 1 (even if items[0] is older) covers the indicator.
  assert.equal(
    isFeedIndicatorShownInItems(unread, [
      { id: "199", createdAt: 900n },
      { id: "202", createdAt: 1_001n },
    ]),
    true,
  );
});

test("planFeedLoadMarkRead clears pre-existing unread indicators on any page-1 load and preserves unseen concurrent SSE posts", () => {
  const baseline = (overrides = {}, liveUpdateSeq = 0, refreshing = false, refreshSeq = 0) => ({
    status: {
      ...EMPTY_MOMENT_FEED_STATUS_STATE,
      loaded: true,
      ...overrides,
    },
    liveUpdateSeq,
    refreshing,
    refreshSeq,
  });

  // 1. Pre-existing unread post absent from page 1 (e.g., deleted/hidden/filtered) still clears with bounded cutoff.
  const unreadA = baseline({ hasUnread: true, latestMomentId: "100", createdAt: 1_000 });
  assert.deepEqual(planFeedLoadMarkRead(unreadA, unreadA, [{ id: "90", createdAt: 900n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: true,
  });

  // 2. Pre-existing unread post clears even when page 1 is empty or has a same-second different post.
  assert.deepEqual(planFeedLoadMarkRead(unreadA, unreadA, []), { action: "mark_up_to", upTo: 1_000, clearsCurrent: true });
  assert.deepEqual(planFeedLoadMarkRead(unreadA, unreadA, [{ id: "101", createdAt: 1_000n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: true,
  });

  // 2b. Zero-timestamp or out-of-range unread row falls back to unbounded mark_all.
  const unreadZero = baseline({ hasUnread: true, latestMomentId: "1", createdAt: 0 });
  assert.deepEqual(planFeedLoadMarkRead(unreadZero, unreadZero, []), { action: "mark_all" });
  assert.equal(validMomentFeedReadCutoff(0), undefined);
  assert.equal(validMomentFeedReadCutoff(MAX_MOMENT_FEED_READ_UP_TO + 1), undefined);
  assert.equal(validMomentFeedReadCutoff(MAX_MOMENT_FEED_READ_UP_TO), MAX_MOMENT_FEED_READ_UP_TO);

  // 3. Already loaded and read with no new event (including cold open or remote clear settling before page 1)
  //    avoids unnecessary POST /moments/read.
  const readA = baseline({ hasUnread: false, latestMomentId: "100", createdAt: 1_000, lastReadAt: 1_000 });
  const unloaded = baseline({ loaded: false, hasUnread: false }, 0, true);
  assert.deepEqual(planFeedLoadMarkRead(readA, readA, [{ id: "100", createdAt: 1_000n }]), { action: "none" });
  assert.deepEqual(planFeedLoadMarkRead(unloaded, readA, [{ id: "100", createdAt: 1_000n }]), { action: "none" });
  assert.deepEqual(planFeedLoadMarkRead(unreadA, readA, [{ id: "90", createdAt: 900n }]), { action: "none" });

  // 4. Initial mount or event-gap refresh still in flight clears any server-side unread indicator.
  assert.deepEqual(planFeedLoadMarkRead(unloaded, unloaded, [{ id: "90", createdAt: 900n }]), { action: "mark_all" });
  assert.deepEqual(planFeedLoadMarkRead(unloaded, unreadA, [{ id: "90", createdAt: 900n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: true,
  });
  const gapRefreshing = baseline({ hasUnread: false, latestMomentId: "100", createdAt: 1_000, lastReadAt: 1_000 }, 0, true);
  assert.deepEqual(planFeedLoadMarkRead(gapRefreshing, gapRefreshing, [{ id: "90", createdAt: 900n }]), { action: "mark_all" });

  // 5. Newer live SSE post arriving while GET /moments was in flight and missing from page 1:
  //    clears pre-existing unread strictly older than the newer post, keeping the newer post unread.
  const liveB = baseline({ hasUnread: true, latestMomentId: "200", createdAt: 2_000 }, 1);
  assert.deepEqual(planFeedLoadMarkRead(unreadA, liveB, [{ id: "90", createdAt: 900n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: false,
  });
  assert.deepEqual(planFeedLoadMarkRead(readA, liveB, [{ id: "100", createdAt: 1_000n }]), { action: "none" });
  assert.deepEqual(planFeedLoadMarkRead(unloaded, liveB, [{ id: "90", createdAt: 900n }]), {
    action: "mark_up_to",
    upTo: 900,
    clearsCurrent: false,
  });
  assert.deepEqual(planFeedLoadMarkRead(unloaded, liveB, []), { action: "none" });

  // 5b. Same-second newer live SSE post absent from page 1 must never be cleared.
  const liveSameSecond = baseline({ hasUnread: true, latestMomentId: "200", createdAt: 1_000 }, 1);
  assert.deepEqual(planFeedLoadMarkRead(unreadA, liveSameSecond, [{ id: "100", createdAt: 1_000n }]), { action: "none" });
  const unreadOlder = baseline({ hasUnread: true, latestMomentId: "90", createdAt: 900 });
  assert.deepEqual(
    planFeedLoadMarkRead(unreadOlder, liveSameSecond, [
      { id: "101", createdAt: 1_000n },
      { id: "90", createdAt: 900n },
    ]),
    { action: "mark_up_to", upTo: 900, clearsCurrent: false },
  );

  // 6. Newer live SSE post arriving while GET /moments was in flight that IS in page 1 clears completely.
  assert.deepEqual(planFeedLoadMarkRead(unreadA, liveB, [{ id: "200", createdAt: 2_000n }]), {
    action: "mark_up_to",
    upTo: 2_000,
    clearsCurrent: true,
  });
  assert.deepEqual(planFeedLoadMarkRead(readA, liveB, [{ id: "200", createdAt: 2_000n }]), {
    action: "mark_up_to",
    upTo: 2_000,
    clearsCurrent: true,
  });

  // 7. Mid-fetch SSE-gap refresh() (without liveUpdateSeq increment) discovering an unseen post
  //    or still in flight must NOT wipe the unseen post with unbounded mark_all.
  const gapDiscoveredB = baseline({ hasUnread: true, latestMomentId: "200", createdAt: 2_000 }, 0, false, 1);
  assert.deepEqual(planFeedLoadMarkRead(readA, gapDiscoveredB, [{ id: "100", createdAt: 1_000n }]), { action: "none" });
  assert.deepEqual(planFeedLoadMarkRead(unreadA, gapDiscoveredB, [{ id: "100", createdAt: 1_000n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: false,
  });
  // Still-in-flight gap refresh started during fetch: no pre-fetch unread -> none; pre-fetch unread -> bounded cutoff.
  const midFetchGapRefreshing = baseline({ hasUnread: false, latestMomentId: "100", createdAt: 1_000, lastReadAt: 1_000 }, 0, true, 1);
  assert.deepEqual(planFeedLoadMarkRead(readA, midFetchGapRefreshing, [{ id: "100", createdAt: 1_000n }]), { action: "none" });
  const unreadGapRefreshing = baseline({ hasUnread: true, latestMomentId: "100", createdAt: 1_000 }, 0, true, 1);
  assert.deepEqual(planFeedLoadMarkRead(unreadA, unreadGapRefreshing, [{ id: "90", createdAt: 900n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: true,
  });

  // 8. Overlapping gap refresh #2 started while gap refresh #1 was already in flight (before.refreshing=true)
  //    is distinguished via refreshSeq and never wipes an unseen gap-#2 post with mark_all.
  const gap1Before = baseline({ hasUnread: false, latestMomentId: "100", createdAt: 1_000, lastReadAt: 1_000 }, 0, true, 1);
  const gap2Finished = baseline({ hasUnread: true, latestMomentId: "200", createdAt: 2_000 }, 0, false, 2);
  assert.deepEqual(planFeedLoadMarkRead(gap1Before, gap2Finished, [{ id: "100", createdAt: 1_000n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: false,
  });
  const gap2StillInFlight = baseline({ hasUnread: false, latestMomentId: "100", createdAt: 1_000, lastReadAt: 1_000 }, 0, true, 2);
  assert.deepEqual(planFeedLoadMarkRead(gap1Before, gap2StillInFlight, [{ id: "100", createdAt: 1_000n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: false,
  });
  // Cold start where child useMomentsList captured baseline before parent started initial refresh() (refreshSeq 0 -> 1):
  // still clears pre-existing server unread once hydrated.
  const coldBefore = baseline({ loaded: false, hasUnread: false }, 0, false, 0);
  const coldHydrated = baseline({ loaded: true, hasUnread: true, latestMomentId: "100", createdAt: 1_000 }, 0, false, 1);
  assert.deepEqual(planFeedLoadMarkRead(coldBefore, coldHydrated, [{ id: "90", createdAt: 900n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: true,
  });
});

test("captureFetchBaseline projects buffered SSE events during in-flight refresh and runMarkRead fences safely", async () => {
  const bus = makeEventBus();
  let statusCalls = 0;
  const statusResolvers = [];
  const markReadRequests = [];
  const markReadResolvers = [];
  const client = {
    momentsStatus(_account, signal) {
      statusCalls += 1;
      return new Promise((resolve) => {
        const entry = { resolve, aborted: false };
        statusResolvers.push(entry);
        signal?.addEventListener(
          "abort",
          () => {
            entry.aborted = true;
            resolve({ feed: null, unreadNoticeCount: 0 });
          },
          { once: true },
        );
      });
    },
    markMomentsRead(_account, request) {
      markReadRequests.push(request);
      return new Promise((resolve) => {
        markReadResolvers.push(resolve);
      });
    },
  };

  const ctrl = new MomentFeedStatusController({
    client,
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });

  // Scenario A: startup refresh() in flight when live SSE B@2000 arrives (buffered) before GET /moments resolves with [A@1000].
  const startupRefresh = ctrl.refresh();
  const beforeStartup = ctrl.captureFetchBaseline();
  assert.equal(beforeStartup.refreshing, true);
  assert.equal(beforeStartup.liveUpdateSeq, 0);

  bus.emit(makeEvent("moment_feed.updated", { latestMomentId: "200", author: "wxid_b", authorName: "Bob", createdAt: 2_000 }));
  // Live snapshot hasn't flushed yet while refresh is in flight, but captureFetchBaseline projects the buffered event.
  assert.equal(ctrl.snapshot().hasUnread, false);
  const afterStartup = ctrl.captureFetchBaseline();
  assert.equal(afterStartup.refreshing, true);
  assert.equal(afterStartup.liveUpdateSeq, 1);
  assert.equal(afterStartup.status.hasUnread, true);
  assert.equal(afterStartup.status.latestMomentId, "200");
  assert.deepEqual(planFeedLoadMarkRead(beforeStartup, afterStartup, [{ id: "100", createdAt: 1_000n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: false,
  });

  // Bounded markRead(1000) returning cleared=false while initial refresh is in flight:
  // replays buffered B@2000 and re-hydrates instead of hiding a newer unread post on the server.
  const markBounded = ctrl.markRead(1_000);
  assert.deepEqual(markReadRequests[0], { upTo: 1_000 });
  markReadResolvers.shift()({ cleared: false, upTo: 1_000, remoteSync: "not_supported" });
  await markBounded;
  assert.equal(statusResolvers[0].aborted, true);
  await startupRefresh;
  assert.equal(statusCalls, 2);
  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().latestMomentId, "200");
  assert.equal(ctrl.snapshot().authorName, "Bob");
  statusResolvers[1].resolve({
    feed: { hasUnread: true, latestMomentId: "200", author: "wxid_b", createdAt: 2_000, lastReadAt: 1_000 },
    unreadNoticeCount: 0,
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().authorName, "Bob");
  assert.equal(ctrl.snapshot().lastReadAt, 1_000);

  // Scenario B: a newer post-gap refresh() started while markRead is in flight must NOT be aborted,
  // and must still preserve a newer post discovered by the gap refresh while applying the local cutoff.
  const markBeforeGap = ctrl.markRead(2_000);
  bus.emitGap();
  assert.equal(statusCalls, 3);
  const gapRefreshEntry = statusResolvers[2];
  markReadResolvers.shift()({ cleared: true, upTo: 2_000, remoteSync: "not_supported" });
  await markBeforeGap;
  assert.equal(gapRefreshEntry.aborted, false);
  // Gap refresh discovers an even newer post C@3000; buffered local cutoff 2000 must not clear C@3000.
  gapRefreshEntry.resolve({
    feed: { hasUnread: true, latestMomentId: "300", author: "wxid_c", createdAt: 3_000, lastReadAt: null },
    unreadNoticeCount: 0,
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(ctrl.snapshot().hasUnread, true);
  assert.equal(ctrl.snapshot().latestMomentId, "300");
  assert.equal(ctrl.snapshot().lastReadAt, 2_000);

  // Scenario C: a racing post-gap refresh() returning the stale pre-read post (300@3000) gets cleared
  // when the buffered read cutoff (upTo=3000) replays.
  const markBeforeGap2 = ctrl.markRead(3_000);
  bus.emitGap();
  assert.equal(statusCalls, 4);
  const gapRefreshEntry2 = statusResolvers[3];
  markReadResolvers.shift()({ cleared: true, upTo: 3_000, remoteSync: "not_supported" });
  await markBeforeGap2;
  assert.equal(gapRefreshEntry2.aborted, false);
  gapRefreshEntry2.resolve({
    feed: { hasUnread: true, latestMomentId: "300", author: "wxid_c", createdAt: 3_000, lastReadAt: 2_000 },
    unreadNoticeCount: 0,
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(ctrl.snapshot().hasUnread, false);
  assert.equal(ctrl.snapshot().lastReadAt, 3_000);

  // Scenario D: bounded markRead(1000) returning cleared=false during initial refresh with NO buffered SSE
  // must NOT claim loaded=true/hasUnread=false; the re-triggered refresh hydrates the server's unread post.
  const ctrl2 = new MomentFeedStatusController({
    client,
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
    autoStart: false,
  });
  ctrl2.start();
  const init2 = ctrl2.refresh();
  const markInit2 = ctrl2.markRead(1_000);
  markReadResolvers.shift()({ cleared: false, upTo: 1_000, remoteSync: "not_supported" });
  await markInit2;
  await init2;
  assert.equal(ctrl2.snapshot().loaded, false);
  assert.equal(ctrl2.snapshot().lastReadAt, 1_000);
  statusResolvers[statusResolvers.length - 1].resolve({
    feed: { hasUnread: true, latestMomentId: "400", author: "wxid_d", createdAt: 4_000, lastReadAt: 1_000 },
    unreadNoticeCount: 0,
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(ctrl2.snapshot().loaded, true);
  assert.equal(ctrl2.snapshot().hasUnread, true);
  assert.equal(ctrl2.snapshot().latestMomentId, "400");

  // Scenario E: a post-gap refresh() discovering a newer unread post while an older markRead() is in flight
  // must mark updatedDuringFlight so a follow-up markRead(5000) queues instead of coalescing onto the stale call.
  const staleMark = ctrl2.markRead();
  bus.emitGap();
  statusResolvers[statusResolvers.length - 1].resolve({
    feed: { hasUnread: true, latestMomentId: "500", author: "wxid_e", createdAt: 5_000, lastReadAt: 1_000 },
    unreadNoticeCount: 0,
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(ctrl2.snapshot().hasUnread, true);
  assert.equal(ctrl2.snapshot().latestMomentId, "500");
  const reqCountBeforeFollowUp = markReadRequests.length;
  const followUpMark = ctrl2.markRead(5_000);
  // Stale markRead finishes having only cleared up to 4000 on the server.
  markReadResolvers.shift()({ cleared: true, upTo: 4_000, remoteSync: "not_supported" });
  await staleMark;
  // Queued follow-up markRead(5000) must now be dispatched and clear 500@5000.
  assert.equal(markReadRequests.length, reqCountBeforeFollowUp + 1);
  assert.deepEqual(markReadRequests[reqCountBeforeFollowUp], { upTo: 5_000 });
  markReadResolvers.shift()({ cleared: true, upTo: 5_000, remoteSync: "not_supported" });
  await followUpMark;
  assert.equal(ctrl2.snapshot().hasUnread, false);
  assert.equal(ctrl2.snapshot().lastReadAt, 5_000);

  // Scenario F: after a failed initial refresh (inFlight=false, loaded=false), unbounded markRead() marks loaded=true.
  const ctrl3 = new MomentFeedStatusController({
    client: {
      async momentsStatus() {
        throw new Error("503 transient");
      },
      async markMomentsRead() {
        return { cleared: false, upTo: null, remoteSync: "not_needed" };
      },
    },
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
    autoStart: false,
  });
  ctrl3.start();
  await ctrl3.refresh();
  assert.equal(ctrl3.snapshot().loaded, false);
  await ctrl3.markRead();
  assert.equal(ctrl3.snapshot().loaded, true);

  // Scenario G: liveUpdateSeq never rewinds when a buffered SSE update is filtered on replay
  // (already read remotely) or discarded by an overlapping refresh().
  const ctrl4 = new MomentFeedStatusController({
    client,
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
    autoStart: false,
  });
  ctrl4.start();
  // Trace G1: buffered 100@1000 is already read when refresh() resolves, then new 200@2000 arrives mid-fetch.
  const r1 = ctrl4.refresh();
  const r1Entry = statusResolvers[statusResolvers.length - 1];
  bus.emit(makeEvent("moment_feed.updated", { latestMomentId: "100", author: "wxid_a", authorName: "A", createdAt: 1_000 }));
  const beforeG1 = ctrl4.captureFetchBaseline();
  assert.equal(beforeG1.liveUpdateSeq, 1);
  r1Entry.resolve({
    feed: { hasUnread: false, latestMomentId: "100", author: "wxid_a", createdAt: 1_000, lastReadAt: 1_000 },
    unreadNoticeCount: 0,
  });
  await r1;
  bus.emit(makeEvent("moment_feed.updated", { latestMomentId: "200", author: "wxid_b", authorName: "B", createdAt: 2_000 }));
  const afterG1 = ctrl4.captureFetchBaseline();
  assert.ok(afterG1.liveUpdateSeq > beforeG1.liveUpdateSeq);
  assert.deepEqual(planFeedLoadMarkRead(beforeG1, afterG1, [{ id: "100", createdAt: 1_000n }]), {
    action: "mark_up_to",
    upTo: 1_000,
    clearsCurrent: false,
  });

  // Trace G2: overlapping refresh() discards buffered 250@2500, then new 300@3000 arrives during refresh #2.
  const r2a = ctrl4.refresh();
  bus.emit(makeEvent("moment_feed.updated", { latestMomentId: "250", author: "wxid_c", authorName: "C", createdAt: 2_500 }));
  const beforeG2 = ctrl4.captureFetchBaseline();
  const r2b = ctrl4.refresh();
  const r2bEntry = statusResolvers[statusResolvers.length - 1];
  bus.emit(makeEvent("moment_feed.updated", { latestMomentId: "300", author: "wxid_d", authorName: "D", createdAt: 3_000 }));
  const afterG2 = ctrl4.captureFetchBaseline();
  assert.ok(afterG2.liveUpdateSeq > beforeG2.liveUpdateSeq);
  assert.ok(afterG2.refreshSeq > beforeG2.refreshSeq);
  assert.deepEqual(planFeedLoadMarkRead(beforeG2, afterG2, [{ id: "200", createdAt: 2_000n }]), {
    action: "mark_up_to",
    upTo: 2_500,
    clearsCurrent: false,
  });
  r2bEntry.resolve({ feed: null, unreadNoticeCount: 0 });
  await Promise.all([r2a, r2b]);

  ctrl.stop();
  ctrl2.stop();
  ctrl3.stop();
  ctrl4.stop();
});

test("markRead queues follow-up requests after concurrent updates, clears zero-timestamp rows, and marks loaded when fencing refresh", async () => {
  const bus = makeEventBus();
  const markReadRequests = [];
  const resolvers = [];
  let resolveRefresh;
  const client = {
    momentsStatus(_account, signal) {
      return new Promise((resolve) => {
        resolveRefresh = () => resolve({ feed: null, unreadNoticeCount: 0 });
        signal?.addEventListener("abort", () => resolve({ feed: null, unreadNoticeCount: 0 }), { once: true });
      });
    },
    markMomentsRead(_account, request) {
      markReadRequests.push(request);
      return new Promise((resolve) => {
        resolvers.push(resolve);
      });
    },
  };

  const ctrl = new MomentFeedStatusController({
    client,
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });

  // Initial refresh in flight gets fenced by markRead and marks loaded=true.
  const initialRefresh = ctrl.refresh();
  const markInitial = ctrl.markRead();
  assert.equal(markReadRequests.length, 1);
  resolvers.shift()({ cleared: true, upTo: 1_000, remoteSync: "not_supported" });
  await markInitial;
  resolveRefresh();
  await initialRefresh;
  assert.equal(ctrl.snapshot().loaded, true);
  assert.equal(ctrl.snapshot().hasUnread, false);
  assert.equal(ctrl.snapshot().lastReadAt, 1_000);

  // Bounded markRead(1500) in flight when a newer post (2000) arrives and unbounded markRead() is requested:
  // the second markRead must run after the first completes instead of being dropped.
  bus.emit(makeEvent("moment_feed.updated", { latestMomentId: "150", author: "wxid_a", authorName: "A", createdAt: 1_500 }));
  const first = ctrl.markRead(1_500);
  bus.emit(makeEvent("moment_feed.updated", { latestMomentId: "200", author: "wxid_b", authorName: "B", createdAt: 2_000 }));
  const second = ctrl.markRead();
  assert.equal(markReadRequests.length, 2);
  assert.deepEqual(markReadRequests[1], { upTo: 1_500 });
  resolvers.shift()({ cleared: false, upTo: 1_500, remoteSync: "not_supported" });
  await first;
  assert.equal(markReadRequests.length, 3);
  assert.equal(markReadRequests[2], undefined);
  resolvers.shift()({ cleared: true, upTo: 2_000, remoteSync: "not_supported" });
  await second;
  assert.equal(ctrl.snapshot().hasUnread, false);
  assert.equal(ctrl.snapshot().lastReadAt, 2_000);

  // Stop resolves any queued follow-up markRead waiter with null instead of hanging.
  bus.emit(makeEvent("moment_feed.updated", { latestMomentId: "250", author: "wxid_c", authorName: "C", createdAt: 2_500 }));
  const third = ctrl.markRead(2_500);
  const queued = ctrl.markRead();
  ctrl.stop();
  assert.equal(await queued, null);
  resolvers.shift()({ cleared: true, upTo: 2_500, remoteSync: "not_supported" });
  await third;

  // Clearing a row with createdAt === 0 (server returns cleared=true, upTo=null) clears hasUnread.
  const zeroCtrl = new MomentFeedStatusController({
    client: {
      async momentsStatus() {
        return {
          feed: { hasUnread: true, latestMomentId: "1", author: "wxid_z", createdAt: 0n, lastReadAt: null },
          unreadNoticeCount: 0,
        };
      },
      async markMomentsRead() {
        return { cleared: true, upTo: null, remoteSync: "not_needed" };
      },
    },
    account: "acc-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });
  await zeroCtrl.refresh();
  assert.equal(zeroCtrl.snapshot().hasUnread, true);
  await zeroCtrl.markRead();
  assert.equal(zeroCtrl.snapshot().hasUnread, false);
  zeroCtrl.stop();
});
