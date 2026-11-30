import test from "node:test";
import assert from "node:assert/strict";
import { MediaOutbox } from "../src/media-outbox.ts";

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
  const submissions = [], uploads = [], lookups = [];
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
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async (_account, request) => {
      requests.push(request);
      return job();
    },
  }, "a", storage());
  t.after(() => outbox.close());
  await outbox.send("mei", file(), "video");
  await outbox.send("mei", file(), "file", "original");
  assert.equal(requests[0].videoQuality, "normal");
  assert.equal("videoQuality" in requests[1], false);
  assert.equal("imageQuality" in requests[1], false);
  assert.equal("videoQuality" in outbox.snapshot()[1], false);
});
test("original images ask for the full-resolution copy and standard images keep the default request", async (t) => {
  const saved = storage(), requests = [];
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async (_account, request) => {
      requests.push(request);
      return job();
    },
  }, "a", saved);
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
  assert.equal(outbox.snapshot()[0].stage, "cancelled");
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
  const { outbox, saved, loads } = withReceipt(t, { job: acceptedJob(["m1", "m2"]) }, {
    load: (id) => (id === "m2" ? second.promise : undefined),
  });
  await eventually(() => loads.length === 2);
  assert.equal(outbox.snapshot().length, 1);
  second.resolve();
  await eventually(() => outbox.snapshot().length === 0);
  assert.deepEqual(loads, ["m1", "m2"]);
  assert.deepEqual(saved.read(), [], "a reload can't bring the receipt back");
});
test("a sent attachment's receipt goes once the send is accepted and its message loads", async (t) => {
  const saved = storage(), loads = [];
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async () => ({ ...job("running"), phase: "uploading" }),
    job: async () => acceptedJob(["m1"]),
  }, "a", saved, async (id) => void loads.push(id));
  t.after(() => outbox.close());
  await outbox.send("mei", file(), "file");
  assert.equal(outbox.snapshot()[0].job.state, "running");
  await eventually(() => outbox.snapshot().length === 0);
  assert.deepEqual(loads, ["m1"]);
});
test("a failed message lookup keeps the receipt without an error and is tried again", async (t) => {
  let found = false;
  const { outbox, loads } = withReceipt(t, { job: acceptedJob(["m1"]) }, {
    load: async () => {
      if (!found) throw new Error("not found");
    },
  });
  await eventually(() => loads.length === 1);
  assert.equal(outbox.snapshot()[0].error, undefined);
  found = true;
  await eventually(() => outbox.snapshot().length === 0);
});
test("Check status loads an accepted receipt's message without waiting for the next attempt", async (t) => {
  let found = false;
  const { outbox, loads } = withReceipt(t, { job: acceptedJob(["m1"]) }, {
    load: async () => {
      if (!found) throw new Error("not found");
    },
  });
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
  for (const state of ["needs_review", "failed", "partial", "cancelled", "unsupported"]) {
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
  const outbox = new MediaOutbox({
    upload: async () => { throw new Error("offline"); },
  }, "a", saved);
  t.after(() => outbox.close());
  for (let index = 0; index < 51; index++)
    await outbox.send("mei", new File(["x"], `${index}.txt`), "file");
  assert.equal(saved.read().length, 50);
  assert.equal(saved.read()[0].name, "1.txt");
  outbox.dismiss(outbox.snapshot()[50].key);
  assert.equal(saved.read().length, 50);
});
test("a failed status check on an accepted receipt still loads its message", async (t) => {
  const { outbox, loads } = withReceipt(t, { job: acceptedJob(["m1"]) }, {
    client: { job: async () => { throw new Error("offline"); } },
  });
  await eventually(() => outbox.snapshot().length === 0);
  assert.deepEqual(loads, ["m1"]);
});
