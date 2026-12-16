import assert from "node:assert/strict";
import { test } from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";

function fixture(respond) {
  return new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:1/",
    token: "fixture",
    fetch: async (url, init = {}) => {
      assert.equal(new URL(url).pathname, "/v1/accounts/me/profile/avatar");
      return respond(init);
    },
  });
}

test("setOwnAvatar posts the new image once without downloading a previous picture", async () => {
  const requests = [];
  const client = fixture((init) => {
    requests.push(init.method);
    assert.deepEqual(JSON.parse(init.body), { jpeg: "YQ==" });
    return Response.json({ accepted: true });
  });
  assert.deepEqual(await client.setOwnAvatar("me", { jpeg: "YQ==" }), { accepted: true });
  assert.deepEqual(requests, ["POST"]);
});

test("an unconfirmed avatar write is never replayed", async () => {
  let attempts = 0;
  const client = fixture(() => {
    attempts++;
    return Response.json({ accepted: false });
  });
  await assert.rejects(client.setOwnAvatar("me", { jpeg: "YQ==" }), /unconfirmed/);
  assert.equal(attempts, 1);
});

test("getOwnAvatar returns the original response bytes", async () => {
  const data = new Uint8Array([255, 216, 255, 217]);
  const client = fixture(() => new Response(data, { headers: { "content-type": "application/octet-stream" } }));
  assert.deepEqual(await client.getOwnAvatar("me"), data);
});

test("setOwnAvatar preserves the PNG field without a JPEG conversion", async () => {
  const client = fixture((init) => {
    assert.equal(init.method, "POST");
    assert.deepEqual(JSON.parse(init.body), { png: "iVBORw==" });
    return Response.json({ accepted: true });
  });
  assert.deepEqual(await client.setOwnAvatar("me", { png: "iVBORw==" }), { accepted: true });
});
