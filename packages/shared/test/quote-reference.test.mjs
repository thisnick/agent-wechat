import assert from "node:assert/strict";
import test from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };

test("sendText accepts messageId-only, serverId-only, and both quote references and rejects empty or malformed references", async () => {
  const requests = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (_url, init) => {
      requests.push(JSON.parse(init.body));
      return Response.json({ id: `quoted-${requests.length}`, state: "queued" });
    },
  });

  const both = { messageId: "opaque/source?=1", serverId: "18446744073709551615" };
  const msgOnly = { messageId: "opaque/source?=1" };
  const srvOnly = { serverId: "18446744073709551615" };

  await client.sendText("a", "peer", "Reply", "both-direct", both);
  await client.sendText("a", "peer", "Reply", "msg-direct", msgOnly);
  await client.sendText("a", "peer", "Reply", "srv-direct", srvOnly);
  await client.sendText("a", "room@chatroom", "Reply", "msg-opts", { quote: msgOnly, mentions: { all: true } });
  await client.sendText("a", "room@chatroom", "Reply", "srv-opts", { quote: srvOnly, mentions: { userIds: ["member_a"] } });

  assert.deepEqual(requests, [
    { kind: "text", threadId: "peer", text: "Reply", quote: both },
    { kind: "text", threadId: "peer", text: "Reply", quote: msgOnly },
    { kind: "text", threadId: "peer", text: "Reply", quote: srvOnly },
    { kind: "text", threadId: "room@chatroom", text: "Reply", quote: msgOnly, mentions: { all: true } },
    { kind: "text", threadId: "room@chatroom", text: "Reply", quote: srvOnly, mentions: { userIds: ["member_a"] } },
  ]);

  for (const invalid of [
    null,
    [],
    { messageId: undefined, serverId: undefined },
    { messageId: "" },
    { serverId: "" },
    { messageId: "", serverId: "42" },
    { messageId: "source", serverId: "" },
    { messageId: null, serverId: "42" },
    { messageId: "source", serverId: null },
    { messageId: "source", serverId: 9007199254740992 },
    ...["0", "01", "-1", "1.0", "18446744073709551616"].flatMap((serverId) => [{ messageId: "source", serverId }, { serverId }]),
    { ...both, content: "caller-selected source" },
    { ...srvOnly, threadId: "another-chat" },
  ]) {
    assert.throws(() => client.sendText("a", "peer", "Reply", "bad-direct", invalid), /quote message identity/);
  }
  for (const invalid of [{ quote: {} }, { quote: null }, { quote: { messageId: "" } }, { quote: { serverId: "0" } }]) {
    assert.throws(() => client.sendText("a", "room@chatroom", "Reply", "bad-opts", { ...invalid, mentions: { all: true } }), /quote message identity/);
  }
  assert.equal(requests.length, 5);
});

test("sendText accepts valid quote.partial selections and rejects malformed partial fields", async () => {
  const requests = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (_url, init) => {
      requests.push(JSON.parse(init.body));
      return Response.json({ id: `partial-${requests.length}`, state: "queued" });
    },
  });

  const base = { messageId: "opaque/source?=1", serverId: "101" };
  await client.sendText("a", "peer", "Reply 1", "p-1", { ...base, partial: { text: "Tuesday" } });
  await client.sendText("a", "peer", "Reply 2", "p-2", { ...base, partial: { text: "Tuesday", occurrence: 1 } });

  assert.deepEqual(requests, [
    { kind: "text", threadId: "peer", text: "Reply 1", quote: { ...base, partial: { text: "Tuesday" } } },
    { kind: "text", threadId: "peer", text: "Reply 2", quote: { ...base, partial: { text: "Tuesday", occurrence: 1 } } },
  ]);

  for (const partial of [
    null,
    "",
    {},
    { text: "" },
    { text: "a".repeat(16385) },
    { text: "bad\u0000char" },
    { text: "ok", occurrence: -1 },
    { text: "ok", occurrence: 1.5 },
    { text: "ok", occurrence: "0" },
    { text: "ok", extra: true },
  ]) {
    assert.throws(() => client.sendText("a", "peer", "Reply", "bad-partial", { ...base, partial }), /quote message identity/);
  }
  assert.equal(requests.length, 2);
});
