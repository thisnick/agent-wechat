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
  buildReminderPresets,
  canRemindMessage,
  findMessageIdByServerId,
  formatDateInputValue,
  formatReminderWhen,
  formatTimeInputValue,
  isUncertainReminderError,
  MessageRemindersStore,
  parseLocalDateTime,
  toRfc3339Utc,
  validateReminderTime,
} = await import("../src/message-reminders-helpers.ts");
const { SetReminderDialog } = await import("../src/message-reminders.tsx");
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

  // Uncertain error classification and readableError mappings.
  assert.equal(isUncertainReminderError(new NativeApiError(502, "reminder_uncertain", false)), true);
  assert.equal(isUncertainReminderError(new NativeApiError(504, "request_failed", true)), true);
  assert.equal(isUncertainReminderError(new TypeError("network down")), true);
  assert.equal(isUncertainReminderError(new NativeApiError(400, "invalid_reminder_time", false)), false);
  assert.equal(isUncertainReminderError(new NativeApiError(403, "forbidden", false)), false);
  assert.equal(isUncertainReminderError(new DOMException("Aborted", "AbortError")), false);

  assert.match(readableError(new NativeApiError(400, "invalid_reminder_time", false)), /5 minutes/i);
  assert.match(readableError(new NativeApiError(409, "reminder_message_unsupported", false)), /support reminders/i);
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

test("findMessageIdByServerId pages older history until the target serverId is found", async () => {
  let page = 0;
  const session = {
    snapshot() {
      return {
        account: "alex",
        selected: "mei",
        loading: false,
        messages:
          page === 0 ? [makeMsg({ id: "m-new", serverId: "200" })] : [makeMsg({ id: "m-old", serverId: "100" }), makeMsg({ id: "m-new", serverId: "200" })],
        nextMessages: page === 0 ? "cursor-1" : null,
      };
    },
    async older() {
      page += 1;
    },
  };
  const controller = new AbortController();
  assert.equal(await findMessageIdByServerId(session, "alex", "mei", "100", controller.signal), "m-old");
  assert.equal(await findMessageIdByServerId(session, "alex", "mei", "999", controller.signal), null);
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
