import test from "node:test";
import assert from "node:assert/strict";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };
test("thread folding sends the desired state without a key and lists folded chats", async () => {
  const calls = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      const parsed = new URL(url);
      if (init?.method === "PUT") {
        const threadId = decodeURIComponent(parsed.pathname.split("/").at(-2));
        calls.push({ path: parsed.pathname, key: init.headers.get("Idempotency-Key"), body: JSON.parse(init.body) });
        const kind = threadId.endsWith("@openim") ? "contact_mutation" : "group_mutation";
        return Response.json({ id: "fold", accountId: "a", kind, result: { action: "fold", targetId: threadId } });
      }
      calls.push({ path: parsed.pathname, search: parsed.search });
      return Response.json({ items: [], nextCursor: null });
    },
  });
  await client.setThreadFolded("a", "room@chatroom", true);
  // A WeCom chat's fold comes back as a contact operation.
  await client.setThreadFolded("a", "w@openim", false);
  await client.threads("a", { folded: true, limit: 5 });
  assert.deepEqual(calls, [
    { path: "/v1/accounts/a/threads/room%40chatroom/fold", key: null, body: { folded: true } },
    { path: "/v1/accounts/a/threads/w%40openim/fold", key: null, body: { folded: false } },
    { path: "/v1/accounts/a/threads", search: "?folded=true&limit=5" },
  ]);
  for (const folded of [null, 1, "true"]) assert.throws(() => client.setThreadFolded("a", "peer", folded), /boolean/);
  const wrong = new NativeWeChatClient({
    ...options,
    fetch: async () => Response.json({ id: "o", accountId: "a", kind: "group_mutation", result: { action: "pin", targetId: "peer" } }),
  });
  await assert.rejects(wrong.setThreadFolded("a", "peer", true), /identity/);
});
