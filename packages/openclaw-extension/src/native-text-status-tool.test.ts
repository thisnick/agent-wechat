import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import type { NativeWeChatClient, OwnTextStatus, SetOwnTextStatusInput, TextStatusIconCatalog } from "@agent-wechat/shared";
import type { OpenClawPluginApi, OpenClawPluginToolContext } from "openclaw/plugin-sdk/core";
import type { ensureNativeHost } from "./native-host.ts";
import { createNativeTextStatusTools, registerNativeTextStatusTool } from "./native-text-status-tool.ts";
import type { OwnerRouteResolver, OwnerSessionReader } from "./owner-session-guard.ts";

type FakeDeps = {
  sessions?: OwnerSessionReader;
  routing?: OwnerRouteResolver;
};

type FakeHostResult = Awaited<ReturnType<typeof ensureNativeHost>>;
type TextStatusClient = Pick<NativeWeChatClient, "ownTextStatus" | "textStatusIcons" | "setOwnTextStatus" | "clearOwnTextStatus">;

function fixture(extra: Record<string, unknown> = {}, deps: FakeDeps = {}) {
  const cfg = {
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
  const signals: Array<AbortSignal | undefined> = [];
  const hostStarts = { count: 0 };
  const context = {
    senderIsOwner: true,
    memoryAudience: { kind: "owner-private", agentId: "owner" },
    getRuntimeConfig: () => cfg,
    assertInvocationCurrent() {},
    assertMemoryAudienceCurrent() {},
    ...extra,
  } as unknown as OpenClawPluginToolContext & {
    senderIsOwner: unknown;
    assertInvocationCurrent: () => void;
    assertMemoryAudienceCurrent?: () => void;
  };
  let activeStatus: OwnTextStatus | null = null;
  let after = () => {};
  const fakeClient: TextStatusClient = {
    ownTextStatus: async (accountId, signal) => {
      calls.push(["get", accountId]);
      signals.push(signal);
      after();
      return { accountId, status: activeStatus };
    },
    textStatusIcons: async (accountId, signal): Promise<TextStatusIconCatalog> => {
      calls.push(["icons", accountId]);
      signals.push(signal);
      after();
      return {
        accountId,
        groups: [{ id: "3", name: "Activities", icons: [{ id: "1011", label: "Coffee", groupId: "3", groupName: "Activities", customLabelAllowed: false }] }],
      };
    },
    setOwnTextStatus: async (accountId, input: SetOwnTextStatusInput, key, signal): Promise<OwnTextStatus> => {
      calls.push(["set", accountId, input, key]);
      signals.push(signal);
      activeStatus = {
        statusId: "v2_1",
        iconId: input.iconId,
        iconLabel: input.iconLabel ?? "Coffee",
        text: input.text ?? "",
        visibility: input.visibility,
        createdAt: "2026-12-25T05:00:00Z",
        expiresAt: "2026-12-26T05:00:00Z",
      };
      after();
      return activeStatus;
    },
    clearOwnTextStatus: async (accountId, signal) => {
      calls.push(["clear", accountId]);
      signals.push(signal);
      const cleared = activeStatus !== null;
      const clearedStatusId = activeStatus?.statusId ?? null;
      activeStatus = null;
      after();
      return { accountId, cleared, clearedStatusId };
    },
  };
  const tools = createNativeTextStatusTools(context, {
    ...deps,
    host: async () => {
      hostStarts.count += 1;
      return { client: fakeClient } as unknown as FakeHostResult;
    },
  });
  return {
    tools,
    context,
    cfg,
    calls,
    signals,
    hostStarts,
    setStatus: (status: OwnTextStatus | null) => {
      activeStatus = status;
    },
    after: (fn: () => void) => {
      after = fn;
    },
    run: (input: unknown, signal?: AbortSignal) => tools[0].execute("test", input, signal),
  };
}

test("wechat_text_status is optional, off by default, and requires a live private owner session", () => {
  for (const senderIsOwner of [undefined, false, 1, "true"]) assert.equal(fixture({ senderIsOwner }).tools.length, 0);
  for (const memoryAudience of [undefined, { kind: "conversation" }]) assert.equal(fixture({ memoryAudience }).tools.length, 0);
  assert.equal(fixture({ assertMemoryAudienceCurrent: undefined }).tools.length, 0);
  assert.equal(fixture({ assertInvocationCurrent: undefined }).tools.length, 0);
  assert.equal(fixture({ agentAccountId: "other" }).tools.length, 0);
  assert.equal(fixture({ deliveryContext: { channel: "agent-wechat", accountId: "other" } }).tools.length, 0);
  assert.equal(fixture().tools.length, 1);
  assert.equal(fixture().tools[0].name, "wechat_text_status");

  const registered: unknown[][] = [];
  const fakeApi = {
    registerTool: (...args: unknown[]) => registered.push(args),
  } as unknown as OpenClawPluginApi;
  registerNativeTextStatusTool(fakeApi);
  assert.equal(registered.length, 1);
  assert.equal((registered[0][0] as { contextVersion: number }).contextVersion, 2);
  assert.deepEqual(registered[0][1], { names: ["wechat_text_status"], optional: true });

  const manifest = JSON.parse(readFileSync(new URL("../openclaw.plugin.json", import.meta.url), "utf8")) as {
    contracts: { tools: string[] };
    toolMetadata: Record<string, { optional?: boolean }>;
  };
  assert.ok(manifest.contracts.tools.includes("wechat_text_status"));
  assert.equal(manifest.toolMetadata.wechat_text_status?.optional, true);
});

test("wechat_text_status rejects invalid actions, prototype keys, missing visibility, and invalid fields", async () => {
  const f = fixture();
  for (const bad of [
    null,
    [],
    {},
    { action: "unknown" },
    // Prototype-property action names must be rejected and never fall through to clear.
    { action: "toString" },
    { action: "constructor" },
    { action: "valueOf" },
    { action: "hasOwnProperty" },
    { action: "get", iconId: "1011" },
    { action: "icons", text: "x" },
    { action: "clear", idempotencyKey: "k1" },
    // Missing explicit visibility is rejected instead of defaulting to everyone.
    { action: "set", iconId: "1011", text: "hi", idempotencyKey: "k1" },
    // Missing, blank, outer-padded, non-ASCII, control, or oversized idempotencyKey.
    { action: "set", iconId: "1011", text: "hi", visibility: "only_me" },
    { action: "set", iconId: "1011", text: "hi", visibility: "only_me", idempotencyKey: "   " },
    { action: "set", iconId: "1011", text: "hi", visibility: "only_me", idempotencyKey: " k1 " },
    { action: "set", iconId: "1011", text: "hi", visibility: "only_me", idempotencyKey: "k-中" },
    { action: "set", iconId: "1011", text: "hi", visibility: "only_me", idempotencyKey: "k\n1" },
    { action: "set", iconId: "1011", text: "hi", visibility: "only_me", idempotencyKey: "a".repeat(201) },
    // contactIds/labelIds disallowed (even as empty arrays) on everyone and only_me.
    { action: "set", iconId: "1011", visibility: "everyone", contactIds: ["wxid_peer"], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "everyone", contactIds: [], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "only_me", labelIds: [7], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "only_me", labelIds: [], idempotencyKey: "k1" },
    // visible_to and hidden_from require at least one contactId or labelId.
    { action: "set", iconId: "1011", visibility: "visible_to", idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "hidden_from", contactIds: [], labelIds: [], idempotencyKey: "k1" },
    // Invalid labelIds (0, negative, float, > u32::MAX, duplicate).
    { action: "set", iconId: "1011", visibility: "visible_to", labelIds: [0], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "visible_to", labelIds: [-1], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "visible_to", labelIds: [1.5], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "visible_to", labelIds: [4294967296], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "visible_to", labelIds: [7, 7], idempotencyKey: "k1" },
    // iconId / iconLabel UTF-8 byte limits, whitespace, and C1 control characters.
    { action: "set", iconId: " 1011 ", visibility: "only_me", idempotencyKey: "k1" },
    { action: "set", iconId: "中".repeat(22), visibility: "only_me", idempotencyKey: "k1" },
    { action: "set", iconId: "1011", iconLabel: "中".repeat(43), visibility: "only_me", idempotencyKey: "k1" },
    { action: "set", iconId: "1011", iconLabel: "bad\u0085label", visibility: "only_me", idempotencyKey: "k1" },
    // userdefine requires iconLabel <= 32 half-width units.
    { action: "set", iconId: "userdefine", visibility: "only_me", idempotencyKey: "k1" },
    { action: "set", iconId: "userdefine", iconLabel: "中".repeat(17), visibility: "only_me", idempotencyKey: "k1" },
    // Status text over 2000 half-width units or containing C0/C1 controls.
    { action: "set", iconId: "1011", text: "中".repeat(1001), visibility: "only_me", idempotencyKey: "k1" },
    { action: "set", iconId: "1011", text: "bad\x07text", visibility: "only_me", idempotencyKey: "k1" },
    { action: "set", iconId: "1011", text: "bad\u0085text", visibility: "only_me", idempotencyKey: "k1" },
    // Invalid contactIds (duplicate, C1 control, >256 UTF-8 bytes).
    { action: "set", iconId: "1011", visibility: "visible_to", contactIds: ["wxid_a", "wxid_a"], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "visible_to", contactIds: ["wxid_\u0085a"], idempotencyKey: "k1" },
    { action: "set", iconId: "1011", visibility: "visible_to", contactIds: ["中".repeat(86)], idempotencyKey: "k1" },
  ]) {
    await assert.rejects(f.run(bad), JSON.stringify(bad));
  }
  assert.equal(f.calls.length, 0);
  assert.equal(f.hostStarts.count, 0);
});

test("wechat_text_status executes all actions, propagates AbortSignal, and states audience", async () => {
  const f = fixture();
  const controller = new AbortController();

  const empty = await f.run({ action: "get" }, controller.signal);
  assert.deepEqual(empty.details, { accountId: "a", status: null, visibleTo: null });

  const noopClear = await f.run({ action: "clear" }, controller.signal);
  assert.deepEqual(noopClear.details, { accountId: "a", cleared: false, clearedStatusId: null });

  const icons = await f.run({ action: "icons" }, controller.signal);
  assert.equal((icons.details as TextStatusIconCatalog).groups[0].icons[0].id, "1011");

  // visible_to with contactIds + labelIds (and sibling empty array accepted).
  const allowResult = await f.run(
    {
      action: "set",
      iconId: "1011",
      text: "Coffee break",
      visibility: "visible_to",
      contactIds: ["wxid_peer1"],
      labelIds: [7],
      idempotencyKey: "key-1",
    },
    controller.signal,
  );
  assert.equal((allowResult.details as { visibleTo: string }).visibleTo, "Only contacts: wxid_peer1; labels: 7");
  assert.match((allowResult.content[0] as { text: string }).text, /Only contacts: wxid_peer1; labels: 7/);

  const live = await f.run({ action: "get" }, controller.signal);
  assert.equal((live.details as { status: OwnTextStatus }).status.statusId, "v2_1");
  assert.equal((live.details as { visibleTo: string }).visibleTo, "Only contacts: wxid_peer1; labels: 7");

  // everyone, only_me (icon-only + userdefine), and hidden_from (empty labelIds sibling).
  const pubResult = await f.run({ action: "set", iconId: "1011", visibility: "everyone", idempotencyKey: "key-2" });
  assert.equal((pubResult.details as { visibleTo: string }).visibleTo, "Everyone (all contacts allowed by your privacy settings)");

  const customResult = await f.run({ action: "set", iconId: "userdefine", iconLabel: "Focus", visibility: "only_me", idempotencyKey: "key-3" });
  assert.equal((customResult.details as { visibleTo: string }).visibleTo, "Only me");
  assert.equal((customResult.details as { status: OwnTextStatus }).status.text, "");
  assert.equal((customResult.details as { status: OwnTextStatus }).status.iconLabel, "Focus");

  const hiddenResult = await f.run({
    action: "set",
    iconId: "1011",
    visibility: "hidden_from",
    contactIds: ["wxid_b"],
    labelIds: [],
    idempotencyKey: "key-4",
  });
  assert.equal((hiddenResult.details as { visibleTo: string }).visibleTo, "Everyone except contacts: wxid_b");

  const cleared = await f.run({ action: "clear" }, controller.signal);
  assert.deepEqual(cleared.details, { accountId: "a", cleared: true, clearedStatusId: "v2_1" });

  assert.deepEqual(f.calls[3], [
    "set",
    "a",
    { iconId: "1011", text: "Coffee break", visibility: { kind: "visible_to", users: ["wxid_peer1"], labelIds: [7] } },
    "key-1",
  ]);
  assert.equal(f.signals[0], controller.signal);
  assert.equal(f.signals[1], controller.signal);
  assert.equal(f.signals[2], controller.signal);
  assert.equal(f.signals[3], controller.signal);
  assert.equal(f.signals[8], controller.signal);

  // Already-aborted signal rejects before starting the host.
  const aborted = new AbortController();
  aborted.abort(new Error("aborted"));
  const fresh = fixture();
  await assert.rejects(fresh.run({ action: "get" }, aborted.signal), /aborted/);
  assert.equal(fresh.hostStarts.count, 0);
});

test("wechat_text_status rejects mid-turn authority revocation and account config drift", async () => {
  const revoked = fixture();
  revoked.after(() => {
    revoked.context.senderIsOwner = false;
  });
  await assert.rejects(revoked.run({ action: "get" }), /private OpenClaw owner session/i);

  const staleInvocation = fixture();
  staleInvocation.after(() => {
    staleInvocation.context.assertInvocationCurrent = () => {
      throw Error("invocation expired");
    };
  });
  await assert.rejects(staleInvocation.run({ action: "icons" }), /invocation expired/);

  const drifted = fixture();
  drifted.after(() => {
    drifted.cfg.channels["agent-wechat"].native.accountId = "b";
  });
  await assert.rejects(drifted.run({ action: "get" }), /configuration changed/i);

  // Under host memoryAudience "owner-private", changing actions warn that the
  // change may already have been made and point back to `get` before retrying,
  // while reads omit the after-change warning.
  const setDrifted = fixture();
  setDrifted.after(() => {
    setDrifted.cfg.channels["agent-wechat"].native.accountId = "b";
  });
  await assert.rejects(
    setDrifted.run({ action: "set", iconId: "1011", text: "Coffee", visibility: "only_me", idempotencyKey: "k-owner-private" }),
    /configuration changed.*a change may already have been made.*action get before retrying/i,
  );
  assert.equal(setDrifted.calls.length, 1);

  const clearRevoked = fixture();
  clearRevoked.after(() => {
    clearRevoked.context.assertMemoryAudienceCurrent = () => {
      throw Error("audience expired");
    };
  });
  await assert.rejects(clearRevoked.run({ action: "clear" }), /audience expired.*a change may already have been made.*action get before retrying/i);
  assert.equal(clearRevoked.calls.length, 1);

  const readRevoked = fixture();
  readRevoked.after(() => {
    readRevoked.context.assertMemoryAudienceCurrent = () => {
      throw Error("audience expired");
    };
  });
  await assert.rejects(readRevoked.run({ action: "get" }), (err: unknown) => {
    assert.ok(err instanceof Error);
    assert.match(err.message, /audience expired/i);
    assert.doesNotMatch(err.message, /a change may already have been made/i);
    return true;
  });
});

test("wechat_text_status enforces Claude CLI stored-session privacy without sync reads on async hosts", async () => {
  const ownerDelivery = { channel: "agent-wechat", to: "wechat:wxid_owner", accountId: "default" };
  const ownerChat = {
    sessionId: "s1",
    chatType: "direct",
    delivery: { kind: "external", context: ownerDelivery },
  };
  const makeCli = (
    extra: Record<string, unknown> = {},
    initialStored: Record<string, unknown> | null = ownerChat,
    mode: "async-only" | "both" | "sync-only" = "async-only",
  ) => {
    let stored: Record<string, unknown> | null = initialStored;
    let reads = 0;
    let syncReads = 0;
    const sessions = {
      resolveStorePath: () => "/private/store",
      ...(mode !== "async-only"
        ? {
            getSessionEntry: () => {
              syncReads += 1;
              if (mode === "both") throw Error("deprecated sync getSessionEntry must not be called when getSessionEntryAsync exists");
              return stored;
            },
          }
        : {}),
      ...(mode !== "sync-only"
        ? {
            getSessionEntryAsync: async () => {
              reads += 1;
              return stored;
            },
          }
        : {}),
    } as unknown as OwnerSessionReader;
    const routing = {
      resolveAgentRoute: (input: { channel: string; peer?: { id: string } }) => ({
        agentId: "main",
        sessionKey: `agent:main:${input.channel}:direct:${String(input.peer?.id ?? "").toLowerCase()}`,
        dmScope: "per-channel-peer",
      }),
    } as unknown as OwnerRouteResolver;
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
    return {
      f,
      corrupt: () => {
        stored = { ...ownerChat, chatType: "group" };
      },
      getReads: () => reads,
      getSyncReads: () => syncReads,
    };
  };

  // Hidden from non-owners, group chats, disagreeing deliveryContext, background runs, and internal provenance.
  for (const extra of [
    { senderIsOwner: false },
    {
      sessionKey: "agent:main:agent-wechat:group:12345@chatroom",
      deliveryContext: { channel: "agent-wechat", to: "wechat:12345@chatroom", accountId: "default" },
    },
    { sessionKey: "agent:main:agent-wechat:group:12345@chatroom", deliveryContext: { channel: "agent-wechat", accountId: "default" } },
    { deliveryContext: { channel: "agent-wechat", to: "wechat:wxid_alice", accountId: "default" } },
    { backgroundRun: { sourceSessionKey: "agent:main:main" } },
    { inputProvenance: { kind: "internal_system" } },
    { inputProvenance: { kind: "inter_session" } },
  ]) {
    const hidden = makeCli(extra, ownerChat, "both");
    assert.equal(hidden.f.tools.length, 0, JSON.stringify(extra));
    assert.equal(hidden.getSyncReads(), 0);
  }

  // Context without deliveryContext.to still lists the tool for the owner's direct chat and checks the stored session on execute.
  const noTo = makeCli({ deliveryContext: { channel: "agent-wechat", accountId: "default" } }, ownerChat, "both");
  assert.equal(noTo.f.tools.length, 1);
  await noTo.f.run({ action: "get" });
  assert.equal(noTo.getSyncReads(), 0);
  assert.equal(noTo.getReads(), 3);

  // Every text-status read and change action is refused before any daemon request when the stored session is invalid.
  const allActions: Array<Record<string, unknown>> = [
    { action: "get" },
    { action: "icons" },
    { action: "set", iconId: "1011", text: "test", visibility: "only_me", idempotencyKey: "k-refuse" },
    { action: "clear" },
  ];
  for (const [label, stored] of [
    ["reset or stale", { ...ownerChat, sessionId: "s0" }],
    ["missing", null],
    ["spawned", { ...ownerChat, spawnedBy: "agent:main:main" }],
    ["non-direct", { ...ownerChat, chatType: "group" }],
    ["internal", { ...ownerChat, delivery: { kind: "internal" } }],
  ] as const) {
    const c = makeCli({}, stored, "both");
    assert.equal(c.f.tools.length, 1, label);
    for (const input of allActions) {
      await assert.rejects(c.f.run(input), /private OpenClaw owner session is required/i, `${label} ${String(input.action)}`);
    }
    assert.equal(c.f.calls.length, 0, `${label}: no daemon calls`);
    assert.equal(c.f.hostStarts.count, 0, `${label}: refused before host start`);
    assert.equal(c.getSyncReads(), 0);
  }

  // Older host without getSessionEntryAsync keeps sync visibility.
  const legacy = makeCli({ deliveryContext: undefined }, ownerChat, "sync-only");
  assert.equal(legacy.f.tools.length, 1);
  assert.equal(legacy.getSyncReads(), 1);
  assert.equal(makeCli({ deliveryContext: undefined }, null, "sync-only").f.tools.length, 0);

  // Mutation (`set`) warns that a change may already have been made (sync method absent).
  const setCase = makeCli();
  setCase.f.after(setCase.corrupt);
  await assert.rejects(
    setCase.f.run({ action: "set", iconId: "1011", text: "test", visibility: "only_me", idempotencyKey: "k-race" }),
    /a change may already have been made/i,
  );
  assert.ok(setCase.getReads() >= 3);

  // Mutation (`clear`) also warns that a change may already have been made and points to `get`.
  const clearCase = makeCli();
  clearCase.f.after(clearCase.corrupt);
  await assert.rejects(clearCase.f.run({ action: "clear" }), /a change may already have been made.*action get before retrying/i);

  // Read (`get`) fails with the plain owner-session error without the mutation warning.
  const readCase = makeCli();
  readCase.f.after(readCase.corrupt);
  await assert.rejects(readCase.f.run({ action: "get" }), (err: unknown) => {
    assert.ok(err instanceof Error);
    assert.match(err.message, /private OpenClaw owner session is required/i);
    assert.doesNotMatch(err.message, /a change may already have been made/i);
    return true;
  });
});
