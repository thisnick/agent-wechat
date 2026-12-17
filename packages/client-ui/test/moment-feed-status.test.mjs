import assert from "node:assert/strict";
import test from "node:test";
import { MomentFeedStatusController } from "../src/moments/moment-feed-status-store.ts";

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
      return { cleared: true, upTo: 1_790_000_500, remoteSync: "not_supported", serviceCode: null };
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
      return { cleared: false, upTo: null, remoteSync: "not_needed", serviceCode: null };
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
  let markReadResponse = { cleared: false, upTo: null, remoteSync: "not_needed", serviceCode: null };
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
  markReadResponse = { cleared: true, upTo: 1_000, remoteSync: "not_supported", serviceCode: null };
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
  markReadResponse = { cleared: true, upTo: 2_000, remoteSync: "not_supported", serviceCode: null };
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
