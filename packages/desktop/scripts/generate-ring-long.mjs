#!/usr/bin/env node
/**
 * Deterministically builds the ~24 s macOS notification ringtone WAV
 * (`AgentWechatSoftRingLong.wav`) by tiling the 3.0 s `AgentWechatSoftRing.wav`
 * PCM body 8 times (24.00 s, safely under Apple's 30 s UNNotificationSound cap).
 */
import { readFile, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const CYCLES = 8;
const EXPECTED_HEADER_BYTES = 44;
const EXPECTED_SAMPLE_RATE = 48_000;
const EXPECTED_CYCLE_BYTES = EXPECTED_SAMPLE_RATE * 3 * 2;

export function buildLongRingWav(baseWav) {
  if (
    baseWav.length !== EXPECTED_HEADER_BYTES + EXPECTED_CYCLE_BYTES ||
    baseWav.toString("ascii", 0, 4) !== "RIFF" ||
    baseWav.toString("ascii", 8, 12) !== "WAVE" ||
    baseWav.readUInt16LE(20) !== 1 ||
    baseWav.readUInt16LE(22) !== 1 ||
    baseWav.readUInt32LE(24) !== EXPECTED_SAMPLE_RATE ||
    baseWav.readUInt16LE(34) !== 16
  ) {
    throw new Error("AgentWechatSoftRing.wav must be a 3.0 s mono 48 kHz 16-bit PCM WAV");
  }
  const pcm = baseWav.subarray(EXPECTED_HEADER_BYTES);
  const dataBytes = pcm.length * CYCLES;
  const header = Buffer.from(baseWav.subarray(0, EXPECTED_HEADER_BYTES));
  header.writeUInt32LE(36 + dataBytes, 4);
  header.writeUInt32LE(dataBytes, 40);
  return Buffer.concat([header, ...Array.from({ length: CYCLES }, () => pcm)]);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const soundsDir = join(dirname(fileURLToPath(import.meta.url)), "..", "src-tauri", "sounds");
  const baseWav = await readFile(join(soundsDir, "AgentWechatSoftRing.wav"));
  const longWav = buildLongRingWav(baseWav);
  const outPath = join(soundsDir, "AgentWechatSoftRingLong.wav");
  await writeFile(outPath, longWav);
  console.log(`Wrote ${outPath} (${longWav.length} bytes, ${CYCLES * 3}.00 s)`);
}
