import type { CallEndCause } from "./calls-report.ts";

export type CallTimingKind = "direct" | "conference";
export type CallTimingDirection = "incoming" | "outgoing";
export type CallTimingLifecycleStage =
  | "context-preflight-done"
  | "voice-requested"
  | "voice-ready"
  | "answer-sent"
  | "dial-sent"
  | "join-sent"
  | "start-sent"
  | "call-connected"
  | "media-attached";
export type CallTimingEndCause = CallEndCause | "not-answered";

/** Signed 16-bit PCM peak magnitude at or below which audio is treated as silence. */
export const PCM16_SILENT_PEAK = 64;

/**
 * Returns true on the first signed 16-bit PCM sample whose magnitude exceeds `threshold`.
 * Accepts PCM16LE bytes (`Uint8Array` / `Buffer`) or decoded `Int16Array` samples, optionally
 * bounded to the first `limit` elements (bytes for `Uint8Array`, samples for `Int16Array`).
 */
export function hasPcm16NonSilence(pcm: Uint8Array | Int16Array, threshold = PCM16_SILENT_PEAK, limit?: number): boolean {
  if (pcm instanceof Int16Array) {
    const end = limit === undefined ? pcm.length : Math.min(pcm.length, limit);
    for (let i = 0; i < end; i++) {
      const sample = pcm[i];
      if (sample > threshold || sample < -threshold) return true;
    }
    return false;
  }
  const end = limit === undefined ? pcm.byteLength : Math.min(pcm.byteLength, limit);
  for (let i = 0; i + 1 < end; i += 2) {
    const raw = pcm[i] | (pcm[i + 1] << 8);
    const mag = raw >= 0x8000 ? 0x10000 - raw : raw;
    if (mag > threshold) return true;
  }
  return false;
}

/**
 * Emits one info-level timing line per call milestone (timings and counts only,
 * never speech, transcripts, names, account IDs, or chat IDs). Hot-path audio
 * hooks do only boolean flag checks and integer increments once fired; silence
 * scanning stops permanently after the first non-silent caller/reply frame.
 */
export class CallTimingTracker {
  private readonly trace: string;
  private readonly log: (line: string) => void;
  private readonly now: () => number;
  private readonly startedAt: number;
  private readonly seen = new Set<CallTimingLifecycleStage>();
  private callerAudioLogged = false;
  private callerNonSilentLogged = false;
  private forwardedLogged = false;
  private callerTranscriptLogged = false;
  private replyAudioLogged = false;
  private ended = false;
  private callerFrames = 0;
  private silentCallerFrames = 0;
  private forwardedFrames = 0;
  private replyFrames = 0;

  constructor(key: string, kind: CallTimingKind, direction: CallTimingDirection, log: (line: string) => void, now: () => number = () => performance.now()) {
    this.trace = key.slice(0, 8);
    this.log = log;
    this.now = now;
    this.startedAt = now();
    this.emit(direction === "incoming" ? "offer-received" : "call-started", `kind=${kind} direction=${direction}`);
  }

  mark(stage: CallTimingLifecycleStage): void {
    if (this.ended || this.seen.has(stage)) return;
    this.seen.add(stage);
    this.emit(stage);
  }

  onCallerAudio(pcm: Uint8Array): void {
    if (this.ended) return;
    this.callerFrames++;
    if (!this.callerAudioLogged) {
      this.callerAudioLogged = true;
      this.emit("first-caller-audio", `samples=${Math.floor(pcm.byteLength / 2)}`);
    }
    if (!this.callerNonSilentLogged) {
      if (hasPcm16NonSilence(pcm)) {
        this.callerNonSilentLogged = true;
        this.emit("first-caller-non-silence", `frames=${this.callerFrames} silentFrames=${this.silentCallerFrames}`);
      } else {
        this.silentCallerFrames++;
      }
    }
  }

  onAudioForwarded(byteLength: number): void {
    if (this.ended || byteLength <= 0) return;
    this.forwardedFrames++;
    if (this.forwardedLogged) return;
    this.forwardedLogged = true;
    this.emit("first-audio-forwarded", `samples=${Math.floor(byteLength / 2)}`);
  }

  hasCallerTranscript(): boolean {
    return this.callerTranscriptLogged;
  }

  onCallerTranscript(isFinal: boolean): void {
    if (this.ended || this.callerTranscriptLogged) return;
    this.callerTranscriptLogged = true;
    this.emit("first-caller-transcript", `final=${isFinal}`);
  }

  onReplyAudioSent(samples: Int16Array, replyBytes: number, frameBytes: number): void {
    if (this.ended || replyBytes <= 0) return;
    this.replyFrames += frameBytes > 0 ? Math.ceil(replyBytes / frameBytes) : 1;
    if (this.replyAudioLogged) return;
    const replySamples = Math.floor(replyBytes / 2);
    if (!hasPcm16NonSilence(samples, PCM16_SILENT_PEAK, replySamples)) return;
    this.replyAudioLogged = true;
    this.emit("first-reply-audio", `samples=${replySamples}`);
  }

  end(cause: CallTimingEndCause): void {
    if (this.ended) return;
    this.ended = true;
    this.emit("ended", `cause=${cause} callerFrames=${this.callerFrames} forwardedFrames=${this.forwardedFrames} replyFrames=${this.replyFrames}`);
  }

  private emit(stage: string, extra?: string): void {
    const ms = Math.max(0, Math.round(this.now() - this.startedAt));
    try {
      this.log(`timing trace=${this.trace} stage=${stage} ms=${ms}${extra ? ` ${extra}` : ""}`);
    } catch {
      /* Diagnostics cannot affect calling. */
    }
  }
}
