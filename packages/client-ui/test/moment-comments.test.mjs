import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { commentReceiptStorageId, MomentCommentController } from "../src/moments/moment-comment-store.ts";

function memoryStorage() {
  const data = new Map();
  return {
    data,
    readState(account, id, kind) {
      return data.get(`${account}:${kind}:${id}`) ?? null;
    },
    writeState(account, id, value, kind) {
      const key = `${account}:${kind}:${id}`;
      if (value === null) data.delete(key);
      else data.set(key, structuredClone(value));
    },
  };
}

function eventBus() {
  const listeners = new Set();
  return {
    onEvent(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    emit(event, account) {
      for (const listener of listeners) listener(event, account);
    },
  };
}

test("submitting a comment persists Idempotency-Key, wakes on SSE operation.updated, and clears on success", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  const submitted = [];
  let opCalls = 0;
  let settled = 0;

  const client = {
    async commentMoment(account, postId, body, idempotencyKey) {
      submitted.push({ account, postId, body, idempotencyKey });
      return { id: "op-1", accountId: account, kind: "moment_comment", state: "running", result: { momentId: postId } };
    },
    async operation(account, id) {
      opCalls += 1;
      assert.equal(id, "op-1");
      return { id, accountId: account, kind: "moment_comment", state: "succeeded", result: { momentId: "post-1", commentId: "7" } };
    },
  };

  const controller = new MomentCommentController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    postId: "post-1",
    onSettled: () => {
      settled += 1;
    },
    pollIntervalMs: 60_000,
  });
  t.after(() => controller.close());

  const pending = controller.submit("Looks peaceful!", { id: "3", user: "sim_mei", name: "Mei Chen" });
  await Promise.resolve();
  await Promise.resolve();

  // Receipt is persisted before completion with an Idempotency-Key and operationId.
  const stored = storage.readState("acct-1", commentReceiptStorageId("post-1"), "receipts");
  assert.equal(stored.key, submitted[0].idempotencyKey);
  assert.equal(stored.operationId, "op-1");
  assert.equal(submitted[0].body.replyTo, "3");

  // SSE wakes the controller immediately rather than waiting 60s.
  bus.emit({ kind: "operation.updated", data: { id: "op-1" } }, "acct-1");
  const outcome = await pending;
  assert.deepEqual(outcome, { ok: true, restoreDraft: false });
  assert.equal(opCalls, 1);
  assert.equal(settled, 1);
  assert.equal(storage.readState("acct-1", commentReceiptStorageId("post-1"), "receipts"), null);
  assert.equal(controller.snapshot().receipt, null);
});

test("needs_review persists across reload and Check status polls operation() without resending", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  let commentCalls = 0;
  let opCalls = 0;
  let settled = 0;
  let nextState = "needs_review";

  const client = {
    async commentMoment(account, postId) {
      commentCalls += 1;
      return {
        id: "op-review",
        accountId: account,
        kind: "moment_comment",
        state: "needs_review",
        result: { momentId: postId, code: "submission_outcome_unknown" },
      };
    },
    async operation(account, id) {
      opCalls += 1;
      return {
        id,
        accountId: account,
        kind: "moment_comment",
        state: nextState,
        result: { momentId: "post-2", commentId: nextState === "succeeded" ? "9" : undefined },
      };
    },
  };

  const first = new MomentCommentController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    postId: "post-2",
    onSettled: () => {
      settled += 1;
    },
  });
  const outcome = await first.submit("Great photo");
  assert.deepEqual(outcome, { ok: false, restoreDraft: false });
  assert.equal(first.snapshot().receipt?.state, "needs_review");
  first.close();

  // Reloading restores the persisted needs_review banner and NEVER auto-resends.
  const reloaded = new MomentCommentController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    postId: "post-2",
    onSettled: () => {
      settled += 1;
    },
  });
  t.after(() => reloaded.close());
  assert.equal(reloaded.snapshot().receipt?.state, "needs_review");
  assert.equal(reloaded.snapshot().receipt?.operationId, "op-review");
  assert.equal(commentCalls, 1);

  // Trying to start a second comment while needs_review is open is blocked.
  const blocked = await reloaded.submit("Duplicate attempt");
  assert.deepEqual(blocked, { ok: false, restoreDraft: false });
  assert.equal(commentCalls, 1);

  // Explicit Check status polls operation() only (still 1 commentMoment call total).
  nextState = "succeeded";
  await reloaded.checkStatus();
  assert.equal(commentCalls, 1);
  assert.equal(opCalls, 1);
  assert.ok(settled >= 1);
  assert.equal(reloaded.snapshot().receipt, null);
});

test("definite 403 moment_reply_not_allowed clears receipt, surfaces typed message, and restores draft", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  const client = {
    async commentMoment() {
      throw new NativeApiError(403, "moment_reply_not_allowed", false);
    },
    async operation() {
      throw new Error("should not poll");
    },
  };

  const controller = new MomentCommentController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    postId: "post-3",
    onSettled: () => {},
  });
  t.after(() => controller.close());

  const outcome = await controller.submit("Replying here", { id: "5", user: "wxid_stranger", name: "Stranger" });
  assert.deepEqual(outcome, { ok: false, restoreDraft: true });
  assert.equal(controller.snapshot().receipt, null);
  assert.match(controller.snapshot().error, /mutual friends/i);
  assert.equal(storage.readState("acct-1", commentReceiptStorageId("post-3"), "receipts"), null);
});

test("network failure before admission keeps receipt as uncertain without auto-resend on reload", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  const keysSeen = [];
  let failFirst = true;

  const client = {
    async commentMoment(account, postId, _body, key) {
      keysSeen.push(key);
      if (failFirst) {
        failFirst = false;
        throw new TypeError("Failed to fetch");
      }
      return { id: "op-reclaimed", accountId: account, kind: "moment_comment", state: "succeeded", result: { momentId: postId } };
    },
    async operation() {
      throw new Error("unexpected operation poll");
    },
  };

  const first = new MomentCommentController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    postId: "post-4",
    onSettled: () => {},
  });
  const outcome = await first.submit("Did this go through?");
  assert.deepEqual(outcome, { ok: false, restoreDraft: false });
  assert.equal(first.snapshot().receipt?.state, "uncertain");
  first.close();

  // Reloading keeps the uncertain state without issuing any network call on its own.
  const reloaded = new MomentCommentController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    postId: "post-4",
    onSettled: () => {},
  });
  t.after(() => reloaded.close());
  assert.equal(keysSeen.length, 1);
  assert.equal(reloaded.snapshot().receipt?.state, "uncertain");

  // Explicit Check status reuses the EXACT same Idempotency-Key.
  await reloaded.checkStatus();
  assert.equal(keysSeen.length, 2);
  assert.equal(keysSeen[1], keysSeen[0]);
  assert.equal(reloaded.snapshot().receipt, null);
});

test("4xx poll errors after admission keep the receipt without restoring draft or allowing duplicate comments", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  let commentCalls = 0;
  let pollMode = "unauthorized";

  const client = {
    async commentMoment(account, postId) {
      commentCalls += 1;
      return {
        id: "op-admitted",
        accountId: account,
        kind: "moment_comment",
        state: "running",
        result: { momentId: postId },
      };
    },
    async operation(account, id) {
      if (pollMode === "unauthorized") {
        throw new NativeApiError(401, "unauthorized", false);
      }
      if (pollMode === "retired") {
        throw new NativeApiError(404, "not_found", false);
      }
      return {
        id,
        accountId: account,
        kind: "moment_comment",
        state: "succeeded",
        result: { momentId: "post-5", commentId: "12" },
      };
    },
  };

  const controller = new MomentCommentController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    postId: "post-5",
    onSettled: () => {},
    pollIntervalMs: 5,
  });
  t.after(() => controller.close());

  // 401 during post-admission polling must keep the receipt as uncertain and NEVER restore draft.
  const firstOutcome = await controller.submit("Don't duplicate me");
  assert.deepEqual(firstOutcome, { ok: false, restoreDraft: false });
  assert.equal(commentCalls, 1);
  assert.equal(controller.snapshot().receipt?.state, "uncertain");
  assert.equal(controller.snapshot().receipt?.operationId, "op-admitted");
  assert.equal(storage.readState("acct-1", commentReceiptStorageId("post-5"), "receipts")?.operationId, "op-admitted");

  // Starting another comment is blocked while the admitted receipt is unresolved.
  const duplicate = await controller.submit("Don't duplicate me");
  assert.deepEqual(duplicate, { ok: false, restoreDraft: false });
  assert.equal(commentCalls, 1);

  // Explicit Check status hitting 404 transitions to needs_review without clearing the receipt.
  pollMode = "retired";
  await controller.checkStatus();
  assert.equal(commentCalls, 1);
  assert.equal(controller.snapshot().receipt?.state, "needs_review");
  assert.equal(controller.snapshot().receipt?.operationId, "op-admitted");

  // Once the token/operation recovers, Check status polls operation() only and settles cleanly.
  pollMode = "succeeded";
  await controller.checkStatus();
  assert.equal(commentCalls, 1);
  assert.equal(controller.snapshot().receipt, null);
  assert.equal(storage.readState("acct-1", commentReceiptStorageId("post-5"), "receipts"), null);
});
