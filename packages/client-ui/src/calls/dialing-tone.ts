/**
 * Synthesized looping outgoing dialing / ringback tone (Soft Ripple motif:
 * gentle G4 droplet lifting into a quiet D5 bell echo, 4.0 s seamless loop,
 * loudness calibrated to -22.0 dBFS 300 ms momentary RMS so it sits softly
 * beneath the -12.5 dBFS incoming MarimbaDouble ringtone).
 *
 * Outgoing calls play this waveform directly through WebAudio; the generator
 * script (`packages/desktop/scripts/generate-dial-tone.mjs`) uses the same
 * functions to render the reference WAV (`AgentWechatSoftDial.wav`).
 */

export const DIALING_TONE_LOOP_SECONDS = 4.0;
const TARGET_SHORT_TERM_RMS = 10 ** (-22 / 20); // -22.0 dBFS 300 ms RMS
const PEAK_CEILING = 10 ** (-12 / 20); // -12.0 dBFS peak ceiling
const TWO_PI = Math.PI * 2;

const NOTES: ReadonlyArray<{
  freq: number;
  startSec: number;
  durSec: number;
  attackSec: number;
  decayRate: number;
  amp: number;
}> = [
  { freq: 392.0, startSec: 0.0, durSec: 0.95, attackSec: 0.035, decayRate: 3.4, amp: 0.85 }, // G4
  { freq: 587.33, startSec: 0.28, durSec: 1.35, attackSec: 0.045, decayRate: 2.6, amp: 0.62 }, // D5 (soft echo)
];

function cosineRamp(x: number): number {
  const clamped = Math.max(0, Math.min(1, x));
  return 0.5 - 0.5 * Math.cos(Math.PI * clamped);
}

function maxWindowRms(samples: Float32Array, windowSamples: number): number {
  const win = Math.min(samples.length, Math.max(1, Math.round(windowSamples)));
  const ring = new Float64Array(win);
  let runSq = 0;
  let maxRms = 0;
  for (let i = 0; i < samples.length; i += 1) {
    const sq = samples[i] * samples[i];
    const idx = i % win;
    runSq += sq - ring[idx];
    ring[idx] = sq;
    if (i + 1 >= win) {
      const rms = Math.sqrt(Math.max(0, runSq) / win);
      if (rms > maxRms) maxRms = rms;
    }
  }
  return maxRms;
}

/** Pure deterministic sample generator used by both WebAudio and the WAV generator script. */
export function renderSoftRippleDialSamples(sampleRate = 48000): Float32Array {
  const totalSamples = Math.round(sampleRate * DIALING_TONE_LOOP_SECONDS);
  const samples = new Float32Array(totalSamples);

  for (const note of NOTES) {
    const startIdx = Math.floor(note.startSec * sampleRate);
    const len = Math.floor(note.durSec * sampleRate);
    const endIdx = Math.min(totalSamples, startIdx + len);
    for (let i = startIdx; i < endIdx; i += 1) {
      const t = (i - startIdx) / sampleRate;
      const attack = t < note.attackSec ? cosineRamp(t / note.attackSec) : 1;
      const decay = Math.exp(-note.decayRate * Math.max(0, t - note.attackSec));
      const rem = note.durSec - t;
      const release = rem < 0.12 ? cosineRamp(rem / 0.12) : 1;
      const env = attack * decay * release;
      const wave = 0.9 * Math.sin(TWO_PI * note.freq * t) + 0.09 * Math.sin(TWO_PI * note.freq * 2 * t) * Math.exp(-6.5 * t);
      samples[i] += note.amp * env * wave;
    }
  }

  const winRms = maxWindowRms(samples, sampleRate * 0.3);
  let peak = 0;
  for (let i = 0; i < totalSamples; i += 1) {
    const abs = Math.abs(samples[i]);
    if (abs > peak) peak = abs;
  }
  let scale = winRms > 0 ? TARGET_SHORT_TERM_RMS / winRms : 1;
  if (peak * scale > PEAK_CEILING) {
    scale = PEAK_CEILING / peak;
  }
  for (let i = 0; i < totalSamples; i += 1) {
    samples[i] *= scale;
  }
  return samples;
}

/** Encodes normalized mono floating-point samples in [-1, 1] as a 16-bit PCM WAV file. */
export function encodeMono16BitPcmWav(samples: Float32Array, sampleRate = 48000): Uint8Array {
  const dataBytes = samples.length * 2;
  const out = new Uint8Array(44 + dataBytes);
  const view = new DataView(out.buffer);
  const writeAscii = (offset: number, text: string): void => {
    for (let i = 0; i < text.length; i += 1) {
      out[offset + i] = text.charCodeAt(i);
    }
  };
  writeAscii(0, "RIFF");
  view.setUint32(4, 36 + dataBytes, true);
  writeAscii(8, "WAVE");
  writeAscii(12, "fmt ");
  view.setUint32(16, 16, true); // PCM fmt chunk size
  view.setUint16(20, 1, true); // PCM format
  view.setUint16(22, 1, true); // mono
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * 2, true); // byte rate
  view.setUint16(32, 2, true); // block align
  view.setUint16(34, 16, true); // bits per sample
  writeAscii(36, "data");
  view.setUint32(40, dataBytes, true);

  for (let i = 0; i < samples.length; i += 1) {
    const clamped = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(44 + i * 2, Math.round(clamped * 32767), true);
  }
  return out;
}
