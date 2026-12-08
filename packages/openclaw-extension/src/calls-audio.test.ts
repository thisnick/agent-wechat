import test, { type TestContext } from "node:test";
import assert from "node:assert/strict";
import { setImmediate as settle } from "node:timers/promises";
import { CallPcmOutput } from "./calls-audio.ts";
import { format, Media, voiceFactory } from "./calls-service.test-helpers.ts";

// More than twice the 256 reply items a call could once see before it failed.
const REPLIES = 600;

function clockedOutput(t: TestContext, onResponseOverflow?: (output: CallPcmOutput) => void) {
  let now = 100;
  t.mock.method(performance, "now", () => now);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const media = new Media();
  const state = { failures: 0 };
  const output: CallPcmOutput = new CallPcmOutput(
    media,
    format,
    voiceFactory().prepared,
    async () => {},
    () => {
      state.failures++;
    },
    undefined,
    { onResponseOverflow: () => onResponseOverflow?.(output) },
  );
  t.after(() => {
    output.close();
    t.mock.timers.reset();
  });
  const play = (frames: number) => {
    for (let n = 0; n < frames; n++) {
      now += 20;
      t.mock.timers.tick(20);
    }
  };
  const speech = () => media.sent.flatMap((frame) => [...frame.samples].filter(Boolean));
  const count = (samples: number[], value: number) => samples.filter((sample) => sample === value).length;
  return { output, state, play, speech, count };
}

test("response mode plays every reply of a long call and revokes the 256 most recent", async (t) => {
  const { output, state, play, speech, count } = clockedOutput(t);
  output.start();
  for (let n = 1; n <= REPLIES; n++) {
    output.enqueue(Buffer.alloc(640, 1), { itemId: `response-${n}` });
    play(2);
  }
  assert.equal(state.failures, 0);
  assert.equal(speech().length, REPLIES * 320);

  const current = `response-${REPLIES + 1}`;
  output.enqueue(Buffer.alloc(6400, 2), { itemId: current });
  play(5);
  assert.deepEqual(output.playbackState(), [{ itemId: current, audioEndMs: 60 }]);
  await output.clear("barge-in");
  // The clear revokes the current reply and the 255 before it. Older replies
  // were let go, so a chunk labeled with one plays as a new reply.
  output.enqueue(Buffer.alloc(640, 3), { itemId: current });
  output.enqueue(Buffer.alloc(640, 3), { itemId: `response-${REPLIES - 254}` });
  output.enqueue(Buffer.alloc(640, 4), { itemId: `response-${REPLIES - 255}` });
  output.enqueue(Buffer.alloc(640, 4), { itemId: `response-${REPLIES + 2}` });
  play(6);
  const played = speech().slice(REPLIES * 320);
  assert.equal(count(played, 0x0303), 0, "a late chunk of a revoked reply played");
  assert.equal(count(played, 0x0404), 640);
  assert.equal(state.failures, 0);
});

test("response mode keeps the 256 most recently interrupted replies revoked across hundreds of clears", async (t) => {
  const { output, state, play, speech, count } = clockedOutput(t);
  output.start();
  for (let n = 1; n <= REPLIES; n++) {
    output.enqueue(Buffer.alloc(640, 1), { itemId: `reply-${n}` });
    play(2);
    await output.clear("barge-in");
    // Late chunks of this reply and of one interrupted ten clears earlier.
    output.enqueue(Buffer.alloc(640, 2), { itemId: `reply-${n}` });
    if (n > 10) output.enqueue(Buffer.alloc(640, 2), { itemId: `reply-${n - 10}` });
  }
  output.enqueue(Buffer.alloc(640, 2), { itemId: `reply-${REPLIES - 255}` });
  output.enqueue(Buffer.alloc(640, 3), { itemId: `reply-${REPLIES - 256}` });
  play(4);
  assert.equal(state.failures, 0);
  assert.equal(count(speech(), 0x0101), REPLIES * 320);
  assert.equal(count(speech(), 0x0202), 0, "a late chunk of a revoked reply played");
  assert.equal(count(speech(), 0x0303), 320);
});

test("a reply still playing keeps its playback time and stays revocable while hundreds of newer items pass", async (t) => {
  const { output, state, play, speech, count } = clockedOutput(t);
  output.start();
  output.enqueue(Buffer.alloc(32000, 1), { itemId: "long-reply" });
  play(10);
  // Chunks with no samples take tracking places without queueing audio.
  for (let n = 1; n <= REPLIES; n++) output.enqueue(Buffer.alloc(0), { itemId: `empty-${n}` });
  assert.deepEqual(output.playbackState(), [{ itemId: "long-reply", audioEndMs: 160 }]);
  await output.clear("barge-in");
  output.enqueue(Buffer.alloc(640, 2), { itemId: "long-reply" });
  output.enqueue(Buffer.alloc(640, 3), { itemId: "next-reply" });
  play(4);
  assert.equal(count(speech(), 0x0202), 0, "a late chunk of a revoked reply played");
  assert.equal(count(speech(), 0x0303), 320);
  assert.equal(state.failures, 0);
});

test("an overflow clear revokes every queued reply, even more than 256", async (t) => {
  const { output, state, play, speech, count } = clockedOutput(t, (current) => void current.clear("output-budget"));
  // The 257th queued reply has no span left, so the output asks for a clear.
  for (let n = 1; n <= 257; n++) output.enqueue(Buffer.alloc(640, 1), { itemId: `queued-${n}` });
  await settle();
  output.start();
  output.enqueue(Buffer.alloc(640, 2), { itemId: "queued-1" });
  output.enqueue(Buffer.alloc(640, 2), { itemId: "queued-257" });
  output.enqueue(Buffer.alloc(640, 3), { itemId: "next-reply" });
  play(4);
  assert.equal(count(speech(), 0x0101) + count(speech(), 0x0202), 0, "audio from a revoked reply played");
  assert.equal(count(speech(), 0x0303), 320);
  assert.equal(state.failures, 0);
});
