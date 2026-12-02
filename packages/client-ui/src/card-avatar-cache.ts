import type { NativeWeChatClient } from "@agent-wechat/shared";

type CardAvatarFetcher = Pick<NativeWeChatClient, "messageCardAvatar">;

type CacheEntry = {
  account: string;
  url: string;
  refs: number;
  onInvalidate: Set<() => void>;
};

type InflightEntry = {
  account: string;
  controller: AbortController;
  listeners: Set<(entry: CacheEntry | null) => void>;
};

export type CardAvatarUrlOps = {
  createObjectURL: (blob: Blob) => string;
  revokeObjectURL: (url: string) => void;
};

const DEFAULT_MAX_CARD_AVATARS = 128;

/**
 * Bounded, ref-counted blob-URL cache for contact-card avatars proxied through
 * `GET /v1/accounts/{account}/messages/{id}/card-avatar`.
 */
export class CardAvatarCache {
  private readonly client: CardAvatarFetcher;
  private readonly maxEntries: number;
  private readonly urlOps: CardAvatarUrlOps;
  private readonly entries = new Map<string, CacheEntry>();
  private readonly pending = new Map<string, InflightEntry>();
  private readonly accountGenerations = new Map<string, number>();
  private readonly keyGenerations = new Map<string, number>();
  private globalGeneration = 0;

  constructor(
    client: CardAvatarFetcher,
    options: { maxEntries?: number; urlOps?: CardAvatarUrlOps } = {},
  ) {
    this.client = client;
    this.maxEntries = options.maxEntries ?? DEFAULT_MAX_CARD_AVATARS;
    this.urlOps = options.urlOps ?? {
      createObjectURL: (blob) => URL.createObjectURL(blob),
      revokeObjectURL: (url) => URL.revokeObjectURL(url),
    };
  }

  private key(account: string, messageId: string): string {
    return `${account}\0${messageId}`;
  }

  private generation(account: string, key: string): string {
    return `${this.globalGeneration}:${this.accountGenerations.get(account) ?? 0}:${this.keyGenerations.get(key) ?? 0}`;
  }

  peek(account: string, messageId: string): string {
    return this.entries.get(this.key(account, messageId))?.url ?? "";
  }

  /**
   * Pin a card avatar for an active consumer, fetching on cache miss.
   * Immediately delivers `""` on a cache miss so stale URLs from a prior
   * message are never retained across prop changes.
   */
  acquire(
    account: string,
    messageId: string,
    onUrl: (url: string) => void,
  ): () => void {
    const key = this.key(account, messageId);
    let active = true;
    let pinned: CacheEntry | null = null;
    const onInvalidate = () => {
      pinned = null;
      if (active) onUrl("");
    };

    const existing = this.entries.get(key);
    if (existing) {
      // Touch LRU order.
      this.entries.delete(key);
      this.entries.set(key, existing);
      existing.refs += 1;
      existing.onInvalidate.add(onInvalidate);
      pinned = existing;
      onUrl(existing.url);
      return () => {
        active = false;
        if (pinned) {
          pinned.refs = Math.max(0, pinned.refs - 1);
          pinned.onInvalidate.delete(onInvalidate);
          pinned = null;
          this.trim(this.maxEntries);
        }
      };
    }

    onUrl("");

    let inflight = this.pending.get(key);
    if (!inflight) {
      const controller = new AbortController();
      const created: InflightEntry = {
        account,
        controller,
        listeners: new Set(),
      };
      inflight = created;
      this.pending.set(key, created);
      const gen = this.generation(account, key);

      void this.client
        .messageCardAvatar(account, messageId, controller.signal)
        .then(({ bytes, contentType }) => {
          if (this.pending.get(key) === created) this.pending.delete(key);
          if (
            controller.signal.aborted ||
            gen !== this.generation(account, key) ||
            created.listeners.size === 0
          ) {
            for (const notify of [...created.listeners]) notify(null);
            created.listeners.clear();
            return;
          }
          const copy = new Uint8Array(bytes.byteLength);
          copy.set(bytes);
          const blob = new Blob([copy.buffer], { type: contentType });
          const objectUrl = this.urlOps.createObjectURL(blob);
          this.trim(Math.max(0, this.maxEntries - 1));
          const entry: CacheEntry = {
            account,
            url: objectUrl,
            refs: 0,
            onInvalidate: new Set(),
          };
          this.entries.set(key, entry);
          const listeners = [...created.listeners];
          created.listeners.clear();
          for (const notify of listeners) notify(entry);
          this.trim(this.maxEntries);
        })
        .catch(() => {
          if (this.pending.get(key) === created) this.pending.delete(key);
          const listeners = [...created.listeners];
          created.listeners.clear();
          for (const notify of listeners) notify(null);
        });
    }

    const listener = (entry: CacheEntry | null) => {
      if (!active || !entry) return;
      if (this.entries.get(key) !== entry) return;
      entry.refs += 1;
      entry.onInvalidate.add(onInvalidate);
      pinned = entry;
      onUrl(entry.url);
    };
    inflight.listeners.add(listener);

    return () => {
      active = false;
      if (pinned) {
        pinned.refs = Math.max(0, pinned.refs - 1);
        pinned.onInvalidate.delete(onInvalidate);
        pinned = null;
        this.trim(this.maxEntries);
      }
      if (inflight && inflight.listeners.delete(listener)) {
        if (inflight.listeners.size === 0) {
          inflight.controller.abort();
          if (this.pending.get(key) === inflight) this.pending.delete(key);
        }
      }
    };
  }

  private trim(limit: number): void {
    if (this.entries.size <= limit) return;
    for (const [key, entry] of this.entries) {
      if (this.entries.size <= limit) break;
      if (entry.refs > 0) continue;
      this.entries.delete(key);
      this.urlOps.revokeObjectURL(entry.url);
    }
  }

  invalidate(account: string, messageId: string): void {
    const key = this.key(account, messageId);
    this.keyGenerations.set(key, (this.keyGenerations.get(key) ?? 0) + 1);
    const inflight = this.pending.get(key);
    if (inflight) {
      this.pending.delete(key);
      inflight.controller.abort();
      inflight.listeners.clear();
    }
    const entry = this.entries.get(key);
    if (entry) {
      this.entries.delete(key);
      this.urlOps.revokeObjectURL(entry.url);
      for (const notify of [...entry.onInvalidate]) notify();
      entry.onInvalidate.clear();
    }
  }

  clear(account?: string): void {
    if (account === undefined) {
      this.close();
      return;
    }
    this.accountGenerations.set(
      account,
      (this.accountGenerations.get(account) ?? 0) + 1,
    );
    for (const [key, inflight] of [...this.pending]) {
      if (inflight.account !== account) continue;
      this.pending.delete(key);
      inflight.controller.abort();
      inflight.listeners.clear();
    }
    for (const [key, entry] of [...this.entries]) {
      if (entry.account !== account) continue;
      this.entries.delete(key);
      this.urlOps.revokeObjectURL(entry.url);
      for (const notify of [...entry.onInvalidate]) notify();
      entry.onInvalidate.clear();
    }
  }

  close(): void {
    this.globalGeneration += 1;
    for (const inflight of this.pending.values()) {
      inflight.controller.abort();
      inflight.listeners.clear();
    }
    this.pending.clear();
    for (const entry of this.entries.values()) {
      this.urlOps.revokeObjectURL(entry.url);
      for (const notify of [...entry.onInvalidate]) notify();
      entry.onInvalidate.clear();
    }
    this.entries.clear();
  }
}

const cardAvatarCaches = new WeakMap<NativeWeChatClient, CardAvatarCache>();

export function cardAvatarCacheFor(client: NativeWeChatClient): CardAvatarCache {
  let cache = cardAvatarCaches.get(client);
  if (!cache) {
    cache = new CardAvatarCache(client);
    cardAvatarCaches.set(client, cache);
  }
  return cache;
}

export function clearCardAvatars(
  client: NativeWeChatClient,
  account?: string,
): void {
  cardAvatarCaches.get(client)?.clear(account);
}

export function invalidateCardAvatar(
  client: NativeWeChatClient,
  account: string,
  messageId: string,
): void {
  cardAvatarCaches.get(client)?.invalidate(account, messageId);
}

export function closeCardAvatars(client: NativeWeChatClient): void {
  cardAvatarCaches.get(client)?.close();
}
