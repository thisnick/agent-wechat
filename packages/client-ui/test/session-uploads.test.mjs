import test from "node:test";
import assert from "node:assert/strict";
import { NATIVE_MESSAGE_CHANGE, NativeApiError } from "@agent-wechat/shared";
import { HubSession } from "../src/session.ts";

const page = (items) => ({ items, nextCursor: null, asOfEventCursor: "20", coverage: {}, sourceGeneration: "1" });
const notice = {
  id: "upload",
  accountId: "a",
  threadId: "peer",
  serverId: "100",
  senderId: "peer",
  direction: "incoming",
  type: 49,
  appMessageType: 74,
  body: "[File uploading] report.pdf",
  summary: { kind: "file_upload", filename: "report.pdf", size: 31457280 },
  createdAt: "10",
  mentions: { state: "none", userIds: [], self: false, all: false, source: null },
  version: "1",
  media: [],
};
const file = { ...notice, appMessageType: 6, serverId: "101", body: null, summary: undefined };
const peer = { id: "peer", accountId: "a", peerId: "peer", kind: "direct", displayName: "Peer", unreadCount: 1, readStateVersion: "1", history: {} };

function session(t, reads, read = async () => file) {
  const client = {
    threads: async () => page([{ ...peer, lastMessage: { id: "upload", text: "[File] report.pdf", createdAt: "10", type: 49 } }]),
    thread: async () => peer,
    contacts: async () => page([]),
    capabilities: async () => ({ mediaKinds: [] }),
    accounts: async () => ({ items: [{ id: "a", authenticated: true }] }),
    messages: async (_account, thread) => page(thread === "peer" ? [notice] : []),
    message: async () => {
      reads.count++;
      return read();
    },
    async *watch(_account, _after, signal) {
      await new Promise((done) => {
        if (signal.aborted) done();
        else signal.addEventListener("abort", done, { once: true });
      });
    },
  };
  const hub = new HubSession(client);
  t.after(() => hub.close());
  return hub;
}

test("a completed upload turns the uploading card into the file in place", async (t) => {
  const reads = { count: 0 };
  const hub = session(t, reads);
  await hub.activate("a");
  assert.equal(hub.snapshot().messages[0].summary.kind, "file_upload");
  const data = { messageId: "upload", threadId: "peer", change: NATIVE_MESSAGE_CHANGE.FILE_UPLOAD_COMPLETED };
  await hub.consume({ kind: "message.updated", data }, "a");
  assert.equal(reads.count, 1);
  const [message, ...rest] = hub.snapshot().messages;
  assert.equal(rest.length, 0);
  assert.equal(message.id, "upload");
  assert.equal(message.appMessageType, 6);
  assert.equal(message.serverId, "101");
  assert.equal(message.summary, undefined);
});

test("a notice its file removed leaves the chat", async (t) => {
  const reads = { count: 0 };
  const hub = session(t, reads, async () => {
    throw new NativeApiError(404, "message_not_found");
  });
  await hub.activate("a");
  assert.equal(hub.snapshot().messages.length, 1);
  const data = { messageId: "upload", threadId: "peer", change: NATIVE_MESSAGE_CHANGE.FILE_UPLOAD_REMOVED };
  await hub.consume({ kind: "message.updated", data }, "a");
  assert.equal(reads.count, 1);
  assert.equal(hub.snapshot().messages.length, 0);
});
