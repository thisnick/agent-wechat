import { NativeApiError, type MediaAsset, type MediaJob, type MediaView, type NativeWeChatClient } from "@agent-wechat/shared";
import type { BrowserCache } from "./browser-cache.ts";
import { MediaMetadata } from "./media-metadata.ts";
import { canAutoRetrieve, canRetrieve } from "./media-variants.ts";
import { MediaPreviewCache } from "./media-preview-cache.ts";
import { pause, readableError } from "./session.ts";

export const mediaJobEnded = (job: MediaJob): boolean =>
  ["available", "accepted", "failed", "cancelled", "needs_review", "partial", "expired", "unsupported"].includes(job.state);

const queueFull = (error: unknown): boolean => error instanceof NativeApiError && error.code === "media_queue_full";

type MediaState = {
  assets: MediaAsset[];
  jobs: Record<string, MediaJob>;
  starting: string[];
  loaded: boolean;
  error: string;
};

/**
 * Shared by the conversation and photo viewer; a request survives closing either view.
 * With `itemId`, the attachments of one item of a forwarded chat history, which have
 * their own routes.
 */
export class IncomingMedia {
  private client: NativeWeChatClient;
  readonly account: string;
  readonly messageId: string;
  readonly itemId: string | undefined;
  private interval: number;
  private controller = new AbortController();
  private listeners = new Set<() => void>();
  private pending: Promise<void> | undefined;
  private refreshPending = false;
  private policyGeneration = 0;
  private pendingPolicyGeneration = 0;
  private requested = new Set<string>();
  /** Copies to ask for when the picture is next seen: skipped while it was out of sight, or refused. */
  private passed = new Set<string>();
  /** Where the picture is shown now. */
  private views: MediaView[] = [];
  /** How many times it has come into sight. */
  private seen = 0;
  private sleeping = new Set<() => void>();
  private value: MediaState = {
    assets: [],
    jobs: {},
    starting: [],
    loaded: false,
    error: "",
  };
  constructor(client: NativeWeChatClient, account: string, messageId: string, interval = 700, lookup?: MediaMetadata["lookup"], itemId?: string) {
    this.client = client;
    this.account = account;
    this.messageId = messageId;
    this.itemId = itemId;
    this.interval = interval;
    this.lookup =
      lookup ??
      (itemId
        ? (account, message, signal) => this.client.chatHistoryItemMedia(account, message, itemId, signal)
        : (account, message) => this.client.mediaAssets(account, message));
  }
  private lookup: MediaMetadata["lookup"];
  snapshot = (): MediaState => this.value;
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private publish(change: Partial<MediaState>): void {
    if (this.controller.signal.aborted) return;
    this.value = { ...this.value, ...change };
    for (const listener of this.listeners) listener();
  }
  load(force = false): Promise<void> {
    if (this.pending) {
      this.refreshPending ||= force || this.pendingPolicyGeneration !== this.policyGeneration;
      return this.pending;
    }
    if (this.controller.signal.aborted || (this.value.loaded && !force)) return Promise.resolve();
    const policyGeneration = this.policyGeneration;
    this.pendingPolicyGeneration = policyGeneration;
    this.pending = this.lookup(this.account, this.messageId, this.controller.signal)
      .then((response) => {
        if (policyGeneration === this.policyGeneration) this.publish({ assets: response.items, loaded: true, error: "" });
      })
      .catch((error) => {
        if (policyGeneration === this.policyGeneration) this.publish({ loaded: true, error: readableError(error) });
      })
      .finally(() => {
        this.pending = undefined;
        if (this.refreshPending) {
          this.refreshPending = false;
          void this.load(true);
        }
      });
    return this.pending;
  }
  working(asset: MediaAsset): boolean {
    const job = this.value.jobs[asset.id];
    return this.value.starting.includes(asset.id) || (!!job && !mediaJobEnded(job));
  }
  refreshPolicy(): void {
    this.policyGeneration++;
    this.publish({
      loaded: false,
      assets: this.value.assets.map((asset) => ({
        ...asset,
        autoDownloadAllowed: false,
      })),
    });
    if (this.observed()) void this.load(true);
  }
  /**
   * A person sees this picture: `screen` in the chat, `open` in the viewer. The hub is told each
   * time, so that copies still waiting move ahead of pictures seen earlier. Returns what to call
   * when it is out of sight; a late reply then no longer makes its chat look like the open one.
   */
  show(view: MediaView): () => void {
    this.views.push(view);
    this.seen++;
    for (const wake of this.sleeping) wake();
    const passed = this.value.assets.filter((asset) => this.passed.has(asset.id));
    this.passed.clear();
    for (const asset of passed) this.ensure(asset);
    return () => {
      const at = this.views.indexOf(view);
      if (at >= 0) this.views.splice(at, 1);
    };
  }
  private get view(): MediaView | undefined {
    return this.views.includes("open") ? "open" : this.views[0];
  }
  private request(asset: MediaAsset, view?: MediaView): Promise<MediaJob> {
    const request = { messageId: this.messageId, assetId: asset.id, quality: asset.variant };
    return this.itemId
      ? this.client.transferChatHistoryItemMedia(this.account, this.itemId, request, view)
      : this.client.transferMedia(this.account, request, view);
  }
  /** Asks for a copy. While the picture is open, a full queue is asked again until it has room. */
  private async start(asset: MediaAsset, automatic: boolean): Promise<MediaJob> {
    for (;;) {
      try {
        return await this.request(asset, automatic ? this.view : undefined);
      } catch (error) {
        if (!queueFull(error) || this.view !== "open") throw error;
        await this.sleep();
        if (this.controller.signal.aborted) throw error;
      }
    }
  }
  /** One polling interval, cut short when the picture is seen again. */
  private sleep(): Promise<void> {
    return new Promise((done) => {
      const wake = () => {
        this.sleeping.delete(wake);
        done();
      };
      this.sleeping.add(wake);
      void pause(this.interval, this.controller.signal).then(wake);
    });
  }
  ensure(asset: MediaAsset): void {
    asset = this.value.assets.find((current) => current.id === asset.id) ?? asset;
    // Automatic retrieval never restarts a finished attempt; Retry does.
    if (asset.state !== "pending" || !canAutoRetrieve(asset) || this.requested.has(asset.id)) return;
    // A copy the hub already queued by itself isn't retryable; asking only moves it up.
    if (!canRetrieve(asset) && !(this.view && asset.jobId)) {
      if (asset.jobId) this.passed.add(asset.id);
      return;
    }
    this.requested.add(asset.id);
    void this.retrieve(asset, true);
  }
  /** `automatic` requests never rerun an ended job; only a person's Retry does. */
  async retrieve(asset: MediaAsset, automatic = false): Promise<void> {
    if (this.working(asset) || this.controller.signal.aborted) return;
    this.publish({ starting: [...this.value.starting, asset.id], error: "" });
    let job: MediaJob | undefined;
    try {
      const previous = this.value.jobs[asset.id];
      const rerun = previous?.retryable && mediaJobEnded(previous);
      // A person's Load or Retry asks for the copy itself; that someone is looking comes after.
      let told = automatic ? this.seen : 0;
      job = rerun ? await this.client.retryJob(this.account, previous.id) : await this.start(asset, automatic);
      // A cancelled download, or one that failed for a passing reason, comes
      // back as the same ended job; run it again instead of showing it again.
      if (!automatic && job.retryable && (job.state === "failed" || job.state === "cancelled")) job = await this.client.retryJob(this.account, job.id);
      this.publish({ jobs: { ...this.value.jobs, [asset.id]: job } });
      while (!this.controller.signal.aborted && !mediaJobEnded(job)) {
        if (job.state !== "queued" || !this.view || told === this.seen) await this.sleep();
        if (this.controller.signal.aborted) return;
        if (job.state === "queued" && this.view && told !== this.seen) {
          told = this.seen;
          job = await this.request(asset, this.view);
        } else job = await this.client.job(this.account, job.id, this.controller.signal);
        this.publish({ jobs: { ...this.value.jobs, [asset.id]: job } });
      }
      if (!this.controller.signal.aborted) await this.load(true);
    } catch (error) {
      // Nothing started, or its progress was lost: seeing the picture again asks again.
      if (queueFull(error) || (job && !mediaJobEnded(job))) {
        this.requested.delete(asset.id);
        this.passed.add(asset.id);
        const { [asset.id]: _lost, ...jobs } = this.value.jobs;
        this.publish({ jobs });
      }
      this.publish({ error: readableError(error) });
    } finally {
      this.publish({
        starting: this.value.starting.filter((id) => id !== asset.id),
      });
    }
  }
  async cancel(asset: MediaAsset): Promise<void> {
    const job = this.value.jobs[asset.id];
    if (!job) return;
    try {
      const current = await this.client.cancelJob(this.account, job.id);
      this.publish({ jobs: { ...this.value.jobs, [asset.id]: current } });
    } catch (error) {
      this.publish({ error: readableError(error) });
    }
  }
  observed(): boolean {
    return this.listeners.size > 0;
  }
  idle(): boolean {
    return this.value.loaded && !this.listeners.size && !this.pending && !this.value.starting.length;
  }
  close(): void {
    this.controller.abort();
    this.listeners.clear();
  }
}

export class MediaInbox {
  private entries = new Map<string, IncomingMedia>();
  private client: NativeWeChatClient;
  private metadata: MediaMetadata;
  readonly previews: MediaPreviewCache;
  constructor(client: NativeWeChatClient, persistent?: BrowserCache) {
    this.client = client;
    this.metadata = new MediaMetadata(client);
    this.previews = new MediaPreviewCache(client, undefined, undefined, persistent);
  }
  /** A message's attachments, or with `itemId` those of one item of its chat history. */
  get(account: string, messageId: string, itemId?: string): IncomingMedia {
    const key = JSON.stringify([account, messageId, itemId ?? null]);
    let entry = this.entries.get(key);
    if (!entry) entry = new IncomingMedia(this.client, account, messageId, undefined, itemId === undefined ? this.metadata.lookup : undefined, itemId);
    this.entries.delete(key);
    this.entries.set(key, entry);
    for (const [oldKey, old] of this.entries) {
      if (this.entries.size <= 200) break;
      if (oldKey !== key && old.idle()) {
        old.close();
        this.entries.delete(oldKey);
      }
    }
    return entry;
  }
  refreshAccount(account: string): void {
    for (const entry of this.entries.values()) if (entry.account === account) entry.refreshPolicy();
  }
  ready(assetId: string): void {
    for (const entry of this.entries.values()) if (entry.snapshot().assets.some((asset) => asset.id === assetId)) void entry.load(true);
  }
  invalidateMessage(account: string, messageId: string): void {
    this.previews.invalidateMessage(account, messageId);
    for (const [key, entry] of this.entries)
      if (entry.account === account && entry.messageId === messageId) {
        entry.close();
        this.entries.delete(key);
      }
  }
  clear(account: string): void {
    for (const [key, entry] of this.entries)
      if (entry.account === account) {
        entry.close();
        this.entries.delete(key);
      }
    this.previews.clear(account);
  }
  close(): void {
    this.metadata.close();
    for (const entry of this.entries.values()) entry.close();
    this.entries.clear();
    this.previews.close();
  }
}
