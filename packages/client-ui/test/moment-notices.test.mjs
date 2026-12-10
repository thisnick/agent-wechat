import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import {
  formatNoticeBadgeCount,
  isNoticeWithinReadCutoff,
  mergeNoticePages,
  MomentNoticesController,
  UNREAD_COUNT_LIMIT,
  upsertNotice,
} from "../src/moments/moment-notices-store.ts";

function notice(overrides = {}) {
  return {
    id: "100",
    kind: "like",
    momentId: "900001",
    from: "sim_mei",
    fromName: "Mei Chen",
    text: "",
    commentId: null,
    replyTo: null,
    at: 1_700_000_100n,
    unread: true,
    relatedToMe: true,
    ...overrides,
  };
}

function eventBus() {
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
    emit(event, account) {
      for (const listener of eventListeners) listener(event, account);
    },
    emitGap(account) {
      for (const listener of gapListeners) listener(account);
    },
  };
}

test("pure notice helpers handle deduplication, cutoff checks, page merging, and badge formatting", () => {
  const n1 = notice({ id: "10", at: 1000n });
  const n2 = notice({ id: "20", at: 2000n });
  const n3 = notice({ id: "30", at: 3000n });

  assert.deepEqual(
    upsertNotice([n2, n1], n3).map((item) => item.id),
    ["30", "20", "10"],
  );
  // Updating an existing ID replaces in place without duplicating.
  const updated20 = notice({ id: "20", at: 2000n, unread: false });
  const replaced = upsertNotice([n3, n2, n1], updated20);
  assert.deepEqual(
    replaced.map((item) => [item.id, item.unread]),
    [
      ["30", true],
      ["20", false],
      ["10", true],
    ],
  );

  // Page merging preserves existing order and skips duplicates.
  assert.deepEqual(
    mergeNoticePages([n3, n2], [n2, n1]).map((item) => item.id),
    ["30", "20", "10"],
  );

  // Cutoff check handles bigint, number, and null full-clear.
  assert.equal(isNoticeWithinReadCutoff(1000n, 1000), true);
  assert.equal(isNoticeWithinReadCutoff(1001n, 1000), false);
  assert.equal(isNoticeWithinReadCutoff(1001, null), true);

  assert.equal(formatNoticeBadgeCount(0), "0");
  assert.equal(formatNoticeBadgeCount(7), "7");
  assert.equal(formatNoticeBadgeCount(50, true), "50+");
  assert.equal(formatNoticeBadgeCount(120, false), "99+");
});

test("moment_notice.committed prepends, deduplicates, tracks unread accurately, and notifies matching post", async (t) => {
  const bus = eventBus();
  const initialUnread = [notice({ id: "10", at: 1000n, unread: true })];
  const initialAll = [notice({ id: "10", at: 1000n, unread: true }), notice({ id: "9", at: 900n, unread: false })];

  const client = {
    async momentNotices(_account, query) {
      if (query?.unread) return { items: initialUnread, next: null };
      return { items: initialAll, next: null };
    },
    async markMomentNoticesRead() {
      return { updated: 0, upTo: null, remoteSync: "not_needed", serviceCode: null };
    },
  };

  const controller = new MomentNoticesController({
    client,
    account: "acct-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });
  t.after(() => controller.close());

  await controller.refreshUnread();
  await controller.loadList("all");
  assert.equal(controller.snapshot().unreadCount, 1);
  assert.deepEqual(
    controller.snapshot().items.map((item) => item.id),
    ["10", "9"],
  );

  // New unread comment notice prepends and increments unreadCount.
  const committed = notice({
    id: "11",
    kind: "comment",
    momentId: "900002",
    text: "Great shot!",
    commentId: "4",
    at: 1100n,
    unread: true,
  });
  bus.emit({ kind: "moment_notice.committed", data: committed }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 2);
  assert.deepEqual(
    controller.snapshot().items.map((item) => item.id),
    ["11", "10", "9"],
  );

  // Duplicate event for the same ID does NOT double-count unread or duplicate rows.
  bus.emit({ kind: "moment_notice.committed", data: committed }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 2);
  assert.equal(controller.snapshot().items.length, 3);

  // Muted-post notice arriving with unread: false appears in "all" without incrementing unreadCount.
  const muted = notice({ id: "12", kind: "like", momentId: "900003", at: 1200n, unread: false });
  bus.emit({ kind: "moment_notice.committed", data: muted }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 2);
  assert.deepEqual(
    controller.snapshot().items.map((item) => item.id),
    ["12", "11", "10", "9"],
  );

  // Events for another account are ignored.
  bus.emit({ kind: "moment_notice.committed", data: notice({ id: "99", momentId: "900099", at: 9999n, unread: true }) }, "acct-2");
  assert.equal(controller.snapshot().unreadCount, 2);
  assert.equal(controller.snapshot().items.length, 4);
});

test("moment_notice.removed deletes notice by id and adjusts unread count only for unread items", async (t) => {
  const bus = eventBus();
  const nUnread = notice({ id: "21", momentId: "900010", at: 2100n, unread: true });
  const nRead = notice({ id: "20", momentId: "900010", at: 2000n, unread: false });

  const client = {
    async momentNotices(_account, query) {
      return { items: query?.unread ? [nUnread] : [nUnread, nRead], next: null };
    },
    async markMomentNoticesRead() {
      return { updated: 0, upTo: null, remoteSync: "not_needed", serviceCode: null };
    },
  };

  const controller = new MomentNoticesController({
    client,
    account: "acct-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });
  t.after(() => controller.close());

  await controller.refreshUnread();
  await controller.loadList("all");
  assert.equal(controller.snapshot().unreadCount, 1);

  // Removing a read notice removes it from items without decrementing unreadCount.
  bus.emit({ kind: "moment_notice.removed", data: { id: "20", momentId: "900010", commentId: "2" } }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 1);
  assert.deepEqual(
    controller.snapshot().items.map((item) => item.id),
    ["21"],
  );

  // Removing an unknown ID is a safe no-op.
  bus.emit({ kind: "moment_notice.removed", data: { id: "999", momentId: "900010", commentId: null } }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 1);

  // Removing an unread notice decrements unreadCount and removes it from items + recent.
  bus.emit({ kind: "moment_notice.removed", data: { id: "21", momentId: "900010", commentId: "3" } }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 0);
  assert.deepEqual(controller.snapshot().items, []);
  assert.deepEqual(controller.snapshot().recent, []);
});

test("moment_notice.read handles partial upTo cutoff and full null clear across all and unread filters", async (t) => {
  const bus = eventBus();
  const n1 = notice({ id: "1", at: 1000n, unread: true });
  const n2 = notice({ id: "2", at: 2000n, unread: true });
  const n3 = notice({ id: "3", at: 3000n, unread: true });

  const client = {
    async momentNotices(_account, query) {
      return { items: query?.unread ? [n3, n2, n1] : [n3, n2, n1], next: query?.unread ? "1" : null };
    },
    async markMomentNoticesRead() {
      return { updated: 0, upTo: null, remoteSync: "not_needed", serviceCode: null };
    },
  };

  const controller = new MomentNoticesController({
    client,
    account: "acct-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });
  t.after(() => controller.close());

  await controller.refreshUnread();
  await controller.loadList("all");
  assert.equal(controller.snapshot().unreadCount, 3);

  // Remote phone opcode-7 partial cutoff upTo: 2000 marks n1 & n2 read while keeping n3 unread.
  bus.emit({ kind: "moment_notice.read", data: { origin: "remote", upTo: 2000, updated: 2 } }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 1);
  assert.deepEqual(
    controller.snapshot().items.map((item) => [item.id, item.unread]),
    [
      ["3", true],
      ["2", false],
      ["1", false],
    ],
  );
  assert.deepEqual(
    controller.snapshot().recent.map((item) => [item.id, item.unread]),
    [
      ["3", true],
      ["2", false],
      ["1", false],
    ],
  );

  // Switch to Unread filter (with a pagination cursor), then receive full clear (upTo: null).
  await controller.loadList("unread");
  assert.equal(controller.snapshot().next, "1");
  bus.emit({ kind: "moment_notice.read", data: { origin: "remote", upTo: null, updated: 1 } }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 0);
  assert.equal(controller.snapshot().unreadHasMore, false);
  assert.deepEqual(controller.snapshot().items, []);
  assert.equal(controller.snapshot().next, null);
  assert.equal(
    controller.snapshot().recent.every((item) => item.unread === false),
    true,
  );
});

test("markAllRead transitions unread count, handles remoteSync warnings, preserves state on failure, and blocks duplicate calls", async (t) => {
  const bus = eventBus();
  const n1 = notice({ id: "1", at: 1000n, unread: true });
  const n2 = notice({ id: "2", at: 2000n, unread: true });
  let markCalls = 0;
  let nextBehavior = "fail";
  let resolveDeferred = null;

  const client = {
    async momentNotices() {
      return { items: [n2, n1], next: null };
    },
    async markMomentNoticesRead() {
      markCalls += 1;
      if (nextBehavior === "fail") {
        throw new NativeApiError(503, "moments_request_failed", true);
      }
      if (nextBehavior === "remote-failed") {
        return { updated: 2, upTo: 2000, remoteSync: "failed", serviceCode: null };
      }
      if (nextBehavior === "deferred") {
        return new Promise((resolve) => {
          resolveDeferred = resolve;
        });
      }
      return { updated: 0, upTo: 2000, remoteSync: "accepted", serviceCode: 0 };
    },
  };

  const controller = new MomentNoticesController({
    client,
    account: "acct-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });
  t.after(() => controller.close());

  await controller.refreshUnread();
  await controller.loadList("all");
  assert.equal(controller.snapshot().unreadCount, 2);

  // API failure preserves unread count and items and surfaces a typed error.
  const failed = await controller.markAllRead();
  assert.equal(failed, null);
  assert.equal(controller.snapshot().unreadCount, 2);
  assert.equal(controller.snapshot().markingRead, false);
  assert.match(controller.snapshot().markReadError, /Moments/i);

  // Partial remote sync failure still marks local notices read and exposes retryable warning.
  nextBehavior = "remote-failed";
  const partial = await controller.markAllRead();
  assert.equal(partial?.remoteSync, "failed");
  assert.equal(controller.snapshot().unreadCount, 0);
  assert.equal(controller.snapshot().markReadError, "");
  assert.match(controller.snapshot().remoteSyncWarning, /phone/i);
  assert.equal(
    controller.snapshot().items.every((item) => item.unread === false),
    true,
  );

  // Concurrent call while in flight is ignored; retry clears remoteSyncWarning on accepted.
  nextBehavior = "deferred";
  const firstPending = controller.markAllRead();
  const secondIgnored = controller.markAllRead();
  assert.equal(await secondIgnored, null);
  assert.equal(markCalls, 3);
  resolveDeferred({ updated: 0, upTo: 2000, remoteSync: "accepted", serviceCode: 0 });
  const accepted = await firstPending;
  assert.equal(accepted?.remoteSync, "accepted");
  assert.equal(controller.snapshot().remoteSyncWarning, "");
});

test("SSE events arriving while refreshUnread is in flight are preserved, and onEventGap reloads state", async (t) => {
  const bus = eventBus();
  let resolveUnreadFetch = null;
  let unreadFetches = 0;
  let listFetches = 0;

  const client = {
    momentNotices(_account, query) {
      if (query?.unread) {
        unreadFetches += 1;
        if (unreadFetches === 1) {
          return new Promise((resolve) => {
            resolveUnreadFetch = resolve;
          });
        }
        return Promise.resolve({ items: [notice({ id: "50", at: 5000n, unread: true })], next: null });
      }
      listFetches += 1;
      if (query?.before === "10") {
        return Promise.resolve({ items: [notice({ id: "9", at: 900n, unread: false })], next: null });
      }
      return Promise.resolve({
        items: [notice({ id: "10", at: 1000n, unread: true })],
        next: "10",
      });
    },
    async markMomentNoticesRead() {
      return { updated: 0, upTo: null, remoteSync: "not_needed", serviceCode: null };
    },
  };

  const controller = new MomentNoticesController({
    client,
    account: "acct-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
  });
  t.after(() => controller.close());

  // Start unread fetch, then emit a newer committed notice before it resolves.
  const firstUnread = controller.refreshUnread();
  bus.emit({ kind: "moment_notice.committed", data: notice({ id: "11", at: 1100n, unread: true }) }, "acct-1");
  resolveUnreadFetch({ items: [notice({ id: "10", at: 1000n, unread: true })], next: null });
  await firstUnread;
  assert.equal(controller.snapshot().unreadCount, 2);

  // Load page 1 and paginate via loadMore.
  await controller.loadList("all");
  await controller.loadMore();
  assert.deepEqual(
    controller.snapshot().items.map((item) => item.id),
    ["10", "9"],
  );
  assert.equal(controller.snapshot().next, null);

  // Event gap reloads both unread count and active list.
  const beforeUnread = unreadFetches;
  const beforeList = listFetches;
  bus.emitGap("acct-1");
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(unreadFetches, beforeUnread + 1);
  assert.equal(listFetches, beforeList + 1);
  assert.equal(controller.snapshot().unreadCount, 1);

  // stop() followed by start() keeps the controller usable across React StrictMode remounts.
  controller.stop();
  controller.start();
  bus.emit({ kind: "moment_notice.committed", data: notice({ id: "51", at: 5100n, unread: true }) }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 2);
});

test("autoStart: false defers listener registration, markAllRead fences in-flight loadList, and loadList buffers mid-flight SSE", async (t) => {
  const bus = eventBus();
  let resolveList;
  let listCalls = 0;

  const client = {
    momentNotices(_account, query) {
      if (query?.unread && query?.limit === UNREAD_COUNT_LIMIT) {
        return Promise.resolve({ items: [notice({ id: "10", at: 1000n, unread: true })], next: null });
      }
      listCalls += 1;
      return new Promise((resolve) => {
        resolveList = resolve;
      });
    },
    async markMomentNoticesRead() {
      return { updated: 1, upTo: 1000n, remoteSync: "accepted", serviceCode: 0 };
    },
  };

  const controller = new MomentNoticesController({
    client,
    account: "acct-1",
    onEvent: bus.onEvent,
    onEventGap: bus.onEventGap,
    autoStart: false,
  });
  t.after(() => controller.close());

  // Before start(), SSE events are ignored so discarded StrictMode renders leak nothing.
  bus.emit({ kind: "moment_notice.committed", data: notice({ id: "99", at: 9999n, unread: true }) }, "acct-1");
  assert.equal(controller.snapshot().unreadCount, 0);

  controller.start();
  await controller.refreshUnread();
  assert.equal(controller.snapshot().unreadCount, 1);

  // Start loadList("unread"), then complete markAllRead() before loadList resolves.
  const staleLoad = controller.loadList("unread");
  assert.equal(listCalls, 1);
  await controller.markAllRead();
  resolveList({ items: [notice({ id: "10", at: 1000n, unread: true })], next: null });
  await staleLoad;
  assert.equal(controller.snapshot().unreadCount, 0);
  assert.deepEqual(controller.snapshot().items, []);
  assert.equal(controller.snapshot().loading, false);

  // New SSE notice arriving while loadList("all") is in flight is preserved after resolution.
  const liveLoad = controller.loadList("all");
  bus.emit({ kind: "moment_notice.committed", data: notice({ id: "20", at: 2000n, unread: true }) }, "acct-1");
  resolveList({ items: [notice({ id: "10", at: 1000n, unread: false })], next: null });
  await liveLoad;
  assert.deepEqual(
    controller.snapshot().items.map((item) => item.id),
    ["20", "10"],
  );
  assert.equal(controller.snapshot().unreadCount, 1);
});
