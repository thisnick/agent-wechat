import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { useSeenConversation } from "../src/conversation-visibility.ts";
import { HubSession } from "../src/session.ts";
import { ensureFakeDom, mountHook } from "./fixtures/react-dom-harness.mjs";

const DAY = 24 * 60 * 60 * 1000;
const page = (items, nextCursor = null) => ({ items, nextCursor, asOfEventCursor: "20", coverage: {}, sourceGeneration: "1" });
const settled = async () => {
  for (let i = 0; i < 20; i++) await new Promise((done) => setImmediate(done));
};

/** A signed-in account whose one chat has unread messages, on a clock the test moves. */
function hubWithUnread(t, unread = 3) {
  const state = { version: "1", latest: "", unread, markedUnread: false, now: 1_000_000, marks: 0, connected: false, watch: undefined };
  const thread = () => ({
    id: "peer",
    accountId: "a",
    peerId: "peer",
    kind: "direct",
    unreadCount: state.unread,
    markedUnread: state.markedUnread,
    readStateVersion: state.version,
    lastMessage: state.latest ? { id: state.latest } : null,
    history: {},
  });
  const client = {
    threads: async () => page([thread()]),
    thread: async () => thread(),
    contacts: async () => page([]),
    capabilities: async () => ({}),
    accounts: async () => ({ items: [{ id: "a", authenticated: true }] }),
    messages: async () => page([]),
    markRead: async () => {
      state.marks++;
      state.unread = 0;
    },
    async *watch(_account, _after, signal, { onActivity }) {
      if (state.connected) onActivity();
      if (state.watch) await state.watch();
      await new Promise((done) => signal.addEventListener("abort", done, { once: true }));
    },
  };
  const hub = new HubSession(client, undefined, undefined, () => state.now);
  t.after(() => hub.close());
  return { hub, state, client };
}

test("opening an account leaves its chat unread while the chat is not on screen", async (t) => {
  const { hub, state } = hubWithUnread(t);
  hub.sight.isSeen = () => false;
  await hub.activate("a");
  assert.deepEqual([hub.snapshot().selected, state.marks, state.unread], ["peer", 0, 3]);

  // Choosing the chat is a deliberate open, so it reads it.
  await hub.select("peer");
  assert.equal(state.marks, 1);
});

for (const connected of [true, false]) {
  test(`reloading the open chat after a while ${connected ? "" : "without a connection "}clears it only when it is on screen`, async (t) => {
    const { hub, state } = hubWithUnread(t, 0);
    state.connected = connected;
    await hub.activate("a");
    await settled();
    assert.equal(hub.snapshot().connected, connected);
    state.unread = 2;
    for (const seen of [false, true]) {
      hub.sight.isSeen = () => seen;
      state.now += DAY;
      await hub.reconcile();
      assert.equal(state.marks, seen ? 1 : 0);
    }
  });
}

test("rebuilding an expired event stream leaves a chat that isn't on screen unread", async (t) => {
  const { hub, state } = hubWithUnread(t, 0);
  hub.sight.isSeen = () => false;
  let expired = false;
  state.watch = async () => {
    if (expired) return;
    expired = true;
    state.unread = 2;
    throw new NativeApiError(410, "event_cursor_expired", "event_cursor_expired");
  };
  let gaps = 0;
  hub.onEventGap(() => gaps++);
  await hub.activate("a");
  for (let i = 0; i < 300 && !gaps; i++) await new Promise((done) => setTimeout(done, 10));
  assert.deepEqual([gaps, state.marks, state.unread], [1, 0, 2]);
});

/** Mounts the hook in a page whose focus and visibility the test sets. */
async function mountPage(t, session, onScreen) {
  ensureFakeDom();
  const view = { visibilityState: "visible", focused: true };
  const listeners = new Map();
  const saved = [globalThis.addEventListener, globalThis.removeEventListener];
  globalThis.addEventListener = (type, listener) => listeners.set(type, listener);
  globalThis.removeEventListener = (type) => listeners.delete(type);
  t.after(() => {
    [globalThis.addEventListener, globalThis.removeEventListener] = saved;
  });
  Object.assign(document, {
    hasFocus: () => view.focused,
    addEventListener: globalThis.addEventListener,
    removeEventListener: globalThis.removeEventListener,
  });
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => view.visibilityState });
  const hook = await mountHook((shown) => useSeenConversation(session, shown), onScreen);
  return { hook, view, listeners };
}

test("a chat counts as seen only while its pane shows in a focused window", async (t) => {
  const { hub } = hubWithUnread(t);
  const { hook, view, listeners } = await mountPage(t, hub, true);
  assert.equal(hub.sight.isSeen(), true);
  view.focused = false;
  assert.equal(hub.sight.isSeen(), false);
  view.focused = true;
  view.visibilityState = "hidden";
  assert.equal(hub.sight.isSeen(), false);
  view.visibilityState = "visible";
  await hook.rerender(false);
  assert.equal(hub.sight.isSeen(), false);
  await hook.rerender(true);
  assert.equal(hub.sight.isSeen(), true);
  await hook.unmount();
  assert.deepEqual([hub.sight.isSeen(), listeners.has("focus"), listeners.has("visibilitychange")], [false, false, false]);
});

test("a chat left unread is read once its window gets focus or its pane shows", async (t) => {
  for (const way of ["focus", "visibilitychange", "pane"]) {
    const { hub, state } = hubWithUnread(t);
    const { hook, view, listeners } = await mountPage(t, hub, way !== "pane");
    if (way === "focus") view.focused = false;
    if (way === "visibilitychange") view.visibilityState = "hidden";
    await hub.activate("a");
    listeners.get("focus")();
    await settled();
    assert.equal(state.marks, 0, `${way}: not seen yet`);
    view.focused = true;
    view.visibilityState = "visible";
    if (way === "pane") await hook.rerender(true);
    else listeners.get(way)();
    await settled();
    assert.equal(state.marks, 1, way);

    // Only the skipped read is made up for: later arrivals wait for the user as before.
    state.unread = 1;
    await hub.refreshConversations("a");
    listeners.get("focus")();
    await settled();
    assert.equal(state.marks, 1, `${way}: once`);
    await hook.unmount();
  }
});

test("catching up doesn't reload the chat, and tries again when it fails", async (t) => {
  const { hub, state, client } = hubWithUnread(t);
  const { hook, view, listeners } = await mountPage(t, hub, true);
  view.focused = false;
  await hub.activate("a");
  const { markRead } = client;
  client.markRead = async () => {
    throw new NativeApiError(503, "unavailable", "unavailable");
  };
  client.messages = async () => assert.fail("a reload would cancel a jump and drop older pages");
  view.focused = true;
  listeners.get("focus")();
  await settled();
  assert.deepEqual([state.marks, hub.snapshot().loading], [0, false]);
  client.markRead = markRead;
  listeners.get("focus")();
  await settled();
  assert.equal(state.marks, 1);
  await hook.unmount();
});

test("a chat read on the phone meanwhile isn't cleared again later", async (t) => {
  const { hub, state } = hubWithUnread(t);
  const { hook, view, listeners } = await mountPage(t, hub, true);
  view.focused = false;
  await hub.activate("a");
  view.focused = true;
  for (const unread of [0, 2]) {
    state.unread = unread;
    await hub.refreshConversations("a");
    listeners.get("focus")();
    await settled();
  }
  assert.equal(state.marks, 0);
  await hook.unmount();
});

test("coming back to a chat marked unread by hand keeps the mark", async (t) => {
  const { hub, state } = hubWithUnread(t);
  const { hook, view, listeners } = await mountPage(t, hub, true);
  view.focused = false;
  await hub.activate("a");
  state.markedUnread = true;
  await hub.refreshConversations("a");
  view.focused = true;
  listeners.get("focus")();
  await settled();
  assert.equal(state.marks, 0);
  await hook.unmount();
});

test("a chat whose newest message hasn't loaded yet isn't read on coming back", async (t) => {
  const { hub, state } = hubWithUnread(t);
  const { hook, view, listeners } = await mountPage(t, hub, true);
  view.focused = false;
  await hub.activate("a");
  state.latest = "unseen";
  await hub.refreshConversations("a");
  view.focused = true;
  listeners.get("focus")();
  await settled();
  assert.equal(state.marks, 0);
  await hook.unmount();
});

test("catching up retries an outdated version, unless a message that isn't shown came with it", async (t) => {
  for (const arrived of [false, true]) {
    const { hub, state, client } = hubWithUnread(t);
    const { hook, view, listeners } = await mountPage(t, hub, true);
    view.focused = false;
    await hub.activate("a");
    const tried = [];
    client.markRead = async (_account, _id, version) => {
      tried.push(version);
      if (version !== state.version) throw new NativeApiError(409, "read_state_conflict", "read_state_conflict");
      state.unread = 0;
    };
    state.version = "2";
    if (arrived) state.latest = "unseen";
    view.focused = true;
    listeners.get("focus")();
    await settled();
    assert.deepEqual([tried, state.unread], arrived ? [["1"], 3] : [["1", "2"], 0]);
    await hook.unmount();
  }
});
