import test from "node:test";
import assert from "node:assert/strict";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };

test("media batches post one media_batch send with the caller's key", async () => {
  let sent;
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      assert.equal(new URL(url).pathname, "/v1/accounts/a/sends");
      assert.equal(init.headers.get("Idempotency-Key"), "batch-key");
      sent = JSON.parse(init.body);
      return Response.json({ id: "batch-job", kind: "send_batch", state: "queued" }, { status: 202 });
    },
  });
  const items = [
    { kind: "image", sourceId: "one" },
    { kind: "video", sourceId: "two" },
    { kind: "image", sourceId: "three" },
  ];
  const job = await client.sendMediaBatch("a", { threadId: "peer", asSet: true, items }, "batch-key");
  assert.equal(job.kind, "send_batch");
  assert.deepEqual(sent, { threadId: "peer", asSet: true, items, kind: "media_batch" });
  assert.throws(() => client.sendMediaBatch("a", { threadId: "peer", items }, ""), /idempotency key/);
});
