import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { activeBatchSuppressedIds, MediaOutbox, pendingMediaCommitted } from "../src/media-outbox.ts";

const storage = () => {
  let value = [];
  return {
    read: () => value,
    write: (next) => {
      value = next;
    },
  };
};
const job = (state = "accepted", accountId = "a") => ({
  id: "job-1",
  accountId,
  kind: "send",
  state,
  phase: "completed",
  retryable: false,
  result: {},
});
const file = () => new File(["fixture"], "note.txt", { type: "text/plain" });
const deferred = () => {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
};
async function eventually(condition) {
  for (let index = 0; index < 100; index++) {
    if (condition()) return;
    await new Promise((done) => setTimeout(done, 10));
  }
  assert.ok(condition());
}

test("an uncertain media admission checks the same key without resubmitting", async (t) => {
  let submissions = 0,
    lookup;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async () => {
        submissions++;
        throw new Error("lost response");
      },
      sendByKey: async (account, key) => {
        lookup = { account, key };
        return job();
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());
  await outbox.send("mei", file(), "file");
  const pending = outbox.snapshot()[0];
  assert.equal(pending.uncertain, true);
  await outbox.check(pending.key);
  assert.deepEqual(lookup, { account: "a", key: pending.key });
  assert.equal(submissions, 1);
  assert.equal(outbox.snapshot()[0].job.state, "accepted");
});
test("reload recovers only receipt metadata and does not upload or send again", async (t) => {
  const saved = storage();
  let submissions = 0,
    lookups = 0;
  const client = {
    upload: async () => ({ id: "source-1" }),
    sendMedia: async () => {
      submissions++;
      return job();
    },
    job: async () => {
      lookups++;
      return job();
    },
  };
  const first = new MediaOutbox(client, "a", saved);
  await first.send("mei", file(), "file");
  first.close();
  const reopened = new MediaOutbox(client, "a", saved);
  t.after(() => reopened.close());
  await eventually(() => lookups === 1);
  assert.equal(submissions, 1);
  assert.equal(saved.read()[0].sourceId, "source-1");
  assert.equal("bytes" in saved.read()[0], false);
});
test("original video keeps its quality and key through uncertain admission and reload", async (t) => {
  const saved = storage();
  const selected = new File(["synthetic MOV"], "camera.mov", { type: "video/quicktime" });
  const submissions = [],
    uploads = [],
    lookups = [];
  const client = {
    upload: async (account, bytes, name, mime) => {
      uploads.push({ account, bytes, name, mime });
      return { id: "mov-source" };
    },
    sendMedia: async (account, request, key) => {
      submissions.push({ account, request, key });
      throw new Error("lost response");
    },
    sendByKey: async (account, key) => {
      lookups.push({ account, key });
      return job();
    },
  };
  const first = new MediaOutbox(client, "a", saved);
  await first.send("mei", selected, "video", "original");
  const pending = first.snapshot()[0];
  assert.equal(pending.videoQuality, "original");
  assert.equal(pending.uncertain, true);
  assert.equal(submissions[0].request.videoQuality, "original");
  assert.equal(submissions[0].request.kind, "video");
  assert.equal(submissions[0].request.sourceId, "mov-source");
  assert.equal(submissions[0].key, pending.key);
  assert.equal(uploads[0].bytes, selected, "File/Blob sources are uploaded without a full in-memory copy");
  assert.equal(uploads[0].mime, "video/quicktime");
  first.close();
  const reopened = new MediaOutbox(client, "a", saved);
  t.after(() => reopened.close());
  await eventually(() => reopened.snapshot()[0].job?.state === "accepted");
  assert.deepEqual(lookups, [{ account: "a", key: pending.key }]);
  assert.equal(reopened.snapshot()[0].videoQuality, "original");
  assert.equal(submissions.length, 1);
  assert.equal(uploads.length, 1);
});
test("normal video is the default and mixed attachments do not receive video quality", async (t) => {
  const requests = [];
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async (_account, request) => {
        requests.push(request);
        return job();
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());
  await outbox.send("mei", file(), "video");
  await outbox.send("mei", file(), "file", "original");
  assert.equal(requests[0].videoQuality, "normal");
  assert.equal("videoQuality" in requests[1], false);
  assert.equal("imageQuality" in requests[1], false);
  assert.equal("videoQuality" in outbox.snapshot()[1], false);
});
test("original images ask for the full-resolution copy and standard images keep the default request", async (t) => {
  const saved = storage(),
    requests = [];
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async (_account, request) => {
        requests.push(request);
        return job();
      },
    },
    "a",
    saved,
  );
  t.after(() => outbox.close());
  const photo = () => new File(["synthetic JPEG"], "photo.jpg", { type: "image/jpeg" });
  await outbox.send("mei", photo(), "image", "original");
  await outbox.send("mei", photo(), "image");
  assert.equal(requests[0].imageQuality, "original");
  assert.equal("videoQuality" in requests[0], false);
  assert.equal("imageQuality" in requests[1], false, "standard is the hub's default, so it is not named");
  assert.equal(saved.read()[0].imageQuality, "original");
  assert.equal("imageQuality" in saved.read()[1], false);
});
test("late upload cancellation cannot submit an attachment", async (t) => {
  const late = deferred();
  let submissions = 0;
  const outbox = new MediaOutbox(
    {
      upload: () => late.promise,
      sendMedia: async () => {
        submissions++;
        return job();
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());
  const send = outbox.send("mei", file(), "file");
  await outbox.cancel(outbox.snapshot()[0].key);
  late.resolve({ id: "source-1" });
  await send;
  assert.equal(submissions, 0);
  assert.deepEqual(outbox.snapshot(), [], "a cancelled upload leaves nothing behind");
});
test("a receipt from another account is never installed", async (t) => {
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async () => job("accepted", "b"),
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());
  await outbox.send("mei", file(), "file");
  assert.equal(outbox.snapshot()[0].job, undefined);
  assert.equal(outbox.snapshot()[0].uncertain, true);
});
test("needs-review media cannot be retried", async (t) => {
  let retries = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async () => ({ ...job("needs_review"), retryable: true }),
      retryJob: async () => {
        retries++;
        return job();
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());
  await outbox.send("mei", file(), "file");
  await outbox.retry(outbox.snapshot()[0].key);
  assert.equal(retries, 0);
});

test("image preparation failures explain the error without resending", async (t) => {
  for (const [reason, explanation] of [
    ["image_decode_limit", /Resize it or send it as a file/],
    ["image_decode_failed", /Try exporting it as JPEG or PNG/],
  ]) {
    let submissions = 0;
    const saved = storage();
    const client = {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async () => {
        submissions++;
        return { ...job("failed"), reason };
      },
      job: async () => ({ ...job("failed"), reason }),
    };
    const first = new MediaOutbox(client, "a", saved);
    await first.send("mei", new File(["image"], "photo.jpg", { type: "image/jpeg" }), "image");
    assert.match(first.snapshot()[0].error, explanation);
    first.close();
    const reopened = new MediaOutbox(client, "a", saved);
    t.after(() => reopened.close());
    await reopened.check(reopened.snapshot()[0].key);
    assert.match(reopened.snapshot()[0].error, explanation);
    assert.equal(reopened.snapshot()[0].uncertain, false);
    assert.equal(submissions, 1);
  }
});

const acceptedJob = (messageIds, extra = {}) => ({ ...job(), result: { messageIds }, ...extra });
/** An outbox holding one saved receipt, whose message loads are recorded. */
function withReceipt(t, item, { client = {}, load = async () => {} } = {}) {
  const saved = storage();
  saved.write([{ key: "k", threadId: "mei", name: "photo.jpg", kind: "image", size: 1, stage: "job", sourceId: "s", ...item }]);
  const loads = [];
  const outbox = new MediaOutbox({ job: async () => item.job, ...client }, "a", saved, async (id) => {
    loads.push(id);
    return load(id);
  });
  t.after(() => outbox.close());
  return { outbox, saved, loads };
}
test("an accepted receipt is removed only after every message is loaded", async (t) => {
  const second = deferred();
  const { outbox, saved, loads } = withReceipt(
    t,
    { job: acceptedJob(["m1", "m2"]) },
    {
      load: (id) => (id === "m2" ? second.promise : undefined),
    },
  );
  await eventually(() => loads.length === 2);
  assert.equal(outbox.snapshot().length, 1);
  second.resolve();
  await eventually(() => outbox.snapshot().length === 0);
  assert.deepEqual(loads, ["m1", "m2"]);
  assert.deepEqual(saved.read(), [], "a reload can't bring the receipt back");
});
test("a sent attachment's receipt goes once the send is accepted and its message loads", async (t) => {
  const saved = storage(),
    loads = [];
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async () => ({ ...job("running"), phase: "uploading" }),
      job: async () => acceptedJob(["m1"]),
    },
    "a",
    saved,
    async (id) => void loads.push(id),
  );
  t.after(() => outbox.close());
  await outbox.send("mei", file(), "file");
  assert.equal(outbox.snapshot()[0].job.state, "running");
  await eventually(() => outbox.snapshot().length === 0);
  assert.deepEqual(loads, ["m1"]);
});
test("a failed message lookup keeps the receipt without an error and is tried again", async (t) => {
  let found = false;
  const { outbox, loads } = withReceipt(
    t,
    { job: acceptedJob(["m1"]) },
    {
      load: async () => {
        if (!found) throw new Error("not found");
      },
    },
  );
  await eventually(() => loads.length === 1);
  assert.equal(outbox.snapshot()[0].error, undefined);
  found = true;
  await eventually(() => outbox.snapshot().length === 0);
});
test("Check status loads an accepted receipt's message without waiting for the next attempt", async (t) => {
  let found = false;
  const { outbox, loads } = withReceipt(
    t,
    { job: acceptedJob(["m1"]) },
    {
      load: async () => {
        if (!found) throw new Error("not found");
      },
    },
  );
  await eventually(() => loads.length === 1);
  found = true;
  await outbox.check("k");
  assert.deepEqual(outbox.snapshot(), []);
});
test("a receipt accepted before the hub saves its message waits for the message ID", async (t) => {
  let current = acceptedJob([]);
  const { outbox, loads } = withReceipt(t, { job: current }, { client: { job: async () => current } });
  await new Promise((done) => setTimeout(done, 50));
  assert.equal(outbox.snapshot().length, 1);
  assert.deepEqual(loads, []);
  current = acceptedJob(["m1"]);
  await eventually(() => outbox.snapshot().length === 0);
  assert.deepEqual(loads, ["m1"]);
});
test("only accepted receipts are removed, even when they name messages", async (t) => {
  for (const state of ["needs_review", "failed", "partial", "unsupported"]) {
    const { outbox, loads } = withReceipt(t, { job: acceptedJob(["m1"], { state }) });
    await new Promise((done) => setTimeout(done, 20));
    assert.equal(outbox.snapshot().length, 1, state);
    assert.deepEqual(loads, [], state);
  }
});
test("closing while a message loads leaves the saved receipt", async (t) => {
  const late = deferred();
  const { outbox, saved, loads } = withReceipt(t, { job: acceptedJob(["m1"]) }, { load: () => late.promise });
  await eventually(() => loads.length === 1);
  outbox.close();
  late.resolve();
  await new Promise((done) => setTimeout(done, 20));
  assert.equal(saved.read().length, 1);
});
test("storage keeps the 50 most recent receipts", async (t) => {
  const saved = storage();
  const outbox = new MediaOutbox(
    {
      upload: async () => {
        throw new Error("offline");
      },
    },
    "a",
    saved,
  );
  t.after(() => outbox.close());
  for (let index = 0; index < 51; index++) await outbox.send("mei", new File(["x"], `${index}.txt`), "file");
  assert.equal(saved.read().length, 50);
  assert.equal(saved.read()[0].name, "1.txt");
  outbox.dismiss(outbox.snapshot()[50].key);
  assert.equal(saved.read().length, 50);
});
test("a failed status check on an accepted receipt still loads its message", async (t) => {
  const { outbox, loads } = withReceipt(
    t,
    { job: acceptedJob(["m1"]) },
    {
      client: {
        job: async () => {
          throw new Error("offline");
        },
      },
    },
  );
  await eventually(() => outbox.snapshot().length === 0);
  assert.deepEqual(loads, ["m1"]);
});
test("a send leaves once the hub confirms the cancel, and not before", async (t) => {
  let state = "running";
  const running = { ...job("running"), phase: "uploading" };
  const { outbox, saved } = withReceipt(
    t,
    { job: running },
    {
      client: {
        job: async () => ({ ...job(state), cancelRequested: true }),
        cancelJob: async () => ({ ...running, cancelRequested: true }),
      },
    },
  );
  await outbox.cancel("k");
  assert.equal(outbox.snapshot()[0].job.cancelRequested, true);
  state = "cancelled";
  await outbox.check("k");
  assert.deepEqual(outbox.snapshot(), []);
  assert.deepEqual(saved.read(), []);
});
test("cancelled receipts from an earlier version are not shown again", (t) => {
  const { outbox } = withReceipt(t, { stage: "cancelled", job: undefined });
  assert.deepEqual(outbox.snapshot(), []);
});
test("a send keeps checking through network failures and stops when the hub refuses", async (t) => {
  let failure = new TypeError("offline"),
    calls = 0;
  const { outbox } = withReceipt(
    t,
    { job: { ...job("running"), phase: "uploading" } },
    {
      client: {
        job: async () => {
          calls++;
          if (calls === 1) return { ...job("running"), phase: "uploading" };
          throw failure;
        },
      },
    },
  );
  await eventually(() => calls === 2);
  await new Promise((done) => setTimeout(done, 20));
  assert.equal(outbox.snapshot()[0].error, undefined, "a lost connection isn't an outcome");
  failure = new NativeApiError(404, "job_not_found");
  await new Promise((done) => setTimeout(done, 1700));
  assert.equal(calls, 3);
  assert.ok(outbox.snapshot()[0].error);
});
test("a picked file is kept only in memory for the preview", async (t) => {
  const saved = storage(),
    picked = new File(["x"], "photo.jpg", { type: "image/jpeg" });
  const outbox = new MediaOutbox(
    {
      upload: async () => {
        throw new Error("offline");
      },
    },
    "a",
    saved,
  );
  t.after(() => outbox.close());
  await outbox.send("mei", picked, "image");
  const { key } = outbox.snapshot()[0];
  assert.match(outbox.preview(key), /^blob:/);
  assert.equal(JSON.stringify(saved.read()).includes("blob:"), false);
  outbox.dismiss(key);
  assert.equal(outbox.preview(key), undefined);
});
test("a sent photo's file stays available to its message, and a visible message refreshes its send", async (t) => {
  const picked = new File(["x"], "photo.jpg", { type: "image/jpeg" });
  let current = { ...job("running"), phase: "uploading" };
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async () => current,
      job: async () => current,
    },
    "a",
    storage(),
    async () => {},
  );
  t.after(() => outbox.close());
  await outbox.send("mei", picked, "image");
  const preview = outbox.preview(outbox.snapshot()[0].key);
  current = acceptedJob(["m1"]);
  outbox.refresh("other");
  outbox.refresh("mei");
  await eventually(() => outbox.sentPreview("m1") === preview);
  await eventually(() => outbox.snapshot().length === 0);
  assert.equal(await fetch(preview).then((response) => response.text()), "x", "the URL still works");
  outbox.close();
  await assert.rejects(fetch(preview));
});
test("a photo accepted before its message ID is saved still keeps its local file", async (t) => {
  let current = { ...job(), result: {} };
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "source-1" }),
      sendMedia: async () => current,
      job: async () => current,
    },
    "a",
    storage(),
    async () => {},
  );
  t.after(() => outbox.close());
  await outbox.send("mei", new File(["x"], "photo.jpg", { type: "image/jpeg" }), "image");
  const preview = outbox.preview(outbox.snapshot()[0].key);
  current = acceptedJob(["m1"]);
  await eventually(() => outbox.snapshot().length === 0);
  assert.equal(outbox.sentPreview("m1"), preview);
  assert.equal(await fetch(preview).then((response) => response.text()), "x");
});
test("a running send that can't be checked at startup keeps being checked", async (t) => {
  let calls = 0;
  const { outbox } = withReceipt(
    t,
    { job: { ...job("running"), phase: "uploading" } },
    {
      client: {
        job: async () => {
          if (++calls === 1) throw new TypeError("offline");
          return acceptedJob(["m1"]);
        },
      },
    },
  );
  await eventually(() => calls === 1);
  assert.equal(outbox.snapshot()[0].error, undefined);
  await eventually(() => outbox.snapshot().length === 0);
});
test("a cancel whose answer is lost asks for the state instead of reporting an unknown outcome", async (t) => {
  const running = { ...job("running"), phase: "uploading" };
  const { outbox } = withReceipt(
    t,
    { job: running },
    {
      client: {
        job: async () => running,
        cancelJob: async () => {
          throw new TypeError("offline");
        },
      },
    },
  );
  await outbox.cancel("k");
  assert.equal(outbox.snapshot()[0].error, undefined);
  assert.equal(outbox.snapshot()[0].job.state, "running");
});
test("a cancellation answered after close doesn't write stored receipts", async (t) => {
  const late = deferred();
  const running = { ...job("running"), phase: "uploading" };
  const { outbox, saved } = withReceipt(
    t,
    { job: running },
    {
      client: { job: async () => running, cancelJob: () => late.promise },
    },
  );
  const cancelling = outbox.cancel("k");
  outbox.close();
  late.resolve({ ...running, state: "cancelled" });
  await cancelling;
  assert.equal(saved.read().length, 1);
});
test("a refused retry shows why, and the send's current state", async (t) => {
  let current = { ...job("failed"), retryable: true };
  const { outbox } = withReceipt(
    t,
    { job: current },
    {
      client: {
        job: async () => current,
        retryJob: async () => {
          current = { ...current, retryable: false };
          throw new NativeApiError(409, "media_retry_unavailable");
        },
      },
    },
  );
  await outbox.retry("k");
  assert.equal(outbox.snapshot()[0].job.retryable, false);
  assert.ok(outbox.snapshot()[0].error);
});

const batchJob = (state = "accepted", overrides = {}) => ({
  id: "batch-job-1",
  accountId: "a",
  kind: "send_batch",
  state,
  phase: state === "running" || state === "queued" ? "sending" : "completed",
  retryable: false,
  result: {
    messageIds: state === "accepted" ? ["m1", "m2", "m3"] : [],
    mediaGroup: { id: "g-1", count: 3 },
    items: [
      { index: 0, kind: "image", sourceId: "src-1", jobId: "j1", state: "accepted", serverMessageId: "s1", messageId: "m1", reason: null, retryable: false },
      { index: 1, kind: "video", sourceId: "src-2", jobId: "j2", state: "accepted", serverMessageId: "s2", messageId: "m2", reason: null, retryable: false },
      {
        index: 2,
        kind: "image",
        sourceId: "src-3",
        jobId: "j3",
        state: state === "partial" ? "failed" : "accepted",
        serverMessageId: state === "partial" ? null : "s3",
        messageId: state === "partial" ? null : "m3",
        reason: state === "partial" ? "upstream_failed" : null,
        retryable: state === "partial",
      },
    ],
  },
  ...overrides,
});

const batchMediaItems = () => [
  { file: new File(["img1"], "one.jpg", { type: "image/jpeg" }), kind: "image" },
  { file: new File(["vid2"], "two.mp4", { type: "video/mp4" }), kind: "video" },
  { file: new File(["img3"], "three.png", { type: "image/png" }), kind: "image" },
];

test("sendBatch uploads items, handles partial failure retry, and settles all accepted messages", async (t) => {
  const saved = storage();
  const uploads = [];
  const loads = [];
  let retries = 0;
  let currentJob = batchJob("partial", {
    retryable: true,
    result: {
      messageIds: ["m1", "m2"],
      mediaGroup: { id: "g-1", count: 3 },
      items: [
        { index: 0, kind: "image", sourceId: "src-1", jobId: "j1", state: "accepted", serverMessageId: "s1", messageId: "m1", reason: null, retryable: false },
        { index: 1, kind: "video", sourceId: "src-2", jobId: "j2", state: "accepted", serverMessageId: "s2", messageId: "m2", reason: null, retryable: false },
        {
          index: 2,
          kind: "image",
          sourceId: "src-3",
          jobId: "j3",
          state: "failed",
          serverMessageId: null,
          messageId: null,
          reason: "upstream_failed",
          retryable: true,
        },
      ],
    },
  });
  const outbox = new MediaOutbox(
    {
      upload: async (_account, _bytes, name) => {
        uploads.push(name);
        return { id: `src-${uploads.length}` };
      },
      sendMediaBatch: async () => currentJob,
      retryJob: async () => {
        retries += 1;
        currentJob = batchJob("accepted");
        return currentJob;
      },
      job: async () => currentJob,
    },
    "a",
    saved,
    async (id) => void loads.push(id),
  );
  t.after(() => outbox.close());

  await outbox.sendBatch("mei", batchMediaItems(), "original", true);
  assert.deepEqual(uploads, ["one.jpg", "two.mp4", "three.png"]);
  const pending = outbox.snapshot()[0];
  assert.equal(pending.job.state, "partial");
  assert.equal(pending.uncertain, false, "partial send_batch with known outcomes is retryable, not uncertain");
  assert.equal(pending.batch.asSet, true);

  const suppressed = activeBatchSuppressedIds(outbox.snapshot(), "mei", []);
  assert.deepEqual([...suppressed.ids], ["m1", "m2"]);
  assert.deepEqual([...suppressed.serverIds], ["s1", "s2"]);

  await outbox.retry(pending.key);
  assert.equal(retries, 1);
  await eventually(() => outbox.snapshot().length === 0);
  assert.deepEqual(loads, ["m1", "m2", "m3"]);
  assert.deepEqual(saved.read(), []);
});

test("sendBatch needs_review stays uncertain and refuses retry", async (t) => {
  let retries = 0;
  let uploads = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: `src-${++uploads}` }),
      sendMediaBatch: async () => batchJob("needs_review", { retryable: true }),
      retryJob: async () => {
        retries += 1;
        return batchJob("accepted");
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.sendBatch("mei", batchMediaItems(), "normal", true);
  const pending = outbox.snapshot()[0];
  assert.equal(pending.uncertain, true);
  await outbox.retry(pending.key);
  assert.equal(retries, 0);
});

test("sendBatch upload cancellation aborts before submission and leaves no receipt", async (t) => {
  const secondUpload = deferred();
  let uploads = 0;
  let submissions = 0;
  const outbox = new MediaOutbox(
    {
      upload: () => {
        uploads += 1;
        return uploads === 1 ? Promise.resolve({ id: "src-1" }) : secondUpload.promise;
      },
      sendMediaBatch: async () => {
        submissions += 1;
        return batchJob("accepted");
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  const sending = outbox.sendBatch("mei", batchMediaItems(), "normal", true);
  await eventually(() => uploads === 2);
  await outbox.cancel(outbox.snapshot()[0].key);
  secondUpload.resolve({ id: "src-2" });
  await sending;
  assert.equal(submissions, 0);
  assert.deepEqual(outbox.snapshot(), []);
});

test("uncertain sendBatch admission recovers by key across reload without re-uploading", async (t) => {
  const saved = storage();
  let uploads = 0;
  let submissions = 0;
  const lookups = [];
  const client = {
    upload: async () => ({ id: `src-${++uploads}` }),
    sendMediaBatch: async () => {
      submissions += 1;
      throw new Error("lost response");
    },
    sendByKey: async (account, key) => {
      lookups.push({ account, key });
      return batchJob("accepted");
    },
  };
  const first = new MediaOutbox(client, "a", saved);
  await first.sendBatch("mei", batchMediaItems(), "normal", true);
  const key = first.snapshot()[0].key;
  assert.equal(first.snapshot()[0].uncertain, true);
  assert.equal(uploads, 3);
  assert.equal(submissions, 1);
  first.close();

  const reopened = new MediaOutbox(client, "a", saved);
  t.after(() => reopened.close());
  await eventually(() => reopened.snapshot()[0]?.job?.state === "accepted");
  assert.deepEqual(lookups, [{ account: "a", key }]);
  assert.equal(uploads, 3);
  assert.equal(submissions, 1);
});

test("cancelling a partially sent batch loads already-accepted messages before dismissing", async (t) => {
  const loads = [];
  const running = batchJob("running");
  const cancelled = batchJob("cancelled", {
    result: {
      messageIds: ["m1"],
      mediaGroup: { id: "g-1", count: 3 },
      items: [
        { index: 0, kind: "image", sourceId: "src-1", jobId: "j1", state: "accepted", serverMessageId: "s1", messageId: "m1", reason: null, retryable: false },
        {
          index: 1,
          kind: "video",
          sourceId: "src-2",
          jobId: "j2",
          state: "cancelled",
          serverMessageId: null,
          messageId: null,
          reason: "media_cancelled",
          retryable: true,
        },
        {
          index: 2,
          kind: "image",
          sourceId: "src-3",
          jobId: "j3",
          state: "cancelled",
          serverMessageId: null,
          messageId: null,
          reason: "media_cancelled",
          retryable: true,
        },
      ],
    },
  });
  const saved = storage();
  saved.write([
    {
      key: "batch-k",
      threadId: "mei",
      name: "one.jpg",
      kind: "image",
      size: 100,
      stage: "job",
      sourceId: "src-1",
      batch: { asSet: true, uploadedCount: 3, items: batchMediaItems().map((x) => ({ name: x.file.name, kind: x.kind, size: x.file.size })) },
      job: running,
    },
  ]);
  const outbox = new MediaOutbox(
    {
      job: async () => running,
      cancelJob: async () => cancelled,
    },
    "a",
    saved,
    async (id) => void loads.push(id),
  );
  t.after(() => outbox.close());

  await outbox.cancel("batch-k");
  await eventually(() => loads.length === 1);
  assert.deepEqual(loads, ["m1"]);
  assert.deepEqual(outbox.snapshot(), []);
});

test("pendingMediaCommitted and activeBatchSuppressedIds match per-item serverMessageIds when result.messageIds is empty", () => {
  const acceptedWithoutIds = batchJob("accepted", {
    result: {
      messageIds: [],
      mediaGroup: { id: "g-1", count: 3 },
      items: [
        { index: 0, kind: "image", sourceId: "src-1", jobId: "j1", state: "accepted", serverMessageId: "s1", messageId: null, reason: null, retryable: false },
        { index: 1, kind: "video", sourceId: "src-2", jobId: "j2", state: "accepted", serverMessageId: "s2", messageId: null, reason: null, retryable: false },
        { index: 2, kind: "image", sourceId: "src-3", jobId: "j3", state: "accepted", serverMessageId: "s3", messageId: null, reason: null, retryable: false },
      ],
    },
  });
  const entry = {
    key: "batch-k",
    threadId: "mei",
    name: "one.jpg",
    kind: "image",
    size: 100,
    stage: "job",
    batch: { asSet: true, uploadedCount: 3, items: batchMediaItems().map((x) => ({ name: x.file.name, kind: x.kind, size: x.file.size })) },
    job: acceptedWithoutIds,
  };
  const partialMessages = [
    { id: "m1", serverId: "s1" },
    { id: "m2", serverId: "s2" },
  ];
  assert.equal(pendingMediaCommitted(entry, partialMessages), false);
  assert.deepEqual([...activeBatchSuppressedIds([entry], "mei", partialMessages).serverIds], ["s1", "s2", "s3"]);

  const allMessages = [...partialMessages, { id: "m3", serverId: "s3" }];
  assert.equal(pendingMediaCommitted(entry, allMessages), true);
  assert.equal(activeBatchSuppressedIds([entry], "mei", allMessages).serverIds.size, 0);
});

test("dismissing a partial send_batch loads accepted items and retry refuses needs_review even without uncertain flag", async (t) => {
  const loads = [];
  let retries = 0;
  const saved = storage();
  saved.write([
    {
      key: "partial-k",
      threadId: "mei",
      name: "one.jpg",
      kind: "image",
      size: 100,
      stage: "job",
      sourceId: "src-1",
      batch: { asSet: true, uploadedCount: 3, items: batchMediaItems().map((x) => ({ name: x.file.name, kind: x.kind, size: x.file.size })) },
      job: batchJob("partial", {
        retryable: true,
        result: {
          messageIds: ["m1", "m2"],
          mediaGroup: { id: "g-1", count: 3 },
          items: batchJob("partial").result.items,
        },
      }),
    },
    {
      key: "review-k",
      threadId: "mei",
      name: "one.jpg",
      kind: "image",
      size: 100,
      stage: "job",
      sourceId: "src-1",
      batch: { asSet: true, uploadedCount: 3, items: batchMediaItems().map((x) => ({ name: x.file.name, kind: x.kind, size: x.file.size })) },
      job: batchJob("needs_review", { retryable: true }),
    },
  ]);
  const outbox = new MediaOutbox(
    {
      job: async () => batchJob("needs_review"),
      retryJob: async () => {
        retries += 1;
        return batchJob("running");
      },
    },
    "a",
    saved,
    async (id) => void loads.push(id),
  );
  t.after(() => outbox.close());

  await outbox.retry("review-k");
  assert.equal(retries, 0);

  outbox.dismiss("partial-k");
  await eventually(() => loads.length === 2);
  assert.deepEqual(loads, ["m1", "m2"]);
});

test("media outbox accepts quote on image/voice, rejects plain files, and retains quote preview while uploading", async (t) => {
  const quote = { messageId: "msg-9", serverId: "9000000000000000009" };
  const preview = {
    id: "msg-9",
    senderId: "sim_mei",
    senderName: "Mei Chen",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    text: "Check this",
    createdAt: "1700000100",
  };
  const uploadGate = deferred();
  const requests = [];
  const saved = storage();
  let uploadCount = 0;
  const outbox = new MediaOutbox(
    {
      upload: () => (++uploadCount === 1 ? uploadGate.promise : Promise.resolve({ id: `src-q-${uploadCount}` })),
      sendMedia: async (_account, request) => {
        requests.push(request);
        return job("accepted");
      },
    },
    "a",
    saved,
  );
  t.after(() => outbox.close());

  await assert.rejects(
    () => outbox.send("mei", new File(["doc"], "doc.txt", { type: "text/plain" }), "file", "normal", { quote, preview }),
    /cannot carry a reply/i,
  );

  const sending = outbox.send("mei", new File(["pic"], "pic.png", { type: "image/png" }), "image", "normal", { quote, preview });
  assert.equal(outbox.snapshot().length, 1);
  assert.deepEqual(outbox.snapshot()[0].quote, quote);
  assert.deepEqual(outbox.snapshot()[0].quotePreview, preview);
  uploadGate.resolve({ id: "src-q" });
  assert.deepEqual(await sending, { status: "submitted" });
  assert.deepEqual(requests[0].quote, quote);
  assert.deepEqual(saved.read()[0].quote, quote);

  const voiceOutcome = await outbox.send("mei", new File(["voice"], "reply.wav", { type: "audio/wav" }), "voice", "normal", { quote, preview });
  assert.deepEqual(voiceOutcome, { status: "submitted" });
  assert.equal(requests[1].kind, "voice");
  assert.deepEqual(requests[1].quote, quote);
  assert.deepEqual(outbox.snapshot()[1].quote, quote);
  assert.deepEqual(outbox.snapshot()[1].quotePreview, preview);
});

test("definite 4xx quote admission refusals report refused code and mark sends failed without uncertain recovery", async (t) => {
  const quote = { messageId: "msg-recalled", serverId: "9000000000000000099" };
  const preview = {
    id: "msg-recalled",
    senderId: "sim_mei",
    senderName: "Mei Chen",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    text: "Original",
    createdAt: "1700000100",
  };
  const saved = storage();
  let uploads = 0;
  let lookups = 0;
  const client = {
    upload: async (_account, _bytes, name) => {
      if (name === "upload-fail.png") throw new Error("offline");
      return { id: `src-${++uploads}` };
    },
    sendMedia: async () => {
      throw new NativeApiError(409, "message_recalled", false);
    },
    sendMediaBatch: async () => {
      throw new NativeApiError(409, "message_recalled", false);
    },
    sendByKey: async () => {
      lookups += 1;
      throw new NativeApiError(404, "not_found", false);
    },
  };
  const outbox = new MediaOutbox(client, "a", saved);
  const uploadFailed = await outbox.send("mei", new File(["pic"], "upload-fail.png", { type: "image/png" }), "image", "normal", { quote, preview });
  const singleRefused = await outbox.send("mei", new File(["pic"], "pic.png", { type: "image/png" }), "image", "normal", { quote, preview });
  const batchRefused = await outbox.sendBatch("mei", batchMediaItems(), "normal", true, { quote, preview });
  assert.deepEqual(uploadFailed, { status: "failed_before_submission" });
  assert.deepEqual(singleRefused, { status: "refused", code: "message_recalled" });
  assert.deepEqual(batchRefused, { status: "refused", code: "message_recalled" });

  const items = outbox.snapshot();
  assert.equal(items.length, 3);
  for (const item of items.slice(1)) {
    assert.equal(item.stage, "failed");
    assert.equal(item.uncertain, false);
    assert.equal(item.sourceId, undefined);
    assert.equal(item.error, "That message was recalled.");
  }
  outbox.close();

  const reopened = new MediaOutbox(client, "a", saved);
  t.after(() => reopened.close());
  await new Promise((done) => setTimeout(done, 30));
  assert.equal(lookups, 0, "definite admission refusal does not poll sendByKey on reload");
});

test("uncertain media and batch admission errors report submitted so callers never duplicate a quote", async (t) => {
  const quote = { messageId: "msg-uncertain", serverId: "9000000000000000088" };
  const uncertainErrors = [
    new Error("lost response"),
    new NativeApiError(503, "service_unavailable", true),
    new NativeApiError(408, "request_timeout", false),
    new NativeApiError(429, "rate_limited", false),
    new NativeApiError(409, "idempotency_conflict", false),
    new NativeApiError(409, "idempotency_key_expired", false),
    new NativeApiError(409, "operation_in_progress", false),
  ];
  for (const error of uncertainErrors) {
    let uploads = 0;
    const outbox = new MediaOutbox(
      {
        upload: async () => ({ id: `src-${++uploads}` }),
        sendMedia: async () => {
          throw error;
        },
        sendMediaBatch: async () => {
          throw error;
        },
      },
      "a",
      storage(),
    );
    t.after(() => outbox.close());
    const single = await outbox.send("mei", new File(["pic"], "pic.png", { type: "image/png" }), "image", "normal", { quote });
    const batch = await outbox.sendBatch("mei", batchMediaItems(), "normal", true, { quote });
    assert.deepEqual(single, { status: "submitted" }, `single uncertain error ${error.message}`);
    assert.deepEqual(batch, { status: "submitted" }, `batch uncertain error ${error.message}`);
    assert.equal(outbox.snapshot()[0].uncertain, true);
    assert.equal(outbox.snapshot()[1].uncertain, true);
  }
});
