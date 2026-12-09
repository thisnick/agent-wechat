// Fakes and fixtures shared by the calls-service*.test.ts files.
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import type { PluginRuntime } from "openclaw/plugin-sdk/core";
import {
  NativeCallError,
  type CallEvent,
  type CallOffer,
  type CallReadyScope,
  type CallView,
  type CallAudioTrack,
  type NativeCallMediaFrame,
  type NativeCallPcmObserver,
} from "@agent-wechat/shared";
import { resolveWeChatAccount } from "./types.ts";
import { NativeCallService, type CallControlPort, type CallMediaPort } from "./calls-service.ts";
import type { CallSummaryRequest, PreparedCallVoice, VoiceCallbacks } from "./calls-voice.ts";

class Queue<T> implements AsyncIterableIterator<T> {
  values: T[] = [];
  waiter?: (value: IteratorResult<T>) => void;
  rejecter?: (error: Error) => void;
  closed = false;
  failure?: Error;
  push(value: T) {
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = undefined;
      this.rejecter = undefined;
      waiter({ done: false, value });
    } else this.values.push(value);
  }
  next(): Promise<IteratorResult<T>> {
    const value = this.values.shift();
    if (value) return Promise.resolve({ done: false, value });
    if (this.failure) return Promise.reject(this.failure);
    if (this.closed) return Promise.resolve({ done: true, value: undefined });
    return new Promise((resolve, reject) => {
      this.waiter = resolve;
      this.rejecter = reject;
    });
  }
  close() {
    this.closed = true;
    this.waiter?.({ done: true, value: undefined });
    this.waiter = undefined;
    this.rejecter = undefined;
  }
  fail(error: Error) {
    this.closed = true;
    this.failure = error;
    this.rejecter?.(error);
    this.waiter = undefined;
    this.rejecter = undefined;
  }
  [Symbol.asyncIterator]() {
    return this;
  }
}
export const format = { sampleRate: 16000, channels: 1, frameMs: 20 };
const capabilities = { directAudio: true };
export const offer: CallOffer = { callId: "offer", revision: 1, callerId: "allowed-peer", kind: "direct", callType: "voice" };
export const accepted = (callId: string | null = null, ownerToken: string | null = null): Extract<CallEvent, { type: "command.result" }> => ({
  type: "command.result",
  requestId: "synthetic",
  status: "accepted",
  callId,
  ownerToken,
  code: null,
});
export const view = (callId: string, state: CallView["state"] = "connected", ownedByThisClient = true): CallView => ({
  callId,
  revision: 2,
  kind: "direct",
  callType: "voice",
  direction: "incoming",
  state,
  ownedByThisClient,
});
export function configuration() {
  return {
    channels: {
      "agent-wechat": {
        dmPolicy: "open",
        native: {
          mode: "external",
          accountId: "a",
          endpoint: "http://localhost:6174",
          token: "synthetic-token-".repeat(4),
          consumerStateDir: "/synthetic/consumer",
        },
        calls: {
          voice: {
            enabled: true,
            realtime: { provider: "fake" },
            agentId: "voice-agent",
            inboundPolicy: "allowlist",
            inboundAllowFrom: ["allowed-peer"],
            outboundPolicy: "allowlist",
            outboundAllowTo: ["allowed-peer"],
            outboundToolAllowFrom: ["owner"],
          },
          video: { enabled: false },
        },
      },
    },
  };
}
export class Media implements CallMediaPort {
  input = new Queue<NativeCallMediaFrame>();
  sent: Array<{ generation: number; samples: Int16Array }> = [];
  generation = 1;
  closed = false;
  stopped = false;
  observePcm?: NativeCallPcmObserver;
  receiveTracks: CallAudioTrack[] = [{ media: "audio", id: 2, generation: 1, direction: "receive", format }];
  tracks() {
    return {
      sendTrack: { media: "audio" as const, id: 1, generation: this.generation, direction: "send" as const, format },
      receiveTracks: structuredClone(this.receiveTracks),
    };
  }
  frames() {
    return this.input;
  }
  sendPcm(samples: Int16Array, generation: number) {
    if (this.closed || this.stopped) throw new NativeCallError("media_not_ready");
    this.sent.push({ generation, samples: samples.slice() });
  }
  stopAudio() {
    this.stopped = true;
    this.input.values = [];
  }
  close() {
    this.closed = true;
    this.input.close();
  }
}
export class Control implements CallControlPort {
  eventsQueue = new Queue<CallEvent>();
  media = new Media();
  directAudio = true;
  closed = false;
  connects = 0;
  readied = 0;
  answers = 0;
  dials = 0;
  ends = 0;
  attaches = 0;
  clears = 0;
  offerOnReady = true;
  conferenceCapabilities = false;
  scopes: Array<CallReadyScope | undefined> = [];
  answerHook?: () => Promise<void>;
  dialHook?: () => Promise<void>;
  clearHook?: () => Promise<void>;
  readyHook?: () => Promise<void>;
  async connect(): Promise<Extract<CallEvent, { type: "hello" }>> {
    this.connects++;
    const hello = {
      type: "hello" as const,
      conferenceInvitations: [],
      protocolVersion: 3,
      clientId: "client",
      capabilities: {
        ...(this.directAudio ? capabilities : {}),
        ...(this.conferenceCapabilities ? { conferenceCreate: true, conferenceJoin: true, conferenceInvite: true, conferenceAudio: true } : {}),
      },
      availability: { busy: false, ownedByThisClient: false },
      currentPendingOffer: null,
      currentOffer: null,
      currentCall: null,
      audioFormat: format,
    };
    this.eventsQueue.push(hello);
    return hello;
  }
  events() {
    return this.eventsQueue;
  }
  async ready(_id: string, _ready: boolean, _format = format, scope?: CallReadyScope) {
    this.readied++;
    this.scopes.push(scope);
    await this.readyHook?.();
    if (scope?.kind === "offer" && this.offerOnReady)
      this.eventsQueue.push({ type: "call.offered", offer: { ...offer, callId: scope.callId, revision: scope.expectedRevision + 1 } });
    return accepted();
  }
  async answer(_request: string, callId: string) {
    this.answers++;
    await this.answerHook?.();
    this.eventsQueue.push({ type: "call.state", call: view(callId) });
    return accepted(callId, "private-lease");
  }
  async dial() {
    this.dials++;
    await this.dialHook?.();
    this.eventsQueue.push({ type: "call.state", call: { ...view("dial"), direction: "outgoing" } });
    return accepted("dial", "private-lease");
  }
  async end() {
    this.ends++;
    return accepted();
  }
  async clearAudio() {
    this.clears++;
    await this.clearHook?.();
    this.media.generation++;
    return accepted();
  }
  async attachMedia(_callId: string, observePcm?: NativeCallPcmObserver) {
    this.attaches++;
    this.media.observePcm = observePcm;
    return this.media;
  }
  close() {
    this.closed = true;
    this.eventsQueue.close();
    this.media.close();
  }
}
export function voiceFactory() {
  const state = {
    opens: 0,
    closes: 0,
    incoming: [] as Buffer[],
    timestamps: [] as number[],
    contexts: [] as Array<Parameters<PreparedCallVoice["open"]>[1]>,
    updates: [] as Array<{ snapshot: import("./calls-context.ts").CallContextSnapshot; change: import("./calls-context.ts").CallContextChange }>,
    callbacks: undefined as VoiceCallbacks | undefined,
    opening: undefined as Promise<void> | undefined,
    binding: { sessionKey: "agent:agent:wechat-call:peer", owner: false },
    summaries: [] as CallSummaryRequest[],
    summaryText: undefined as string | undefined,
  };
  const prepared: PreparedCallVoice = {
    sampleRate: 16000,
    continuous: false,
    callControl: true,
    resampler: () => ({ process: (value) => Buffer.from(value), flush: () => Buffer.alloc(0) }),
    async open(callbacks, context) {
      state.opens++;
      state.contexts.push(context);
      state.callbacks = callbacks;
      await state.opening;
      return {
        interruptOutput: () => callbacks.clear("output-budget"),
        updateCallContext: (snapshot, change) => {
          state.updates.push(structuredClone({ snapshot, change }));
        },
        sendAudio: (value) => state.incoming.push(value),
        setMediaTimestamp: (ms) => state.timestamps.push(ms),
        close() {
          state.closes++;
        },
        binding: () => state.binding,
      };
    },
    async summarize(request) {
      state.summaries.push(request);
      return state.summaryText;
    },
  };
  return { state, prepared };
}
export async function until(predicate: () => boolean) {
  for (let i = 0; i < 100; i++) {
    if (predicate()) return;
    await delay(5);
  }
  assert.fail("Condition did not become true");
}
export const cachedHost = (async () => ({
  client: {
    account: async () => ({ id: "a", ownUsername: "contact-self" }),
    contact: async () => ({ remark: "Known caller" }),
    group: async () => ({ name: "Public test room", remark: "Private label" }),
    groupMember: async (_account: string, _group: string, contactId: string) => ({ member: { username: contactId, roomDisplayName: `Room ${contactId}` } }),
  },
})) as unknown as NonNullable<import("./calls-service.ts").CallServiceDependencies["host"]>;
export async function fixture(logAudioTrace?: (line: string) => void, cfg = configuration(), warn?: (line: string) => void) {
  const client = new Control();
  const voice = voiceFactory();
  const account = resolveWeChatAccount(cfg as any)!;
  const service = new NativeCallService(account, cfg, {} as PluginRuntime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: cachedHost,
    logAudioTrace,
    warn,
  });
  await service.start();
  return { service, client, voice };
}
