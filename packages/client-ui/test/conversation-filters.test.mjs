import test from "node:test";
import assert from "node:assert/strict";
import { conversationUnreadCounts } from "../src/conversation-filters.ts";

test("the inbox total includes system chats and older hubs can still show direct chats", () => {
  assert.deepEqual(
    conversationUnreadCounts([
      { kind: "direct", unreadCount: 5 },
      { kind: "direct", classification: { category: "system" }, unreadCount: 2 },
      { kind: "direct", classification: { category: "group" }, unreadCount: 3 },
      { kind: "group", unreadCount: null },
    ]),
    { total: 10, dm: 5, group: 3, official: 0, service: 0 },
  );
});

test("folded chats are excluded from main unread counts", () => {
  assert.deepEqual(
    conversationUnreadCounts([
      { kind: "direct", unreadCount: 2, folded: false },
      { kind: "direct", unreadCount: 4, folded: null },
      { kind: "group", unreadCount: 7, folded: true },
      { kind: "direct", unreadCount: 3, folded: true },
    ]),
    { total: 6, dm: 6, group: 0, official: 0, service: 0 },
  );
});
