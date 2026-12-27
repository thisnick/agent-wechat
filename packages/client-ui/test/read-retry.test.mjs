import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { HubSession } from "../src/session.ts";

const page = (items) => ({ items, nextCursor: null, asOfEventCursor: "20", coverage: {}, sourceGeneration: "1" });

/**
 * An account whose open chat has two unread messages. Its hub refuses a read at any version
 * but the current one, and `beforeRead` runs as each read reaches it.
 */
async function openChat(t, beforeRead) {
  const row = (id) => ({ id, accountId: "a", peerId: id, kind: "direct", unreadCount: 0, markedUnread: false, readStateVersion: "1", history: {} });
  const chat = { ...row("peer"), lastMessage: { id: "1" } };
  const other = { ...row("other"), lastMessage: { id: "9" } };
  const marks = [];
  const hub = new HubSession({
    accounts: async () => ({ items: [{ id: "a" }, { id: "b" }] }),
    threads: async () => page([{ ...chat }, { ...other }]),
    thread: async (_account, id) => ({ ...(id === "peer" ? chat : other) }),
    messages: async () => page([]),
    contacts: async () => page([]),
    capabilities: async () => ({}),
    markRead: async (account, id, version) => {
      marks.push([account, id, version]);
      // The other account keeps a chat that looks the same.
      if (account === "b") throw new NativeApiError(503, "unavailable", "unavailable");
      await beforeRead?.(hub, chat);
      if (version !== chat.readStateVersion) throw new NativeApiError(409, "read_state_conflict", "read_state_conflict");
      chat.unreadCount = 0;
    },
    sendText: async () => ({ id: "send", state: "queued" }),
    async *watch(_account, _cursor, signal) {
      await new Promise((done) => signal.addEventListener("abort", done, { once: true }));
    },
  });
  t.after(() => hub.close());
  await hub.activate("a");
  Object.assign(chat, { unreadCount: 2, lastMessage: { id: "2" } });
  await hub.refresh();
  return { hub, chat, marks };
}

const settled = async () => {
  for (let i = 0; i < 20; i++) await new Promise((done) => setImmediate(done));
};

for (const [action, act] of [
  ["clicking the message box", (hub) => hub.readOnInteraction("a", "peer")],
  ["starting a reply", (hub) => hub.send("On my way")],
]) {
  test(`${action} reads the chat although a change elsewhere outdated its version`, async (t) => {
    const { hub, chat, marks } = await openChat(t);
    chat.readStateVersion = "2";
    await act(hub);
    await settled();
    assert.deepEqual(marks, [
      ["a", "peer", "1"],
      ["a", "peer", "2"],
    ]);
    assert.equal(hub.snapshot().threads[0].unreadCount, 0);
  });
}

for (const [change, fields] of [
  ["another unread message", { unreadCount: 3 }],
  ["a new message, with others read on the phone", { lastMessage: { id: "3" } }],
  ["a newest message the hub can't show", { lastMessage: undefined }],
  ["an unread mark set by hand", { markedUnread: true }],
]) {
  test(`${change} keeps the chat unread after a conflict`, async (t) => {
    const { hub, chat, marks } = await openChat(t);
    Object.assign(chat, fields, { readStateVersion: "2" });
    await hub.readOnInteraction("a", "peer");
    assert.deepEqual(marks, [["a", "peer", "1"]]);
    const { threads, error } = hub.snapshot();
    assert.deepEqual([threads[0].unreadCount, error], [chat.unreadCount, null]);
  });
}

test("a chat that can't be reloaded after a conflict gets no retry", async (t) => {
  const { hub, chat, marks } = await openChat(t);
  chat.readStateVersion = "2";
  hub.client.thread = async () => {
    throw new NativeApiError(503, "unavailable", "unavailable");
  };
  await hub.readOnInteraction("a", "peer");
  assert.deepEqual([marks.length, hub.snapshot().error], [1, null]);
});

test("a chat whose newest message was never known gets no retry", async (t) => {
  const { hub, chat, marks } = await openChat(t);
  delete chat.lastMessage;
  await hub.refresh();
  chat.readStateVersion = "2";
  await hub.readOnInteraction("a", "peer");
  assert.deepEqual([marks.length, hub.snapshot().threads[0].unreadCount], [1, 2]);
});

test("only a conflict is retried", async (t) => {
  const { hub, marks } = await openChat(t, () => {
    throw new NativeApiError(503, "unavailable", "unavailable");
  });
  await hub.readOnInteraction("a", "peer");
  assert.equal(marks.length, 1);
  assert.match(hub.snapshot().error, /clear unread/);
});

test("a message listed while the retry starts stays unread", async (t) => {
  const { hub, chat, marks } = await openChat(t);
  chat.readStateVersion = "2";
  const stop = hub.subscribe(() => {
    if (hub.snapshot().threads[0].readStateVersion !== "2") return;
    stop();
    Object.assign(chat, { unreadCount: 3, readStateVersion: "3", lastMessage: { id: "3" } });
    void hub.refresh();
  });
  await hub.readOnInteraction("a", "peer");
  await settled();
  assert.deepEqual(
    marks.map(([, , version]) => version),
    ["1", "2"],
  );
  assert.equal(chat.unreadCount, 3);
});

test("a version that keeps changing gets one retry", async (t) => {
  let version = 1;
  const { hub, marks } = await openChat(t, (_hub, chat) => {
    if (version < 5) chat.readStateVersion = String(++version);
  });
  await hub.readOnInteraction("a", "peer");
  assert.deepEqual(marks, [
    ["a", "peer", "1"],
    ["a", "peer", "2"],
  ]);
  assert.deepEqual([hub.snapshot().threads[0].unreadCount, hub.snapshot().error], [2, null]);
});

for (const [target, leave] of [
  ["chat", (hub) => hub.select("other")],
  ["account", (hub) => hub.activate("b")],
]) {
  test(`leaving for another ${target} before the conflict comes back stops the retry`, async (t) => {
    let left = false;
    const { hub, marks } = await openChat(t, async (hub, chat) => {
      if (left) return;
      left = true;
      chat.readStateVersion = "2";
      await leave(hub);
    });
    await hub.readOnInteraction("a", "peer");
    assert.deepEqual(
      marks.filter(([account]) => account === "a"),
      [["a", "peer", "1"]],
    );
  });
}
