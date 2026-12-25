import assert from "node:assert/strict";
import test from "node:test";
import type { CallConferenceInvitation, CallView, NativeCallMediaFrame } from "@agent-wechat/shared";
import type { PluginRuntime } from "openclaw/plugin-sdk/core";
import { CallPcmOutput } from "./calls-audio.ts";
import { NativeCallService } from "./calls-service.ts";
import { accepted, cachedHost, Control, configuration, format, Media, offer, until, view, voiceFactory } from "./calls-service.test-helpers.ts";
import { CallTimingTracker, hasPcm16NonSilence, PCM16_SILENT_PEAK } from "./calls-timing.ts";
import { resolveWeChatAccount } from "./types.ts";

function pcmFrame(sampleValue: number, samples = 320): Uint8Array {
  const bytes = new Uint8Array(samples * 2);
  const data = new DataView(bytes.buffer);
  for (let i = 0; i < samples; i++) data.setInt16(i * 2, sampleValue, true);
  return bytes;
}

function pcmSamples(sampleValue: number, samples = 320): Int16Array {
  return new Int16Array(samples).fill(sampleValue);
}

function mediaFrame(payload: Uint8Array, sequence: number, trackId = 2): NativeCallMediaFrame {
  return {
    trackId,
    generation: 1,
    payload,
    sampleOffset: sequence * (payload.byteLength / 2),
    timestampMicros: sequence * 20_000,
    sequence,
  };
}

function timingLines(infos: string[]): string[] {
  return infos.filter((line) => line.startsWith("[wechat-call] timing "));
}

function parseStage(line: string): string {
  const match = /\bstage=([a-z0-9-]+)/.exec(line);
  assert.ok(match, `missing stage in ${line}`);
  return match[1];
}

function parseTrace(line: string): string {
  const match = /\btrace=([a-f0-9-]{8})/.exec(line);
  assert.ok(match, `missing trace in ${line}`);
  return match[1];
}

function requireLine(lines: string[], stage: string): string {
  const found = lines.find((line) => line.includes(`stage=${stage}`));
  assert.ok(found, `expected timing line for stage=${stage}`);
  return found;
}

function requireAccount(cfg: Record<string, unknown>) {
  const account = resolveWeChatAccount(cfg);
  assert.ok(account, "expected configured test account");
  return account;
}

function requireVoiceCallbacks(voice: ReturnType<typeof voiceFactory>) {
  const callbacks = voice.state.callbacks;
  assert.ok(callbacks, "expected open voice callbacks");
  return callbacks;
}

class ConferenceControl extends Control {
  private readonly viewFor: (callId: string, state: CallView["state"], direction: CallView["direction"], revision: number) => CallView;

  constructor(viewFor: (callId: string, state: CallView["state"], direction: CallView["direction"], revision: number) => CallView) {
    super();
    this.conferenceCapabilities = true;
    this.viewFor = viewFor;
  }

  async joinConference() {
    this.eventsQueue.push({ type: "call.state", call: this.viewFor("conf-in", "connected", "incoming", 2) });
    return accepted("conf-in", "private-lease");
  }

  async startConference() {
    this.eventsQueue.push({ type: "call.state", call: this.viewFor("conf-out", "connected", "outgoing", 2) });
    return accepted("conf-out", "private-lease");
  }
}

test("hasPcm16NonSilence enforces the signed PCM16 threshold for Uint8Array slices and Int16Array limits", () => {
  assert.equal(hasPcm16NonSilence(new Uint8Array(0)), false);
  assert.equal(hasPcm16NonSilence(pcmFrame(0)), false);
  assert.equal(hasPcm16NonSilence(pcmFrame(PCM16_SILENT_PEAK)), false);
  assert.equal(hasPcm16NonSilence(pcmFrame(-PCM16_SILENT_PEAK)), false);
  assert.equal(hasPcm16NonSilence(pcmFrame(PCM16_SILENT_PEAK + 1)), true);
  assert.equal(hasPcm16NonSilence(pcmFrame(-(PCM16_SILENT_PEAK + 1))), true);
  assert.equal(hasPcm16NonSilence(pcmFrame(-32768)), true);
  assert.equal(hasPcm16NonSilence(pcmFrame(32767)), true);

  // A silent subarray inside a loud parent ArrayBuffer must stay silent.
  const parent = pcmFrame(4000, 12);
  parent.fill(0, 4, 16);
  const silentSlice = parent.subarray(4, 16);
  assert.equal(hasPcm16NonSilence(silentSlice), false);
  const loudSlice = parent.subarray(14, 20);
  assert.equal(hasPcm16NonSilence(loudSlice), true);
  assert.equal(hasPcm16NonSilence(loudSlice, PCM16_SILENT_PEAK, 2), false);

  // Int16Array path shares the same threshold and honors the sample limit.
  assert.equal(hasPcm16NonSilence(new Int16Array(0)), false);
  assert.equal(hasPcm16NonSilence(pcmSamples(PCM16_SILENT_PEAK)), false);
  assert.equal(hasPcm16NonSilence(pcmSamples(-PCM16_SILENT_PEAK)), false);
  assert.equal(hasPcm16NonSilence(pcmSamples(PCM16_SILENT_PEAK + 1)), true);
  assert.equal(hasPcm16NonSilence(pcmSamples(-(PCM16_SILENT_PEAK + 1))), true);
  assert.equal(hasPcm16NonSilence(pcmSamples(-32768)), true);
  const padded = new Int16Array([0, PCM16_SILENT_PEAK, -PCM16_SILENT_PEAK, 1500]);
  assert.equal(hasPcm16NonSilence(padded, PCM16_SILENT_PEAK, 3), false);
  assert.equal(hasPcm16NonSilence(padded, PCM16_SILENT_PEAK, 4), true);
});

test("CallTimingTracker logs each milestone once, stops silence scanning after firing, counts reply frames, and swallows logger failures", () => {
  let clock = 1000;
  const lines: string[] = [];
  const tracker = new CallTimingTracker(
    "abcdef12-3456",
    "direct",
    "incoming",
    (line) => lines.push(line),
    () => clock,
  );

  clock = 1015;
  tracker.mark("context-preflight-done");
  tracker.mark("context-preflight-done");
  clock = 1020;
  tracker.mark("voice-requested");
  tracker.mark("voice-requested");
  clock = 1045;
  tracker.mark("voice-ready");
  tracker.mark("answer-sent");
  tracker.mark("call-connected");
  tracker.mark("call-connected");
  tracker.mark("media-attached");

  // Two silent frames followed by a non-silent frame.
  clock = 1060;
  tracker.onCallerAudio(pcmFrame(0));
  clock = 1080;
  tracker.onCallerAudio(pcmFrame(-PCM16_SILENT_PEAK));
  clock = 1100;
  tracker.onCallerAudio(pcmFrame(500));

  // Subsequent caller frames must NOT read PCM bytes at all (silence scan stopped).
  let callerByteReads = 0;
  const guardedCaller = new Proxy(pcmFrame(0), {
    get(target, prop, receiver) {
      if (typeof prop === "string" && /^\d+$/.test(prop)) callerByteReads++;
      return Reflect.get(target, prop, receiver);
    },
  });
  clock = 1120;
  tracker.onCallerAudio(guardedCaller);
  tracker.onCallerAudio(guardedCaller);
  assert.equal(callerByteReads, 0, "caller silence check must stop reading audio bytes after firing once");

  // Zero-length forwards/replies do not fire milestones or increment counts.
  tracker.onAudioForwarded(0);
  tracker.onReplyAudioSent(pcmSamples(1200), 0, 640);
  tracker.onAudioForwarded(640);
  tracker.onAudioForwarded(640);
  tracker.onCallerTranscript(false);
  tracker.onCallerTranscript(true);

  // Silent provider reply chunk must NOT fire first-reply-audio, but counts as 1 reply frame.
  tracker.onReplyAudioSent(pcmSamples(-PCM16_SILENT_PEAK), 640, 640);
  assert.equal(
    lines.some((line) => line.includes("stage=first-reply-audio")),
    false,
  );
  // First audible reply fires once; a subsequent two-frame submission adds 2 frames without reading samples.
  tracker.onReplyAudioSent(pcmSamples(1200), 640, 640);
  let replySampleReads = 0;
  const guardedReply = new Proxy(pcmSamples(0, 640), {
    get(target, prop, receiver) {
      if (typeof prop === "string" && /^\d+$/.test(prop)) replySampleReads++;
      return Reflect.get(target, prop, receiver);
    },
  });
  tracker.onReplyAudioSent(guardedReply, 1280, 640);
  assert.equal(replySampleReads, 0, "reply silence check must stop reading samples after firing once");

  clock = 1500;
  tracker.end("ended");
  // Late events after end are ignored.
  tracker.end("failed");
  tracker.mark("media-attached");
  tracker.onCallerAudio(pcmFrame(1000));
  tracker.onAudioForwarded(640);
  tracker.onCallerTranscript(true);
  tracker.onReplyAudioSent(pcmSamples(1200), 640, 640);

  const stages = lines.map((line) => parseStage(line));
  assert.deepEqual(stages, [
    "offer-received",
    "context-preflight-done",
    "voice-requested",
    "voice-ready",
    "answer-sent",
    "call-connected",
    "media-attached",
    "first-caller-audio",
    "first-caller-non-silence",
    "first-audio-forwarded",
    "first-caller-transcript",
    "first-reply-audio",
    "ended",
  ]);
  assert.equal(new Set(lines.map(parseTrace)).size, 1);
  assert.equal(parseTrace(lines[0]), "abcdef12");
  assert.match(lines[0], /stage=offer-received ms=0 kind=direct direction=incoming$/);
  assert.match(lines[7], /stage=first-caller-audio ms=60 samples=320$/);
  assert.match(lines[8], /stage=first-caller-non-silence ms=100 frames=3 silentFrames=2$/);
  assert.match(lines[9], /stage=first-audio-forwarded ms=120 samples=320$/);
  assert.match(lines[10], /stage=first-caller-transcript ms=120 final=false$/);
  assert.match(lines[11], /stage=first-reply-audio ms=120 samples=320$/);
  assert.match(lines[12], /stage=ended ms=500 cause=ended callerFrames=5 forwardedFrames=2 replyFrames=4$/);

  // Throwing log sink must never disrupt callers.
  const throwing = new CallTimingTracker("deadbeef-0000", "direct", "incoming", () => {
    throw Error("log sink failed");
  });
  assert.doesNotThrow(() => {
    throwing.mark("context-preflight-done");
    throwing.onCallerAudio(pcmFrame(1000));
    throwing.onAudioForwarded(640);
    throwing.onCallerTranscript(true);
    throwing.onReplyAudioSent(pcmSamples(1200), 640, 640);
    throwing.end("ended");
  });
});

test("incoming direct call logs all milestones once in order with counts and no private data", async (t) => {
  const cfg = configuration();
  const client = new Control();
  const voice = voiceFactory();
  const infos: string[] = [];
  const service = new NativeCallService(requireAccount(cfg), cfg, {} as PluginRuntime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: cachedHost,
    info: (line) => infos.push(line),
  });
  t.after(() => service.stop());
  await service.start();

  // Deliver pending offer first, then promoted offer via ready(), then duplicate connected snapshot.
  client.eventsQueue.push({
    type: "call.pending",
    offer: { ...offer, phase: "waiting_for_ready" },
  });
  await until(() => client.attaches === 1);

  // Duplicate connected state must not duplicate call-connected.
  client.eventsQueue.push({ type: "call.state", call: { ...view(offer.callId, "connected"), revision: 3 } });

  // Two silent frames, then two non-silent frames.
  client.media.input.push(mediaFrame(pcmFrame(0), 0));
  client.media.input.push(mediaFrame(pcmFrame(PCM16_SILENT_PEAK), 1));
  client.media.input.push(mediaFrame(pcmFrame(500), 2));
  client.media.input.push(mediaFrame(pcmFrame(900), 3));
  await until(() => voice.state.incoming.length === 4);

  // Empty whitespace user transcript must not fire; assistant transcript must not fire; two caller transcripts fire once.
  const callbacks = requireVoiceCallbacks(voice);
  callbacks.transcript?.("user", "   ", false, false);
  callbacks.transcript?.("assistant", "Secret assistant text", true, false);
  callbacks.transcript?.("user", "Secret caller partial", false, false);
  callbacks.transcript?.("user", "Secret caller final", true, false);

  // Silence-only playout frames sent before any reply audio must not fire first-reply-audio.
  assert.ok(client.media.sent.length > 0, "clocked output already flushed silence frames");
  assert.equal(
    timingLines(infos).some((line) => line.includes("stage=first-reply-audio")),
    false,
    "silence-only playout frames must not trigger first-reply-audio",
  );

  // Two reply audio chunks: wait until at least one non-silence reply chunk is sent.
  const sentBefore = client.media.sent.length;
  callbacks.audio(Buffer.from(pcmFrame(1200)), { itemId: "reply-1" });
  callbacks.audio(Buffer.from(pcmFrame(1300)), { itemId: "reply-1" });
  await until(() => client.media.sent.length > sentBefore && timingLines(infos).some((line) => line.includes("stage=first-reply-audio")));

  client.eventsQueue.push({ type: "call.state", call: { ...view(offer.callId, "ended"), revision: 4 } });
  await until(() => timingLines(infos).some((line) => line.includes("stage=ended")));

  const lines = timingLines(infos);
  const stages = lines.map(parseStage);
  assert.deepEqual(stages, [
    "offer-received",
    "context-preflight-done",
    "voice-requested",
    "voice-ready",
    "answer-sent",
    "call-connected",
    "media-attached",
    "first-caller-audio",
    "first-audio-forwarded",
    "first-caller-non-silence",
    "first-caller-transcript",
    "first-reply-audio",
    "ended",
  ]);
  assert.equal(new Set(lines.map(parseTrace)).size, 1, "all milestones for one call share one trace key");
  assert.match(lines[0], /stage=offer-received ms=\d+ kind=direct direction=incoming$/);
  assert.match(requireLine(lines, "first-caller-non-silence"), /frames=3 silentFrames=2$/);
  assert.match(requireLine(lines, "first-caller-transcript"), /final=false$/);
  assert.match(requireLine(lines, "ended"), /stage=ended ms=\d+ cause=ended callerFrames=4 forwardedFrames=4 replyFrames=[1-9]\d*$/);

  const joined = lines.join("\n");
  assert.doesNotMatch(joined, /allowed-peer|Known caller|Secret caller|Secret assistant|synthetic-token|private-lease|contact-self|reply-1/);
});

test("incoming direct call without call.pending still logs offer-received once", async (t) => {
  const cfg = configuration();
  const client = new Control();
  client.offerOnReady = false;
  const voice = voiceFactory();
  const infos: string[] = [];
  const service = new NativeCallService(requireAccount(cfg), cfg, {} as PluginRuntime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: cachedHost,
    info: (line) => infos.push(line),
  });
  t.after(() => service.stop());
  await service.start();

  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => client.attaches === 1);
  client.eventsQueue.push({ type: "call.state", call: { ...view(offer.callId, "ended"), revision: 3 } });
  await until(() => timingLines(infos).some((line) => line.includes("stage=ended")));

  const stages = timingLines(infos).map(parseStage);
  assert.deepEqual(stages, [
    "offer-received",
    "context-preflight-done",
    "voice-requested",
    "voice-ready",
    "answer-sent",
    "call-connected",
    "media-attached",
    "ended",
  ]);
});

test("outgoing direct call logs start, dial-sent, audio, transcript, reply, and end in order", async (t) => {
  const cfg = configuration();
  const client = new Control();
  const voice = voiceFactory();
  const infos: string[] = [];
  const service = new NativeCallService(requireAccount(cfg), cfg, {} as PluginRuntime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: cachedHost,
    info: (line) => infos.push(line),
  });
  t.after(() => service.stop());
  await service.start();

  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.attaches === 1);

  client.media.input.push(mediaFrame(pcmFrame(800), 0));
  await until(() => voice.state.incoming.length === 1);
  const callbacks = requireVoiceCallbacks(voice);
  callbacks.transcript?.("user", "Outgoing caller speech", true, false);
  callbacks.audio(Buffer.from(pcmFrame(900)), { itemId: "out-reply" });
  await until(() => timingLines(infos).some((line) => line.includes("stage=first-reply-audio")));

  client.eventsQueue.push({ type: "call.state", call: { ...view("dial", "ended"), direction: "outgoing", revision: 3 } });
  await until(() => timingLines(infos).some((line) => line.includes("stage=ended")));

  const lines = timingLines(infos);
  assert.deepEqual(lines.map(parseStage), [
    "call-started",
    "context-preflight-done",
    "voice-requested",
    "voice-ready",
    "dial-sent",
    "call-connected",
    "media-attached",
    "first-caller-audio",
    "first-caller-non-silence",
    "first-audio-forwarded",
    "first-caller-transcript",
    "first-reply-audio",
    "ended",
  ]);
  assert.match(lines[0], /stage=call-started ms=\d+ kind=direct direction=outgoing$/);
  assert.match(requireLine(lines, "first-caller-non-silence"), /frames=1 silentFrames=0$/);
  assert.match(requireLine(lines, "ended"), /stage=ended ms=\d+ cause=ended callerFrames=1 forwardedFrames=1 replyFrames=[1-9]\d*$/);
  assert.doesNotMatch(lines.join("\n"), /allowed-peer|Outgoing caller speech|out-reply/);
});

test("conference calls (incoming join and outgoing start) log milestones through mixer with no room or member IDs", async (t) => {
  const cfg = configuration();
  (cfg.channels["agent-wechat"].calls.voice as Record<string, unknown>).conferences = {
    groups: { "12345@chatroom": { autoJoin: false, toolPolicy: "safe-read-only" } },
  };
  const confView = (callId: string, state: CallView["state"], direction: CallView["direction"], revision: number): CallView => ({
    callId,
    revision,
    kind: "conference",
    callType: "voice",
    direction,
    groupId: "12345@chatroom",
    state,
    ownedByThisClient: true,
    participants: [{ participantId: "p-1", contactId: "member-a", membership: "joined", microphoneEnabled: true }],
  });
  const client = new ConferenceControl(confView);
  client.media.receiveTracks = [{ media: "audio", id: 2, generation: 1, direction: "receive", format, participantId: "p-1" }];
  const voice = voiceFactory();
  const infos: string[] = [];
  const runtime = { config: { current: () => cfg } } as unknown as PluginRuntime;
  const service = new NativeCallService(requireAccount(cfg), cfg, runtime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: cachedHost,
    info: (line) => infos.push(line),
  });
  t.after(() => service.stop());
  await service.start();

  // Incoming conference join
  const invitation: CallConferenceInvitation = {
    invitationId: "inv-1",
    revision: 1,
    groupId: "12345@chatroom",
    callerId: "inviter-secret",
  };
  client.eventsQueue.push({ type: "conference.invitations", invitations: [invitation] });
  await until(() => (service.status().conferenceInvitations?.length ?? 0) === 1);
  await service.joinConference("12345@chatroom", { assertCurrent() {} });
  await until(() => client.attaches === 1);

  client.media.input.push(mediaFrame(pcmFrame(700), 0));
  await until(() => voice.state.incoming.length >= 1);
  const callbacks = requireVoiceCallbacks(voice);
  callbacks.transcript?.("user", "Conference secret speech", true, false);
  callbacks.audio(Buffer.from(pcmFrame(700)), { itemId: "conf-reply" });
  await until(() => timingLines(infos).some((line) => line.includes("stage=first-reply-audio")));
  client.eventsQueue.push({ type: "call.state", call: confView("conf-in", "ended", "incoming", 3) });
  await until(() => timingLines(infos).some((line) => line.includes("stage=ended")));

  const joinLines = timingLines(infos);
  assert.deepEqual(joinLines.map(parseStage), [
    "offer-received",
    "context-preflight-done",
    "voice-requested",
    "voice-ready",
    "join-sent",
    "call-connected",
    "media-attached",
    "first-caller-audio",
    "first-caller-non-silence",
    "first-audio-forwarded",
    "first-caller-transcript",
    "first-reply-audio",
    "ended",
  ]);
  assert.match(joinLines[0], /stage=offer-received ms=\d+ kind=conference direction=incoming$/);
  assert.doesNotMatch(joinLines.join("\n"), /12345@chatroom|inviter-secret|member-a|Conference secret|Public test room|Private label/);

  // Outgoing conference start
  infos.length = 0;
  client.media = new Media();
  client.media.receiveTracks = [{ media: "audio", id: 2, generation: 1, direction: "receive", format, participantId: "p-1" }];
  await until(() => service.status().state === "available");
  await service.startConference("12345@chatroom", ["allowed-peer"], { assertCurrent() {} });
  await until(() => client.attaches === 2);
  client.eventsQueue.push({ type: "call.state", call: confView("conf-out", "ended", "outgoing", 3) });
  await until(() => timingLines(infos).some((line) => line.includes("stage=ended")));

  const startLines = timingLines(infos);
  assert.deepEqual(startLines.map(parseStage), [
    "call-started",
    "context-preflight-done",
    "voice-requested",
    "voice-ready",
    "start-sent",
    "call-connected",
    "media-attached",
    "ended",
  ]);
  assert.match(startLines[0], /stage=call-started ms=\d+ kind=conference direction=outgoing$/);
  assert.doesNotMatch(startLines.join("\n"), /12345@chatroom|allowed-peer|Public test room|Private label/);
});

test("preflight failure logs only reached milestones and ended with zero audio counts", async (t) => {
  const cfg = configuration();
  const client = new Control();
  const voice = voiceFactory();
  voice.state.opening = Promise.reject(Error("provider down"));
  void voice.state.opening.catch(() => {});
  const infos: string[] = [];
  const service = new NativeCallService(requireAccount(cfg), cfg, {} as PluginRuntime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: cachedHost,
    info: (line) => infos.push(line),
  });
  t.after(() => service.stop());
  await service.start();

  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => timingLines(infos).some((line) => line.includes("stage=ended")));

  const lines = timingLines(infos);
  assert.deepEqual(lines.map(parseStage), ["offer-received", "context-preflight-done", "voice-requested", "ended"]);
  assert.match(requireLine(lines, "ended"), /stage=ended ms=\d+ cause=not-answered callerFrames=0 forwardedFrames=0 replyFrames=0$/);
});

test("continuous mode ignores silent provider reply chunks until speech arrives", async (t) => {
  const cfg = configuration();
  const client = new Control();
  const voice = voiceFactory();
  voice.prepared.continuous = true;
  const infos: string[] = [];
  const service = new NativeCallService(requireAccount(cfg), cfg, {} as PluginRuntime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: cachedHost,
    info: (line) => infos.push(line),
  });
  t.after(() => service.stop());
  await service.start();

  client.eventsQueue.push({ type: "call.offered", offer });
  await until(() => client.attaches === 1);

  const callbacks = requireVoiceCallbacks(voice);
  // Two silent provider chunks (below 250 ms backlog, so CallPcmOutput queues and sends them).
  callbacks.audio(Buffer.from(pcmFrame(0)));
  callbacks.audio(Buffer.from(pcmFrame(-PCM16_SILENT_PEAK)));
  await until(() => client.media.sent.some((chunk) => chunk.samples.includes(-PCM16_SILENT_PEAK)));
  assert.equal(
    timingLines(infos).some((line) => line.includes("stage=first-reply-audio")),
    false,
    "silent provider chunks in continuous mode must not fire first-reply-audio",
  );

  // Audible speech fires first-reply-audio once; wait until both speech chunks flush before ending.
  callbacks.audio(Buffer.from(pcmFrame(1400)));
  callbacks.audio(Buffer.from(pcmFrame(1500)));
  await until(
    () => client.media.sent.some((chunk) => chunk.samples.includes(1500)) && timingLines(infos).some((line) => line.includes("stage=first-reply-audio")),
  );

  client.eventsQueue.push({ type: "call.state", call: { ...view(offer.callId, "ended"), revision: 3 } });
  await until(() => timingLines(infos).some((line) => line.includes("stage=ended")));

  const lines = timingLines(infos);
  assert.equal(lines.filter((line) => line.includes("stage=first-reply-audio")).length, 1);
  assert.match(requireLine(lines, "ended"), /stage=ended ms=\d+ cause=ended callerFrames=0 forwardedFrames=0 replyFrames=4$/);
});

test("CallPcmOutput two-frame look-ahead submission counts two replyFrames and fires first-reply-audio once", (t) => {
  const media = new Media();
  const voice = voiceFactory();
  const lines: string[] = [];
  const tracker = new CallTimingTracker("12345678-aaaa", "direct", "incoming", (line) => lines.push(line));
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {},
    () => assert.fail("output should not fail"),
    undefined,
    {
      onReplyAudioSent: (samples, bytes, frameBytes) => tracker.onReplyAudioSent(samples, bytes, frameBytes),
    },
  );
  t.after(() => output.close());

  // Queue two 20 ms frames before start() so the initial flush sends both in one LOOK_AHEAD_FRAMES=2 sendPcm call.
  output.enqueue(Buffer.from(pcmFrame(0)), { itemId: "reply-two" });
  output.enqueue(Buffer.from(pcmFrame(1200)), { itemId: "reply-two" });
  output.start();

  assert.equal(media.sent.length, 1, "first flush submits two look-ahead frames in one sendPcm call");
  assert.equal(media.sent[0].samples.length, 640);
  tracker.end("ended");

  assert.equal(lines.filter((line) => line.includes("stage=first-reply-audio")).length, 1);
  assert.match(requireLine(lines, "first-reply-audio"), /samples=640$/);
  assert.match(requireLine(lines, "ended"), /replyFrames=2$/);
});
