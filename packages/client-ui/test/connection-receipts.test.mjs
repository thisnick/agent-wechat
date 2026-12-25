import test from "node:test";
import assert from "node:assert/strict";
import { connect } from "../src/connection.ts";
import { markSendRetrying } from "../src/pending-send-state.ts";
import { IDBFactory, IDBObjectStore } from "fake-indexeddb";

// Exercise the receipt filter used by an actual reopened connection. The
// transport is synthetic, and recovery is allowed to inspect receipts only.
test("connection reload retains combined quote and inline mention receipts", async (t) => {
  const quote = { messageId: "source", serverId: "18446744073709551615" };
  const mentions = { userIds: ["jin"], positions: [{ start: 0, end: 5, index: 0 }] };
  const pending = { key: "combined-key", text: "@Jin\u2005please check", threadId: "room@chatroom", quote, mentions, uncertain: true };
  const values = new Map([
    [
      "agentwechat-receipts:fixture-hub:a",
      JSON.stringify([
        pending,
        { ...pending, key: "bad-quote", quote: { ...quote, serverId: "0" } },
        { ...pending, key: "bad-mentions", mentions: { ...mentions, positions: [{ start: 0, end: 4, index: 0 }] } },
        { ...pending, key: "direct", threadId: "peer" },
      ]),
    ],
  ]);
  const priorStorage = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    value: { getItem: (key) => values.get(key) ?? null, setItem: (key, value) => values.set(key, value), removeItem: (key) => values.delete(key) },
  });
  t.after(() => (priorStorage ? Object.defineProperty(globalThis, "sessionStorage", priorStorage) : delete globalThis.sessionStorage));
  const calls = [];
  const page = { items: [], nextCursor: null, asOfEventCursor: "0", sourceGeneration: "1", coverage: {} };
  const transport = async (input, init) => {
    const url = new URL(input);
    calls.push([init?.method ?? "GET", url.pathname]);
    assert.ok(!init?.method || init.method === "GET", "reload never resubmits text");
    if (url.pathname === "/v1/accounts") return Response.json({ items: [{ id: "a", authenticated: true }] });
    if (url.pathname.endsWith("/capabilities")) return Response.json({});
    if (url.pathname.endsWith("/sends/by-idempotency-key"))
      return Response.json({ id: "send1", accountId: "a", destination: pending.threadId, state: "needs_review" });
    if (url.pathname.endsWith("/events/stream")) return new Response("");
    return Response.json(page);
  };
  const connection = await connect("http://127.0.0.1:6174", "synthetic-token", false, transport, { serverId: "fixture-hub" });
  t.after(() => connection.close());
  await connection.session.activate("a");
  const sends = connection.session.snapshot().sends;
  assert.equal(sends.length, 1);
  assert.deepEqual(sends[0].quote, quote);
  assert.deepEqual(sends[0].mentions, mentions);
  assert.equal(sends[0].key, pending.key);
  assert.ok(calls.every(([method]) => method === "GET"));
});

test("connection reload filters media outbox receipts by valid quote reference", async (t) => {
  const quote = { messageId: "orig-1", serverId: "18446744073709551615" };
  const validItem = { key: "media-ok", threadId: "peer", name: "photo.jpg", kind: "image", size: 120, stage: "failed", quote };
  const badQuoteItem = {
    key: "media-bad",
    threadId: "peer",
    name: "bad.jpg",
    kind: "image",
    size: 120,
    stage: "failed",
    quote: { messageId: "orig-1", serverId: "0" },
  };
  const values = new Map([["agentwechat-media:fixture-hub:a", JSON.stringify([validItem, badQuoteItem])]]);
  const priorStorage = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    value: { getItem: (key) => values.get(key) ?? null, setItem: (key, value) => values.set(key, value), removeItem: (key) => values.delete(key) },
  });
  t.after(() => (priorStorage ? Object.defineProperty(globalThis, "sessionStorage", priorStorage) : delete globalThis.sessionStorage));
  const page = { items: [], nextCursor: null, asOfEventCursor: "0", sourceGeneration: "1", coverage: {} };
  const transport = async (input) => {
    const url = new URL(input);
    if (url.pathname === "/v1/accounts") return Response.json({ items: [{ id: "a", authenticated: true }] });
    if (url.pathname.endsWith("/capabilities")) return Response.json({});
    if (url.pathname.endsWith("/events/stream")) return new Response("");
    return Response.json(page);
  };
  const connection = await connect("http://127.0.0.1:6174", "synthetic-token", false, transport, { serverId: "fixture-hub" });
  t.after(() => connection.close());
  const items = connection.mediaOutbox("a").snapshot();
  assert.equal(items.length, 1);
  assert.equal(items[0].key, "media-ok");
  assert.deepEqual(items[0].quote, quote);
});

/** A `sessionStorage` that outlives one page, as it does over a reload. */
function tabStorage(t) {
  const values = new Map();
  const prior = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    value: {
      get length() {
        return values.size;
      },
      key: (index) => [...values.keys()][index] ?? null,
      getItem: (key) => values.get(key) ?? null,
      setItem: (key, value) => values.set(key, String(value)),
      removeItem: (key) => values.delete(key),
      clear: () => values.clear(),
    },
  });
  t.after(() => (prior ? Object.defineProperty(globalThis, "sessionStorage", prior) : delete globalThis.sessionStorage));
}

/** Holds up every IndexedDB write queued after this, as a slow avatar save does. */
function blockWrites(t, cache) {
  const bytes = new Promise((resolve) => t.after(() => resolve(new ArrayBuffer(1))));
  cache.saveBlob("avatars", "a", "slow", { blob: { size: 1, type: "image/png", arrayBuffer: () => bytes }, checkedAt: 0 });
}

/** Opens pages of one browser on a hub with one unconfirmed send. */
async function unconfirmedSend(t) {
  tabStorage(t);
  const priorFactory = globalThis.indexedDB;
  globalThis.indexedDB = new IDBFactory();
  t.after(() => (globalThis.indexedDB = priorFactory));
  const page = { items: [], nextCursor: null, asOfEventCursor: "0", sourceGeneration: "1", coverage: {} };
  const transport = async (input, init) => {
    const url = new URL(input);
    assert.ok(!init?.method || init.method === "GET", "reload never resubmits text");
    if (url.pathname === "/v1/accounts") return Response.json({ items: [{ id: "a", authenticated: true }] });
    if (url.pathname.endsWith("/capabilities")) return Response.json({});
    if (url.pathname.endsWith("/sends/by-idempotency-key"))
      return Response.json({ id: "send1", accountId: "a", clientId: "ui", destination: "peer", state: "needs_review" });
    if (url.pathname.endsWith("/events/stream")) return new Response("");
    return Response.json(page);
  };
  const open = async () => {
    const connection = await connect("http://127.0.0.1:6174", "synthetic-token", false, transport, { serverId: "fixture-hub" });
    t.after(() => connection.close());
    return connection;
  };
  const seeded = await open();
  seeded.cache.writeState("a", "send:key-1", { key: "key-1", text: "Hi", threadId: "peer", uncertain: true });
  await seeded.close();

  return open;
}

const dismissals = (connection) => connection.session.snapshot().sends.map((send) => [send.key, send.dismissed]);

test("a dismissed send stays dismissed when the page reloads before IndexedDB has it", async (t) => {
  const open = await unconfirmedSend(t);
  const before = await open();
  await before.session.activate("a");
  assert.deepEqual(dismissals(before), [["key-1", undefined]]);
  blockWrites(t, before.cache);
  before.session.dismissSend("key-1");

  const after = await open();
  await after.session.activate("a");
  assert.deepEqual(dismissals(after), [["key-1", true]]);
});

test("a tab doesn't undo another tab's change to a send that it didn't change", async (t) => {
  const open = await unconfirmedSend(t);
  const first = await open();
  const second = await open();
  await first.session.activate("a");
  await second.session.activate("a");
  first.session.dismissSend("key-1");
  await first.cache.flush();
  // Publishes the second tab's own copy of the list.
  second.session.dismissSend("no-such-send");
  await second.cache.flush();

  const reloaded = await open();
  await reloaded.session.activate("a");
  assert.deepEqual(dismissals(reloaded), [["key-1", true]]);
});

test("a send that another tab removed doesn't come back from this tab's own list", async (t) => {
  const open = await unconfirmedSend(t);
  const first = await open();
  await first.session.activate("a");
  first.session.dismissSend("no-such-send");
  assert.match(sessionStorage.getItem("agentwechat-receipts:fixture-hub:a"), /key-1/);
  const other = await open();
  other.cache.writeState("a", "send:key-1", null);
  await other.cache.flush();

  const reloaded = await open();
  await reloaded.session.activate("a");
  assert.deepEqual(dismissals(reloaded), []);
});

test("a send that IndexedDB didn't take is saved with the next change", async (t) => {
  const open = await unconfirmedSend(t);
  const tab = await open();
  await tab.session.activate("a");
  await tab.cache.flush();
  const { put } = IDBObjectStore.prototype;
  t.after(() => (IDBObjectStore.prototype.put = put));
  IDBObjectStore.prototype.put = () => {
    throw new DOMException("full", "QuotaExceededError");
  };
  tab.session.dismissSend("key-1");
  await tab.cache.flush();
  IDBObjectStore.prototype.put = put;
  tab.session.dismissSend("no-such-send");
  await tab.cache.flush();

  sessionStorage.clear();
  const other = await open();
  await other.session.activate("a");
  assert.deepEqual(dismissals(other), [["key-1", true]]);
});

test("a file send that another tab removed doesn't come back from this tab's storage", async (t) => {
  const open = await unconfirmedSend(t);
  const key = "agentwechat-media:fixture-hub:a";
  sessionStorage.setItem(key, JSON.stringify([{ key: "media-1", threadId: "peer", name: "photo.jpg", kind: "image", size: 120, stage: "failed" }]));
  const other = await open();
  assert.equal(other.mediaOutbox("a").snapshot().length, 1);
  other.cache.writeState("a", key, null);
  await other.cache.flush();
  assert.equal((await open()).mediaOutbox("a").snapshot().length, 0);
});

test("a status check in one tab doesn't undo another tab's dismissal", async (t) => {
  const open = await unconfirmedSend(t);
  const first = await open();
  const second = await open();
  await first.session.activate("a");
  await second.session.activate("a");
  first.session.dismissSend("key-1");
  await first.cache.flush();
  await second.session.checkSend("key-1");
  await second.cache.flush();

  const reloaded = await open();
  await reloaded.session.activate("a");
  const [send] = reloaded.session.snapshot().sends;
  assert.equal(send.dismissed, true);
  assert.equal(send.intent.id, "send1");

  // Submitting it again is a new attempt, which has to be visible.
  second.cache.writeState(
    "a",
    "send:key-1",
    markSendRetrying([{ key: "key-1", text: "Hi", threadId: "peer", failed: true, retrySubmission: true }], "key-1")[0],
  );
  await second.cache.flush();
  assert.equal((await open()).cache.readState("a", "send:key-1").dismissed, undefined);
});
