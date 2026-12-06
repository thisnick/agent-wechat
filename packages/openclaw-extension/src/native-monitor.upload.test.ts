import test from "node:test";
import assert from "node:assert/strict";
import type { NativeEvent, NativeMessage } from "@agent-wechat/shared";
import { acceptNativeEvent, dispatchNativeMessage, nativeMayAnswer } from "./native-monitor.ts";
import { fixture } from "./native-monitor.test-helpers.ts";

/** An upload notice from the direct-chat contact, and the file that replaces it under the same message ID. */
function upload(value: ReturnType<typeof fixture>) {
  const now = new Date().toISOString();
  const notice: NativeMessage = {
    ...value.message,
    id: "n1",
    serverId: "100",
    type: 49,
    appMessageType: 74,
    body: "[File uploading] report.pdf",
    summary: { kind: "file_upload", filename: "report.pdf", size: 31457280 },
    createdAt: now,
  };
  const file: NativeMessage = { ...notice, serverId: "101", appMessageType: 6, body: null, summary: undefined };
  const event = (cursor: string, kind: string, change?: string): NativeEvent => ({
    cursor,
    kind,
    createdAt: new Date().toISOString(),
    data: { messageId: "n1", threadId: notice.threadId, origin: "live", direction: "incoming", ...(change ? { change } : {}) },
  });
  return { notice, file, event };
}

test("a completed upload is one incoming file turn under the notice's message ID", async (t) => {
  const value = fixture(t);
  value.state.finish("m1");
  const { notice, file, event } = upload(value);
  const params = { account: value.account, cfg: value.cfg, core: value.core };
  const answerable = (message: NativeMessage) => nativeMayAnswer(message, params);
  // The notice is committed but never queued.
  value.store.set("n1", notice);
  await acceptNativeEvent(value.client, "a", value.state, event("2", "message.committed"), { answerable });
  assert.equal(value.state.get("n1"), undefined);
  assert.equal(value.state.cursor, "2");
  // Other updates of the same message only move the cursor.
  value.store.set("n1", file);
  await acceptNativeEvent(value.client, "a", value.state, event("3", "message.updated"), { answerable });
  assert.equal(value.state.get("n1"), undefined);
  assert.equal(value.state.cursor, "3");
  // The completed upload is taken in with the file's server ID and handed to the model once.
  await acceptNativeEvent(value.client, "a", value.state, event("4", "message.updated", "file_upload_completed"), { answerable });
  assert.equal(value.state.get("n1")?.serverId, "101");
  const prepared: NativeMessage[] = [];
  const outcome = await dispatchNativeMessage({
    ...value,
    message: file,
    prepareAttachment: async ({ message }) => {
      prepared.push(message);
      return { body: "[file] report.pdf", pending: false };
    },
  });
  assert.equal(outcome, "completed");
  assert.deepEqual(
    prepared.map((message) => [message.id, message.appMessageType, message.serverId]),
    [["n1", 6, "101"]],
  );
  assert.equal(value.runs.length, 1);
  assert.match(value.runs[0].ctx.BodyForAgent, /\[file\] report\.pdf/);
  // A replay of the same event is already behind the cursor.
  await acceptNativeEvent(value.client, "a", value.state, event("4", "message.updated", "file_upload_completed"), { answerable });
  assert.equal(value.state.get("n1"), undefined);
});

test("a file whose upload took longer than the catch-up window is still taken in", async (t) => {
  const value = fixture(t);
  value.state.finish("m1");
  const { notice, file, event } = upload(value);
  // The notice, and so the replaced row, is two days old; the completion event is new.
  const old = new Date(Date.now() - 2 * 24 * 60 * 60 * 1000).toISOString();
  value.store.set("n1", { ...file, createdAt: old });
  await acceptNativeEvent(value.client, "a", value.state, event("2", "message.updated", "file_upload_completed"));
  assert.equal(value.state.get("n1")?.serverId, "101");
  assert.equal(value.state.skipped.old, 0);
  // An ordinary commit that old is still skipped.
  value.store.set("old", { ...notice, id: "old", serverId: "200", appMessageType: 6, summary: undefined, createdAt: old });
  await acceptNativeEvent(value.client, "a", value.state, {
    ...event("3", "message.committed"),
    data: { ...event("3", "message.committed").data, messageId: "old" },
  });
  assert.equal(value.state.get("old"), undefined);
});

test("custody takes the file in place of a notice still queued under the same message ID", async (t) => {
  const value = fixture(t);
  value.state.finish("m1");
  const { notice, file, event } = upload(value);
  value.store.set("n1", notice);
  // Without an answerable check the notice is queued, then dispatch drops it.
  await acceptNativeEvent(value.client, "a", value.state, event("2", "message.committed"));
  const queued = value.state.get("n1");
  assert.equal(queued?.serverId, "100");
  value.store.set("n1", file);
  await acceptNativeEvent(value.client, "a", value.state, event("3", "message.updated", "file_upload_completed"));
  const replaced = value.state.get("n1");
  assert.equal(replaced?.serverId, "101");
  assert.notEqual(replaced?.revision, queued?.revision);
  // Work started for the notice no longer holds the message; the file is dispatched.
  assert.equal(value.state.isCurrent(notice, queued?.revision), false);
  assert.equal(await dispatchNativeMessage({ ...value, message: file, prepareAttachment: async () => ({ body: "[file]", pending: false }) }), "completed");
  assert.equal(value.runs.length, 1);
});
