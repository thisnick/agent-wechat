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
  const messageReads: string[] = [];
  const messageOverrides: Record<string, Record<string, unknown>> = {};
  let initialState = "succeeded";
  let nextState: string | undefined;
  let resultOverrides: Record<string, unknown> = {};
  let failure: unknown;
  let onPoll: (() => void) | undefined;
  const core = { channel: { pairing: { readAllowFromStore: async () => [] } } };
  const ctx: any = {
    getRuntimeConfig: () => cfg,
    messageChannel: "agent-wechat",
    nativeChannelId: "room@chatroom",
    requesterSenderId: "u1",
    ...context,
  };
  const client: any = {
    message: async (_account: string, id: string) => {
      messageReads.push(id);
      const override = messageOverrides[id] ?? {};
      return {
        id,
        accountId: "a",
        threadId: ctx.nativeChannelId ?? "room@chatroom",
        senderId: "u1",
        direction: "incoming",
        type: 1,
        body: `Body of ${id}`,
        ...override,
      };
    },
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
      onPoll?.();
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
    messageReads,
    tools,
    run,
    setMessage: (id: string, data: Record<string, unknown>) => {
      messageOverrides[id] = data;
    },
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
    onPoll: (fn: (() => void) | undefined) => {
      onPoll = fn;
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
  assert.deepEqual(f.messageReads, ["msg_1", "msg_2"]);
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

test("wechat_forward blocks forwarding disallowed senders or quoted senders in group/non-owner sessions", async () => {
  const f = fixture({ senderIsOwner: false });
  f.setMessage("msg_blocked_sender", { senderId: "u2", direction: "incoming" });
  await assert.rejects(
    f.run({ messageIds: ["msg_blocked_sender"], idempotencyKey: "blocked-sender-k" }),
    /outside the permitted conversation or sender policy/,
  );

  f.setMessage("msg_blocked_quote", {
    senderId: "u1",
    direction: "incoming",
    quote: { serverId: "1", type: 1, state: "available", senderId: "u2", direction: "incoming" },
  });
  await assert.rejects(f.run({ messageIds: ["msg_blocked_quote"], idempotencyKey: "blocked-quote-k" }), /outside the permitted conversation or sender policy/);

  f.setMessage("msg_wrong_thread", { threadId: "room2@chatroom", senderId: "u1" });
  await assert.rejects(f.run({ messageIds: ["msg_wrong_thread"], idempotencyKey: "wrong-thread-k" }), /outside the permitted conversation or sender policy/);
  assert.equal(f.calls.length, 0);

  // A photo, voice, video or sticker reply carries only attribution, never the quoted content.
  for (const [i, type] of [3, 34, 43, 47].entries()) {
    f.setMessage(`msg_media_reply_${i}`, {
      senderId: "u1",
      direction: "incoming",
      type,
      quote: { serverId: "3", type: 1, state: "missing", senderId: "u2", direction: "incoming" },
    });
    const media = (await f.run({ messageIds: [`msg_media_reply_${i}`], idempotencyKey: `media-reply-k-${i}` })) as { isError?: boolean };
    assert.equal(media.isError, false);
  }
  f.calls.length = 0;

  // Outgoing messages and outgoing quotes remain permitted.
  f.setMessage("msg_outgoing", {
    senderId: null,
    direction: "outgoing",
    quote: { serverId: "2", type: 1, state: "available", senderId: null, direction: "outgoing" },
  });
  const ok: any = await f.run({ messageIds: ["msg_outgoing"], idempotencyKey: "outgoing-ok-k" });
  assert.equal(ok.isError, false);
  assert.equal(f.calls.length, 1);
});

test("wechat_forward requires private direct owner session + live freshness for cross-chat", async () => {
  for (const cross of [
    { destination: "u2", messageIds: ["msg_1"], idempotencyKey: "k1" },
    { sourceThreadId: "room2@chatroom", messageIds: ["msg_1"], idempotencyKey: "k2" },
    { sourceThreadId: "room2@chatroom", destination: "u2", messageIds: ["msg_1"], idempotencyKey: "k3" },
  ]) {
    const nonOwner = fixture({
      nativeChannelId: "u1",
      requesterSenderId: "u1",
      senderIsOwner: false,
      assertInvocationCurrent: () => {},
    });
    await assert.rejects(nonOwner.run(cross), /owner authorization/);
    assert.equal(nonOwner.calls.length, 0);

    // Owner without assertInvocationCurrent fails closed.
    const missingFreshness = fixture({
      nativeChannelId: "u1",
      requesterSenderId: "u1",
      senderIsOwner: true,
    });
    await assert.rejects(missingFreshness.run(cross), /owner authorization/);
    assert.equal(missingFreshness.calls.length, 0);

    // Owner inside a shared group chat is NEVER allowed to cross-chat forward.
    const groupOwner = fixture({
      nativeChannelId: "room@chatroom",
      requesterSenderId: "u1",
      senderIsOwner: true,
      assertInvocationCurrent: () => {},
    });
    await assert.rejects(groupOwner.run(cross), /private direct OpenClaw owner session/);
    assert.equal(groupOwner.calls.length, 0);

    // Owner with a non-owner-private memory audience fails closed.
    const wrongAudience = fixture({
      nativeChannelId: "u1",
      requesterSenderId: "u1",
      senderIsOwner: true,
      assertInvocationCurrent: () => {},
      memoryAudience: { kind: "conversation" },
      assertMemoryAudienceCurrent: () => {},
    });
    await assert.rejects(wrongAudience.run(cross), /private direct OpenClaw owner session/);
    assert.equal(wrongAudience.calls.length, 0);
  }

  let checks = 0;
  let audienceChecks = 0;
  const owner = fixture({
    nativeChannelId: "u1",
    requesterSenderId: "u1",
    senderIsOwner: true,
    assertInvocationCurrent: () => {
      checks += 1;
    },
    memoryAudience: { kind: "owner-private" },
    assertMemoryAudienceCurrent: () => {
      audienceChecks += 1;
    },
  });
  const res: any = await owner.run({
    sourceThreadId: "room@chatroom",
    destination: "u2",
    messageIds: ["msg_1", "msg_2"],
    mode: "separate",
    idempotencyKey: "owner-cross-1",
  });
  assert.equal(res.isError, false);
  assert.ok(checks >= 2);
  assert.ok(audienceChecks >= 2);
  assert.equal(owner.calls[0][1].sourceThreadId, "room@chatroom");
  assert.equal(owner.calls[0][1].destination, "u2");
  assert.equal(owner.calls[0][1].mode, "separate");
});

test("wechat_forward enforces source and destination allowlists including explicit group configuration", async () => {
  const owner = fixture({
    nativeChannelId: "u1",
    requesterSenderId: "u1",
    senderIsOwner: true,
    assertInvocationCurrent: () => {},
    memoryAudience: { kind: "owner-private" },
    assertMemoryAudienceCurrent: () => {},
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
  await assert.rejects(
    owner.run({
      destination: "unlisted@chatroom",
      messageIds: ["msg_1"],
      idempotencyKey: "blocked-unlisted-group-dest",
    }),
    /not permitted by channel policy/,
  );
  await assert.rejects(
    owner.run({
      sourceThreadId: "unlisted_peer",
      messageIds: ["msg_1"],
      idempotencyKey: "blocked-unlisted-dm-src",
    }),
    /Source WeChat conversation is not permitted by channel policy/,
  );
  await assert.rejects(
    owner.run({
      sourceThreadId: "unlisted@chatroom",
      messageIds: ["msg_1"],
      idempotencyKey: "blocked-unlisted-group-src",
    }),
    /Source WeChat conversation is not permitted by channel policy/,
  );
  assert.equal(owner.calls.length, 0);
});

test("wechat_forward validates arguments, polls safely across aborts, and marks expired/needs_review as errors", async () => {
  const f = fixture({
    nativeChannelId: "u1",
    requesterSenderId: "u1",
    senderIsOwner: true,
    assertInvocationCurrent: () => {},
  });
  await assert.rejects(f.run({ messageIds: [], idempotencyKey: "k" }), /between 1 and 100/);
  await assert.rejects(f.run({ messageIds: ["msg_1", "msg_1"], idempotencyKey: "k" }), /duplicate/);
  await assert.rejects(f.run({ messageIds: ["msg_1"], mode: "separate", title: "Nope", idempotencyKey: "k" }), /title is only supported/);
  await assert.rejects(f.run({ messageIds: ["msg_1"], idempotencyKey: "k", extra: true }), /Unsupported forward argument/);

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

  // Expired operation is marked as an error.
  f.initialState("expired");
  f.resultOverrides({});
  const expired: any = await f.run({ messageIds: ["msg_1"], idempotencyKey: "expired-k" });
  assert.equal(expired.isError, true);
  assert.equal(expired.details.state, "expired");

  // Abort during polling AFTER admission preserves the durable operationId instead of throwing.
  const abort = new AbortController();
  let invocationValid = true;
  const fAbort = fixture({
    nativeChannelId: "u1",
    requesterSenderId: "u1",
    senderIsOwner: true,
    assertInvocationCurrent: () => {
      if (!invocationValid) throw Error("stale invocation");
    },
  });
  fAbort.initialState("queued");
  fAbort.nextState("running");
  fAbort.onPoll(() => {
    invocationValid = false;
    abort.abort(new Error("turn cancelled"));
  });
  const preserved: any = await fAbort.run({ messageIds: ["msg_1"], idempotencyKey: "abort-poll-k" }, abort.signal);
  assert.equal(preserved.details.operationId, "op-fwd-1");
  assert.equal(preserved.details.idempotencyKey, "abort-poll-k");
  assert.equal(fAbort.calls.length, 1);

  // 5xx / transport error yields submission_unknown without retrying.
  f.failure(new NativeApiError(503, "unavailable", true));
  const unknown: any = await f.run({ messageIds: ["msg_1"], idempotencyKey: "unknown-k" });
  assert.equal(unknown.isError, true);
  assert.equal(unknown.details.state, "submission_unknown");
});

test("wechat_forward is registered and listed in openclaw.plugin.json", () => {
  const manifest = JSON.parse(readFileSync(new URL("../openclaw.plugin.json", import.meta.url), "utf8"));
  assert.ok(manifest.contracts.tools.includes("wechat_forward"));
  const registered: string[] = [];
  registerNativeForwardTools({
    registerTool: (_factory: any, opts: any) => {
      registered.push(...(opts?.names ?? []));
    },
  } as any);
  assert.deepEqual(registered, ["wechat_forward"]);
});
