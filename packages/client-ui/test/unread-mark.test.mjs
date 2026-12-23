import test from "node:test";
import assert from "node:assert/strict";
import { conversationUnreadCounts } from "../src/conversation-filters.ts";
import { buildChatSidebarItems } from "../src/minimized-groups.ts";
import { HubSession } from "../src/session.ts";
import { threadBadgeCount } from "../src/thread-preview.ts";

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

function hubWith(t, thread) {
  const marks = [];
  const page = (items) => ({ items, nextCursor: null, coverage: {}, sourceGeneration: "1", asOfEventCursor: "20" });
  const hub = new HubSession({
    accounts: async () => ({ items: [{ id: "a", authenticated: true }] }),
    capabilities: async () => ({ mediaKinds: [] }),
    threads: async () => page([{ ...thread }]),
    thread: async () => ({ ...thread }),
    contacts: async () => page([]),
    messages: async () => page([]),
    markRead: async (...args) => {
      marks.push(args);
      Object.assign(thread, { markedUnread: false, badgeCount: 0, readStateVersion: "2" });
      return {};
    },
    async *watch(_account, _after, signal) {
      await new Promise((done) => (signal.aborted ? done() : signal.addEventListener("abort", done, { once: true })));
    },
  });
  t.after(() => hub.close());
  return { hub, marks };
}

test("opening a chat marked unread marks it read, though it has no unread messages", async (t) => {
  const thread = { id: "peer", accountId: "a", peerId: "peer", kind: "direct", displayName: "Peer", history: {}, readStateVersion: "1", ...marked };
  const { hub, marks } = hubWith(t, thread);
  await hub.activate("a");
  await hub.select("peer");
  assert.deepEqual(marks, [["a", "peer", "1"]]);
  assert.equal(threadBadgeCount(hub.snapshot().threads[0]), 0);
});
