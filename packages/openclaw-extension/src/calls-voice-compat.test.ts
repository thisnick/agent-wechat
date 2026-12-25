import assert from "node:assert/strict";
import test from "node:test";
import type { OpenClawConfig, PluginRuntime } from "openclaw/plugin-sdk/core";
import type {
  RealtimeVoiceAudioFormat,
  RealtimeVoiceBridgeSession,
  RealtimeVoiceBridgeSessionParams,
  ResolveConfiguredRealtimeVoiceProviderParams,
  ResolvedRealtimeVoiceProvider,
} from "openclaw/plugin-sdk/realtime-voice";
import { resolveWeChatCallsConfig } from "./calls-config.ts";
import { captureCallReportTarget } from "./calls-report.ts";
import { NativeCallService } from "./calls-service.ts";
import { configuration, Control } from "./calls-service.test-helpers.ts";
import { callSessionExists, currentCallParentKey, resolveCallParentSession } from "./calls-session.ts";
import { prepareOpenClawCallVoice, type RealtimeVoiceAudioSdk, type RealtimeVoiceSdk, type VoiceCallbacks } from "./calls-voice.ts";
import { resolveWeChatAccount } from "./types.ts";

const pcm: RealtimeVoiceAudioFormat = { encoding: "pcm16", sampleRateHz: 24000, channels: 1 };
const callbacks: VoiceCallbacks = { audio() {}, clear() {}, failed() {} };
const audioSdk: RealtimeVoiceAudioSdk = {
  createStreamingPcmResampler: () => ({ process: (chunk) => chunk, flush: () => Buffer.alloc(0) }),
};

function deferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function voiceConfig(consult = false) {
  const resolved = resolveWeChatCallsConfig({
    voice: {
      enabled: true,
      agentId: "agent",
      realtime: { provider: "openai", model: "synthetic-model", voice: "synthetic-voice" },
      toolPolicy: consult ? "owner" : "none",
      allowConsultSessionPersistence: consult,
    },
  })?.voice;
  assert.ok(resolved);
  return resolved;
}

function fakeProviderResult(
  capabilities: ResolvedRealtimeVoiceProvider["capabilities"] = {
    inputAudioFormats: [pcm],
    outputAudioFormats: [pcm],
    supportsBargeIn: true,
    supportsToolCalls: true,
  },
): ResolvedRealtimeVoiceProvider {
  return {
    provider: { id: "openai", createBridge: () => ({}) },
    providerConfig: {},
    capabilities,
  };
}

function makeBridgeSession(
  params: RealtimeVoiceBridgeSessionParams,
  hooks?: { onConnect?: () => void; onClose?: () => void; onSpoken?: (text: string) => void },
): RealtimeVoiceBridgeSession {
  return {
    bridge: {
      outputAudioMode: params.capabilities?.supportsBargeIn === false ? "continuous" : "response",
      isConnected: () => true,
    },
    connect: async () => {
      hooks?.onConnect?.();
      params.onReady?.();
    },
    sendAudio() {},
    setMediaTimestamp() {},
    handleBargeIn() {},
    submitToolResult() {},
    sendUserMessage: (text) => hooks?.onSpoken?.(text),
    close: () => {
      hooks?.onClose?.();
    },
  };
}

function baseVoiceSdk(overrides: Partial<RealtimeVoiceSdk> = {}): Partial<RealtimeVoiceSdk> {
  return {
    REALTIME_VOICE_AGENT_CONSULT_TOOL_NAME: "openclaw_agent_consult",
    createRealtimeVoiceBridgeSession: (params) => makeBridgeSession(params),
    resolveRealtimeVoiceAgentConsultTools: () => [{ type: "function", name: "openclaw_agent_consult" }],
    resolveRealtimeVoiceAgentConsultToolsAllow: (policy) => (policy === "owner" ? undefined : ["read"]),
    buildRealtimeVoiceAgentConsultPolicyInstructions: () => "Use consultation when needed.",
    buildRealtimeVoiceSpeakExactMessage: ({ text }) => text,
    ...overrides,
  };
}

test("prepareOpenClawCallVoice uses resolveConfiguredRealtimeVoiceProviderAsync and skips the deprecated sync resolver", async () => {
  const seen: ResolveConfiguredRealtimeVoiceProviderParams[] = [];
  let syncCalls = 0;
  let connects = 0;
  const sdk = baseVoiceSdk({
    resolveConfiguredRealtimeVoiceProviderAsync: async (params) => {
      seen.push(params);
      await Promise.resolve();
      return fakeProviderResult();
    },
    resolveConfiguredRealtimeVoiceProvider: () => {
      syncCalls++;
      throw Error("sync resolver must not be called when async resolver exists");
    },
    createRealtimeVoiceBridgeSession: (params) =>
      makeBridgeSession(params, {
        onConnect: () => {
          connects++;
        },
      }),
  });
  const hostCfg = {} as OpenClawConfig;
  const prepared = await prepareOpenClawCallVoice(voiceConfig(), hostCfg, {} as PluginRuntime, { voiceSdk: sdk, audioSdk });
  assert.equal(syncCalls, 0);
  assert.equal(seen.length, 1);
  assert.equal(seen[0].configuredProviderId, "openai");
  assert.equal(seen[0].agentId, "agent");
  assert.equal(seen[0].surface, "gateway-relay");
  assert.equal(seen[0].useProviderDefaultModel, true);
  assert.equal(seen[0].autoRespondToAudio, true);
  assert.deepEqual(seen[0].providerConfigOverrides, { model: "synthetic-model", voice: "synthetic-voice" });
  const session = await prepared.open(callbacks, { senderId: "peer", signal: new AbortController().signal });
  assert.equal(connects, 1);
  await session.close();
});

test("prepareOpenClawCallVoice succeeds when the deprecated sync provider resolver is absent (January 2027 host)", async () => {
  let asyncCalls = 0;
  const sdk = baseVoiceSdk({
    resolveConfiguredRealtimeVoiceProviderAsync: async () => {
      asyncCalls++;
      return fakeProviderResult();
    },
    resolveConfiguredRealtimeVoiceProvider: undefined,
  });
  const prepared = await prepareOpenClawCallVoice(voiceConfig(), {} as OpenClawConfig, {} as PluginRuntime, { voiceSdk: sdk, audioSdk });
  assert.equal(asyncCalls, 1);
  const session = await prepared.open(callbacks, { senderId: "peer", signal: new AbortController().signal });
  await session.close();
});

test("prepareOpenClawCallVoice falls back to sync resolver only when async resolver is absent (OpenClaw 2026.10.9)", async () => {
  const seen: ResolveConfiguredRealtimeVoiceProviderParams[] = [];
  const sdk = baseVoiceSdk({
    resolveConfiguredRealtimeVoiceProviderAsync: undefined,
    resolveConfiguredRealtimeVoiceProvider: (params) => {
      seen.push(params);
      return fakeProviderResult();
    },
  });
  const prepared = await prepareOpenClawCallVoice(voiceConfig(), {} as OpenClawConfig, {} as PluginRuntime, { voiceSdk: sdk, audioSdk });
  assert.equal(seen.length, 1);
  assert.equal(seen[0].configuredProviderId, "openai");
  const session = await prepared.open(callbacks, { senderId: "peer", signal: new AbortController().signal });
  await session.close();

  await assert.rejects(
    prepareOpenClawCallVoice(voiceConfig(), {} as OpenClawConfig, {} as PluginRuntime, {
      voiceSdk: baseVoiceSdk({
        resolveConfiguredRealtimeVoiceProviderAsync: undefined,
        resolveConfiguredRealtimeVoiceProvider: undefined,
      }),
      audioSdk,
    }),
    /Calling realtime SDK unavailable/,
  );
});

test("prepareOpenClawCallVoice hides private errors when the async provider lookup rejects and creates no bridge", async () => {
  let bridges = 0;
  const sdk = baseVoiceSdk({
    resolveConfiguredRealtimeVoiceProviderAsync: async () => {
      await Promise.resolve();
      throw Error("synthetic-private-async-token");
    },
    createRealtimeVoiceBridgeSession: (params) => {
      bridges++;
      return makeBridgeSession(params);
    },
  });
  await assert.rejects(
    prepareOpenClawCallVoice(voiceConfig(), {} as OpenClawConfig, {} as PluginRuntime, { voiceSdk: sdk, audioSdk }),
    (error) => error instanceof Error && error.message === "Calling realtime provider configuration unavailable",
  );
  assert.equal(bridges, 0);
});

test("real OpenClaw realtime-voice SDK emits no DEP_PLUGIN_SDK provider-selection warnings on async lookup", async () => {
  const voicePath: string = "openclaw/plugin-sdk/realtime-voice";
  const audioPath: string = "openclaw/plugin-sdk/realtime-voice-provider";
  const [sdk, audio] = (await Promise.all([import(voicePath), import(audioPath)])) as [RealtimeVoiceSdk, RealtimeVoiceAudioSdk];
  assert.equal(typeof sdk.resolveConfiguredRealtimeVoiceProviderAsync, "function");
  const warnings: string[] = [];
  const onWarning = (warning: Error & { code?: string }) => {
    if (warning.code === "DEP_PLUGIN_SDK") warnings.push(warning.message);
  };
  process.on("warning", onWarning);
  try {
    // Calling through prepareOpenClawCallVoice with the real SDK (no configured provider) exercises
    // resolveConfiguredRealtimeVoiceProviderAsync directly and rejects cleanly without emitting DEP_PLUGIN_SDK.
    await assert.rejects(
      prepareOpenClawCallVoice(voiceConfig(), {} as OpenClawConfig, {} as PluginRuntime, { voiceSdk: sdk, audioSdk: audio }),
      /Calling realtime provider configuration unavailable/,
    );
    await new Promise((resolve) => setImmediate(resolve));
  } finally {
    process.off("warning", onWarning);
  }
  assert.deepEqual(
    warnings.filter((line) => /resolveConfigured(?:RealtimeVoice|Capability)Provider/.test(line)),
    [],
  );
});

test("aborting startup or stopping NativeCallService while provider lookup is pending unwinds without connecting", async () => {
  const lookup = deferred<ResolvedRealtimeVoiceProvider>();
  const lookupStarted = deferred<void>();
  let bridges = 0;
  const sdk = baseVoiceSdk({
    resolveConfiguredRealtimeVoiceProviderAsync: () => {
      lookupStarted.resolve();
      return lookup.promise;
    },
    createRealtimeVoiceBridgeSession: (params) => {
      bridges++;
      return makeBridgeSession(params);
    },
  });

  const controller = new AbortController();
  const preparing = prepareOpenClawCallVoice(voiceConfig(), {} as OpenClawConfig, {} as PluginRuntime, {
    voiceSdk: sdk,
    audioSdk,
    signal: controller.signal,
  });
  await lookupStarted.promise;
  controller.abort(Error("startup-stopped"));
  await assert.rejects(preparing, /startup-stopped/);
  lookup.resolve(fakeProviderResult());
  await Promise.resolve();
  assert.equal(bridges, 0);

  // Even if the provider rejects with private text concurrently with startup abort, only the abort reason escapes.
  const privateRejectController = new AbortController();
  const privateReject = prepareOpenClawCallVoice(voiceConfig(), {} as OpenClawConfig, {} as PluginRuntime, {
    voiceSdk: baseVoiceSdk({
      resolveConfiguredRealtimeVoiceProviderAsync: async () => {
        privateRejectController.abort(Error("startup-cancelled"));
        throw Error("synthetic-private-provider-secret");
      },
    }),
    audioSdk,
    signal: privateRejectController.signal,
  });
  await assert.rejects(privateReject, (error) => error instanceof Error && error.message === "startup-cancelled" && !error.message.includes("secret"));

  const serviceLookup = deferred<ResolvedRealtimeVoiceProvider>();
  const serviceLookupStarted = deferred<void>();
  const cfg = configuration();
  cfg.channels["agent-wechat"].calls.voice.realtime.provider = "openai";
  const account = resolveWeChatAccount(cfg as unknown as Record<string, unknown>);
  assert.ok(account);
  const client = new Control();
  const service = new NativeCallService(account, cfg, {} as PluginRuntime, {
    client,
    prepareVoice: (config, hostCfg, runtime, deps) =>
      prepareOpenClawCallVoice(config, hostCfg, runtime, {
        ...deps,
        voiceSdk: baseVoiceSdk({
          resolveConfiguredRealtimeVoiceProviderAsync: () => {
            serviceLookupStarted.resolve();
            return serviceLookup.promise;
          },
        }),
        audioSdk,
      }),
  });
  const starting = service.start();
  await serviceLookupStarted.promise;
  await service.stop();
  await starting;
  assert.equal(service.status().state, "stopped");
  assert.equal(client.connects, 0);
  serviceLookup.reject(Error("late-provider-failure"));
  await Promise.resolve();
  assert.equal(service.status().state, "stopped");
});

test("session lookups prefer getSessionEntryAsync, work without getSessionEntry, and fall back when async is absent", async () => {
  const key = "agent:agent:conversation";
  const cfg = { session: { mainKey: "conversation" } } as OpenClawConfig;
  let syncCalls = 0;
  const asyncOnlyRuntime = {
    agent: {
      session: {
        resolveStorePath: () => "/synthetic/store",
        getSessionEntryAsync: async ({ sessionKey }: { sessionKey: string }) => (sessionKey === key ? { sessionId: "sess-1" } : undefined),
      },
    },
  } as unknown as PluginRuntime;
  assert.equal(await callSessionExists(cfg, asyncOnlyRuntime, "agent", key), true);
  assert.equal(await callSessionExists(cfg, asyncOnlyRuntime, "agent", "agent:agent:missing"), false);
  const bound = await resolveCallParentSession(cfg, asyncOnlyRuntime, "agent", { key: "agent:agent:main", expectedSessionId: "sess-1" });
  assert.deepEqual(bound, { key, sessionId: "sess-1" });
  assert.equal(await currentCallParentKey(cfg, asyncOnlyRuntime, "agent", bound), key);

  const legacyRuntime = {
    agent: {
      session: {
        resolveStorePath: () => "/synthetic/store",
        getSessionEntry: ({ sessionKey }: { sessionKey: string }) => {
          syncCalls++;
          return sessionKey === key ? { sessionId: "sess-legacy" } : undefined;
        },
      },
    },
  } as unknown as PluginRuntime;
  assert.equal(await callSessionExists(cfg, legacyRuntime, "agent", key), true);
  assert.equal(syncCalls, 1);

  // Aborting captureCallReportTarget while getSessionEntryAsync is pending unwinds immediately without throwing.
  const hangingLookup = deferred<{ sessionId: string } | undefined>();
  const hangingLookupStarted = deferred<void>();
  const hangingRuntime = {
    agent: {
      session: {
        resolveStorePath: () => "/synthetic/store",
        getSessionEntryAsync: () => {
          hangingLookupStarted.resolve();
          return hangingLookup.promise;
        },
      },
    },
  } as unknown as PluginRuntime;
  const captureAbort = new AbortController();
  const capturing = captureCallReportTarget(cfg, hangingRuntime, { key }, () => {}, { signal: captureAbort.signal, timeoutMs: 5000 });
  await hangingLookupStarted.promise;
  captureAbort.abort(Error("tool-cancelled"));
  assert.equal(await capturing, undefined);
  hangingLookup.resolve({ sessionId: "late-session" });
  await Promise.resolve();
});

test("ending a call, revoking owner authority, or cancelling consultation during pending async session lookup fences call setup and consult", async () => {
  const ownerPeer = "synthetic-owner";
  const parentKey = "agent:agent:owner-chat";
  const settings = (owners: string[]) =>
    ({
      commands: { ownerAllowFrom: owners },
      channels: {
        "agent-wechat": {
          enabled: true,
          native: {
            mode: "external",
            accountId: "native-account",
            endpoint: "http://127.0.0.1:1",
            token: "synthetic-token-".repeat(4),
            consumerStateDir: "/synthetic/consumer",
          },
          calls: {
            voice: {
              enabled: true,
              agentId: "agent",
              toolPolicy: "owner",
              allowConsultSessionPersistence: true,
              realtime: { provider: "openai" },
            },
          },
        },
      },
    }) as unknown as OpenClawConfig;
  let liveCfg: OpenClawConfig = settings([`agent-wechat:${ownerPeer}`]);
  const voice = voiceConfig(true);

  const dispatches: Array<{ replyOptions: Record<string, unknown> }> = [];
  const reply = {
    finalizeInboundContext: (ctx: unknown) => ctx,
    dispatchReplyWithBufferedBlockDispatcher: async (params: {
      replyOptions: Record<string, unknown> & {
        runId?: string;
        onPreparedAgentRunStart?: (start: { runId: string; transcriptStart: null }) => void;
        onAgentRunTerminalOutcome?: (outcome: string) => void;
      };
      dispatcherOptions: { deliver: (payload: { text: string }, info: { kind: string }) => Promise<void> };
    }) => {
      dispatches.push(params);
      assert.equal(params.replyOptions.onAgentRunStart, undefined);
      params.replyOptions.onPreparedAgentRunStart?.({ runId: params.replyOptions.runId ?? "run", transcriptStart: null });
      await params.dispatcherOptions.deliver({ text: "Synthetic answer" }, { kind: "final" });
      params.replyOptions.onAgentRunTerminalOutcome?.("completed");
    },
  };

  type SessionEntry = Awaited<ReturnType<PluginRuntime["agent"]["session"]["getSessionEntryAsync"]>>;
  let sessionHook: (sessionKey: string) => Promise<SessionEntry> = async () => undefined;
  const runtime = {
    config: { current: () => liveCfg },
    channel: { reply },
    agent: {
      session: {
        resolveStorePath: () => "/synthetic/store",
        getSessionEntryAsync: ({ sessionKey }: { sessionKey: string }) => sessionHook(sessionKey),
      },
    },
  } as unknown as PluginRuntime;

  let bridgeCount = 0;
  let latestBridgeParams: RealtimeVoiceBridgeSessionParams | undefined;
  const sdk = baseVoiceSdk({
    resolveConfiguredRealtimeVoiceProviderAsync: async () => fakeProviderResult(),
    createRealtimeVoiceBridgeSession: (params) => {
      bridgeCount++;
      latestBridgeParams = params;
      return makeBridgeSession(params);
    },
  });
  const prepared = await prepareOpenClawCallVoice(voice, liveCfg, runtime, { voiceSdk: sdk, audioSdk });

  // 1. Call ends while open() is awaiting session lookup -> rejects immediately, never creates a bridge.
  {
    const gate = deferred<SessionEntry>();
    const gateStarted = deferred<void>();
    sessionHook = () => {
      gateStarted.resolve();
      return gate.promise;
    };
    const callAbort = new AbortController();
    const opening = prepared.open(callbacks, {
      senderId: ownerPeer,
      connectedPeer: () => ownerPeer,
      channelAccountId: "default",
      nativeAccountId: "native-account",
      signal: callAbort.signal,
    });
    await gateStarted.promise;
    callAbort.abort(Error("call-ended-during-lookup"));
    await assert.rejects(opening, /call-ended-during-lookup/);
    gate.resolve(undefined);
    await Promise.resolve();
    assert.equal(bridgeCount, 0);
  }

  // 2. Owner authority is revoked while open() is awaiting callSessionExists -> downgrades before creating bridge.
  {
    const firstLookup = deferred<SessionEntry>();
    const firstLookupStarted = deferred<void>();
    const queriedKeys: string[] = [];
    sessionHook = async (sessionKey) => {
      queriedKeys.push(sessionKey);
      if (queriedKeys.length === 1) {
        firstLookupStarted.resolve();
        return firstLookup.promise;
      }
      return undefined;
    };
    const opening = prepared.open(callbacks, {
      senderId: ownerPeer,
      connectedPeer: () => ownerPeer,
      channelAccountId: "default",
      nativeAccountId: "native-account",
      signal: new AbortController().signal,
    });
    await firstLookupStarted.promise;
    assert.equal(queriedKeys.length, 1);
    assert.doesNotMatch(queriedKeys[0], /:read-only$/);
    liveCfg = settings([]);
    firstLookup.resolve({ sessionId: "owner-existing" } as SessionEntry);
    const session = await opening;
    assert.equal(queriedKeys.length, 2, "must recheck existence for the downgraded read-only session key");
    assert.match(queriedKeys[1], /:read-only$/);
    assert.equal(session.binding?.().owner, false);
    assert.match(session.binding?.().sessionKey ?? "", /:read-only$/);
    await session.close();
  }

  // 3. Call ends, consult is cancelled, or owner changes while consult() awaits currentCallParentKey -> no dispatch starts.
  {
    liveCfg = settings([`agent-wechat:${ownerPeer}`]);
    const ownerParentEntry = {
      sessionId: "trusted-parent",
      delivery: { kind: "external", context: { channel: "agent-wechat", to: `wechat:${ownerPeer}`, accountId: "default" } },
    } as unknown as SessionEntry;
    let consultLookupGate: ReturnType<typeof deferred<SessionEntry>> | undefined;
    let consultLookupStarted: ReturnType<typeof deferred<void>> | undefined;
    sessionHook = async (sessionKey) => {
      if (consultLookupGate && sessionKey === parentKey) {
        consultLookupStarted?.resolve();
        return consultLookupGate.promise;
      }
      return sessionKey === parentKey ? ownerParentEntry : undefined;
    };
    const callAbort = new AbortController();
    const session = await prepared.open(callbacks, {
      senderId: ownerPeer,
      connectedPeer: () => ownerPeer,
      channelAccountId: "default",
      nativeAccountId: "native-account",
      parentSession: { key: parentKey, expectedSessionId: "trusted-parent" },
      signal: callAbort.signal,
    });
    assert.ok(latestBridgeParams?.runAgentConsult);

    // 3a. Request cancelled while currentCallParentKey is pending.
    consultLookupGate = deferred<SessionEntry>();
    consultLookupStarted = deferred<void>();
    const reqAbort = new AbortController();
    const cancelledConsult = latestBridgeParams.runAgentConsult({ prompt: "Check status", signal: reqAbort.signal });
    await consultLookupStarted.promise;
    reqAbort.abort(Error("consult-cancelled"));
    await assert.rejects(cancelledConsult, /consult-cancelled/);
    consultLookupGate.resolve(ownerParentEntry);
    await Promise.resolve();
    assert.equal(dispatches.length, 0);

    // 3b. Owner revoked while currentCallParentKey is pending.
    consultLookupGate = deferred<SessionEntry>();
    consultLookupStarted = deferred<void>();
    const revokedConsult = latestBridgeParams.runAgentConsult({ prompt: "Check status" });
    await consultLookupStarted.promise;
    liveCfg = settings([]);
    consultLookupGate.resolve(ownerParentEntry);
    await assert.rejects(revokedConsult, /Calling consultation authority changed/);
    assert.equal(dispatches.length, 0);

    // 3c. Call ends while currentCallParentKey is pending (on a fresh session).
    await session.close();
    liveCfg = settings([`agent-wechat:${ownerPeer}`]);
    consultLookupGate = undefined;
    consultLookupStarted = undefined;
    const secondAbort = new AbortController();
    const second = await prepared.open(callbacks, {
      senderId: ownerPeer,
      connectedPeer: () => ownerPeer,
      channelAccountId: "default",
      nativeAccountId: "native-account",
      parentSession: { key: parentKey, expectedSessionId: "trusted-parent" },
      signal: secondAbort.signal,
    });
    consultLookupGate = deferred<SessionEntry>();
    consultLookupStarted = deferred<void>();
    const endedConsult = latestBridgeParams.runAgentConsult({ prompt: "Check status" });
    await consultLookupStarted.promise;
    secondAbort.abort(Error("call-ended"));
    await assert.rejects(endedConsult, /call-ended/);
    consultLookupGate.resolve(ownerParentEntry);
    await Promise.resolve();
    assert.equal(dispatches.length, 0);
    await second.close();
  }
});
