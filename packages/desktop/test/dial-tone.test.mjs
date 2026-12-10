import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { DIALING_TONE_LOOP_SECONDS, encodeMono16BitPcmWav, renderSoftRippleDialSamples } from "../../client-ui/src/calls/dialing-tone.ts";

const root = new URL("../src-tauri/sounds/", import.meta.url);

test("AgentWechatSoftDial.wav is a valid 4 s 48 kHz mono 16-bit PCM WAV matching the deterministic generator byte-for-byte", async () => {
  const actual = await readFile(new URL("AgentWechatSoftDial.wav", root));
  assert.equal(actual.toString("ascii", 0, 4), "RIFF");
  assert.equal(actual.toString("ascii", 8, 12), "WAVE");
  assert.equal(actual.readUInt16LE(20), 1); // PCM
  assert.equal(actual.readUInt16LE(22), 1); // mono
  assert.equal(actual.readUInt32LE(24), 48000); // 48 kHz
  assert.equal(actual.readUInt16LE(34), 16); // 16-bit
  assert.equal(actual.length - 44, 48000 * DIALING_TONE_LOOP_SECONDS * 2);

  // Confirm no sample clips and peak sits calmly below full scale.
  let maxAbs = 0;
  for (let offset = 44; offset < actual.length; offset += 2) {
    const abs = Math.abs(actual.readInt16LE(offset));
    if (abs > maxAbs) maxAbs = abs;
  }
  assert.ok(maxAbs > 1000, "dialing tone should contain audible signal");
  assert.ok(maxAbs < 12000, `dialing tone peak should stay gentle (got ${maxAbs})`);

  // Confirm deterministic synthesis reproduces the committed asset byte-for-byte.
  const expected = Buffer.from(encodeMono16BitPcmWav(renderSoftRippleDialSamples(48000), 48000));
  assert.deepEqual(actual, expected);
});
