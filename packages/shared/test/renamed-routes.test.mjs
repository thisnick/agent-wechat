import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError, NativeWeChatClient } from "../src/native-client.ts";
const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };
test("a hub from before the rename is asked at the older job and operation paths", async () => {
  const requests = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      const path = new URL(url).pathname;
      requests.push(`${init.method ?? "GET"} ${path}`);
      // An older hub has no media-jobs or account-operations route, so its router answers 404 with no body.
      if (/\/(media-jobs|account-operations)\//.test(path)) return new Response(null, { status: 404 });
      return Response.json({ id: path.split("/").pop(), state: "queued" });
    },
  });
  assert.equal((await client.job("a", "job_1")).id, "job_1");
  // Once the hub has shown it predates the rename, later requests go straight to the older paths.
  assert.equal((await client.cancelOperation("a", "op_1")).id, "op_1");
  assert.deepEqual(requests, ["GET /v1/accounts/a/media-jobs/job_1", "GET /v1/accounts/a/jobs/job_1", "DELETE /v1/accounts/a/operations/op_1"]);
});

test("a missing job on a current hub is reported, not asked again at the older path", async () => {
  const requests = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url) => {
      requests.push(new URL(url).pathname);
      return Response.json({ error: { code: "not_found" } }, { status: 404 });
    },
  });
  await assert.rejects(client.job("a", "job_missing"), (error) => error instanceof NativeApiError && error.code === "not_found");
  assert.deepEqual(requests, ["/v1/accounts/a/media-jobs/job_missing"]);
});
