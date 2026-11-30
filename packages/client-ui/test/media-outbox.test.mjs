import test from "node:test";
import assert from "node:assert/strict";
import { isPendingMediaCommitted, MediaOutbox } from "../src/media-outbox.ts";
import { connect } from "../src/connection.ts";

const storage = (initial = []) => {
  let value = initial;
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
const projectedJob = (messageIds, state = "accepted", serverMessageId = null) => ({
  ...job(state),
  result: { messageIds },
  serverMessageId,
});
const receipt = (key, job) => ({
  key, ...(job ? { job } : {}), threadId: "mei", name: "note.txt", kind: "file", size: 7, stage: "job",
});
const message = (id, serverId = null) => ({ id, serverId });
const file = () => new File(["fixture"], "note.txt", { type: "text/plain" });
const deferred = () => {
  let resolve, reject;
  const promise = new Promise((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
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

test("thread history permanently removes receipts with all local IDs or a fallback server ID", () => {
  const multi = receipt("multi", projectedJob(["m1", "m2"], "accepted", "123"));
  const legacy = receipt("legacy", projectedJob([], "accepted", "456"));
  const unknown = receipt("unknown", job());
  const saved = storage([multi, legacy, unknown]);
  const outbox = new MediaOutbox({}, "a", saved);
  let notifications = 0;
  outbox.subscribe(() => notifications++);

  outbox.reconcileMessages([message("m1", "123"), message("other", "456")]);
  assert.deepEqual(outbox.snapshot(), [multi, unknown], "a server ID cannot replace missing local IDs");
  assert.deepEqual(saved.read(), [multi, unknown]);
  outbox.reconcileMessages([message("m1"), message("m2")]);
  assert.deepEqual(outbox.snapshot(), [unknown]);
  assert.deepEqual(saved.read(), [unknown]);
  outbox.reconcileMessages([message("m1"), message("m2")]);
  assert.equal(notifications, 2, "unchanged reconciliation does not notify");
  outbox.close();

  const reopened = new MediaOutbox({}, "a", saved);
  assert.deepEqual(reopened.snapshot(), [unknown]);
  reopened.close();
});

test("matching local and server IDs cannot reconcile receipts across threads or accounts", (t) => {
  const local = receipt("local", projectedJob(["m1", "m2"]));
  const legacy = receipt("legacy", projectedJob([], "accepted", "123"));
  const foreign = receipt("foreign", { ...legacy.job, accountId: "b" });
  const saved = storage([local, legacy, foreign]);
  const outbox = new MediaOutbox({}, "a", saved);
  t.after(() => outbox.close());

  const current = { ...message("m1"), accountId: "a", threadId: "mei" };
  for (const scope of [{ accountId: "a", threadId: "other" }, { accountId: "b", threadId: "mei" }]) {
    const messages = [current, { ...message("m2", "123"), ...scope }];
    assert.equal(isPendingMediaCommitted(local, messages), false);
    assert.equal(isPendingMediaCommitted(legacy, messages), false);
    outbox.reconcileMessages(messages);
    assert.deepEqual(saved.read(), [local, legacy, foreign]);
  }

  outbox.reconcileMessages([current, { ...current, id: "m2", serverId: "123" }]);
  assert.deepEqual(outbox.snapshot(), [foreign]);
  assert.deepEqual(saved.read(), [foreign]);
});

test("live events reconcile existing receipts and receipts that arrive after the event", async (t) => {
  const late = deferred();
  const saved = storage();
  let submissions = 0;
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async () => ++submissions === 1 ? projectedJob(["m1", "m2"]) : late.promise,
  }, "a", saved);
  t.after(() => outbox.close());

  await outbox.send("mei", file(), "file");
  outbox.markMessageCommitted("m1");
  assert.equal(outbox.snapshot().length, 1);
  outbox.markMessageCommitted("m2");
  assert.deepEqual(outbox.snapshot(), []);
  assert.deepEqual(saved.read(), []);

  const send = outbox.send("mei", file(), "file");
  outbox.markMessageCommitted("m3");
  assert.equal(outbox.snapshot().length, 1, "an event cannot remove a receipt before acceptance");
  late.resolve(projectedJob(["m3"]));
  await send;
  assert.deepEqual(outbox.snapshot(), []);
  assert.deepEqual(saved.read(), []);
});

test("live event evidence is bounded and keeps the most recent confirmations", async (t) => {
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async (_account, request) => projectedJob([request.threadId]),
  }, "a", storage());
  t.after(() => outbox.close());
  for (let i = 0; i <= 512; i++) outbox.markMessageCommitted(`m${i}`);
  await outbox.send("m0", file(), "file");
  await outbox.send("m512", file(), "file");
  assert.deepEqual(outbox.snapshot().map((item) => item.threadId), ["m0"]);
});

test("checking an accepted job prunes only after the daemon confirms every message", async (t) => {
  const saved = storage();
  const lookups = [], refreshed = [];
  let secondAvailable = false;
  const accepted = {
    ...projectedJob(["m1", "m2"]),
    createdAt: "2000-01-01T00:00:00Z",
    updatedAt: "2000-01-01T00:00:00Z",
  };
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async () => { throw new Error("lost response"); },
    sendByKey: async () => accepted,
    job: async () => accepted,
    message: async (account, id) => {
      lookups.push([account, id]);
      if (id === "m2" && !secondAvailable)
        throw Object.assign(new Error("Message not found"), { status: 404 });
      return message(id);
    },
  }, "a", saved, { onMessageCommitted: (id) => refreshed.push(id) });
  t.after(() => outbox.close());

  await outbox.send("mei", file(), "file");
  const { key } = outbox.snapshot()[0];
  await outbox.check(key);
  assert.deepEqual(lookups, [["a", "m1"], ["a", "m2"]]);
  assert.deepEqual(refreshed, ["m1"]);
  assert.equal(outbox.snapshot()[0].job.state, "accepted");
  assert.deepEqual(saved.read(), outbox.snapshot());

  secondAvailable = true;
  await outbox.check(key);
  assert.deepEqual(lookups.slice(2), [["a", "m1"], ["a", "m2"]]);
  assert.deepEqual(refreshed.slice(1), ["m1", "m2"]);
  assert.deepEqual(outbox.snapshot(), []);
  assert.deepEqual(saved.read(), []);
});

test("daemon confirmations validate identity and keep partial evidence for later live events", async (t) => {
  const expected = { ...message("m2"), accountId: "a", threadId: "mei" };
  for (const [mismatch, response] of [
    ["thread", { ...expected, threadId: "other" }],
    ["account", { ...expected, accountId: "b" }],
    ["id", { ...expected, id: "unexpected" }],
  ]) {
    await t.test(mismatch, async (t) => {
      const accepted = projectedJob(["m1", "m2"]);
      const refreshed = [], lookups = [];
      const saved = storage();
      const outbox = new MediaOutbox({
        upload: async () => ({ id: "source-1" }),
        sendMedia: async (_account, request) => {
          if (request.threadId === "other") return accepted;
          throw new Error("lost response");
        },
        sendByKey: async () => accepted,
        message: async (account, id) => {
          lookups.push([account, id]);
          return id === "m1" ? { ...expected, id } : response;
        },
      }, "a", saved, { onMessageCommitted: (id) => refreshed.push(id) });
      t.after(() => outbox.close());

      await outbox.send("mei", file(), "file");
      await outbox.check(outbox.snapshot()[0].key);
      assert.deepEqual(refreshed, ["m1"]);
      outbox.markMessageCommitted("unrelated");
      assert.equal(outbox.snapshot()[0].job, accepted);

      await outbox.send("other", file(), "file");
      assert.equal(outbox.snapshot().length, 2);
      outbox.markMessageCommitted("m1");
      outbox.markMessageCommitted("m2");
      assert.deepEqual(saved.read().map((item) => item.threadId), ["other"]);
      assert.deepEqual(lookups, [["a", "m1"], ["a", "m2"]]);
    });
  }
});

test("check keeps accepted receipts if no local IDs or no daemon message lookup are available", async (t) => {
  let lookups = 0;
  for (const [accepted, messageMethod] of [
    [projectedJob([], "accepted", "123"), async () => { lookups++; }],
    [projectedJob(["m1"]), undefined],
  ]) {
    const saved = storage();
    const outbox = new MediaOutbox({
      upload: async () => ({ id: "source-1" }),
      sendMedia: async () => accepted,
      job: async () => accepted,
      message: messageMethod,
    }, "a", saved);
    t.after(() => outbox.close());
    await outbox.send("mei", file(), "file");
    await outbox.check(outbox.snapshot()[0].key);
    assert.equal(outbox.snapshot()[0].job, accepted);
    assert.deepEqual(saved.read(), outbox.snapshot());
  }
  assert.equal(lookups, 0, "a server ID cannot be looked up as a local ID");
});

test("neither history nor live events prune non-accepted receipts", () => {
  const items = ["queued", "running", "needs_review", "failed", "partial", "cancelled"]
    .flatMap((state) => [
      receipt(`${state}-local`, projectedJob(["m1"], state)),
      receipt(`${state}-server`, projectedJob([], state, "123")),
    ]);
  const saved = storage(items);
  const outbox = new MediaOutbox({}, "a", saved);
  outbox.reconcileMessages([message("m1", "123")]);
  outbox.markMessageCommitted("m1");
  assert.deepEqual(outbox.snapshot(), items);
  assert.deepEqual(saved.read(), items);
  outbox.close();
});

test("watch requests a refresh for every message when the job becomes accepted", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const refreshed = [];
  const done = deferred();
  const saved = storage();
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async () => job("running"),
    job: async () => projectedJob(["m1", "m2"]),
  }, "a", saved, { onMessageCommitted: (id) => {
    refreshed.push(id);
    if (id === "m2") done.resolve();
  } });
  t.after(() => outbox.close());
  await outbox.send("mei", file(), "file");
  t.mock.timers.tick(800);
  await done.promise;

  assert.deepEqual(refreshed, ["m1", "m2"]);
  assert.equal(outbox.snapshot()[0].job.state, "accepted", "a refresh request is not confirmation");
  assert.deepEqual(saved.read(), outbox.snapshot());
});

test("late check success and failure cannot overwrite a successful retry", async (t) => {
  const lateResult = deferred(), lateError = deferred();
  const lookups = [lateResult, lateError];
  const retried = job();
  const saved = storage();
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async () => ({ ...job("failed"), retryable: true }),
    job: () => lookups.shift().promise,
    retryJob: async () => retried,
  }, "a", saved);
  t.after(() => outbox.close());

  await outbox.send("mei", file(), "file");
  const { key } = outbox.snapshot()[0];
  const checks = [outbox.check(key), outbox.check(key)];
  await outbox.retry(key);
  const current = outbox.snapshot()[0];
  assert.equal(current.job, retried);
  lateResult.resolve(job("failed"));
  lateError.reject(new Error("stale check failure"));
  await Promise.all(checks);
  assert.equal(outbox.snapshot()[0], current);
  assert.equal(saved.read()[0].error, undefined);
});

test("a late check error cannot change a receipt already advanced by watch", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const checkResult = deferred(), refreshed = deferred();
  let lookups = 0;
  const accepted = projectedJob(["m1"]);
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async () => job("running"),
    job: () => ++lookups === 1 ? checkResult.promise : Promise.resolve(accepted),
  }, "a", storage(), { onMessageCommitted: refreshed.resolve });
  t.after(() => outbox.close());

  await outbox.send("mei", file(), "file");
  const check = outbox.check(outbox.snapshot()[0].key);
  t.mock.timers.tick(800);
  await refreshed.promise;
  const current = outbox.snapshot()[0];
  assert.equal(current.job, accepted);
  checkResult.reject(new Error("stale check failure"));
  await check;
  assert.equal(outbox.snapshot()[0], current);
  assert.equal(current.error, undefined);
});

test("a late admission check does not revive a dismissed receipt", async (t) => {
  const lateResult = deferred();
  const saved = storage();
  let notifications = 0;
  const outbox = new MediaOutbox({
    upload: async () => ({ id: "source-1" }),
    sendMedia: async () => { throw new Error("lost response"); },
    sendByKey: () => lateResult.promise,
  }, "a", saved);
  t.after(() => outbox.close());

  await outbox.send("mei", file(), "file");
  const { key } = outbox.snapshot()[0];
  const check = outbox.check(key);
  outbox.dismiss(key);
  outbox.subscribe(() => notifications++);
  lateResult.resolve(projectedJob(["m1"]));
  await check;
  assert.deepEqual(outbox.snapshot(), []);
  assert.deepEqual(saved.read(), []);
  assert.equal(notifications, 0);
});

test("superseded watch results and errors do not overwrite a newer check or stop polling", async (t) => {
  for (const outcome of ["result", "error"]) {
    await t.test(outcome, async (t) => {
      t.mock.timers.enable({ apis: ["setTimeout"] });
      const polling = deferred(), latePoll = deferred(), refreshed = deferred();
      const checked = job("running");
      const accepted = projectedJob(["m1"]);
      const outbox = new MediaOutbox({
        upload: async () => ({ id: "source-1" }),
        sendMedia: async () => job("running"),
        job: () => {
          const next = lookups.shift();
          assert.ok(next, "unexpected job lookup");
          return next();
        },
      }, "a", storage(), { onMessageCommitted: refreshed.resolve });
      const lookups = [
        () => { polling.resolve(); return latePoll.promise; },
        async () => checked,
        async () => accepted,
      ];
      t.after(() => outbox.close());

      await outbox.send("mei", file(), "file");
      t.mock.timers.tick(800);
      await polling.promise;
      await outbox.check(outbox.snapshot()[0].key);
      const current = outbox.snapshot()[0];
      assert.equal(current.job, checked);
      if (outcome === "error") latePoll.reject(new Error("stale watch failure"));
      else latePoll.resolve(job("failed"));
      await Promise.resolve();
      assert.equal(outbox.snapshot()[0], current);
      t.mock.timers.tick(800);
      await refreshed.promise;
      assert.equal(outbox.snapshot()[0].job, accepted);
      assert.equal(lookups.length, 0);
    });
  }
});

test("connection reconciles the active account's history and events and removes both subscriptions", async (t) => {
  const keyA = "agentwechat-media:fixture-hub:a";
  const keyB = "agentwechat-media:fixture-hub:b";
  const recoverable = Array.from({ length: 51 }, (_, i) => ({
    ...receipt(`unconfirmed-${i}`), stage: "failed",
  }));
  const values = new Map([
    [keyA, JSON.stringify([
      receipt("current-history", projectedJob([], "accepted", "123")),
      { ...receipt("next-history", projectedJob([], "accepted", "456")), threadId: "other" },
      receipt("live", projectedJob(["event-message"])),
      ...recoverable,
    ])],
    [keyB, JSON.stringify([receipt("other-account", { ...projectedJob(["event-message"]), accountId: "b" })])],
  ]);
  const originalStorage = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    value: { getItem: (key) => values.get(key), setItem: (key, value) => values.set(key, value) },
  });
  t.after(() => originalStorage
    ? Object.defineProperty(globalThis, "sessionStorage", originalStorage)
    : delete globalThis.sessionStorage);

  const thread = (id) => ({ id, accountId: "a", unreadCount: 0, readStateVersion: "1" });
  const canonical = (id, serverId, threadId) => ({
    ...message(id, serverId), accountId: "a", threadId, createdAt: "2026-01-01T00:00:00Z",
  });
  const page = (items) => ({ items, nextCursor: null, asOfEventCursor: "0", sourceGeneration: "1", coverage: {} });
  const transport = async (input, init) => {
    const path = new URL(input).pathname;
    if (path === "/v1/accounts")
      return Response.json(page(["a", "b"].map((id) => ({ id, authenticated: true }))));
    if (path.endsWith("/threads")) return Response.json(page([thread("mei"), thread("other")]));
    if (path.endsWith("/threads/mei")) return Response.json(thread("mei"));
    if (path.endsWith("/threads/other")) return Response.json(thread("other"));
    if (path.endsWith("/threads/mei/messages")) return Response.json(page([canonical("first", "123", "mei")]));
    if (path.endsWith("/threads/other/messages")) return Response.json(page([canonical("second", "456", "other")]));
    if (path.endsWith("/messages/event-message")) return Response.json(canonical("event-message", "789", "mei"));
    if (path.endsWith("/events/stream")) return new Response(new ReadableStream({
      start(controller) {
        init.signal.addEventListener("abort", () => controller.close(), { once: true });
      },
    }), { headers: { "Content-Type": "text/event-stream" } });
    return Response.json(page([]));
  };
  const connection = await connect("http://127.0.0.1:6174", "synthetic-token", false, transport, { serverId: "fixture-hub" });
  let closed = false;
  t.after(() => { if (!closed) connection.close(); });
  const { session } = connection;
  const stopped = [];
  for (const method of ["subscribe", "onEvent"]) {
    const original = session[method];
    t.mock.method(session, method, (listener) => {
      const stop = original(listener);
      return () => { stopped.push(method); stop(); };
    });
  }

  await session.activate("a", "mei");
  const a = connection.mediaOutbox("a");
  const b = connection.mediaOutbox("b");
  assert.deepEqual(a.snapshot().slice(0, 2).map((item) => item.key), ["next-history", "live"]);
  await connection.clearCache("a");
  assert.equal(connection.mediaOutbox("a"), a, "clearing fetched cache does not dispose receipt tracking");
  await session.select("other");
  assert.equal(a.snapshot()[0].key, "live");
  await session.consume({ cursor: "1", kind: "message.updated", data: { messageId: "event-message" } }, "a");
  assert.deepEqual(a.snapshot(), recoverable);
  assert.deepEqual(JSON.parse(values.get(keyA)), recoverable);
  assert.equal(b.snapshot()[0].key, "other-account");

  await session.consume({ cursor: "2", kind: "account.updated", data: { authentication: "logged_out" } }, "a");
  assert.deepEqual(stopped, ["subscribe", "onEvent"]);
  connection.close();
  closed = true;
  assert.deepEqual(stopped, ["subscribe", "onEvent", "subscribe", "onEvent"]);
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
