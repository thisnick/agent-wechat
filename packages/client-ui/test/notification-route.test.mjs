import test from "node:test";
import assert from "node:assert/strict";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { createRouter } from "../src/router.ts";
import { formatRoute, parseRoute } from "../src/routes.ts";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";

ensureFakeDom();
const { notificationRoute } = await import("../src/desktop.ts");
const { classifyDesktopNotification, useDesktopActions } = await import("../src/desktop-actions.ts");

function makeFakeWindow(initialHash = "") {
  const listeners = new Map();
  let currentHash = initialHash;
  let currentState = null;
  const win = {
    location: {
      get hash() {
        return currentHash;
      },
      set hash(v) {
        currentHash = v;
      },
    },
    history: {
      get state() {
        return currentState;
      },
      pushState(state, _title, url) {
        currentState = state;
        currentHash = String(url);
      },
      replaceState(state, _title, url) {
        currentState = state;
        currentHash = String(url);
      },
      back() {},
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
  };
  return win;
}

function makeFakeConnection(initialSnap) {
  let snap = {
    account: null,
    selected: null,
    loading: false,
    opening: false,
    accounts: [
      { id: "acct-1", authenticated: true },
      { id: "acct-2", authenticated: true },
    ],
    ...initialSnap,
  };
  const listeners = new Set();
  const readCalls = [];
  const callControllers = new Map();
  return {
    serverId: "hub-1",
    desktopId: "conn-1",
    readCalls,
    setSnapshot(patch) {
      snap = { ...snap, ...patch };
      for (const fn of [...listeners]) fn();
    },
    session: {
      snapshot: () => snap,
      subscribe(fn) {
        listeners.add(fn);
        return () => listeners.delete(fn);
      },
      async readOnInteraction(account, thread) {
        readCalls.push({ account, thread });
      },
    },
    calls(accountId) {
      if (!callControllers.has(accountId)) {
        callControllers.set(accountId, {
          start() {},
          snapshot: () => ({ status: "ready", currentCall: null, currentOffer: null, actionPending: false }),
          subscribe: () => () => {},
          async answerOffer() {},
        });
      }
      return callControllers.get(accountId);
    },
  };
}

test("a notification opens its message when known, else its conversation", () => {
  const target = { connectionId: "c", serverId: "hub-1", accountId: "account-1", threadId: "123@chatroom" };
  assert.equal(formatRoute(notificationRoute(target)), "#/hub-1/account-1/chats/123%40chatroom");
  assert.equal(formatRoute(notificationRoute({ ...target, messageId: "msg_5" })), "#/hub-1/account-1/chats/123%40chatroom/message/msg_5");
});

test("a notification target from an older app version still opens its conversation", () => {
  const target = { connectionId: "c", serverId: "hub-1", accountId: "a", threadId: "wxid_peer" };
  assert.deepEqual(notificationRoute(target), { name: "chat", server: "hub-1", account: "a", thread: "wxid_peer" });
});

test("classifyDesktopNotification distinguishes regular alerts, reminders with local messageId, and reminders without messageId", () => {
  const base = { connectionId: "conn-1", serverId: "hub-1", accountId: "acct-1", threadId: "wxid_alice" };

  const regular = classifyDesktopNotification({ ...base, messageId: "m-1" }, 1);
  assert.deepEqual(regular, {
    route: { name: "message", server: "hub-1", account: "acct-1", thread: "wxid_alice", message: "m-1" },
    reminderMessageHash: null,
    pendingReminderJump: null,
  });

  const reminderWithId = classifyDesktopNotification({ ...base, messageId: "m-42", reminderServerId: "9007199254740993" }, 2);
  assert.deepEqual(reminderWithId, {
    route: { name: "message", server: "hub-1", account: "acct-1", thread: "wxid_alice", message: "m-42" },
    reminderMessageHash: "#/hub-1/acct-1/chats/wxid_alice/message/m-42",
    pendingReminderJump: null,
  });

  const reminderWithoutId = classifyDesktopNotification({ ...base, reminderServerId: "9007199254740993" }, 3);
  assert.deepEqual(reminderWithoutId, {
    route: { name: "chat", server: "hub-1", account: "acct-1", thread: "wxid_alice" },
    reminderMessageHash: null,
    pendingReminderJump: {
      id: 3,
      accountId: "acct-1",
      threadId: "wxid_alice",
      serverId: "9007199254740993",
    },
  });
});

function DesktopActionsHarness({ connection, route, runtime, onState }) {
  onState(useDesktopActions(connection, route, runtime));
  return null;
}

test("useDesktopActions handles tray/cold-launch, cross-account switch, already-open chat/message, and route-leave cleanup", async () => {
  const doc = ensureFakeDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const nav = createRouter(makeFakeWindow("#/hub-1/accounts"));
  const connection = makeFakeConnection({ account: null, selected: null });
  let deliverMessage = null;
  let deliverCall = null;
  let latestState = null;

  const subscribeMessages = (_conn, open) => {
    deliverMessage = open;
    return () => {
      deliverMessage = null;
    };
  };
  const subscribeCalls = (_conn, onAction) => {
    deliverCall = onAction;
    return () => {
      deliverCall = null;
    };
  };
  const runtime = {
    enabled: true,
    nav,
    subscribeMessages,
    subscribeCalls,
  };
  const onState = (state) => {
    latestState = state;
  };

  const renderAtCurrentRoute = () => {
    const route = parseRoute(nav.hash()) ?? { name: "accounts", server: "hub-1" };
    root.render(createElement(DesktopActionsHarness, { connection, route, runtime, onState }));
  };
  const syncRender = async () => {
    await act(async () => {
      renderAtCurrentRoute();
    });
  };
  const unsubNav = nav.subscribe(() => {
    renderAtCurrentRoute();
  });

  try {
    await syncRender();
    assert.ok(deliverMessage);
    assert.ok(deliverCall);

    // 1) Closed to tray / cold launch from accounts screen: due reminder with local messageId opens target message and keeps reminderMessageHash.
    const targetWithId = {
      connectionId: "conn-1",
      serverId: "hub-1",
      accountId: "acct-1",
      threadId: "wxid_alice",
      messageId: "m-42",
      reminderServerId: "9007199254740993",
    };
    await act(async () => {
      deliverMessage(notificationRoute(targetWithId), targetWithId);
    });
    assert.equal(nav.hash(), "#/hub-1/acct-1/chats/wxid_alice/message/m-42");
    assert.equal(latestState.attempt, 1);
    assert.equal(latestState.reminderMessageHash, "#/hub-1/acct-1/chats/wxid_alice/message/m-42");
    assert.equal(latestState.pendingReminderJump, null);

    // 2) Chat already open at the exact same message route: clicking the reminder again bumps attempt so RouteMessage re-reveals.
    await act(async () => {
      deliverMessage(notificationRoute(targetWithId), targetWithId);
    });
    assert.equal(nav.hash(), "#/hub-1/acct-1/chats/wxid_alice/message/m-42");
    assert.equal(latestState.attempt, 2);
    assert.equal(latestState.reminderMessageHash, "#/hub-1/acct-1/chats/wxid_alice/message/m-42");

    // 3) Different account selected (acct-2 open): clicking a due reminder without local messageId for acct-1 switches route,
    //    queues pendingReminderJump across activation, and acknowledges unread once acct-1 opens the target thread.
    connection.setSnapshot({ account: "acct-2", selected: "wxid_bob", loading: false, opening: false });
    await act(async () => {
      nav.push({ name: "chat", server: "hub-1", account: "acct-2", thread: "wxid_bob" });
    });
    assert.equal(latestState.reminderMessageHash, null, "leaving the reminder message route clears reminderMessageHash");

    const targetWithoutId = {
      connectionId: "conn-1",
      serverId: "hub-1",
      accountId: "acct-1",
      threadId: "wxid_alice",
      reminderServerId: "18446744073709551615",
    };
    await act(async () => {
      deliverMessage(notificationRoute(targetWithoutId), targetWithoutId);
    });
    assert.equal(nav.hash(), "#/hub-1/acct-1/chats/wxid_alice");
    assert.deepEqual(latestState.pendingReminderJump, {
      id: 3,
      accountId: "acct-1",
      threadId: "wxid_alice",
      serverId: "18446744073709551615",
    });
    assert.equal(connection.readCalls.length, 0, "must wait until acct-1 finishes activating");

    // Account finishes activating and opens wxid_alice.
    await act(async () => {
      connection.setSnapshot({ account: "acct-1", selected: "wxid_alice", loading: false, opening: false });
    });
    assert.deepEqual(connection.readCalls, [{ account: "acct-1", thread: "wxid_alice" }]);
    assert.equal(latestState.pendingReminderJump?.id, 3, "pendingReminderJump stays queued until consumed by Chats");

    // Consuming clears pendingReminderJump; clicking again while chat is already open queues a fresh jump ID.
    await act(async () => {
      latestState.consumePendingReminderJump(3);
    });
    assert.equal(latestState.pendingReminderJump, null);

    await act(async () => {
      deliverMessage(notificationRoute(targetWithoutId), targetWithoutId);
    });
    assert.equal(latestState.pendingReminderJump?.id, 4);

    // 4) Navigating away (e.g. to Moments) clears pendingReminderJump; call action also clears reminder metadata.
    await act(async () => {
      nav.push({ name: "moments", server: "hub-1", account: "acct-1" });
    });
    assert.equal(latestState.pendingReminderJump, null);

    await act(async () => {
      deliverMessage(notificationRoute(targetWithId), targetWithId);
    });
    assert.equal(latestState.reminderMessageHash, "#/hub-1/acct-1/chats/wxid_alice/message/m-42");
    await act(async () => {
      deliverCall({
        connectionId: "conn-1",
        serverId: "hub-1",
        accountId: "acct-1",
        peerId: "wxid_bob",
        callId: "call-1",
        revision: 1,
        callType: "voice",
        action: "open",
      });
    });
    assert.equal(latestState.reminderMessageHash, null);
    assert.equal(latestState.pendingReminderJump, null);
  } finally {
    unsubNav();
    await act(async () => root.unmount());
    container.parentNode?.removeChild(container);
  }
});
