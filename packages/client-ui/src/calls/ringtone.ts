import { renderSoftRippleDialSamples } from "./dialing-tone.ts";

/**
 * Synthesized looping in-app call audio player:
 * - `"incoming"`: matches `AgentWechatSoftRing.wav` (MarimbaDouble motif: E5-A5,
 *   pause, E5-A5-C#6, wooden marimba harmonics, 3.0 s seamless loop, peak -12.5 dBFS).
 * - `"dialing"`: matches `AgentWechatSoftDial.wav` (Soft Ripple motif: G4 lifting
 *   into quiet D5 bell echo, 4.0 s seamless loop, -22.0 dBFS 300 ms RMS).
 *
 * Only one `AudioBufferSourceNode` is ever active at a time so incoming ringtone
 * and outgoing dialing tone can never overlap.
 */

export const RINGTONE_LOOP_SECONDS = 3.0;
const TARGET_PEAK = Math.pow(10, -12.5 / 20); // ~0.2371 linear (-12.5 dBFS)

export type CallSoundCue = "none" | "incoming" | "dialing";

export interface CallSoundController {
  getCue?(): CallSoundCue;
  setCue?(cue: CallSoundCue, muted: boolean): void;
  isPlaying(): boolean;
  isMuted(): boolean;
  isAutoplayBlocked(): boolean;
  setMuted(muted: boolean): void;
  start(): void;
  stop(): void;
  dispose(): void;
}

const NOTES: ReadonlyArray<{
  freq: number;
  startSec: number;
  durationSec: number;
  amp: number;
}> = [
  { freq: 659.25, startSec: 0.0, durationSec: 0.24, amp: 0.9 }, // E5
  { freq: 880.0, startSec: 0.15, durationSec: 0.28, amp: 1.0 }, // A5
  { freq: 659.25, startSec: 0.62, durationSec: 0.24, amp: 0.9 }, // E5
  { freq: 880.0, startSec: 0.77, durationSec: 0.24, amp: 0.95 }, // A5
  { freq: 1108.73, startSec: 0.92, durationSec: 0.42, amp: 1.0 }, // C#6
];

const HARMONICS: ReadonlyArray<[number, number]> = [
  [1, 1.0],
  [2, 0.14],
  [4, 0.04],
];

/** Pure deterministic sample generator used both by WebAudio and Node tests. */
export function renderMarimbaDoubleSamples(sampleRate = 48000): Float32Array {
  const totalSamples = Math.round(sampleRate * RINGTONE_LOOP_SECONDS);
  const samples = new Float32Array(totalSamples);
  const attackSec = 0.005;
  const twoPi = Math.PI * 2;

  for (const note of NOTES) {
    const startIdx = Math.floor(note.startSec * sampleRate);
    const len = Math.floor(note.durationSec * sampleRate);
    const endIdx = Math.min(totalSamples, startIdx + len);
    for (let i = startIdx; i < endIdx; i++) {
      const t = (i - startIdx) / sampleRate;
      const attack = t < attackSec ? t / attackSec : 1.0;
      const decay = Math.exp(-8.5 * t);
      // Smooth tail fade over last 15 ms to avoid clicks.
      const remaining = note.durationSec - t;
      const release = remaining < 0.015 ? Math.max(0, remaining / 0.015) : 1.0;
      let wave = 0;
      for (const [multiple, weight] of HARMONICS) {
        wave += weight * Math.sin(twoPi * note.freq * multiple * t);
      }
      samples[i] += note.amp * attack * decay * release * wave;
    }
  }

  let peak = 0;
  for (let i = 0; i < totalSamples; i++) {
    const abs = Math.abs(samples[i]);
    if (abs > peak) peak = abs;
  }
  if (peak > 0) {
    const scale = TARGET_PEAK / peak;
    for (let i = 0; i < totalSamples; i++) {
      samples[i] *= scale;
    }
  }
  return samples;
}

export class CallSoundPlayer implements CallSoundController {
  private ctx: AudioContext | null = null;
  private buffers: Partial<Record<"incoming" | "dialing", AudioBuffer>> = {};
  private source: AudioBufferSourceNode | null = null;
  private gain: GainNode | null = null;
  private cue: CallSoundCue = "none";
  private muted = false;
  private blocked = false;
  private onBlockedChange?: (blocked: boolean) => void;
  private unlockListener?: () => void;

  constructor(onBlockedChange?: (blocked: boolean) => void) {
    this.onBlockedChange = onBlockedChange;
  }

  getCue(): CallSoundCue {
    return this.cue;
  }

  isPlaying(): boolean {
    return this.cue !== "none";
  }

  isMuted(): boolean {
    return this.muted;
  }

  isAutoplayBlocked(): boolean {
    return this.blocked;
  }

  setMuted(muted: boolean): void {
    this.muted = muted;
    if (this.gain && this.ctx) {
      this.gain.gain.setValueAtTime(muted ? 0 : 1, this.ctx.currentTime);
    }
  }

  setCue(nextCue: CallSoundCue, nextMuted: boolean): void {
    if (nextCue === "none") {
      this.muted = nextMuted;
      this.stop();
      return;
    }
    if (this.cue === nextCue) {
      this.setMuted(nextMuted);
      return;
    }
    this.stopSource();
    this.clearUnlock();
    this.setBlocked(false);
    this.cue = nextCue;
    this.muted = nextMuted;
    this.startPlayback(nextCue);
  }

  start(): void {
    this.setCue("incoming", this.muted);
  }

  stop(): void {
    this.cue = "none";
    this.clearUnlock();
    this.setBlocked(false);
    this.stopSource();
  }

  dispose(): void {
    this.stop();
    if (this.gain) {
      try {
        this.gain.disconnect();
      } catch {}
      this.gain = null;
    }
    if (this.ctx) {
      void this.ctx.close().catch(() => {});
      this.ctx = null;
    }
    this.buffers = {};
  }

  private stopSource(): void {
    if (!this.source) return;
    const source = this.source;
    this.source = null;
    try {
      source.stop();
    } catch {
      // Source may already have stopped.
    } finally {
      try {
        source.disconnect();
      } catch {
        // Ignore disconnect errors on already-disconnected nodes.
      }
    }
  }

  private setBlocked(value: boolean): void {
    const visible = value && this.cue === "incoming";
    if (this.blocked !== visible) {
      this.blocked = visible;
      this.onBlockedChange?.(visible);
    }
  }

  private clearUnlock(): void {
    if (!this.unlockListener || typeof window === "undefined") return;
    window.removeEventListener("pointerdown", this.unlockListener, true);
    window.removeEventListener("keydown", this.unlockListener, true);
    this.unlockListener = undefined;
  }

  private installUnlock(): void {
    if (this.unlockListener || typeof window === "undefined") return;
    const unlock = () => {
      this.clearUnlock();
      const ctx = this.ctx;
      if (this.cue === "none" || !ctx) return;
      void ctx.resume().then(
        () => {
          if (this.ctx === ctx && ctx.state === "running" && this.cue !== "none") {
            this.setBlocked(false);
          }
        },
        () => {},
      );
    };
    this.unlockListener = unlock;
    window.addEventListener("pointerdown", unlock, { capture: true, once: true });
    window.addEventListener("keydown", unlock, { capture: true, once: true });
  }

  private bufferFor(ctx: AudioContext, cue: "incoming" | "dialing"): AudioBuffer {
    const cached = this.buffers[cue];
    if (cached) return cached;
    const samples = cue === "incoming" ? renderMarimbaDoubleSamples(ctx.sampleRate) : renderSoftRippleDialSamples(ctx.sampleRate);
    const buf = ctx.createBuffer(1, samples.length, ctx.sampleRate);
    buf.copyToChannel(samples as Float32Array<ArrayBuffer>, 0);
    this.buffers[cue] = buf;
    return buf;
  }

  private startPlayback(cue: "incoming" | "dialing"): void {
    const AudioCtx =
      typeof globalThis !== "undefined"
        ? (globalThis.AudioContext ?? (globalThis as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext)
        : undefined;
    if (!AudioCtx) return;

    try {
      if (!this.ctx || this.ctx.state === "closed") {
        this.ctx = new AudioCtx();
        this.gain = null;
        this.buffers = {};
      }
      const ctx = this.ctx;
      const buf = this.bufferFor(ctx, cue);
      if (!this.gain) {
        this.gain = ctx.createGain();
        this.gain.connect(ctx.destination);
      }
      this.gain.gain.setValueAtTime(this.muted ? 0 : 1, ctx.currentTime);
      const source = ctx.createBufferSource();
      source.buffer = buf;
      source.loop = true;
      source.connect(this.gain);
      source.start();
      this.source = source;

      if (ctx.state === "suspended") {
        void ctx.resume().then(
          () => {
            if (this.ctx === ctx && ctx.state === "running") {
              this.clearUnlock();
              if (this.cue === cue) this.setBlocked(false);
            }
          },
          () => {
            if (this.ctx === ctx && this.cue === cue) {
              this.setBlocked(true);
              this.installUnlock();
            }
          },
        );
        // Check again synchronously in case resume stays pending until user gesture.
        if (ctx.state === "suspended") {
          this.setBlocked(true);
          this.installUnlock();
        }
      }
    } catch {
      this.setBlocked(true);
    }
  }
}

/** Backward-compatible alias for `CallSoundPlayer`. */
export class CallRingtone extends CallSoundPlayer {}
