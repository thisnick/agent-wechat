import test from "node:test";
import assert from "node:assert/strict";
import { NativeCallError } from "@agent-wechat/shared";
import { CallController } from "../src/calls/call-controller.ts";
import { DIALING_TONE_LOOP_SECONDS, encodeMono16BitPcmWav, renderSoftRippleDialSamples } from "../src/calls/dialing-tone.ts";
import { EMPTY_CALL_DEVICES } from "../src/calls/media-backend.ts";
import { CallSoundPlayer, RINGTONE_LOOP_SECONDS } from "../src/calls/ringtone.ts";
import { inspectConferenceRoster, isParticipantJoined, isParticipantTerminalNonJoined, isParticipantWaiting } from "../src/calls/call-sound-policy.ts";

function makeSoundSpy() {
  let cue = "none";
  let muted = false;
  const history = [];
  const cueStarts = { incoming: 0, dialing: 0 };
  let stops = 0;
  return {
    history,
    cueStarts,
    get stops() {
      return stops;
    },
    getCue: () => cue,
    isPlaying: () => cue !== "none",
    isMuted: () => muted,
    isAutoplayBlocked: () => false,
    setMuted(v) {
      muted = v;
    },
    setCue(nextCue, nextMuted) {
      if (nextCue !== cue) {
        if (nextCue === "none") stops += 1;
        else cueStarts[nextCue] += 1;
      }
      cue = nextCue;
      muted = nextMuted;
      history.push({ cue: nextCue, muted: nextMuted });
    },
    start() {
      this.setCue("incoming", muted);
    },
    stop() {
      this.setCue("none", muted);
    },
    dispose() {
      this.stop();
    },
  };
}

function makeFakeTransport(overrides = {}) {
  let callbacks = null;
  const baseHello = {
    type: "hello",
    protocolVersion: 3,
    clientId: "client-1",
    capabilities: {
      directAudio: true,
      directVideo: true,
      conferenceCreate: true,
      conferenceJoin: true,
      conferenceInvite: true,
      conferenceVideo: true,
    },
    availability: { busy: false, ownedByThisClient: false },
    currentOffer: null,
    currentPendingOffer: null,
    currentCall: null,
    audioFormat: { sampleRate: 16000, channels: 1, frameMs: 20 },
    conferenceInvitations: [],
  };
  return {
    kind: "browser",
    emit(event) {
      callbacks?.onEvent(event);
    },
    triggerDisconnect(code = "closed") {
      callbacks?.onDisconnected(code);
    },
    async probe() {
      return {
        capabilities: baseHello.capabilities,
        availability: baseHello.availability,
        currentOffer: null,
        currentPendingOffer: null,
        currentCall: null,
        audioFormat: baseHello.audioFormat,
        conferenceInvitations: [],
      };
    },
    async connect(cb) {
      callbacks = cb;
      return overrides.hello ? { ...baseHello, ...overrides.hello } : baseHello;
    },
    disconnect() {},
    async listDevices() {
      return { ...EMPTY_CALL_DEVICES };
    },
    async startLocalPreview() {
      return { stop() {} };
    },
    async dialDirect() {
      if (overrides.dialDirect) return overrides.dialDirect();
      return { callId: "call-1" };
    },
    async startConference() {
      if (overrides.startConference) return overrides.startConference();
      return { callId: "conf-1" };
    },
    async joinConference() {
      if (overrides.joinConference) return overrides.joinConference();
      return { callId: "conf-join-1" };
    },
    async answer() {},
    async attachConnectedMedia() {},
    async reject() {},
    async invite() {},
    async setMute() {},
    async setCamera() {},
    setSpeakerMuted() {},
    async end() {
      if (overrides.end) return overrides.end();
    },
    async switchDevices() {},
    stopLocalMedia() {},
    stopMedia() {},
  };
}

function installFakeAudioContext(options = {}) {
  const createdContexts = [];
  const activeSources = new Set();
  const createdSources = [];
  const createdBuffers = [];
  const prevAudioContext = globalThis.AudioContext;

  class FakeAudioContext {
    sampleRate = 48000;
    currentTime = 0;
    state = options.initialState ?? "running";
    destination = { kind: "destination" };
    gains = [];
    closed = false;
    resumeCalls = 0;

    constructor() {
      createdContexts.push(this);
    }

    createBuffer(channels, length, sampleRate) {
      const data = new Float32Array(length);
      const buffer = {
        channels,
        length,
        sampleRate,
        data,
        copyToChannel(src) {
          data.set(src);
        },
      };
      createdBuffers.push(buffer);
      return buffer;
    }

    createGain() {
      const updates = [];
      const node = {
        connected: false,
        disconnected: false,
        updates,
        gain: {
          value: 1,
          setValueAtTime(val) {
            this.value = val;
            updates.push(val);
          },
        },
        connect() {
          this.connected = true;
        },
        disconnect() {
          this.disconnected = true;
        },
      };
      this.gains.push(node);
      return node;
    }

    createBufferSource() {
      const source = {
        buffer: null,
        loop: false,
        started: 0,
        stopped: 0,
        disconnected: 0,
        connect() {},
        start() {
          this.started += 1;
          activeSources.add(this);
        },
        stop() {
          this.stopped += 1;
          activeSources.delete(this);
        },
        disconnect() {
          this.disconnected += 1;
        },
      };
      createdSources.push(source);
      return source;
    }

    async resume() {
      this.resumeCalls += 1;
      if (options.rejectResume) {
        throw new Error("autoplay_blocked");
      }
      if (options.staySuspended) {
        return new Promise(() => {});
      }
      this.state = "running";
    }

    async close() {
      this.closed = true;
    }
  }

  globalThis.AudioContext = FakeAudioContext;
  return {
    createdContexts,
    activeSources,
    createdSources,
    createdBuffers,
    restore() {
      if (prevAudioContext === undefined) delete globalThis.AudioContext;
      else globalThis.AudioContext = prevAudioContext;
    },
  };
}

test("Soft Ripple dialing tone renders deterministic 4 s loop calibrated softer than incoming ringtone", () => {
  const first = renderSoftRippleDialSamples(48000);
  const second = renderSoftRippleDialSamples(48000);
  assert.equal(first.length, 48000 * DIALING_TONE_LOOP_SECONDS);
  assert.deepEqual(first, second);

  // Silent tail ensures click-free loop boundaries.
  assert.equal(first[0], 0);
  assert.equal(first[first.length - 1], 0);

  // Peak sits calmly below the -12.5 dBFS incoming MarimbaDouble peak (~0.237).
  let peak = 0;
  for (let i = 0; i < first.length; i += 1) {
    const abs = Math.abs(first[i]);
    if (abs > peak) peak = abs;
  }
  assert.ok(peak > 0.05 && peak < 0.22, `expected gentle peak in (0.05, 0.22), got ${peak}`);

  const wav = encodeMono16BitPcmWav(first, 48000);
  assert.equal(wav.byteLength, 44 + first.length * 2);
});

test("CallSoundPlayer keeps at most one AudioBufferSourceNode active, avoids redundant restarts, and separates cues", async () => {
  const fake = installFakeAudioContext();
  try {
    const blockedEvents = [];
    const player = new CallSoundPlayer((blocked) => blockedEvents.push(blocked));

    // Start dialing tone -> 1 source using 4.0 s buffer.
    player.setCue("dialing", false);
    assert.equal(player.getCue(), "dialing");
    assert.equal(player.isPlaying(), true);
    assert.equal(fake.activeSources.size, 1);
    assert.equal(fake.createdSources.length, 1);
    assert.equal(fake.createdSources[0].loop, true);
    assert.equal(fake.createdSources[0].buffer.length, 48000 * DIALING_TONE_LOOP_SECONDS);
    assert.equal(fake.createdContexts[0].gains[0].gain.value, 1);

    // Repeating setCue("dialing", true) updates gain only without restarting the source node.
    player.setCue("dialing", true);
    assert.equal(fake.createdSources.length, 1);
    assert.equal(fake.activeSources.size, 1);
    assert.equal(fake.createdContexts[0].gains[0].gain.value, 0);

    // Switching dialing -> incoming tears down dialing source BEFORE starting incoming 3.0 s buffer.
    player.setCue("incoming", false);
    assert.equal(player.getCue(), "incoming");
    assert.equal(fake.activeSources.size, 1);
    assert.equal(fake.createdSources.length, 2);
    assert.equal(fake.createdSources[0].stopped, 1);
    assert.equal(fake.createdSources[0].disconnected, 1);
    assert.equal(fake.createdSources[1].buffer.length, 48000 * RINGTONE_LOOP_SECONDS);
    assert.equal(fake.createdContexts[0].gains[0].gain.value, 1);

    // Switching back to dialing reuses the cached dialing AudioBuffer.
    player.setCue("dialing", false);
    assert.equal(fake.activeSources.size, 1);
    assert.equal(fake.createdBuffers.length, 2);
    assert.equal(fake.createdSources[1].stopped, 1);

    // Stopping leaves zero active sources.
    player.setCue("none", false);
    assert.equal(player.getCue(), "none");
    assert.equal(player.isPlaying(), false);
    assert.equal(fake.activeSources.size, 0);
    assert.deepEqual(blockedEvents, []);

    player.dispose();
    assert.equal(fake.createdContexts[0].closed, true);
  } finally {
    fake.restore();
  }
});

test("CallSoundPlayer only surfaces ringtoneAutoplayBlocked for incoming cues, not dialing cues", async () => {
  const fake = installFakeAudioContext({ initialState: "suspended", staySuspended: true });
  try {
    const blockedEvents = [];
    const player = new CallSoundPlayer((blocked) => blockedEvents.push(blocked));

    player.setCue("dialing", false);
    assert.equal(player.isAutoplayBlocked(), false);
    assert.deepEqual(blockedEvents, []);

    player.setCue("incoming", false);
    assert.equal(player.isAutoplayBlocked(), true);
    assert.deepEqual(blockedEvents, [true]);

    player.stop();
    assert.equal(player.isAutoplayBlocked(), false);
    assert.deepEqual(blockedEvents, [true, false]);
    player.dispose();
  } finally {
    fake.restore();
  }
});

test("Direct outgoing call plays dialing tone immediately and stops on connect, cancel, disconnect, and ownership loss", async () => {
  const spy = makeSoundSpy();
  let resolveDial;
  const transport = makeFakeTransport({
    dialDirect: () =>
      new Promise((resolve) => {
        resolveDial = resolve;
      }),
  });
  const controller = new CallController({ transport, ringtone: spy });
  controller.start();
  await Promise.resolve();
  await Promise.resolve();

  // Starts dialing tone at T=0 ms before dialDirect RPC resolves or call.state arrives.
  const dialPromise = controller.dialDirect("alice", { callType: "voice" });
  assert.equal(spy.getCue(), "dialing");
  assert.equal(spy.isMuted(), false);
  assert.equal(spy.cueStarts.dialing, 1);

  // Daemon emits dialing then ringing: stays continuous with zero restarts.
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-1",
      revision: 1,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "dialing",
      ownedByThisClient: true,
    },
  });
  resolveDial({ callId: "call-1" });
  await dialPromise;
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-1",
      revision: 2,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ringing",
      ownedByThisClient: true,
    },
  });
  assert.equal(spy.getCue(), "dialing");
  assert.equal(spy.cueStarts.dialing, 1);

  // Speaker mute silences dialing tone without stopping it; ringtone mute leaves speaker unmuted.
  controller.toggleSpeakerMuted();
  assert.equal(spy.getCue(), "dialing");
  assert.equal(spy.isMuted(), true);
  controller.toggleSpeakerMuted();
  assert.equal(spy.isMuted(), false);
  controller.setRingtoneMuted(true);
  assert.equal(spy.isMuted(), false);

  // Switching accounts (pause) while dialing an owned call does not kill the dialing tone.
  controller.pause();
  assert.equal(spy.getCue(), "dialing");

  // Connected stops dialing tone immediately.
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-1",
      revision: 3,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "connected",
      ownedByThisClient: true,
    },
  });
  assert.equal(spy.getCue(), "none");

  // End call-1, then dial call-2 and click Cancel -> stops immediately BEFORE daemon ack.
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-1",
      revision: 4,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ended",
      ownedByThisClient: true,
    },
  });
  const dial2 = controller.dialDirect("bob", { callType: "voice" });
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-2",
      revision: 1,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ringing",
      ownedByThisClient: true,
    },
  });
  resolveDial({ callId: "call-2" });
  await dial2;
  assert.equal(spy.getCue(), "dialing");

  const cancelPromise = controller.hangupOrCancel();
  assert.equal(spy.getCue(), "none");
  await cancelPromise;

  // Unowned outgoing call (placed on another device) never plays dialing tone.
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-other",
      revision: 1,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ringing",
      ownedByThisClient: false,
    },
  });
  assert.equal(spy.getCue(), "none");

  // Ownership loss stops dialing tone.
  const dial3 = controller.dialDirect("carol", { callType: "voice" });
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-3",
      revision: 1,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ringing",
      ownedByThisClient: true,
    },
  });
  resolveDial({ callId: "call-3" });
  await dial3;
  assert.equal(spy.getCue(), "dialing");
  transport.emit({ type: "calls.availability", availability: { busy: true, ownedByThisClient: false } });
  assert.equal(spy.getCue(), "none");

  // Disconnect stops dialing tone.
  const dial4 = controller.dialDirect("dave", { callType: "voice" });
  assert.equal(spy.getCue(), "dialing");
  transport.triggerDisconnect("closed");
  assert.equal(spy.getCue(), "none");
  resolveDial({ callId: "call-4" });
  await dial4;

  controller.close();
});

test("Direct outgoing dialing tone stops on dialDirect RPC error, ending, ended, and uncertain states", async () => {
  const spy = makeSoundSpy();
  let failDial = true;
  const transport = makeFakeTransport({
    dialDirect: async () => {
      if (failDial) throw new NativeCallError("busy");
      return { callId: "call-err" };
    },
  });
  const controller = new CallController({ transport, ringtone: spy });
  controller.start();
  await Promise.resolve();
  await Promise.resolve();

  await controller.dialDirect("alice", { callType: "voice" });
  assert.equal(spy.getCue(), "none");

  failDial = false;
  await controller.dialDirect("alice", { callType: "voice" });
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-err",
      revision: 1,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ringing",
      ownedByThisClient: true,
    },
  });
  assert.equal(spy.getCue(), "dialing");

  transport.emit({
    type: "call.state",
    call: {
      callId: "call-err",
      revision: 2,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ending",
      ownedByThisClient: true,
    },
  });
  assert.equal(spy.getCue(), "none");

  transport.emit({
    type: "call.state",
    call: {
      callId: "call-err",
      revision: 3,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "uncertain",
      ownedByThisClient: true,
    },
  });
  assert.equal(spy.getCue(), "none");
  controller.close();
});

test("Conference outgoing call plays while invitees ring, stops on first remote join or all declined, and stays quiet on inviteMembers", async () => {
  const spy = makeSoundSpy();
  const transport = makeFakeTransport();
  const controller = new CallController({
    transport,
    ringtone: spy,
    getOwnUsername: () => "me_wxid",
  });
  controller.start();
  await Promise.resolve();
  await Promise.resolve();

  await controller.startConference("group@chatroom", ["alice", "bob"], { callType: "voice" });
  assert.equal(spy.getCue(), "dialing");

  // Room created with self joined and 2 remote invitees ringing -> stays playing.
  transport.emit({
    type: "call.state",
    call: {
      callId: "conf-1",
      revision: 1,
      kind: "conference",
      callType: "voice",
      direction: "outgoing",
      state: "connecting",
      ownedByThisClient: true,
      groupId: "group@chatroom",
      participants: [
        { participantId: "1", contactId: "me_wxid", membership: "joined", status: { code: 1, kind: "joined" } },
        { participantId: "2", contactId: "alice", membership: "invited", status: { code: 2, kind: "invited" } },
        { participantId: "3", contactId: "bob", membership: "invited", status: { code: 3, kind: "acknowledged" } },
      ],
    },
  });
  assert.equal(spy.getCue(), "dialing");
  assert.equal(spy.cueStarts.dialing, 1);

  // Alice rejects (daemon emits membership="unknown", code=7) while Bob is still ringing -> keeps playing.
  transport.emit({
    type: "participant.updated",
    callId: "conf-1",
    revision: 2,
    participant: { participantId: "2", contactId: "alice", membership: "unknown", status: { code: 7, kind: "rejected" } },
  });
  assert.equal(spy.getCue(), "dialing");

  // Bob joins -> stops immediately even before call.state(connected) arrives!
  transport.emit({
    type: "participant.updated",
    callId: "conf-1",
    revision: 3,
    participant: { participantId: "3", contactId: "bob", membership: "joined", status: { code: 1, kind: "joined" } },
  });
  assert.equal(spy.getCue(), "none");

  // Connected + mid-call inviteMembers -> never restarts dialing tone.
  transport.emit({
    type: "call.state",
    call: {
      callId: "conf-1",
      revision: 4,
      kind: "conference",
      callType: "voice",
      direction: "outgoing",
      state: "connected",
      ownedByThisClient: true,
      groupId: "group@chatroom",
      participants: [
        { participantId: "1", contactId: "me_wxid", membership: "joined", status: { code: 1, kind: "joined" } },
        { participantId: "3", contactId: "bob", membership: "joined", status: { code: 1, kind: "joined" } },
      ],
    },
  });
  await controller.inviteMembers(["carol"]);
  transport.emit({
    type: "participant.updated",
    callId: "conf-1",
    revision: 5,
    participant: { participantId: "4", contactId: "carol", membership: "invited", status: { code: 2, kind: "invited" } },
  });
  assert.equal(spy.getCue(), "none");
  assert.equal(spy.cueStarts.dialing, 1);

  // Even if Bob later leaves while Carol is still invited, tone must NEVER restart once connected.
  transport.emit({
    type: "participant.updated",
    callId: "conf-1",
    revision: 6,
    participant: { participantId: "3", contactId: "bob", membership: "left", status: { code: 4, kind: "left" } },
  });
  assert.equal(spy.getCue(), "none");
  assert.equal(spy.cueStarts.dialing, 1);

  // End conf-1, start conf-2 where EVERY remote invitee declines/times out -> stops even while connecting!
  transport.emit({
    type: "call.state",
    call: {
      callId: "conf-1",
      revision: 7,
      kind: "conference",
      callType: "voice",
      direction: "outgoing",
      state: "ended",
      ownedByThisClient: true,
    },
  });

  await controller.startConference("group@chatroom", ["alice", "bob"], { callType: "voice" });
  transport.emit({
    type: "call.state",
    call: {
      callId: "conf-2",
      revision: 1,
      kind: "conference",
      callType: "voice",
      direction: "outgoing",
      state: "connecting",
      ownedByThisClient: true,
      groupId: "group@chatroom",
      participants: [
        { participantId: "1", contactId: "me_wxid", membership: "joined", status: { code: 1, kind: "joined" } },
        { participantId: "2", contactId: "alice", membership: "invited", status: { code: 2, kind: "invited" } },
        { participantId: "3", contactId: "bob", membership: "invited", status: { code: 2, kind: "invited" } },
      ],
    },
  });
  assert.equal(spy.getCue(), "dialing");

  transport.emit({
    type: "participant.updated",
    callId: "conf-2",
    revision: 2,
    participant: { participantId: "2", contactId: "alice", membership: "unknown", status: { code: 6, kind: "busy" } },
  });
  assert.equal(spy.getCue(), "dialing");

  transport.emit({
    type: "participant.updated",
    callId: "conf-2",
    revision: 3,
    participant: { participantId: "3", contactId: "bob", membership: "unknown", status: { code: 8, kind: "no_response" } },
  });
  assert.equal(spy.getCue(), "none");

  controller.close();
});

test("joinConference never plays outgoing dialing tone even though daemon emits direction=outgoing dialing/connecting", async () => {
  const spy = makeSoundSpy();
  let resolveJoin;
  const transport = makeFakeTransport({
    joinConference: () =>
      new Promise((resolve) => {
        resolveJoin = resolve;
      }),
  });
  const controller = new CallController({
    transport,
    ringtone: spy,
    getOwnUsername: () => "me_wxid",
  });
  controller.start();
  await Promise.resolve();
  await Promise.resolve();

  const joinPromise = controller.joinConference({ invitationId: "inv-1", revision: 1, groupId: "group@chatroom", callerId: "alice" }, { cameraEnabled: false });
  assert.equal(spy.getCue(), "none");

  // Even when call.state arrives BEFORE joinConference resolves: stays completely silent.
  transport.emit({
    type: "call.state",
    call: {
      callId: "conf-join-1",
      revision: 1,
      kind: "conference",
      callType: "voice",
      direction: "outgoing",
      state: "dialing",
      ownedByThisClient: true,
      groupId: "group@chatroom",
    },
  });
  assert.equal(spy.getCue(), "none");
  resolveJoin({ callId: "conf-join-1" });
  await joinPromise;

  transport.emit({
    type: "call.state",
    call: {
      callId: "conf-join-1",
      revision: 2,
      kind: "conference",
      callType: "voice",
      direction: "outgoing",
      state: "connecting",
      ownedByThisClient: true,
      groupId: "group@chatroom",
      participants: [
        { participantId: "1", contactId: "alice", membership: "joined", status: { code: 1, kind: "joined" } },
        { participantId: "2", contactId: "bob", membership: "invited", status: { code: 2, kind: "invited" } },
      ],
    },
  });
  assert.equal(spy.getCue(), "none");
  assert.equal(spy.cueStarts.dialing, 0);
  controller.close();
});

test("Reconnect into a conference without local start history plays only when a remote invitee is confirmed waiting", async () => {
  // Case A: Reconnect into a room with empty roster (could be joinConference) -> silent.
  const spyA = makeSoundSpy();
  const transportA = makeFakeTransport({
    hello: {
      availability: { busy: true, ownedByThisClient: true },
      currentCall: {
        callId: "conf-reconn-empty",
        revision: 1,
        kind: "conference",
        callType: "voice",
        direction: "outgoing",
        state: "connecting",
        ownedByThisClient: true,
        groupId: "group@chatroom",
        participants: [],
      },
    },
  });
  const cA = new CallController({ transport: transportA, ringtone: spyA, getOwnUsername: () => "me_wxid" });
  cA.start();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(spyA.getCue(), "none");
  cA.close();

  // Case B: Reconnect into an originator room with self joined and remote invitee still invited -> plays dialing.
  const spyB = makeSoundSpy();
  const transportB = makeFakeTransport({
    hello: {
      availability: { busy: true, ownedByThisClient: true },
      currentCall: {
        callId: "conf-reconn-waiting",
        revision: 2,
        kind: "conference",
        callType: "voice",
        direction: "outgoing",
        state: "connecting",
        ownedByThisClient: true,
        groupId: "group@chatroom",
        participants: [
          { participantId: "1", contactId: "me_wxid", membership: "joined", status: { code: 1, kind: "joined" } },
          { participantId: "2", contactId: "alice", membership: "invited", status: { code: 2, kind: "invited" } },
        ],
      },
    },
  });
  const cB = new CallController({ transport: transportB, ringtone: spyB, getOwnUsername: () => "me_wxid" });
  cB.start();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(spyB.getCue(), "dialing");
  cB.close();

  // Case C: Reconnect where remote status is "undefined" or "unknown" (not confirmed waiting) -> silent.
  const spyC = makeSoundSpy();
  const transportC = makeFakeTransport({
    hello: {
      availability: { busy: true, ownedByThisClient: true },
      currentCall: {
        callId: "conf-reconn-unknown",
        revision: 2,
        kind: "conference",
        callType: "voice",
        direction: "outgoing",
        state: "connecting",
        ownedByThisClient: true,
        groupId: "group@chatroom",
        participants: [
          { participantId: "1", contactId: "me_wxid", membership: "joined", status: { code: 1, kind: "joined" } },
          { participantId: "2", contactId: "alice", membership: "unknown", status: { code: 0, kind: "undefined" } },
        ],
      },
    },
  });
  const cC = new CallController({ transport: transportC, ringtone: spyC, getOwnUsername: () => "me_wxid" });
  cC.start();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(spyC.getCue(), "none");
  cC.close();

  // Case D: Reconnect where a remote member has already joined -> silent.
  const spyD = makeSoundSpy();
  const transportD = makeFakeTransport({
    hello: {
      availability: { busy: true, ownedByThisClient: true },
      currentCall: {
        callId: "conf-reconn-joined",
        revision: 3,
        kind: "conference",
        callType: "voice",
        direction: "outgoing",
        state: "connecting",
        ownedByThisClient: true,
        groupId: "group@chatroom",
        participants: [
          { participantId: "1", contactId: "me_wxid", membership: "joined", status: { code: 1, kind: "joined" } },
          { participantId: "2", contactId: "alice", membership: "joined", status: { code: 1, kind: "joined" } },
          { participantId: "3", contactId: "bob", membership: "invited", status: { code: 2, kind: "invited" } },
        ],
      },
    },
  });
  const cD = new CallController({ transport: transportD, ringtone: spyD, getOwnUsername: () => "me_wxid" });
  cD.start();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(spyD.getCue(), "none");
  cD.close();
});

test("Late stale terminal events and unowned updates do not disrupt an active pending dial or conference join", async () => {
  const spy = makeSoundSpy();
  const transport = makeFakeTransport({
    dialDirect: async () => ({ callId: "call-fresh" }),
    joinConference: async () => ({ callId: "conf-joined" }),
  });
  const controller = new CallController({ transport, ringtone: spy, getOwnUsername: () => "me_wxid" });
  controller.start();
  await Promise.resolve();
  await Promise.resolve();

  // dialDirect resolves before call.state(call-fresh) arrives; late ended for call-old must NOT drop dialing tone.
  await controller.dialDirect("alice", { callType: "voice" });
  assert.equal(spy.getCue(), "dialing");
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-old",
      revision: 9,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ended",
      ownedByThisClient: true,
    },
  });
  assert.equal(spy.getCue(), "dialing");
  assert.equal(spy.cueStarts.dialing, 1);

  // Matching terminal event for call-fresh DOES stop dialing tone.
  transport.emit({
    type: "call.state",
    call: {
      callId: "call-fresh",
      revision: 2,
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "ended",
      ownedByThisClient: true,
    },
  });
  assert.equal(spy.getCue(), "none");

  // joinConference resolving BEFORE call.state arrives still suppresses dialing tone.
  await controller.joinConference({ invitationId: "inv-2", revision: 1, groupId: "group@chatroom", callerId: "alice" }, { cameraEnabled: false });
  transport.emit({
    type: "call.state",
    call: {
      callId: "conf-joined",
      revision: 1,
      kind: "conference",
      callType: "voice",
      direction: "outgoing",
      state: "dialing",
      ownedByThisClient: true,
      groupId: "group@chatroom",
    },
  });
  assert.equal(spy.getCue(), "none");
  assert.equal(spy.cueStarts.dialing, 1);
  controller.close();
});

test("Incoming ringtone and outgoing dialing tone never overlap and keep mute states independent", async () => {
  const spy = makeSoundSpy();
  const transport = makeFakeTransport();
  const controller = new CallController({ transport, ringtone: spy });
  controller.start();
  await Promise.resolve();
  await Promise.resolve();

  // Incoming offer plays "incoming" cue; muting ringtone mutes incoming only.
  transport.emit({
    type: "call.offered",
    offer: { callId: "in-1", revision: 1, callerId: "alice", callType: "voice" },
  });
  assert.equal(spy.getCue(), "incoming");
  assert.equal(spy.isMuted(), false);
  controller.setRingtoneMuted(true);
  assert.equal(spy.getCue(), "incoming");
  assert.equal(spy.isMuted(), true);

  // Answering stops incoming and never starts dialing.
  await controller.answerOffer();
  assert.equal(spy.getCue(), "none");
  transport.emit({
    type: "call.state",
    call: {
      callId: "in-1",
      revision: 2,
      kind: "direct",
      callType: "voice",
      direction: "incoming",
      state: "connecting",
      ownedByThisClient: true,
    },
  });
  assert.equal(spy.getCue(), "none");
  assert.equal(spy.cueStarts.dialing, 0);

  // Roster helper sanity checks for named CallParticipantStatusKind variants.
  assert.equal(isParticipantJoined({ membership: "joined" }), true);
  assert.equal(isParticipantJoined({ membership: "invited", status: { code: 1, kind: "joined" } }), true);
  assert.equal(isParticipantTerminalNonJoined({ membership: "unknown", status: { code: 7, kind: "rejected" } }), true);
  assert.equal(isParticipantTerminalNonJoined({ membership: "unknown", status: { code: 8, kind: "no_response" } }), true);
  assert.equal(isParticipantTerminalNonJoined({ membership: "left", status: { code: 0, kind: "undefined" } }), true);
  assert.equal(isParticipantTerminalNonJoined({ membership: "invited", status: { code: 3, kind: "acknowledged" } }), false);
  assert.equal(isParticipantWaiting({ membership: "invited", status: { code: 2, kind: "invited" } }), true);
  assert.equal(isParticipantWaiting({ membership: "invited", status: { code: 3, kind: "acknowledged" } }), true);
  assert.equal(isParticipantWaiting({ membership: "unknown", status: { code: 0, kind: "undefined" } }), false);
  assert.equal(isParticipantWaiting({ membership: "unknown", status: { code: 99, kind: "unknown" } }), false);
  assert.deepEqual(
    inspectConferenceRoster(
      [
        { participantId: "1", contactId: "self", membership: "joined" },
        { participantId: "2", contactId: "peer", membership: "invited", status: { code: 2, kind: "invited" } },
      ],
      undefined,
    ),
    { hasRemoteJoined: false, allRemotesTerminal: false, hasWaitingRemote: true },
  );

  controller.close();
});
