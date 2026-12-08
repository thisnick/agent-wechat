import test, { type TestContext } from "node:test";
import assert from "node:assert/strict";
import { CallPcmOutput } from "./calls-audio.ts";
import { format, Media, voiceFactory } from "./calls-service.test-helpers.ts";

// More than twice the 256 reply items a call could once see before it failed.
const REPLIES = 600;

function clockedOutput(t: TestContext) {
  let now = 100;
  t.mock.method(performance, "now", () => now);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const media = new Media();
  const state = { failures: 0 };
  const output = new CallPcmOutput(
    media,
    format,
    voiceFactory().prepared,
    async () => {},
    () => {
      state.failures++;
    },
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
  return { output, state, play, speech };
}

test("response mode plays every reply of a long call and still revokes the current one", async (t) => {
  const { output, state, play, speech } = clockedOutput(t);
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
  output.enqueue(Buffer.alloc(640, 3), { itemId: current });
  output.enqueue(Buffer.alloc(640, 3), { itemId: `response-${REPLIES}` });
  output.enqueue(Buffer.alloc(640, 4), { itemId: `response-${REPLIES + 2}` });
  play(4);
  const played = speech().slice(REPLIES * 320);
  assert.ok(!played.includes(0x0303), "a late chunk of a revoked reply played");
  assert.equal(played.filter((sample) => sample === 0x0404).length, 320);
  assert.equal(state.failures, 0);
});

test("response mode keeps fencing interrupted replies after hundreds of clears", async (t) => {
  const { output, state, play, speech } = clockedOutput(t);
  output.start();
  for (let n = 1; n <= REPLIES; n++) {
    output.enqueue(Buffer.alloc(640, 1), { itemId: `reply-${n}` });
    play(2);
    await output.clear("barge-in");
    // Late chunks of this reply and of one interrupted ten clears earlier.
    output.enqueue(Buffer.alloc(640, 2), { itemId: `reply-${n}` });
    if (n > 10) output.enqueue(Buffer.alloc(640, 2), { itemId: `reply-${n - 10}` });
  }
  play(4);
  assert.equal(state.failures, 0);
  assert.equal(speech().length, REPLIES * 320);
  assert.ok(
    speech().every((sample) => sample === 0x0101),
    "a late chunk of a revoked reply played",
  );
});
