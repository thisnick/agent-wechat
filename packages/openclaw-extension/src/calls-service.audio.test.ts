import test from "node:test";
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { CallPcmOutput } from "./calls-audio.ts";
import { CallAudioTrace } from "./calls-audio-trace.ts";
import { format, Media, voiceFactory, until, fixture } from "./calls-service.test-helpers.ts";
test("a clear discards the paced backlog and fresh PCM waits for the new track", async (t) => {
  const media = new Media();
  const voice = voiceFactory();
  let failures = 0;
  let resamplers = 0;
  voice.prepared.resampler = () => {
    resamplers++;
    let previous = 0;
    return {
      process(value) {
        const converted = Buffer.from(value);
        converted.writeInt16LE(converted.readInt16LE(0) + previous, 0);
        previous = value.readInt16LE(value.length - 2);
        return converted;
      },
      flush: () => Buffer.alloc(0),
    };
  };
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {
      await held;
      media.generation = 2;
    },
    () => {
      failures++;
    },
  );
  t.after(() => output.close());
  const old = Buffer.alloc(3840);
  const fresh = Buffer.alloc(1280);
  for (let i = 0; i < old.length; i += 2) old.writeInt16LE(100, i);
  for (let i = 0; i < fresh.length; i += 2) fresh.writeInt16LE(200, i);
  output.enqueue(old, { itemId: "interrupted" });
  output.start();
  assert.deepEqual(
    media.sent.map((frame) => frame.samples.length),
    [640],
  );
  const clearing = output.clear();
  output.enqueue(fresh, { itemId: "fresh-response" });
  await delay(30);
  assert.equal(media.sent.length, 1);
  assert.equal(resamplers, 2);
  release();
  await clearing;
  await until(() => media.sent.length === 2);
  assert.equal(failures, 0);
  for (const frame of media.sent.slice(1)) {
    assert.equal(frame.generation, 2);
    assert.deepEqual(frame.samples, new Int16Array(640).fill(200));
  }
});
test("response PCM stays ordered and resumes with small chunks after a timer stall", async (t) => {
  const media = new Media();
  const voice = voiceFactory();
  let failures = 0;
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {},
    () => {
      failures++;
    },
  );
  t.after(() => output.close());
  const burst = Buffer.alloc(640 * 8);
  for (let i = 0; i < burst.length / 2; i++) burst.writeInt16LE(i + 1, i * 2);
  output.enqueue(burst, { itemId: "burst" });
  output.start();
  assert.deepEqual(
    media.sent.map((frame) => frame.samples.length),
    [640],
  );
  // Hold the event loop across several slots. A late timer must not send its debt.
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 65);
  await until(() => media.sent.length >= 2);
  assert.ok(media.sent[1].samples.length <= 640);
  const speech = () => media.sent.flatMap((frame) => Array.from(frame.samples).filter(Boolean));
  await until(() => speech().length === burst.length / 2);
  assert.deepEqual(
    speech(),
    Array.from({ length: burst.length / 2 }, (_, i) => i + 1),
  );
  assert.equal(failures, 0);
});
test("continuous PCM plays unlabeled audio and accepts new audio after each provider clear", async (t) => {
  const media = new Media();
  const voice = voiceFactory();
  let failures = 0;
  let clears = 0;
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {
      clears++;
    },
    () => {
      failures++;
    },
    undefined,
    { continuous: true },
  );
  t.after(() => output.close());
  const speech = () => media.sent.flatMap((frame) => Array.from(frame.samples).filter(Boolean));
  output.start();
  output.enqueue(Buffer.alloc(640, 1));
  await until(() => speech().length === 320);
  await output.clear();
  output.enqueue(Buffer.alloc(640, 2));
  await until(() => speech().length === 640);
  assert.ok(
    speech()
      .slice(320)
      .every((value) => value === 0x0202),
  );
  assert.equal(clears, 1);
  assert.equal(failures, 0);
});
test("continuous PCM keeps only the newest three seconds when its backlog grows", (t) => {
  const media = new Media();
  const voice = voiceFactory();
  let now = 100;
  t.mock.method(performance, "now", () => now);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {},
    () => assert.fail("PCM send failed"),
    undefined,
    { continuous: true },
  );
  t.after(() => output.close());
  output.start();
  output.enqueue(Buffer.alloc(32 * 1000, 1));
  for (let i = 0; i < 3; i++) output.enqueue(Buffer.alloc(32 * 1000, 2));
  for (let i = 0; i < 220; i++) {
    now += 20;
    t.mock.timers.tick(20);
  }
  const samples = media.sent.flatMap((frame) => Array.from(frame.samples)).filter(Boolean);
  assert.equal(samples.filter((value) => value === 0x0101).length, 0);
  assert.equal(samples.filter((value) => value === 0x0202).length, 3000 * 16);
});
test("continuous PCM skips silence while a stall's backlog drains, without dropping speech", (t) => {
  const media = new Media();
  const voice = voiceFactory();
  let now = 100;
  t.mock.method(performance, "now", () => now);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const skipped: number[] = [];
  const trace = {
    add: (key: string, count = 1) => {
      if (key === "outputSkippedSilenceSamples") skipped.push(count);
    },
    gap() {},
    measure() {},
  } as unknown as CallAudioTrace;
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {},
    () => assert.fail("PCM send failed"),
    trace,
    { continuous: true },
  );
  t.after(() => output.close());
  output.start();
  // A stalled provider catches up with one second of speech, then sends silence.
  output.enqueue(Buffer.alloc(32 * 1000, 1));
  for (let i = 0; i < 25; i++) output.enqueue(Buffer.alloc(640));
  assert.equal(
    skipped.reduce((sum, count) => sum + count, 0),
    25 * 320,
  );
  for (let i = 0; i < 60; i++) {
    now += 20;
    t.mock.timers.tick(20);
  }
  const samples = media.sent.flatMap((frame) => Array.from(frame.samples));
  assert.equal(samples.filter((value) => value === 0x0101).length, 1000 * 16);
  // Once the backlog is short again, silence from the provider plays normally.
  const before = skipped.length;
  output.enqueue(Buffer.alloc(640));
  assert.equal(skipped.length, before);
});
test("playout starts with silence and reports only the time played from each reply item", (t) => {
  const media = new Media();
  const voice = voiceFactory();
  let now = 100;
  t.mock.method(performance, "now", () => now);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {},
    () => assert.fail("PCM send failed"),
  );
  t.after(() => output.close());
  output.start();
  assert.deepEqual(media.sent[0].samples, new Int16Array(640));
  assert.deepEqual(output.playbackState(), []);
  output.enqueue(Buffer.alloc(320, 1), { itemId: "one" });
  output.enqueue(Buffer.alloc(320, 2), { itemId: "two" });
  now = 120;
  t.mock.timers.tick(20);
  now = 145;
  assert.deepEqual(output.playbackState(), [
    { itemId: "one", audioEndMs: 5 },
    { itemId: "two", audioEndMs: 0 },
  ]);
});
test("audio trace aggregates each boundary and a discarded PCM chunk still advances provider time", async (t) => {
  const previous = process.env.WX_CALL_AUDIO_TRACE;
  process.env.WX_CALL_AUDIO_TRACE = "1";
  t.after(() => {
    if (previous === undefined) delete process.env.WX_CALL_AUDIO_TRACE;
    else process.env.WX_CALL_AUDIO_TRACE = previous;
  });
  const lines: string[] = [];
  const { service, client, voice } = await fixture((line) => lines.push(line));
  t.after(() => service.stop());
  await service.dial("allowed-peer", { assertCurrent() {} });
  await until(() => client.media.observePcm !== undefined);
  const receivedAtMs = performance.now();
  client.media.observePcm!({ receivedAtMs, samples: 320, queueDepth: 16, droppedSamples: 320 });
  client.media.input.push({ trackId: 2, generation: 1, payload: new Uint8Array(640), receivedAtMs, sampleOffset: 320 });
  const reply = Buffer.alloc(640, 1);
  voice.state.callbacks!.audio(reply, { itemId: "private-response-item" });
  await until(() => voice.state.incoming.length === 1 && client.media.sent.some((frame) => frame.samples.includes(257)));
  assert.deepEqual(voice.state.timestamps, [20]);
  await service.stop();
  const prefix = "[wechat-call-audio] plugin ";
  assert.equal(lines[0], prefix + "service-ready state=available");
  const report = JSON.parse(lines[1].slice(prefix.length));
  assert.equal(report.final, true);
  assert.equal(report.counts.wsRxDroppedSamples, 320);
  assert.equal(report.counts.inputConsumedSamples, 320);
  assert.equal(report.counts.realtimeInputSamples, 320);
  assert.equal(report.counts.daemonOutputSamples - report.counts.outputSilenceSamples, 320);
  assert.equal(report.measures.sdkRxQueueDepth.max, 16);
  assert.equal(report.measures.sdkRxWaitMs.count, 1);
  assert.equal(typeof report.eventLoopDelayMs.count, "number");
  assert.doesNotMatch(lines.join("\n"), /allowed-peer|private-response-item|private-lease|synthetic-token/);
});
test("overlapping clears keep interrupted late chunks revoked and stale acknowledgements paused", async (t) => {
  const media = new Media();
  const voice = voiceFactory();
  let failures = 0;
  const releases: Array<() => void> = [];
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    () =>
      new Promise<void>((resolve) => {
        releases.push(resolve);
      }),
    () => {
      failures++;
    },
  );
  t.after(() => output.close());
  const pcm = (sample: number) => {
    const value = Buffer.alloc(640);
    for (let i = 0; i < value.length; i += 2) value.writeInt16LE(sample, i);
    return value;
  };
  output.enqueue(pcm(100), { itemId: "first-response" });
  output.start();
  const first = output.clear();
  output.enqueue(pcm(200), { itemId: "second-response" });
  const second = output.clear();
  output.enqueue(pcm(300), { itemId: "current-response" });
  output.enqueue(pcm(101), { itemId: "first-response" });
  output.enqueue(pcm(201), { itemId: "second-response" });
  media.generation = 2;
  releases[0]();
  await first;
  await delay(30);
  assert.equal(media.sent.length, 1);
  media.generation = 3;
  releases[1]();
  await second;
  await until(() => media.sent.length === 2);
  assert.equal(media.sent[1].generation, 3);
  assert.deepEqual(media.sent[1].samples.slice(0, 320), new Int16Array(320).fill(300));
  assert.ok(media.sent[1].samples.slice(320).every((value) => value === 0));
  output.enqueue(pcm(102), { itemId: "first-response" });
  output.enqueue(pcm(202), { itemId: "second-response" });
  await delay(30);
  assert.equal(media.sent.filter((frame) => frame.samples.some(Boolean)).length, 2);
  assert.equal(failures, 0);
});
test("response audio beyond eight seconds plays completely at the daemon clock", (t) => {
  let now = 100;
  t.mock.method(performance, "now", () => now);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const media = new Media();
  const voice = voiceFactory();
  let failures = 0;
  const diagnostics: string[] = [];
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {},
    () => {
      failures++;
    },
    undefined,
    { diagnostic: (line) => diagnostics.push(line) },
  );
  t.after(() => {
    output.close();
    t.mock.timers.reset();
  });
  // A legal provider burst, longer than the former eight-second budget.
  for (let n = 1; n <= 9; n++) output.enqueue(Buffer.alloc(64000, n), { itemId: "long-reply" });
  output.start();
  for (let n = 0; n < 902; n++) {
    now += 20;
    t.mock.timers.tick(20);
  }
  const received = media.sent.flatMap((chunk) => [...chunk.samples]);
  for (let n = 0; n < 9; n++) {
    assert.deepEqual(received.slice(n * 32000, (n + 1) * 32000), Array(32000).fill((n + 1) * 257));
  }
  assert.ok(media.sent.every((chunk) => chunk.samples.length <= 640));
  assert.equal(failures, 0);
  assert.match(diagnostics[0], /mode=response capacityMs=600000 capacityBytes=19200000/);
});

test("ten-minute response overflow interrupts the SDK, accounts for playback and fences stale chunks", async (t) => {
  const media = new Media();
  const voice = voiceFactory();
  let failures = 0,
    interruptions = 0;
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const lines: string[] = [],
    diagnostics: string[] = [];
  const trace = new CallAudioTrace((line) => lines.push(line), { daemonHz: 16000, realtimeHz: 16000 });
  let playback: ReturnType<CallPcmOutput["playbackState"]> = [];
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    () => held,
    () => {
      failures++;
    },
    trace,
    {
      onResponseOverflow() {
        interruptions++;
        playback = output.playbackState();
        void output.clear("output-budget");
      },
      diagnostic: (line) => diagnostics.push(line),
    },
  );
  t.after(() => {
    output.close();
    trace.close();
    release();
  });
  for (let n = 0; n < 300; n++) output.enqueue(Buffer.alloc(64000, 0x11), { itemId: "private-old-item" });
  output.enqueue(Buffer.alloc(640, 0x22), { itemId: "private-new-overflow-item" });
  assert.equal(interruptions, 1);
  assert.deepEqual(playback, [
    { itemId: "private-old-item", audioEndMs: 0 },
    { itemId: "private-new-overflow-item", audioEndMs: 0 },
  ]);
  output.start();
  output.enqueue(Buffer.alloc(640, 0x33), { itemId: "private-old-item" });
  output.enqueue(Buffer.alloc(640, 0x44), { itemId: "private-new-overflow-item" });
  output.enqueue(Buffer.alloc(1280, 0x55), { itemId: "fresh-item" });
  assert.equal(media.sent.length, 0, "wait for daemon clear before sending a fresh generation");
  release();
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(media.sent[0].samples, new Int16Array(640).fill(0x5555));
  assert.equal(failures, 0);
  output.close();
  trace.close();
  const report = JSON.parse(lines[0].slice("[wechat-call-audio] plugin ".length));
  assert.equal(report.counts.outputBudgetInterruptions, 1);
  assert.equal(report.counts.outputStaleChunks, 2);
  assert.equal(report.measures.outputQueuedAudioMs.max, 600000);
  assert.match(diagnostics.join("\n"), /stage=buffer-limit reason=capacity queuedMs=600000/);
  assert.match(diagnostics.join("\n"), /stage=clear reason=output-budget/);
  assert.doesNotMatch(diagnostics.join("\n"), /private-/);
});

test("invalid chunks and an unavailable overflow interruption fail instead of silently truncating", () => {
  const media = new Media();
  const voice = voiceFactory();
  let failures = 0;
  for (const bad of [undefined, "oversized"]) {
    const output = new CallPcmOutput(
      media,
      format,
      voice.prepared,
      async () => {},
      () => {
        failures++;
      },
    );
    output.enqueue(Buffer.alloc(bad ? 64002 : 640), bad ? { itemId: bad } : undefined);
    output.close();
  }
  const output = new CallPcmOutput(
    media,
    format,
    voice.prepared,
    async () => {},
    () => {
      failures++;
    },
  );
  for (let n = 0; n <= 300; n++) output.enqueue(Buffer.alloc(64000), { itemId: "overflow" });
  assert.equal(failures, 3);
  assert.equal(media.sent.length, 0);
  output.close();
});
