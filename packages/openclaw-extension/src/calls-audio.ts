import type { CallAudioFormat, NativeCallMediaClient } from "@agent-wechat/shared";
import type { CallAudioTrace } from "./calls-audio-trace.ts";
import type { PreparedCallVoice, StreamingPcmResampler } from "./calls-voice.ts";

const MAX_RESPONSE_BACKLOG_MS = 10 * 60 * 1000;
// A continuous stream plays as it arrives; a longer backlog only adds delay.
const MAX_CONTINUOUS_BACKLOG_MS = 3_000;
// A continuous stream arrives as fast as it plays, so a backlog left by a
// provider stall never drains by itself. Above this lead, silent chunks are
// skipped so the next pause catches up without cutting speech.
const CONTINUOUS_TARGET_LEAD_MS = 250;
const SILENT_PEAK = 64;
const LOOK_AHEAD_FRAMES = 2;
const MAX_QUEUED_SPANS = 256;
// Reply items a clear revokes, and items it has revoked, kept by recency. A
// late chunk follows its clear closely, so older items no longer need fencing.
const MAX_TRACKED_ITEMS = 256;
type AudioSpan = { itemId: string; bytes: number };
type PlayoutSpan = AudioSpan & { startsAt: number; endsAt: number };
export type CallAudioClearReason = "application" | "barge-in" | "output-budget" | "continuity-reset" | "consultation" | "authority" | "provider";

function isSilent(pcm: Buffer): boolean {
  for (let i = 0; i + 1 < pcm.length; i += 2) if (Math.abs(pcm.readInt16LE(i)) > SILENT_PEAK) return false;
  return true;
}

/** Clocked call output with silence in the slots the provider leaves empty.
 * Response mode tracks recent provider reply items so a clear can reject their
 * late chunks, for any number of replies in a call. Continuous mode plays one
 * unlabeled stream, keeps its newest audio when the backlog grows, and accepts
 * new audio after each clear. */
export class CallPcmOutput {
  private readonly queue: Buffer;
  private readOffset = 0;
  private pendingBytes = 0;
  private readonly bytesPerMs: number;
  private readonly frameBytes: number;
  private started = false;
  private timer?: ReturnType<typeof setTimeout>;
  private submittedUntilMs = 0;
  private generation?: number;
  private resampler: StreamingPcmResampler;
  private readonly items = new Set<string>();
  private readonly revokedItems = new Set<string>();
  private overflowItem?: string;
  private readonly queuedSpans: AudioSpan[] = [];
  private readonly scheduledSpans: PlayoutSpan[] = [];
  private readonly playedBytes = new Map<string, number>();
  private closed = false;
  private paused = false;
  private clearEpoch = 0;
  private readonly media: Pick<NativeCallMediaClient, "sendPcm" | "tracks">;
  private readonly format: CallAudioFormat;
  private readonly voice: PreparedCallVoice;
  private readonly clearRemote: () => Promise<unknown>;
  private readonly failed: (error?: unknown) => void;
  private readonly trace?: CallAudioTrace;
  private readonly continuous: boolean;
  private readonly onResponseOverflow?: () => void;
  private readonly diagnostic?: (line: string) => void;
  private readonly onReplyAudioSent?: (bytes: number) => void;
  constructor(
    media: Pick<NativeCallMediaClient, "sendPcm" | "tracks">,
    format: CallAudioFormat,
    voice: PreparedCallVoice,
    clearRemote: () => Promise<unknown>,
    failed: (error?: unknown) => void,
    trace?: CallAudioTrace,
    options?: {
      continuous?: boolean;
      onResponseOverflow?: () => void;
      diagnostic?: (line: string) => void;
      onReplyAudioSent?: (bytes: number) => void;
    },
  ) {
    if (format.channels !== 1 || format.frameMs !== 20 || ![8000, 12000, 16000, 24000, 48000].includes(format.sampleRate))
      throw Error("Calling PCM format unsupported");
    this.media = media;
    this.format = format;
    this.voice = voice;
    this.clearRemote = clearRemote;
    this.failed = failed;
    this.trace = trace;
    this.continuous = options?.continuous === true;
    this.onResponseOverflow = options?.onResponseOverflow;
    this.diagnostic = options?.diagnostic;
    this.onReplyAudioSent = options?.onReplyAudioSent;
    this.bytesPerMs = (format.sampleRate * 2) / 1000;
    this.frameBytes = this.bytesPerMs * format.frameMs;
    const capacityMs = this.continuous ? MAX_CONTINUOUS_BACKLOG_MS : MAX_RESPONSE_BACKLOG_MS;
    this.queue = Buffer.alloc(this.bytesPerMs * capacityMs);
    this.resampler = voice.resampler(voice.sampleRate, format.sampleRate);
    this.log(`stage=buffer-ready mode=${this.continuous ? "continuous" : "response"} capacityMs=${capacityMs} capacityBytes=${this.queue.length}`);
  }
  start(): void {
    if (this.started || this.closed) return;
    this.started = true;
    this.flush();
  }
  playbackState(): Array<{ itemId: string; audioEndMs: number }> {
    const now = performance.now();
    this.settlePlayback(now);
    const items = new Map<string, number>();
    for (const { itemId } of this.queuedSpans) items.set(itemId, this.playedBytes.get(itemId) ?? 0);
    for (const span of this.scheduledSpans) {
      const elapsed = Math.max(0, now - span.startsAt);
      items.set(span.itemId, (items.get(span.itemId) ?? this.playedBytes.get(span.itemId) ?? 0) + Math.min(span.bytes, elapsed * this.bytesPerMs));
    }
    // A new item rejected at capacity has played zero samples, but must still
    // be included in the SDK's conversation-item truncation request.
    if (this.overflowItem && !items.has(this.overflowItem)) items.set(this.overflowItem, this.playedBytes.get(this.overflowItem) ?? 0);
    return [...items].map(([itemId, bytes]) => ({ itemId, audioEndMs: Math.floor(bytes / this.bytesPerMs) }));
  }
  enqueue(audio: Buffer, metadata?: { itemId: string }): void {
    if (this.closed) return;
    const epoch = this.clearEpoch;
    const item = this.continuous ? `stream-${epoch}` : metadata?.itemId;
    const started = this.trace ? performance.now() : 0;
    this.trace?.add("providerOutputChunks");
    this.trace?.add("providerOutputSamples", audio.length / 2);
    this.trace?.gap("providerOutputGapMs", started);
    this.trace?.measure("providerOutputChunkMs", (audio.length * 500) / this.voice.sampleRate);
    // Item identity lets clear reject late chunks from an interrupted response.
    if (!item || item.length > 200 || audio.length % 2 !== 0 || audio.length > this.voice.sampleRate * 4) return this.fail();
    if (this.revokedItems.has(item)) {
      this.trace?.add("outputStaleChunks");
      return;
    }
    this.trackItem(item);
    let converted: Buffer;
    try {
      converted = this.resampler.process(audio);
    } catch {
      if (epoch === this.clearEpoch) this.fail();
      return;
    }
    this.trace?.measure("outputResampleMs", performance.now() - started);
    // A synchronous provider/resampler callback may interrupt this conversion.
    // Its output still belongs to the old resampler, even after clear returns.
    if (this.closed || epoch !== this.clearEpoch || this.revokedItems.has(item)) {
      this.trace?.add("outputStaleChunks");
      return;
    }
    if (converted.length % 2 !== 0) return this.fail();
    if (this.continuous && this.pendingBytes > this.bytesPerMs * CONTINUOUS_TARGET_LEAD_MS && isSilent(converted)) {
      this.trace?.add("outputSkippedSilenceSamples", converted.length / 2);
      return;
    }
    if (this.continuous) {
      const limit = this.bytesPerMs * MAX_CONTINUOUS_BACKLOG_MS;
      if (converted.length > limit) {
        this.trace?.add("outputOverflowSamples", (converted.length - limit) / 2);
        converted = converted.subarray(converted.length - limit);
      }
      const excess = this.pendingBytes + converted.length - limit;
      if (excess > 0) this.dropOldest(excess);
    }
    const lastSpan = this.queuedSpans.at(-1);
    const spanAvailable = lastSpan?.itemId === item || this.queuedSpans.length < MAX_QUEUED_SPANS;
    const accepted = spanAvailable ? Math.min(converted.length, this.queue.length - this.pendingBytes) : 0;
    if (accepted < converted.length) {
      this.trace?.add("outputBudgetInterruptions");
      this.trace?.add("outputOverflowSamples", converted.length / 2);
      this.log(
        `stage=buffer-limit reason=${spanAvailable ? "capacity" : "span-limit"} queuedMs=${this.pendingBytes / this.bytesPerMs} capacityMs=${this.queue.length / this.bytesPerMs} incomingMs=${converted.length / this.bytesPerMs}`,
      );
      this.overflowItem = item;
      // Preserve playback accounting until the public SDK reads it, cancels
      // generation and calls clear(). Never silently cut the response tail.
      try {
        this.onResponseOverflow?.();
      } catch {
        this.fail();
      }
      if (!this.closed && epoch === this.clearEpoch) this.fail();
      return;
    }
    const tail = (this.readOffset + this.pendingBytes) % this.queue.length;
    const first = Math.min(converted.length, this.queue.length - tail);
    converted.copy(this.queue, tail, 0, first);
    if (first < converted.length) converted.copy(this.queue, 0, first);
    this.pendingBytes += converted.length;
    if (converted.length) {
      if (lastSpan?.itemId === item) lastSpan.bytes += converted.length;
      else this.queuedSpans.push({ itemId: item, bytes: converted.length });
    }
    this.trace?.measure("outputQueuedAudioMs", this.pendingBytes / this.bytesPerMs);
    // New response items remain bounded in pending while the daemon clear is
    // outstanding. Only its current acknowledgement can resume playout.
    if (!this.paused && !this.timer) this.flush();
  }
  async clear(reason: CallAudioClearReason = "application"): Promise<void> {
    if (this.closed) return;
    const epoch = ++this.clearEpoch;
    this.paused = true;
    this.log(`stage=clear reason=${reason} queuedMs=${this.pendingBytes / this.bytesPerMs}`);
    this.discard();
    // Continuous stream labels change with each clear, so the epoch check
    // already rejects audio from before it.
    if (!this.continuous) {
      // Every item this clear revokes stays revoked, even past the limit.
      const limit = Math.max(MAX_TRACKED_ITEMS, this.items.size);
      for (const item of this.items) {
        this.revokedItems.delete(item);
        this.revokedItems.add(item);
      }
      for (const item of this.revokedItems) {
        if (this.revokedItems.size <= limit) break;
        this.revokedItems.delete(item);
      }
    }
    this.items.clear();
    try {
      if (!this.resetResampler(epoch)) return;
      await this.clearRemote();
      if (!this.closed && epoch === this.clearEpoch) {
        this.paused = false;
        this.flush();
      }
    } catch {
      if (epoch === this.clearEpoch) this.fail();
    }
  }
  /** Records a chunk's reply item, newest last. Past the limit, the item whose
   * audio arrived longest ago gives way unless it is still queued or playing,
   * so the current reply keeps its playback accounting and stays revocable.
   * Providers send one reply after another, so the item that gives way has
   * finished; its played time is forgotten with it. */
  private trackItem(item: string): void {
    this.items.delete(item);
    this.items.add(item);
    if (this.items.size <= MAX_TRACKED_ITEMS) return;
    const live = new Set([...this.queuedSpans, ...this.scheduledSpans].map((span) => span.itemId));
    live.add(item);
    if (this.overflowItem) live.add(this.overflowItem);
    for (const old of this.items) {
      if (live.has(old)) continue;
      this.items.delete(old);
      this.playedBytes.delete(old);
      return;
    }
  }
  private resetResampler(epoch: number): boolean {
    const resampler = this.voice.resampler(this.voice.sampleRate, this.format.sampleRate);
    if (this.closed || epoch !== this.clearEpoch) return false;
    this.resampler = resampler;
    return true;
  }
  private settlePlayback(now: number): void {
    while (this.scheduledSpans.length && this.scheduledSpans[0].endsAt <= now) {
      const span = this.scheduledSpans.shift()!;
      this.playedBytes.set(span.itemId, (this.playedBytes.get(span.itemId) ?? 0) + span.bytes);
    }
  }
  private schedulePlayback(bytes: number, startsAt: number): void {
    while (bytes > 0) {
      const span = this.queuedSpans[0];
      const used = Math.min(bytes, span.bytes);
      const endsAt = startsAt + used / this.bytesPerMs;
      this.scheduledSpans.push({ itemId: span.itemId, bytes: used, startsAt, endsAt });
      span.bytes -= used;
      if (!span.bytes) this.queuedSpans.shift();
      bytes -= used;
      startsAt = endsAt;
    }
  }
  private dropOldest(bytes: number): void {
    this.readOffset = (this.readOffset + bytes) % this.queue.length;
    this.pendingBytes -= bytes;
    this.trace?.add("outputOverflowSamples", bytes / 2);
    while (bytes > 0 && this.queuedSpans.length) {
      const span = this.queuedSpans[0];
      const used = Math.min(bytes, span.bytes);
      span.bytes -= used;
      bytes -= used;
      if (!span.bytes) this.queuedSpans.shift();
    }
  }
  private flush(): void {
    if (!this.started || this.closed || this.paused) return;
    const now = performance.now();
    const lead = Math.max(0, this.submittedUntilMs - now);
    // Limit our lead even after a timer stall. The daemon owns the packet clock.
    const available = Math.floor((LOOK_AHEAD_FRAMES * this.format.frameMs - lead) / this.format.frameMs);
    if (available <= 0) {
      this.schedule();
      return;
    }
    const epoch = this.clearEpoch;
    try {
      const generation = this.generation ?? this.media.tracks().sendTrack.generation;
      if (this.closed || this.clearEpoch !== epoch) return;
      this.generation = generation;
      const slotBytes = available * this.frameBytes;
      const bytes = Math.min(this.pendingBytes, slotBytes);
      const samples = new Int16Array(slotBytes / 2);
      for (let i = 0; i < bytes / 2; i++) samples[i] = this.queue.readInt16LE((this.readOffset + i * 2) % this.queue.length);
      this.readOffset = (this.readOffset + bytes) % this.queue.length;
      this.pendingBytes -= bytes;
      const started = performance.now();
      const playoutStart = Math.max(started, this.submittedUntilMs);
      this.settlePlayback(started);
      this.schedulePlayback(bytes, playoutStart);
      this.submittedUntilMs = playoutStart + slotBytes / this.bytesPerMs;
      const leadAfterSubmit = this.submittedUntilMs - started;
      this.media.sendPcm(samples, generation);
      if (bytes > 0 && this.onReplyAudioSent) {
        try {
          this.onReplyAudioSent(bytes);
        } catch {
          /* Diagnostics cannot affect audio. */
        }
      }
      this.trace?.add("daemonOutputChunks");
      this.trace?.add("daemonOutputSamples", samples.length);
      this.trace?.add("outputSilenceSamples", (slotBytes - bytes) / 2);
      this.trace?.gap("daemonOutputGapMs", started);
      this.trace?.measure("daemonForwardMs", performance.now() - started);
      this.trace?.measure("outputLeadMs", leadAfterSubmit);
      if (!this.closed && this.clearEpoch === epoch && !this.timer) this.schedule();
    } catch (error) {
      if (this.clearEpoch === epoch) this.fail(error);
    }
  }
  private schedule(): void {
    const delay = this.submittedUntilMs - performance.now() - (LOOK_AHEAD_FRAMES - 1) * this.format.frameMs;
    this.timer = setTimeout(
      () => {
        this.timer = undefined;
        this.flush();
      },
      Math.max(1, Math.ceil(delay)),
    );
    this.timer.unref();
  }
  private discard(): void {
    clearTimeout(this.timer);
    this.timer = undefined;
    if (this.pendingBytes) this.trace?.add("outputDiscardedSamples", this.pendingBytes / 2);
    this.readOffset = 0;
    this.pendingBytes = 0;
    this.queuedSpans.length = 0;
    this.scheduledSpans.length = 0;
    this.playedBytes.clear();
    this.submittedUntilMs = 0;
    this.generation = undefined;
    this.overflowItem = undefined;
  }
  private log(line: string): void {
    try {
      this.diagnostic?.(line);
    } catch {
      /* Diagnostics cannot affect audio. */
    }
  }
  private fail(error?: unknown): void {
    if (this.closed) return;
    this.trace?.add("outputFailures");
    this.close();
    this.failed(error);
  }
  close(): void {
    this.closed = true;
    this.discard();
    this.items.clear();
    this.revokedItems.clear();
  }
}
