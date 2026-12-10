import test from "node:test";
import assert from "node:assert/strict";
import { NativeCallError } from "@agent-wechat/shared";
import { CallController } from "../src/calls/call-controller.ts";
import { DesktopCallTransport, decodeBase64Bytes, decodeBinaryCallVideoFrame } from "../src/calls/desktop-transport.ts";

class FakeChannel {
  onmessage = () => {};
}

const HELLO = {
  type: "hello",
  protocolVersion: 3,
  clientId: "desktop-1",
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

test("DesktopCallTransport bridges Tauri IPC commands, channels, base64 JPEG frames, and fullscreen ownership", async () => {
  const calls = [];
  let activeChannel = null;
  let previewChannel = null;

  const invoke = async (cmd, args = {}) => {
    calls.push({ cmd, args });
    if (cmd === "call_connect") {
      activeChannel = args.channel;
      return { sessionId: 7, hello: HELLO };
    }
    if (cmd === "call_dial") return { callId: "call-99" };
    if (cmd === "call_preview_start") {
      previewChannel = args.channel;
      return 11;
    }
    if (cmd === "call_devices") {
      return {
        audioInputs: [{ id: "mic-1", label: "USB Mic", kind: "audioinput", isDefault: true }],
        audioOutputs: [{ id: "spk-1", label: "Headset", kind: "audiooutput", isDefault: true }],
        videoInputs: [{ id: "0", label: "FaceTime HD", kind: "videoinput", isDefault: true }],
        permissionState: "granted",
        supportsOutputSelection: true,
      };
    }
    if (cmd === "call_set_fullscreen") {
      return Boolean(args.enabled);
    }
    return null;
  };

  const client = {
    async callSnapshot(account) {
      assert.equal(account, "acct-1");
      return {
        capabilities: HELLO.capabilities,
        availability: HELLO.availability,
        currentOffer: null,
        currentPendingOffer: null,
        currentCall: null,
        audioFormat: HELLO.audioFormat,
        conferenceInvitations: [],
      };
    },
  };

  const transport = new DesktopCallTransport("conn-1", "acct-1", client, {
    invoke,
    createCallChannel: () => new FakeChannel(),
    createVideoChannel: () => new FakeChannel(),
    createPreviewChannel: () => new FakeChannel(),
    createPreviewVideoChannel: () => new FakeChannel(),
  });

  const received = {
    events: [],
    tracks: [],
    remoteFrames: [],
    localJpegs: [],
    cleared: [],
    levels: [],
    errors: [],
    osAlerts: [],
    disconnected: [],
  };

  const hello = await transport.connect({
    onEvent: (e) => received.events.push(e),
    onDisconnected: (code) => received.disconnected.push(code),
    onTracksSynced: (tracks) => received.tracks.push(tracks),
    onLocalStream: () => {},
    onLocalJpeg: (bytes) => received.localJpegs.push(bytes),
    onRemoteFrame: (frame) => received.remoteFrames.push(frame),
    onTrackCleared: (id) => received.cleared.push(id),
    onLevels: (levels) => received.levels.push(levels),
    onMediaError: (code, msg) => received.errors.push({ code, msg }),
    onOsCallAlert: (callId, mode) => received.osAlerts.push({ callId, mode }),
  });
  assert.equal(hello.clientId, "desktop-1");

  // Push IPC packets through the fake channel.
  const sampleJpeg = Buffer.from([0xff, 0xd8, 0xff, 0xd9]).toString("base64");
  activeChannel.onmessage({
    type: "remoteFrame",
    trackId: 65538,
    participantId: "peer-1",
    rotationDegrees: 90,
    jpeg: sampleJpeg,
  });
  activeChannel.onmessage({ type: "localJpeg", jpeg: sampleJpeg });
  activeChannel.onmessage({
    type: "levels",
    micLevel: 0.4,
    speakerLevel: 0.2,
    trackLevels: { 2: 0.6 },
  });
  activeChannel.onmessage({ type: "trackCleared", trackId: 65538 });
  activeChannel.onmessage({ type: "osCallAlert", callId: "offer-9", mode: "pending" });
  activeChannel.onmessage({ type: "osCallAlert", callId: "offer-9", mode: "os" });
  activeChannel.onmessage({ type: "osCallAlert", callId: null, mode: "silent" });
  activeChannel.onmessage({ type: "osCallAlert", callId: null, mode: "app" });

  assert.equal(received.remoteFrames.length, 1);
  assert.equal(received.remoteFrames[0].rotationDegrees, 90);
  assert.deepEqual([...received.remoteFrames[0].jpegBytes], [0xff, 0xd8, 0xff, 0xd9]);
  assert.deepEqual([...received.localJpegs[0]], [0xff, 0xd8, 0xff, 0xd9]);
  assert.equal(received.levels[0].micLevel, 0.4);
  assert.deepEqual(received.cleared, [65538]);
  assert.deepEqual(received.osAlerts, [
    { callId: "offer-9", mode: "pending" },
    { callId: "offer-9", mode: "os" },
    { callId: null, mode: "silent" },
    { callId: null, mode: "app" },
  ]);

  // Exiting fullscreen when we never entered it is a no-op (never clobbers user window state).
  assert.equal(await transport.setFullscreen(false), false);
  assert.equal(calls.filter((c) => c.cmd === "call_set_fullscreen").length, 0);

  // Entering fullscreen tracks ownership and stopMedia exits it cleanly.
  assert.equal(await transport.setFullscreen(true), true);
  transport.stopMedia();
  assert.equal(calls.filter((c) => c.cmd === "call_set_fullscreen" && c.args.enabled === false).length, 1);

  // Preview streams decoded JPEG frames and stops only its own generation.
  const preview = await transport.startLocalPreview("0");
  const previewFrames = [];
  const unsub = preview.subscribeJpeg((bytes) => previewFrames.push(bytes));
  previewChannel.onmessage({ type: "frame", jpeg: sampleJpeg });
  assert.equal(previewFrames.length, 1);
  unsub();
  preview.stop();
  assert.ok(calls.some((c) => c.cmd === "call_preview_stop" && c.args.generation === 11));

  const dial = await transport.dialDirect("req-1", "alice", { callType: "video" });
  assert.equal(dial.callId, "call-99");
  transport.disconnect();
  assert.ok(calls.some((c) => c.cmd === "call_disconnect" && c.args.connectionId === "conn-1" && c.args.accountId === "acct-1" && c.args.sessionId === 7));
});

test("DesktopCallTransport maps forbidden and outcome_unknown errors into NativeCallError", async () => {
  const client = {
    async callSnapshot() {
      throw new Error("unused");
    },
  };
  const forbiddenTransport = new DesktopCallTransport("conn-1", "acct-1", client, {
    invoke: async () => {
      throw "forbidden";
    },
    createCallChannel: () => new FakeChannel(),
    createVideoChannel: () => new FakeChannel(),
  });
  await assert.rejects(
    () =>
      forbiddenTransport.connect({
        onEvent: () => {},
        onDisconnected: () => {},
        onTracksSynced: () => {},
        onLocalStream: () => {},
        onLocalJpeg: () => {},
        onRemoteFrame: () => {},
        onTrackCleared: () => {},
        onLevels: () => {},
        onMediaError: () => {},
      }),
    (err) => err instanceof NativeCallError && err.code === "forbidden",
  );

  const unknownTransport = new DesktopCallTransport("conn-1", "acct-1", client, {
    invoke: async () => {
      throw "outcome_unknown";
    },
    createCallChannel: () => new FakeChannel(),
    createVideoChannel: () => new FakeChannel(),
  });
  await assert.rejects(
    () => unknownTransport.dialDirect("req-1", "alice", { callType: "voice" }),
    (err) => err instanceof NativeCallError && err.outcomeUnknown === true,
  );
  assert.deepEqual([...decodeBase64Bytes(Buffer.from("hi").toString("base64"))], [104, 105]);
});

test("DesktopCallTransport scopes preview stop by generation so a stale start cannot kill a newer preview", async () => {
  let nextGen = 0;
  let activeGen = 0;
  const stops = [];
  let resolveA;

  const invoke = async (cmd, args = {}) => {
    if (cmd === "call_preview_start") {
      const gen = ++nextGen;
      activeGen = gen;
      if (gen === 1) {
        return await new Promise((resolve) => {
          resolveA = () => resolve(gen);
        });
      }
      return gen;
    }
    if (cmd === "call_preview_stop") {
      stops.push(args.generation);
      if (args.generation === activeGen) {
        activeGen = 0;
      }
      return null;
    }
    return null;
  };

  const client = {
    async callSnapshot() {
      throw new Error("unused");
    },
  };
  const transport = new DesktopCallTransport("conn-1", "acct-1", client, {
    invoke,
    createPreviewChannel: () => new FakeChannel(),
    createPreviewVideoChannel: () => new FakeChannel(),
  });

  // Start preview A (still booting), then switch camera to start preview B.
  const startA = transport.startLocalPreview("cam-a");
  const surfaceB = await transport.startLocalPreview("cam-b");
  assert.equal(activeGen, 2);

  // Preview A resolves late and its cancelled cleanup calls stop(); B must remain active.
  resolveA();
  const surfaceA = await startA;
  surfaceA.stop();
  assert.deepEqual(stops, [1]);
  assert.equal(activeGen, 2, "stale preview A stop must not tear down preview B");

  // Stopping B tears down generation 2.
  surfaceB.stop();
  assert.deepEqual(stops, [1, 2]);
  assert.equal(activeGen, 0);
});

test("CallController suppresses Web Audio ringtone on Desktop only while Rust confirms a sounding OS alert", async () => {
  let playing = false;
  let cue = "none";
  let muted = false;
  let ringStarts = 0;
  let ringStops = 0;
  let callbacks = null;

  const fakeRingtone = {
    getCue: () => cue,
    isPlaying: () => playing,
    isMuted: () => muted,
    isAutoplayBlocked: () => false,
    setCue(nextCue, nextMuted) {
      if (nextCue !== cue) {
        if (nextCue === "none") ringStops += 1;
        else ringStarts += 1;
      }
      cue = nextCue;
      playing = nextCue !== "none";
      muted = nextMuted;
    },
    start() {
      this.setCue("incoming", muted);
    },
    stop() {
      this.setCue("none", muted);
    },
    setMuted(v) {
      muted = v;
    },
    dispose() {
      cue = "none";
      playing = false;
    },
  };

  const fakeTransport = {
    kind: "desktop",
    async probe() {
      return {
        capabilities: HELLO.capabilities,
        availability: HELLO.availability,
        currentOffer: null,
        currentPendingOffer: null,
        currentCall: null,
        audioFormat: HELLO.audioFormat,
        conferenceInvitations: [],
      };
    },
    async connect(cb) {
      callbacks = cb;
      return HELLO;
    },
    disconnect() {},
    async listDevices() {
      return {
        audioInputs: [],
        audioOutputs: [],
        videoInputs: [],
        permissionState: "granted",
        supportsOutputSelection: true,
      };
    },
    async startLocalPreview() {
      return { stop() {} };
    },
    async dialDirect() {
      return { callId: "c1" };
    },
    async startConference() {
      return { callId: "c1" };
    },
    async joinConference() {
      return { callId: "c1" };
    },
    async answer() {},
    async attachConnectedMedia() {},
    async reject() {},
    async invite() {},
    async setMute() {},
    async setCamera() {},
    setSpeakerMuted() {},
    async switchDevices() {},
    async end() {},
    stopLocalMedia() {},
    stopMedia() {},
  };

  const controller = new CallController({
    transport: fakeTransport,
    ringtone: fakeRingtone,
  });
  controller.start();
  await new Promise((resolve) => setTimeout(resolve, 10));

  // Case 1: Offer arrives with no confirmed sounding OS alert (window focused, or unfocused
  // with desktop notifications/sound disabled) -> in-app ringtone rings and never goes silent
  // if the user switches away without an OS alert.
  callbacks.onEvent({
    type: "call.offered",
    offer: {
      callId: "offer-1",
      revision: 1,
      kind: "direct",
      callType: "voice",
      callerId: "alice",
    },
  });
  assert.equal(playing, true);
  assert.equal(ringStarts, 1);

  // Case 2: Rust confirms a sounding OS alert for a DIFFERENT callId -> must not silence offer-1.
  callbacks.onOsCallAlert("offer-other");
  assert.equal(playing, true);

  // Case 3: Rust confirms a sounding OS alert for offer-1 -> suppresses in-app Web Audio ringtone.
  callbacks.onOsCallAlert("offer-1");
  assert.equal(playing, false);
  assert.equal(ringStops, 1);

  // Offer revision bump for the same call stays suppressed while the OS alert is still ringing.
  callbacks.onEvent({
    type: "call.offered",
    offer: {
      callId: "offer-1",
      revision: 2,
      kind: "direct",
      callType: "voice",
      callerId: "alice",
    },
  });
  assert.equal(playing, false);

  // Case 4: User focuses the Desktop window and Rust clears the OS alert -> in-app ringtone resumes.
  callbacks.onOsCallAlert(null, "app");
  assert.equal(playing, true);
  assert.equal(ringStarts, 2);

  // Case 5: Unfocused incoming offer preceded by "pending" never starts WebAudio at T=0 ms,
  // stays silent while "os" owns audio, and falls back immediately when "app" is delivered.
  callbacks.onEvent({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
  assert.equal(playing, false);
  const startsBeforePending = ringStarts;
  callbacks.onOsCallAlert("offer-2", "pending");
  callbacks.onEvent({
    type: "call.offered",
    offer: {
      callId: "offer-2",
      revision: 1,
      kind: "direct",
      callType: "voice",
      callerId: "bob",
    },
  });
  assert.equal(playing, false);
  assert.equal(ringStarts, startsBeforePending, "pending OS alert must prevent T=0 WebAudio double-ring");
  callbacks.onOsCallAlert("offer-2", "os");
  assert.equal(playing, false);
  assert.equal(ringStarts, startsBeforePending);
  callbacks.onOsCallAlert(null, "app");
  assert.equal(playing, true);
  assert.equal(ringStarts, startsBeforePending + 1);

  // Case 6: Notification sound toggle off while unfocused ("silent") silences background WebAudio,
  // and focusing the window ("app") resumes in-app ringing.
  callbacks.onOsCallAlert(null, "silent");
  assert.equal(playing, false);
  callbacks.onOsCallAlert(null, "app");
  assert.equal(playing, true);
  assert.equal(ringStarts, startsBeforePending + 2);

  // Case 7: Background "silent" OS alert policy only suppresses incoming ringtones,
  // never an outgoing dialing tone started by the user.
  callbacks.onEvent({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
  callbacks.onOsCallAlert(null, "silent");
  assert.equal(playing, false);
  const dialPromise = controller.dialDirect("alice", { callType: "voice" });
  assert.equal(cue, "dialing");
  assert.equal(playing, true);
  await dialPromise;
  callbacks.onEvent({
    type: "call.state",
    call: {
      callId: "c1",
      kind: "direct",
      callType: "voice",
      direction: "outgoing",
      state: "dialing",
      ownedByThisClient: true,
      participants: [],
    },
  });
  assert.equal(cue, "dialing");
  assert.equal(playing, true);

  controller.close();
});

test("DesktopCallTransport coalesces video frame acks per animation frame and cancels on stopMedia", async () => {
  const invoked = [];
  let activeChannel = null;
  let nextRafId = 1;
  const rafQueue = new Map();
  const prevRaf = globalThis.requestAnimationFrame;
  const prevCancelRaf = globalThis.cancelAnimationFrame;
  globalThis.requestAnimationFrame = (cb) => {
    const id = nextRafId++;
    rafQueue.set(id, cb);
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => {
    rafQueue.delete(id);
  };

  try {
    const transport = new DesktopCallTransport(
      "conn-ack",
      "acct-ack",
      {
        async callSnapshot() {
          return {};
        },
      },
      {
        invoke: async (cmd, args = {}) => {
          invoked.push({ cmd, args });
          if (cmd === "call_connect") {
            activeChannel = args.channel;
            return { sessionId: 1, hello: HELLO };
          }
          return null;
        },
        createCallChannel: () => new FakeChannel(),
        createVideoChannel: () => new FakeChannel(),
        createPreviewChannel: () => new FakeChannel(),
        createPreviewVideoChannel: () => new FakeChannel(),
      },
    );

    await transport.connect({
      onEvent: () => {},
      onDisconnected: () => {},
      onTracksSynced: () => {},
      onLocalStream: () => {},
      onLocalJpeg: () => {},
      onRemoteFrame: () => {},
      onTrackCleared: () => {},
      onLevels: () => {},
      onMediaError: () => {},
    });

    const sampleJpeg = Buffer.from([0xff, 0xd8, 0xff, 0xd9]).toString("base64");
    activeChannel.onmessage({
      type: "remoteFrame",
      trackId: 65538,
      participantId: "peer-1",
      rotationDegrees: 0,
      jpeg: sampleJpeg,
    });
    activeChannel.onmessage({
      type: "remoteFrame",
      trackId: 65539,
      participantId: "peer-2",
      rotationDegrees: 0,
      jpeg: sampleJpeg,
    });
    activeChannel.onmessage({ type: "localJpeg", jpeg: sampleJpeg });

    assert.equal(rafQueue.size, 1, "multiple video packets in one paint frame schedule a single rAF ack");
    assert.equal(invoked.filter((c) => c.cmd === "call_video_ack").length, 0);

    for (const [id, cb] of [...rafQueue.entries()]) {
      rafQueue.delete(id);
      cb(16);
    }
    const acks = invoked.filter((c) => c.cmd === "call_video_ack");
    assert.equal(acks.length, 1);
    assert.deepEqual(acks[0].args, { connectionId: "conn-ack", accountId: "acct-ack" });

    // A pending ack scheduled right before stopMedia must be cancelled.
    activeChannel.onmessage({ type: "localJpeg", jpeg: sampleJpeg });
    assert.equal(rafQueue.size, 1);
    transport.stopMedia();
    assert.equal(rafQueue.size, 0);
    assert.equal(invoked.filter((c) => c.cmd === "call_video_ack").length, 1);

    // Without requestAnimationFrame (microtask fallback), stopMedia also cancels the pending ack.
    globalThis.requestAnimationFrame = undefined;
    globalThis.cancelAnimationFrame = undefined;
    await transport.attachConnectedMedia("call-2", "video", false, true, {}, false);
    activeChannel.onmessage({ type: "localJpeg", jpeg: sampleJpeg });
    transport.stopMedia();
    await Promise.resolve();
    assert.equal(invoked.filter((c) => c.cmd === "call_video_ack").length, 1);
  } finally {
    globalThis.requestAnimationFrame = prevRaf;
    globalThis.cancelAnimationFrame = prevCancelRaf;
  }
});

test("decodeBinaryCallVideoFrame reads offset views and rejects malformed headers", () => {
  // The participant is three UTF-8 bytes, not one JS character.
  const packet = [1, 3, 0x78, 0x56, 0x34, 0x12, 3, 0, 0xe6, 0x9d, 0x8e, 0xff, 0xd8];
  const offset = Uint8Array.of(99, ...packet, 99).subarray(1, -1);
  const expected = {
    type: "remoteFrame",
    frame: {
      trackId: 0x12345678,
      participantId: "李",
      rotationDegrees: 270,
      jpegBytes: Uint8Array.of(0xff, 0xd8),
    },
  };
  for (const input of [packet, offset, Uint8Array.from(packet).buffer]) {
    assert.deepEqual(decodeBinaryCallVideoFrame(input), expected);
  }
  const decoded = decodeBinaryCallVideoFrame(offset);
  assert.equal(decoded.frame.jpegBytes.buffer, offset.buffer);
  assert.equal(decoded.frame.jpegBytes.byteOffset, offset.byteOffset + 11);

  const local = Uint8Array.of(2, 0xff, 0xd8);
  assert.equal(decodeBinaryCallVideoFrame(local).jpegBytes.buffer, local.buffer);
  for (const malformed of [
    [],
    [2],
    [3, 0],
    packet.slice(0, 7),
    packet.slice(0, 11),
    [1, 4, ...packet.slice(2)],
    [...packet.slice(0, 6), 255, 255, ...packet.slice(8)],
    [...packet.slice(0, 8), 0xff, ...packet.slice(9)],
  ]) {
    assert.equal(decodeBinaryCallVideoFrame(malformed), undefined);
  }
});

test("DesktopCallTransport delivers binary call and preview JPEGs with ack and visibility flow control", async () => {
  let callArgs;
  let previewArgs;
  const invokes = [];
  const docListeners = new Map();
  const prevDocument = globalThis.document;
  globalThis.document = {
    hidden: false,
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, new Set());
      docListeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      docListeners.get(type)?.delete(fn);
    },
  };

  try {
    const transport = new DesktopCallTransport(
      "conn-raw",
      "acct-raw",
      {},
      {
        invoke: async (cmd, args) => {
          invokes.push({ cmd, args });
          if (cmd === "call_connect") {
            callArgs = args;
            return { sessionId: 7, hello: HELLO };
          }
          if (cmd === "call_preview_start") {
            previewArgs = args;
            return 8;
          }
          return null;
        },
        createCallChannel: () => new FakeChannel(),
        createVideoChannel: () => new FakeChannel(),
        createPreviewChannel: () => new FakeChannel(),
        createPreviewVideoChannel: () => new FakeChannel(),
      },
    );
    const remote = [];
    const local = [];
    await transport.connect({
      onEvent: () => {},
      onDisconnected: () => {},
      onTracksSynced: () => {},
      onLocalStream: () => {},
      onRemoteFrame: (frame) => remote.push(frame),
      onLocalJpeg: (jpeg) => local.push(jpeg),
      onTrackCleared: () => {},
      onLevels: () => {},
      onMediaError: () => {},
    });
    assert.equal(callArgs.videoVisible, true);

    const jpeg = Uint8Array.of(0xff, 0xd8, 0xff, 0xd9);
    const remotePacket = [1, 2, 4, 3, 2, 1, 0, 0, ...jpeg];
    const localPacket = Uint8Array.of(2, ...jpeg).buffer;
    callArgs.videoChannel.onmessage(remotePacket);
    callArgs.videoChannel.onmessage(localPacket);
    await Promise.resolve();
    assert.deepEqual(remote, [{ trackId: 0x01020304, rotationDegrees: 180, jpegBytes: jpeg }]);
    assert.deepEqual(local, [jpeg]);
    assert.equal(local[0].buffer, localPacket);
    assert.equal(invokes.filter(({ cmd }) => cmd === "call_video_ack").length, 1);

    // Visibility changes forward to Rust.
    globalThis.document.hidden = true;
    for (const fn of docListeners.get("visibilitychange") ?? []) fn();
    globalThis.document.hidden = false;
    for (const fn of docListeners.get("visibilitychange") ?? []) fn();
    assert.deepEqual(
      invokes.filter(({ cmd }) => cmd === "call_set_video_visible").map(({ args }) => args.visible),
      [false, true],
    );

    // Out-of-order frames for a cleared track are dropped (but still acked!) until track.added or tracksSynced re-enables it.
    const acksBeforeCleared = invokes.filter(({ cmd }) => cmd === "call_video_ack").length;
    callArgs.channel.onmessage({ type: "trackCleared", trackId: 0x01020304 });
    callArgs.videoChannel.onmessage(remotePacket);
    await Promise.resolve();
    assert.equal(remote.length, 1, "discard frames queued before track removal");
    assert.equal(
      invokes.filter(({ cmd }) => cmd === "call_video_ack").length,
      acksBeforeCleared + 1,
      "cleared-track frames still schedule call_video_ack so sibling tracks never stall",
    );
    callArgs.channel.onmessage({
      type: "event",
      event: {
        type: "track.added",
        callId: "call-1",
        track: { id: 0x01020304, media: "video", direction: "receive", active: true },
      },
    });
    callArgs.videoChannel.onmessage(remotePacket);
    await Promise.resolve();
    assert.equal(remote.length, 2, "resume delivery when track ID is re-added via track.added");

    callArgs.channel.onmessage({ type: "trackCleared", trackId: 0x01020304 });
    callArgs.videoChannel.onmessage(remotePacket);
    assert.equal(remote.length, 2);
    callArgs.channel.onmessage({
      type: "tracksSynced",
      tracks: [{ id: 0x01020304, media: "video", direction: "receive", active: true }],
    });
    callArgs.videoChannel.onmessage(remotePacket);
    assert.equal(remote.length, 3, "resume delivery when track ID is re-synced");

    transport.stopMedia();
    callArgs.videoChannel.onmessage(localPacket);
    assert.equal(local.length, 1, "discard frames after stopMedia");
    transport.disconnect();
    assert.equal(docListeners.get("visibilitychange")?.size ?? 0, 0);
    callArgs.videoChannel.onmessage(remotePacket);
    assert.equal(remote.length, 3, "discard frames after disconnect");

    // Local preview binary frames, acks, and visibility flow control.
    const preview = await transport.startLocalPreview("0");
    assert.equal(previewArgs.visible, true);
    const previews = [];
    preview.subscribeJpeg((frame) => previews.push(frame));
    previewArgs.videoChannel.onmessage(jpeg.buffer);
    previewArgs.videoChannel.onmessage(jpeg);
    previewArgs.videoChannel.onmessage([...jpeg]);
    await Promise.resolve();
    assert.deepEqual(previews, [jpeg, jpeg, jpeg]);
    assert.equal(previews[0].buffer, jpeg.buffer);
    assert.equal(previews[1], jpeg);
    assert.equal(
      invokes.filter(({ cmd, args }) => cmd === "call_preview_ack" && args.generation === 8).length,
      1,
      "multiple preview frames in one tick coalesce to one preview ack",
    );

    globalThis.document.hidden = true;
    for (const fn of docListeners.get("visibilitychange") ?? []) fn();
    assert.deepEqual(
      invokes.filter(({ cmd }) => cmd === "call_preview_set_visible").map(({ args }) => [args.generation, args.visible]),
      [[8, false]],
    );

    previewArgs.channel.onmessage({ type: "ended" });
    previewArgs.videoChannel.onmessage(jpeg);
    assert.equal(previews.length, 3);
    assert.equal(docListeners.get("visibilitychange")?.size ?? 0, 0);
  } finally {
    globalThis.document = prevDocument;
  }
});

test("DesktopCallTransport scopes attach IPC failures by attach generation across re-attaches and stopMedia", async () => {
  const rejectors = [];
  const transport = new DesktopCallTransport(
    "conn-1",
    "acct-1",
    {},
    {
      invoke: async (cmd) => {
        if (cmd === "call_connect") return { sessionId: 7, hello: HELLO };
        if (cmd === "call_attach_media") {
          return new Promise((_, reject) => {
            rejectors.push(reject);
          });
        }
        return null;
      },
      createCallChannel: () => new FakeChannel(),
      createVideoChannel: () => new FakeChannel(),
    },
  );
  const errors = [];
  const callbacks = {
    onEvent: () => {},
    onDisconnected: () => {},
    onTracksSynced: () => {},
    onLocalStream: () => {},
    onLocalJpeg: () => {},
    onRemoteFrame: () => {},
    onTrackCleared: () => {},
    onLevels: () => {},
    onMediaError: (code) => errors.push(code),
  };
  await transport.connect(callbacks);
  const attach = (callId) => transport.attachConnectedMedia(callId, "video", false, true, {}, false);

  // Active attach rejection is reported.
  const active = attach("call-1");
  rejectors.shift()("closed");
  await active;
  assert.deepEqual(errors, ["closed"]);

  // A superseded attach rejecting after a newer attach starts must be ignored.
  const superseded = attach("call-2");
  const current = attach("call-3");
  rejectors.shift()("stale_error");
  await superseded;
  assert.deepEqual(errors, ["closed"], "stale attach rejection must not emit mediaError");
  rejectors.shift()("current_error");
  await current;
  assert.deepEqual(errors, ["closed", "current_error"]);

  // Rejection after stopMedia is ignored.
  const stopped = attach("call-4");
  transport.stopMedia();
  rejectors.shift()("after_stop");
  await stopped;
  assert.deepEqual(errors, ["closed", "current_error"]);

  // Rejection from an older session after reconnect is ignored.
  const replaced = attach("call-5");
  await transport.connect(callbacks);
  rejectors.shift()("old_session");
  await replaced;
  assert.deepEqual(errors, ["closed", "current_error"]);
  transport.disconnect();
});

test("DesktopCallTransport syncs visibility flips during connect/preview boot and handles deferred/cancelled preview rAF acks", async () => {
  const invokes = [];
  let resolveConnect;
  let resolvePreview;
  let previewArgs;
  const docListeners = new Map();
  let nextRafId = 1;
  const rafQueue = new Map();
  const prevDocument = globalThis.document;
  const prevRaf = globalThis.requestAnimationFrame;
  const prevCancelRaf = globalThis.cancelAnimationFrame;

  globalThis.document = {
    hidden: true,
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, new Set());
      docListeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      docListeners.get(type)?.delete(fn);
    },
  };
  globalThis.requestAnimationFrame = (cb) => {
    const id = nextRafId++;
    rafQueue.set(id, cb);
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => {
    rafQueue.delete(id);
  };

  try {
    const transport = new DesktopCallTransport(
      "conn-vis",
      "acct-vis",
      {},
      {
        invoke: async (cmd, args = {}) => {
          invokes.push({ cmd, args });
          if (cmd === "call_connect") {
            return new Promise((resolve) => {
              resolveConnect = () => resolve({ sessionId: 3, hello: HELLO });
            });
          }
          if (cmd === "call_preview_start") {
            previewArgs = args;
            return new Promise((resolve) => {
              resolvePreview = () => resolve(12);
            });
          }
          return null;
        },
        createCallChannel: () => new FakeChannel(),
        createVideoChannel: () => new FakeChannel(),
        createPreviewChannel: () => new FakeChannel(),
        createPreviewVideoChannel: () => new FakeChannel(),
      },
    );

    // Document starts hidden during connect, then becomes visible before call_connect resolves.
    const connectPromise = transport.connect({
      onEvent: () => {},
      onDisconnected: () => {},
      onTracksSynced: () => {},
      onLocalStream: () => {},
      onLocalJpeg: () => {},
      onRemoteFrame: () => {},
      onTrackCleared: () => {},
      onLevels: () => {},
      onMediaError: () => {},
    });
    assert.equal(invokes.find((c) => c.cmd === "call_connect")?.args.videoVisible, false);
    globalThis.document.hidden = false;
    resolveConnect();
    await connectPromise;
    assert.deepEqual(
      invokes.filter((c) => c.cmd === "call_set_video_visible").map((c) => [c.args.visible, c.args.seq]),
      [[true, 1]],
      "visibility flip while call_connect was in flight must immediately sync to Rust with seq=1",
    );
    globalThis.document.hidden = true;
    for (const fn of docListeners.get("visibilitychange") ?? []) fn();
    globalThis.document.hidden = false;
    for (const fn of docListeners.get("visibilitychange") ?? []) fn();
    assert.deepEqual(
      invokes.filter((c) => c.cmd === "call_set_video_visible").map((c) => [c.args.visible, c.args.seq]),
      [
        [true, 1],
        [false, 2],
        [true, 3],
      ],
      "visibility updates must carry strictly increasing sequence numbers",
    );
    transport.disconnect();

    // Document starts hidden during startLocalPreview, early frame arrives before generation resolves,
    // and document becomes visible before call_preview_start resolves.
    globalThis.document.hidden = true;
    const previewPromise = transport.startLocalPreview("0");
    assert.equal(previewArgs.visible, false);
    const jpeg = Uint8Array.of(0xff, 0xd8, 0xff, 0xd9);
    previewArgs.videoChannel.onmessage(jpeg);
    assert.equal(rafQueue.size, 0, "ack must defer until preview generation resolves");

    globalThis.document.hidden = false;
    resolvePreview();
    const preview = await previewPromise;
    assert.equal(rafQueue.size, 1, "deferred first preview ack schedules once generation resolves");
    assert.deepEqual(
      invokes.filter((c) => c.cmd === "call_preview_set_visible").map((c) => [c.args.generation, c.args.visible, c.args.seq]),
      [[12, true, 1]],
      "visibility flip while call_preview_start was in flight must sync to Rust with seq=1",
    );

    // Flushing rAF sends one call_preview_ack for generation 12.
    for (const [id, cb] of [...rafQueue.entries()]) {
      rafQueue.delete(id);
      cb(16);
    }
    assert.equal(invokes.filter((c) => c.cmd === "call_preview_ack" && c.args.generation === 12).length, 1);

    // Pending preview rAF ack is cancelled on hide and on preview.stop().
    previewArgs.videoChannel.onmessage(jpeg);
    assert.equal(rafQueue.size, 1);
    globalThis.document.hidden = true;
    for (const fn of docListeners.get("visibilitychange") ?? []) fn();
    assert.equal(rafQueue.size, 0, "hiding window must cancel pending preview rAF ack");

    globalThis.document.hidden = false;
    for (const fn of docListeners.get("visibilitychange") ?? []) fn();
    assert.deepEqual(
      invokes.filter((c) => c.cmd === "call_preview_set_visible").map((c) => [c.args.generation, c.args.visible, c.args.seq]),
      [
        [12, true, 1],
        [12, false, 2],
        [12, true, 3],
      ],
      "preview visibility updates must carry strictly increasing sequence numbers",
    );
    previewArgs.videoChannel.onmessage(jpeg);
    assert.equal(rafQueue.size, 1);
    preview.stop();
    assert.equal(rafQueue.size, 0, "preview.stop() must cancel pending preview rAF ack");
    assert.equal(invokes.filter((c) => c.cmd === "call_preview_ack").length, 1);
  } finally {
    globalThis.document = prevDocument;
    globalThis.requestAnimationFrame = prevRaf;
    globalThis.cancelAnimationFrame = prevCancelRaf;
  }
});

test("DesktopCallTransport forwards devices on dial/answer/join, setPreConnectCamera, and scoped callId on stop", async () => {
  const invokes = [];
  const localJpegs = [];
  let videoChannelRef = null;
  const transportWithCh = new DesktopCallTransport(
    "conn-1",
    "acc-1",
    { callSnapshot: async () => ({}) },
    {
      invoke: async (cmd, args) => {
        invokes.push({ cmd, args });
        if (cmd === "call_connect") return { sessionId: 5, hello: HELLO };
        if (cmd === "call_dial" || cmd === "call_conference_start" || cmd === "call_conference_join") {
          return { callId: "call-early-1" };
        }
        return null;
      },
      createCallChannel: () => new FakeChannel(),
      createVideoChannel: () => {
        videoChannelRef = new FakeChannel();
        return videoChannelRef;
      },
      createPreviewChannel: () => new FakeChannel(),
      createPreviewVideoChannel: () => new FakeChannel(),
    },
  );

  await transportWithCh.connect({
    onEvent: () => {},
    onDisconnected: () => {},
    onTracksSynced: () => {},
    onLocalStream: () => {},
    onLocalJpeg: (bytes) => localJpegs.push(bytes),
    onRemoteFrame: () => {},
    onTrackCleared: () => {},
    onLevels: () => {},
    onMediaError: () => {},
  });

  // Stopping local media disables video frames, then dialing a new video call re-enables them for early self-view.
  transportWithCh.stopLocalMedia("call-old");
  const devices = { inputDeviceId: "mic-1", outputDeviceId: "spk-1", cameraDeviceId: "cam-2" };
  await transportWithCh.dialDirect("req-1", "alice", { callType: "video", cameraEnabled: true }, devices);
  // A stale stopMedia for an older call must NOT disable video frames for active call-early-1.
  transportWithCh.stopMedia("call-old");
  videoChannelRef.onmessage(Uint8Array.of(2, 0xff, 0xd8, 0xff, 0xd9));
  assert.equal(localJpegs.length, 1, "early ringing self-view binary JPEG must flow after dialDirect even after stale stopMedia");

  await transportWithCh.setPreConnectCamera("call-early-1", false, devices);
  await transportWithCh.startConference("req-2", "grp-1", ["alice"], { callType: "video" }, devices);
  await transportWithCh.joinConference("req-3", "inv-1", 1, { cameraEnabled: true }, devices);
  await transportWithCh.answer("req-4", "call-early-1", 2, "video", { cameraEnabled: true }, devices);
  transportWithCh.stopMedia("call-early-1");

  assert.deepEqual(invokes.find((c) => c.cmd === "call_stop_local_media")?.args.callId, "call-old");
  assert.deepEqual(invokes.find((c) => c.cmd === "call_dial")?.args.devices, devices);
  assert.deepEqual(invokes.find((c) => c.cmd === "call_conference_start")?.args.devices, devices);
  assert.deepEqual(invokes.find((c) => c.cmd === "call_conference_join")?.args.devices, devices);
  assert.deepEqual(invokes.find((c) => c.cmd === "call_answer")?.args.devices, devices);
  assert.deepEqual(invokes.find((c) => c.cmd === "call_set_early_camera")?.args, {
    connectionId: "conn-1",
    accountId: "acc-1",
    callId: "call-early-1",
    enabled: false,
    devices,
  });
  assert.deepEqual(
    invokes.filter((c) => c.cmd === "call_stop_media").map((c) => c.args.callId),
    ["call-old", "call-early-1"],
  );

  transportWithCh.disconnect();
});
