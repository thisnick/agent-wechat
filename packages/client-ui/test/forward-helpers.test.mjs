import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import {
  canCombineMessage,
  canForwardMessage,
  canForwardTo,
  forwardAttemptKey,
  forwardMessagePreviewText,
  ForwardError,
  shouldResetForwardKey,
  waitForwardOperation,
} from "../src/forward-helpers.ts";

test("a ClawBot chat is offered only what its send service takes", () => {
  const taken = [{ type: 1 }, { type: 3 }, { type: 43 }, { type: 49, appMessageType: 6 }, { type: 49, appMessageType: 57 }];
  assert.equal(canForwardTo("bot@weclaw", "separate", taken), true);
  assert.equal(canForwardTo("bot@weclaw", "combine", taken), false);
  for (const other of [{ type: 47 }, { type: 48 }, { type: 42 }, { type: 49, appMessageType: 5 }]) {
    assert.equal(canForwardTo("bot@weclaw", "separate", [...taken, other]), false);
    assert.equal(canForwardTo("friend", "combine", [other]), true);
  }
});

test("canForwardMessage and canCombineMessage match official message type rules", () => {
  // Text, image, video, sticker, location, link, file, quote, chat history are forwardable & combinable.
  for (const msg of [
    { type: 1 },
    { type: 3 },
    { type: 43 },
    { type: 47 },
    { type: 48 },
    { type: 49, appMessageType: 5 },
    { type: 49, appMessageType: 6 },
    { type: 49, appMessageType: 19 },
    { type: 49, appMessageType: 57 },
    { type: 49, appMessageType: 51 },
  ]) {
    assert.equal(canForwardMessage(msg), true, JSON.stringify(msg));
    assert.equal(canCombineMessage(msg), true, JSON.stringify(msg));
  }

  // Contact cards (42 personal/OA, 67 customer support) are forwardable individually, NOT combinable.
  for (const msg of [
    { type: 42, summary: { kind: "contact_card", cardKind: "personal" } },
    { type: 42, summary: { kind: "contact_card", cardKind: "official_account" } },
    { type: 67, summary: { kind: "contact_card", cardKind: "customer_support" } },
  ]) {
    assert.equal(canForwardMessage(msg), true, JSON.stringify(msg));
    assert.equal(canCombineMessage(msg), false, JSON.stringify(msg));
  }

  // Voice (34), VoIP (50), WeCom card (66), recalled, payments (49/2000, 49/2001), system (10000+) are blocked.
  for (const msg of [
    { type: 34 },
    { type: 50 },
    { type: 66 },
    { type: 42, summary: { kind: "contact_card", cardKind: "wecom" } },
    { type: 1, recall: { observedAt: "2026-12-01T00:00:00Z" } },
    { type: 49, appMessageType: 2000 },
    { type: 49, appMessageType: 2001 },
    { type: 10000 },
    { type: 10002 },
  ]) {
    assert.equal(canForwardMessage(msg), false, JSON.stringify(msg));
    assert.equal(canCombineMessage(msg), false, JSON.stringify(msg));
  }
});

test("forwardAttemptKey and shouldResetForwardKey preserve keys on uncertainty and reset only on definitive failure", () => {
  const k1 = forwardAttemptKey("acct", "wxid_bob", "combine", ["m1", "m2"], "Notes", "FYI");
  const k2 = forwardAttemptKey("acct", "wxid_bob", "combine", ["m1", "m2"], "Notes", "FYI");
  const k3 = forwardAttemptKey("acct", "wxid_bob", "separate", ["m1", "m2"], "", "FYI");
  assert.equal(k1, k2);
  assert.notEqual(k1, k3);

  assert.equal(shouldResetForwardKey(new ForwardError("bad", true, "service_rejected"), true), true);
  assert.equal(shouldResetForwardKey(new ForwardError("uncertain", false, "submission_outcome_unknown"), true), false);
  assert.equal(shouldResetForwardKey(new ForwardError("partial", false, "service_rejected", true), true), false);
  assert.equal(shouldResetForwardKey(new NativeApiError(400, "invalid_forward_request"), false), true);
  assert.equal(shouldResetForwardKey(new NativeApiError(400, "invalid_forward_request"), true), false);
  assert.equal(shouldResetForwardKey(new NativeApiError(404, "operation_not_found"), true), true);
  assert.equal(shouldResetForwardKey(new NativeApiError(410, "operation_expired"), true), true);
  assert.equal(shouldResetForwardKey(new NativeApiError(409, "idempotency_conflict"), false), false);
  assert.equal(shouldResetForwardKey(new NativeApiError(503, "unavailable", true), false), false);
});

test("waitForwardOperation settles succeeded, retryable failed, and non-retryable needs_review / partial", async () => {
  let polls = 0;
  const succeeded = await waitForwardOperation(
    {
      operation: async (_acct, id) => {
        polls += 1;
        return {
          id,
          accountId: "a",
          kind: "message_forward",
          state: polls >= 2 ? "succeeded" : "running",
          result: { partial: false },
          createdAt: "2026-12-01T00:00:00Z",
          updatedAt: "2026-12-01T00:00:01Z",
        };
      },
    },
    "a",
    {
      id: "op-1",
      accountId: "a",
      kind: "message_forward",
      state: "queued",
      result: {},
      createdAt: "2026-12-01T00:00:00Z",
      updatedAt: "2026-12-01T00:00:00Z",
    },
    { pollMs: 1, pause: async () => {} },
  );
  assert.equal(succeeded.state, "succeeded");
  assert.equal(polls, 2);

  await assert.rejects(
    waitForwardOperation(
      {
        operation: async () => {
          throw new Error("should not poll terminal failed");
        },
      },
      "a",
      {
        id: "op-2",
        accountId: "a",
        kind: "message_forward",
        state: "failed",
        result: { partial: false, code: "service_rejected" },
        createdAt: "2026-12-01T00:00:00Z",
        updatedAt: "2026-12-01T00:00:00Z",
      },
    ),
    (err) => err instanceof ForwardError && err.retryable === true && err.partial === false,
  );

  await assert.rejects(
    waitForwardOperation(
      {
        operation: async () => {
          throw new Error("should not poll terminal partial failed");
        },
      },
      "a",
      {
        id: "op-3",
        accountId: "a",
        kind: "message_forward",
        state: "failed",
        result: { partial: true, code: "service_rejected" },
        createdAt: "2026-12-01T00:00:00Z",
        updatedAt: "2026-12-01T00:00:00Z",
      },
    ),
    (err) => err instanceof ForwardError && err.retryable === false && err.partial === true,
  );

  assert.equal(forwardMessagePreviewText({ type: 48, location: { name: "Station" } }), "Station");
  assert.equal(forwardMessagePreviewText({ type: 3 }), "Image");
  assert.equal(forwardMessagePreviewText({ type: 43 }), "Video");
  assert.equal(forwardMessagePreviewText({ type: 47 }), "Sticker");
  assert.equal(forwardMessagePreviewText({ type: 49, appMessageType: 6, body: "report.pdf" }), "File: report.pdf");
  assert.equal(forwardMessagePreviewText({ type: 49, appMessageType: 5, link: { title: "Release notes" } }), "Release notes");
});
