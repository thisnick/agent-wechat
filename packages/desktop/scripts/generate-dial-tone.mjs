#!/usr/bin/env node
/**
 * Deterministically generates `packages/desktop/src-tauri/sounds/AgentWechatSoftDial.wav`
 * from the exact Soft Ripple synthesis function used by the client-ui WebAudio player.
 */
import { writeFile } from "node:fs/promises";
import { encodeMono16BitPcmWav, renderSoftRippleDialSamples } from "../../client-ui/src/calls/dialing-tone.ts";

const SAMPLE_RATE = 48000;
const outputPath = new URL("../src-tauri/sounds/AgentWechatSoftDial.wav", import.meta.url);

const samples = renderSoftRippleDialSamples(SAMPLE_RATE);
const wav = encodeMono16BitPcmWav(samples, SAMPLE_RATE);
await writeFile(outputPath, wav);
console.log(`Generated ${outputPath.pathname} (${wav.length} bytes, ${(samples.length / SAMPLE_RATE).toFixed(2)}s, ${SAMPLE_RATE} Hz mono 16-bit PCM)`);
