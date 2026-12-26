import { isNativeTombstone, NativeApiError, type NativeMessage, type NativeWeChatClient } from "@agent-wechat/shared";
import { readableError } from "./session.ts";

const STALE_CURSOR_CODES = new Set(["pagination_cursor_expired", "invalid_cursor"]);

/** True when the daemon rejected a pagination cursor as expired or invalid. */
export function isStaleCursorError(error: unknown): boolean {
  return error instanceof NativeApiError && typeof error.code === "string" && STALE_CURSOR_CODES.has(error.code);
}

type SearchState = {
  query: string;
  items: NativeMessage[];
  nextCursor: string | null;
  loading: boolean;
  stopped: boolean;
  error: string | null;
};

/**
 * One conversation owns each search; late queries cannot replace newer results.
 * Automatically continues through empty scan windows while `nextCursor` is set
 * so older matches are found without flashing a false "no matches" state, and
 * supports cancelling mid-scan via `stop()` while preserving progress.
 */
export class HistorySearch {
  private value: SearchState = {
    query: "",
    items: [],
    nextCursor: null,
    loading: false,
    stopped: false,
    error: null,
  };
  private generation = 0;
  private closed = false;
  private abort: AbortController | null = null;
  private listeners = new Set<() => void>();
  private client: NativeWeChatClient;
  private account: string;
  private thread: string;
  constructor(client: NativeWeChatClient, account: string, thread: string) {
    this.client = client;
    this.account = account;
    this.thread = thread;
  }
  snapshot = (): SearchState => this.value;
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };
  private publish(patch: Partial<SearchState>): void {
    if (this.closed) return;
    this.value = { ...this.value, ...patch };
    for (const listener of this.listeners) listener();
  }
  private cancelInFlight(): void {
    this.abort?.abort();
    this.abort = null;
  }
  close(): void {
    this.closed = true;
    this.generation++;
    this.cancelInFlight();
    this.listeners.clear();
  }
  stop(): void {
    if (this.closed || !this.value.loading) return;
    this.generation++;
    this.cancelInFlight();
    this.publish({ loading: false, stopped: true });
  }
  async search(query: string): Promise<void> {
    if (this.closed) return;
    const generation = ++this.generation;
    this.cancelInFlight();
    query = query.trim();
    this.publish({
      query,
      items: [],
      nextCursor: null,
      error: null,
      loading: !!query,
      stopped: false,
    });
    if (query) await this.read(generation);
  }
  async more(): Promise<void> {
    if (this.closed || this.value.loading || !this.value.nextCursor) return;
    const generation = ++this.generation;
    this.cancelInFlight();
    this.publish({ loading: true, stopped: false, error: null });
    await this.read(generation, this.value.nextCursor);
  }
  private async read(generation: number, startCursor?: string): Promise<void> {
    let cursor: string | undefined = startCursor;
    const items = new Map(this.value.items.map((item) => [item.id, item]));
    const controller = new AbortController();
    this.abort = controller;
    try {
      while (!this.closed && generation === this.generation) {
        const page = await this.client.messages(
          this.account,
          this.thread,
          {
            query: this.value.query,
            limit: 50,
            ...(cursor ? { cursor } : {}),
          },
          controller.signal,
        );
        if (this.closed || generation !== this.generation) return;
        let added = 0;
        for (const item of page.items) {
          if (isNativeTombstone(item)) {
            items.delete(item.id);
          } else {
            if (!items.has(item.id)) added += 1;
            items.set(item.id, item);
          }
        }
        const nextCursor = page.nextCursor ?? null;
        // Empty scan window with more history remaining: advance cursor and keep
        // searching automatically until matches arrive, history ends, or stop().
        if (added === 0 && nextCursor) {
          this.publish({ items: [...items.values()], nextCursor, loading: true, stopped: false });
          cursor = nextCursor;
          continue;
        }
        this.publish({
          items: [...items.values()],
          nextCursor,
          loading: false,
          stopped: false,
        });
        return;
      }
    } catch (error) {
      if (!this.closed && generation === this.generation) {
        this.publish({
          error: readableError(error),
          loading: false,
          stopped: false,
          // An expired or invalid cursor can never succeed on retry; clear it
          // so Retry restarts from the newest messages instead of looping.
          ...(isStaleCursorError(error) ? { nextCursor: null } : {}),
        });
      }
    } finally {
      if (this.abort === controller) this.abort = null;
    }
  }
}
