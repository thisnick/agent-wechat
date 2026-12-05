import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError, type NativeMessage } from "@agent-wechat/shared";
import { acceptNativeEvent, dispatchNativeMessage, projectNativeRead, synchronizeNativeEvents } from "./native-monitor.ts";
import { fixture } from "./native-monitor.test-helpers.ts";
function deferred<T>() {
  let resolve!: (value: T) => void, reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}
const recallEvent = (message: NativeMessage, cursor = "2") => ({
  cursor,
  kind: "message.recalled",
  createdAt: "2026-10-21T12:00:00Z",
  data: { threadId: message.threadId, serverId: message.serverId!, observedAt: "2026-10-21T12:00:00Z", origin: "live" },
});
test("incoming recalls bypass self and group mention gates and invalidate custody before ACK", async (t) => {
  for (const own of [true, false]) {
    const value = fixture(t, { group: true });
    value.message.direction = own ? "outgoing" : "incoming";
    await acceptNativeEvent(value.client, "a", value.state, recallEvent(value.message));
    assert.equal(value.state.cursor, "2");
    assert.equal(value.state.get(value.message.id), undefined);
    assert.equal(await dispatchNativeMessage(value), "ignored");
    assert.equal(value.runs.length, 0);
  }
  const value = fixture(t);
  await assert.rejects(acceptNativeEvent(value.client, "other-account", value.state, recallEvent(value.message)), /account boundary/);
  assert.equal(value.state.cursor, "1");
});
test("a recall during attachment preparation cannot deliver a late file or start a model", async (t) => {
  const value = fixture(t);
  value.message.type = 3;
  const started = deferred<void>(),
    pending = deferred<any>();
  const work = dispatchNativeMessage({
    ...value,
    prepareAttachment: async () => {
      started.resolve();
      return pending.promise;
    },
  });
  await started.promise;
  await acceptNativeEvent(value.client, "a", value.state, recallEvent(value.message));
  pending.resolve({ body: "<media:image>", mediaPath: "/private/late.png", pending: false });
  assert.equal(await work, "ignored");
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.get(value.message.id)?.dispatchManifest, undefined);
});
test("a recall during voice transcription discards the late transcript", async (t) => {
  const value = fixture(t);
  value.message.type = 34;
  const started = deferred<void>(),
    pending = deferred<any>();
  value.core.mediaUnderstanding = {
    transcribeAudioFile: async () => {
      started.resolve();
      return pending.promise;
    },
  };
  const work = dispatchNativeMessage({
    ...value,
    prepareAttachment: async () => ({
      body: "voice",
      pending: false,
      attachment: { kind: "audio", status: "ready", filename: "voice.wav", path: "/private/late-voice.wav" },
    }),
  });
  await started.promise;
  await acceptNativeEvent(value.client, "a", value.state, recallEvent(value.message));
  pending.resolve({ text: "late private transcript" });
  assert.equal(await work, "ignored");
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.get(value.message.id), undefined);
});
test("a historical recall during media work lets the triggering mention retry with sanitized context", async (t) => {
  const value = fixture(t, { group: true });
  value.message.type = 3;
  assert.equal(await dispatchNativeMessage(value), "ignored");
  const trigger = value.add("2", {
    ...value.message,
    id: "mention",
    serverId: "9007199254741000",
    type: 1,
    body: "current mention",
    mentions: { ...value.message.mentions, state: "known", self: true },
  });
  const started = deferred<void>(),
    pending = deferred<any>();
  const prepareAttachment: any = async ({ message }: any) =>
    message.id === trigger.id ? { body: message.body, pending: false } : (started.resolve(), pending.promise);
  const work = dispatchNativeMessage({ ...value, message: trigger, prepareAttachment });
  await started.promise;
  await acceptNativeEvent(value.client, "a", value.state, recallEvent(value.message, "3"));
  pending.resolve({ body: "<media:image>", pending: false });
  assert.equal(await work, "pending");
  assert.equal(value.runs.length, 0);
  assert.equal(await dispatchNativeMessage({ ...value, message: trigger, prepareAttachment }), "completed");
  assert.equal(value.runs.length, 1);
  assert.equal(value.runs[0].ctx.InboundHistory, undefined);
  assert.ok(!value.runs[0].ctx.BodyForAgent.includes("recalled-history"));
});
test("recall intake can invalidate an in-flight model turn and suppress its later reply", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  const started = deferred<any>(),
    finished = deferred<void>();
  let sends = 0;
  value.client.sendText = async () => {
    sends++;
    return { id: "must-not-send", state: "accepted" } as any;
  };
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    value.runs.push(params);
    params.replyOptions.onPreparedAgentRunStart("run-before-recall");
    started.resolve(params);
    await finished.promise;
  };
  const work = dispatchNativeMessage(value);
  const turn = await started.promise;
  await acceptNativeEvent(value.client, "a", value.state, recallEvent(value.message));
  await turn.dispatcherOptions.deliver({ text: "late automatic reply" });
  assert.throws(() => turn.replyOptions.onPreparedAgentRunStart("late-run"), /invalidated/);
  finished.resolve();
  assert.equal(await work, "ignored");
  assert.equal(sends, 0);
  assert.equal(value.state.readPending(value.message.threadId), false);
  assert.equal(value.state.get(value.message.id)?.dispatchManifest, undefined);
});
test("cancellation during a late reply's point-read cannot submit after the recheck returns", async (t) => {
  const value = fixture(t);
  const abort = new AbortController();
  let sends = 0;
  value.client.sendText = async () => {
    sends++;
    return { id: "must-not-send", state: "accepted" } as any;
  };
  value.client.message = async (_account, id) => {
    if (value.runs.length) abort.abort();
    return value.store.get(id)!;
  };
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    value.runs.push(params);
    await params.dispatcherOptions.deliver({ text: "late reply" });
  };
  assert.equal(await dispatchNativeMessage({ ...value, signal: abort.signal }), "needs_review");
  assert.equal(sends, 0);
  assert.equal(value.state.readPending(value.message.threadId), false);
});
test("cancellation during voice transcription cannot start a late model turn", async (t) => {
  const value = fixture(t);
  const abort = new AbortController();
  value.message.type = 34;
  value.core.mediaUnderstanding = {
    transcribeAudioFile: async () => {
      abort.abort();
      return { text: "Late transcript" };
    },
  };
  const prepareAttachment: any = async () => ({
    pending: false,
    body: "Voice",
    attachment: { kind: "audio", status: "ready", path: "/synthetic/voice.wav", mime: "audio/wav" },
  });
  assert.equal(await dispatchNativeMessage({ ...value, signal: abort.signal, prepareAttachment }), "needs_review");
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.readPending(value.message.threadId), false);
});
test("reconnect drains durable recall events before dispatching previously received originals", async (t) => {
  const value = fixture(t);
  const acknowledgements: string[] = [];
  value.client.events = async () => ({ items: [recallEvent(value.message)], nextCursor: "2" });
  value.client.ack = async (_account, _consumer, cursor) => {
    acknowledgements.push(cursor);
  };
  await synchronizeNativeEvents(value.client, "a", value.state);
  assert.deepEqual(acknowledgements, ["2"]);
  assert.equal(await dispatchNativeMessage(value), "ignored");
  assert.equal(value.runs.length, 0);
});
test("a delayed recalled attachment cannot discard a new exact message reusing its source ID", async (t) => {
  const value = fixture(t, { readPolicy: "on_model_dispatch" });
  value.message.type = 3;
  const started = deferred<void>(),
    lateMedia = deferred<any>();
  const prepareAttachment: any = async () => {
    started.resolve();
    return lateMedia.promise;
  };
  const workA = dispatchNativeMessage({ ...value, prepareAttachment });
  await started.promise;
  await acceptNativeEvent(value.client, "a", value.state, recallEvent(value.message, "2"));
  const b: NativeMessage = { ...value.message, serverId: "9007199254741000", type: 1, body: "New exact message", createdAt: new Date().toISOString() };
  value.client.message = async () => b;
  const committed = {
    cursor: "3",
    kind: "message.committed",
    data: { messageId: b.id, threadId: b.threadId, origin: "live" },
    createdAt: new Date().toISOString(),
  };
  await acceptNativeEvent(value.client, "a", value.state, committed);
  lateMedia.resolve({ body: "<media:image>", pending: false });
  assert.equal(await workA, "ignored");
  assert.equal(value.state.get(b.id)?.state, "received");
  assert.equal(value.state.get(b.id)?.serverId, b.serverId);
  assert.equal(await dispatchNativeMessage({ ...value, message: b }), "completed");
  // A repeated event is behind the cursor, so the finished message is not queued again.
  await acceptNativeEvent(value.client, "a", value.state, committed);
  assert.equal(await dispatchNativeMessage({ ...value, message: b }), "needs_review");
  assert.equal(value.runs.length, 1);
  assert.equal(value.runs[0].ctx.BodyForAgent, b.body);
  assert.ok(!JSON.stringify(value.runs).includes("old-source"));
});
test("a delayed old media failure cannot overwrite a replacement already dispatched once", async (t) => {
  const value = fixture(t);
  value.message.type = 3;
  const started = deferred<void>(),
    lateMedia = deferred<any>();
  const workA = dispatchNativeMessage({
    ...value,
    prepareAttachment: async () => {
      started.resolve();
      return lateMedia.promise;
    },
  });
  await started.promise;
  const b: NativeMessage = { ...value.message, serverId: "9007199254741000", type: 1, body: "Replacement after media failure" };
  value.state.accept("2", b, "live");
  value.client.message = async () => b;
  assert.equal(await dispatchNativeMessage({ ...value, message: b }), "completed");
  value.add("3", { ...b, serverId: "9007199254741001", body: "Third occupant" });
  const revisionC = value.state.get(b.id)?.revision;
  lateMedia.reject(Error("Old download failed"));
  assert.equal(await workA, "needs_review");
  assert.equal(value.state.get(b.id)?.state, "received");
  assert.equal(value.state.get(b.id)?.revision, revisionC);
  assert.equal(value.state.readPending(b.threadId), true);
  assert.equal(value.runs.length, 1);
});
test("late old model completion or failure cannot assign its receipt or state to a new occupant", async (t) => {
  for (const fails of [false, true]) {
    const value = fixture(t, { readPolicy: "on_model_dispatch" });
    const started = deferred<any>(),
      finishA = deferred<void>();
    value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
      value.runs.push(params);
      if (params.ctx.BodyForAgent === value.message.body) {
        started.resolve(params);
        await finishA.promise;
        if (fails) throw Error("Old model failed");
      } else params.replyOptions.onPreparedAgentRunStart("replacement-run");
    };
    const workA = dispatchNativeMessage(value);
    const oldTurn = await started.promise;
    if (!fails) await acceptNativeEvent(value.client, "a", value.state, recallEvent(value.message, "2"));
    const b: NativeMessage = { ...value.message, serverId: "9007199254741000", body: "New model occupant" };
    value.state.accept(fails ? "2" : "3", b, "live");
    value.client.message = async () => b;
    assert.equal(await dispatchNativeMessage({ ...value, message: b }), "completed");
    assert.throws(() => oldTurn.replyOptions.onPreparedAgentRunStart("old-run"), /no longer in custody/);
    await assert.rejects(oldTurn.dispatcherOptions.deliver({ text: "Old reply must not send" }));
    finishA.resolve();
    assert.equal(await workA, fails ? "needs_review" : "ignored");
    assert.equal(value.state.get(b.id), undefined);
    assert.equal(value.state.readPending(b.threadId), true);
    assert.equal(await dispatchNativeMessage({ ...value, message: b }), "needs_review");
    assert.equal(value.runs.length, 2);
  }
});
test("a read started before a newer request in the same thread does not clear it", async (t) => {
  const value = fixture(t);
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(value.state.readPending("u"), true);
  const started = deferred<void>(),
    threads = deferred<any>();
  let reads = 0;
  value.client.threads = async () => {
    started.resolve();
    return threads.promise;
  };
  value.client.markRead = async () => {
    reads++;
    return { phoneNotification: { state: "accepted" } };
  };
  const reading = projectNativeRead(value.client, "a", value.state);
  await started.promise;
  const b = value.add("2", { ...value.message, serverId: "9007199254741000", body: "New read owner" });
  assert.equal(await dispatchNativeMessage({ ...value, message: b }), "completed");
  threads.resolve({ items: [{ id: b.threadId, readStateVersion: "1" }], nextCursor: null, coverage: {}, sourceGeneration: "fixture" });
  await reading;
  assert.equal(value.state.readPending("u"), true);
  await projectNativeRead(value.client, "a", value.state);
  assert.equal(value.state.readPending("u"), false);
  assert.equal(reads, 2);
});
test("a fresh exact occupant has a distinct host turn and reply key while duplicate custody stays stable", async (t) => {
  const value = fixture(t);
  const keys: string[] = [];
  value.client.sendText = async (_account, _thread, _text, key) => {
    keys.push(key);
    return { id: "reply", state: "accepted" } as any;
  };
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    value.runs.push(params);
    await params.dispatcherOptions.deliver({ text: "Synthetic reply" });
  };
  assert.equal(await dispatchNativeMessage(value), "completed");
  await acceptNativeEvent(value.client, "a", value.state, recallEvent(value.message, "2"));
  const b = { ...value.message, serverId: "9007199254741000", body: "Fresh reply owner" };
  value.state.accept("3", b, "live");
  value.client.message = async () => b;
  assert.equal(await dispatchNativeMessage({ ...value, message: b }), "completed");
  assert.notEqual(value.runs[0].ctx.MessageSid, value.runs[1].ctx.MessageSid);
  assert.equal(new Set(keys).size, 2);
  // The same event again is behind the cursor and queues nothing.
  assert.equal(value.state.accept("3", { ...b }, "live"), false);
  assert.equal(await dispatchNativeMessage({ ...value, message: b }), "needs_review");
  assert.equal(keys.length, 2);
});
test("a committed message deleted before it is read, such as a recalled pat, is skipped and the cursor moves on", async (t) => {
  const value = fixture(t);
  value.client.message = async () => {
    throw new NativeApiError(404, "message_not_found");
  };
  const committed = {
    cursor: "2",
    kind: "message.committed",
    createdAt: new Date().toISOString(),
    data: { messageId: "pat-1", threadId: value.message.threadId, origin: "live", direction: "incoming" },
  };
  assert.equal(await acceptNativeEvent(value.client, "a", value.state, committed), undefined);
  assert.equal(value.state.cursor, "2");
  // Any other failure still keeps the cursor for a retry.
  value.client.message = async () => {
    throw new NativeApiError(503, "temporarily_unavailable", true);
  };
  await assert.rejects(acceptNativeEvent(value.client, "a", value.state, { ...committed, cursor: "3" }));
  assert.equal(value.state.cursor, "2");
});
