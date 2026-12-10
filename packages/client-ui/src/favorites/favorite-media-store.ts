import { NATIVE_MAX_SOURCE_BYTES, NativeApiError, type MediaAsset, type MediaJob, type NativeWeChatClient } from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { mediaJobEnded } from "../media-inbox.ts";
import { pause, readableError } from "../session.ts";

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

export type FavoriteMediaErrorKind = "expired" | "unsupported" | "not_found" | "failed";

export type FavoriteMediaErrorInfo = {
  kind: FavoriteMediaErrorKind;
  code: string | null;
  message: string;
  retryable: boolean;
};

export type FavoriteItemMediaState = {
  assets: MediaAsset[];
  jobs: Record<string, MediaJob>;
  starting: string[];
  assetErrors: Record<string, FavoriteMediaErrorInfo>;
  loaded: boolean;
  loading: boolean;
  error: FavoriteMediaErrorInfo | null;
};

export type FavoriteAssetViewKind = "loading" | "pending" | "downloading" | "available" | "expired" | "unsupported" | "failed" | "not_found";

export type FavoriteAssetView = {
  kind: FavoriteAssetViewKind;
  progress: number | undefined;
  error: FavoriteMediaErrorInfo | null;
  canCancel: boolean;
  cancelling: boolean;
  retryable: boolean;
  byteLength: number | null;
};

const DEFAULT_POLL_MS = 600;
const DEFAULT_MAX_ENTRIES = 200;
const DEFAULT_MAX_BLOB_BYTES = 64 * 1024 * 1024;
const DEFAULT_MAX_BLOB_ENTRIES = 128;
const DEFAULT_MAX_TEXT_BYTES = 4 * 1024 * 1024;
const DEFAULT_MAX_TEXT_ENTRIES = 64;
const MAX_NOTE_HTML_BYTES = 4 * 1024 * 1024;

/** True when a favorite asset's bytes are verified and locally cached for its own variant. */
export function isFavoriteAssetCached(asset: MediaAsset | undefined): boolean {
  return Boolean(asset && asset.state === "available" && asset.actualVariant === asset.variant);
}

/**
 * Strictly enforce the Favorites auto-download contract:
 * only assets explicitly flagged `autoDownloadAllowed === true` by the daemon
 * (thumbnails and pictures <= 5 MiB) may download without a user tap.
 */
export function isFavoriteAutoDownloadEligible(asset: MediaAsset | undefined): boolean {
  return Boolean(asset && asset.state === "pending" && asset.autoDownloadAllowed === true);
}

/** Pick the thumbnail copy of a favorite item, if advertised. */
export function selectFavoriteThumbnail(assets: readonly MediaAsset[]): MediaAsset | undefined {
  return assets.find((asset) => asset.variant === "thumbnail");
}

/** Pick the original copy of a favorite item, if advertised. */
export function selectFavoriteOriginal(assets: readonly MediaAsset[]): MediaAsset | undefined {
  return assets.find((asset) => asset.variant === "original");
}

/** Stable cache key for one verified asset's blob URL. */
export function favoriteAssetBlobKey(asset: MediaAsset): string {
  return JSON.stringify([
    asset.accountId,
    asset.favoriteId ?? null,
    asset.itemId ?? null,
    asset.id,
    asset.variant,
    asset.actualVariant,
    asset.sha256,
    asset.contentType,
    asset.byteLength,
  ]);
}

/** Map a machine-readable daemon error/reason code to an honest localized message. */
export function classifyFavoriteMediaCode(
  code: string | null,
  fallbackKind: FavoriteMediaErrorKind,
  retryable: boolean,
  fallbackMessage?: string,
): FavoriteMediaErrorInfo {
  if (code === "media_expired" || code === "media_cancelled") {
    return { kind: "expired", code, message: t("favorites.mediaExpired"), retryable: false };
  }
  if (code === "media_key_missing") {
    return { kind: "unsupported", code, message: t("favorites.mediaKeyMissing"), retryable: false };
  }
  if (code === "media_metadata_invalid" || code === "media_metadata_unavailable" || code === "unsupported_media" || code === "unsupported_media_variant") {
    return { kind: "unsupported", code, message: t("favorites.mediaUnsupported"), retryable: false };
  }
  if (code === "favorite_not_found" || code === "favorite_item_not_found" || code === "media_asset_not_found") {
    return { kind: "not_found", code, message: t("favorites.mediaNotFound"), retryable: false };
  }
  if (code === "media_source_changed") {
    return { kind: "failed", code, message: t("favorites.mediaSourceChanged"), retryable: true };
  }
  if (code === "media_queue_full") {
    return { kind: "failed", code, message: t("favorites.mediaQueueFull"), retryable: true };
  }
  if (code === "media_disconnected" || code === "transport_unavailable") {
    return { kind: "failed", code, message: t("favorites.mediaDisconnected"), retryable: true };
  }
  const message =
    fallbackKind === "expired"
      ? t("favorites.mediaExpired")
      : fallbackKind === "unsupported"
        ? t("favorites.mediaUnsupported")
        : fallbackKind === "not_found"
          ? t("favorites.mediaNotFound")
          : fallbackMessage || t("favorites.mediaFailed");
  return {
    kind: fallbackKind,
    code,
    message,
    retryable: fallbackKind === "failed" ? retryable : false,
  };
}

/** Classify a thrown Favorites media API error using typed status and error codes. */
export function classifyFavoriteMediaError(error: unknown): FavoriteMediaErrorInfo {
  if (error instanceof NativeApiError) {
    if (error.status === 410 || error.code === "media_expired") {
      return classifyFavoriteMediaCode(error.code, "expired", false);
    }
    if (error.status === 404 || error.code === "favorite_not_found" || error.code === "favorite_item_not_found") {
      return classifyFavoriteMediaCode(error.code, "not_found", false);
    }
    return classifyFavoriteMediaCode(error.code, "failed", error.retryable, readableError(error));
  }
  return { kind: "failed", code: null, message: readableError(error), retryable: true };
}

/** Compute the unified presentation state for one asset within a favorite item entry. */
export function resolveFavoriteAssetView(asset: MediaAsset | undefined, state: FavoriteItemMediaState): FavoriteAssetView {
  if (!state.loaded) {
    return { kind: "loading", progress: undefined, error: null, canCancel: false, cancelling: false, retryable: false, byteLength: null };
  }
  if (state.error && !asset) {
    return {
      kind: state.error.kind,
      progress: undefined,
      error: state.error,
      canCancel: false,
      cancelling: false,
      retryable: state.error.retryable,
      byteLength: null,
    };
  }
  if (!asset) {
    return {
      kind: "unsupported",
      progress: undefined,
      error: classifyFavoriteMediaCode("media_metadata_unavailable", "unsupported", false),
      canCancel: false,
      cancelling: false,
      retryable: false,
      byteLength: null,
    };
  }

  const job = state.jobs[asset.id];
  const byteLength = asset.byteLength ?? asset.advertisedByteLength ?? job?.totalBytes ?? null;
  if (isFavoriteAssetCached(asset)) {
    return { kind: "available", progress: 100, error: null, canCancel: false, cancelling: false, retryable: false, byteLength };
  }

  const activeJob = job && !mediaJobEnded(job) ? job : undefined;
  const working = state.starting.includes(asset.id) || Boolean(activeJob);
  if (working) {
    const progress =
      activeJob?.totalBytes && activeJob.totalBytes > 0 ? Math.min(100, Math.round((activeJob.completedBytes / activeJob.totalBytes) * 100)) : undefined;
    return {
      kind: "downloading",
      progress,
      error: null,
      canCancel: Boolean(activeJob && !activeJob.cancelRequested),
      cancelling: Boolean(activeJob?.cancelRequested),
      retryable: false,
      byteLength,
    };
  }

  const explicitError = state.assetErrors[asset.id];
  if (explicitError) {
    return {
      kind: explicitError.kind,
      progress: undefined,
      error: explicitError,
      canCancel: false,
      cancelling: false,
      retryable: explicitError.retryable,
      byteLength,
    };
  }

  const reason = asset.reason ?? job?.reason ?? null;
  if (asset.state === "expired" || job?.state === "expired" || reason === "media_expired") {
    const info = classifyFavoriteMediaCode(reason ?? "media_expired", "expired", false);
    return { kind: "expired", progress: undefined, error: info, canCancel: false, cancelling: false, retryable: false, byteLength };
  }
  if (asset.state === "unsupported" || job?.state === "unsupported") {
    const info = classifyFavoriteMediaCode(reason, "unsupported", false);
    return { kind: "unsupported", progress: undefined, error: info, canCancel: false, cancelling: false, retryable: false, byteLength };
  }
  if (asset.state === "failed" || asset.state === "cancelled" || job?.state === "failed" || job?.state === "cancelled") {
    const retryable = asset.retryable || job?.retryable === true;
    const info = classifyFavoriteMediaCode(reason, "failed", retryable);
    return { kind: "failed", progress: undefined, error: info, canCancel: false, cancelling: false, retryable: info.retryable, byteLength };
  }

  return { kind: "pending", progress: undefined, error: null, canCancel: false, cancelling: false, retryable: asset.retryable, byteLength };
}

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

  /** Evict cached listings, blob URLs and HTML bodies for one favorite (for example after edit or delete). */
  invalidateFavorite(account: string, favoriteId: number): void {
    for (const [key, entry] of [...this.items]) {
      if (entry.account === account && entry.favoriteId === favoriteId) {
        entry.close();
        this.items.delete(key);
      }
    }
    for (const [key, entry] of [...this.blobs]) {
      if (entry.account === account && entry.favoriteId === favoriteId) {
        this.discardBlob(key, entry);
      }
    }
    for (const [key, entry] of [...this.texts]) {
      if (entry.account === account && entry.favoriteId === favoriteId) {
        entry.controller.abort();
        this.textBytes = Math.max(0, this.textBytes - entry.bytes);
        this.texts.delete(key);
      }
    }
  }

  /** Abort in-flight work and revoke all cached blob URLs for one account (or all accounts). */
  clear(account?: string): void {
    for (const [key, entry] of [...this.items]) {
      if (account === undefined || entry.account === account) {
        entry.close();
        this.items.delete(key);
      }
    }
    for (const [key, entry] of [...this.blobs]) {
      if (account === undefined || entry.account === account) {
        this.discardBlob(key, entry);
      }
    }
    for (const [key, entry] of [...this.texts]) {
      if (account === undefined || entry.account === account) {
        entry.controller.abort();
        this.textBytes = Math.max(0, this.textBytes - entry.bytes);
        this.texts.delete(key);
      }
    }
  }

  /** Permanently close the store and revoke every cached blob URL. */
  close(): void {
    this.closed = true;
    this.clear();
  }

  /** Diagnostic count of cached blob entries (for tests). */
  blobCount(): number {
    return this.blobs.size;
  }

  /** Diagnostic byte size of resolved blobs (for tests). */
  blobByteSize(): number {
    return this.blobBytes;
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
