import assert from "node:assert/strict";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import type { OpenClawConfig, OpenClawPluginApi, OpenClawPluginToolContext, PluginRuntime } from "openclaw/plugin-sdk/core";
import { NativeCallError, type CallConferenceInvitation } from "@agent-wechat/shared";
import { resolveWeChatAccount } from "./types.ts";
import { NativeCallService } from "./calls-service.ts";
import { registerNativeCallTool } from "./calls-tool.ts";
import { captureCallReportTarget, formatOriginCallReport, type CallSessionEventReceipt, type CallSessionEventTarget } from "./calls-report.ts";
import { accepted, configuration, Control, offer, until, view, voiceFactory } from "./calls-service.test-helpers.ts";

type SessionEventEnqueueOptions = Parameters<PluginRuntime["system"]["enqueueSessionEvent"]>[1];
type EnqueuedSessionEvent = {
  text: string;
  options: SessionEventEnqueueOptions;
};

function resolveAccount(cfg: ReturnType<typeof configuration>) {
  const account = resolveWeChatAccount(cfg as unknown as Record<string, unknown>);
  assert.ok(account, "expected configured WeChat account");
  return account;
}

function makeFakeTarget(): CallSessionEventTarget {
  return Object.freeze({}) as unknown as CallSessionEventTarget;
}

function makeSessionEventRuntime(params: {
  sessions: Record<string, string | undefined>;
  accepted?: Awaited<CallSessionEventReceipt["accepted"]>;
  settled?: Awaited<CallSessionEventReceipt["settled"]>;
  captureHook?: (agentId: string, sessionKey: string) => CallSessionEventTarget | Promise<CallSessionEventTarget>;
  callerChatAgentId?: string;
}) {
  const captured: Array<{ agentId: string; sessionKey: string; target: CallSessionEventTarget }> = [];
  const sessionEvents: EnqueuedSessionEvent[] = [];
  const passiveEvents: Array<{ text: string; options: { sessionKey: string; agentId?: string; contextKey?: string } }> = [];
  const runtime = {
    system: {
      captureSessionEventTarget: async (agentId: string, sessionKey: string) => {
        const target = params.captureHook ? await params.captureHook(agentId, sessionKey) : makeFakeTarget();
        captured.push({ agentId, sessionKey, target });
        return target;
      },
      enqueueSessionEvent: (text: string, options: SessionEventEnqueueOptions): CallSessionEventReceipt => {
        sessionEvents.push({ text, options });
        return {
          id: `evt-${sessionEvents.length}`,
          cancel: () => false,
          accepted: Promise.resolve(params.accepted ?? { ok: true }),
          settled: Promise.resolve(params.settled ?? { status: "completed", delivered: true, executionStarted: true }),
        };
      },
      enqueueSystemEvent: (text: string, options: { sessionKey: string; agentId?: string; contextKey?: string }) => {
        passiveEvents.push({ text, options });
        return true;
      },
    },
    agent: {
      session: {
        resolveStorePath: (_store: unknown, { agentId }: { agentId: string }) => `/synthetic/${agentId}`,
        getSessionEntryAsync: async ({ sessionKey }: { sessionKey: string }) => {
          const id = params.sessions[sessionKey];
          return id ? { sessionId: id } : undefined;
        },
      },
    },
    channel: {
      routing: {
        resolveAgentRoute: ({ peer }: { peer: { id: string } }) => ({
          agentId: params.callerChatAgentId ?? "chat-agent",
          sessionKey: `agent:${params.callerChatAgentId ?? "chat-agent"}:agent-wechat:direct:${peer.id}`,
        }),
      },
    },
  } as unknown as PluginRuntime;
  return { runtime, captured, sessionEvents, passiveEvents };
}

class DialStateControl extends Control {
  dialState: "ringing" | "connecting" | "connected" = "ringing";
  override async dial() {
    this.dials++;
    await this.dialHook?.();
    this.eventsQueue.push({ type: "call.state", call: { ...view("dial", this.dialState), direction: "outgoing" } });
    return accepted("dial", "private-lease");
  }
}

class ConferenceReportControl extends Control {
  conferenceCapabilities = true;
  async startConference(_id: string, groupId: string) {
    this.eventsQueue.push({
      type: "call.state",
      call: { ...view("conf-start", "connected"), kind: "conference", direction: "outgoing", groupId },
    });
    return accepted("conf-start", "private-lease");
  }
  async joinConference() {
    this.eventsQueue.push({
      type: "call.state",
      call: { ...view("conf-join", "connected"), kind: "conference", direction: "incoming", groupId: "group@chatroom" },
    });
    return accepted("conf-join", "private-lease");
  }
}

test("outbound call captures target during tool turn and wakes originating session with enqueueSessionEvent", async (t) => {
  const cfg = configuration();
  Object.assign(cfg.channels["agent-wechat"].calls.voice, { toolPolicy: "safe-read-only", allowConsultSessionPersistence: true });
  const parentKey = "agent:groups:whatsapp:group:123@g.us";
  const eventsOrder: string[] = [];
  let inBackground = false;
  const host = makeSessionEventRuntime({
    sessions: { [parentKey]: "group-session-1" },
    captureHook: () => {
      eventsOrder.push(inBackground ? "capture:background" : "capture:tool-turn");
      return makeFakeTarget();
    },
  });
  const client = new Control();
  const voice = voiceFactory();
  voice.state.summaryText = "Confirmed delivery for Tuesday morning.";
  const infos: string[] = [];
  const warns: string[] = [];
  const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, {
    client,
    prepareVoice: async () => voice.prepared,
    runInBackgroundContext: <T>(run: () => T) => {
      const previous = inBackground;
      inBackground = true;
      eventsOrder.push("bg:enter");
      try {
        return run();
      } finally {
        inBackground = previous;
      }
    },
    info: (line) => infos.push(line),
    warn: (line) => warns.push(line),
  });
  t.after(() => service.stop());
  await service.start();

  const toolCtx: OpenClawPluginToolContext<2> = {
    config: cfg as unknown as OpenClawConfig,
    agentId: "groups",
    requesterSenderId: "owner",
    senderIsOwner: true,
    sessionKey: parentKey,
    sessionId: "group-session-1",
    assertInvocationCurrent() {},
  };
  let tool: { execute(id: string, input: unknown): Promise<unknown> } | undefined;
  registerNativeCallTool(
    {
      registerTool(factory: { create(ctx: OpenClawPluginToolContext<2>): NonNullable<typeof tool>[] }) {
        [tool] = factory.create(toolCtx);
      },
    } as unknown as OpenClawPluginApi,
    () => service,
  );

  assert.ok(tool);
  await tool.execute("call-1", { action: "dial", contactId: "allowed-peer" });
  await until(() => client.attaches === 1);
  // Target was captured during the initiating tool turn before detaching into background context.
  assert.equal(eventsOrder[0], "capture:tool-turn");
  assert.equal(host.captured.length, 1);
  assert.deepEqual({ agentId: host.captured[0].agentId, sessionKey: host.captured[0].sessionKey }, { agentId: "groups", sessionKey: parentKey });

  voice.state.callbacks?.transcript?.("user", "Tuesday morning works.", true, false);
  client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
  await until(() => host.sessionEvents.length === 1 && host.passiveEvents.length === 1);

  assert.equal(host.sessionEvents[0].options.agentId, "groups");
  assert.equal(host.sessionEvents[0].options.sessionKey, parentKey);
  assert.equal(host.sessionEvents[0].options.contextKey, "agent-wechat-call:dial");
  assert.equal(host.sessionEvents[0].options.expectedTarget, host.captured[0].target);
  assert.match(host.sessionEvents[0].text, /call you placed to allowed-peer ended/);
  assert.match(host.sessionEvents[0].text, /Confirmed delivery for Tuesday morning\./);
  // Caller's chat receives only the passive note; originating session is not duplicated there.
  assert.equal(host.passiveEvents[0].options.sessionKey, "agent:chat-agent:agent-wechat:direct:allowed-peer");
  assert.equal(warns.length, 0);
  await until(() => infos.some((line) => line.includes("call outcome reported to originating session")));
});

test("unanswered, cancelled, uncertain, and failed outbound calls still wake the originating session with accurate outcomes", async (t) => {
  const cfg = configuration();
  Object.assign(cfg.channels["agent-wechat"].calls.voice, { toolPolicy: "safe-read-only", allowConsultSessionPersistence: true });
  const parentKey = "agent:main:agent-wechat:direct:owner";

  // 1. Unanswered / declined before connecting
  {
    const host = makeSessionEventRuntime({ sessions: { [parentKey]: "s1" } });
    const client = new DialStateControl();
    const voice = voiceFactory();
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, { client, prepareVoice: async () => voice.prepared });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s1" } });
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), revision: 3, direction: "outgoing" } });
    await until(() => host.sessionEvents.length === 1);
    assert.match(host.sessionEvents[0].text, /ended without being answered/);
    assert.equal(host.sessionEvents[0].options.expectedTarget, host.captured[0].target);
    assert.equal(voice.state.summaries.length, 0);
  }

  // 2. Cancelled via end() while ringing or connecting
  for (const state of ["ringing", "connecting"] as const) {
    const host = makeSessionEventRuntime({ sessions: { [parentKey]: `s-${state}` } });
    const client = new DialStateControl();
    client.dialState = state;
    const voice = voiceFactory();
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, { client, prepareVoice: async () => voice.prepared });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: `s-${state}` } });
    await until(() => service.status().owned);
    await service.end();
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), revision: 3, direction: "outgoing" } });
    await until(() => host.sessionEvents.length === 1);
    assert.match(host.sessionEvents[0].text, /was cancelled before it connected/);
  }

  // 3. Control stream closing while end() is in flight reports uncertain, not cancelled
  {
    const host = makeSessionEventRuntime({ sessions: { [parentKey]: "s-lost" } });
    const client = new DialStateControl();
    const voice = voiceFactory();
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, { client, prepareVoice: async () => voice.prepared });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s-lost" } });
    await until(() => service.status().owned);
    await service.end();
    client.eventsQueue.close();
    await until(() => host.sessionEvents.length === 1);
    assert.match(host.sessionEvents[0].text, /ended in an uncertain state before connecting/);
  }

  // 4. Connected call that fails mid-call without transcript still wakes origin
  {
    const host = makeSessionEventRuntime({ sessions: { [parentKey]: "s3" } });
    const client = new Control();
    const voice = voiceFactory();
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, { client, prepareVoice: async () => voice.prepared });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s3" } });
    await until(() => client.attaches === 1);
    voice.state.callbacks?.failed("provider");
    await until(() => client.ends === 1);
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), revision: 3, direction: "outgoing" } });
    await until(() => host.sessionEvents.length === 1);
    assert.match(host.sessionEvents[0].text, /ended after a call failure/);
    assert.match(host.sessionEvents[0].text, /No speech was transcribed/);
  }

  // 5. Synchronous dial rejection throws to tool turn without emitting a duplicate background event
  {
    const host = makeSessionEventRuntime({ sessions: { [parentKey]: "s4" } });
    const client = new Control();
    client.dialHook = async () => {
      throw new NativeCallError("busy", false);
    };
    const voice = voiceFactory();
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, { client, prepareVoice: async () => voice.prepared });
    t.after(() => service.stop());
    await service.start();
    await assert.rejects(service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s4" } }), /not admitted/);
    await delay(20);
    assert.equal(host.sessionEvents.length, 0);
  }
});

test("connected outbound call still wakes originating session when summary is disabled or fails", async (t) => {
  const cfg = configuration();
  Object.assign(cfg.channels["agent-wechat"].calls.voice, { toolPolicy: "safe-read-only", allowConsultSessionPersistence: true });
  const parentKey = "agent:main:agent-wechat:direct:owner";

  // 1. Summary generation throws
  {
    const host = makeSessionEventRuntime({ sessions: { [parentKey]: "s1" } });
    const client = new Control();
    const voice = voiceFactory();
    voice.prepared.summarize = async () => {
      throw Error("summary backend unavailable");
    };
    const warns: string[] = [];
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, {
      client,
      prepareVoice: async () => voice.prepared,
      warn: (line) => warns.push(line),
    });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s1" } });
    await until(() => client.attaches === 1);
    voice.state.callbacks?.transcript?.("user", "Hello there", true, false);
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
    await until(() => host.sessionEvents.length === 1);
    assert.match(host.sessionEvents[0].text, /A call summary could not be generated\./);
    assert.ok(warns.some((line) => line.includes("call summary failed")));
  }

  // 2. Summary disallowed (summaryAllowed: false)
  {
    const host = makeSessionEventRuntime({ sessions: { [parentKey]: "s2" } });
    const client = new Control();
    const voice = voiceFactory();
    Object.assign(voice.state.binding, { summaryAllowed: false });
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, { client, prepareVoice: async () => voice.prepared });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s2" } });
    await until(() => client.attaches === 1);
    voice.state.callbacks?.transcript?.("user", "Quick hello", true, false);
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
    await until(() => host.sessionEvents.length === 1);
    assert.match(host.sessionEvents[0].text, /Call summaries are not enabled for this call\./);
  }
});

test("tool-initiated conference start and join wake the originating session; auto-joined conferences and incoming calls do not", async (t) => {
  const cfg = configuration();
  Object.assign(cfg.channels["agent-wechat"].calls.voice, {
    toolPolicy: "safe-read-only",
    allowConsultSessionPersistence: true,
    consultation: { inboundSessionKey: "agent:voice-agent:wechat:direct:inbound-seed" },
    conferences: { groups: { "group@chatroom": { autoJoin: false } } },
  });
  const parentKey = "agent:main:agent-wechat:direct:owner";
  const host = makeSessionEventRuntime({
    sessions: {
      [parentKey]: "owner-session",
      "agent:voice-agent:wechat:direct:inbound-seed": "seed-session",
    },
  });
  const client = new ConferenceReportControl();
  const voice = voiceFactory();
  voice.state.summaryText = "Everyone agreed on the launch date.";
  const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, { client, prepareVoice: async () => voice.prepared });
  t.after(() => service.stop());
  await service.start();

  // 1. conference_start
  await service.startConference("group@chatroom", ["allowed-peer"], {
    assertCurrent() {},
    parentSession: { key: parentKey, expectedSessionId: "owner-session" },
  });
  await until(() => client.attaches === 1);
  assert.equal(voice.state.contexts[0].parentSession, undefined);
  voice.state.callbacks?.transcript?.("user", "Launch is Friday.", true, false);
  client.eventsQueue.push({
    type: "call.state",
    call: { ...view("conf-start", "ended"), revision: 3, kind: "conference", direction: "outgoing", groupId: "group@chatroom" },
  });
  await until(() => host.sessionEvents.length === 1);
  assert.match(host.sessionEvents[0].text, /voice conference in group@chatroom you started ended/);
  assert.match(host.sessionEvents[0].text, /Everyone agreed on the launch date\./);

  // 2. conference_join
  await until(() => service.status().state === "available");
  const invitation: CallConferenceInvitation = {
    invitationId: "inv-1",
    revision: 1,
    groupId: "group@chatroom",
    callerId: "allowed-peer",
  };
  client.eventsQueue.push({ type: "conference.invitations", invitations: [invitation] });
  await until(() => (service.status().conferenceInvitations?.length ?? 0) === 1);
  await service.joinConference("group@chatroom", {
    assertCurrent() {},
    parentSession: { key: parentKey, expectedSessionId: "owner-session" },
  });
  await until(() => client.attaches === 2);
  client.eventsQueue.push({
    type: "call.state",
    call: { ...view("conf-join", "ended"), revision: 3, kind: "conference", direction: "incoming", groupId: "group@chatroom" },
  });
  await until(() => host.sessionEvents.length === 2);
  assert.match(host.sessionEvents[1].text, /voice conference in group@chatroom you joined ended/);

  // 3. Auto-joined conference never wakes any originating session
  await until(() => service.status().state === "available");
  (cfg.channels["agent-wechat"].calls.voice as Record<string, unknown>).conferences = {
    groups: { "group@chatroom": { autoJoin: true, autoJoinAllowFrom: ["allowed-peer"] } },
  };
  client.eventsQueue.push({
    type: "conference.invitations",
    invitations: [{ ...invitation, invitationId: "inv-2" }],
  });
  await until(() => client.attaches === 3);
  voice.state.callbacks?.transcript?.("user", "Quick team sync.", true, false);
  client.eventsQueue.push({
    type: "call.state",
    call: { ...view("conf-join", "ended"), revision: 3, kind: "conference", direction: "incoming", groupId: "group@chatroom" },
  });
  await until(() => service.status().state === "available");
  await delay(20);
  assert.equal(host.sessionEvents.length, 2);

  // 4. Incoming direct call (even with inboundSessionKey set) never wakes any session
  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => client.attaches === 4);
  voice.state.callbacks?.transcript?.("user", "Just checking in.", true, false);
  client.eventsQueue.push({ type: "call.state", call: { ...view(offer.callId, "ended"), revision: 3 } });
  await until(() => host.passiveEvents.length === 1);
  await delay(20);
  assert.equal(host.sessionEvents.length, 2);
  assert.equal(host.passiveEvents[0].options.sessionKey, "agent:chat-agent:agent-wechat:direct:allowed-peer");
});

test("failed target capture never re-captures in background, and reset/rejected/delivery failures log fixed warnings without leaking error text", async (t) => {
  const cfg = configuration();
  Object.assign(cfg.channels["agent-wechat"].calls.voice, { toolPolicy: "safe-read-only", allowConsultSessionPersistence: true });
  const parentKey = "agent:main:agent-wechat:direct:owner";

  // 1. captureSessionEventTarget fails during tool turn -> does not re-capture in background or call untargeted enqueueSessionEvent
  {
    let captureAttempts = 0;
    const host = makeSessionEventRuntime({
      sessions: { [parentKey]: "s0" },
      captureHook: () => {
        captureAttempts++;
        throw Error("private-detail-do-not-log");
      },
    });
    const client = new Control();
    const voice = voiceFactory();
    const warns: string[] = [];
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, {
      client,
      prepareVoice: async () => voice.prepared,
      warn: (line) => warns.push(line),
    });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s0" } });
    await until(() => client.attaches === 1);
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
    await until(() => service.status().state === "available");
    await delay(20);
    assert.equal(captureAttempts, 1);
    assert.equal(host.sessionEvents.length, 0);
    assert.ok(warns.some((line) => line.includes("could not capture originating session target")));
    assert.ok(!warns.some((line) => line.includes("private-detail-do-not-log")));
  }

  // 2. Session reset while call is in progress -> skipped (including when expectedSessionId was omitted and pinned at dial time)
  {
    const sessions: Record<string, string | undefined> = { [parentKey]: "old-session" };
    const host = makeSessionEventRuntime({ sessions });
    const client = new Control();
    const voice = voiceFactory();
    const warns: string[] = [];
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, {
      client,
      prepareVoice: async () => voice.prepared,
      warn: (line) => warns.push(line),
    });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey } });
    await until(() => client.attaches === 1);
    sessions[parentKey] = "new-reset-session";
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
    await until(() => warns.some((line) => line.includes("originating session no longer matches")));
    assert.equal(host.sessionEvents.length, 0);
  }

  // 3. enqueueSessionEvent rejects admission -> warns without leaking raw error text
  {
    const host = makeSessionEventRuntime({
      sessions: { [parentKey]: "s1" },
      accepted: { ok: false, error: "sensitive-internal-rejection-reason" },
    });
    const client = new Control();
    const voice = voiceFactory();
    const warns: string[] = [];
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, {
      client,
      prepareVoice: async () => voice.prepared,
      warn: (line) => warns.push(line),
    });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s1" } });
    await until(() => client.attaches === 1);
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
    await until(() => warns.some((line) => line.includes("call report rejected")));
    assert.ok(!warns.some((line) => line.includes("sensitive-internal-rejection-reason")));
  }

  // 4. Settlement reports deliveryError -> warns without leaking raw error text
  {
    const host = makeSessionEventRuntime({
      sessions: { [parentKey]: "s2" },
      settled: { status: "completed", delivered: false, executionStarted: true, deliveryError: "sensitive-delivery-error" },
    });
    const client = new Control();
    const voice = voiceFactory();
    const warns: string[] = [];
    const service = new NativeCallService(resolveAccount(cfg), cfg, host.runtime, {
      client,
      prepareVoice: async () => voice.prepared,
      warn: (line) => warns.push(line),
    });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s2" } });
    await until(() => client.attaches === 1);
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
    await until(() => warns.some((line) => line.includes("call report delivery failed")));
    assert.ok(!warns.some((line) => line.includes("sensitive-delivery-error")));
  }

  // 5. Host with enqueueSystemEvent only (neither enqueueSessionEvent nor requestHeartbeatNow) -> warns instead of silent drop
  {
    const passive: string[] = [];
    const runtime = {
      system: {
        enqueueSystemEvent: (text: string) => {
          passive.push(text);
          return true;
        },
      },
      agent: {
        session: {
          resolveStorePath: () => "/synthetic/main",
          getSessionEntryAsync: async ({ sessionKey }: { sessionKey: string }) => (sessionKey === parentKey ? { sessionId: "s3" } : undefined),
        },
      },
    } as unknown as PluginRuntime;
    const client = new Control();
    const voice = voiceFactory();
    const warns: string[] = [];
    const service = new NativeCallService(resolveAccount(cfg), cfg, runtime, {
      client,
      prepareVoice: async () => voice.prepared,
      warn: (line) => warns.push(line),
    });
    t.after(() => service.stop());
    await service.start();
    await service.dial("allowed-peer", { assertCurrent() {}, parentSession: { key: parentKey, expectedSessionId: "s3" } });
    await until(() => client.attaches === 1);
    client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing" } });
    await until(() => warns.some((line) => line.includes("host has neither enqueueSessionEvent nor requestHeartbeatNow")));
    assert.equal(passive.length, 1);
  }
});

test("formatOriginCallReport formats duration limits, uncertain outcomes, and conferences clearly", () => {
  assert.match(
    formatOriginCallReport({
      peer: "alice",
      direction: "outgoing",
      connected: true,
      seconds: 3600,
      endCause: "duration_limit",
      summary: "Wrapped up on time.",
      hasTranscript: true,
      summaryFailed: false,
    }),
    /reached maximum duration.*1 h 0 min.*Wrapped up on time\./,
  );
  assert.match(
    formatOriginCallReport({
      peer: "alice",
      direction: "outgoing",
      connected: false,
      endCause: "uncertain",
      hasTranscript: false,
      summaryFailed: false,
    }),
    /ended in an uncertain state before connecting/,
  );
  assert.match(
    formatOriginCallReport({
      peer: "room@chatroom",
      groupId: "room@chatroom",
      direction: "incoming",
      connected: false,
      endCause: "failed",
      hasTranscript: false,
      summaryFailed: false,
    }),
    /conference in room@chatroom you joined failed before connecting/,
  );
});

test("captureCallReportTarget times out cleanly when captureSessionEventTarget stalls", async () => {
  const cfg = configuration();
  const parentKey = "agent:main:agent-wechat:direct:owner";
  const host = makeSessionEventRuntime({
    sessions: { [parentKey]: "s-stall" },
    captureHook: () => new Promise<CallSessionEventTarget>(() => {}),
  });
  const warns: string[] = [];
  const target = await captureCallReportTarget(
    cfg as unknown as OpenClawConfig,
    host.runtime,
    { key: parentKey, expectedSessionId: "s-stall" },
    (line) => warns.push(line),
    { timeoutMs: 25 },
  );
  assert.equal(target, undefined);
  assert.deepEqual(warns, ["could not capture originating session target"]);
});
