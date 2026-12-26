import assert from "node:assert/strict";
import test from "node:test";
import { IDBFactory } from "fake-indexeddb";
import { BrowserCache } from "../src/browser-cache.ts";
import { applyTranscriptPatch, applyTranslationPatch, patchMessageInList } from "../src/message-patch.ts";
import { HubSession } from "../src/session.ts";

const page = (items, cursor = "20", nextCursor = null) => ({
  items,
  nextCursor,
  asOfEventCursor: cursor,
  coverage: {},
  sourceGeneration: "1",
});

const message = (id, accountId = "a", threadId = "peer", createdAt = "10", body = id) => ({
  id,
  accountId,
  threadId,
  serverId: id,
  senderId: threadId,
  direction: "incoming",
  body,
  type: 1,
  createdAt,
  mentions: { state: "none", userIds: [], self: false, all: false, source: null },
  version: "1",
  media: [],
});

function makeClient() {
  return {
    threads: async (account) =>
      page([
        { id: "peer", accountId: account, peerId: "peer", kind: "direct", displayName: "Peer", unreadCount: 0, readStateVersion: "1", history: {} },
        { id: "other", accountId: account, peerId: "other", kind: "direct", displayName: "Other", unreadCount: 0, readStateVersion: "1", history: {} },
      ]),
    thread: async (account, id) => ({
      id,
      accountId: account,
      peerId: id,
      kind: "direct",
      displayName: id,
      unreadCount: 0,
      readStateVersion: "1",
      history: {},
    }),
    contacts: async () => page([]),
    capabilities: async () => ({ mediaKinds: [] }),
    accounts: async () => ({ items: [{ id: "a", authenticated: true }] }),
    messages: async (_account, thread) => page(thread === "peer" ? [message("m1", "a", "peer", "40", "你好")] : [message("m2", "a", "other", "50", "早安")]),
    async *watch(_account, _after, signal) {
      await new Promise((done) => {
        if (signal.aborted) done();
        else signal.addEventListener("abort", done, { once: true });
      });
    },
  };
}

test("patchMessageInList updates only the matching account+messageId and returns null when unchanged", () => {
  const items = [message("m1", "a", "peer"), message("m2", "b", "peer")];
  assert.equal(
    patchMessageInList(items, "a", "m2", (msg) => ({ ...msg, body: "wrong" })),
    null,
  );
  const patched = patchMessageInList(items, "a", "m1", (msg) => applyTranslationPatch(msg, { provider: "wechat", text: "Hi", to: "en" }));
  assert.ok(patched);
  assert.equal(patched[0].translation?.text, "Hi");
  assert.equal(patched[1], items[1]);
});

test("HubSession.patchMessage updates open and background cached threads, persists to cache, and clears translation cleanly", async (t) => {
  const values = new Map();
  const persistent = new BrowserCache("https://hub.test", "hub-patch", {
    factory: new IDBFactory(),
    broadcast: false,
    storage: {
      getItem: (key) => values.get(key) ?? null,
      setItem: (key, value) => values.set(key, String(value)),
      removeItem: (key) => values.delete(key),
    },
  });
  t.after(() => persistent.close());
  const hub = new HubSession(makeClient(), undefined, persistent);
  t.after(() => hub.close());

  await hub.activate("a");
  await hub.select("other");
  await hub.select("peer");

  // Patch open thread message with transcript and translation.
  hub.patchMessage("a", "m1", (msg) => applyTranscriptPatch(msg, { provider: "wechat", status: "done", text: "Hi there" }));
  hub.patchMessage("a", "m1", (msg) => applyTranslationPatch(msg, { provider: "wechat", text: "Hello", to: "en" }));
  assert.equal(hub.snapshot().messages[0].transcript?.text, "Hi there");
  assert.equal(hub.snapshot().messages[0].translation?.text, "Hello");

  // Patch background cached thread message and verify persisted cache + immediate display on reopen.
  hub.patchMessage("a", "m2", (msg) => applyTranslationPatch(msg, { provider: "wechat", text: "Good morning", to: "en" }));
  await persistent.flush();
  const cachedAccount = await persistent.readAccount("a");
  const cachedOther = cachedAccount?.histories?.find(([threadId]) => threadId === "other")?.[1]?.messages?.find((item) => item.id === "m2");
  assert.equal(cachedOther?.translation?.text, "Good morning");

  // Clearing removes the translation property completely on the open thread.
  hub.patchMessage("a", "m1", (msg) => applyTranslationPatch(msg, undefined));
  assert.equal("translation" in hub.snapshot().messages[0], false);

  const reopen = hub.select("other");
  assert.equal(hub.snapshot().messages.find((item) => item.id === "m2")?.translation?.text, "Good morning");
  await reopen;
});
