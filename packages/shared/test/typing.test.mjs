import assert from "node:assert/strict";
import { test } from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";
import { isTypingSupportedThread } from "../src/typing.ts";

test("isTypingSupportedThread allows only 1:1 personal peers", () => {
  assert.equal(isTypingSupportedThread("wxid_alice_001", "wxid_self"), true);
  assert.equal(isTypingSupportedThread("sim_mei"), true);
  assert.equal(isTypingSupportedThread("", "wxid_self"), false);
  assert.equal(isTypingSupportedThread(null), false);
  assert.equal(isTypingSupportedThread("wxid_self", "wxid_self"), false);
  assert.equal(isTypingSupportedThread("12345@chatroom"), false);
  assert.equal(isTypingSupportedThread("12345@openim"), false);
  assert.equal(isTypingSupportedThread("12345@kefu.openim"), false);
  assert.equal(isTypingSupportedThread("gh_official_001"), false);
  assert.equal(isTypingSupportedThread("filehelper"), false);
  assert.equal(isTypingSupportedThread("weixin"), false);
  assert.equal(isTypingSupportedThread("bad\npeer"), false);
});

test("setThreadTyping sends PUT without Idempotency-Key and validates active", async () => {
  const seen = [];
  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:6174",
    token: "secret-token",
    fetch: async (url, init) => {
      seen.push({
        url: String(url),
        method: init?.method,
        idempotency: new Headers(init?.headers).get("Idempotency-Key"),
        body: JSON.parse(String(init?.body)),
      });
      return Response.json({
        threadId: "wxid_peer",
        active: true,
        mode: "typing",
        delivered: true,
        status: "sent",
      });
    },
  });

  const update = await client.setThreadTyping("acct", "wxid_peer", true);
  assert.equal(update.delivered, true);
  await client.setThreadTyping("acct", "wxid_peer", false, { mode: "recording" });

  assert.deepEqual(seen, [
    {
      url: "http://127.0.0.1:6174/v1/accounts/acct/threads/wxid_peer/typing",
      method: "PUT",
      idempotency: null,
      body: { active: true },
    },
    {
      url: "http://127.0.0.1:6174/v1/accounts/acct/threads/wxid_peer/typing",
      method: "PUT",
      idempotency: null,
      body: { active: false, mode: "recording" },
    },
  ]);

  assert.throws(() => client.setThreadTyping("acct", "wxid_peer", /** @type {any} */ ("yes")), /boolean/);
});
