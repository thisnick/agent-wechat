import test from "node:test";
import assert from "node:assert/strict";
import { NativeWeChatClient } from "../src/native-client.ts";

test("a location pin posts its coordinates and name once with the caller's key", async () => {
  const requests = [];
  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:6174",
    token: "fixture-secret",
    fetch: async (url, init) => {
      requests.push({ url: String(url), init });
      return Response.json({ id: "send_1", state: "queued" }, { status: 202 });
    },
  });
  const request = { kind: "location", threadId: "peer", latitude: 37.7749, longitude: -122.4194, name: "Ferry Pier" };
  assert.equal((await client.sendLocation("a", request, "pin-key")).id, "send_1");
  assert.match(requests[0].url, /accounts\/a\/sends$/);
  assert.equal(requests[0].init.method, "POST");
  assert.equal(requests[0].init.headers.get("Idempotency-Key"), "pin-key");
  assert.deepEqual(JSON.parse(requests[0].init.body), request);
  for (const key of ["", "x".repeat(201), "bad\nkey"]) assert.throws(() => client.sendLocation("a", request, key));
  assert.equal(requests.length, 1);
});
