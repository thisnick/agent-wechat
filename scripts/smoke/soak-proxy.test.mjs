import assert from "node:assert/strict";
import { createServer } from "node:http";
import test from "node:test";
import { FlakyProxy } from "./soak-proxy.mjs";

test("the proxy passes, cuts and restores connections, and counts them", async (t) => {
  const server = createServer((_, response) => response.end("answer"));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const proxy = await new FlakyProxy(`127.0.0.1:${server.address().port}`).listen();
  t.after(async () => {
    await proxy.close();
    server.close();
  });
  const get = async () => (await fetch(`http://${proxy.address}/`, { headers: { Connection: "close" } })).text();

  assert.equal(await get(), "answer");
  assert.equal(proxy.attempts, 1);
  proxy.cut();
  await assert.rejects(get);
  proxy.restore();
  assert.equal(await get(), "answer");
  // The request arrives, and its answer never does.
  proxy.dropReplies(1);
  await assert.rejects(get);
  assert.equal(await get(), "answer");
});
