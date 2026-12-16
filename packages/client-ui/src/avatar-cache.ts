import { NativeApiError, type NativeWeChatClient } from "@agent-wechat/shared";
import type { BrowserCache } from "./browser-cache.ts";
import { pause } from "./session.ts";

const AVATAR_TTL = 3_600_000;
const RETRY_DELAY = 10_000;
const IDLE_BYTE_LIMIT = 24 * 1024 * 1024;

export class AvatarCache {
  private client: NativeWeChatClient;
  private persistent?: BrowserCache;
  private values = new Map<string, { url: string; bytes: number }>();
  private bytes = 0;
  private maxEntries: number;
  private maxBytes: number;
  private pending = new Map<string, Promise<void>>();
  private missing = new Set<string>();
  private checkedAt = new Map<string, number>();
  private refreshedAt = new Map<string, number>();
  private visible = new Map<string, number>();
  private now: () => number;
  private refreshAllowed: () => boolean;
  private timer: ReturnType<typeof setInterval>;
  private refreshing = new Map<string, Promise<void>>();
  private queue: (() => void)[] = [];
  private active = 0;
  private reading = 0;
  private reads: (() => void)[] = [];
  private generations = new Map<string, number>();
  private accountGenerations = new Map<string, number>();
  private listeners = new Set<() => void>();
  private keyListeners = new Map<string, Set<() => void>>();
  private controller = new AbortController();
  constructor(
    client: NativeWeChatClient,
    now = Date.now,
    refreshAllowed = () => true,
    persistent?: BrowserCache,
    maxEntries = 192,
    maxBytes = IDLE_BYTE_LIMIT,
  ) {
    this.client = client;
    this.maxEntries = maxEntries;
    this.maxBytes = maxBytes;
    this.persistent = persistent;
    this.now = now;
    this.refreshAllowed = refreshAllowed;
    this.timer = setInterval(() => {
      const now = this.now();
      for (const [key, at] of this.refreshedAt) if (now - at >= AVATAR_TTL) this.refreshedAt.delete(key);
      for (const key of this.visible.keys()) {
        const [account, username] = JSON.parse(key) as [string, string];
        void this.ensure(account, username, true);
      }
    }, 60000);
  }
  private key(account: string, username: string): string {
    return JSON.stringify([account, username]);
  }
  show(account: string, username: string): () => void {
    const key = this.key(account, username);
    this.visible.set(key, (this.visible.get(key) ?? 0) + 1);
    const value = this.values.get(key);
    if (value) {
      this.values.delete(key);
      this.values.set(key, value);
    }
    void this.ensure(account, username, true);
    return () => {
      const count = (this.visible.get(key) ?? 1) - 1;
      if (count) this.visible.set(key, count);
      else {
        this.visible.delete(key);
        this.trim();
      }
    };
  }
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  subscribeKey = (account: string, username: string, listener: () => void): (() => void) => {
    const key = this.key(account, username);
    const listeners = this.keyListeners.get(key) ?? new Set<() => void>();
    this.keyListeners.set(key, listeners);
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
      if (!listeners.size && this.keyListeners.get(key) === listeners) this.keyListeners.delete(key);
    };
  };
  private notifyKey(key: string): void {
    this.keyListeners.get(key)?.forEach((listener) => listener());
    this.listeners.forEach((listener) => listener());
  }
  get = (account: string, username: string): string => this.values.get(this.key(account, username))?.url ?? "";
  private discard(key: string): void {
    const old = this.values.get(key);
    if (!old) return;
    URL.revokeObjectURL(old.url);
    this.bytes -= old.bytes;
    this.values.delete(key);
  }
  private trim(): void {
    for (const key of this.values.keys()) {
      if (this.values.size <= this.maxEntries && this.bytes <= this.maxBytes) break;
      if (this.visible.has(key)) continue;
      this.discard(key);
      this.checkedAt.delete(key);
      // The server refresh cooldown outlives the in-memory URL.
      this.notifyKey(key);
    }
  }
  async load(account: string, username: string, force = false, visibleOnly = false): Promise<void> {
    const key = this.key(account, username);
    if (
      !username ||
      this.controller.signal.aborted ||
      (!force && this.pending.has(key)) ||
      (!force && this.now() - (this.checkedAt.get(key) ?? -Infinity) < AVATAR_TTL)
    )
      return this.pending.get(key);
    const generation = (this.generations.get(key) ?? 0) + 1;
    this.generations.set(key, generation);
    const request = (async () => {
      try {
        const saved = !force && this.persistent ? await this.persistent.blob("avatars", account, username) : undefined;
        const content = saved
          ? undefined
          : await this.read(() => {
              if (visibleOnly && !this.visible.has(key)) throw new Error("Avatar is offscreen");
              return this.client.avatar(account, username, this.controller.signal);
            });
        if (this.controller.signal.aborted || this.generations.get(key) !== generation) return;
        const blob =
          saved?.blob ??
          new Blob([new Uint8Array(content!.bytes).buffer], {
            type: content!.contentType,
          });
        const url = URL.createObjectURL(blob);
        this.discard(key);
        this.values.set(key, { url, bytes: blob.size });
        this.bytes += blob.size;
        this.checkedAt.set(key, saved?.checkedAt ?? this.now());
        const savedRefresh = saved?.refreshedAt;
        if (savedRefresh !== undefined && savedRefresh > (this.refreshedAt.get(key) ?? -Infinity)) this.refreshedAt.set(key, savedRefresh);
        if (!saved)
          this.persistent?.saveBlob("avatars", account, username, {
            blob,
            checkedAt: this.now(),
            refreshedAt: this.refreshedAt.get(key),
            etag: content?.etag,
          });
        this.missing.delete(key);
        this.trim();
        this.notifyKey(key);
      } catch (error) {
        if (this.controller.signal.aborted || this.generations.get(key) !== generation) return;
        if (error instanceof NativeApiError && error.code === "media_not_cached") {
          this.missing.add(key);
          this.checkedAt.set(key, this.now());
        } else if (!visibleOnly || this.visible.has(key)) {
          const temporary = !(error instanceof NativeApiError) || error.status >= 500;
          this.checkedAt.set(key, temporary ? this.now() - AVATAR_TTL + RETRY_DELAY : this.now());
        }
      }
    })();
    this.pending.set(key, request);
    await request;
    if (this.pending.get(key) === request) this.pending.delete(key);
  }
  async ensure(account: string, username: string, visibleOnly = false): Promise<void> {
    const key = this.key(account, username);
    if (visibleOnly && !this.visible.has(key)) return;
    if (!this.values.has(key)) await this.load(account, username, false, visibleOnly);
    const stale = this.values.has(key) && this.now() - (this.checkedAt.get(key) ?? -Infinity) >= AVATAR_TTL;
    if (
      (!this.missing.has(key) && (!this.values.has(key) || !stale)) ||
      this.now() - (this.refreshedAt.get(key) ?? -Infinity) < AVATAR_TTL ||
      (visibleOnly && !this.visible.has(key)) ||
      (visibleOnly && !this.refreshAllowed()) ||
      this.controller.signal.aborted
    )
      return;
    this.refreshedAt.set(key, this.now());
    // Lazy requests are best effort. An unavailable avatar keeps its initials.
    await this.refresh(account, username, visibleOnly).catch(() => {});
  }
  /** Re-read the logged-in account's own avatar directly via `/profile/avatar` without routing through `GetContact`. */
  async revalidateOwn(account: string, username: string): Promise<void> {
    if (!username || this.controller.signal.aborted) return;
    const key = this.key(account, username);
    const generation = (this.generations.get(key) ?? 0) + 1;
    this.generations.set(key, generation);
    this.refreshedAt.delete(key);
    try {
      const content = await this.read(() => this.client.ownAvatar(account, this.controller.signal));
      if (this.controller.signal.aborted || this.generations.get(key) !== generation) return;
      const blob = new Blob([new Uint8Array(content.bytes).buffer], { type: content.contentType });
      const url = URL.createObjectURL(blob);
      this.discard(key);
      this.values.set(key, { url, bytes: blob.size });
      this.bytes += blob.size;
      this.checkedAt.set(key, this.now());
      this.persistent?.saveBlob("avatars", account, username, {
        blob,
        checkedAt: this.now(),
        etag: content.etag,
      });
      this.missing.delete(key);
      this.trim();
      this.notifyKey(key);
    } catch (error) {
      if (this.controller.signal.aborted || this.generations.get(key) !== generation) return;
      if (error instanceof NativeApiError && error.code === "own_avatar_not_set") {
        this.discard(key);
        this.missing.add(key);
        this.checkedAt.set(key, this.now());
        this.notifyKey(key);
      } else {
        this.checkedAt.delete(key);
      }
    }
  }
  async refresh(account: string, username: string, visibleOnly = false): Promise<void> {
    const key = this.key(account, username);
    const pending = this.refreshing.get(key);
    if (pending) return pending;
    const clearGeneration = this.accountGenerations.get(account) ?? 0;
    const request = new Promise<void>((resolve, reject) => {
      this.queue.push(() => {
        if (
          this.controller.signal.aborted ||
          (this.accountGenerations.get(account) ?? 0) !== clearGeneration ||
          (visibleOnly && (!this.visible.has(key) || !this.refreshAllowed()))
        ) {
          this.refreshedAt.delete(key);
          resolve();
          return;
        }
        this.active++;
        void this.download(account, username, clearGeneration)
          .then(resolve, reject)
          .finally(() => {
            this.active--;
            this.drain();
          });
      });
    });
    this.refreshing.set(key, request);
    this.drain();
    try {
      await request;
    } finally {
      this.refreshing.delete(key);
    }
  }
  private drain(): void {
    while (this.active < 4 && this.queue.length) this.queue.shift()!();
  }
  private async read<T>(fetch: () => Promise<T>): Promise<T> {
    await new Promise<void>((resolve) => {
      const start = () => {
        this.reading++;
        resolve();
      };
      if (this.reading < 2) start();
      else this.reads.push(start);
    });
    try {
      if (this.controller.signal.aborted) throw new Error("Avatar cache closed");
      return await fetch();
    } finally {
      this.reading--;
      this.reads.shift()?.();
    }
  }
  private async download(account: string, username: string, clearGeneration: number): Promise<void> {
    const operation = await this.client.refreshAvatar(account, username);
    const deadline = Date.now() + 125000;
    while (!this.controller.signal.aborted && Date.now() < deadline) {
      const current = await this.client.operation(account, operation.id, this.controller.signal);
      if (current.state === "succeeded") {
        if ((this.accountGenerations.get(account) ?? 0) === clearGeneration) await this.load(account, username, true);
        return;
      }
      if (["failed", "cancelled", "expired", "rejected"].includes(current.state)) throw new Error("Avatar refresh could not finish.");
      await pause(700, this.controller.signal);
    }
    if (!this.controller.signal.aborted) throw new Error("Avatar refresh is taking longer than expected.");
  }
  clear(account: string): void {
    this.accountGenerations.set(account, (this.accountGenerations.get(account) ?? 0) + 1);
    for (const key of new Set([...this.values.keys(), ...this.pending.keys(), ...this.refreshing.keys(), ...this.generations.keys()]))
      if ((JSON.parse(key) as string[])[0] === account) {
        this.discard(key);
        this.missing.delete(key);
        this.checkedAt.delete(key);
        this.refreshedAt.delete(key);
        this.generations.set(key, (this.generations.get(key) ?? 0) + 1);
      }
    for (const [key, listeners] of this.keyListeners) if ((JSON.parse(key) as string[])[0] === account) listeners.forEach((listener) => listener());
    for (const listener of this.listeners) listener();
  }
  close(): void {
    clearInterval(this.timer);
    this.visible.clear();
    this.controller.abort();
    this.drain();
    for (const key of this.values.keys()) this.discard(key);
    this.listeners.clear();
    this.keyListeners.clear();
  }
}
