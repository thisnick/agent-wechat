import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { conversationUnreadCounts } from "../src/conversation-filters.ts";
import { buildChatSidebarItems } from "../src/minimized-groups.ts";
import { HubSession } from "../src/session.ts";
import { threadBadgeCount } from "../src/thread-preview.ts";
import { supportsThreadUnreadMark, ThreadUnread } from "../src/thread-unread.ts";

const marked = { unreadCount: 0, markedUnread: true, badgeCount: 1 };

test("the badge counts a chat marked unread and falls back to the unread count of an older hub", () => {
  assert.equal(threadBadgeCount(marked), 1);
  assert.equal(threadBadgeCount({ unreadCount: 2, badgeCount: 3 }), 3);
  assert.equal(threadBadgeCount({ unreadCount: 4 }), 4);
  assert.equal(threadBadgeCount({ unreadCount: null, badgeCount: null }), 0);
  assert.equal(threadBadgeCount({ unreadCount: -1 }), 0);
});

test("a marked chat adds to the category totals and the minimized groups", () => {
  assert.deepEqual(conversationUnreadCounts([{ kind: "direct", ...marked }]), { total: 1, dm: 1, group: 0, official: 0, service: 0 });
  const folded = { id: "room@chatroom", kind: "group", folded: true, pinned: false, lastMessage: { createdAt: "1" }, ...marked };
  const [group] = buildChatSidebarItems([folded]);
  assert.equal(group.kind, "minimized");
  assert.equal(group.unreadChats, 1);
});

function hubWith(t, thread, overrides = {}) {
  const marks = [];
  const unreadCalls = [];
  let clock = 1_000_000;
  const page = (items) => ({ items, nextCursor: null, coverage: {}, sourceGeneration: "1", asOfEventCursor: "20" });
  const client = {
    accounts: async () => ({ items: [{ id: "a", authenticated: true, ownUsername: "wxid_self" }] }),
    capabilities: async () => ({ mediaKinds: [] }),
    threads: async () => page([{ ...thread }]),
    thread: async () => ({ ...thread }),
    contacts: async () => page([]),
    messages: async () => page([]),
    markRead: async (...args) => {
      marks.push(args);
      if (overrides.markRead) return overrides.markRead(...args);
      Object.assign(thread, { markedUnread: false, unreadCount: 0, badgeCount: 0, readStateVersion: "2" });
      return {};
    },
    markUnread: async (...args) => {
      unreadCalls.push(args);
      if (overrides.markUnread) return overrides.markUnread(...args);
      Object.assign(thread, { markedUnread: true, badgeCount: Math.max(1, thread.unreadCount ?? 0), readStateVersion: "3" });
      return { threadId: thread.id, markedUnread: true, readStateVersion: "3", remoteSync: "accepted", serviceCode: 0 };
    },
    async *watch(_account, _after, signal, options) {
      options?.onActivity?.();
      await new Promise((done) => (signal.aborted ? done() : signal.addEventListener("abort", done, { once: true })));
    },
  };
  const hub = new HubSession(client, undefined, undefined, () => clock);
  t.after(() => hub.close());
  return {
    hub,
    client,
    marks,
    unreadCalls,
    advance: (ms) => {
      clock += ms;
    },
  };
}

test("opening a chat marked unread marks it read, while automatic activate preserves the mark across restart", async (t) => {
  const thread = { id: "peer", accountId: "a", peerId: "peer", kind: "direct", displayName: "Peer", history: {}, readStateVersion: "1", ...marked };
  const { hub, marks } = hubWith(t, thread);
  await hub.activate("a");
  assert.deepEqual(marks, [], "automatic activation on restart must not clear a manual unread mark");
  assert.equal(threadBadgeCount(hub.snapshot().threads[0]), 1);
  await hub.select("peer");
  assert.deepEqual(marks, [["a", "peer", "1"]]);
  assert.equal(threadBadgeCount(hub.snapshot().threads[0]), 0);
});

test("marking the currently open chat unread survives expired-history reconcile and restart until opened or used", async (t) => {
  const thread = {
    id: "peer",
    accountId: "a",
    peerId: "peer",
    kind: "direct",
    displayName: "Peer",
    history: {},
    readStateVersion: "1",
    unreadCount: 0,
    markedUnread: false,
    badgeCount: 0,
  };
  const { hub, client, marks, advance } = hubWith(t, thread);
  await hub.activate("a");
  await hub.select("peer");
  assert.equal(hub.snapshot().selected, "peer");
  assert.deepEqual(marks, []);

  const controller = new ThreadUnread(hub, "a", "peer");
  t.after(() => controller.close());
  await controller.markUnread();
  assert.equal(hub.snapshot().selected, "peer", "marking open chat unread leaves it open");
  assert.equal(controller.snapshot().unread, true);
  assert.equal(threadBadgeCount(hub.snapshot().threads[0]), 1);

  // Returning after 5+ minutes triggers reconcile() on expired history; the unread mark must remain.
  advance(6 * 60 * 1000);
  await hub.reconcile();
  assert.deepEqual(marks, [], "reconcile with expired history must not clear a manual unread mark");
  assert.equal(threadBadgeCount(hub.snapshot().threads[0]), 1);
  assert.equal(controller.snapshot().unread, true);

  // Restarting the app with a fresh HubSession and saved view still preserves the unread mark.
  const restarted = new HubSession(client);
  t.after(() => restarted.close());
  await restarted.activate("a", "peer");
  assert.deepEqual(marks, [], "activate after restart must not clear a manual unread mark");
  assert.equal(restarted.snapshot().selected, "peer");
  assert.equal(threadBadgeCount(restarted.snapshot().threads[0]), 1);

  // Interacting with the open chat (or explicitly selecting it again) clears the mark.
  await restarted.readOnInteraction("a", "peer");
  assert.deepEqual(marks, [["a", "peer", "3"]]);
});

test("supportsThreadUnreadMark matches backend rules for ordinary, group, WeCom, enterprise, and excluded chats", () => {
  for (const id of ["wxid_friend", "room@chatroom", "filehelper", "peer@openim", "team@im.chatroom", "user@qy_u", "group@qy_g"]) {
    assert.equal(supportsThreadUnreadMark({ id, kind: "direct" }, "wxid_self"), true, id);
  }
  for (const thread of [
    { id: "wxid_self", kind: "direct" },
    { id: "gh_official", kind: "direct" },
    { id: "phacct_photo", kind: "direct" },
    { id: "mini@app", kind: "direct" },
    { id: "support@kefu.openim", kind: "direct" },
    { id: "bot@weclaw", kind: "direct" },
    { id: "brandsessionholder", kind: "system" },
    { id: "@placeholder_foldgroup", kind: "system" },
    { id: "notifymessage", kind: "system" },
    {
      id: "biz_peer",
      kind: "direct",
      classification: { category: "business", namespace: "wechat", businessKind: "official_account", businessType: 0, openIm: null },
    },
    {
      id: "cs_peer",
      kind: "direct",
      classification: { category: "openim_customer_service", namespace: "openim_customer_service", businessKind: null, businessType: null, openIm: null },
    },
  ]) {
    assert.equal(supportsThreadUnreadMark(thread, "wxid_self"), false, thread.id);
  }
});

test("ThreadUnread marks unread, surfaces partial remote-sync failure with retry, and toggles to mark read", async (t) => {
  const thread = {
    id: "peer",
    accountId: "a",
    peerId: "peer",
    kind: "direct",
    displayName: "Peer",
    history: {},
    readStateVersion: "1",
    unreadCount: 0,
    markedUnread: false,
    badgeCount: 0,
  };
  let remoteSync = "failed";
  const { hub, marks, unreadCalls } = hubWith(t, thread, {
    markUnread: async () => {
      Object.assign(thread, { markedUnread: true, badgeCount: 1, readStateVersion: "2" });
      return { threadId: "peer", markedUnread: true, readStateVersion: "2", remoteSync, serviceCode: null };
    },
  });
  await hub.activate("a");
  marks.length = 0;
  const controller = new ThreadUnread(hub, "a", "peer");
  t.after(() => controller.close());

  assert.equal(controller.snapshot().unread, false);
  assert.equal(controller.snapshot().supported, true);

  await controller.markUnread();
  assert.equal(unreadCalls.length, 1);
  assert.equal(controller.snapshot().unread, true);
  assert.match(controller.snapshot().error, /could not notify other devices/i);
  assert.equal(controller.snapshot().canRetry, true);

  // Retrying repeats the idempotent PUT /unread-mark and clears the error once accepted.
  remoteSync = "accepted";
  await controller.retry();
  assert.equal(unreadCalls.length, 2);
  assert.equal(controller.snapshot().error, "");
  assert.equal(controller.snapshot().unread, true);

  // Toggling on an unread chat calls markRead and clears the badge.
  await controller.toggle();
  assert.equal(marks.length, 1);
  assert.equal(controller.snapshot().unread, false);
  assert.equal(controller.snapshot().error, "");
});

test("ThreadUnread disables itself cleanly on 403 permission refused", async (t) => {
  const thread = {
    id: "peer",
    accountId: "a",
    peerId: "peer",
    kind: "direct",
    displayName: "Peer",
    history: {},
    readStateVersion: "1",
    unreadCount: 0,
    markedUnread: false,
    badgeCount: 0,
  };
  const { hub } = hubWith(t, thread, {
    markUnread: async () => {
      throw new NativeApiError(403, "forbidden");
    },
  });
  await hub.activate("a");
  const controller = new ThreadUnread(hub, "a", "peer");
  t.after(() => controller.close());

  await controller.markUnread();
  assert.equal(controller.snapshot().permissionDenied, true);
  assert.equal(controller.snapshot().disabled, true);
  assert.equal(controller.snapshot().canRetry, false);
  assert.match(controller.snapshot().error, /read state/i);
});

test("ThreadUnread preserves transient markUnread errors for retry and clears partial remote warnings once read", async (t) => {
  const thread = {
    id: "peer",
    accountId: "a",
    peerId: "peer",
    kind: "direct",
    displayName: "Peer",
    history: {},
    readStateVersion: "1",
    unreadCount: 0,
    markedUnread: false,
    badgeCount: 0,
  };
  let fail = true;
  const { hub, unreadCalls } = hubWith(t, thread, {
    markUnread: async () => {
      if (fail) throw new NativeApiError(503, "temporarily_unavailable", "Daemon busy");
      Object.assign(thread, { markedUnread: true, badgeCount: 1, readStateVersion: "2" });
      return { threadId: "peer", markedUnread: true, readStateVersion: "2", remoteSync: "failed", serviceCode: null };
    },
  });
  await hub.activate("a");
  const controller = new ThreadUnread(hub, "a", "peer");
  t.after(() => controller.close());

  await controller.markUnread();
  assert.equal(controller.snapshot().unread, false);
  assert.equal(controller.snapshot().canRetry, true);
  assert.match(controller.snapshot().error, /temporarily_unavailable/i);

  fail = false;
  await controller.retry();
  assert.equal(unreadCalls.length, 2);
  assert.equal(controller.snapshot().unread, true);
  assert.match(controller.snapshot().error, /could not notify other devices/i);

  // Opening the chat marks it read and clears the stale remote-sync warning.
  await hub.select("peer");
  assert.equal(controller.snapshot().unread, false);
  assert.equal(controller.snapshot().error, "");
});

test("ThreadUnread distinguishes empty-thread markRead failure (projection: null) from partial remote failure and rejected markUnread", async (t) => {
  const thread = {
    id: "peer",
    accountId: "a",
    peerId: "peer",
    kind: "direct",
    displayName: "Peer",
    history: {},
    readStateVersion: "1",
    unreadCount: 0,
    markedUnread: true,
    badgeCount: 1,
  };
  let readMode = "empty_failed";
  const unreadMode = "rejected";
  const { hub, marks } = hubWith(t, thread, {
    markRead: async () => {
      if (readMode === "empty_failed") {
        // Empty marked-unread thread: local projection stays null and badge stays unread.
        return { projection: null, phoneNotification: { state: "needs_review", retryable: true } };
      }
      Object.assign(thread, { markedUnread: false, unreadCount: 0, badgeCount: 0, readStateVersion: "2" });
      return { projection: { readStateVersion: "2" }, phoneNotification: { state: "needs_review", retryable: false } };
    },
    markUnread: async () => {
      Object.assign(thread, { markedUnread: true, badgeCount: 1, readStateVersion: "3" });
      return { threadId: "peer", markedUnread: true, readStateVersion: "3", remoteSync: unreadMode, serviceCode: -1 };
    },
  });
  await hub.activate("a");
  marks.length = 0;
  const controller = new ThreadUnread(hub, "a", "peer");
  t.after(() => controller.close());

  await controller.markRead();
  assert.equal(marks.length, 1);
  assert.equal(controller.snapshot().unread, true);
  assert.match(controller.snapshot().error, /could not mark this chat as read/i);
  assert.equal(controller.snapshot().canRetry, true);

  // Retry succeeds locally with non-retryable phone notification warning.
  readMode = "partial_remote";
  await controller.retry();
  assert.equal(marks.length, 2);
  assert.equal(controller.snapshot().unread, false);
  assert.match(controller.snapshot().error, /Marked read here, but could not notify other devices/i);
  assert.equal(controller.snapshot().canRetry, false);

  // Rejected remoteSync on markUnread shows warning without retry.
  await controller.markUnread();
  assert.equal(controller.snapshot().unread, true);
  assert.match(controller.snapshot().error, /could not notify other devices/i);
  assert.equal(controller.snapshot().canRetry, false);
});

test("ThreadUnread clears a retryable failed Mark as read banner once the chat is read elsewhere while preserving non-retryable warnings", async (t) => {
  const thread = {
    id: "peer",
    accountId: "a",
    peerId: "peer",
    kind: "direct",
    displayName: "Peer",
    history: {},
    readStateVersion: "1",
    unreadCount: 0,
    markedUnread: true,
    badgeCount: 1,
  };
  let mode = "fail";
  const { hub } = hubWith(t, thread, {
    markRead: async () => {
      if (mode === "fail") throw new NativeApiError(503, "temporarily_unavailable", "Daemon busy");
      Object.assign(thread, { markedUnread: false, unreadCount: 0, badgeCount: 0, readStateVersion: "2" });
      if (mode === "partial") return { projection: { readStateVersion: "2" }, phoneNotification: { state: "needs_review", retryable: false } };
      return {};
    },
  });
  await hub.activate("a");
  const controller = new ThreadUnread(hub, "a", "peer");
  t.after(() => controller.close());

  await controller.markRead();
  assert.equal(controller.snapshot().canRetry, true);
  assert.match(controller.snapshot().error, /temporarily_unavailable/i);

  // Reading the chat directly clears the stale retryable Mark-as-read error.
  mode = "ok";
  await hub.select("peer");
  assert.equal(controller.snapshot().unread, false);
  assert.equal(controller.snapshot().error, "");
  assert.equal(controller.snapshot().canRetry, false);

  // Non-retryable "Marked read here, but could not notify other devices" stays visible with badge 0.
  await controller.markUnread();
  mode = "partial";
  await controller.markRead();
  assert.equal(controller.snapshot().unread, false);
  assert.equal(controller.snapshot().canRetry, false);
  assert.match(controller.snapshot().error, /Marked read here, but could not notify other devices/i);
  await hub.refreshConversations("a");
  assert.match(controller.snapshot().error, /Marked read here, but could not notify other devices/i);
});
