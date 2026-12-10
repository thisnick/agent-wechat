import { NATIVE_MAX_SOURCE_BYTES, type MediaAsset, type NativeWeChatClient } from "@agent-wechat/shared";
import { mediaJobEnded } from "../media-inbox.ts";
import { pause } from "../session.ts";
import {
  classifyFavoriteMediaError,
  favoriteAssetBlobKey,
  isFavoriteAssetCached,
  isFavoriteAutoDownloadEligible,
  selectFavoriteOriginal,
  type FavoriteItemMediaState,
} from "./favorite-media-state.ts";

export {
  classifyFavoriteMediaCode,
  classifyFavoriteMediaError,
  favoriteAssetBlobKey,
  isFavoriteAssetCached,
  isFavoriteAutoDownloadEligible,
  isFavoritePhotoLoading,
  resolveFavoriteAssetView,
  selectFavoriteOriginal,
  selectFavoriteThumbnail,
  type FavoriteAssetView,
  type FavoriteAssetViewKind,
  type FavoriteItemMediaState,
  type FavoriteMediaErrorInfo,
  type FavoriteMediaErrorKind,
} from "./favorite-media-state.ts";

export type FavoriteMediaClient = Pick<
  NativeWeChatClient,
  "favoriteItemMedia" | "transferFavoriteItemMedia" | "job" | "cancelJob" | "retryJob" | "mediaContent"
>;

export type FavoriteMediaUrlOps = {
  createObjectURL: (blob: Blob) => string;
  revokeObjectURL: (url: string) => void;
};

export type FavoriteMediaBlobValue = {
  url: string;
  contentType: string;
  byteLength: number;
};

const DEFAULT_POLL_MS = 600;
const DEFAULT_MAX_ENTRIES = 200;
const DEFAULT_MAX_BLOB_BYTES = 64 * 1024 * 1024;
const DEFAULT_MAX_BLOB_ENTRIES = 128;
const DEFAULT_MAX_TEXT_BYTES = 4 * 1024 * 1024;
const DEFAULT_MAX_TEXT_ENTRIES = 64;
const MAX_NOTE_HTML_BYTES = 4 * 1024 * 1024;

/** Per-`(account, favoriteId, dataId)` media listing and download controller. */
export class FavoriteItemMediaEntry {
  readonly account: string;
  readonly favoriteId: number;
  readonly dataId: string;
  private readonly client: FavoriteMediaClient;
  private readonly pollIntervalMs: number;
  private readonly controller = new AbortController();
  private readonly listeners = new Set<() => void>();
  private readonly autoRequested = new Set<string>();
  private readonly inflightTransfers = new Map<string, Promise<void>>();
  private readonly waiters = new Map<string, Set<() => void>>();
  private pendingList: Promise<void> | undefined;
  private refreshQueued = false;
  private noteBodyRequested = false;
  private value: FavoriteItemMediaState = {
    assets: [],
    jobs: {},
    starting: [],
    assetErrors: {},
    loaded: false,
    loading: false,
    error: null,
  };

  constructor(client: FavoriteMediaClient, account: string, favoriteId: number, dataId: string, pollIntervalMs = DEFAULT_POLL_MS) {
    this.client = client;
    this.account = account;
    this.favoriteId = favoriteId;
    this.dataId = dataId;
    this.pollIntervalMs = pollIntervalMs;
  }

  snapshot = (): FavoriteItemMediaState => this.value;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  private publish(change: Partial<FavoriteItemMediaState>): void {
    if (this.controller.signal.aborted) return;
    this.value = { ...this.value, ...change };
    for (const listener of this.listeners) listener();
  }

  /** List media copies for this favorite data item without starting any download. */
  load(force = false): Promise<void> {
    if (this.pendingList) {
      if (force) this.refreshQueued = true;
      return this.pendingList;
    }
    if (this.controller.signal.aborted || (this.value.loaded && !force)) {
      return Promise.resolve();
    }
    this.publish({ loading: true });
    this.pendingList = this.client
      .favoriteItemMedia(this.account, this.favoriteId, this.dataId, this.controller.signal)
      .then((response) => {
        if (this.controller.signal.aborted) return;
        const nextErrors = { ...this.value.assetErrors };
        for (const asset of response.items) {
          if (isFavoriteAssetCached(asset)) delete nextErrors[asset.id];
        }
        this.publish({
          assets: response.items,
          assetErrors: nextErrors,
          loaded: true,
          loading: false,
          error: null,
        });
      })
      .catch((error) => {
        if (this.controller.signal.aborted) return;
        this.publish({
          loaded: true,
          loading: false,
          error: classifyFavoriteMediaError(error),
        });
      })
      .finally(() => {
        this.pendingList = undefined;
        if (this.refreshQueued && !this.controller.signal.aborted) {
          this.refreshQueued = false;
          void this.load(true);
        }
      });
    return this.pendingList;
  }

  /** Automatically start transfers ONLY for assets where `autoDownloadAllowed === true`. */
  autoDownloadEligible(): void {
    for (const asset of this.value.assets) {
      if (!isFavoriteAutoDownloadEligible(asset)) continue;
      if (this.autoRequested.has(asset.id)) continue;
      this.autoRequested.add(asset.id);
      void this.transfer(asset, { automatic: true });
    }
  }

  /**
   * Ensure a `WeNoteHtmlFile` note body is downloaded on detail open when it has
   * not yet been prefetched by the daemon.
   */
  ensureNoteBody(): void {
    if (this.noteBodyRequested) return;
    const original = selectFavoriteOriginal(this.value.assets) ?? this.value.assets[0];
    if (original?.state !== "pending") return;
    this.noteBodyRequested = true;
    void this.transfer(original, { automatic: true });
  }

  /** Start or join a download transfer for one asset and poll until settled. */
  transfer(asset: MediaAsset, options: { automatic?: boolean } = {}): Promise<void> {
    if (this.controller.signal.aborted) return Promise.resolve();
    const existing = this.inflightTransfers.get(asset.id);
    if (existing) return existing;
    const currentAsset = this.value.assets.find((item) => item.id === asset.id) ?? asset;
    if (isFavoriteAssetCached(currentAsset)) return Promise.resolve();

    const task = this.runTransfer(currentAsset, options.automatic === true).finally(() => {
      if (this.inflightTransfers.get(asset.id) === task) {
        this.inflightTransfers.delete(asset.id);
      }
    });
    this.inflightTransfers.set(asset.id, task);
    return task;
  }

  private async runTransfer(asset: MediaAsset, automatic: boolean): Promise<void> {
    const nextErrors = { ...this.value.assetErrors };
    delete nextErrors[asset.id];
    this.publish({
      starting: this.value.starting.includes(asset.id) ? this.value.starting : [...this.value.starting, asset.id],
      assetErrors: nextErrors,
    });

    try {
      let job = await this.client.transferFavoriteItemMedia(this.account, this.favoriteId, this.dataId, {
        assetId: asset.id,
        quality: asset.variant,
      });
      if (!automatic && job.retryable && (job.state === "failed" || job.state === "cancelled")) {
        job = await this.client.retryJob(this.account, job.id);
      }
      this.publish({ jobs: { ...this.value.jobs, [asset.id]: job } });

      while (!this.controller.signal.aborted && !mediaJobEnded(job)) {
        await this.waitForPollOrSignal(asset.id);
        if (this.controller.signal.aborted) return;
        job = await this.client.job(this.account, job.id, this.controller.signal);
        this.publish({ jobs: { ...this.value.jobs, [asset.id]: job } });
      }
      if (!this.controller.signal.aborted) {
        await this.load(true);
      }
    } catch (error) {
      if (this.controller.signal.aborted) return;
      const classified = classifyFavoriteMediaError(error);
      this.publish({
        assetErrors: { ...this.value.assetErrors, [asset.id]: classified },
      });
    } finally {
      if (!this.controller.signal.aborted) {
        this.publish({
          starting: this.value.starting.filter((id) => id !== asset.id),
        });
      }
    }
  }

  private waitForPollOrSignal(assetId: string): Promise<void> {
    return new Promise((resolve) => {
      let done = false;
      const wake = () => {
        if (done) return;
        done = true;
        this.waiters.get(assetId)?.delete(wake);
        resolve();
      };
      let set = this.waiters.get(assetId);
      if (!set) {
        set = new Set();
        this.waiters.set(assetId, set);
      }
      set.add(wake);
      void pause(this.pollIntervalMs, this.controller.signal).then(wake);
    });
  }

  /** Cancel an active download job for one asset if running. */
  async cancel(assetId: string): Promise<void> {
    const job = this.value.jobs[assetId];
    if (!job || mediaJobEnded(job)) return;
    try {
      const updated = await this.client.cancelJob(this.account, job.id);
      this.publish({ jobs: { ...this.value.jobs, [assetId]: updated } });
    } catch (error) {
      if (this.controller.signal.aborted) return;
      this.publish({
        assetErrors: { ...this.value.assetErrors, [assetId]: classifyFavoriteMediaError(error) },
      });
    }
  }

  /** Reconcile when a `media.ready` SSE event announces one of this entry's assets. */
  notifyMediaReady(assetId: string): void {
    const hasAsset = this.value.assets.some((asset) => asset.id === assetId);
    const waiters = this.waiters.get(assetId);
    if (waiters) {
      for (const wake of [...waiters]) wake();
    }
    if (hasAsset && !this.controller.signal.aborted) {
      void this.load(true);
    }
  }

  idle(): boolean {
    return this.value.loaded && this.listeners.size === 0 && !this.pendingList && this.inflightTransfers.size === 0;
  }

  close(): void {
    this.controller.abort();
    this.listeners.clear();
    this.waiters.clear();
  }
}

type BlobCacheEntry = {
  account: string;
  favoriteId: number | null;
  users: number;
  controller: AbortController;
  ready: Promise<FavoriteMediaBlobValue>;
  value?: FavoriteMediaBlobValue;
};

type TextCacheEntry = {
  account: string;
  favoriteId: number | null;
  bytes: number;
  controller: AbortController;
  ready: Promise<string>;
  value?: string;
};

/**
 * Connection-scoped Favorites media manager:
 * - deduplicated per-item listing & transfer entries,
 * - bounded ref-counted Blob URL cache with clean `revokeObjectURL`,
 * - bounded UTF-8 text cache for `WeNoteHtmlFile` note bodies.
 */
export class FavoriteMediaStore {
  private readonly client: FavoriteMediaClient;
  private readonly pollIntervalMs: number;
  private readonly maxItemEntries: number;
  private readonly maxBlobBytes: number;
  private readonly maxBlobEntries: number;
  private readonly maxTextBytes: number;
  private readonly maxTextEntries: number;
  private readonly urlOps: FavoriteMediaUrlOps;
  private readonly items = new Map<string, FavoriteItemMediaEntry>();
  private readonly blobs = new Map<string, BlobCacheEntry>();
  private readonly texts = new Map<string, TextCacheEntry>();
  private readonly invalidationListeners = new Set<() => void>();
  private readonly invalidatedAccounts = new Map<string, number>();
  private readonly invalidatedFavorites = new Map<string, number>();
  private revision = 0;
  private globalClearRevision = 0;
  private blobBytes = 0;
  private textBytes = 0;
  private closed = false;

  constructor(
    client: FavoriteMediaClient,
    options: {
      pollIntervalMs?: number;
      maxItemEntries?: number;
      maxBlobBytes?: number;
      maxBlobEntries?: number;
      maxTextBytes?: number;
      maxTextEntries?: number;
      urlOps?: FavoriteMediaUrlOps;
    } = {},
  ) {
    this.client = client;
    this.pollIntervalMs = options.pollIntervalMs ?? DEFAULT_POLL_MS;
    this.maxItemEntries = options.maxItemEntries ?? DEFAULT_MAX_ENTRIES;
    this.maxBlobBytes = options.maxBlobBytes ?? DEFAULT_MAX_BLOB_BYTES;
    this.maxBlobEntries = options.maxBlobEntries ?? DEFAULT_MAX_BLOB_ENTRIES;
    this.maxTextBytes = options.maxTextBytes ?? DEFAULT_MAX_TEXT_BYTES;
    this.maxTextEntries = options.maxTextEntries ?? DEFAULT_MAX_TEXT_ENTRIES;
    this.urlOps = options.urlOps ?? {
      createObjectURL: (blob) => URL.createObjectURL(blob),
      revokeObjectURL: (url) => URL.revokeObjectURL(url),
    };
  }

  /** Get or create the deduplicated media controller for `(account, favoriteId, dataId)`. */
  entry(account: string, favoriteId: number, dataId: string): FavoriteItemMediaEntry {
    const key = `${account}\0${favoriteId}\0${dataId}`;
    let existing = this.items.get(key);
    if (!existing) {
      existing = new FavoriteItemMediaEntry(this.client, account, favoriteId, dataId, this.pollIntervalMs);
    }
    this.items.delete(key);
    this.items.set(key, existing);
    for (const [oldKey, oldEntry] of this.items) {
      if (this.items.size <= this.maxItemEntries) break;
      if (oldKey !== key && oldEntry.idle()) {
        oldEntry.close();
        this.items.delete(oldKey);
      }
    }
    return existing;
  }

  /** Return a cached Blob URL value without pinning or starting a network fetch. */
  peekBlob(asset: MediaAsset): FavoriteMediaBlobValue | undefined {
    return isFavoriteAssetCached(asset) ? this.blobs.get(favoriteAssetBlobKey(asset))?.value : undefined;
  }

  /** Pin a cached asset's Blob URL, fetching `/media/{assetId}/content` once and revoking on eviction. */
  acquireBlob(asset: MediaAsset): { ready: Promise<FavoriteMediaBlobValue>; release: () => void } {
    if (this.closed || !isFavoriteAssetCached(asset)) {
      return {
        ready: Promise.reject(new DOMException("Favorite media is not available", "AbortError")),
        release: () => {},
      };
    }
    const key = favoriteAssetBlobKey(asset);
    let cached = this.blobs.get(key);
    if (!cached) {
      const controller = new AbortController();
      const loading: BlobCacheEntry = {
        account: asset.accountId,
        favoriteId: asset.favoriteId ?? null,
        users: 0,
        controller,
        ready: Promise.resolve()
          .then(async () => {
            const content = await this.client.mediaContent(asset.accountId, asset.id, {
              maxBytes: NATIVE_MAX_SOURCE_BYTES,
              signal: controller.signal,
            });
            if (this.closed || this.blobs.get(key) !== loading) {
              throw new DOMException("Favorite media was discarded", "AbortError");
            }
            const copy = new Uint8Array(content.bytes.byteLength);
            copy.set(content.bytes);
            const blob = new Blob([copy.buffer], { type: content.contentType });
            const value: FavoriteMediaBlobValue = {
              url: this.urlOps.createObjectURL(blob),
              contentType: content.contentType,
              byteLength: blob.size,
            };
            loading.value = value;
            this.blobBytes += value.byteLength;
            this.trimBlobs();
            return value;
          })
          .catch((error) => {
            if (this.blobs.get(key) === loading) this.discardBlob(key, loading);
            throw error;
          }),
      };
      void loading.ready.catch(() => {});
      cached = loading;
      this.blobs.set(key, loading);
    }

    const held = cached;
    held.users += 1;
    this.blobs.delete(key);
    this.blobs.set(key, held);
    this.trimBlobs();

    let released = false;
    return {
      ready: held.ready,
      release: () => {
        if (released) return;
        released = true;
        held.users = Math.max(0, held.users - 1);
        if (held.users === 0 && !held.value && this.blobs.get(key) === held) {
          this.discardBlob(key, held);
          return;
        }
        this.trimBlobs();
      },
    };
  }

  /** Fetch and decode a cached `WeNoteHtmlFile` body as UTF-8 text, deduplicating concurrent reads. */
  readTextContent(asset: MediaAsset): Promise<string> {
    if (this.closed || !isFavoriteAssetCached(asset)) {
      return Promise.reject(new DOMException("Note body is not available", "AbortError"));
    }
    const key = favoriteAssetBlobKey(asset);
    let cached = this.texts.get(key);
    if (!cached) {
      const controller = new AbortController();
      const loading: TextCacheEntry = {
        account: asset.accountId,
        favoriteId: asset.favoriteId ?? null,
        bytes: 0,
        controller,
        ready: this.client
          .mediaContent(asset.accountId, asset.id, { maxBytes: MAX_NOTE_HTML_BYTES, signal: controller.signal })
          .then((content) => {
            if (this.closed || this.texts.get(key) !== loading) {
              throw new DOMException("Note body read was discarded", "AbortError");
            }
            const decoded = new TextDecoder("utf-8", { fatal: false }).decode(content.bytes);
            loading.value = decoded;
            loading.bytes = content.bytes.byteLength;
            this.textBytes += loading.bytes;
            this.trimTexts();
            return decoded;
          })
          .catch((error) => {
            if (this.texts.get(key) === loading) this.texts.delete(key);
            throw error;
          }),
      };
      void loading.ready.catch(() => {});
      cached = loading;
      this.texts.set(key, loading);
    } else {
      this.texts.delete(key);
      this.texts.set(key, cached);
    }
    return cached.ready;
  }

  /** Reconcile a `media.ready` SSE notification against tracked favorite media entries. */
  onMediaReady(assetId: string): void {
    for (const entry of this.items.values()) {
      entry.notifyMediaReady(assetId);
    }
  }

  /** True after `close()` has been called on this store. */
  isClosed(): boolean {
    return this.closed;
  }

  /** Monotonic invalidation revision, optionally scoped to one account or favorite. */
  invalidationRevision = (account?: string, favoriteId?: number | null): number => {
    if (account === undefined) return this.revision;
    let rev = this.globalClearRevision;
    const accRev = this.invalidatedAccounts.get(account) ?? 0;
    if (accRev > rev) rev = accRev;
    if (favoriteId != null) {
      const favRev = this.invalidatedFavorites.get(`${account}\0${favoriteId}`) ?? 0;
      if (favRev > rev) rev = favRev;
    }
    return rev;
  };

  /** Subscribe to store invalidations (`invalidateFavorite` and `clear`). */
  subscribeInvalidation = (listener: () => void): (() => void) => {
    this.invalidationListeners.add(listener);
    return () => {
      this.invalidationListeners.delete(listener);
    };
  };

  /** Evict cached listings, blob URLs and HTML bodies for one favorite (for example after edit or delete). */
  invalidateFavorite(account: string, favoriteId: number): void {
    this.evictWhere((entryAccount, entryFavoriteId) => entryAccount === account && entryFavoriteId === favoriteId);
    this.revision += 1;
    this.invalidatedFavorites.set(`${account}\0${favoriteId}`, this.revision);
    this.notifyInvalidation();
  }

  /** Abort in-flight work and revoke all cached blob URLs for one account (or all accounts). */
  clear(account?: string): void {
    this.evictWhere((entryAccount) => account === undefined || entryAccount === account);
    this.revision += 1;
    if (account === undefined) {
      this.globalClearRevision = this.revision;
      this.invalidatedAccounts.clear();
      this.invalidatedFavorites.clear();
    } else {
      this.invalidatedAccounts.set(account, this.revision);
      const prefix = `${account}\0`;
      for (const key of [...this.invalidatedFavorites.keys()]) {
        if (key.startsWith(prefix)) this.invalidatedFavorites.delete(key);
      }
    }
    this.notifyInvalidation();
  }

  /** Permanently close the store and revoke every cached blob URL. */
  close(): void {
    this.closed = true;
    this.clear();
    this.invalidationListeners.clear();
  }

  /** Diagnostic count of cached blob entries (for tests). */
  blobCount(): number {
    return this.blobs.size;
  }

  /** Diagnostic byte size of resolved blobs (for tests). */
  blobByteSize(): number {
    return this.blobBytes;
  }

  private notifyInvalidation(): void {
    for (const listener of [...this.invalidationListeners]) listener();
  }

  private evictWhere(predicate: (account: string, favoriteId: number | null) => boolean): void {
    for (const [key, entry] of [...this.items]) {
      if (predicate(entry.account, entry.favoriteId)) {
        entry.close();
        this.items.delete(key);
      }
    }
    for (const [key, entry] of [...this.blobs]) {
      if (predicate(entry.account, entry.favoriteId)) {
        this.discardBlob(key, entry);
      }
    }
    for (const [key, entry] of [...this.texts]) {
      if (predicate(entry.account, entry.favoriteId)) {
        entry.controller.abort();
        this.textBytes = Math.max(0, this.textBytes - entry.bytes);
        this.texts.delete(key);
      }
    }
  }

  private discardBlob(key: string, entry: BlobCacheEntry): void {
    this.blobs.delete(key);
    entry.controller.abort();
    if (entry.value) {
      this.blobBytes = Math.max(0, this.blobBytes - entry.value.byteLength);
      this.urlOps.revokeObjectURL(entry.value.url);
      entry.value = undefined;
    }
  }

  private trimBlobs(): void {
    for (const [key, entry] of [...this.blobs]) {
      if (this.blobBytes <= this.maxBlobBytes && this.blobs.size <= this.maxBlobEntries) break;
      if (entry.users === 0) this.discardBlob(key, entry);
    }
  }

  private trimTexts(): void {
    for (const [key, entry] of [...this.texts]) {
      if (this.textBytes <= this.maxTextBytes && this.texts.size <= this.maxTextEntries) break;
      if (entry.value !== undefined) {
        this.textBytes = Math.max(0, this.textBytes - entry.bytes);
        this.texts.delete(key);
      }
    }
  }
}
