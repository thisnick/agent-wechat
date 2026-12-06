import test from "node:test";
import assert from "node:assert/strict";
import { conversationName, messageSummary, threadPreview, orderThreads } from "../src/thread-preview.ts";

test("unnamed group titles use up to three known members besides the signed-in user", () => {
  const id = "12345678@chatroom";
  const members = [
    { id: "self", displayName: "Alex" },
    { id: "unknown", displayName: "unknown" },
    { id: "a", displayName: "Alice" },
    { id: "b", displayName: "Bob" },
    { id: "c", displayName: "Carol" },
    { id: "d", displayName: "Daniel" },
  ];
  assert.equal(conversationName(id, id, members, "self"), "Group chat · Alice, Bob, Carol");
  assert.equal(conversationName(id, "Book club", members, "self"), "Book club");
  assert.equal(conversationName(id, null, members.slice(0, 2), "self"), "Group chat · …5678");
  assert.equal(conversationName("filehelper", null), "File Transfer");
});

test("thread previews distinguish incoming, own, group and system messages", () => {
  const message = {
    type: 1,
    text: "See you\n  tomorrow",
    direction: "incoming",
    senderName: "Mei Chen",
  };
  const thread = { id: "mei", kind: "direct", lastMessage: message };
  assert.equal(threadPreview(thread), "See you tomorrow");
  assert.equal(
    threadPreview({
      ...thread,
      lastMessage: { ...message, direction: "outgoing" },
    }),
    "You: See you tomorrow",
  );
  assert.equal(threadPreview({ ...thread, kind: "group" }), "Mei Chen: See you tomorrow");
  assert.equal(
    threadPreview({
      ...thread,
      kind: "group",
      lastMessage: { ...message, type: 47, text: "Sticker" },
    }),
    "Mei Chen: Sticker",
  );
  assert.equal(
    threadPreview({
      ...thread,
      kind: "group",
      lastMessage: { ...message, type: 10000, text: "Message recalled" },
    }),
    "Message recalled",
  );
});

test("missing history and missing member names have honest fallbacks", () => {
  assert.equal(threadPreview({ lastMessage: null }), "No messages yet");
  assert.equal(threadPreview({}), "Preview unavailable");
  assert.equal(
    threadPreview({
      id: "room@chatroom",
      lastMessage: { type: 1, text: "Hi", senderName: null },
    }),
    "Member: Hi",
  );
});

test("reply and thread excerpts for stickers and location pins never expose transport XML", () => {
  const raw = "<msg>transport metadata</msg>";
  for (const message of [{ type: 47 }, { type: 49, appMessageType: 8 }]) assert.equal(messageSummary({ ...message, body: raw }, "Peer").text, "Sticker");
  for (const [location, expected] of [
    [{ name: "Park", address: "Main Street" }, "Park"],
    [{ name: null, address: "Main Street" }, "Main Street"],
    [{ name: null, address: null }, "Location"],
  ]) {
    assert.equal(messageSummary({ type: 48, body: raw, location }, "Peer").text, expected);
  }
  assert.equal(messageSummary({ type: 48, body: raw }, "Peer").text, "Location");
  assert.equal(messageSummary({ type: 42, body: raw }, "Peer").text, "Shared contact");
  assert.equal(
    messageSummary(
      {
        type: 66,
        body: "[Shared contact]\nChen",
        summary: { kind: "contact_card", cardKind: "wecom", nickname: "Chen" },
      },
      "Peer",
    ).text,
    "[WeCom contact card] Chen",
  );
  assert.equal(
    threadPreview({
      id: "peer",
      kind: "direct",
      lastMessage: {
        id: "t1",
        type: 49,
        direction: "incoming",
        text: "Transfer",
        summary: { kind: "transfer", status: "pending", amountText: "¥0.01", isGroup: false },
      },
    }),
    "[Transfer] ¥0.01 · Pending confirmation",
  );
  assert.equal(
    threadPreview({
      id: "peer",
      kind: "direct",
      lastMessage: {
        id: "c1",
        type: 50,
        direction: "incoming",
        text: "Video call",
        summary: { kind: "call", media: "video", outcome: "connected", durationSeconds: 95 },
      },
    }),
    "[Video call]",
  );
  assert.equal(messageSummary({ type: 49, appMessageType: 19, body: null }, "Peer").text, "Forwarded messages");
  assert.equal(
    messageSummary({ type: 49, appMessageType: 19, body: "[Forwarded messages]\nShared summary" }, "Peer").text,
    "[Forwarded messages] Shared summary",
  );
});

test("system-notice previews keep supplied wording without a transport-peer author", () => {
  const message = { id: "system", type: 10000, senderId: "peer", direction: "incoming", body: "Location sharing has ended." };
  const lastMessage = messageSummary(message, "Peer name");
  assert.equal(lastMessage.text, message.body);
  assert.equal(lastMessage.senderId, null);
  assert.equal(lastMessage.senderName, null);
  assert.equal(lastMessage.direction, null);
  assert.equal(threadPreview({ id: "example@chatroom", kind: "group", lastMessage }), message.body);
});

test("pat previews show the sentence with no sender prefix in groups or for our own pat", () => {
  // The preview shows the stored sentence; the template isn't read here.
  const summary = { kind: "pat", fromId: "wxid_mei", pattedId: "self", targetsSelf: true, template: "template" };
  const incoming = { type: 49, text: '"Mei" tickled me', direction: "incoming", senderName: "Mei Chen", summary };
  assert.equal(threadPreview({ id: "room@chatroom", kind: "group", lastMessage: incoming }), '"Mei" tickled me');
  const own = {
    type: 49,
    text: "I tickled Mei",
    direction: "outgoing",
    senderName: null,
    summary: { ...summary, fromId: "self", pattedId: "wxid_mei", targetsSelf: false },
  };
  assert.equal(threadPreview({ id: "wxid_mei", kind: "direct", lastMessage: own }), "I tickled Mei");
});

test("recalled thread previews show the replacement notice without an inferred sender prefix", () => {
  assert.equal(messageSummary({ type: 49, appMessageType: 8 }, "Bot").text, "Sticker");
  for (const direction of ["incoming", "outgoing", null]) {
    const message = {
      id: "recalled",
      type: 10000,
      direction,
      senderId: direction === "outgoing" ? "self" : "bot",
      body: "Original text must stay hidden",
      recall: { replacementText: "Nick Bot recalled\n a message" },
    };
    const lastMessage = messageSummary(message, "Bot");
    assert.equal(lastMessage.text, "Nick Bot recalled a message");
    assert.equal(lastMessage.direction, direction);
    assert.equal(threadPreview({ id: "room@chatroom", kind: "group", lastMessage }), "Nick Bot recalled a message");
    assert.equal(messageSummary({ ...message, recall: {} }, "Bot").text, "Message recalled");
  }
});

test("chat order preserves server ranking even when activity times disagree", () => {
  const thread = (id, time, direction = "incoming") => ({
    id,
    lastMessage: { id: `message-${id}`, createdAt: time, direction },
  });
  const threads = [thread("old", "10"), thread("new", "30", "outgoing"), thread("middle", "1970-01-01T00:00:20Z")];
  assert.deepEqual(
    orderThreads(threads).map((t) => t.id),
    ["old", "new", "middle"],
  );
  assert.deepEqual(
    threads.map((t) => t.id),
    ["old", "new", "middle"],
  );
  assert.deepEqual(
    orderThreads([
      {
        ...threads[0],
        lastMessage: { ...threads[0].lastMessage, createdAt: "40" },
      },
      ...threads.slice(1),
    ]).map((t) => t.id),
    ["old", "new", "middle"],
  );
});

test("equal and unknown activity times keep their existing relative order", () => {
  const threads = [
    { id: "missing" },
    { id: "first", lastMessage: { createdAt: "10" } },
    { id: "invalid", lastMessage: { createdAt: "invalid" } },
    { id: "second", lastMessage: { createdAt: "10" } },
    { id: "empty", lastMessage: null },
  ];
  assert.deepEqual(
    orderThreads(threads).map((t) => t.id),
    ["missing", "first", "invalid", "second", "empty"],
  );
});

test("old pinned conversations stay above newer unpinned chats in server order", () => {
  const rows = [
    { id: "pin-second", pinned: true, lastMessage: { createdAt: "2" } },
    { id: "pin-first", pinned: true, lastMessage: { createdAt: "1" } },
    { id: "new", pinned: false, lastMessage: { createdAt: "900" } },
    { id: "unknown", pinned: null, lastMessage: { createdAt: "999" } },
  ];
  assert.deepEqual(orderThreads(rows), rows);
  assert.notEqual(orderThreads(rows), rows);
});

test("Channels cards preview as a Channels video with the post description", () => {
  const card = {
    type: 49,
    appMessageType: 51,
    body: "[Channels video] Publisher: Post (1:36)",
    link: { title: null, description: "Post", url: null, sourceName: "Publisher", durationSeconds: 96 },
  };
  assert.equal(messageSummary(card, "Peer").text, "Channels video: Post");
  assert.equal(messageSummary({ ...card, link: { ...card.link, description: null } }, "Peer").text, "Channels video");
  const article = { type: 49, appMessageType: 5, body: "[Link] Title", link: { title: "Title", description: null, url: null, sourceName: null } };
  assert.equal(messageSummary(article, "Peer").text, "Title");
});
