import test from "node:test";
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import type { PluginRuntime } from "openclaw/plugin-sdk/core";
import { resolveWeChatCallsConfig } from "./calls-config.ts";
import { prepareOpenClawCallVoice, type VoiceCallbacks } from "./calls-voice.ts";

// Google Live through the installed OpenClaw session, with a bridge shaped like OpenClaw's Google bridge.
const pcm = { encoding: "pcm16", sampleRateHz: 24000, channels: 1 };
const callbacks: VoiceCallbacks = { audio() {}, clear() {}, failed() {} };
type Dispatch = {
  replyOptions: {
    runId?: string;
    onPreparedAgentRunStart?(start: { runId: string; transcriptStart: null }): void;
    onAgentRunStart?: unknown;
    onAgentRunTerminalOutcome(outcome: string): void;
  };
  dispatcherOptions: { deliver(payload: { text: string }, info: { kind: string }): Promise<void> };
};
/** Stands in for OpenClaw's normal session runner: the agent answers with `text`. */
function fakeReply(text: string) {
  const dispatches: Dispatch[] = [];
  const reply = {
    finalizeInboundContext: (ctx: unknown) => ctx,
    async dispatchReplyWithBufferedBlockDispatcher(params: Dispatch) {
      dispatches.push(params);
      assert.equal(params.replyOptions.onAgentRunStart, undefined);
      params.replyOptions.onPreparedAgentRunStart?.({ runId: params.replyOptions.runId ?? "run", transcriptStart: null });
      await params.dispatcherOptions.deliver({ text }, { kind: "final" });
      params.replyOptions.onAgentRunTerminalOutcome("completed");
    },
  };
  return { dispatches, reply };
}

test("Google Live calls take their own key, label unlabeled reply audio and consult without suppressed results", async () => {
  const voicePath: string = "openclaw/plugin-sdk/realtime-voice";
  const audioPath: string = "openclaw/plugin-sdk/realtime-voice-provider";
  const [host, audio] = await Promise.all([import(voicePath), import(audioPath)]);
  const calls = resolveWeChatCallsConfig({
    voice: {
      enabled: true,
      agentId: "agent",
      allowConsultSessionPersistence: true,
      toolPolicy: "safe-read-only",
      realtime: {
        provider: "google",
        model: "gemini-4-live",
        providers: { openai: { apiKey: "synthetic-openai-secret" }, google: { apiKey: "synthetic-google-secret" } },
      },
    },
  });
  assert.ok(calls?.voice);
  const google = calls.voice;
  type BridgeRequest = {
    tools: { name: string }[];
    onReady(): void;
    onAudio(audio: Buffer, metadata?: { itemId?: string }): void;
    onClearAudio(reason?: string): void;
    onResponseDone?(event: unknown): void;
    onEvent?(event: { direction: string; type: string }): void;
  };
  type Tool = { callId: string; name: string; args: unknown };
  let selection: { configuredProviderId?: unknown; providerConfigs?: unknown; providerConfigOverrides?: unknown } = {};
  let request: BridgeRequest | undefined;
  let onToolCall: ((event: Tool) => Promise<void>) | undefined;
  let connected = false;
  const spoken: string[] = [];
  const results: { id: string; result: { status?: string }; options: unknown }[] = [];
  // Like OpenClaw's Google bridge: no reply item ids on audio, and no suppressed tool results.
  const provider = {
    id: "google",
    createBridge(bridgeRequest: BridgeRequest) {
      request = bridgeRequest;
      return {
        outputAudioMode: "response",
        supportsToolResultSuppression: false,
        connect: async () => {
          connected = true;
          bridgeRequest.onReady();
        },
        isConnected: () => connected,
        sendUserMessage: (text: string) => spoken.push(text),
        sendAudio() {},
        setMediaTimestamp() {},
        handleBargeIn() {},
        acknowledgeMark() {},
        submitToolResult(id: string, result: { status?: string }, options: unknown) {
          results.push({ id, result, options });
        },
        close: () => {
          connected = false;
        },
      };
    },
  };
  const { dispatches, reply } = fakeReply("Verified lookup result");
  const prepared = await prepareOpenClawCallVoice(google, {}, { channel: { reply } } as unknown as PluginRuntime, {
    voiceSdk: {
      ...host,
      createRealtimeVoiceBridgeSession(params: { onToolCall(event: Tool): Promise<void> }) {
        onToolCall = params.onToolCall;
        return host.createRealtimeVoiceBridgeSession(params);
      },
      resolveConfiguredRealtimeVoiceProviderAsync: async (params: typeof selection) => {
        selection = params;
        return {
          provider,
          providerConfig: {},
          capabilities: { inputAudioFormats: [pcm], outputAudioFormats: [pcm], supportsBargeIn: true, handlesInputAudioBargeIn: true, supportsToolCalls: true },
        };
      },
    },
    audioSdk: audio,
  });
  assert.equal(prepared.continuous, false);
  assert.equal(prepared.callControl, true);
  assert.equal(selection.configuredProviderId, "google");
  assert.deepEqual(selection.providerConfigs, { google: { apiKey: "synthetic-google-secret" } });
  assert.deepEqual(selection.providerConfigOverrides, { model: "gemini-4-live" });
  assert.equal(JSON.stringify(google).includes("synthetic-google-secret"), false);
  const items: (string | undefined)[] = [];
  const session = await prepared.open(
    { ...callbacks, audio: (_audio, metadata) => items.push(metadata?.itemId) },
    { senderId: "peer", signal: new AbortController().signal },
  );
  try {
    assert.ok(request && onToolCall);
    assert.deepEqual(
      request.tools.map((tool) => tool.name),
      [host.REALTIME_VOICE_AGENT_CONSULT_TOOL_NAME],
    );
    request.onAudio(Buffer.alloc(960));
    request.onAudio(Buffer.alloc(960));
    request.onResponseDone?.({ status: "completed" });
    request.onAudio(Buffer.alloc(960));
    request.onClearAudio("barge-in");
    request.onAudio(Buffer.alloc(960));
    // A reconnect without resumption clears from the plugin's side; the next reply still plays.
    request.onEvent?.({ direction: "client", type: "session.continuity.reset" });
    request.onReady();
    request.onAudio(Buffer.alloc(960));
    assert.deepEqual(items, ["reply-0", "reply-0", "reply-1", "reply-2", "reply-3"]);
    await onToolCall({ callId: "lookup", name: host.REALTIME_VOICE_AGENT_CONSULT_TOOL_NAME, args: { question: "Check a fact" } });
    for (let i = 0; i < 100 && !spoken.length; i++) await delay(5);
    assert.equal(dispatches.length, 1);
    assert.equal(results.length, 1);
    assert.equal(results[0].result.status, "working");
    assert.equal(results[0].options, undefined);
    assert.equal(spoken.length, 1);
    assert.match(spoken[0], /Verified lookup result/);
  } finally {
    await session.close();
  }
});

test("a call runs only on the configured provider, never a fallback to another supported one", async () => {
  const voicePath: string = "openclaw/plugin-sdk/realtime-voice";
  const audioPath: string = "openclaw/plugin-sdk/realtime-voice-provider";
  const [host, audio] = await Promise.all([import(voicePath), import(audioPath)]);
  const calls = resolveWeChatCallsConfig({ voice: { enabled: true, agentId: "agent", realtime: { provider: "openai" } } });
  assert.ok(calls?.voice);
  const capabilities = { inputAudioFormats: [pcm], outputAudioFormats: [pcm], supportsBargeIn: true, supportsToolCalls: true };
  await assert.rejects(
    prepareOpenClawCallVoice(calls.voice, {}, {} as PluginRuntime, {
      voiceSdk: {
        ...host,
        resolveConfiguredRealtimeVoiceProviderAsync: async () => ({ provider: { id: "google", createBridge() {} }, providerConfig: {}, capabilities }),
      },
      audioSdk: audio,
    }),
    /provider unsupported/,
  );
});
