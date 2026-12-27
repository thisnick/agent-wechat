import assert from "node:assert/strict";
import { createServer } from "node:http";
import test from "node:test";
import { waitFor } from "./soak-harness.mjs";
import { StreamClient } from "./soak-streams.mjs";

test("a stream client reads cursors in order, across pieces and while others wait", async (t) => {
  const responses = [];
  const server = createServer((request, response) => {
    assert.equal(request.url, "/v1/accounts/one/events/stream?after=7");
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    response.write(": connected\n\n");
    responses.push(response);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => {
    server.closeAllConnections();
    server.close();
  });
  const endpoint = `http://127.0.0.1:${server.address().port}`;
  const [reading, waiting] = await Promise.all([1, 2].map(() => new StreamClient().open(endpoint, "token", "one", "7")));
  waiting.pause();
  for (const response of responses) {
    response.write("id: 8\ndata: {}\n\nid: ");
    response.write("9\ndata: {}\n\n");
  }
  await waitFor("both events", () => reading.cursors.length === 2);
  assert.deepEqual(reading.cursors, ["8", "9"]);
  assert.deepEqual(waiting.cursors, []);
  waiting.resume();
  await waitFor("the waiting client", () => waiting.cursors.length === 2);
  assert.deepEqual(waiting.cursors, reading.cursors);
  for (const response of responses) response.end();
  await waitFor("closed streams", () => reading.closed && waiting.closed);
});
