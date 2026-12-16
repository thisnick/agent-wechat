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

test("photo, video, voice, media batch and sticker sends forward optional quote references", async () => {
  const sent = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      assert.equal(new URL(url).pathname, "/v1/accounts/a/sends");
      sent.push({ key: init.headers.get("Idempotency-Key"), body: JSON.parse(init.body) });
      return Response.json({ id: `job-${sent.length}`, kind: "send", state: "queued" }, { status: 202 });
    },
  });
  const quote = { messageId: "msg_1", serverId: "9000000000000000101" };
  const quoteMsgOnly = { messageId: "msg_1" };
  const quoteSrvOnly = { serverId: "9000000000000000101" };
  await client.sendMedia(
    "a",
    {
      threadId: "peer",
      kind: "image",
      sourceId: "src-1",
      standardSourceId: null,
      thumbnailSourceId: null,
      playSeconds: null,
      durationMs: null,
      quote,
    },
    "img-q",
  );
  await client.sendMedia(
    "a",
    {
      threadId: "peer",
      kind: "voice",
      sourceId: "src-voice",
      standardSourceId: null,
      thumbnailSourceId: null,
      playSeconds: null,
      durationMs: null,
      quote: quoteMsgOnly,
    },
    "voice-q",
  );
  await client.sendMediaBatch(
    "a",
    {
      threadId: "peer",
      asSet: true,
      quote: quoteSrvOnly,
      items: [
        { kind: "image", sourceId: "one" },
        { kind: "video", sourceId: "two" },
        { kind: "image", sourceId: "three" },
      ],
    },
    "batch-q",
  );
  await client.sendSticker(
    "a",
    {
      kind: "sticker",
      threadId: "peer",
      source: { kind: "saved", stickerId: "0123456789abcdef0123456789abcdef" },
      quote: quoteSrvOnly,
    },
    "sticker-q",
  );
  assert.deepEqual(
    sent.map((entry) => ({ key: entry.key, kind: entry.body.kind, quote: entry.body.quote })),
    [
      { key: "img-q", kind: "image", quote },
      { key: "voice-q", kind: "voice", quote: quoteMsgOnly },
      { key: "batch-q", kind: "media_batch", quote: quoteSrvOnly },
      { key: "sticker-q", kind: "sticker", quote: quoteSrvOnly },
    ],
  );
});
