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

test("a contact's private description is its own change", async () => {
  const sent = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (_url, init) => {
      sent.push(JSON.parse(init.body));
      return Response.json({ id: "op", accountId: "a", kind: "contact_mutation", state: "queued", result: { action: "update_description" } });
    },
  });
  await client.updateContact("a", "peer", { description: "Met in Lisbon", expectedVersion: "v" });
  await client.updateContact("a", "peer", { description: null, expectedVersion: "v" });
  assert.deepEqual(sent, [
    { description: "Met in Lisbon", expectedVersion: "v" },
    { description: null, expectedVersion: "v" },
  ]);
});

test("a contact's remark image is read, set and removed", async () => {
  const calls = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      calls.push([init.method ?? "GET", new URL(url).pathname]);
      return init.method ? Response.json({ id: "peer" }) : new Response(new Uint8Array([1, 2]), { headers: { "content-type": "image/jpeg", etag: '"r1"' } });
    },
  });
  const image = await client.contactRemarkImage("a", "peer");
  assert.deepEqual([[...image.bytes], image.contentType, image.etag], [[1, 2], "image/jpeg", '"r1"']);
  assert.equal((await client.setContactRemarkImage("a", "peer", new Uint8Array([3]), "image/png")).id, "peer");
  assert.equal((await client.removeContactRemarkImage("a", "peer")).id, "peer");
  const path = "/v1/accounts/a/contacts/peer/remark-image";
  assert.deepEqual(calls, [
    ["GET", path],
    ["PUT", path],
    ["DELETE", path],
  ]);
});
