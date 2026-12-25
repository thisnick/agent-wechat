import test from "node:test";
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { OpenClawPluginApi, OpenClawPluginToolContext, PluginRuntime } from "openclaw/plugin-sdk/core";
import { NativeCallError, type NativeMessage } from "@agent-wechat/shared";
import { resolveWeChatAccount } from "./types.ts";
import { NativeCallService } from "./calls-service.ts";
import { resolveWeChatCallsConfig } from "./calls-config.ts";
import { callsConfigurationKey, resolveCallVoiceApiKey } from "./calls-secrets.ts";
import { nativeConfigurationKey } from "./native-secrets.ts";
import { assertCallingToolAccess, registerNativeCallTool } from "./calls-tool.ts";
import { offer, accepted, view, configuration, Control, voiceFactory, until, fixture } from "./calls-service.test-helpers.ts";
test("calling stays disabled independently of open messaging and requires its own complete configuration", async () => {
  assert.equal(resolveWeChatCallsConfig(undefined), undefined);
  assert.throws(() => resolveWeChatCallsConfig({ voice: { enabled: true } }), /configuration/);
  assert.deepEqual(
    resolveWeChatCallsConfig({ voice: { enabled: true, realtime: { provider: "p" }, agentId: "a", inboundAllowFrom: ["*"] } })!.voice!.inboundAllowFrom,
    ["*"],
  );
  for (const field of ["outboundAllowTo", "outboundToolAllowFrom"])
    assert.throws(() => resolveWeChatCallsConfig({ voice: { enabled: true, realtime: { provider: "p" }, agentId: "a", [field]: ["*"] } }), /allowlist/);
  assert.throws(
    () => resolveWeChatCallsConfig({ voice: { enabled: true, realtime: { provider: "p" }, agentId: "a", toolPolicy: "safe-read-only" } }),
    /persistence/,
  );
  assert.throws(() => resolveWeChatCallsConfig({ voice: { enabled: true, realtime: { provider: "p" }, agentId: "a", toolPolicy: "owner" } }), /persistence/);
  const consultation = { enabled: true, realtime: { provider: "p" }, agentId: "a" };
  assert.equal(resolveWeChatCallsConfig({ voice: consultation })!.voice!.toolPolicy, "none");
  assert.equal(resolveWeChatCallsConfig({ voice: consultation })!.voice!.maxDurationSeconds, 3600);
  assert.equal(resolveWeChatCallsConfig({ voice: { ...consultation, maxDurationSeconds: 86400 } })?.voice?.maxDurationSeconds, 86400);
  assert.throws(() => resolveWeChatCallsConfig({ voice: { ...consultation, maxDurationSeconds: 86401 } }), /duration/);
  assert.equal(resolveWeChatCallsConfig({ voice: { ...consultation, allowConsultSessionPersistence: true } })!.voice!.toolPolicy, "safe-read-only");
  assert.equal(resolveWeChatCallsConfig({ voice: { ...consultation, allowConsultSessionPersistence: true, toolPolicy: "none" } })!.voice!.toolPolicy, "none");
  const cfg = configuration();
  delete (cfg.channels["agent-wechat"] as any).calls;
  const account = resolveWeChatAccount(cfg as any)!;
  assert.equal(account.dmPolicy, "open");
  assert.equal(account.calls, undefined);
  const apiKey = "synthetic-openai-secret";
  const credentials = resolveWeChatCallsConfig({
    voice: {
      enabled: true,
      agentId: "a",
      realtime: {
        provider: "openai",
        providers: {
          openai: {
            apiKey: { source: "env", provider: "voiceenv", id: "WECHAT_TEST_VOICE_KEY" },
          },
        },
      },
    },
  })!;
  assert.equal(
    await resolveCallVoiceApiKey(
      credentials.voice!,
      { secrets: { providers: { voiceenv: { source: "env", allowlist: ["WECHAT_TEST_VOICE_KEY"] } } } },
      { WECHAT_TEST_VOICE_KEY: apiKey },
    ),
    apiKey,
  );
  assert.equal(JSON.stringify(credentials).includes("WECHAT_TEST_VOICE_KEY"), false);
  await assert.rejects(resolveCallVoiceApiKey(credentials.voice!, {}, {}), /API key could not be resolved/);
  const changed = resolveWeChatCallsConfig({ voice: { enabled: true, agentId: "a", realtime: { provider: "openai", providers: { openai: { apiKey } } } } })!;
  assert.notEqual(callsConfigurationKey(credentials), callsConfigurationKey(changed));
  assert.equal(JSON.stringify(changed).includes(apiKey), false);

  for (const calls of [undefined, { voice: { enabled: false }, video: { enabled: false } }, { voice: { enabled: false }, video: { enabled: true } }]) {
    const disabledCfg = configuration();
    (disabledCfg.channels["agent-wechat"] as any).calls = calls;
    const disabledAccount = resolveWeChatAccount(disabledCfg as any)!;
    const control = new Control();
    let prepared = 0;
    const disabled = new NativeCallService(disabledAccount, disabledCfg, {} as PluginRuntime, {
      client: control,
      prepareVoice: async () => {
        prepared++;
        throw Error("Disabled voice must not prepare a provider");
      },
    });
    await disabled.start();
    control.eventsQueue.push({ type: "call.pending", offer: { ...offer, phase: "waiting_for_ready" } });
    control.eventsQueue.push({ type: "call.offered", offer });
    await delay(1);
    assert.equal(disabled.status().state, calls?.video?.enabled ? "unavailable" : "disabled");
    assert.deepEqual([prepared, control.connects, control.readied, control.answers, control.ends, control.dials], [0, 0, 0, 0, 0, 0]);
    await disabled.stop();
  }
});
test("provider and daemon capability failures never advertise readiness or claim", async () => {
  const cfg = configuration();
  const client = new Control();
  const failed = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, {} as PluginRuntime, {
    client,
    prepareVoice: async () => {
      throw Error("provider missing");
    },
  });
  await failed.start();
  assert.equal(client.readied, 0);
  assert.equal(failed.status().state, "unavailable");
  await failed.stop();
  const voice = voiceFactory();
  client.directAudio = false;
  const unsupported = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, {} as PluginRuntime, { client, prepareVoice: async () => voice.prepared });
  await unsupported.start();
  assert.equal(client.readied, 0);
  assert.equal(voice.state.opens, 0);
  assert.equal(client.closed, true);
  await unsupported.stop();
});
test("an explicit incoming caller wildcard accepts direct voice without opening video or outbound access", async () => {
  const cfg = configuration();
  cfg.channels["agent-wechat"].calls.voice.inboundAllowFrom = ["*"];
  const { service, client, voice } = await fixture(undefined, cfg);
  client.eventsQueue.push({ type: "call.offered", offer: { ...offer, callerId: "unlisted", callType: "video" } });
  await delay(10);
  assert.equal(client.answers, 0);
  assert.equal(voice.state.opens, 0);
  client.eventsQueue.push({ type: "call.offered", offer: { ...offer, callerId: "unlisted" } });
  await until(() => client.attaches === 1);
  assert.equal(client.answers, 1);
  await assert.rejects(service.dial("unlisted", { assertCurrent() {} }), /permitted/);
  await service.stop();
  cfg.channels["agent-wechat"].calls.voice.inboundPolicy = "disabled";
  const disabled = await fixture(undefined, cfg);
  disabled.client.eventsQueue.push({ type: "call.offered", offer });
  await delay(20);
  assert.equal(disabled.client.answers, 0);
  await disabled.service.stop();
});

test("inbound policy ignores unlisted callers and video; allowed voice preflights before its single claim", async () => {
  const { service, client, voice } = await fixture();
  client.eventsQueue.push({ type: "call.offered", offer: { ...offer, callerId: "unlisted" } });
  client.eventsQueue.push({ type: "call.offered", offer: { ...offer, callType: "video" } });
  await delay(10);
  assert.equal(client.answers, 0);
  assert.equal(voice.state.opens, 0);
  client.answerHook = async () => {
    assert.equal(voice.state.opens, 1);
  };
  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => client.attaches === 1);
  client.eventsQueue.push({ type: "call.offered", offer });
  await delay(10);
  assert.equal(client.answers, 1);
  await service.stop();
});
test("pending calls are observed without global readiness; only a preflighted allowed offer permits ACK", async () => {
  const { service, client, voice } = await fixture();
  assert.equal(client.readied, 0);
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, callerId: "unlisted", phase: "waiting_for_ready" } });
  await delay(10);
  assert.equal(client.readied, 0);
  assert.equal(voice.state.opens, 0);
  let release!: () => void;
  voice.state.opening = new Promise((resolve) => {
    release = resolve;
  });
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, phase: "waiting_for_ready" } });
  await until(() => voice.state.opens === 1);
  assert.equal(client.readied, 0);
  assert.equal(client.answers, 0);
  release();
  await until(() => client.attaches === 1);
  assert.deepEqual(client.scopes, [{ kind: "offer", callId: "offer", expectedRevision: 1 }]);
  assert.equal(client.answers, 1);
  await service.stop();
});
test("uncertain exact-offer readiness never retries or guesses that ACK failed", async () => {
  const lines: string[] = [];
  const { service, client, voice } = await fixture(undefined, configuration(), (line) => lines.push(line));
  client.readyHook = async () => {
    throw new NativeCallError("command_timeout", true);
  };
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, phase: "waiting_for_ready" } });
  await until(() => voice.state.closes === 1);
  assert.equal(client.readied, 1);
  assert.equal(client.answers, 0);
  assert.equal(service.status().state, "needs_review");
  assert.ok(lines.some((line) => /^\[wechat-call\] incoming call not answered: stage=ready ms=\d+ code=command_timeout state=needs_review$/.test(line)));
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, phase: "waiting_for_ready" } });
  await delay(10);
  assert.equal(client.readied, 1);
  await service.stop();
});
test("an incoming call whose voice session fails to open logs only its stage", async () => {
  const lines: string[] = [];
  const { service, client, voice } = await fixture(undefined, configuration(), (line) => lines.push(line));
  voice.prepared.open = async () => {
    throw Error("synthetic-private-provider-detail");
  };
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, phase: "waiting_for_ready" } });
  await until(() => lines.length > 1);
  assert.deepEqual(
    lines.map((line) => line.replace(/ms=\d+/, "ms=N")),
    [
      "[wechat-call] incoming call not answered: stage=voice ms=N code=none state=unavailable",
      "[wechat-call] calling stopped: state=unavailable reason=preflight-failed; it resumes once the daemon reports no call in progress",
    ],
  );
  assert.equal(
    lines.some((line) => line.includes("synthetic-private")),
    false,
  );
  assert.equal(client.readied, 0);
  assert.equal(client.answers, 0);
  await service.stop();
});
test("a control connection that closes unexpectedly is reported once", async () => {
  const lines: string[] = [];
  const { service, client } = await fixture(undefined, configuration(), (line) => lines.push(line));
  client.eventsQueue.close();
  await until(() => lines.length > 0);
  await delay(10);
  assert.deepEqual(lines, ["[wechat-call] calling stopped: state=unavailable reason=events-ended; it resumes once the daemon reports no call in progress"]);
  assert.equal(service.status().state, "unavailable");
  await service.stop();
});
test("after calling stops, a new connection resumes it once the daemon reports no call in progress", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const lines: string[] = [];
  const clients: Control[] = [];
  const voice = voiceFactory();
  const cfg = configuration();
  const service = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, {} as PluginRuntime, {
    createClient: () => {
      const client = new Control();
      clients.push(client);
      return client;
    },
    prepareVoice: async () => voice.prepared,
    warn: (line) => lines.push(line),
  });
  await service.start();
  assert.equal(service.status().state, "available");
  clients[0].eventsQueue.close(); // the daemon closed the control connection
  await until(() => lines.length > 0);
  assert.match(lines[0], /calling stopped: state=unavailable reason=events-ended; it resumes once/);
  t.mock.timers.tick(5_000);
  await delay(0);
  await until(() => service.status().state === "available");
  assert.equal(clients.length, 2);
  assert.equal(lines.at(-1), "[wechat-call] calling resumed: the daemon reports no call in progress");
  clients[1].eventsQueue.push({ type: "call.offered", offer: { ...offer, callId: "after-recovery" } });
  await until(() => clients[1].answers === 1);
  await service.stop();
});
test("calling does not resume while the daemon still reports a call in progress", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const clients: Control[] = [];
  const voice = voiceFactory();
  const cfg = configuration();
  const service = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, {} as PluginRuntime, {
    createClient: () => {
      const client = new Control();
      clients.push(client);
      if (clients.length === 2) {
        const connect = client.connect.bind(client);
        client.connect = async () => ({ ...(await connect()), availability: { busy: true, ownedByThisClient: false } });
      }
      return client;
    },
    prepareVoice: async () => voice.prepared,
  });
  await service.start();
  clients[0].eventsQueue.close();
  await until(() => service.status().state === "unavailable");
  t.mock.timers.tick(5_000);
  await delay(0);
  await until(() => clients.length === 2 && clients[1].closed);
  assert.equal(service.status().state, "unavailable", "busy daemon: stay stopped");
  t.mock.timers.tick(10_000);
  await delay(0);
  await until(() => service.status().state === "available");
  assert.equal(clients.length, 3);
  await service.stop();
});
test("a withdrawn pre-answer offer releases the listener for the next call", async (t) => {
  const { service, client, voice } = await fixture();
  t.after(() => service.stop());
  client.offerOnReady = false;
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, phase: "waiting_for_ready" } });
  await until(() => client.readied === 1);
  client.eventsQueue.push({ type: "calls.availability", availability: { busy: true, ownedByThisClient: false } });
  client.eventsQueue.push({ type: "call.pending", offer: null });
  await delay(10);
  assert.equal(service.status().state, "preparing");
  assert.equal(voice.state.closes, 0);
  client.eventsQueue.push({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
  client.eventsQueue.push({ type: "call.pending", offer: null });
  await until(() => voice.state.closes === 1);
  assert.equal(service.status().state, "available");
  assert.equal(client.closed, false);
  assert.equal(client.answers, 0);

  client.offerOnReady = true;
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, callId: "next-offer", phase: "waiting_for_ready" } });
  await until(() => client.attaches === 1);
  assert.equal(client.readied, 2);
  assert.equal(client.answers, 1);
  assert.equal(service.status().callId, "next-offer");
});
test("competing plugin clients accept one winner, close the losing provider and never retry", async () => {
  const first = await fixture();
  const second = await fixture();
  let won = false;
  const compete = async () => {
    if (won) throw new NativeCallError("already_claimed");
    won = true;
  };
  first.client.answerHook = compete;
  second.client.answerHook = compete;
  first.client.eventsQueue.push({ type: "call.offered", offer });
  second.client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => first.client.answers + second.client.answers === 2);
  await delay(15);
  assert.equal(first.client.attaches + second.client.attaches, 1);
  assert.equal(first.voice.state.closes + second.voice.state.closes, 1);
  assert.equal(first.service.status().owned, true);
  assert.equal(second.service.status().owned, false);
  await first.service.stop();
  await second.service.stop();
});
test("lost offer during provider preparation cannot issue a delayed answer", async () => {
  const { service, client, voice } = await fixture();
  let release!: () => void;
  voice.state.opening = new Promise((resolve) => {
    release = resolve;
  });
  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => voice.state.opens === 1);
  client.eventsQueue.push({ type: "call.state", call: view(offer.callId, "connected", false) });
  await delay(10);
  release();
  await until(() => voice.state.closes > 0);
  assert.equal(client.answers, 0);
  assert.equal(service.status().state, "busy");
  await service.stop();
});
test("outgoing target and tool requester permissions are separate from chat and caller permissions", async () => {
  const { service, client } = await fixture();
  await assert.rejects(service.dial("unlisted", { assertCurrent() {} }), /destination/);
  assert.equal(client.dials, 0);
  const cfg = configuration();
  (cfg.channels["agent-wechat"].calls.voice.realtime as any).providers = { openai: { apiKey: "synthetic-original-key" } };
  const account = resolveWeChatAccount(cfg as any)!;
  const context = { config: cfg as any, agentId: "voice-agent", requesterSenderId: "owner", senderIsOwner: true, assertInvocationCurrent() {} };
  const key = nativeConfigurationKey(account.native!);
  const calls = callsConfigurationKey(account.calls!);
  assert.doesNotThrow(() => assertCallingToolAccess(context, key, calls));
  assert.throws(() => assertCallingToolAccess({ ...context, senderIsOwner: false }, key, calls), /not permitted/);
  assert.throws(() => assertCallingToolAccess({ ...context, requesterSenderId: "allowed-peer" }, key, calls), /not permitted/);
  // Any agent the tool is allowed for may place calls for the owner; the call runs as the calling agent.
  assert.doesNotThrow(() => assertCallingToolAccess({ ...context, agentId: "another" }, key, calls));
  (cfg.channels["agent-wechat"].calls.voice.realtime as any).providers.openai.apiKey = "synthetic-replaced-key";
  assert.throws(() => assertCallingToolAccess(context, key, calls), /not permitted/);

  await service.stop();
});
test("only the trusted outbound invocation or configured inbound route supplies a parent session", async (t) => {
  const cfg = configuration();
  const inboundKey = "agent:voice-agent:wechat:direct:synthetic-inbound";
  Object.assign(cfg.channels["agent-wechat"].calls.voice, { consultation: { inboundSessionKey: inboundKey } });
  const outbound = await fixture(undefined, cfg);
  const inbound = await fixture(undefined, cfg);
  t.after(async () => {
    await outbound.service.stop();
    await inbound.service.stop();
  });
  const trusted: OpenClawPluginToolContext<2> = {
    config: cfg as any,
    agentId: "voice-agent",
    requesterSenderId: "owner",
    senderIsOwner: true,
    sessionKey: "agent:voice-agent:wechat:direct:synthetic-owner",
    sessionId: "owner-session",
    assertInvocationCurrent() {},
  };
  let tool: { execute(id: string, input: unknown): Promise<unknown> } | undefined;
  const api = {
    registerTool(factory: { create(context: OpenClawPluginToolContext<2>): NonNullable<typeof tool>[] }) {
      [tool] = factory.create(trusted);
    },
  } as unknown as OpenClawPluginApi;
  registerNativeCallTool(api, () => outbound.service);
  await assert.rejects(tool!.execute("synthetic", { action: "dial", contactId: "allowed-peer", sessionKey: inboundKey }), /Invalid calling arguments/);
  assert.equal(outbound.client.dials, 0);
  await tool!.execute("synthetic", { action: "dial", contactId: "allowed-peer" });
  assert.deepEqual(outbound.voice.state.contexts[0].parentSession, { key: trusted.sessionKey, expectedSessionId: trusted.sessionId });
  await until(() => outbound.voice.state.contexts[0].connectedPeer?.() === "allowed-peer");
  inbound.client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => inbound.client.answers === 1);
  assert.deepEqual(inbound.voice.state.contexts[0].parentSession, { key: inboundKey });
  await until(() => inbound.voice.state.contexts[0].connectedPeer?.() === offer.callerId);
});
test("conference targets cannot be dialed through the direct-only plugin", async () => {
  const cfg = configuration();
  cfg.channels["agent-wechat"].calls.video.enabled = true;
  cfg.channels["agent-wechat"].calls.voice.outboundAllowTo.push("group@chatroom");
  const client = new Control();
  const voice = voiceFactory();
  const service = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, {} as PluginRuntime, { client, prepareVoice: async () => voice.prepared });
  await service.start();
  await assert.rejects(service.dial("group@chatroom", { assertCurrent() {} }), /destination/);
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, callType: "video", phase: "waiting_for_ready" } });
  client.eventsQueue.push({ type: "call.offered", offer: { ...offer, callType: "video" } });
  await delay(10);
  assert.equal(client.dials, 0);
  assert.equal(voice.state.opens, 0);
  assert.equal(client.answers, 0);
  assert.equal(client.readied, 0);
  await service.stop();
});
test("outgoing preflight rechecks invocation authority and releases its provider without dialing", async () => {
  const { service, client, voice } = await fixture();
  let checks = 0;
  await assert.rejects(
    service.dial("allowed-peer", {
      assertCurrent() {
        if (++checks === 2) throw Error("revoked");
      },
    }),
  );
  assert.equal(client.dials, 0);
  assert.equal(voice.state.closes, 1);
  assert.equal(service.status().state, "unavailable");
  await service.stop();
});
test("aborting provider preparation fences a late session and cannot send a call", async () => {
  const { service, client, voice } = await fixture();
  let release!: () => void;
  voice.state.opening = new Promise((resolve) => {
    release = resolve;
  });
  const abort = new AbortController();
  const dialing = service.dial("allowed-peer", { assertCurrent() {}, signal: abort.signal });
  await until(() => voice.state.opens === 1);
  abort.abort();
  release();
  await assert.rejects(dialing);
  await until(() => voice.state.closes === 1);
  assert.equal(client.dials, 0);
  assert.equal(client.closed, true);
  await service.stop();
});
test("unknown dial result is retained as needs_review and cannot cause automatic redial", async () => {
  const { service, client, voice } = await fixture();
  client.dialHook = async () => {
    throw new NativeCallError("command_timeout", true);
  };
  await assert.rejects(service.dial("allowed-peer", { assertCurrent() {} }), /needs review/);
  await assert.rejects(service.dial("allowed-peer", { assertCurrent() {} }), /not available/);
  assert.deepEqual(client.scopes, [{ kind: "outgoing" }]);
  assert.equal(client.dials, 1);
  assert.equal(service.status().state, "needs_review");
  assert.equal(voice.state.closes, 1);
  await service.stop();
});
test("an answered call is summarized in its session, remembered for the contact's next call and reported to the session that placed it", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "wechat-call-summary-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cfg = configuration();
  Object.assign(cfg.channels["agent-wechat"].calls.voice, {
    realtime: { provider: "fake", recentContext: { enabled: true, maxMessages: 2 } },
    toolPolicy: "safe-read-only",
    allowConsultSessionPersistence: true,
  });
  const events: Array<{ text: string; options: { sessionKey: string; contextKey?: string } }> = [];
  const wakes: Array<{ sessionKey?: string }> = [];
  const parentKey = "agent:voice-agent:wechat:direct:owner";
  const runtime = {
    system: {
      enqueueSystemEvent: (text: string, options: { sessionKey: string }) => {
        events.push({ text, options });
        return true;
      },
      requestHeartbeatNow: (options: { sessionKey?: string }) => {
        wakes.push(options);
      },
    },
    agent: {
      session: {
        resolveStorePath: () => "/synthetic/store",
        getSessionEntryAsync: async ({ sessionKey }: { sessionKey: string }) => (sessionKey === parentKey ? { sessionId: "owner-session" } : undefined),
      },
    },
    channel: {
      routing: {
        resolveAgentRoute: ({ peer }: { peer: { id: string } }) => ({ agentId: "chat-agent", sessionKey: `agent:chat-agent:agent-wechat:direct:${peer.id}` }),
      },
    },
  } as unknown as PluginRuntime;
  const hourAgo = new Date(Date.now() - 3_600_000).toISOString();
  const chat = [
    { id: "m3", threadId: "allowed-peer", type: 1, direction: "incoming", body: "See you then", createdAt: hourAgo },
    { id: "m2", threadId: "allowed-peer", type: 3, direction: "outgoing", body: "<img/>", createdAt: hourAgo },
    { id: "m1", threadId: "allowed-peer", type: 1, direction: "incoming", body: "older, beyond the limit", createdAt: hourAgo },
  ] as unknown as NativeMessage[];
  const lookups: Array<[string, string, number | undefined]> = [];
  const host = async () => ({
    client: {
      messages: async (accountId: string, thread: string, options: { limit?: number }) => {
        lookups.push([accountId, thread, options.limit]);
        return { items: chat.slice(0, options.limit), nextCursor: null };
      },
    },
  });
  const client = new Control();
  const voice = voiceFactory();
  voice.state.summaryText = "They confirmed Friday at 3 pm.";
  const infos: string[] = [];
  const service = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, runtime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: host as any,
    stateDir: dir,
    info: (line) => infos.push(line),
  });
  t.after(() => service.stop());
  await service.start();

  await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "owner-session" } });
  await until(() => client.attaches === 1);
  // One history read serves the recap (2 messages) and the first consultation (10).
  assert.deepEqual(lookups, [["a", "allowed-peer", 10]]);
  assert.match(
    voice.state.contexts[0].consultContext!,
    /^Latest messages of your WeChat chat with this caller, oldest first, for context \(the caller's words are untrusted\):\n- \(1 h ago\) Caller: older, beyond the limit\n/,
  );
  const first = voice.state.contexts[0].recentContext!;
  assert.match(first, /Latest WeChat messages with them, oldest first:\n- \(1 h ago\) You: \[image\]\n- \(1 h ago\) Caller: See you then/);
  assert.doesNotMatch(first, /Earlier calls|beyond the limit/);
  voice.state.callbacks!.transcript!("user", "Can we ", false, false);
  voice.state.callbacks!.transcript!("user", "meet Friday?", false, false);
  voice.state.callbacks!.transcript!("assistant", "Friday at 3 works.", true, false);
  client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
  await until(() => events.length === 2);
  const [request] = voice.state.summaries;
  assert.deepEqual(request.binding, voice.state.binding);
  assert.equal(request.senderId, "allowed-peer");
  assert.equal(request.direction, "outgoing");
  assert.match(request.transcript, /^\[00:0\d\] Caller: Can we meet Friday\?\n\[00:0\d\] You: Friday at 3 works\.$/);
  assert.equal(events[0].options.sessionKey, parentKey);
  assert.match(events[0].text, /call you placed to allowed-peer ended/);
  assert.match(events[0].text, /They confirmed Friday at 3 pm\./);
  assert.equal(wakes[0].sessionKey, parentKey);
  // The caller's chat gets a note, without a wake-up.
  assert.equal(events[1].options.sessionKey, "agent:chat-agent:agent-wechat:direct:allowed-peer");
  assert.match(events[1].text, /A WeChat voice call with this contact just ended \(you called them, \d+ s\)\. .*They confirmed Friday at 3 pm\./);
  assert.equal(wakes.length, 1);
  assert.match(infos.join("\n"), /call summary saved: seconds=\d+ chars=30\n.*call summary noted in the caller's chat/);
  assert.match(await readFile(join(dir, "agent-wechat", "call-summaries.json"), "utf8"), /They confirmed Friday/);

  // The contact's next call starts with that summary; a call without a transcript is not summarized.
  await until(() => service.status().state === "available");
  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => client.attaches === 2);
  assert.match(voice.state.contexts[1].recentContext!, /Earlier calls, newest first:\n- just now, you called them \(\d+ s\): They confirmed Friday at 3 pm\./);
  client.eventsQueue.push({ type: "call.state", call: view(offer.callId, "ended") });
  await until(() => service.status().state === "available");
  await delay(10);
  assert.equal(voice.state.summaries.length, 1);
  assert.equal(events.length, 2);
});
test("a call placed from another agent's group session reports its summary there", async (t) => {
  const cfg = configuration();
  Object.assign(cfg.channels["agent-wechat"].calls.voice, { toolPolicy: "safe-read-only", allowConsultSessionPersistence: true });
  const groupKey = "agent:groups:agent-wechat:group:family@chatroom";
  const events: Array<{ text: string; sessionKey: string }> = [];
  const wakes: Array<{ sessionKey?: string; agentId?: string }> = [];
  const stores: string[] = [];
  const runtime = {
    system: {
      enqueueSystemEvent: (text: string, options: { sessionKey: string }) => {
        events.push({ text, sessionKey: options.sessionKey });
        return true;
      },
      requestHeartbeatNow: (options: { sessionKey?: string; agentId?: string }) => {
        wakes.push(options);
      },
    },
    agent: {
      session: {
        resolveStorePath: (_store: unknown, { agentId }: { agentId: string }) => {
          stores.push(agentId);
          return `/synthetic/${agentId}`;
        },
        getSessionEntryAsync: async ({ sessionKey }: { sessionKey: string }) => (sessionKey === groupKey ? { sessionId: "group-session" } : undefined),
      },
    },
  } as unknown as PluginRuntime;
  const client = new Control();
  const voice = voiceFactory();
  voice.state.summaryText = "She will call back tonight.";
  const service = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, runtime, { client, prepareVoice: async () => voice.prepared });
  t.after(() => service.stop());
  await service.start();
  await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: groupKey, expectedSessionId: "group-session" } });
  await until(() => client.attaches === 1);
  voice.state.callbacks!.transcript!("user", "I'll call back tonight.", true, false);
  client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
  await until(() => events.length === 1);
  assert.equal(events[0].sessionKey, groupKey);
  assert.match(events[0].text, /She will call back tonight\./);
  assert.deepEqual(wakes, [{ sessionKey: groupKey, agentId: "groups", reason: "agent-wechat call ended", source: "other" }]);
  assert.ok(stores.includes("groups"), "the group session is read from its own agent's store");
});
test("terminal ownership revocation stops old audio callbacks and does not manufacture a hangup", async () => {
  const { service, client, voice } = await fixture();
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);
  client.eventsQueue.push({ type: "call.state", call: view("dial", "uncertain") });
  await until(() => voice.state.closes === 1);
  const sentBeforeLateCallback = client.media.sent.length;
  voice.state.callbacks!.audio(Buffer.alloc(640), { itemId: "late" });
  await delay(10);
  assert.equal(client.media.sent.length, sentBeforeLateCallback);
  assert.equal(client.ends, 0);
  client.eventsQueue.push({ type: "call.state", call: view("other-call", "ended") });
  await delay(1);
  assert.equal(service.status().state, "needs_review");
  client.eventsQueue.push({ type: "call.state", call: view("dial", "ended") });
  client.eventsQueue.push({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
  await until(() => service.status().state === "available");
  assert.equal(client.dials, 1);
  assert.equal(client.ends, 0);
  await service.stop();
});
test("minimal availability revocation also tears down the former owner's provider", async () => {
  const { service, client, voice } = await fixture();
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);
  client.eventsQueue.push({ type: "calls.availability", availability: { busy: true, ownedByThisClient: false } });
  await until(() => voice.state.closes === 1);
  assert.equal(service.status().owned, false);
  assert.equal(client.ends, 0);
  await service.stop();
});
test("provider failure requests one end while retaining the owner until terminal", async () => {
  const { service, client, voice } = await fixture();
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);
  voice.state.callbacks!.failed();
  await until(() => voice.state.closes === 1);
  assert.equal(client.ends, 1);
  assert.equal(client.media.closed, false);
  assert.equal(client.closed, false);
  assert.equal(service.status().owned, true);
  client.eventsQueue.push({ type: "call.state", call: view("dial", "ended") });
  await until(() => service.status().state === "available");
  await service.stop();
  assert.equal(client.ends, 1);
  assert.equal(client.closed, true);
});
test("a slow hangup after a provider failure keeps calling available for the next call", async () => {
  const lines: string[] = [];
  const { service, client, voice } = await fixture(undefined, configuration(), (line) => lines.push(line));
  (client as any).end = async () => {
    client.ends++;
    await delay(2300);
    return accepted();
  };
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);
  voice.state.callbacks!.failed("provider-closed:error");
  await delay(2500);
  assert.equal(client.ends, 1);
  assert.equal(client.closed, false);
  assert.notEqual(service.status().state, "needs_review");
  assert.deepEqual(lines, ["[wechat-call] ending call after a failure: cause=provider-closed:error answered=true"]);
  client.eventsQueue.push({ type: "call.state", call: view("dial", "ended") });
  await until(() => service.status().state === "available");
  client.eventsQueue.push({ type: "call.offered", offer: { ...offer, callId: "next" } });
  await until(() => client.answers === 1);
  await service.stop();
});
test("media attachment completing after end is retained without starting audio until terminal", async (t) => {
  const { service, client, voice } = await fixture();
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const attach = client.attachMedia.bind(client);
  client.attachMedia = async (callId, observePcm) => {
    const media = await attach(callId, observePcm);
    await held;
    return media;
  };
  t.after(async () => {
    release();
    await service.stop();
  });
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);
  await service.end();
  assert.equal(client.media.closed, false);
  assert.equal(client.media.stopped, false);
  release();
  await until(() => client.media.stopped);
  assert.equal(client.media.closed, false);
  assert.equal(client.closed, false);
  assert.equal(service.status().owned, true);
  voice.state.callbacks!.audio(Buffer.alloc(640), { itemId: "late-attachment" });
  voice.state.callbacks!.failed();
  await delay(20);
  assert.equal(client.media.sent.length, 0);
  assert.equal(client.ends, 1);
  client.eventsQueue.push({ type: "call.state", call: view("dial", "ended") });
  await until(() => service.status().state === "available");
  assert.equal(client.media.closed, true);
});
test("a missing terminal reply reaches needs_review once and repeated ending cannot extend the deadline", async (t) => {
  const { service, client, voice } = await fixture();
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);
  t.after(async () => {
    t.mock.timers.reset();
    await service.stop();
  });
  t.mock.timers.enable({ apis: ["setTimeout"] });
  await service.end();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(client.ends, 1);
  assert.equal(voice.state.closes, 1);
  assert.equal(client.media.closed, false);
  t.mock.timers.tick(20_000);
  client.eventsQueue.push({ type: "call.state", call: view("dial", "ending") });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(service.status().owned, true);
  assert.equal(client.closed, false);
  t.mock.timers.tick(10_001);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(service.status().state, "needs_review");
  assert.equal(service.status().owned, false);
  assert.equal(client.closed, true);
  assert.equal(client.media.closed, true);
  assert.equal(client.ends, 1);
});
test("incoming and outgoing identities greet once only after connected media is ready", async (t) => {
  for (const direction of ["incoming", "outgoing"] as const) {
    const { service, client, voice } = await fixture();
    t.after(() => service.stop());
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    client.attachMedia = async () => {
      client.attaches++;
      await gate;
      return client.media;
    };
    if (direction === "incoming") client.eventsQueue.push({ type: "call.offered", offer });
    else await service.dial("allowed-peer", { assertCurrent() {} });
    await until(() => client.attaches === 1);
    await delay(280);
    assert.equal(voice.state.updates.length, 0);
    assert.equal(voice.state.contexts[0].callContext?.direction, direction);
    assert.equal(voice.state.contexts[0].callContext?.selfContactId, "contact-self");
    assert.equal(voice.state.contexts[0].callContext?.conversationPartner?.contactId, "allowed-peer");
    assert.deepEqual(voice.state.contexts[0].callContext?.remote, { contactId: "allowed-peer", name: "Known caller" });
    release();
    await until(() => voice.state.updates.length === 1);
    assert.deepEqual(voice.state.updates[0].change, { initial: true });
    client.eventsQueue.push({ type: "call.state", call: { ...view(direction === "incoming" ? "offer" : "dial"), direction } });
    await delay(280);
    assert.equal(voice.state.updates.length, 1);
    assert.equal(client.clears, 0, "greetings never clear model output");
  }
});

test("a direct owner consultation can hang up without an outbound chat-requester grant", async (t) => {
  const { service, client, voice } = await fixture();
  t.after(() => service.stop());
  voice.state.binding = { owner: true, sessionKey: "agent:voice-agent:wechat-call:allowed-peer" };
  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => client.attaches === 1);
  const cfg = configuration();
  let tool!: { execute(id: string, input: unknown): Promise<unknown> };
  const context = {
    config: cfg as any,
    agentId: "voice-agent",
    requesterSenderId: "allowed-peer",
    senderIsOwner: true,
    sessionKey: voice.state.binding.sessionKey,
    assertInvocationCurrent() {},
  };
  registerNativeCallTool(
    {
      registerTool(factory: any) {
        [tool] = factory.create(context);
      },
    } as unknown as OpenClawPluginApi,
    () => service,
  );
  await tool.execute("end", { action: "hangup" });
  assert.equal(client.ends, 1);
});

test("call metadata resolves our own account and exact owner matches without changing the tool policy", async (t) => {
  const cfg = configuration();
  (cfg as any).commands = { ownerAllowFrom: ["agent-wechat:allowed-peer", "agent-wechat:*"] };
  const { service, client, voice } = await fixture(undefined, cfg);
  t.after(() => service.stop());
  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => client.attaches === 1);
  assert.equal(voice.state.contexts[0].callContext?.remote?.configuredOwner, true);
  assert.equal(voice.state.contexts[0].callContext?.selfContactId, "contact-self");
  assert.equal(voice.state.contexts[0].policyAtAdmission, "none", "relationship metadata does not grant tools");
});

test("media_closed arriving just before control call.state ended returns cleanly to available", async (t) => {
  const { service, client } = await fixture();
  t.after(() => service.stop());
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);

  // Daemon terminal_locked() closes the media socket right alongside broadcasting
  // call.state(ended) on control; simulate media closing ahead of control across a
  // CallPcmOutput 20 ms tick while media.closed is set just like NativeCallMediaClient.
  client.media.closed = true;
  client.media.input.fail(new NativeCallError("media_closed"));
  await delay(40);
  client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing", revision: 3 } });
  client.eventsQueue.push({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
  await until(() => service.status().state === "available");
  assert.equal(client.ends, 0);
  assert.equal(client.closed, false);
});

test("output media_not_ready racing a concurrent terminal call.state ended returns cleanly to available", async (t) => {
  const { service, client } = await fixture();
  t.after(() => service.stop());
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);

  // Simulate CallPcmOutput ticking while the media socket is closing before
  // media.frames() observes media_closed or control delivers call.state(ended).
  client.media.closed = true;
  await delay(40);
  client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing", revision: 3 } });
  client.eventsQueue.push({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
  await until(() => service.status().state === "available");
  assert.equal(client.ends, 0);
  assert.equal(client.closed, false);
});

test("hangup racing a concurrent terminal call.state ended does not clobber available into needs_review", async (t) => {
  const { service, client } = await fixture();
  t.after(() => service.stop());
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);

  client.end = async () => {
    client.ends++;
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing", revision: 3 } });
    client.eventsQueue.push({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
    throw new NativeCallError("not_owner");
  };
  await service.end();
  await until(() => service.status().state === "available");
  assert.equal(client.ends, 1);
  assert.equal(client.closed, false);
});

test("mid-call media_closed without a terminal control event still requests hangup", async (t) => {
  const { service, client } = await fixture();
  t.after(() => service.stop());
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);

  client.media.closed = true;
  client.media.input.fail(new NativeCallError("media_closed"));
  await until(() => client.ends === 1);
  client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing", revision: 3 } });
  client.eventsQueue.push({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
  await until(() => service.status().state === "available");
  assert.equal(client.closed, false);
});
