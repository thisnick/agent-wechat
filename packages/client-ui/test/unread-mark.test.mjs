import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { conversationUnreadCounts } from "../src/conversation-filters.ts";
import { buildChatSidebarItems } from "../src/minimized-groups.ts";
import { setLanguagePreference } from "../src/i18n.ts";
import { createRouter } from "../src/router.ts";
import { parseRoute } from "../src/routes.ts";
import { HubSession } from "../src/session.ts";
import { threadBadgeCount } from "../src/thread-preview.ts";
import { supportsThreadUnreadMark, ThreadUnread } from "../src/thread-unread.ts";

globalThis.window ??= globalThis;
const { notificationRoute } = await import("../src/desktop.ts");
const { openDesktopNotificationRoute } = await import("../src/desktop-actions.ts");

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
    thread: async () => (overrides.thread ? overrides.thread() : { ...thread }),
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
  for (const id of ["wxid_friend", "room@chatroom", "filehelper", "peer@openim", "team@im.chatroom", "user@qy_u", "group@qy_g", "bot@weclaw"]) {
    assert.equal(supportsThreadUnreadMark({ id, kind: "direct" }, "wxid_self"), true, id);
  }
  for (const thread of [
    { id: "wxid_self", kind: "direct" },
    { id: "gh_official", kind: "direct" },
    { id: "phacct_photo", kind: "direct" },
    { id: "mini@app", kind: "direct" },
    { id: "support@kefu.openim", kind: "direct" },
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

/**
 * A read chat whose Mark as unread succeeds locally but not on other devices, with single-chat
 * reads held by the test: `reads[n]` captures the chat when the read starts and answers on release.
 */
async function partialUnreadWithHeldReads(t) {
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
  const reads = [];
  let holding = false;
  let started = () => {};
  const retryFailure = { error: null };
  const { hub, unreadCalls } = hubWith(t, thread, {
    thread: () => {
      const answer = { ...thread };
      if (!holding) return answer;
      return new Promise((resolve) => {
        reads.push({ release: () => resolve(answer) });
        started();
      });
    },
    markUnread: async () => {
      if (retryFailure.error) throw retryFailure.error;
      Object.assign(thread, { markedUnread: true, badgeCount: 1, readStateVersion: "2" });
      return { threadId: "peer", markedUnread: true, readStateVersion: "2", remoteSync: "failed", serviceCode: null };
    },
  });
  await hub.activate("a");
  const controller = new ThreadUnread(hub, "a", "peer");
  t.after(() => controller.close());

  holding = true;
  const ownRead = new Promise((resolve) => {
    started = resolve;
  });
  const marking = controller.markUnread();
  await ownRead;
  return {
    hub,
    controller,
    marking,
    reads,
    unreadCalls,
    retryFailure,
    stopHolding: () => {
      holding = false;
    },
    /** The event stream reports the mark, starting a second read while the action's own is in flight. */
    markedEvent: () => hub.consume({ kind: "thread.updated", data: { threadId: "peer", markedUnread: true }, cursor: "21" }, "a"),
    readElsewhere: () => {
      Object.assign(thread, { markedUnread: false, unreadCount: 0, badgeCount: 0, readStateVersion: "3" });
      return hub.consume({ kind: "thread.read-state", data: { threadId: "peer" }, cursor: "22" }, "a");
    },
  };
}

test("the partial unread warning survives an event-stream read that overlaps the action's own read", async (t) => {
  const f = await partialUnreadWithHeldReads(t);
  const { controller } = f;
  const event = f.markedEvent();
  assert.equal(f.reads.length, 2, "the event starts a newer read before the action's own read answers");

  f.reads[0].release();
  await f.marking;
  assert.match(controller.snapshot().error, /could not notify other devices/i);
  assert.equal(controller.snapshot().unread, true, "the older read still publishes: nothing newer has");
  assert.equal(controller.snapshot().canRetry, true);

  f.reads[1].release();
  await event;
  t.after(() => setLanguagePreference("system"));
  setLanguagePreference("zh-CN");
  setLanguagePreference("en");
  assert.match(controller.snapshot().error, /could not notify other devices/i);

  f.stopHolding();
  await controller.retry();
  assert.equal(f.unreadCalls.length, 2);
  assert.match(controller.snapshot().error, /could not notify other devices/i);

  f.retryFailure.error = new NativeApiError(503, "temporarily_unavailable", "Daemon busy");
  await controller.retry();
  assert.match(controller.snapshot().error, /temporarily_unavailable/i, "a failed Retry stays visible while the chat is unread");
  assert.equal(controller.snapshot().canRetry, true);

  await f.readElsewhere();
  assert.equal(controller.snapshot().unread, false);
  assert.equal(controller.snapshot().error, "", "reading the chat later clears the warning");
  assert.equal(controller.snapshot().canRetry, false);
});

test("the partial unread warning is not left behind when the chat is read before its unread state was ever listed", async (t) => {
  const f = await partialUnreadWithHeldReads(t);
  const elsewhere = f.readElsewhere();
  assert.equal(f.reads.length, 2);

  // The newer read answers first, so the chat goes from read to read in the list.
  f.reads[1].release();
  await elsewhere;
  f.reads[0].release();
  await f.marking;
  assert.equal(f.controller.snapshot().unread, false, "the older unread answer must not overwrite the newer one");
  assert.equal(f.controller.snapshot().error, "");
  assert.equal(f.controller.snapshot().canRetry, false);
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

function fakeNavWindow(start = "") {
  const entries = [{ hash: start, state: null }];
  let at = 0;
  return {
    location: {
      get hash() {
        return entries[at].hash;
      },
    },
    history: {
      get state() {
        return entries[at].state;
      },
      pushState(state, _title, url) {
        entries.splice(at + 1, entries.length, { hash: url, state });
        at++;
      },
      replaceState(state, _title, url) {
        entries[at] = { hash: url, state };
      },
      back() {
        if (at > 0) at--;
      },
    },
    addEventListener() {},
    removeEventListener() {},
  };
}

test("opening a chat by click, marking it unread, signing out and signing back in keeps it unread; notification opens mark read once", async (t) => {
  const threadsByAccount = {
    a: [
      {
        id: "peer_a",
        accountId: "a",
        peerId: "peer_a",
        kind: "direct",
        displayName: "Peer A",
        history: {},
        readStateVersion: "1",
        unreadCount: 0,
        markedUnread: false,
        badgeCount: 0,
      },
    ],
    b: [
      { id: "peer_b", accountId: "b", peerId: "peer_b", kind: "direct", displayName: "Peer B", history: {}, readStateVersion: "10", ...marked },
      { id: "other_b", accountId: "b", peerId: "other_b", kind: "direct", displayName: "Other B", history: {}, readStateVersion: "20", ...marked },
    ],
  };
  const auth = { a: true, b: true };
  const marks = [];
  const page = (items) => ({ items, nextCursor: null, coverage: {}, sourceGeneration: "1", asOfEventCursor: "20" });
  const client = {
    accounts: async () => ({
      items: [
        { id: "a", authenticated: auth.a, ownUsername: "wxid_a" },
        { id: "b", authenticated: auth.b, ownUsername: "wxid_b" },
      ],
    }),
    capabilities: async () => ({ mediaKinds: [] }),
    threads: async (account) => page(threadsByAccount[account].map((item) => ({ ...item }))),
    thread: async (account, id) => ({ ...threadsByAccount[account].find((item) => item.id === id) }),
    contacts: async () => page([]),
    messages: async () => page([]),
    markRead: async (account, id, version) => {
      marks.push([account, id, version]);
      const found = threadsByAccount[account].find((item) => item.id === id);
      if (found) Object.assign(found, { markedUnread: false, unreadCount: 0, badgeCount: 0, readStateVersion: `${Number(version) + 1}` });
      return {};
    },
    markUnread: async (account, id) => {
      const found = threadsByAccount[account].find((item) => item.id === id);
      if (found) Object.assign(found, { markedUnread: true, badgeCount: 1, readStateVersion: `${Number(found.readStateVersion) + 1}` });
      return { threadId: id, markedUnread: true, readStateVersion: found?.readStateVersion ?? "2", remoteSync: "accepted", serviceCode: 0 };
    },
    async *watch(_account, _after, signal, options) {
      options?.onActivity?.();
      await new Promise((done) => (signal.aborted ? done() : signal.addEventListener("abort", done, { once: true })));
    },
  };

  const nav = createRouter(fakeNavWindow("#/hub/a/chats"));
  const hub = new HubSession(client);
  t.after(() => hub.close());
  await hub.accounts();
  await hub.activate("a");

  // 1. Open chat by click (router.push + session.select), mark it unread, sign out, and sign in again: stays unread.
  nav.push({ name: "chat", server: "hub", account: "a", thread: "peer_a" });
  await hub.select("peer_a");
  const controllerA = new ThreadUnread(hub, "a", "peer_a");
  t.after(() => controllerA.close());
  await controllerA.markUnread();
  assert.equal(threadBadgeCount(hub.snapshot().threads[0]), 1);

  // Account signs out (URL stays on #/hub/a/chats/peer_a) and then signs back in.
  auth.a = false;
  await hub.accounts();
  assert.equal(hub.snapshot().account, null, "signed-out account clears active session");
  assert.equal(hub.snapshot().signInRequired, "a");

  auth.a = true;
  await hub.accounts();
  const routeAfterSignIn = parseRoute(nav.hash());
  assert.ok(routeAfterSignIn && "thread" in routeAfterSignIn);
  await hub.activate(routeAfterSignIn.account, routeAfterSignIn.thread);
  assert.deepEqual(marks, [], "signing back in on the same chat route must keep a manual unread mark");
  assert.equal(threadBadgeCount(hub.snapshot().threads[0]), 1);

  // 2. Clicking a notification for a manually marked-unread chat in another account (account b) marks it read once open.
  const route = notificationRoute({ connectionId: "c", serverId: "hub", accountId: "b", threadId: "peer_b", messageId: "m1" });
  const stopCross = openDesktopNotificationRoute({ session: hub }, route, nav);
  t.after(stopCross);
  const parsed = parseRoute(nav.hash());
  assert.ok(parsed && "thread" in parsed);
  await hub.activate(parsed.account, parsed.thread);
  await new Promise((done) => setTimeout(done, 30));
  assert.deepEqual(marks, [["b", "peer_b", "10"]], "notification open in another account marks the chat read");
  assert.equal(threadBadgeCount(hub.snapshot().threads.find((item) => item.id === "peer_b")), 0);

  // 3. Marking peer_b unread again, then signing out and signing back in preserves the unread mark.
  Object.assign(threadsByAccount.b[0], { markedUnread: true, badgeCount: 1, readStateVersion: "12" });
  auth.b = false;
  await hub.accounts();
  auth.b = true;
  await hub.accounts();
  await hub.activate("b", "peer_b");
  await new Promise((done) => setTimeout(done, 30));
  assert.equal(marks.length, 1, "completed notification listener must never clear a later manual unread mark on sign-in");
  assert.equal(threadBadgeCount(hub.snapshot().threads.find((item) => item.id === "peer_b")), 1);

  // 4. Same-account notification for an already-selected marked-unread chat marks it read immediately.
  const stopSame = openDesktopNotificationRoute({ session: hub }, { name: "chat", server: "hub", account: "b", thread: "peer_b" }, nav);
  t.after(stopSame);
  await new Promise((done) => setTimeout(done, 30));
  assert.deepEqual(marks, [
    ["b", "peer_b", "10"],
    ["b", "peer_b", "12"],
  ]);

  // 5. Navigating away before a cross-account notification finishes cancels the pending acknowledgement.
  Object.assign(threadsByAccount.b[1], { markedUnread: true, badgeCount: 1, readStateVersion: "20" });
  await hub.activate("a");
  const stopCancelled = openDesktopNotificationRoute({ session: hub }, { name: "chat", server: "hub", account: "b", thread: "other_b" }, nav);
  t.after(stopCancelled);
  nav.push({ name: "chats", server: "hub", account: "b" });
  await hub.activate("b", "other_b");
  await new Promise((done) => setTimeout(done, 30));
  assert.equal(marks.length, 2, "navigating away cancels pending notification read acknowledgement");

  // 6. Notification targeting a thread absent from first page falling back to peer_b must NOT mark peer_b read.
  Object.assign(threadsByAccount.b[0], { markedUnread: true, badgeCount: 1, readStateVersion: "14" });
  await hub.activate("a");
  const stopFallback = openDesktopNotificationRoute({ session: hub }, { name: "chat", server: "hub", account: "b", thread: "missing_thread" }, nav);
  t.after(stopFallback);
  await hub.activate("b", "missing_thread");
  await new Promise((done) => setTimeout(done, 30));
  assert.equal(hub.snapshot().selected, "peer_b");
  assert.equal(marks.length, 2, "fallback to another thread must preserve that thread's manual unread mark");
});
