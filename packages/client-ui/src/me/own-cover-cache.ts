import type { NativeWeChatClient, OwnProfileView } from "@agent-wechat/shared";
import type { BrowserCache, SavedBlob } from "../browser-cache.ts";

const OWN_COVER_BLOB_ID = "own-cover";

export type OwnCoverFetcher = Pick<NativeWeChatClient, "ownCover">;

export type OwnCoverPersistentStore = Pick<BrowserCache, "blob" | "saveBlob" | "deleteBlob">;

export type OwnCoverUrlOps = {
  createObjectURL: (blob: Blob) => string;
  revokeObjectURL: (url: string) => void;
};

type CoverEntry = {
  revision: string;
  url: string;
  contentType: string;
};

type PendingLoad = {
  revision: string;
  controller: AbortController;
  promise: Promise<string | null>;
};

/**
 * Per-connection cache for each account's personal Moments cover blob URL and
 * latest `OwnProfileView`, backed by `BrowserCache` IndexedDB across reloads.
 *
 * Invalidated whenever `cover.revision` changes, the cover is cleared, the
 * account signs out, local cache is cleared, or the connection closes.
 */
export class OwnCoverCache {
  private readonly client: OwnCoverFetcher;
  private readonly persistent?: OwnCoverPersistentStore;
  private readonly now: () => number;
  private readonly urlOps: OwnCoverUrlOps;
  private readonly entries = new Map<string, CoverEntry>();
  private readonly profiles = new Map<string, OwnProfileView>();
  private readonly pending = new Map<string, PendingLoad>();
  private readonly accountGenerations = new Map<string, number>();
  private readonly listeners = new Map<string, Set<() => void>>();
  private globalGeneration = 0;
  private closed = false;

  constructor(
    client: OwnCoverFetcher,
    options: {
      persistent?: OwnCoverPersistentStore;
      now?: () => number;
      urlOps?: OwnCoverUrlOps;
    } = {},
  ) {
    this.client = client;
    this.persistent = options.persistent;
    this.now = options.now ?? Date.now;
    this.urlOps = options.urlOps ?? {
      createObjectURL: (blob) => URL.createObjectURL(blob),
      revokeObjectURL: (url) => URL.revokeObjectURL(url),
    };
  }

  private generation(account: string): string {
    return `${this.globalGeneration}:${this.accountGenerations.get(account) ?? 0}`;
  }

  private bump(account?: string): void {
    if (account === undefined) {
      this.globalGeneration += 1;
      return;
    }
    this.accountGenerations.set(account, (this.accountGenerations.get(account) ?? 0) + 1);
  }

  private notify(account: string): void {
    const set = this.listeners.get(account);
    if (!set) return;
    for (const listener of [...set]) listener();
  }

  subscribe(account: string, listener: () => void): () => void {
    let set = this.listeners.get(account);
    if (!set) {
      set = new Set();
      this.listeners.set(account, set);
    }
    set.add(listener);
    return () => {
      const current = this.listeners.get(account);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) this.listeners.delete(account);
    };
  }

  peekProfile(account: string): OwnProfileView | null {
    return this.profiles.get(account) ?? null;
  }

  rememberProfile(account: string, profile: OwnProfileView): void {
    if (this.closed) return;
    this.profiles.set(account, profile);
  }

  peek(account: string, revision?: string | null): string | null {
    const entry = this.entries.get(account);
    if (!entry) return null;
    if (revision != null && entry.revision !== revision) return null;
    return entry.url;
  }

  load(account: string, revision: string | null, options: { force?: boolean } = {}): Promise<string | null> {
    if (this.closed) return Promise.resolve(null);
    const key = revision ?? "present";
    const force = options.force === true;

    if (!force) {
      const inFlight = this.pending.get(account);
      if (inFlight && inFlight.revision === key) return inFlight.promise;
      const cached = this.entries.get(account);
      if (cached && cached.revision === key) return Promise.resolve(cached.url);
    }

    const previous = this.pending.get(account);
    if (previous) {
      previous.controller.abort();
      this.pending.delete(account);
    }

    const controller = new AbortController();
    const expectedGeneration = this.generation(account);
    const persistableRevision = revision && revision.length > 0 ? revision : null;

    const record: PendingLoad = {
      revision: key,
      controller,
      promise: Promise.resolve(null),
    };

    const run = async (): Promise<string | null> => {
      try {
        if (!force && persistableRevision && this.persistent) {
          let saved: SavedBlob | undefined;
          try {
            saved = await this.persistent.blob("media", account, OWN_COVER_BLOB_ID);
          } catch {
            saved = undefined;
          }
          if (this.closed || controller.signal.aborted || this.generation(account) !== expectedGeneration) {
            return null;
          }
          if (saved && saved.etag === persistableRevision && saved.blob.size > 0) {
            return this.commit(account, key, saved.blob, saved.blob.type || "image/jpeg");
          }
        }

        const reply = await this.client.ownCover(account, controller.signal);
        if (this.closed || controller.signal.aborted || this.generation(account) !== expectedGeneration) {
          return null;
        }
        const blob = new Blob([new Uint8Array(reply.bytes)], { type: reply.contentType });
        const url = this.commit(account, key, blob, reply.contentType);
        if (persistableRevision && this.persistent) {
          this.persistent.saveBlob("media", account, OWN_COVER_BLOB_ID, {
            blob,
            checkedAt: this.now(),
            etag: persistableRevision,
          });
        }
        return url;
      } catch {
        return null;
      } finally {
        if (this.pending.get(account) === record) this.pending.delete(account);
      }
    };

    record.promise = run();
    this.pending.set(account, record);
    return record.promise;
  }

  private commit(account: string, revision: string, blob: Blob, contentType: string): string {
    const nextUrl = this.urlOps.createObjectURL(blob);
    const previous = this.entries.get(account);
    this.entries.set(account, { revision, url: nextUrl, contentType });
    if (previous && previous.url !== nextUrl) this.urlOps.revokeObjectURL(previous.url);
    this.notify(account);
    return nextUrl;
  }

  remove(account: string): void {
    this.bump(account);
    const inFlight = this.pending.get(account);
    if (inFlight) {
      inFlight.controller.abort();
      this.pending.delete(account);
    }
    const existing = this.entries.get(account);
    if (existing) {
      this.entries.delete(account);
      this.urlOps.revokeObjectURL(existing.url);
    }
    this.persistent?.deleteBlob("media", account, OWN_COVER_BLOB_ID);
    this.notify(account);
  }

  clear(account?: string): void {
    this.bump(account);
    if (account !== undefined) {
      const inFlight = this.pending.get(account);
      if (inFlight) {
        inFlight.controller.abort();
        this.pending.delete(account);
      }
      this.profiles.delete(account);
      const existing = this.entries.get(account);
      if (existing) {
        this.entries.delete(account);
        this.urlOps.revokeObjectURL(existing.url);
      }
      this.notify(account);
      return;
    }
    for (const inFlight of this.pending.values()) inFlight.controller.abort();
    this.pending.clear();
    this.profiles.clear();
    const accounts = [...this.entries.keys()];
    for (const entry of this.entries.values()) this.urlOps.revokeObjectURL(entry.url);
    this.entries.clear();
    for (const acc of accounts) this.notify(acc);
  }

  close(): void {
    this.closed = true;
    this.clear();
    this.listeners.clear();
  }
}
