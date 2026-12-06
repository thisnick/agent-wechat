import test from "node:test";
import assert from "node:assert/strict";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };

test("Group Note sends use the typed send route and the caller key exactly once", async () => {
  const calls = [];
  const request = { kind: "group_note", threadId: "room@chatroom", joinMessageId: "msg/opaque", text: "Alex 饺子" };
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      calls.push({ url: String(url), init });
      return Response.json({ id: "send-note", state: "queued" });
    },
  });
  const receipt = await client.sendGroupNote("a", request, "note-key");
  assert.equal(receipt.id, "send-note");
  assert.equal(calls.length, 1);
  assert.match(calls[0].url, /\/accounts\/a\/sends$/);
  assert.equal(calls[0].init.headers.get("Idempotency-Key"), "note-key");
  assert.deepEqual(JSON.parse(calls[0].init.body), request);
  for (const key of ["", "x".repeat(201), "bad\nkey"]) assert.throws(() => client.sendGroupNote("a", request, key));
});
