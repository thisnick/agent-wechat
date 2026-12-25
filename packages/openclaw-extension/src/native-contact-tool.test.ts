import test from "node:test";
import assert from "node:assert/strict";
import { createNativeContactTools, registerNativeContactTools } from "./native-contact-tool.ts";
function fixture(extra: Record<string, unknown> = {}, deps: Record<string, unknown> = {}) {
  const cfg: any = {
    channels: {
      "agent-wechat": {
        native: {
          mode: "external",
          endpoint: "http://127.0.0.1:6174",
          accountId: "a",
          token: "fixture-secret",
          consumerStateDir: "/private/fixture",
        },
      },
    },
  };
  const calls: unknown[] = [];
  const context: any = {
    senderIsOwner: true,
    memoryAudience: { kind: "owner-private", agentId: "owner" },
    getRuntimeConfig: () => cfg,
    assertInvocationCurrent() {},
    assertMemoryAudienceCurrent() {},
    ...extra,
  };
  let after = () => {};
  const hostStarts = { count: 0 };
  const tools = createNativeContactTools(context, {
    ...deps,
    host: async () => (
      hostStarts.count++,
      {
        client: {
          contactRequests: async (...args: unknown[]) => {
            calls.push(["requests", ...args]);
            after();
            return { items: [] };
          },
          sendContactRequest: async (...args: unknown[]) => {
            calls.push(["send", ...args]);
            after();
            return { id: "op", accountId: "a", kind: "contact_mutation" };
          },
          acceptContactRequest: async (...args: unknown[]) => {
            calls.push(["accept", ...args]);
            after();
            return { id: "op", accountId: "a", kind: "contact_mutation" };
          },
          removeContact: async (...args: unknown[]) => {
            calls.push(["remove", ...args]);
            after();
            return { id: "op", accountId: "a", kind: "contact_mutation" };
          },
          deleteContactRequest: async (...args: unknown[]) => {
            calls.push(["delete", ...args]);
            after();
            return { id: "op", accountId: "a", kind: "contact_mutation" };
          },
          operation: async () => ({ id: "op", accountId: "other", kind: "group_mutation" }),
        },
      } as any
    ),
  });
  return {
    tools,
    context,
    cfg,
    calls,
    hostStarts,
    after: (fn: () => void) => {
      after = fn;
    },
    run: (input: unknown) => tools[1].execute("test", input),
  };
}
test("account-wide contact tools require a live trusted private owner, and are optional", () => {
  for (const senderIsOwner of [undefined, false, 1, "true"]) assert.equal(fixture({ senderIsOwner }).tools.length, 0);
  for (const memoryAudience of [undefined, { kind: "conversation" }]) assert.equal(fixture({ memoryAudience }).tools.length, 0);
  assert.equal(fixture({ assertMemoryAudienceCurrent: undefined }).tools.length, 0);
  assert.equal(fixture({ assertInvocationCurrent: undefined }).tools.length, 0);
  assert.equal(fixture({ agentAccountId: "other" }).tools.length, 0);
  assert.equal(fixture().tools.length, 2);
  const registered: any[] = [];
  registerNativeContactTools({ registerTool: (...args: any[]) => registered.push(args) } as any);
  assert.equal(registered[0][0].contextVersion, 2);
  assert.equal(registered[0][1].optional, true);
});
// OpenClaw's Claude CLI tool bridge (2026.12.20 `buildCliMcpGrantContext` ->
// `resolveGatewayScopedTools` -> `resolveOpenClawPluginToolInputs`) passes the
// owner bit, session, requester, invocation authority, `messageChannel`,
// `agentAccountId`, and `deliveryContext`, without a `memoryAudience` when no
// native memory plugin is loaded.
const ownerDelivery = { channel: "agent-wechat", to: "wechat:wxid_owner", accountId: "default" };
const ownerChat = {
  sessionId: "s1",
  chatType: "direct",
  delivery: {
    kind: "external",
    context: ownerDelivery,
  },
};
function cliBridge(
  extra: Record<string, unknown> = {},
  stored: any = ownerChat,
  resolve: (input: any) => any = (input) => ({
    agentId: "main",
    sessionKey: `agent:main:${input.channel}:direct:${String(input.peer.id).toLowerCase()}`,
    dmScope: "per-channel-peer",
  }),
  mode: "async-only" | "both" | "sync-only" = "async-only",
) {
  const store = {
    entry: stored,
    reads: 0,
    syncReads: 0,
    failReads: false,
    // From this asynchronous read on, return `laterEntry` instead.
    changeAtRead: Infinity,
    laterEntry: undefined as any,
  };
  const sessions: Record<string, unknown> = {
    resolveStorePath: () => "/private/store",
    ...(mode !== "async-only"
      ? {
          getSessionEntry: () => {
            store.syncReads += 1;
            if (mode === "both") throw Error("deprecated sync getSessionEntry must not be called when getSessionEntryAsync exists");
            return store.entry;
          },
        }
      : {}),
    ...(mode !== "sync-only"
      ? {
          getSessionEntryAsync: async () => {
            store.reads += 1;
            if (store.failReads) throw Error("store busy");
            return store.reads >= store.changeAtRead ? store.laterEntry : store.entry;
          },
        }
      : {}),
  };
  const routing = { resolveAgentRoute: resolve };
  const f = fixture(
    {
      memoryAudience: undefined,
      assertMemoryAudienceCurrent: undefined,
      agentId: "main",
      sessionKey: "agent:main:agent-wechat:direct:wxid_owner",
      sessionId: "s1",
      requesterSenderId: "wxid_owner",
      messageChannel: "agent-wechat",
      agentAccountId: "default",
      deliveryContext: ownerDelivery,
      ...extra,
    },
    { sessions, routing },
  );
  return Object.assign(f, { store });
}
const withRoute = (context: Record<string, unknown>, extra: Record<string, unknown> = {}) => ({
  ...ownerChat,
  ...extra,
  delivery: { kind: "external", context },
});
test("without a host memory audience, async hosts decide visibility from context without calling sync getSessionEntry", async () => {
  // Sync method completely absent (January 2027 OpenClaw host).
  const asyncOnly = cliBridge();
  assert.equal(asyncOnly.tools.length, 2);
  await asyncOnly.run({ action: "list" });
  assert.equal(asyncOnly.calls.length, 1);
  assert.equal(asyncOnly.store.reads, 3, "rereads before the host, before the effect and before release");

  // Both sync and async methods present (2026.12.20 host): sync method must never be called.
  const both = cliBridge({}, ownerChat, undefined, "both");
  assert.equal(both.tools.length, 2);
  await both.run({ action: "list" });
  assert.equal(both.store.syncReads, 0);
  assert.equal(both.store.reads, 3);

  // External direct chat on another channel and explicit external_user provenance stay visible.
  assert.equal(
    cliBridge(
      {
        requesterSenderId: "+15550100",
        sessionKey: "agent:main:whatsapp:direct:+15550100",
        messageChannel: "whatsapp",
        agentAccountId: "default",
        deliveryContext: { channel: "whatsapp", to: "+15550100", accountId: "default" },
        inputProvenance: { kind: "external_user" },
      },
      withRoute({ channel: "whatsapp", to: "+15550100" }),
    ).tools.length,
    2,
  );

  // If deliveryContext omits `to` (or deliveryContext itself is omitted while messageChannel +
  // agentAccountId + requesterSenderId are present), the exact DM route match still shows the
  // tools for the owner's DM while staying hidden from groups and non-owners.
  for (const extra of [{ deliveryContext: { channel: "agent-wechat", accountId: "default" } }, { deliveryContext: undefined }]) {
    const noTo = cliBridge(extra, ownerChat, undefined, "both");
    assert.equal(noTo.tools.length, 2, JSON.stringify(extra));
    await noTo.run({ action: "list" });
    assert.equal(noTo.store.syncReads, 0);
    assert.equal(noTo.store.reads, 3);
    assert.equal(cliBridge({ ...extra, senderIsOwner: false }, ownerChat, undefined, "both").tools.length, 0);
    assert.equal(cliBridge({ ...extra, sessionKey: "agent:main:agent-wechat:group:12345@chatroom" }, ownerChat, undefined, "both").tools.length, 0);
  }

  // Hidden from non-owners, group chats, other people, internal/background contexts, and shared/invalid routes.
  const routedTo = (route: any) => () => route;
  for (const [label, resolve] of [
    ["shared main DM scope", routedTo({ agentId: "main", sessionKey: "agent:main:agent-wechat:direct:wxid_owner", dmScope: "main" })],
    ["routed to another agent", routedTo({ agentId: "groups", sessionKey: "agent:main:agent-wechat:direct:wxid_owner", dmScope: "per-channel-peer" })],
    ["routed to another session", routedTo({ agentId: "main", sessionKey: "agent:main:direct:linked-owner", dmScope: "per-peer" })],
    ["no route", routedTo(undefined)],
    [
      "router failure",
      () => {
        throw Error("routing");
      },
    ],
  ] as const)
    assert.equal(cliBridge({}, ownerChat, resolve as any).tools.length, 0, label);
  for (const extra of [
    { senderIsOwner: false },
    { senderIsOwner: undefined },
    { assertInvocationCurrent: undefined },
    { requesterSenderId: undefined },
    // Group chats must stay hidden even for the owner (exact OpenClaw 2026.12.20 group shape + legacy forms).
    {
      sessionKey: "agent:main:agent-wechat:group:12345@chatroom",
      deliveryContext: { channel: "agent-wechat", to: "wechat:12345@chatroom", accountId: "default" },
    },
    { sessionKey: "agent:main:agent-wechat:group:1@chatroom", deliveryContext: { channel: "agent-wechat", to: "channel:1@chatroom", accountId: "default" } },
    {
      sessionKey: "agent:main:agent-wechat:group:1@chatroom",
      deliveryContext: { channel: "agent-wechat", to: "wechat:group:1@chatroom", accountId: "default" },
    },
    { deliveryContext: { channel: "agent-wechat", to: "wechat:12345@chatroom", accountId: "default" } },
    { deliveryContext: { channel: "agent-wechat", to: "channel:1@chatroom", accountId: "default" } },
    { deliveryContext: { channel: "agent-wechat", to: "wechat:wxid_alice", accountId: "default" } },
    { deliveryContext: { channel: "agent-wechat", to: "", accountId: "default" } },
    { deliveryContext: { channel: "agent-wechat", to: "wechat:wxid_owner", accountId: "b" } },
    { deliveryContext: { channel: "agent-wechat", accountId: "b" } },
    { deliveryContext: { channel: "whatsapp", to: "wxid_owner", accountId: "default" } },
    { deliveryContext: { channel: "", accountId: "default" } },
    { deliveryContext: { channel: "agent-wechat", to: "wechat:wxid_owner", accountId: "default", threadId: "9" } },
    { deliveryContext: { channel: "agent-wechat", accountId: "default", threadId: "9" } },
    { messageChannel: undefined, deliveryContext: undefined },
    { messageChannel: "webchat", deliveryContext: { channel: "webchat", to: "wxid_owner" } },
    { messageChannel: "cron", deliveryContext: { channel: "cron", to: "wxid_owner" } },
    { messageChannel: "heartbeat", deliveryContext: { channel: "heartbeat", to: "wxid_owner" } },
    { messageChannel: "voice", deliveryContext: { channel: "voice", to: "wxid_owner" } },
    { messageChannel: "webchat" },
    { backgroundRun: { sourceSessionKey: "agent:main:main" } },
    { inputProvenance: { kind: "internal_system" } },
    { inputProvenance: { kind: "inter_session" } },
    // The shared `main` DM scope, or a session keyed by another person.
    { sessionKey: "agent:main:main" },
    { sessionKey: "agent:main:agent-wechat:direct:wxid_alice" },
    { sessionKey: "agent:main:agent-wechat:group:wxid_owner" },
    { sessionId: undefined },
    { agentId: undefined },
    // An audience the host did resolve decides, even in the owner's direct chat.
    { memoryAudience: { kind: "conversation" } },
    { memoryAudience: { kind: "conversation" }, assertMemoryAudienceCurrent() {} },
    // A half-supplied audience is not the CLI bridge shape.
    { assertMemoryAudienceCurrent() {} },
  ]) {
    const hidden = cliBridge(extra, ownerChat, undefined, "both");
    assert.equal(hidden.tools.length, 0, JSON.stringify(extra));
    assert.equal(hidden.store.syncReads, 0, `sync getSessionEntry must not run for ${JSON.stringify(extra)}`);
  }

  // When memoryAudience is supplied, it decides without calling either session reader.
  const viaAudience = cliBridge({ memoryAudience: { kind: "owner-private", agentId: "owner" }, assertMemoryAudienceCurrent() {} }, null, undefined, "both");
  assert.equal(viaAudience.tools.length, 2);
  await viaAudience.run({ action: "list" });
  assert.equal(viaAudience.store.syncReads, 0);
  assert.equal(viaAudience.store.reads, 0);

  // Without a session reader the plugin cannot check, so it offers nothing.
  assert.equal(
    fixture({
      memoryAudience: undefined,
      assertMemoryAudienceCurrent: undefined,
      agentId: "main",
      sessionKey: "agent:main:agent-wechat:direct:wxid_owner",
      sessionId: "s1",
      requesterSenderId: "wxid_owner",
      deliveryContext: ownerDelivery,
    }).tools.length,
    0,
  );
});
test("older hosts without getSessionEntryAsync keep synchronous stored-session visibility", async () => {
  const valid = cliBridge({ messageChannel: undefined, agentAccountId: undefined, deliveryContext: undefined }, ownerChat, undefined, "sync-only");
  assert.equal(valid.tools.length, 2);
  assert.equal(valid.store.syncReads, 1);
  await valid.run({ action: "list" });
  assert.equal(valid.calls.length, 1);
  assert.equal(valid.store.syncReads, 4);

  for (const [label, stored] of [
    ["no stored session", null],
    ["group", { ...ownerChat, chatType: "group" }],
    ["cron (no external route)", { ...ownerChat, delivery: { kind: "none" } }],
    ["main (internal route)", { ...ownerChat, delivery: { kind: "internal" } }],
    ["spawned sub-agent", { ...ownerChat, spawnedBy: "agent:main:main" }],
    ["reset session", { ...ownerChat, sessionId: "s0" }],
    ["someone else's chat", withRoute({ channel: "agent-wechat", to: "wechat:wxid_alice" })],
    ["group route", withRoute({ channel: "agent-wechat", to: "channel:1@chatroom" })],
    ["thread", withRoute({ channel: "agent-wechat", to: "wechat:wxid_owner", threadId: "9" })],
    ["another WeChat account", withRoute({ channel: "agent-wechat", to: "wechat:wxid_owner", accountId: "b" })],
  ] as const)
    assert.equal(cliBridge({ deliveryContext: undefined }, stored, undefined, "sync-only").tools.length, 0, label);
});
test("every contact read and change action is refused before any daemon call when the stored session is not the owner's direct chat", async () => {
  const invalidStoredSessions = [
    ["reset or stale session", { ...ownerChat, sessionId: "s0" }],
    ["missing session", null],
    ["spawned sub-agent", { ...ownerChat, spawnedBy: "agent:main:main" }],
    ["non-direct (group)", { ...ownerChat, chatType: "group" }],
    ["internal delivery", { ...ownerChat, delivery: { kind: "internal" } }],
    ["no external delivery (cron)", { ...ownerChat, delivery: { kind: "none" } }],
  ] as const;
  const contactActions: Array<[0 | 1, Record<string, unknown>]> = [
    [0, { action: "list" }],
    [0, { action: "get", id: "wxid_peer" }],
    [0, { action: "find", query: "peer" }],
    [0, { action: "lookup", ids: ["wxid_peer"] }],
    [0, { action: "search", query: "peer" }],
    [0, { action: "remove", id: "wxid_peer" }],
    [1, { action: "list" }],
    [1, { action: "get", id: "req_1" }],
    [1, { action: "send", recipientRef: "opaque", message: "hello", idempotencyKey: "k1" }],
    [1, { action: "accept", id: "req_1", expectedVersion: "v1", idempotencyKey: "k2" }],
    [1, { action: "delete", id: "req_1", expectedVersion: "v1" }],
    [1, { action: "status", operationId: "op_1" }],
  ];
  for (const [label, stored] of invalidStoredSessions) {
    const f = cliBridge({}, stored, undefined, "both");
    assert.equal(f.tools.length, 2, `${label}: visible from context on async host`);
    for (const [toolIndex, input] of contactActions) {
      await assert.rejects(f.tools[toolIndex].execute("test", input), /private OpenClaw owner session is required/, `${label} ${String(input.action)}`);
    }
    assert.equal(f.calls.length, 0, `${label}: no daemon calls`);
    assert.equal(f.hostStarts.count, 0, `${label}: refused before host start`);
    assert.equal(f.store.syncReads, 0, `${label}: never called sync getSessionEntry`);
  }
});
test("the stored-session check is rerun before the effect and before release", async () => {
  const reset = cliBridge();
  reset.store.entry = { ...ownerChat, sessionId: "s2" };
  await assert.rejects(reset.run({ action: "list" }), /owner/);
  assert.equal(reset.calls.length, 0);
  assert.equal(reset.hostStarts.count, 0, "refused before the native host starts");
  const busy = cliBridge();
  busy.store.failReads = true;
  await assert.rejects(busy.run({ action: "list" }), /Could not read the OpenClaw session/);
  assert.equal(busy.hostStarts.count, 0);
  const rebound = cliBridge();
  rebound.after(() => {
    rebound.store.entry = withRoute({ channel: "agent-wechat", to: "wechat:wxid_alice" });
  });
  // A read that loses the owner chat after its call just reports the owner error...
  await assert.rejects(rebound.run({ action: "list" }), (error: Error) => /owner session is required$/.test(error.message));
  assert.equal(rebound.calls.length, 1);
  const readFails = cliBridge();
  readFails.after(() => {
    readFails.store.failReads = true;
  });
  await assert.rejects(readFails.run({ action: "list" }), (error: Error) => /^Could not read the OpenClaw session/.test(error.message));
  // ...while a mutation says the change may have happened and how to check it.
  const sent = cliBridge();
  sent.store.changeAtRead = 3; // the reread before the result is released
  sent.store.laterEntry = withRoute({ channel: "agent-wechat", to: "wechat:wxid_alice" });
  await assert.rejects(
    sent.run({ action: "send", recipientRef: "opaque", message: "hello", idempotencyKey: "same-key" }),
    /may already have been made.*same idempotency key/,
  );
  assert.equal(sent.calls.length, 1);
  const audience = cliBridge();
  audience.after(() => {
    audience.context.memoryAudience = { kind: "conversation" };
  });
  await assert.rejects(audience.run({ action: "list" }), /owner/);
});
test("contact tool rejects account spoofing, unrelated fields, malformed filters and uncertain-operation mismatches", async () => {
  const f = fixture();
  for (const input of [
    { action: "list", accountId: "other" },
    { action: "accept", id: "x", expectedVersion: "v" },
    { action: "list", direction: "both" },
    { action: "list", limit: 201 },
    { action: "send", recipientRef: "ref", message: "hi", idempotencyKey: "key", isOwner: true },
  ])
    await assert.rejects(f.run(input));
  assert.equal(f.calls.length, 0);
  await assert.rejects(f.run({ action: "status", operationId: "op" }), /identity/);
});
test("owner, audience and account changes are rechecked across awaits before result release", async () => {
  const f = fixture();
  f.after(() => {
    f.context.senderIsOwner = false;
  });
  await assert.rejects(f.run({ action: "list" }), /owner/);
  assert.equal(f.calls.length, 1);
  f.context.senderIsOwner = true;
  f.after(() => {
    f.cfg.channels["agent-wechat"].native.accountId = "other";
  });
  await assert.rejects(f.run({ action: "list" }), /configuration changed/);
  const g = fixture();
  g.context.assertInvocationCurrent = () => {
    throw Error("stale");
  };
  await assert.rejects(g.run({ action: "list" }), /stale/);
  assert.equal(g.calls.length, 0);

  // Under host memoryAudience "owner-private", changing actions on
  // wechat_contact_request warn that a change may already have been made, while
  // reads fail with the plain guard error.
  const sendDrifted = fixture();
  sendDrifted.after(() => {
    sendDrifted.cfg.channels["agent-wechat"].native.accountId = "other";
  });
  await assert.rejects(
    sendDrifted.run({ action: "send", recipientRef: "opaque", message: "hello", idempotencyKey: "k-owner-private" }),
    /configuration changed.*a change may already have been made.*same idempotency key/i,
  );
  assert.equal(sendDrifted.calls.length, 1);

  const acceptRevoked = fixture();
  acceptRevoked.after(() => {
    acceptRevoked.context.assertMemoryAudienceCurrent = () => {
      throw Error("audience expired");
    };
  });
  await assert.rejects(
    acceptRevoked.run({ action: "accept", id: "req-1", expectedVersion: "v1", idempotencyKey: "k-accept" }),
    /audience expired.*a change may already have been made.*same idempotency key/i,
  );
  assert.equal(acceptRevoked.calls.length, 1);

  const deleteRevoked = fixture();
  deleteRevoked.after(() => {
    deleteRevoked.context.assertMemoryAudienceCurrent = () => {
      throw Error("audience expired");
    };
  });
  await assert.rejects(
    deleteRevoked.run({ action: "delete", id: "req-1", expectedVersion: "v1" }),
    /audience expired.*a change may already have been made.*Inspect the request with list or get/i,
  );
  assert.equal(deleteRevoked.calls.length, 1);

  const readRevoked = fixture();
  readRevoked.after(() => {
    readRevoked.context.assertMemoryAudienceCurrent = () => {
      throw Error("audience expired");
    };
  });
  await assert.rejects(readRevoked.run({ action: "list" }), (error: unknown) => {
    assert.ok(error instanceof Error);
    assert.match(error.message, /audience expired/i);
    assert.doesNotMatch(error.message, /a change may already have been made/i);
    return true;
  });
});
test("one send preserves the caller's original greeting, recipient reference and stable key", async () => {
  const f = fixture();
  await f.run({
    action: "send",
    recipientRef: "opaque",
    message: "hello",
    idempotencyKey: "same-key",
  });
  assert.deepEqual(f.calls[0], ["send", "a", { recipientRef: "opaque", message: "hello" }, "same-key", undefined]);
});
test("removing a contact and deleting request history take no idempotency key", async () => {
  const f = fixture();
  await f.tools[0].execute("test", { action: "remove", id: "peer" });
  await f.run({ action: "delete", id: "request", expectedVersion: "v1" });
  assert.deepEqual(f.calls, [
    ["remove", "a", "peer", undefined],
    ["delete", "a", "request", "v1", undefined],
  ]);
  await assert.rejects(f.tools[0].execute("test", { action: "remove", id: "peer", idempotencyKey: "k" }), /fields/);
  await assert.rejects(f.run({ action: "delete", id: "request", expectedVersion: "v1", idempotencyKey: "k" }), /fields/);
});
