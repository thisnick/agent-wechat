import test from "node:test";
import assert from "node:assert/strict";
import { NativeWeChatClient } from "../src/native-client.ts";
const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };
test("recall sends an exact decimal identity and caller key once without cancelling its operation", async () => {
  const requests = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      requests.push({ url: String(url), init });
      return Response.json({ id: "recall_operation", accountId: "a", kind: "message_recall", state: "queued", result: {} });
    },
  });
  await client.recallMessage("a", "msg/source?=", "18446744073709551614", "stable-recall-key");
  assert.equal(requests.length, 1);
  assert.match(requests[0].url, /messages\/msg%2Fsource%3F%3D\/recall$/);
  assert.equal(requests[0].init.headers.get("Idempotency-Key"), "stable-recall-key");
  assert.deepEqual(JSON.parse(requests[0].init.body), { serverId: "18446744073709551614" });
  for (const serverId of ["0", "01", "9007199254740993.0", 9007199254740992, "18446744073709551616"])
    await assert.rejects(client.recallMessage("a", "m", serverId, "key"));
  for (const key of ["", "x".repeat(201), "bad\r\nkey"]) await assert.rejects(client.recallMessage("a", "m", "3", key));
  assert.equal(requests.length, 1);
});
test("batch recall sends each exact target once and returns one operation per message", async () => {
  const requests = [];
  const operation = (index, changes) => ({ id: `o${index}`, accountId: "a", kind: "message_recall", state: "queued", ...changes });
  let items = [operation(1), operation(2)];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      requests.push({ url: String(url), init });
      return Response.json({ items });
    },
  });
  const messages = [
    { messageId: "m1", serverId: "18446744073709551614" },
    { messageId: "m2", serverId: "7" },
  ];
  assert.deepEqual(await client.recallMessages("a", messages, "stable"), { items });
  assert.match(requests[0].url, /accounts\/a\/messages\/recall$/);
  assert.equal(requests[0].init.headers.get("Idempotency-Key"), "stable");
  assert.deepEqual(JSON.parse(requests[0].init.body), { messages });
  for (const invalid of [[], Array(101).fill(messages[0]), [{ messageId: "m", serverId: "0" }], [{ messageId: "", serverId: "1" }]])
    await assert.rejects(client.recallMessages("a", invalid, "key"));
  await assert.rejects(client.recallMessages("a", messages, ""));
  assert.equal(requests.length, 1);
  for (const wrong of [[operation(1)], [operation(1), operation(2, { accountId: "other" })]]) {
    items = wrong;
    await assert.rejects(client.recallMessages("a", messages, "key"), /operation identity/);
  }
});
test("recall transport rejects foreign operation identities and does not retry a lost response", async () => {
  for (const operation of [
    { id: "o", accountId: "other", kind: "message_recall", state: "queued" },
    { id: "o", accountId: "a", kind: "login", state: "queued" },
  ]) {
    const client = new NativeWeChatClient({ ...options, fetch: async () => Response.json(operation) });
    await assert.rejects(client.recallMessage("a", "m", "3", "key"), /operation identity/);
  }
  let attempts = 0;
  const client = new NativeWeChatClient({
    ...options,
    fetch: async () => {
      attempts++;
      throw Error("lost response");
    },
  });
  await assert.rejects(client.recallMessage("a", "m", "3", "key"), /lost response/);
  assert.equal(attempts, 1);
});

test("a batch refused as too late names the late messages", async () => {
  const refuse = (expired) =>
    new NativeWeChatClient({
      baseUrl: "http://127.0.0.1:1",
      token: "t",
      fetch: async () => Response.json({ error: { code: "recall_window_expired", expired } }, { status: 409 }),
    });
  const messages = [{ messageId: "m", serverId: "1" }];
  const late = [{ messageId: "m", limit: "within_2_minutes" }];
  const failure = (expired) =>
    refuse(expired)
      .recallMessages("a", messages, "key")
      .catch((error) => error);
  const error = await failure(late);
  assert.equal(error.code, "recall_window_expired");
  assert.deepEqual(error.expired, late);
  for (const bad of [undefined, [], "m", [null], [{ messageId: 1, limit: "x" }]]) {
    const other = await failure(bad);
    assert.equal(other.code, "recall_window_expired");
    assert.equal(other.expired, undefined);
  }
});
