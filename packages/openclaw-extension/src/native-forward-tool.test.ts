import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { NativeApiError } from "@agent-wechat/shared";
import { createNativeForwardTools, registerNativeForwardTools } from "./native-forward-tool.ts";

function fixture(context: Record<string, unknown> = {}) {
  const cfg: any = {
    channels: {
      "agent-wechat": {
        dmPolicy: "allowlist",
        allowFrom: ["u1", "u2"],
        groupPolicy: "allowlist",
        groupAllowFrom: ["u1"],
        groups: {
          "room@chatroom": { enabled: true },
          "room2@chatroom": { enabled: true },
          "disabled@chatroom": { enabled: false },
        },
        native: {
          mode: "external",
          endpoint: "http://127.0.0.1:6174",
          accountId: "a",
          token: "synthetic-native-token-".repeat(3),
          consumerStateDir: "/unused",
        },
      },
    },
  };
  const calls: any[] = [];
  const polls: string[] = [];
  let initialState = "succeeded";
  let nextState: string | undefined;
  let resultOverrides: Record<string, unknown> = {};
  let failure: unknown;
  const core = { channel: { pairing: { readAllowFromStore: async () => [] } } };
  const client: any = {
    forwardMessages: async (...values: any[]) => {
      calls.push(values);
      if (failure) throw failure;
      const req = values[1];
      return {
        id: "op-fwd-1",
        accountId: "a",
        kind: "message_forward",
        state: initialState,
        result: {
          destination: req.destination,
          sourceThreadId: req.sourceThreadId,
          mode: req.mode,
          messageIds: req.messageIds,
          partial: false,
          remoteOutcome: initialState === "succeeded" ? "accepted" : "unknown",
          profileProjection: initialState === "succeeded" ? "complete" : "pending",
          items: [
            {
              index: 0,
              kind: req.mode === "combine" ? "combined_record" : "message",
              sourceMessageIds: req.messageIds,
              state: initialState === "succeeded" ? "accepted" : "queued",
              clientId: "fwd_1",
              serverId: initialState === "succeeded" ? "9001" : null,
              localMessageId: initialState === "succeeded" ? "msg_out_1" : null,
              errorCode: null,
            },
          ],
          ...resultOverrides,
        },
        createdAt: "2026-12-01T00:00:00Z",
        updatedAt: "2026-12-01T00:00:00Z",
      };
    },
    operation: async (_account: string, opId: string) => {
      polls.push(opId);
      const req = calls.at(-1)[1];
      const settled = nextState ?? "succeeded";
      return {
        id: opId,
        accountId: "a",
        kind: "message_forward",
        state: settled,
        result: {
          destination: req.destination,
          sourceThreadId: req.sourceThreadId,
          mode: req.mode,
          messageIds: req.messageIds,
          partial: false,
          remoteOutcome: settled === "succeeded" ? "accepted" : "unknown",
          profileProjection: settled === "succeeded" ? "complete" : "pending",
          items: [],
          ...resultOverrides,
        },
        createdAt: "2026-12-01T00:00:00Z",
        updatedAt: "2026-12-01T00:00:01Z",
      };
    },
  };
  const ctx: any = {
    getRuntimeConfig: () => cfg,
    messageChannel: "agent-wechat",
    nativeChannelId: "room@chatroom",
    requesterSenderId: "u1",
    ...context,
  };
  const tools = createNativeForwardTools(ctx, {
    core,
    host: async () => ({ client }) as any,
    waitMs: 500,
  });
  const run = async (input: any, signal?: AbortSignal) => {
    assert.equal(tools.length, 1);
    return tools[0].execute("tool-call", input, signal);
  };
  return {
    cfg,
    ctx,
    calls,
    polls,
    tools,
    run,
    initialState: (value: string) => {
      initialState = value;
    },
    nextState: (value: string) => {
      nextState = value;
    },
    resultOverrides: (value: Record<string, unknown>) => {
      resultOverrides = value;
    },
    failure: (value: unknown) => {
      failure = value;
    },
  };
}

test("wechat_forward defaults to combine batch mode within the current conversation for non-owners", async () => {
  const f = fixture({ senderIsOwner: false });
  const res: any = await f.run({
    messageIds: ["msg_1", "msg_2"],
    title: "Summary",
    note: "Take a look",
    idempotencyKey: "fwd-key-1",
  });
  assert.equal(res.isError, false);
  assert.equal(res.details.operationId, "op-fwd-1");
  assert.equal(res.details.mode, "combine");
  assert.equal(res.details.destination, "room@chatroom");
  assert.equal(res.details.sourceThreadId, "room@chatroom");
  assert.equal(res.details.state, "succeeded");
  assert.deepEqual(f.calls[0][1], {
    destination: "room@chatroom",
    messageIds: ["msg_1", "msg_2"],
    sourceThreadId: "room@chatroom",
    mode: "combine",
    title: "Summary",
    note: "Take a look",
  });
  assert.equal(f.calls[0][2], "fwd-key-1");
});

test("wechat_forward confines non-owners to current chat and requires owner + live assertInvocationCurrent for cross-chat", async () => {
  for (const cross of [
    { destination: "u2", messageIds: ["msg_1"], idempotencyKey: "k1" },
    { sourceThreadId: "u1", messageIds: ["msg_1"], idempotencyKey: "k2" },
    { sourceThreadId: "u1", destination: "u2", messageIds: ["msg_1"], idempotencyKey: "k3" },
  ]) {
    const nonOwner = fixture({ senderIsOwner: false, assertInvocationCurrent: () => {} });
    await assert.rejects(nonOwner.run(cross), /owner authorization/);
    assert.equal(nonOwner.calls.length, 0);

    // Owner without assertInvocationCurrent fails closed.
    const missingFreshness = fixture({ senderIsOwner: true });
    await assert.rejects(missingFreshness.run(cross), /owner authorization/);
    assert.equal(missingFreshness.calls.length, 0);
  }

  let checks = 0;
  const owner = fixture({
    senderIsOwner: true,
    assertInvocationCurrent: () => {
      checks += 1;
    },
  });
  const res: any = await owner.run({
    sourceThreadId: "u1",
    destination: "u2",
    messageIds: ["msg_1", "msg_2"],
    mode: "separate",
    idempotencyKey: "owner-cross-1",
  });
  assert.equal(res.isError, false);
  assert.ok(checks >= 2);
  assert.equal(owner.calls[0][1].sourceThreadId, "u1");
  assert.equal(owner.calls[0][1].destination, "u2");
  assert.equal(owner.calls[0][1].mode, "separate");
});

test("wechat_forward enforces destination allowlist and group enabled policy on cross-chat destinations", async () => {
  const owner = fixture({
    senderIsOwner: true,
    assertInvocationCurrent: () => {},
  });
  await assert.rejects(
    owner.run({
      destination: "unlisted_peer",
      messageIds: ["msg_1"],
      idempotencyKey: "blocked-dm",
    }),
    /not permitted by channel policy/,
  );
  await assert.rejects(
    owner.run({
      destination: "disabled@chatroom",
      messageIds: ["msg_1"],
      idempotencyKey: "blocked-group",
    }),
    /not permitted by channel policy/,
  );
  assert.equal(owner.calls.length, 0);
});

test("wechat_forward validates arguments, polls queued operations, and preserves needs_review / submission_unknown", async () => {
  const f = fixture({ senderIsOwner: true, assertInvocationCurrent: () => {} });
  await assert.rejects(
    f.run({ messageIds: [], idempotencyKey: "k" }),
    /between 1 and 100/,
  );
  await assert.rejects(
    f.run({ messageIds: ["msg_1", "msg_1"], idempotencyKey: "k" }),
    /duplicate/,
  );
  await assert.rejects(
    f.run({ messageIds: ["msg_1"], mode: "separate", title: "Nope", idempotencyKey: "k" }),
    /title is only supported/,
  );
  await assert.rejects(
    f.run({ messageIds: ["msg_1"], idempotencyKey: "k", extra: true }),
    /Unsupported forward argument/,
  );

  // Queued operation polls to needs_review and surfaces isError=true without resubmitting.
  f.initialState("queued");
  f.nextState("needs_review");
  f.resultOverrides({ code: "submission_outcome_unknown" });
  const review: any = await f.run({ messageIds: ["msg_1"], idempotencyKey: "review-k" });
  assert.equal(review.isError, true);
  assert.equal(review.details.state, "needs_review");
  assert.equal(review.details.reason, "submission_outcome_unknown");
  assert.equal(f.calls.length, 1);
  assert.ok(f.polls.length >= 1);

  // 5xx / transport error yields submission_unknown without retrying.
  f.failure(new NativeApiError(503, "unavailable", true));
  const unknown: any = await f.run({ messageIds: ["msg_1"], idempotencyKey: "unknown-k" });
  assert.equal(unknown.isError, true);
  assert.equal(unknown.details.state, "submission_unknown");
});

test("wechat_forward is registered and listed in openclaw.plugin.json", () => {
  const manifest = JSON.parse(
    readFileSync(new URL("../openclaw.plugin.json", import.meta.url), "utf8"),
  );
  assert.ok(manifest.contracts.tools.includes("wechat_forward"));
  const registered: string[] = [];
  registerNativeForwardTools({
    registerTool: (_factory: any, opts: any) => {
      registered.push(...(opts?.names ?? []));
    },
  } as any);
  assert.deepEqual(registered, ["wechat_forward"]);
});
