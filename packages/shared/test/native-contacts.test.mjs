import test from "node:test";
import assert from "node:assert/strict";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };
test("contact search sends a WeCom member's group only when one is given", async () => {
  const bodies = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      assert.equal(new URL(url).pathname, "/v1/accounts/a/search/contacts");
      bodies.push(JSON.parse(init.body));
      return Response.json({ displayName: "Ann", recipientRef: "ref", expiresAt: 1, source: "wecom", request: null, contactId: null });
    },
  });
  await client.searchContacts("a", "wxid_example");
  const found = await client.searchContacts("a", { query: "member@openim", groupId: "team@chatroom" });
  assert.equal(found.source, "wecom");
  assert.deepEqual(bodies, [{ query: "wxid_example" }, { query: "member@openim", groupId: "team@chatroom" }]);
});
test("starring and blocking send their field with no key and expect their own operation", async () => {
  const calls = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      const body = init.body ? JSON.parse(init.body) : null;
      calls.push({
        path: new URL(url).pathname,
        search: new URL(url).search,
        method: init.method ?? "GET",
        body,
        key: new Headers(init.headers).get("Idempotency-Key"),
      });
      const action = body?.starred !== undefined ? "star" : "block";
      return Response.json(
        init.method === "PATCH" ? { id: "op", accountId: "a", kind: "contact_mutation", state: "queued", result: { action } } : { items: [] },
      );
    },
  });
  await client.updateContact("a", "peer", { starred: true, expectedVersion: "v" });
  await client.updateContact("a", "peer", { blocked: false, expectedVersion: "v" });
  await client.contacts("a", { blocked: true });
  assert.deepEqual(
    calls.map((c) => [c.method, c.path, c.search, c.body, c.key]),
    [
      ["PATCH", "/v1/accounts/a/contacts/peer", "", { starred: true, expectedVersion: "v" }, null],
      ["PATCH", "/v1/accounts/a/contacts/peer", "", { blocked: false, expectedVersion: "v" }, null],
      ["GET", "/v1/accounts/a/contacts", "?blocked=true", null, null],
    ],
  );
  // A remark operation can't stand for a star.
  const wrong = new NativeWeChatClient({
    ...options,
    fetch: async () => Response.json({ id: "op", accountId: "a", kind: "contact_mutation", state: "queued", result: { action: "update_remark" } }),
  });
  await assert.rejects(wrong.updateContact("a", "peer", { starred: true, expectedVersion: "v" }), /identity is invalid/);
});
