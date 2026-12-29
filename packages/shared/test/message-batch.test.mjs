import test from "node:test";
import assert from "node:assert/strict";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };
test("messagesBatch posts messageIds to the batch route and checks identities and bounds", async () => {
  const calls = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init = {}) => {
      calls.push({ url: String(url), method: init.method, body: JSON.parse(init.body) });
      return new Response(
        JSON.stringify({
          items: [
            { id: "m2", accountId: "acct1", threadId: "t1" },
            { id: "m1", accountId: "acct1", threadId: "t1" },
          ],
          missingIds: ["missing"],
          sourceGeneration: "g1",
          coverage: { partial: false },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    },
  });
  const result = await client.messagesBatch("acct1", { messageIds: ["m2", "m1"] });
  assert.deepEqual(result.missingIds, ["missing"]);
  assert.deepEqual(
    result.items.map((m) => m.id),
    ["m2", "m1"],
  );
  assert.equal(calls.length, 1);
  assert.equal(calls[0].method, "POST");
  assert.equal(calls[0].url, "http://127.0.0.1:6174/v1/accounts/acct1/messages/batch");
  assert.deepEqual(calls[0].body, { messageIds: ["m2", "m1"] });
  await assert.rejects(client.messagesBatch("acct1", { messageIds: [] }), /1 to 100/);
  await assert.rejects(client.messagesBatch("acct1", { messageIds: Array.from({ length: 101 }, (_, i) => `m${i}`) }), /1 to 100/);
  await assert.rejects(client.messagesBatch("acct1", { messageIds: [""] }), /Invalid native resource ID/);
  assert.equal(calls.length, 1);
});

test("messagesBatch refuses messages of another account", async () => {
  const client = new NativeWeChatClient({
    ...options,
    fetch: async () =>
      new Response(
        JSON.stringify({
          items: [{ id: "m1", accountId: "other", threadId: "t1" }],
          missingIds: [],
          sourceGeneration: "g1",
          coverage: { partial: false },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
  });
  await assert.rejects(client.messagesBatch("acct1", { messageIds: ["m1"] }), /Invalid native message identity/);
});
