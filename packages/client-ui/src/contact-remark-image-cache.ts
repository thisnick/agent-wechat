import { NativeApiError, type NativeWeChatClient } from "@agent-wechat/shared";
import type { BrowserCache, SavedBlob } from "./browser-cache.ts";
import { readableError } from "./readable-error.ts";

const DEFAULT_MAX_ENTRIES = 48;
const DEFAULT_MAX_BYTES = 32 * 1024 * 1024;

export type ContactRemarkImageFetcher = Pick<NativeWeChatClient, "contactRemarkImage">;
export type ContactRemarkImagePersistentStore = Pick<BrowserCache, "blob" | "saveBlob" | "deleteBlob">;

export type ContactRemarkImageUrlOps = {
  createObjectURL: (blob: Blob) => string;
  revokeObjectURL: (url: string) => void;
};

export type RemarkImageLoadResult =
  | { kind: "loaded"; url: string }
  | { kind: "not_set" }
  | { kind: "forbidden" }
  | { kind: "aborted" }
  | { kind: "error"; message: string };

type CachedEntry = {
  revision: string;
  url: string;
  contentType: string;
  bytes: number;
};

type PendingLoad = {
  revision: string;
  controller: AbortController;
  promise: Promise<RemarkImageLoadResult>;
};

export type RemarkImageInvalidation = { account?: string; contactId?: string };

const cacheKey = (account: string, contactId: string) => JSON.stringify([account, contactId]);
const blobKey = (contactId: string) => `remark-image:${contactId}`;

/**
 * Per-connection LRU cache for contacts' private remark images, keyed by account,
 * contact ID, and `remarkImageRevision`, backed by IndexedDB across reloads.
 */
export class ContactRemarkImageCache {
  private readonly client: ContactRemarkImageFetcher;
  private readonly persistent?: ContactRemarkImagePersistentStore;
  private readonly now: () => number;
  private readonly urlOps: ContactRemarkImageUrlOps;
  private readonly maxEntries: number;
  private readonly maxBytes: number;
  private readonly entries = new Map<string, CachedEntry>();
  private readonly pending = new Map<string, PendingLoad>();
  private readonly generations = new Map<string, number>();
  private readonly listeners = new Set<(event: RemarkImageInvalidation) => void>();
  private totalBytes = 0;
  private globalGeneration = 0;
  private closed = false;

  constructor(
    client: ContactRemarkImageFetcher,
    options: {
      persistent?: ContactRemarkImagePersistentStore;
      now?: () => number;
      urlOps?: ContactRemarkImageUrlOps;
      maxEntries?: number;
      maxBytes?: number;
    } = {},
  ) {
    this.client = client;
    this.persistent = options.persistent;
    this.now = options.now ?? Date.now;
    this.urlOps = options.urlOps ?? {
      createObjectURL: (blob) => URL.createObjectURL(blob),
      revokeObjectURL: (url) => URL.revokeObjectURL(url),
    };
    this.maxEntries = options.maxEntries ?? DEFAULT_MAX_ENTRIES;
    this.maxBytes = options.maxBytes ?? DEFAULT_MAX_BYTES;
  }

  subscribe(listener: (event: RemarkImageInvalidation) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private notify(event: RemarkImageInvalidation): void {
    for (const listener of [...this.listeners]) listener(event);
  }

  private generation(key: string): string {
    return `${this.globalGeneration}:${this.generations.get(key) ?? 0}`;
  }

  private bump(key?: string): void {
    if (key === undefined) {
      this.globalGeneration += 1;
      return;
    }
    this.generations.set(key, (this.generations.get(key) ?? 0) + 1);
  }

  private touch(key: string, entry: CachedEntry): void {
    this.entries.delete(key);
    this.entries.set(key, entry);
  }

  private evictOverflow(keepKey: string): void {
    for (const [key, entry] of [...this.entries]) {
      if (this.entries.size <= this.maxEntries && this.totalBytes <= this.maxBytes) break;
      if (key === keepKey) continue;
      this.entries.delete(key);
      this.totalBytes = Math.max(0, this.totalBytes - entry.bytes);
      this.urlOps.revokeObjectURL(entry.url);
      const [account, contactId] = JSON.parse(key) as [string, string];
      this.notify({ account, contactId });
    }
  }

  peek(account: string, contactId: string, revision: string): string | null {
    const key = cacheKey(account, contactId);
    const entry = this.entries.get(key);
    if (!entry || entry.revision !== revision) return null;
    this.touch(key, entry);
    return entry.url;
  }

  load(account: string, contactId: string, revision: string, options: { force?: boolean } = {}): Promise<RemarkImageLoadResult> {
    if (this.closed) return Promise.resolve({ kind: "aborted" });
    const key = cacheKey(account, contactId);
    const force = options.force === true;

    if (!force) {
      const inFlight = this.pending.get(key);
      if (inFlight && inFlight.revision === revision) return inFlight.promise;
      const cached = this.entries.get(key);
      if (cached && cached.revision === revision) {
        this.touch(key, cached);
        return Promise.resolve({ kind: "loaded", url: cached.url });
      }
    }

    const previous = this.pending.get(key);
    if (previous) {
      previous.controller.abort();
      this.pending.delete(key);
    }

    const controller = new AbortController();
    const expectedGen = this.generation(key);
    const record: PendingLoad = {
      revision,
      controller,
      promise: Promise.resolve({ kind: "aborted" }),
    };

    const stale = () => this.closed || controller.signal.aborted || this.generation(key) !== expectedGen;

    const run = async (): Promise<RemarkImageLoadResult> => {
      try {
        if (!force && this.persistent) {
          let saved: SavedBlob | undefined;
          try {
            saved = await this.persistent.blob("media", account, blobKey(contactId));
          } catch {
            saved = undefined;
          }
          if (stale()) return { kind: "aborted" };
          if (saved && saved.etag === revision && saved.blob.size > 0) {
            return { kind: "loaded", url: this.commit(key, revision, saved.blob, saved.blob.type || "image/jpeg") };
          }
        }

        const reply = await this.client.contactRemarkImage(account, contactId, controller.signal);
        if (stale()) return { kind: "aborted" };
        const blob = new Blob([new Uint8Array(reply.bytes)], { type: reply.contentType });
        const url = this.commit(key, revision, blob, reply.contentType);
        if (this.persistent) {
          this.persistent.saveBlob("media", account, blobKey(contactId), {
            blob,
            checkedAt: this.now(),
            etag: revision,
          });
        }
        return { kind: "loaded", url };
      } catch (error) {
        if (stale()) return { kind: "aborted" };
        if (error instanceof NativeApiError) {
          if (error.code === "contact_remark_image_not_set" || error.status === 404) return { kind: "not_set" };
          if (error.status === 403 || error.status === 401) return { kind: "forbidden" };
        }
        return { kind: "error", message: readableError(error) };
      } finally {
        if (this.pending.get(key) === record) this.pending.delete(key);
      }
    };

    record.promise = run();
    this.pending.set(key, record);
    return record.promise;
  }

  private commit(key: string, revision: string, blob: Blob, contentType: string): string {
    const nextUrl = this.urlOps.createObjectURL(blob);
    const previous = this.entries.get(key);
    if (previous) {
      this.entries.delete(key);
      this.totalBytes = Math.max(0, this.totalBytes - previous.bytes);
    }
    const bytes = blob.size;
    this.entries.set(key, { revision, url: nextUrl, contentType, bytes });
    this.totalBytes += bytes;
    if (previous && previous.url !== nextUrl) this.urlOps.revokeObjectURL(previous.url);
    this.evictOverflow(key);
    return nextUrl;
  }

  remove(account: string, contactId: string): void {
    const key = cacheKey(account, contactId);
    this.bump(key);
    const inFlight = this.pending.get(key);
    if (inFlight) {
      inFlight.controller.abort();
      this.pending.delete(key);
    }
    const existing = this.entries.get(key);
    if (existing) {
      this.entries.delete(key);
      this.totalBytes = Math.max(0, this.totalBytes - existing.bytes);
      this.urlOps.revokeObjectURL(existing.url);
    }
    this.persistent?.deleteBlob("media", account, blobKey(contactId));
    this.notify({ account, contactId });
  }

  clear(account?: string): void {
    if (account !== undefined) {
      for (const [key, inFlight] of [...this.pending]) {
        if ((JSON.parse(key) as string[])[0] === account) {
          this.bump(key);
          inFlight.controller.abort();
          this.pending.delete(key);
        }
      }
      for (const [key, entry] of [...this.entries]) {
        if ((JSON.parse(key) as string[])[0] === account) {
          this.bump(key);
          this.entries.delete(key);
          this.totalBytes = Math.max(0, this.totalBytes - entry.bytes);
          this.urlOps.revokeObjectURL(entry.url);
        }
      }
      this.notify({ account });
      return;
    }
    this.bump();
    for (const inFlight of this.pending.values()) inFlight.controller.abort();
    this.pending.clear();
    for (const entry of this.entries.values()) this.urlOps.revokeObjectURL(entry.url);
    this.entries.clear();
    this.totalBytes = 0;
    this.notify({});
  }

  close(): void {
    this.closed = true;
    this.clear();
    this.listeners.clear();
  }
}
