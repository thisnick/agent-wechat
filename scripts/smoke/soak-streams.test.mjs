import assert from "node:assert/strict";
import { createServer } from "node:http";
import test from "node:test";
import { waitFor } from "./soak-harness.mjs";
import { StreamClient, streamFindings } from "./soak-streams.mjs";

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
    response.write('id: 8\ndata: {"cursor":"8","kind":"job.upd');
    response.write('ated"}\n\nid: 9\ndata: {"cursor":"9","kind":"message.committed"}\n\n');
  }
  await waitFor("both events", () => reading.reached("9"));
  assert.deepEqual(reading.events, [
    { cursor: "8", kind: "job.updated" },
    { cursor: "9", kind: "message.committed" },
  ]);
  assert.deepEqual(waiting.events, []);
  waiting.resume();
  await waitFor("the waiting client", () => waiting.reached("9"));
  assert.deepEqual(waiting.events, reading.events);
  for (const response of responses) response.end();
  await waitFor("closed streams", () => reading.closed && waiting.closed);
});

test("only a replaced progress report may be missing from the stored events", () => {
  const event = (cursor, kind = "message.committed") => ({ cursor: String(cursor), kind });
  const stored = [event(8), event(10), event(11)];
  assert.deepEqual(streamFindings([event(8), event(9, "job.updated"), event(10), event(11), event(12)], stored), []);
  assert.deepEqual(streamFindings([event(8), event(9), event(10), event(11)], stored), ["event 9 (message.committed) came but isn't stored"]);
  assert.deepEqual(streamFindings([event(8), event(11), event(10)], stored), ["event 10 came after event 11"]);
  assert.deepEqual(streamFindings([event(8), event(11)], stored), ["event 10 (message.committed) never came"]);
});
