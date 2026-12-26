import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { GroupMutations, validGroupReceipt } from "../src/group-creation.ts";
import { buildChatSidebarItems, isThreadFoldSupported, minimizedThreads, threadFoldSupport } from "../src/minimized-groups.ts";
import { HubSession } from "../src/session.ts";
import { foldDisabledReasonText, ThreadFolding } from "../src/thread-folding.ts";
import { ThreadMuting, ThreadPinning } from "../src/thread-pinning.ts";

const deferred = () => {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
};

const foldOp = (extra = {}) => ({
  id: "fold-op",
  accountId: "a",
  kind: "group_mutation",
  state: "succeeded",
  result: {
    action: "fold",
    targetId: "room@chatroom",
    folded: true,
    remoteOutcome: "accepted",
    profileProjection: "complete",
  },
  ...extra,
});

const contactOp = (action, on, extra = {}) => ({
  id: `contact-${action}-op`,
  accountId: "a",
  kind: "contact_mutation",
  state: "succeeded",
  result: {
    action,
    targetId: "wecom_1@openim",
    on,
    remoteOutcome: "accepted",
    profileProjection: "complete",
  },
  ...extra,
});

async function until(fn) {
  for (let i = 0; i < 100; i++) {
    if (fn()) return;
    await new Promise((done) => setTimeout(done, 5));
  }
  assert.ok(fn());
}

function setupFold(t, overrides = {}, initial = {}) {
  let saved = initial.receipt ?? null;
  let posts = 0;
  let reads = 0;
  let lastFoldArgs = null;
  const target = initial.thread ?? "room@chatroom";
  let state = {
    account: "a",
    connected: true,
    selected: "active",
    threads: [{ id: target, kind: target.endsWith("@chatroom") ? "group" : "direct", pinned: false, muted: true, folded: false, unreadCount: 2 }],
    capabilities: { threadNotificationTargets: ["direct", "group"], threadPinningTargets: ["direct", "group"] },
    ...initial.state,
  };
  const listeners = new Set();
  const publish = (patch) => {
    state = { ...state, ...patch };
    for (const listener of listeners) listener();
  };
  const session = {
    snapshot: () => state,
    subscribe: (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    refreshConversations: async () => {
      reads++;
      if (overrides.refresh) await overrides.refresh();
      else {
        const nextFolded = lastFoldArgs ? lastFoldArgs[2] : !state.threads[0].folded;
        publish({ threads: [{ ...state.threads[0], folded: nextFolded, pinned: nextFolded ? false : state.threads[0].pinned }] });
      }
    },
  };
  const mutations = new GroupMutations(
    {
      setThreadFolded: async (...args) => {
        posts++;
        lastFoldArgs = args;
        if (overrides.submit) return overrides.submit(...args);
        return overrides.lookup ? overrides.lookup(...args) : foldOp({ result: { ...foldOp().result, targetId: target, folded: args[2] } });
      },
      setThreadPinned: async (account, thread, pinned, key) => {
        posts++;
        if (overrides.pin) return overrides.pin(account, thread, pinned, key);
        return contactOp("pin", pinned, { result: { ...contactOp("pin", pinned).result, targetId: thread } });
      },
      setThreadMuted: async (account, thread, muted, key) => {
        posts++;
        if (overrides.mute) return overrides.mute(account, thread, muted, key);
        return contactOp("mute", muted, { result: { ...contactOp("mute", muted).result, targetId: thread } });
      },
      operation: async () => (overrides.operation ? overrides.operation() : foldOp({ result: { ...foldOp().result, targetId: target } })),
    },
    "a",
    {
      read: () => saved,
      write: (value) => {
        saved = value;
      },
    },
  );
  const fold = new ThreadFolding(session, mutations, "a", target);
  t.after(() => {
    fold.close();
    mutations.close();
  });
  return {
    fold,
    mutations,
    session,
    publish,
    saved: () => saved,
    posts: () => posts,
    reads: () => reads,
    lastFoldArgs: () => lastFoldArgs,
    state: () => state,
  };
}

test("isThreadFoldSupported enforces ordinary, WeCom direct, and excluded targets", () => {
  const caps = { threadNotificationTargets: ["direct", "group"] };
  assert.equal(isThreadFoldSupported("wxid_alice", { classification: { category: "direct" } }, caps), true);
  assert.equal(isThreadFoldSupported("123@chatroom", { classification: { category: "group" } }, caps), true);
  assert.equal(isThreadFoldSupported("788130@openim", { classification: { category: "direct" } }, caps), true);
  assert.equal(isThreadFoldSupported("filehelper", { classification: { category: "direct" } }, caps), false);
  assert.equal(isThreadFoldSupported("123@im.chatroom", { classification: { category: "group" } }, caps), false);
  assert.equal(isThreadFoldSupported("weixin", { classification: { category: "system" } }, caps), false);
  assert.equal(isThreadFoldSupported("kefu@openim", { classification: { category: "openim_customer_service" } }, caps), false);
  assert.equal(isThreadFoldSupported("gh_news", { classification: { category: "business" } }, caps), false);
  assert.equal(isThreadFoldSupported("wxid_alice", {}, { threadNotificationTargets: ["group"] }), false);
  assert.equal(isThreadFoldSupported("123@chatroom", {}, { threadNotificationTargets: ["direct"] }), false);
});

test("buildChatSidebarItems keeps Minimized Groups below pinned chats at newest folded timestamp", () => {
  const thread = (id, extra = {}) => ({
    id,
    displayName: id,
    kind: id.endsWith("@chatroom") ? "group" : "direct",
    unreadCount: 0,
    pinned: false,
    folded: false,
    lastMessage: { createdAt: "100" },
    ...extra,
  });

  // No folded threads -> flat active items.
  const plain = [thread("a", { pinned: true, lastMessage: { createdAt: "50" } }), thread("b", { lastMessage: { createdAt: "200" } })];
  assert.deepEqual(
    buildChatSidebarItems(plain).map((item) => (item.kind === "thread" ? item.thread.id : "minimized")),
    ["a", "b"],
  );

  // Folded chat newer than pinned and newer than active unpinned -> sits right below pinned!
  const mixed = [
    thread("pinned-old", { pinned: true, lastMessage: { createdAt: "100" } }),
    thread("active-newest", { lastMessage: { createdAt: "500" } }),
    thread("folded-newer", { folded: true, unreadCount: 3, lastMessage: { createdAt: "400" } }),
    thread("active-older", { lastMessage: { createdAt: "200" } }),
    thread("folded-older", { folded: true, unreadCount: 1, lastMessage: { createdAt: "150" } }),
  ];
  const items = buildChatSidebarItems(mixed);
  assert.deepEqual(
    items.map((item) => (item.kind === "thread" ? item.thread.id : "minimized")),
    ["pinned-old", "active-newest", "minimized", "active-older"],
  );
  const minimized = items[2];
  assert.equal(minimized.kind, "minimized");
  assert.equal(minimized.latest.id, "folded-newer");
  assert.equal(minimized.unreadChats, 2);
  assert.equal(minimized.unreadMessages, 4);
  assert.deepEqual(
    minimizedThreads(mixed).map((item) => item.id),
    ["folded-newer", "folded-older"],
  );

  // Folded chat even newer than pinned still stays below pinned!
  const newerThanPinned = [
    thread("pinned", { pinned: true, lastMessage: { createdAt: "100" } }),
    thread("folded-hot", { folded: true, lastMessage: { createdAt: "900" } }),
    thread("active", { lastMessage: { createdAt: "300" } }),
  ];
  assert.deepEqual(
    buildChatSidebarItems(newerThanPinned).map((item) => (item.kind === "thread" ? item.thread.id : "minimized")),
    ["pinned", "minimized", "active"],
  );
});

test("folding requires mute to enable, allows unfolding when unmuted, and sends no Idempotency-Key", async (t) => {
  const f = setupFold(t, {}, { state: { threads: [{ id: "room@chatroom", kind: "group", pinned: true, muted: false, folded: false }] } });
  assert.equal(f.fold.snapshot().muteRequired, true);
  assert.equal(f.fold.snapshot().disabled, true);
  await f.fold.toggle();
  assert.equal(f.posts(), 0);

  // Once muted, toggle succeeds and calls setThreadFolded(account, threadId, true, signal) without a key.
  f.publish({ threads: [{ id: "room@chatroom", kind: "group", pinned: true, muted: true, folded: false }] });
  assert.equal(f.fold.snapshot().muteRequired, false);
  assert.equal(f.fold.snapshot().disabled, false);
  await f.fold.toggle();
  assert.equal(f.posts(), 1);
  assert.equal(f.lastFoldArgs()[0], "a");
  assert.equal(f.lastFoldArgs()[1], "room@chatroom");
  assert.equal(f.lastFoldArgs()[2], true);
  assert.ok(f.lastFoldArgs()[3] === undefined || f.lastFoldArgs()[3] instanceof AbortSignal, "no idempotency key argument");
  assert.equal(f.fold.snapshot().folded, true);
  assert.equal(f.reads(), 1);

  // Even if muted were false while folded (e.g. WeCom unmuted while folded), unfolding stays enabled!
  f.publish({ threads: [{ id: "room@chatroom", kind: "group", pinned: false, muted: false, folded: true }] });
  assert.equal(f.fold.snapshot().muteRequired, false);
  assert.equal(f.fold.snapshot().disabled, false);
  await f.fold.toggle();
  assert.equal(f.posts(), 2);
  assert.equal(f.lastFoldArgs()[2], false);
  assert.equal(f.fold.snapshot().folded, false);
});

test("409 fold_requires_mute and 403 map to safe admission rejections, not uncertain sends", async (t) => {
  const f = setupFold(t, {
    submit: () => {
      throw new NativeApiError(409, "fold_requires_mute");
    },
  });
  await f.fold.toggle();
  assert.equal(f.saved().notAdmitted, true);
  assert.equal(f.saved().admissionCode, "fold_requires_mute");
  assert.equal(f.fold.snapshot().uncertain, false);
  assert.match(f.fold.snapshot().error, /Mute this chat before minimizing/);

  const forbidden = setupFold(t, {
    submit: () => {
      throw new NativeApiError(403, "forbidden");
    },
  });
  await forbidden.fold.toggle();
  assert.equal(forbidden.fold.snapshot().disabled, true);
  assert.match(forbidden.fold.snapshot().error, /permission/);
});

test("WeCom contact_mutation receipts match pin, mute, and fold and wait for profileProjection", async (t) => {
  const pending = contactOp("fold", true, {
    result: {
      action: "fold",
      targetId: "wecom_1@openim",
      on: true,
      remoteOutcome: "accepted",
      profileProjection: "awaiting_contact_sync",
    },
  });
  const settled = contactOp("fold", true, {
    result: {
      action: "fold",
      targetId: "wecom_1@openim",
      on: true,
      remoteOutcome: "accepted",
      profileProjection: "complete",
    },
  });
  const f = setupFold(
    t,
    {
      submit: () => pending,
      operation: () => settled,
    },
    { thread: "wecom_1@openim" },
  );
  await f.fold.toggle();
  assert.equal(f.fold.snapshot().busy, true, "awaiting_contact_sync keeps operation in progress");
  assert.equal(f.fold.snapshot().folded, false);
  await f.fold.check();
  assert.equal(f.fold.snapshot().folded, true);
  assert.equal(f.fold.snapshot().busy, false);

  // Also verify pin and mute accept WeCom contact_mutation receipts!
  const pin = new ThreadPinning(f.session, f.mutations, "a", "wecom_1@openim");
  const mute = new ThreadMuting(f.session, f.mutations, "a", "wecom_1@openim");
  t.after(() => {
    pin.close();
    mute.close();
  });
  f.publish({ threads: [{ id: "wecom_1@openim", kind: "direct", pinned: false, muted: false, folded: false }] });
  const pinWork = pin.toggle();
  await pinWork;
  assert.equal(f.saved().operation.kind, "contact_mutation");
  assert.equal(f.saved().operation.result.action, "pin");

  const muteWork = mute.toggle();
  await muteWork;
  assert.equal(f.saved().operation.kind, "contact_mutation");
  assert.equal(f.saved().operation.result.action, "mute");
});

test("WeCom wecom_unpin_rejected partial failure shows calm error and reconciles once projected", async (t) => {
  const partialPending = {
    id: "wecom-partial",
    accountId: "a",
    kind: "contact_mutation",
    state: "failed",
    result: {
      action: "fold",
      targetId: "wecom_1@openim",
      on: true,
      remoteOutcome: "partial",
      partial: true,
      code: "wecom_unpin_rejected",
      unpinned: false,
      profileProjection: "awaiting_contact_sync",
    },
  };
  const partialComplete = {
    ...partialPending,
    result: { ...partialPending.result, profileProjection: "complete" },
  };
  const f = setupFold(
    t,
    {
      submit: () => partialPending,
      operation: () => partialComplete,
      refresh: () => {
        f.publish({ threads: [{ id: "wecom_1@openim", kind: "direct", pinned: true, muted: true, folded: true }] });
      },
    },
    {
      thread: "wecom_1@openim",
      state: { threads: [{ id: "wecom_1@openim", kind: "direct", pinned: true, muted: true, folded: false }] },
    },
  );
  await f.fold.toggle();
  assert.equal(f.fold.snapshot().wecomUnpinRejected, true);
  assert.equal(f.fold.snapshot().uncertain, false);
  assert.equal(f.fold.snapshot().busy, true, "keeps polling while profileProjection is awaiting_contact_sync");
  assert.match(f.fold.snapshot().error, /couldn’t unpin on WeCom/);
  await f.fold.check();
  assert.equal(f.fold.snapshot().busy, false);
  assert.equal(f.fold.snapshot().folded, true);
  assert.equal(f.fold.snapshot().pinned, true);
  assert.equal(f.fold.snapshot().wecomUnpinRejected, true);
});

test("unknown mute state disables Minimize without showing muteRequired", (t) => {
  const f = setupFold(t, {}, { state: { threads: [{ id: "room@chatroom", kind: "group", muted: null, folded: false }] } });
  assert.equal(f.fold.snapshot().muteRequired, false);
  assert.equal(f.fold.snapshot().disabled, true);
});

test("unknown fold state stays disabled until refreshed, and retryable failures stay retryable", async (t) => {
  const unknown = setupFold(t, {}, { state: { threads: [{ id: "room@chatroom", kind: "group", muted: true, folded: null }] } });
  assert.equal(unknown.fold.snapshot().folded, null);
  assert.equal(unknown.fold.snapshot().disabled, true);
  await unknown.fold.toggle();
  assert.equal(unknown.posts(), 0);
  await unknown.fold.check();
  assert.equal(unknown.fold.snapshot().folded, true);

  let attempts = 0;
  const retryable = setupFold(t, {
    submit: () => {
      attempts++;
      return attempts === 1
        ? foldOp({ state: "failed", result: { ...foldOp().result, remoteOutcome: "unknown", profileProjection: "pending", retryable: true } })
        : foldOp();
    },
  });
  await retryable.fold.toggle();
  assert.equal(retryable.fold.snapshot().uncertain, false);
  assert.equal(retryable.fold.snapshot().disabled, false);
  assert.match(retryable.fold.snapshot().error, /confirm the minimize change/);
  await retryable.fold.toggle();
  assert.equal(retryable.posts(), 2);
  assert.equal(retryable.fold.snapshot().folded, true);
});

test("unmuting a folded chat reconciles threads cleanly for ordinary and WeCom chats", async (t) => {
  for (const [target, keepsFolded] of [
    ["room@chatroom", false],
    ["wecom_1@openim", true],
  ]) {
    let state = {
      account: "a",
      connected: true,
      threads: [{ id: target, kind: target.endsWith("@chatroom") ? "group" : "direct", pinned: false, muted: true, folded: true }],
      capabilities: { threadNotificationTargets: ["direct", "group"], threadPinningTargets: ["direct", "group"] },
    };
    const listeners = new Set();
    const publish = () => {
      for (const fn of listeners) fn();
    };
    const session = {
      snapshot: () => state,
      subscribe: (fn) => {
        listeners.add(fn);
        return () => listeners.delete(fn);
      },
      refreshConversations: async () => {
        state = {
          ...state,
          threads: [{ ...state.threads[0], muted: false, folded: keepsFolded }],
        };
        publish();
      },
    };
    const mutations = new GroupMutations(
      {
        setThreadMuted: async () =>
          target.endsWith("@openim")
            ? contactOp("mute", false, { result: { ...contactOp("mute", false).result, targetId: target } })
            : {
                id: "unmute-op",
                accountId: "a",
                kind: "group_mutation",
                state: "succeeded",
                result: { action: "mute", targetId: target, remoteOutcome: "accepted", profileProjection: "complete" },
              },
      },
      "a",
      { read: () => null, write: () => {} },
    );
    const mute = new ThreadMuting(session, mutations, "a", target);
    const fold = new ThreadFolding(session, mutations, "a", target);
    t.after(() => {
      mute.close();
      fold.close();
      mutations.close();
    });
    await mute.toggle();
    assert.equal(mute.snapshot().muted, false);
    assert.equal(fold.snapshot().folded, keepsFolded);
  }
});

test("validGroupReceipt validates fold receipts", () => {
  for (const folded of [null, undefined, "true", 1]) {
    assert.equal(validGroupReceipt({ key: "k", input: { action: "fold", groupId: "room@chatroom", folded } }, "room@chatroom"), false);
  }
  assert.equal(validGroupReceipt({ key: "k", input: { action: "fold", groupId: "room@chatroom", folded: true } }, "other"), false);
  assert.equal(validGroupReceipt({ key: "k", input: { action: "fold", groupId: "room@chatroom", folded: true } }, "room@chatroom"), true);
});

test("HubSession selects first non-folded chat on startup and applies thread.updated fold transitions", async (t) => {
  let folded = true;
  let emitEvent = null;
  const page = (items) => ({ items, nextCursor: null, asOfEventCursor: "10", coverage: {}, sourceGeneration: "1" });
  const makeThreads = () => [
    {
      id: "folded@chatroom",
      accountId: "a",
      peerId: "folded@chatroom",
      kind: "group",
      displayName: "Folded Group",
      unreadCount: 2,
      muted: true,
      folded,
      readStateVersion: "1",
      history: {},
    },
    {
      id: "active_peer",
      accountId: "a",
      peerId: "active_peer",
      kind: "direct",
      displayName: "Active Peer",
      unreadCount: 0,
      muted: false,
      folded: false,
      readStateVersion: "1",
      history: {},
    },
  ];
  const session = new HubSession({
    accounts: async () => ({ items: [{ id: "a", authenticated: true }] }),
    threads: async () => page(makeThreads()),
    thread: async (_account, id) => makeThreads().find((item) => item.id === id),
    contacts: async () => page([]),
    capabilities: async () => ({ threadNotificationTargets: ["direct", "group"], threadPinningTargets: ["direct", "group"] }),
    messages: async () => page([]),
    async *watch(_account, _after, signal) {
      let wake = deferred();
      const queue = [];
      emitEvent = (event) => {
        queue.push(event);
        wake.resolve();
        wake = deferred();
      };
      while (!signal.aborted) {
        if (!queue.length) {
          await new Promise((done) => {
            if (signal.aborted) return done();
            const onAbort = () => done();
            signal.addEventListener("abort", onAbort, { once: true });
            void wake.promise.then(() => {
              signal.removeEventListener("abort", onAbort);
              done();
            });
          });
        }
        while (queue.length && !signal.aborted) yield queue.shift();
      }
    },
  });
  t.after(() => session.close());

  await session.activate("a");
  assert.equal(session.snapshot().selected, "active_peer", "startup prefers non-folded chat");
  assert.equal(session.snapshot().threads.find((item) => item.id === "folded@chatroom")?.folded, true);

  folded = false;
  await until(() => emitEvent !== null);
  emitEvent({ cursor: "11", kind: "thread.updated", data: { threadId: "folded@chatroom" } });
  await until(() => session.snapshot().threads.find((item) => item.id === "folded@chatroom")?.folded === false);
});

test("disabledReason covers every Minimize disabling condition with plain-English explanations", async (t) => {
  const caps = { threadNotificationTargets: ["direct", "group"] };
  assert.equal(threadFoldSupport("123@im.chatroom", { classification: { category: "group" } }, caps), "wecom_group");
  assert.equal(threadFoldSupport("bot@weclaw", { classification: { category: "direct" } }, caps), "unsupported_chat");
  assert.equal(threadFoldSupport("filehelper", { classification: { category: "direct" } }, caps), "unsupported_chat");
  assert.equal(threadFoldSupport("room@chatroom", { classification: { category: "group" } }, { threadNotificationTargets: ["direct"] }), "capability_missing");
  assert.equal(threadFoldSupport("room@chatroom", { classification: { category: "group" } }, caps), "supported");

  // Enabled muted group has no disabledReason.
  const enabled = setupFold(t);
  assert.equal(enabled.fold.snapshot().disabled, false);
  assert.equal(enabled.fold.snapshot().disabledReason, null);

  // Unmuted group explains mute is required first.
  const unmuted = setupFold(t, {}, { state: { threads: [{ id: "room@chatroom", kind: "group", muted: false, folded: false }] } });
  assert.equal(unmuted.fold.snapshot().disabledReason, "mute_required");
  assert.match(foldDisabledReasonText("mute_required", true), /Mute this group first to minimize it/);
  assert.match(foldDisabledReasonText("mute_required", false), /Mute this chat first to minimize it/);

  // WeCom group reports wecom_group.
  const wecomGroup = setupFold(
    t,
    {},
    {
      thread: "123@im.chatroom",
      state: { threads: [{ id: "123@im.chatroom", kind: "group", muted: true, folded: false }] },
    },
  );
  assert.equal(wecomGroup.fold.snapshot().disabled, true);
  assert.equal(wecomGroup.fold.snapshot().disabledReason, "wecom_group");
  assert.match(foldDisabledReasonText("wecom_group", true), /WeCom groups can’t be minimized/);

  // Missing capability reports capability_missing.
  const noCap = setupFold(t, {}, { state: { capabilities: { threadNotificationTargets: [] } } });
  assert.equal(noCap.fold.snapshot().disabledReason, "capability_missing");
  assert.match(foldDisabledReasonText("capability_missing", true), /isn’t available/);

  // Disconnected session reports disconnected.
  const offline = setupFold(t, {}, { state: { connected: false } });
  assert.equal(offline.fold.snapshot().disabledReason, "disconnected");
  assert.match(foldDisabledReasonText("disconnected", true), /Reconnect/);

  // Unknown fold or mute state reports specific refresh reason.
  const unknownFold = setupFold(t, {}, { state: { threads: [{ id: "room@chatroom", kind: "group", muted: true, folded: null }] } });
  assert.equal(unknownFold.fold.snapshot().disabledReason, "state_unavailable");
  assert.match(foldDisabledReasonText("state_unavailable", true), /load its minimized state/);

  const unknownMute = setupFold(t, {}, { state: { threads: [{ id: "room@chatroom", kind: "group", muted: null, folded: false }] } });
  assert.equal(unknownMute.fold.snapshot().disabledReason, "mute_unavailable");
  assert.match(foldDisabledReasonText("mute_unavailable", true), /check whether it’s muted/);

  // Permission denied (403) reports permission_denied.
  const forbidden = setupFold(t, {
    submit: () => {
      throw new NativeApiError(403, "forbidden", "Forbidden");
    },
  });
  await forbidden.fold.toggle();
  assert.equal(forbidden.fold.snapshot().disabledReason, "permission_denied");
  assert.match(foldDisabledReasonText("permission_denied", true), /access key/i);

  // Pending submission reports pending.
  const gate = deferred();
  const pending = setupFold(t, { submit: () => gate.promise });
  const run = pending.fold.toggle();
  assert.equal(pending.fold.snapshot().disabledReason, "pending");
  assert.match(foldDisabledReasonText("pending", true), /Wait for the current chat change/);
  gate.resolve(foldOp());
  await run;
  assert.equal(pending.fold.snapshot().disabledReason, null);
});
