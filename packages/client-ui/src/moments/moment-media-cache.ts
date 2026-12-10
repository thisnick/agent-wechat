import type { MomentMediaVariant, NativeWeChatClient } from "@agent-wechat/shared";

export type MomentMediaFetcher = Pick<NativeWeChatClient, "momentMediaContent">;

export type MomentMediaUrlOps = {
  createObjectURL: (blob: Blob) => string;
  revokeObjectURL: (url: string) => void;
};

export type MomentMediaValue = {
  url: string;
  contentType: string;
  byteLength: number;
};

type CacheEntry = {
  account: string;
  postId: string;
  users: number;
  controller: AbortController;
  ready: Promise<MomentMediaValue>;
  value?: MomentMediaValue;
};

const DEFAULT_MAX_BYTES = 64 * 1024 * 1024;
const DEFAULT_MAX_ENTRIES = 128;

/**
 * Bounded, ref-counted LRU blob-URL lease cache for Moments photos, videos and
 * thumbnails served by `GET /v1/accounts/{account}/moments/{id}/media/{index}/content`.
 *
 * Visible consumers pin their entries; idle entries are evicted over budget and
 * revoked via `URL.revokeObjectURL`. Account switch, sign-out and disconnect
 * abort pending fetches and revoke all matching blob URLs.
 */
export class MomentMediaCache {
  private readonly client: MomentMediaFetcher;
  private readonly maxBytes: number;
  private readonly maxEntries: number;
  private readonly urlOps: MomentMediaUrlOps;
  private readonly entries = new Map<string, CacheEntry>();
  private readonly accountGenerations = new Map<string, number>();
  private globalGeneration = 0;
  private bytes = 0;
  private closed = false;

  constructor(
    client: MomentMediaFetcher,
    options: {
      maxBytes?: number;
      maxEntries?: number;
      urlOps?: MomentMediaUrlOps;
    } = {},
  ) {
    this.client = client;
    this.maxBytes = options.maxBytes ?? DEFAULT_MAX_BYTES;
    this.maxEntries = options.maxEntries ?? DEFAULT_MAX_ENTRIES;
    this.urlOps = options.urlOps ?? {
      createObjectURL: (blob) => URL.createObjectURL(blob),
      revokeObjectURL: (url) => URL.revokeObjectURL(url),
    };
  }

  private key(account: string, postId: string, index: number, variant: MomentMediaVariant): string {
    return `${account}\0${postId}\0${index}\0${variant}`;
  }

  private generation(account: string): string {
    return `${this.globalGeneration}:${this.accountGenerations.get(account) ?? 0}`;
  }

  /** Returns the already-resolved blob URL if cached, without pinning or fetching. */
  peek(account: string, postId: string, index: number, variant: MomentMediaVariant): MomentMediaValue | undefined {
    return this.entries.get(this.key(account, postId, index, variant))?.value;
  }

  /**
   * Pin one media item for an active consumer, deduplicating concurrent requests
   * and fetching on cache miss. Call `release()` on unmount or prop change.
   */
  acquire(
    account: string,
    postId: string,
    index: number,
    variant: MomentMediaVariant,
  ): {
    ready: Promise<MomentMediaValue>;
    release: () => void;
  } {
    if (this.closed) {
      return {
        ready: Promise.reject(new DOMException("Moment media cache is closed", "AbortError")),
        release: () => {},
      };
    }
    const key = this.key(account, postId, index, variant);
    let entry = this.entries.get(key);
    if (!entry) {
      const controller = new AbortController();
      const gen = this.generation(account);
      const loading: CacheEntry = {
        account,
        postId,
        users: 0,
        controller,
        ready: Promise.resolve()
          .then(async () => {
            const content = await this.client.momentMediaContent(account, postId, index, {
              variant,
              signal: controller.signal,
            });
            if (this.closed || this.entries.get(key) !== loading || gen !== this.generation(account)) {
              throw new DOMException("Moment media was discarded", "AbortError");
            }
            const copy = new Uint8Array(content.bytes.byteLength);
            copy.set(content.bytes);
            const blob = new Blob([copy.buffer], { type: content.contentType });
            const value: MomentMediaValue = {
              url: this.urlOps.createObjectURL(blob),
              contentType: content.contentType,
              byteLength: blob.size,
            };
            loading.value = value;
            this.bytes += value.byteLength;
            this.trim();
            return value;
          })
          .catch((error) => {
            if (this.entries.get(key) === loading) this.discard(key, loading);
            throw error;
          }),
      };
      // Prevent unhandled rejection when a caller drops its lease before the fetch settles.
      void loading.ready.catch(() => {});
      entry = loading;
      this.entries.set(key, loading);
    }

    const held = entry;
    held.users += 1;
    // Touch LRU order.
    this.entries.delete(key);
    this.entries.set(key, held);
    this.trim();

    let released = false;
    return {
      ready: held.ready,
      release: () => {
        if (released) return;
        released = true;
        held.users = Math.max(0, held.users - 1);
        if (held.users === 0 && !held.value && this.entries.get(key) === held) {
          // Cancel unpinned in-flight fetch so fast scrolling does not pile up downloads.
          this.discard(key, held);
          return;
        }
        this.trim();
      },
    };
  }

  /** Evict all cached and in-flight entries for one post (for example after deletion). */
  evictPost(account: string, postId: string): void {
    for (const [key, entry] of [...this.entries]) {
      if (entry.account === account && entry.postId === postId) this.discard(key, entry);
    }
  }

  /** Abort in-flight downloads and revoke all cached blob URLs for an account (or all accounts). */
  clear(account?: string): void {
    if (account === undefined) {
      this.globalGeneration += 1;
      for (const [key, entry] of [...this.entries]) this.discard(key, entry);
      return;
    }
    this.accountGenerations.set(account, (this.accountGenerations.get(account) ?? 0) + 1);
    for (const [key, entry] of [...this.entries]) {
      if (entry.account === account) this.discard(key, entry);
    }
  }

  /** Permanently close the cache and release every blob URL. */
  close(): void {
    this.closed = true;
    this.clear();
  }

  /** Current count of cached entries (for diagnostics and tests). */
  size(): number {
    return this.entries.size;
  }

  /** Current bytes held by resolved blob entries (for diagnostics and tests). */
  byteSize(): number {
    return this.bytes;
  }

  private discard(key: string, entry: CacheEntry): void {
    this.entries.delete(key);
    entry.controller.abort();
    if (entry.value) {
      this.bytes = Math.max(0, this.bytes - entry.value.byteLength);
      this.urlOps.revokeObjectURL(entry.value.url);
      entry.value = undefined;
    }
  }

  private trim(): void {
    for (const [key, entry] of [...this.entries]) {
      if (this.bytes <= this.maxBytes && this.entries.size <= this.maxEntries) break;
      if (entry.users === 0) this.discard(key, entry);
    }
  }
}
