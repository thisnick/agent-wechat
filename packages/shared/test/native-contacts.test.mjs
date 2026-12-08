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
