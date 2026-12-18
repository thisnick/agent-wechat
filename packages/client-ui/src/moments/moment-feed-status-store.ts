import {
  isEventKind,
  type MomentFeedRead,
  type MomentFeedReadEvent,
  type MomentFeedUpdatedEvent,
  type NativeEvent,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import { momentUnixSeconds } from "./moment-helpers.ts";

export type MomentFeedStatusClient = Pick<NativeWeChatClient, "momentsStatus" | "markMomentsRead">;

export type MomentFeedStatusState = {
  hasUnread: boolean;
  latestMomentId: string | null;
  author: string | null;
  authorName: string | null;
  createdAt: number | null;
  lastReadAt: number | null;
  loaded: boolean;
};

type BufferedFeedEvent = { kind: "updated"; update: MomentFeedUpdatedEvent } | { kind: "read"; read: MomentFeedReadEvent };

export const EMPTY_MOMENT_FEED_STATUS_STATE: MomentFeedStatusState = {
  hasUnread: false,
  latestMomentId: null,
  author: null,
  authorName: null,
  createdAt: null,
  lastReadAt: null,
  loaded: false,
};

/**
 * Pure store and controller for one account's Moments feed update indicator
 * (`SnsTopItem_1`). Hydrates from `GET /v1/accounts/{a}/moments/status` on
 * startup and SSE gap recovery, and reacts live to `moment_feed.updated` and
 * `moment_feed.read` events.
 */
export class MomentFeedStatusController {
  private readonly client: MomentFeedStatusClient;
  private readonly account: string;
  private readonly onEvent: (listener: (event: NativeEvent, account: string) => void) => () => void;
  private readonly onEventGap: (listener: (account: string) => void) => () => void;
  private readonly listeners = new Set<() => void>();
  private state: MomentFeedStatusState = EMPTY_MOMENT_FEED_STATUS_STATE;
  private closed = false;
  private generation = 0;
  private inFlight = false;
  private buffered: BufferedFeedEvent[] = [];
  private abort: AbortController | null = null;
  private markReadInFlight: Promise<MomentFeedRead | null> | null = null;
  private stopEvent: (() => void) | null = null;
  private stopGap: (() => void) | null = null;

  constructor(options: {
    client: MomentFeedStatusClient;
    account: string;
    onEvent: (listener: (event: NativeEvent, account: string) => void) => () => void;
    onEventGap: (listener: (account: string) => void) => () => void;
    autoStart?: boolean;
  }) {
    this.client = options.client;
    this.account = options.account;
    this.onEvent = options.onEvent;
    this.onEventGap = options.onEventGap;
    if (options.autoStart !== false) this.start();
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  snapshot = (): MomentFeedStatusState => this.state;

  /** Attach SSE event and gap listeners (idempotent; safe across React StrictMode remounts). */
  start(): void {
    this.closed = false;
    if (!this.stopEvent) {
      this.stopEvent = this.onEvent((event, account) => {
        if (!this.closed && account === this.account) this.handleEvent(event);
      });
    }
    if (!this.stopGap) {
      this.stopGap = this.onEventGap((account) => {
        if (!this.closed && account === this.account) void this.refresh();
      });
    }
  }

  stop(): void {
    this.closed = true;
    this.generation += 1;
    this.abort?.abort();
    this.abort = null;
    this.inFlight = false;
    this.buffered = [];
    this.stopEvent?.();
    this.stopEvent = null;
    this.stopGap?.();
    this.stopGap = null;
  }

  async refresh(): Promise<void> {
    if (this.closed) return;
    const gen = ++this.generation;
    this.abort?.abort();
    const abort = new AbortController();
    this.abort = abort;
    this.inFlight = true;
    this.buffered = [];
    try {
      const status = await this.client.momentsStatus(this.account, abort.signal);
      if (this.closed || gen !== this.generation || abort.signal.aborted) return;
      const feed = status.feed;
      // Preserve a display name previously delivered by SSE for the exact same momentId,
      // since SnsTopItem_1 stores only author username and not display name.
      const preservedAuthorName = feed && this.state.latestMomentId === feed.latestMomentId && this.state.author === feed.author ? this.state.authorName : null;
      this.setState({
        hasUnread: feed ? feed.hasUnread : false,
        latestMomentId: feed ? feed.latestMomentId : null,
        author: feed ? feed.author : null,
        authorName: preservedAuthorName,
        createdAt: feed ? momentUnixSeconds(feed.createdAt) : null,
        lastReadAt: feed && feed.lastReadAt !== null ? momentUnixSeconds(feed.lastReadAt) : null,
        loaded: true,
      });
      this.inFlight = false;
      const pending = this.buffered;
      this.buffered = [];
      for (const item of pending) this.applyBuffered(item);
    } catch {
      if (this.closed || gen !== this.generation || abort.signal.aborted) return;
      this.inFlight = false;
      const pending = this.buffered;
      this.buffered = [];
      for (const item of pending) this.applyBuffered(item);
    } finally {
      if (this.abort === abort) this.abort = null;
    }
  }

  markRead(upTo?: number): Promise<MomentFeedRead | null> {
    if (this.closed) return Promise.resolve(null);
    if (this.markReadInFlight) return this.markReadInFlight;
    const run = this.runMarkRead(upTo);
    this.markReadInFlight = run;
    return run;
  }

  private async runMarkRead(upTo?: number): Promise<MomentFeedRead | null> {
    try {
      const result = await this.client.markMomentsRead(this.account, upTo !== undefined ? { upTo } : undefined);
      if (this.closed) return result;
      // Fence any stale in-flight refresh() started before markRead finished,
      // while replaying live SSE events buffered during that refresh.
      const pending = this.inFlight ? this.buffered : [];
      this.generation += 1;
      this.abort?.abort();
      this.abort = null;
      this.inFlight = false;
      this.buffered = [];
      this.applyReadCutoff(result.upTo, result.cleared);
      for (const item of pending) this.applyBuffered(item);
      return result;
    } catch {
      return null;
    } finally {
      this.markReadInFlight = null;
    }
  }

  private handleEvent(event: NativeEvent): void {
    if (isEventKind(event, "moment_feed.updated")) {
      const item: BufferedFeedEvent = { kind: "updated", update: event.data };
      if (this.inFlight) {
        this.buffered.push(item);
      } else {
        this.applyBuffered(item);
      }
      return;
    }
    if (isEventKind(event, "moment_feed.read")) {
      const item: BufferedFeedEvent = { kind: "read", read: event.data };
      if (this.inFlight) {
        this.buffered.push(item);
      } else {
        this.applyBuffered(item);
      }
    }
  }

  private applyBuffered(item: BufferedFeedEvent): void {
    if (item.kind === "updated") {
      const createdAt = momentUnixSeconds(item.update.createdAt);
      if (this.state.lastReadAt !== null && this.state.lastReadAt >= createdAt) {
        return;
      }
      this.setState({
        ...this.state,
        hasUnread: true,
        latestMomentId: item.update.latestMomentId,
        author: item.update.author,
        authorName: item.update.authorName,
        createdAt,
        loaded: true,
      });
      return;
    }
    this.applyReadCutoff(item.read.upTo, item.read.cleared);
  }

  private applyReadCutoff(upTo: number | null, cleared: boolean): void {
    const nextLastRead = upTo !== null ? (this.state.lastReadAt !== null ? Math.max(this.state.lastReadAt, upTo) : upTo) : this.state.lastReadAt;
    const covered = this.state.createdAt !== null && nextLastRead !== null ? nextLastRead >= this.state.createdAt : cleared && upTo !== null;
    const nextUnread = covered ? false : this.state.hasUnread;
    if (nextUnread === this.state.hasUnread && nextLastRead === this.state.lastReadAt) return;
    this.setState({
      ...this.state,
      hasUnread: nextUnread,
      lastReadAt: nextLastRead,
    });
  }

  private setState(next: MomentFeedStatusState): void {
    this.state = next;
    for (const listener of this.listeners) listener();
  }
}
