import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { NativeApiError, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";

registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith(".css")) {
      return { format: "module", shortCircuit: true, source: "export {};" };
    }
    if (url.endsWith(".tsx")) {
      const sourceText = readFileSync(fileURLToPath(url), "utf8");
      const transpiled = ts.transpileModule(sourceText, {
        fileName: fileURLToPath(url),
        compilerOptions: {
          jsx: ts.JsxEmit.ReactJSX,
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
        },
      });
      return { format: "module", shortCircuit: true, source: transpiled.outputText };
    }
    return nextLoad(url, context);
  },
});

const {
  activeUpcomingReminders,
  buildReminderPresets,
  canRemindMessage,
  formatDateInputValue,
  formatReminderWhen,
  formatTimeInputValue,
  isUncertainReminderError,
  MessageRemindersStore,
  nextReminderDueDelayMs,
  parseLocalDateTime,
  ReminderJumpController,
  toRfc3339Utc,
  validateReminderTime,
} = await import("../src/message-reminders-helpers.ts");
const { RemindersHeaderButton, SetReminderDialog, useReminderWorkflow } = await import("../src/message-reminders.tsx");
const { HubSession } = await import("../src/session.ts");
const { readableError } = await import("../src/readable-error.ts");

function makeMsg(overrides = {}) {
  return {
    id: "m-1",
    accountId: "alex",
    threadId: "mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    body: "Submit Q4 receipts",
    serverId: "1001",
    createdAt: "2026-12-25T10:00:00Z",
    ...overrides,
  };
}

test("canRemindMessage matches backend remindable message kinds and excluded chats", () => {
  assert.equal(canRemindMessage(makeMsg()), true);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.IMAGE })), true);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.VOICE })), true);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.LOCATION })), true);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.LINK })), true);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.QUOTE_REPLY })), true);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.TRANSFER, direction: "incoming" })), true);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.TRANSFER, direction: "outgoing" })), false);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.RED_PACKET })), false);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.VIDEO_LINK })), false);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.VOIP_CALL })), false);
  assert.equal(canRemindMessage(makeMsg({ type: WECHAT_MESSAGE_TYPE.RECALLED_SYSTEM })), false);
  assert.equal(canRemindMessage(makeMsg({ recall: { recalledAt: "2026-12-25T10:01:00Z" } })), false);
  assert.equal(canRemindMessage(makeMsg({ serverId: undefined })), false);
  assert.equal(canRemindMessage(makeMsg({ serverId: "18446744073709551615" })), true);
  assert.equal(canRemindMessage(makeMsg({ serverId: "18446744073709551616" })), false);
  assert.equal(canRemindMessage(makeMsg({ threadId: "notifymessage" })), false);
  assert.equal(canRemindMessage(makeMsg({ threadId: "gh_demo@app" })), false);
  assert.equal(canRemindMessage(makeMsg({ threadId: "agent@weclaw" })), false);
});

test("reminder time parsing, presets, validation (>5 min), and formatting work reliably", () => {
  const now = new Date(2026, 11, 25, 14, 10, 0);
  const presets = buildReminderPresets(now);
  assert.equal(presets.length, 4);
  for (const preset of presets) {
    assert.equal(validateReminderTime(preset.date, now), null, `preset ${preset.id} must be strictly >5 min ahead`);
  }

  // After 19:55 local time, Tonight 8:00 PM is omitted because it would fail the >5-minute check.
  const lateEvening = new Date(2026, 11, 25, 19, 56, 0);
  const latePresets = buildReminderPresets(lateEvening);
  assert.equal(
    latePresets.some((p) => p.id === "tonight_8pm"),
    false,
  );
  assert.equal(latePresets.length, 3);
  for (const preset of latePresets) {
    assert.equal(validateReminderTime(preset.date, lateEvening), null);
  }

  // Strictly > 5 minutes ahead (300s exact is rejected, 301s is accepted).
  const at5Min = new Date(now.getTime() + 300 * 1000);
  const past5Min = new Date(now.getTime() + 301 * 1000);
  assert.match(validateReminderTime(at5Min, now) ?? "", /5 minutes/i);
  assert.equal(validateReminderTime(past5Min, now), null);
  assert.match(validateReminderTime(null, now) ?? "", /valid/i);

  // Local date/time round-trip and invalid calendar date rejection (Feb 30).
  const dStr = formatDateInputValue(past5Min);
  const tStr = formatTimeInputValue(past5Min);
  const parsed = parseLocalDateTime(dStr, tStr);
  assert.ok(parsed);
  assert.match(toRfc3339Utc(parsed), /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/);
  assert.equal(parseLocalDateTime("2026-02-30", "09:00"), null);

  // Uncertain error classification (decided by error code before HTTP status) and readableError mappings.
  assert.equal(isUncertainReminderError(new NativeApiError(502, "reminder_uncertain", false)), true);
  assert.equal(isUncertainReminderError(new NativeApiError(502, "reminder_refused", false)), false);
  assert.equal(isUncertainReminderError(new NativeApiError(503, "service_stopping", true)), false);
  assert.equal(isUncertainReminderError(new NativeApiError(504, "request_failed", true)), true);
  assert.equal(isUncertainReminderError(new NativeApiError(408, "request_timeout", true)), true);
  assert.equal(isUncertainReminderError(new TypeError("network down")), true);
  assert.equal(isUncertainReminderError(new NativeApiError(400, "invalid_reminder_time", false)), false);
  assert.equal(isUncertainReminderError(new NativeApiError(403, "forbidden", false)), false);
  assert.equal(isUncertainReminderError(new DOMException("Aborted", "AbortError")), false);

  assert.match(readableError(new NativeApiError(400, "invalid_reminder_time", false)), /5 minutes/i);
  assert.match(readableError(new NativeApiError(409, "reminder_message_unsupported", false)), /support reminders/i);
  assert.match(readableError(new NativeApiError(502, "reminder_refused", false)), /refused/i);
  assert.match(readableError(new NativeApiError(502, "reminder_uncertain", false)), /Check Reminders/i);

  const todayIso = new Date(2026, 11, 25, 17, 0, 0).toISOString();
  assert.match(formatReminderWhen(todayIso, now), /Today/);
});

test("MessageRemindersStore refreshes soonest-first, adds, removes, handles errors/403, and fences clearAccount", async () => {
  let mode = "ok";
  let removeFail = false;
  const store = new MessageRemindersStore({
    async messageReminders() {
      if (mode === "403") throw new NativeApiError(403, "forbidden", false);
      if (mode === "502") throw new NativeApiError(502, "reminder_refused", false);
      return {
        items: [
          { id: "r2", threadId: "group@chatroom", threadName: "Team", serverId: "200", text: "Later", remindAt: "2029-12-27T09:00:00Z", createdAt: null },
          { id: "r1", threadId: "mei", threadName: "Mei", serverId: "100", text: "Sooner", remindAt: "2029-12-26T09:00:00Z", createdAt: null },
        ],
      };
    },
    async addMessageReminder(_account, input) {
      return { id: "r3", threadId: "mei", threadName: null, serverId: "300", text: "Newest", remindAt: input.remindAt, createdAt: null };
    },
    async removeMessageReminder(_account, id) {
      if (removeFail) throw new NativeApiError(403, "forbidden", false);
      return { id };
    },
  });

  await store.refresh("alex");
  assert.deepEqual(
    store.state("alex").items.map((x) => x.id),
    ["r1", "r2"],
  );

  // Add inserts soonest-first.
  await store.add("alex", "m-3", "2029-12-25T12:00:00Z");
  assert.deepEqual(
    store.state("alex").items.map((x) => x.id),
    ["r3", "r1", "r2"],
  );

  // Remove failure preserves item and reports admin permission error.
  removeFail = true;
  const okFail = await store.remove("alex", "r1");
  assert.equal(okFail, false);
  assert.equal(store.state("alex").items.length, 3);
  assert.match(store.state("alex").removeError, /admin/i);

  // Successful remove drops the item.
  removeFail = false;
  const okRemoved = await store.remove("alex", "r1");
  assert.equal(okRemoved, true);
  assert.deepEqual(
    store.state("alex").items.map((x) => x.id),
    ["r3", "r2"],
  );

  // 403 read error sets permissionDenied.
  store.clearAccount("alex");
  assert.equal(store.state("alex").items.length, 0);
  mode = "403";
  await store.refresh("alex");
  assert.equal(store.state("alex").permissionDenied, true);
  assert.match(store.state("alex").error, /can’t read/i);

  store.close();
});

test("HubSession.revealMessageByServerId waits for slow history loads, pages older history, and stops on switch or load failure", async (t) => {
  const page = (items, nextCursor = null) => ({
    items,
    nextCursor,
    asOfEventCursor: "10",
    coverage: {},
    sourceGeneration: "1",
  });
  let resolveSlowLoad;
  let slowMode = false;
  let failLoad = false;
  let failOlderOnce = false;
  let expiredHits = 0;
  let markReadFails = false;
  let infinitePageCalls = 0;
  const hub = new HubSession({
    threads: async () =>
      page([
        { id: "other", accountId: "alex", peerId: "other", kind: "direct", displayName: "Other", unreadCount: 0, readStateVersion: "1", history: {} },
        { id: "mei", accountId: "alex", peerId: "mei", kind: "direct", displayName: "Mei", unreadCount: 0, readStateVersion: "1", history: {} },
        {
          id: "unread-err",
          accountId: "alex",
          peerId: "unread-err",
          kind: "direct",
          displayName: "Unread",
          unreadCount: 2,
          readStateVersion: "1",
          history: {},
        },
      ]),
    thread: async (_account, id) => ({
      id,
      accountId: "alex",
      peerId: id,
      kind: "direct",
      displayName: id,
      unreadCount: id === "unread-err" ? 2 : 0,
      readStateVersion: "1",
      history: {},
    }),
    markRead: async () => {
      if (markReadFails) throw new Error("mark read failed");
      return {};
    },
    contacts: async () => page([]),
    capabilities: async () => ({ mediaKinds: [] }),
    accounts: async () => ({ items: [{ id: "alex", authenticated: true }] }),
    messages: async (_account, thread, query = {}, signal) => {
      if (failLoad) throw new Error("Hub offline");
      if (thread === "other") return page([makeMsg({ id: "m-other", threadId: "other", serverId: "500" })]);
      if (thread === "infinite") {
        if (!query.cursor) return page([makeMsg({ id: "m-inf-0", threadId: "infinite", serverId: "1" })], "inf-1");
        infinitePageCalls += 1;
        return page(
          [makeMsg({ id: `m-inf-${infinitePageCalls}`, threadId: "infinite", serverId: String(infinitePageCalls + 1) })],
          `inf-${infinitePageCalls + 1}`,
        );
      }
      if (thread === "expire-chat") {
        if (query.cursor === "exp-1") {
          expiredHits += 1;
          throw new NativeApiError(410, "pagination_cursor_expired", false);
        }
        if (query.cursor === "exp-fresh") {
          return page([makeMsg({ id: "m-exp-old", threadId: "expire-chat", serverId: "100", createdAt: "2026-12-25T09:00:00Z" })], null);
        }
        return page([makeMsg({ id: "m-exp-0", threadId: "expire-chat", serverId: "20" })], expiredHits === 0 ? "exp-1" : "exp-fresh");
      }
      if (query.cursor === "older-1") {
        if (failOlderOnce) {
          failOlderOnce = false;
          throw new Error("Transient older page failure");
        }
        return page([makeMsg({ id: "m-old", threadId: thread, serverId: "100", createdAt: "2026-12-25T09:00:00Z" })], null);
      }
      if (!slowMode) {
        return page([makeMsg({ id: "m-new", threadId: thread, serverId: "200", createdAt: "2026-12-25T10:00:00Z" })], "older-1");
      }
      return new Promise((resolve, reject) => {
        signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
        resolveSlowLoad = () => resolve(page([makeMsg({ id: "m-new", threadId: thread, serverId: "200", createdAt: "2026-12-25T10:00:00Z" })], "older-1"));
      });
    },
    async *watch(_account, _after, signal) {
      await new Promise((done) => {
        if (signal.aborted) done();
        else signal.addEventListener("abort", done, { once: true });
      });
    },
  });
  t.after(() => hub.close());
  await hub.activate("alex");

  // Waits across a slow initial load, then pages older history to locate serverId "100".
  slowMode = true;
  const selectPromise = hub.select("mei");
  const controller = new AbortController();
  const revealPromise = hub.revealMessageByServerId("100", controller.signal);
  await new Promise((r) => setTimeout(r, 80));
  resolveSlowLoad();
  await selectPromise;
  const found = await revealPromise;
  assert.equal(found.status, "found");
  assert.equal(found.message.id, "m-old");

  // Missing serverId returns not_found once history is exhausted.
  assert.deepEqual(await hub.revealMessageByServerId("999", controller.signal), { status: "not_found" });

  // Unrelated session error (failed markRead) must NOT stop paging or suppress not_found.
  slowMode = false;
  markReadFails = true;
  await hub.select("unread-err");
  assert.ok(hub.snapshot().error, "expected unrelated markRead error banner");
  const foundDespiteError = await hub.revealMessageByServerId("100", new AbortController().signal);
  assert.equal(foundDespiteError.status, "found");
  assert.equal(foundDespiteError.message.id, "m-old");
  assert.deepEqual(await hub.revealMessageByServerId("999", new AbortController().signal), { status: "not_found" });
  markReadFails = false;

  // Transient older-page failure returns failed, and retrying succeeds even while the error banner remains set.
  failOlderOnce = true;
  await hub.select("retry-older");
  assert.deepEqual(await hub.revealMessageByServerId("100", new AbortController().signal), { status: "failed" });
  assert.ok(hub.snapshot().error);
  const retried = await hub.revealMessageByServerId("100", new AbortController().signal);
  assert.equal(retried.status, "found");
  assert.equal(retried.message.id, "m-old");

  // Bounded paging stops cleanly after maxPages and reports limit_reached (not not_found).
  await hub.select("infinite");
  assert.deepEqual(await hub.revealMessageByServerId("999", new AbortController().signal, 3), { status: "limit_reached" });
  assert.equal(infinitePageCalls, 3);

  // Expired paging cursor reloads the chat once (even with unchanged sourceGeneration) and sends exp-1 only once.
  expiredHits = 0;
  await hub.select("expire-chat");
  const recovered = await hub.revealMessageByServerId("100", new AbortController().signal);
  assert.equal(recovered.status, "found");
  assert.equal(recovered.message.id, "m-exp-old");
  assert.equal(expiredHits, 1);

  // External same-chat reload mid-jump returns cancelled (not not_found).
  slowMode = true;
  const selectSlowReload = hub.select("reload-same");
  const sameChatCancelled = hub.revealMessageByServerId("100", new AbortController().signal);
  const selectSlowReloadAgain = hub.select("reload-same", true);
  assert.deepEqual(await sameChatCancelled, { status: "cancelled" });
  resolveSlowLoad();
  await Promise.all([selectSlowReload, selectSlowReloadAgain]);

  // Switching to another chat cancels a pending cold reveal immediately.
  slowMode = true;
  const selectSlowAgain = hub.select("slow-thread");
  const cancelledReveal = hub.revealMessageByServerId("100", new AbortController().signal);
  await hub.select("other");
  assert.deepEqual(await cancelledReveal, { status: "cancelled" });
  await selectSlowAgain;

  // Initial load failure stops a cold reveal with status: failed (not not_found).
  failLoad = true;
  const selectFail = hub.select("fail-thread");
  const failedReveal = hub.revealMessageByServerId("100", new AbortController().signal);
  await selectFail;
  assert.deepEqual(await failedReveal, { status: "failed" });
});

test("HubSession.reconcile does not cancel an in-flight reveal on a stale (>5 min) chat when the window regains focus", async (t) => {
  const page = (items, nextCursor = null) => ({
    items,
    nextCursor,
    asOfEventCursor: "10",
    coverage: {},
    sourceGeneration: "1",
  });
  let clock = 1_700_000_000_000;
  let releaseOlderPage = null;
  let initialLoads = 0;
  let streamDisconnect = null;

  const hub = new HubSession(
    {
      threads: async () =>
        page([{ id: "mei", accountId: "alex", peerId: "mei", kind: "direct", displayName: "Mei", unreadCount: 0, readStateVersion: "1", history: {} }]),
      thread: async (_account, id) => ({
        id,
        accountId: "alex",
        peerId: id,
        kind: "direct",
        displayName: id,
        unreadCount: 0,
        readStateVersion: "1",
        history: {},
      }),
      markRead: async () => ({}),
      contacts: async () => page([]),
      capabilities: async () => ({ mediaKinds: [] }),
      accounts: async () => ({ items: [{ id: "alex", authenticated: true }] }),
      messages: async (_account, thread, query = {}, signal) => {
        if (!query.cursor) {
          initialLoads += 1;
          return {
            ...page([makeMsg({ id: "m-new", threadId: thread, serverId: "200", createdAt: "2026-12-25T10:00:00Z" })], "older-1"),
            sourceGeneration: String(initialLoads),
          };
        }
        return new Promise((resolve, reject) => {
          signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
          releaseOlderPage = () => resolve(page([makeMsg({ id: "m-old", threadId: thread, serverId: "100", createdAt: "2026-12-25T09:00:00Z" })], null));
        });
      },
      async *watch(_account, _after, signal, options) {
        options?.onActivity?.();
        await new Promise((resolve, reject) => {
          streamDisconnect = () => reject(new Error("sleep disconnect"));
          if (signal.aborted) resolve();
          else signal.addEventListener("abort", resolve, { once: true });
        });
      },
    },
    undefined,
    undefined,
    () => clock,
  );
  t.after(() => hub.close());
  await hub.activate("alex");
  await new Promise((r) => setImmediate(r));
  assert.equal(hub.snapshot().selected, "mei");
  assert.equal(hub.snapshot().connected, true);

  // Advance clock past the 5-minute HISTORY_TTL_MS (as always happens for >5-minute reminders).
  clock += 6 * 60 * 1000;
  const loadsBefore = initialLoads;

  // 1) Connected wakeup (app closed to tray): reconcile() mid-reveal must not reload the chat or cancel the reveal.
  const revealConnected = hub.revealMessageByServerId("100", new AbortController().signal, 20);
  await new Promise((r) => setImmediate(r));
  assert.ok(releaseOlderPage, "expected older page request to be in flight");
  await hub.reconcile();
  assert.equal(initialLoads, loadsBefore, "reconcile must skip forced reload while a reveal is in flight");
  releaseOlderPage();
  const foundConnected = await revealConnected;
  assert.equal(foundConnected.status, "found");
  assert.equal(foundConnected.message.id, "m-old");

  // 2) Disconnected wakeup (e.g. waking from sleep): reconcile() refreshes accounts/threads without cancelling an in-flight reveal.
  await hub.select("mei", true);
  clock += 6 * 60 * 1000;
  streamDisconnect();
  await new Promise((r) => setImmediate(r));
  assert.equal(hub.snapshot().connected, false);
  const loadsBeforeDisconnected = initialLoads;
  releaseOlderPage = null;
  const revealDisconnected = hub.revealMessageByServerId("100", new AbortController().signal, 20);
  await new Promise((r) => setImmediate(r));
  assert.ok(releaseOlderPage);
  await hub.reconcile();
  assert.equal(initialLoads, loadsBeforeDisconnected, "disconnected reconcile must not force-reload while a reveal is in flight");
  releaseOlderPage();
  const foundDisconnected = await revealDisconnected;
  assert.equal(foundDisconnected.status, "found");
  assert.equal(foundDisconnected.message.id, "m-old");
});

function ReminderWorkflowHarness({ connection, session, route, accountId, select = () => {}, onNotFound, onTooFarBack, onReady }) {
  onReady(
    useReminderWorkflow({
      connection,
      session,
      accountId,
      connected: false,
      route,
      here: { server: "srv", account: accountId },
      select,
      onMessageNotFound: onNotFound,
      onMessageTooFarBack: onTooFarBack,
    }),
  );
  return null;
}

test("useReminderWorkflow and ReminderJumpController cancel slow jumps on leaving for Moments/Settings, chat/account switch, or new jump", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const { router } = await import("../src/router.ts");
  const origReplace = router.replace.bind(router);
  const replaced = [];
  router.replace = (next) => {
    replaced.push(next);
  };

  let workflow = null;
  const notFoundThreads = [];
  const tooFarBackThreads = [];
  const activeSignals = [];
  let resolveReveal = null;

  const fakeSession = {
    revealMessageByServerId(_serverId, signal, maxPages) {
      activeSignals.push({ signal, maxPages });
      return new Promise((resolve) => {
        signal.addEventListener("abort", () => resolve({ status: "cancelled" }), { once: true });
        resolveReveal = resolve;
      });
    },
  };
  const fakeConnection = {};
  const selectedThreads = [];
  const renderHarness = (route, accountId = "alex", select = (id) => selectedThreads.push(id)) =>
    createElement(ReminderWorkflowHarness, {
      connection: fakeConnection,
      session: fakeSession,
      route,
      accountId,
      select,
      onNotFound: (threadId) => notFoundThreads.push(threadId),
      onTooFarBack: (threadId) => tooFarBackThreads.push(threadId),
      onReady: (value) => {
        workflow = value;
      },
    });

  const reminderA = { id: "r1", threadId: "mei", threadName: "Mei", serverId: "100", text: "Hello", remindAt: "2026-12-26T00:00:00Z", createdAt: null };
  const reminderB = { id: "r2", threadId: "bob", threadName: "Bob", serverId: "200", text: "Other", remindAt: "2026-12-26T01:00:00Z", createdAt: null };

  try {
    // 1) Leaving the chat view for Moments during a slow jump aborts the jump and never hijacks navigation.
    await act(async () => {
      root.render(renderHarness({ name: "chat", server: "srv", account: "alex", thread: "mei" }));
    });
    await act(async () => {
      workflow.jumpToReminder(reminderA);
    });
    assert.equal(activeSignals.length, 1);
    assert.equal(activeSignals[0].signal.aborted, false);
    assert.equal(activeSignals[0].maxPages, 20);

    await act(async () => {
      root.render(renderHarness({ name: "moments", server: "srv", account: "alex" }));
    });
    assert.equal(activeSignals[0].signal.aborted, true);
    await act(async () => {
      resolveReveal({ status: "found", message: makeMsg({ id: "m-late" }) });
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(replaced.length, 0);
    assert.equal(notFoundThreads.length, 0);

    // 2) Opening Settings during a slow jump also aborts the jump and never navigates back to chat.
    await act(async () => {
      root.render(renderHarness({ name: "chat", server: "srv", account: "alex", thread: "mei" }));
    });
    await act(async () => {
      workflow.jumpToReminder(reminderA);
    });
    assert.equal(activeSignals[1].signal.aborted, false);
    await act(async () => {
      root.render(renderHarness({ name: "settings", server: "srv", account: "alex" }));
    });
    assert.equal(activeSignals[1].signal.aborted, true);
    await act(async () => {
      resolveReveal({ status: "found", message: makeMsg({ id: "m-late-2" }) });
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(replaced.length, 0);

    // 2b) Navigating to a message route in the same chat (e.g., OmniSearch or notification) cancels an in-flight reminder jump.
    await act(async () => {
      root.render(renderHarness({ name: "chat", server: "srv", account: "alex", thread: "mei" }));
    });
    await act(async () => {
      workflow.jumpToReminder(reminderA);
    });
    const sameChatMsgSig = activeSignals.at(-1).signal;
    assert.equal(sameChatMsgSig.aborted, false);
    await act(async () => {
      root.render(renderHarness({ name: "message", server: "srv", account: "alex", thread: "mei", message: "m-other" }));
    });
    assert.equal(sameChatMsgSig.aborted, true);
    await act(async () => {
      resolveReveal({ status: "found", message: makeMsg({ id: "m-late-3" }) });
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(replaced.length, 0);

    // 3) Switching to another chat, switching account, and unmounting each abort the active jump.
    await act(async () => {
      root.render(renderHarness({ name: "chat", server: "srv", account: "alex", thread: "mei" }));
    });
    await act(async () => {
      workflow.jumpToReminder(reminderA);
    });
    const chatSwitchSig = activeSignals.at(-1).signal;
    assert.equal(chatSwitchSig.aborted, false);
    await act(async () => {
      root.render(renderHarness({ name: "chat", server: "srv", account: "alex", thread: "bob" }));
    });
    assert.equal(chatSwitchSig.aborted, true);

    await act(async () => {
      workflow.jumpToReminder(reminderB);
    });
    const acctSwitchSig = activeSignals.at(-1).signal;
    assert.equal(acctSwitchSig.aborted, false);
    await act(async () => {
      root.render(renderHarness({ name: "chat", server: "srv", account: "ben", thread: "bob" }, "ben"));
    });
    assert.equal(acctSwitchSig.aborted, true);

    // 4) Starting a second jump cancels the first; cancelled/failed suppress notices, not_found calls onNotFound, and limit_reached calls onTooFarBack (not onNotFound).
    await act(async () => {
      root.render(renderHarness({ name: "chat", server: "srv", account: "alex", thread: "bob" }, "alex"));
    });
    await act(async () => {
      workflow.jumpToReminder(reminderA);
      workflow.jumpToReminder(reminderB);
    });
    assert.equal(activeSignals.at(-2).signal.aborted, true);
    assert.equal(activeSignals.at(-1).signal.aborted, false);
    await act(async () => {
      resolveReveal({ status: "not_found" });
      await new Promise((r) => setImmediate(r));
    });
    assert.deepEqual(notFoundThreads, ["bob"]);
    assert.deepEqual(tooFarBackThreads, []);

    await act(async () => {
      workflow.jumpToReminder(reminderB);
    });
    await act(async () => {
      resolveReveal({ status: "limit_reached" });
      await new Promise((r) => setImmediate(r));
    });
    assert.deepEqual(notFoundThreads, ["bob"], "limit_reached must not claim the message is not in the chat");
    assert.deepEqual(tooFarBackThreads, ["bob"]);

    // 5) Cross-chat reminder jump selects the target thread and navigates to the message route when found.
    let activeRoute = { name: "chat", server: "srv", account: "alex", thread: "bob" };
    await act(async () => {
      root.render(
        renderHarness(activeRoute, "alex", (threadId) => {
          selectedThreads.push(threadId);
          activeRoute = { name: "chat", server: "srv", account: "alex", thread: threadId };
          root.render(renderHarness(activeRoute, "alex"));
        }),
      );
    });
    await act(async () => {
      workflow.jumpToReminder(reminderA);
    });
    assert.equal(selectedThreads.at(-1), "mei");
    await act(async () => {
      resolveReveal({ status: "found", message: makeMsg({ id: "m-found-mei", threadId: "mei" }) });
      await new Promise((r) => setImmediate(r));
    });
    assert.deepEqual(replaced.at(-1), { name: "message", server: "srv", account: "alex", thread: "mei", message: "m-found-mei" });

    // 6) Unmounting while a jump is in flight aborts it cleanly.
    await act(async () => {
      workflow.jumpToReminder(reminderB);
    });
    const unmountSig = activeSignals.at(-1).signal;
    assert.equal(unmountSig.aborted, false);
    await act(async () => {
      root.unmount();
    });
    assert.equal(unmountSig.aborted, true);

    // 6) Direct ReminderJumpController check: failed and cancelled outcomes never trigger onNotFound or onLimitReached.
    const jump = new ReminderJumpController();
    const directNotFound = [];
    const directLimitReached = [];
    await jump.start({
      accountId: "alex",
      reminder: reminderA,
      select: () => {},
      reveal: async () => ({ status: "failed" }),
      getRoute: () => ({ name: "chat", account: "alex", thread: "mei" }),
      onFound: () => assert.fail("should not navigate on failed"),
      onNotFound: (id) => directNotFound.push(id),
      onLimitReached: (id) => directLimitReached.push(id),
    });
    await jump.start({
      accountId: "alex",
      reminder: reminderA,
      select: () => {},
      reveal: async () => ({ status: "cancelled" }),
      getRoute: () => ({ name: "chat", account: "alex", thread: "mei" }),
      onFound: () => assert.fail("should not navigate on cancelled"),
      onNotFound: (id) => directNotFound.push(id),
      onLimitReached: (id) => directLimitReached.push(id),
    });
    await jump.start({
      accountId: "alex",
      reminder: reminderA,
      select: () => {},
      reveal: async () => ({ status: "limit_reached" }),
      getRoute: () => ({ name: "chat", account: "alex", thread: "mei" }),
      onFound: () => assert.fail("should not navigate on limit_reached"),
      onNotFound: (id) => directNotFound.push(id),
      onLimitReached: (id) => directLimitReached.push(id),
    });
    assert.deepEqual(directNotFound, []);
    assert.deepEqual(directLimitReached, ["mei"]);
  } finally {
    router.replace = origReplace;
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("MessageRemindersStore filters due items from badge count, fires one-shot due refresh, and connect() refreshes on due reminder card arrival", async (t) => {
  const pastIso = new Date(Date.now() - 60_000).toISOString();
  const futureIso = new Date(Date.now() + 600_000).toISOString();
  assert.equal(
    activeUpcomingReminders([
      { id: "past", threadId: "mei", threadName: null, serverId: "1", text: "Old", remindAt: pastIso, createdAt: null },
      { id: "future", threadId: "mei", threadName: null, serverId: "2", text: "Ahead", remindAt: futureIso, createdAt: null },
    ]).length,
    1,
  );
  assert.equal(
    nextReminderDueDelayMs([{ id: "past", threadId: "mei", threadName: null, serverId: "1", text: "Old", remindAt: pastIso, createdAt: null }]),
    null,
  );

  // Badge renders only upcoming reminders (excluding already-due ones).
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  const badgeStore = new MessageRemindersStore({
    async messageReminders() {
      return {
        items: [
          { id: "past", threadId: "mei", threadName: "Mei", serverId: "1", text: "Old", remindAt: pastIso, createdAt: null },
          { id: "future", threadId: "mei", threadName: "Mei", serverId: "2", text: "Ahead", remindAt: futureIso, createdAt: null },
        ],
      };
    },
    async addMessageReminder() {
      throw new Error("unused");
    },
    async removeMessageReminder() {
      throw new Error("unused");
    },
  });
  await badgeStore.refresh("alex");
  try {
    await act(async () => {
      root.render(
        createElement(RemindersHeaderButton, {
          connection: { messageReminders: badgeStore },
          accountId: "alex",
          open: false,
          onOpenChange: () => {},
          resolveName: (id) => id,
          onSelectReminder: () => {},
        }),
      );
    });
    const btn = container.childNodes.find((n) => n.tagName === "BUTTON");
    assert.ok(btn);
    assert.equal(btn.getAttribute("aria-label"), "Message reminders (1)");
  } finally {
    badgeStore.close();
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }

  // One-shot due timer prunes a newly due reminder and triggers one refresh (no polling).
  let dueRefreshCount = 0;
  const dueSoonIso = new Date(Date.now() + 20).toISOString();
  const dueStore = new MessageRemindersStore(
    {
      async messageReminders() {
        dueRefreshCount += 1;
        return dueRefreshCount === 1
          ? {
              items: [
                {
                  id: "r-soon",
                  threadId: "mei",
                  threadName: "Mei",
                  serverId: "42",
                  text: "Soon",
                  remindAt: dueSoonIso,
                  createdAt: null,
                },
              ],
            }
          : { items: [] };
      },
      async addMessageReminder() {
        throw new Error("unused");
      },
      async removeMessageReminder() {
        throw new Error("unused");
      },
    },
    Date.now,
    5,
  );
  await dueStore.refresh("alex");
  assert.equal(dueStore.state("alex").items.length, 1);
  await new Promise((r) => setTimeout(r, 80));
  assert.equal(dueRefreshCount, 2);
  assert.equal(dueStore.state("alex").items.length, 0);
  // Confirm no periodic polling happens after the single due refresh.
  await new Promise((r) => setTimeout(r, 60));
  assert.equal(dueRefreshCount, 2);
  dueStore.close();

  // connect() refreshes reminders when a live incoming due reminder card arrives in gh_245d55d57927.
  const { connect } = await import("../src/connection.ts");
  let reminderListCalls = 0;
  const jsonResponse = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  const conn = await connect("http://127.0.0.1:4199", "token", false, async (input, init = {}) => {
    const url = input instanceof URL ? input : new URL(typeof input === "string" ? input : input.url);
    if (url.pathname === "/v1/status") return jsonResponse({ serverId: "srv-rem", version: { version: "4.16.0", backend: "native" } });
    if (url.pathname === "/v1/accounts") return jsonResponse({ items: [{ id: "alex", authenticated: true, ownUsername: "me" }] });
    if (url.pathname === "/v1/accounts/alex/capabilities") return jsonResponse({ mediaKinds: [] });
    if (url.pathname === "/v1/accounts/alex/threads")
      return jsonResponse({ items: [], nextCursor: null, asOfEventCursor: "10", coverage: {}, sourceGeneration: "1" });
    if (url.pathname === "/v1/accounts/alex/contacts")
      return jsonResponse({ items: [], nextCursor: null, asOfEventCursor: "10", coverage: {}, sourceGeneration: "1" });
    if (url.pathname === "/v1/accounts/alex/message-reminders") {
      reminderListCalls += 1;
      return jsonResponse({ items: [] });
    }
    if (url.pathname === "/v1/accounts/alex/events/stream") {
      return new Promise((_resolve, reject) => {
        init.signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
      });
    }
    return jsonResponse({ error: { code: "not_found" } }, 404);
  });
  t.after(() => conn.close());
  await conn.session.activate("alex");
  const before = reminderListCalls;
  await conn.session.consume(
    {
      cursor: "11",
      kind: "message.committed",
      data: { origin: "live", direction: "incoming", threadId: "gh_245d55d57927", messageId: "m-due-1" },
    },
    "alex",
  );
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(reminderListCalls, before + 1);
});

function walk(node, visit) {
  visit(node);
  for (const child of node.childNodes ?? []) walk(child, visit);
}

function textContent(node) {
  if (node.nodeType === 3) return node.nodeValue ?? "";
  if (node.childNodes?.length) return node.childNodes.map(textContent).join("");
  return typeof node._text === "string" ? node._text : "";
}

function clickNode(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  assert.ok(key, "expected React props on button node");
  node[key].onClick?.({ preventDefault() {}, stopPropagation() {}, currentTarget: node, target: node });
}

test("SetReminderDialog locks Save and offers Check reminders after reminder_uncertain", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  let addCalls = 0;
  let openedReminders = 0;
  let closed = 0;
  const store = new MessageRemindersStore({
    async messageReminders() {
      return { items: [] };
    },
    async addMessageReminder() {
      addCalls += 1;
      throw new NativeApiError(502, "reminder_uncertain", false);
    },
    async removeMessageReminder(_account, id) {
      return { id };
    },
  });

  try {
    await act(async () => {
      root.render(
        createElement(SetReminderDialog, {
          connection: { messageReminders: store },
          accountId: "alex",
          message: makeMsg(),
          senderName: "Mei",
          onClose: () => {
            closed += 1;
          },
          onSaved: () => {},
          onOpenReminders: () => {
            openedReminders += 1;
          },
        }),
      );
    });

    const findButton = (label) => {
      let found = null;
      walk(doc.body, (node) => {
        if (node.tagName === "BUTTON" && textContent(node).trim() === label) found = node;
      });
      return found;
    };

    const saveBtn = findButton("Set reminder");
    assert.ok(saveBtn);
    await act(async () => {
      clickNode(saveBtn);
    });
    assert.equal(addCalls, 1);

    // Save stays disabled until the user chooses a different time, and Check reminders opens the list.
    const lockedSaveBtn = findButton("Set reminder");
    assert.ok(lockedSaveBtn);
    assert.notEqual(lockedSaveBtn.getAttribute("disabled"), null);

    const checkBtn = findButton("Check reminders");
    assert.ok(checkBtn);
    await act(async () => {
      clickNode(checkBtn);
    });
    assert.equal(closed, 1);
    assert.equal(openedReminders, 1);
  } finally {
    store.close();
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("SetReminderDialog shows definite refusal for reminder_refused (HTTP 502) without locking Save", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  let addCalls = 0;
  const store = new MessageRemindersStore({
    async messageReminders() {
      return { items: [] };
    },
    async addMessageReminder() {
      addCalls += 1;
      throw new NativeApiError(502, "reminder_refused", false);
    },
    async removeMessageReminder(_account, id) {
      return { id };
    },
  });

  try {
    await act(async () => {
      root.render(
        createElement(SetReminderDialog, {
          connection: { messageReminders: store },
          accountId: "alex",
          message: makeMsg(),
          senderName: "Mei",
          onClose: () => {},
          onSaved: () => {},
          onOpenReminders: () => {},
        }),
      );
    });

    const findButton = (label) => {
      let found = null;
      walk(doc.body, (node) => {
        if (node.tagName === "BUTTON" && textContent(node).trim() === label) found = node;
      });
      return found;
    };

    await act(async () => {
      clickNode(findButton("Set reminder"));
    });
    assert.equal(addCalls, 1);
    assert.match(textContent(doc.body), /WeChat refused that reminder change\./);
    assert.doesNotMatch(textContent(doc.body), /response was lost/i);
    assert.equal(findButton("Check reminders"), null);
    assert.equal(findButton("Set reminder")?.getAttribute("disabled"), null);
  } finally {
    store.close();
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

function DesktopReminderJumpHarness({
  connection,
  session,
  route,
  accountId,
  selectedThreadId,
  pendingDesktopJump,
  onConsumePendingDesktopJump,
  onNotFound,
  onTooFarBack,
}) {
  useReminderWorkflow({
    connection,
    session,
    accountId,
    selectedThreadId,
    connected: false,
    route,
    here: { server: "srv", account: accountId },
    select: () => {},
    pendingDesktopJump,
    onConsumePendingDesktopJump,
    onMessageNotFound: onNotFound,
    onMessageTooFarBack: onTooFarBack,
  });
  return null;
}

test("useReminderWorkflow runs pendingDesktopJump once target account and chat are active and reuses reminder fallback and cancellation", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const { router } = await import("../src/router.ts");
  const origReplace = router.replace.bind(router);
  const replaced = [];
  router.replace = (next) => {
    replaced.push(next);
  };

  const revealCalls = [];
  const consumedIds = [];
  const notFoundThreads = [];
  const tooFarBackThreads = [];
  let resolveReveal = null;

  const fakeSession = {
    revealMessageByServerId(serverId, signal, maxPages) {
      revealCalls.push({ serverId, signal, maxPages });
      return new Promise((resolve) => {
        signal.addEventListener("abort", () => resolve({ status: "cancelled" }), { once: true });
        resolveReveal = resolve;
      });
    },
  };
  const fakeConnection = {};
  const renderDesktopJump = (props) =>
    createElement(DesktopReminderJumpHarness, {
      connection: fakeConnection,
      session: fakeSession,
      onConsumePendingDesktopJump: (id) => consumedIds.push(id),
      onNotFound: (threadId) => notFoundThreads.push(threadId),
      onTooFarBack: (threadId) => tooFarBackThreads.push(threadId),
      ...props,
    });

  const jump1 = { id: 1, accountId: "alex", threadId: "mei", serverId: "9007199254740993" };

  try {
    // 1) Different account active: jump waits without consuming or starting.
    await act(async () => {
      root.render(
        renderDesktopJump({
          accountId: "ben",
          selectedThreadId: "mei",
          route: { name: "chat", server: "srv", account: "alex", thread: "mei" },
          pendingDesktopJump: jump1,
        }),
      );
    });
    assert.equal(consumedIds.length, 0);
    assert.equal(revealCalls.length, 0);

    // 2) Account switched to alex, but target chat not selected yet: still waits.
    await act(async () => {
      root.render(
        renderDesktopJump({
          accountId: "alex",
          selectedThreadId: "bob",
          route: { name: "chat", server: "srv", account: "alex", thread: "mei" },
          pendingDesktopJump: jump1,
        }),
      );
    });
    assert.equal(consumedIds.length, 0);
    assert.equal(revealCalls.length, 0);

    // 3) Target account + chat active on chat route: consumes once, pages up to 20 pages, replaces to message route on found.
    await act(async () => {
      root.render(
        renderDesktopJump({
          accountId: "alex",
          selectedThreadId: "mei",
          route: { name: "chat", server: "srv", account: "alex", thread: "mei" },
          pendingDesktopJump: jump1,
        }),
      );
    });
    assert.deepEqual(consumedIds, [1]);
    assert.equal(revealCalls.length, 1);
    assert.equal(revealCalls[0].serverId, "9007199254740993");
    assert.equal(revealCalls[0].maxPages, 20);

    // Re-rendering before parent clears pendingDesktopJump does not double-fire.
    await act(async () => {
      root.render(
        renderDesktopJump({
          accountId: "alex",
          selectedThreadId: "mei",
          route: { name: "chat", server: "srv", account: "alex", thread: "mei" },
          pendingDesktopJump: jump1,
        }),
      );
    });
    assert.equal(revealCalls.length, 1);

    await act(async () => {
      resolveReveal({ status: "found", message: makeMsg({ id: "m-orig-42", threadId: "mei", serverId: "9007199254740993" }) });
      await new Promise((r) => setImmediate(r));
    });
    assert.deepEqual(replaced, [{ name: "message", server: "srv", account: "alex", thread: "mei", message: "m-orig-42" }]);

    // 4) Already open on chat: new click ID starts a fresh jump; not_found and limit_reached reuse the reminder-list callbacks.
    const jump2 = { id: 2, accountId: "alex", threadId: "mei", serverId: "777" };
    await act(async () => {
      root.render(
        renderDesktopJump({
          accountId: "alex",
          selectedThreadId: "mei",
          route: { name: "chat", server: "srv", account: "alex", thread: "mei" },
          pendingDesktopJump: jump2,
        }),
      );
    });
    await act(async () => {
      resolveReveal({ status: "not_found" });
      await new Promise((r) => setImmediate(r));
    });
    assert.deepEqual(notFoundThreads, ["mei"]);
    assert.deepEqual(tooFarBackThreads, []);

    const jump3 = { id: 3, accountId: "alex", threadId: "mei", serverId: "778" };
    await act(async () => {
      root.render(
        renderDesktopJump({
          accountId: "alex",
          selectedThreadId: "mei",
          route: { name: "chat", server: "srv", account: "alex", thread: "mei" },
          pendingDesktopJump: jump3,
        }),
      );
    });
    await act(async () => {
      resolveReveal({ status: "limit_reached" });
      await new Promise((r) => setImmediate(r));
    });
    assert.deepEqual(notFoundThreads, ["mei"]);
    assert.deepEqual(tooFarBackThreads, ["mei"]);

    // 5) Leaving for Moments mid-jump cancels silently with no notice and no route hijack.
    const jump4 = { id: 4, accountId: "alex", threadId: "mei", serverId: "779" };
    await act(async () => {
      root.render(
        renderDesktopJump({
          accountId: "alex",
          selectedThreadId: "mei",
          route: { name: "chat", server: "srv", account: "alex", thread: "mei" },
          pendingDesktopJump: jump4,
        }),
      );
    });
    const jump4Signal = revealCalls.at(-1).signal;
    assert.equal(jump4Signal.aborted, false);
    await act(async () => {
      root.render(
        renderDesktopJump({
          accountId: "alex",
          selectedThreadId: "mei",
          route: { name: "moments", server: "srv", account: "alex" },
          pendingDesktopJump: null,
        }),
      );
    });
    assert.equal(jump4Signal.aborted, true);
    await act(async () => {
      resolveReveal({ status: "found", message: makeMsg({ id: "m-late", threadId: "mei" }) });
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(replaced.length, 1);
    assert.deepEqual(notFoundThreads, ["mei"]);
    assert.deepEqual(tooFarBackThreads, ["mei"]);
  } finally {
    router.replace = origReplace;
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});
