import assert from "node:assert/strict";
import { test } from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";

test("markUnread puts the mark with no body and no idempotency key", async () => {
  const requests = [];
  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:6174",
    token: "secret-token",
    fetch: async (url, init) => {
      requests.push({ url: String(url), init });
      return Response.json({ threadId: "1@chatroom", markedUnread: true, readStateVersion: "v2", remoteSync: "accepted", serviceCode: 0 });
    },
  });
  const mark = await client.markUnread("a", "1@chatroom");
  assert.equal(mark.remoteSync, "accepted");
  const [{ url, init }] = requests;
  assert.equal(url, "http://127.0.0.1:6174/v1/accounts/a/threads/1%40chatroom/unread-mark");
  assert.equal(init.method, "PUT");
  assert.equal(init.body, undefined);
  assert.equal(new Headers(init.headers).get("Idempotency-Key"), null);
});
