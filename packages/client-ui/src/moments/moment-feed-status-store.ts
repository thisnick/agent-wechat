import {
  isEventKind,
  type Moment,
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

/** Maximum valid Unix-seconds cutoff accepted by `POST /v1/accounts/{a}/moments/read`. */
export const MAX_MOMENT_FEED_READ_UP_TO = 0x7fff_fffe;

export type MomentFeedFetchBaseline = {
  status: MomentFeedStatusState;
  liveUpdateSeq: number;
  refreshing: boolean;
  refreshSeq: number;
};

export type MomentFeedLoadClearPlan = { action: "none" } | { action: "mark_all" } | { action: "mark_up_to"; upTo: number; clearsCurrent: boolean };

type BufferedFeedEvent = { kind: "updated"; update: MomentFeedUpdatedEvent; seq: number } | { kind: "read"; read: MomentFeedReadEvent };

type InFlightMarkRead = {
  promise: Promise<MomentFeedRead | null>;
  upTo: number | undefined;
  updatedDuringFlight: boolean;
  refreshGenAtStart: number;
};

type QueuedMarkRead = {
  upTo: number | undefined;
  promise: Promise<MomentFeedRead | null>;
  resolve: (value: MomentFeedRead | null) => void;
};

export const EMPTY_MOMENT_FEED_STATUS_STATE: MomentFeedStatusState = {
  hasUnread: false,
  latestMomentId: null,
  author: null,
  authorName: null,
  createdAt: null,
  lastReadAt: null,
  loaded: false,
};

/** Return a valid positive `upTo` cutoff for `POST /moments/read`, or `undefined` if unbounded clear is needed. */
export function validMomentFeedReadCutoff(value: number | null | undefined): number | undefined {
  if (typeof value !== "number" || !Number.isInteger(value) || value <= 0 || value > MAX_MOMENT_FEED_READ_UP_TO) {
    return undefined;
  }
  return value;
}

function maxItemCreatedAt(items: readonly Pick<Moment, "createdAt">[]): number {
  let max = 0;
  for (const post of items) {
    const ts = momentUnixSeconds(post.createdAt);
    if (ts > max) max = ts;
  }
  return max;
}

function maxValidItemReadCutoff(items: readonly Pick<Moment, "createdAt">[], strictlyBefore?: number | null): number {
  let max = 0;
  for (const post of items) {
    const ts = validMomentFeedReadCutoff(momentUnixSeconds(post.createdAt));
    if (ts === undefined) continue;
    if (strictlyBefore !== undefined && strictlyBefore !== null && ts >= strictlyBefore) continue;
    if (ts > max) max = ts;
  }
  return max;
}

function applyReadCutoffToState(state: MomentFeedStatusState, upTo: number | null, cleared: boolean, markLoaded = false): MomentFeedStatusState {
  const nextLastRead = upTo !== null ? (state.lastReadAt !== null ? Math.max(state.lastReadAt, upTo) : upTo) : state.lastReadAt;
  const covered =
    state.createdAt !== null && nextLastRead !== null
      ? nextLastRead >= state.createdAt
      : cleared && (upTo !== null || state.createdAt === null || state.createdAt === 0);
  const nextUnread = covered ? false : state.hasUnread;
  const nextLoaded = markLoaded ? true : state.loaded;
  if (nextUnread === state.hasUnread && nextLastRead === state.lastReadAt && nextLoaded === state.loaded) {
    return state;
  }
  return {
    ...state,
    hasUnread: nextUnread,
    lastReadAt: nextLastRead,
    loaded: nextLoaded,
  };
}

function applyBufferedEventToSnapshot(
  snapshot: { status: MomentFeedStatusState; liveUpdateSeq: number },
  item: BufferedFeedEvent,
): { status: MomentFeedStatusState; liveUpdateSeq: number } {
  if (item.kind === "updated") {
    const createdAt = momentUnixSeconds(item.update.createdAt);
    if (snapshot.status.lastReadAt !== null && snapshot.status.lastReadAt >= createdAt) {
      return snapshot;
    }
    return {
      liveUpdateSeq: Math.max(snapshot.liveUpdateSeq, item.seq),
      status: {
        ...snapshot.status,
        hasUnread: true,
        latestMomentId: item.update.latestMomentId,
        author: item.update.author,
        authorName: item.update.authorName,
        createdAt,
        loaded: true,
      },
    };
  }
  return {
    liveUpdateSeq: snapshot.liveUpdateSeq,
    status: applyReadCutoffToState(snapshot.status, item.read.upTo, item.read.cleared),
  };
}

/** Whether the currently unread feed indicator is already represented in the loaded page-1 items. */
export function isFeedIndicatorShownInItems(
  status: Pick<MomentFeedStatusState, "hasUnread" | "latestMomentId" | "createdAt">,
  items: readonly Pick<Moment, "id" | "createdAt">[],
): boolean {
  if (!status.hasUnread || items.length === 0) return false;
  if (status.latestMomentId !== null && items.some((post) => post.id === status.latestMomentId)) {
    return true;
  }
  return status.createdAt !== null && maxItemCreatedAt(items) > status.createdAt;
}

/**
 * Decide how to mark the Moments feed indicator read after a page-1 feed load
 * (`GET /v1/accounts/{a}/moments`) succeeds.
 *
 * Any completed page-1 load clears whatever unread indicator existed before the
 * fetch started — even if the notified post is absent from page 1 (for example,
 * deleted, hidden, or filtered) or the feed is empty. If a newer live
 * `moment_feed.updated` SSE event arrived while the fetch was in flight and is
 * not present in the loaded page, only posts strictly older than that newer
 * post are marked read so the newer post stays unread.
 */
export function planFeedLoadMarkRead(
  before: MomentFeedFetchBaseline,
  after: MomentFeedFetchBaseline,
  items: readonly Pick<Moment, "id" | "createdAt">[],
): MomentFeedLoadClearPlan {
  const midFetchRefreshStarted = (before.status.loaded || before.refreshing) && after.refreshSeq > before.refreshSeq;
  const discoveredNewerAfterLoaded =
    (midFetchRefreshStarted || (before.status.loaded && !before.refreshing)) &&
    after.status.hasUnread &&
    (!before.status.hasUnread ||
      after.status.latestMomentId !== before.status.latestMomentId ||
      (after.status.createdAt !== null && (before.status.createdAt === null || after.status.createdAt > before.status.createdAt)));
  const newerEventDuringFetch = (after.liveUpdateSeq > before.liveUpdateSeq || discoveredNewerAfterLoaded) && after.status.hasUnread;
  if (newerEventDuringFetch && !isFeedIndicatorShownInItems(after.status, items)) {
    const hadPreFetchWork = before.status.hasUnread || !before.status.loaded || before.refreshing;
    if (!hadPreFetchWork) return { action: "none" };
    const newerCreatedAt = after.status.createdAt;
    const preFetchCutoff = before.status.hasUnread ? validMomentFeedReadCutoff(before.status.createdAt) : undefined;
    let strictlyOlderCutoff = maxValidItemReadCutoff(items, newerCreatedAt);
    if (preFetchCutoff !== undefined && (newerCreatedAt === null || preFetchCutoff < newerCreatedAt) && preFetchCutoff > strictlyOlderCutoff) {
      strictlyOlderCutoff = preFetchCutoff;
    }
    if (strictlyOlderCutoff > 0) {
      return { action: "mark_up_to", upTo: strictlyOlderCutoff, clearsCurrent: false };
    }
    return { action: "none" };
  }
  if ((midFetchRefreshStarted || (before.status.loaded && !before.refreshing)) && after.refreshing) {
    // A status refresh (for example after an SSE gap) started while this page-1
    // fetch was already in flight. Avoid unbounded mark_all so a post from the
    // gap cannot be wiped and the in-flight refresh can still surface it.
    const hadPreFetchWork = before.status.hasUnread || !before.status.loaded || before.refreshing;
    if (!hadPreFetchWork) return { action: "none" };
    const preFetchCutoff = before.status.hasUnread ? (validMomentFeedReadCutoff(before.status.createdAt) ?? 0) : 0;
    const bounded = Math.max(preFetchCutoff, maxValidItemReadCutoff(items));
    if (bounded > 0) {
      return { action: "mark_up_to", upTo: bounded, clearsCurrent: before.status.hasUnread && !before.refreshing };
    }
    return { action: "none" };
  }
  if (!after.status.hasUnread && after.status.loaded && !after.refreshing) {
    return { action: "none" };
  }
  if (after.status.hasUnread && after.status.loaded && !after.refreshing) {
    const indicatorCutoff = validMomentFeedReadCutoff(after.status.createdAt);
    if (indicatorCutoff !== undefined) {
      return { action: "mark_up_to", upTo: Math.max(indicatorCutoff, maxValidItemReadCutoff(items)), clearsCurrent: true };
    }
  }
  return { action: "mark_all" };
}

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
  private liveUpdateSeq = 0;
  private nextLiveUpdateSeq = 0;
  private closed = false;
  private generation = 0;
  private refreshSeq = 0;
  private stopGeneration = 0;
  private inFlight = false;
  private buffered: BufferedFeedEvent[] = [];
  private abort: AbortController | null = null;
  private inFlightMarkRead: InFlightMarkRead | null = null;
  private queuedMarkRead: QueuedMarkRead | null = null;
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

  captureFetchBaseline = (): MomentFeedFetchBaseline => {
    let projected = { status: this.state, liveUpdateSeq: this.liveUpdateSeq };
    if (this.inFlight && this.buffered.length > 0) {
      for (const item of this.buffered) {
        projected = applyBufferedEventToSnapshot(projected, item);
      }
    }
    return {
      status: projected.status,
      liveUpdateSeq: projected.liveUpdateSeq,
      refreshing: this.inFlight,
      refreshSeq: this.refreshSeq,
    };
  };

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
    this.stopGeneration += 1;
    this.abort?.abort();
    this.abort = null;
    this.inFlight = false;
    this.buffered = [];
    this.inFlightMarkRead = null;
    if (this.queuedMarkRead) {
      const pending = this.queuedMarkRead;
      this.queuedMarkRead = null;
      pending.resolve(null);
    }
    this.stopEvent?.();
    this.stopEvent = null;
    this.stopGap?.();
    this.stopGap = null;
  }

  async refresh(): Promise<void> {
    if (this.closed) return;
    const gen = ++this.generation;
    this.refreshSeq += 1;
    this.abort?.abort();
    const abort = new AbortController();
    this.abort = abort;
    this.inFlight = true;
    this.buffered = [];
    try {
      const status = await this.client.momentsStatus(this.account, abort.signal);
      if (this.closed || gen !== this.generation || abort.signal.aborted) return;
      const feed = status.feed;
      const nextCreatedAt = feed ? momentUnixSeconds(feed.createdAt) : null;
      if (
        feed?.hasUnread &&
        this.inFlightMarkRead &&
        (gen !== this.inFlightMarkRead.refreshGenAtStart ||
          (this.state.loaded &&
            (!this.state.hasUnread ||
              feed.latestMomentId !== this.state.latestMomentId ||
              (nextCreatedAt !== null && (this.state.createdAt === null || nextCreatedAt > this.state.createdAt)))))
      ) {
        this.inFlightMarkRead.updatedDuringFlight = true;
      }
      // Preserve a display name previously delivered by SSE for the exact same momentId,
      // since SnsTopItem_1 stores only author username and not display name.
      const preservedAuthorName = feed && this.state.latestMomentId === feed.latestMomentId && this.state.author === feed.author ? this.state.authorName : null;
      this.setState({
        hasUnread: feed ? feed.hasUnread : false,
        latestMomentId: feed ? feed.latestMomentId : null,
        author: feed ? feed.author : null,
        authorName: preservedAuthorName,
        createdAt: nextCreatedAt,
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
    if (this.inFlightMarkRead) {
      const coveredByInFlight =
        !this.inFlightMarkRead.updatedDuringFlight && (this.inFlightMarkRead.upTo === undefined || (upTo !== undefined && upTo <= this.inFlightMarkRead.upTo));
      if (coveredByInFlight && !this.queuedMarkRead) {
        return this.inFlightMarkRead.promise;
      }
      if (this.queuedMarkRead) {
        this.queuedMarkRead.upTo = this.queuedMarkRead.upTo === undefined || upTo === undefined ? undefined : Math.max(this.queuedMarkRead.upTo, upTo);
        return this.queuedMarkRead.promise;
      }
      let resolveQueued!: (value: MomentFeedRead | null) => void;
      const promise = new Promise<MomentFeedRead | null>((resolve) => {
        resolveQueued = resolve;
      });
      this.queuedMarkRead = { upTo, promise, resolve: resolveQueued };
      return promise;
    }
    return this.startMarkRead(upTo);
  }

  private startMarkRead(upTo?: number): Promise<MomentFeedRead | null> {
    const entry: InFlightMarkRead = {
      promise: Promise.resolve(null),
      upTo,
      updatedDuringFlight: false,
      refreshGenAtStart: this.generation,
    };
    this.inFlightMarkRead = entry;
    entry.promise = this.runMarkRead(entry);
    return entry.promise;
  }

  private async runMarkRead(entry: InFlightMarkRead): Promise<MomentFeedRead | null> {
    const stopGen = this.stopGeneration;
    try {
      const result = await this.client.markMomentsRead(this.account, entry.upTo !== undefined ? { upTo: entry.upTo } : undefined);
      if (this.closed || stopGen !== this.stopGeneration) return result;
      const canClaimLoaded = entry.upTo === undefined || result.cleared;
      if (this.inFlight && this.generation === entry.refreshGenAtStart) {
        // Fence a pre-existing in-flight refresh() started before markRead began,
        // while replaying live SSE events buffered during that refresh. When a
        // bounded request did not clear the server indicator, keep loaded=false
        // and re-hydrate instead of masking a newer unread post on the server.
        const pending = this.buffered;
        this.generation += 1;
        this.abort?.abort();
        this.abort = null;
        this.inFlight = false;
        this.buffered = [];
        this.applyReadCutoff(result.upTo, result.cleared, canClaimLoaded);
        for (const item of pending) this.applyBuffered(item);
        if (!canClaimLoaded) {
          void this.refresh();
        }
        return result;
      }
      if (this.inFlight) {
        // A newer refresh() (for example from an SSE gap) started while markRead
        // was in flight. Let it complete and replay this read cutoff afterwards.
        this.buffered.push({
          kind: "read",
          read: { origin: "local", upTo: result.upTo, cleared: result.cleared },
        });
        return result;
      }
      this.applyReadCutoff(result.upTo, result.cleared, canClaimLoaded);
      if (!this.state.loaded && !canClaimLoaded) {
        void this.refresh();
      }
      return result;
    } catch {
      return null;
    } finally {
      if (this.inFlightMarkRead === entry) {
        this.inFlightMarkRead = null;
      }
      if (!this.closed && stopGen === this.stopGeneration && this.queuedMarkRead) {
        const next = this.queuedMarkRead;
        this.queuedMarkRead = null;
        void this.startMarkRead(next.upTo).then(next.resolve);
      }
    }
  }

  private handleEvent(event: NativeEvent): void {
    if (isEventKind(event, "moment_feed.updated")) {
      if (this.inFlightMarkRead) {
        this.inFlightMarkRead.updatedDuringFlight = true;
      }
      const item: BufferedFeedEvent = { kind: "updated", update: event.data, seq: ++this.nextLiveUpdateSeq };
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
    const next = applyBufferedEventToSnapshot({ status: this.state, liveUpdateSeq: this.liveUpdateSeq }, item);
    this.liveUpdateSeq = next.liveUpdateSeq;
    if (next.status !== this.state) {
      this.setState(next.status);
    }
  }

  private applyReadCutoff(upTo: number | null, cleared: boolean, markLoaded = false): void {
    const next = applyReadCutoffToState(this.state, upTo, cleared, markLoaded);
    if (next !== this.state) {
      this.setState(next);
    }
  }

  private setState(next: MomentFeedStatusState): void {
    this.state = next;
    for (const listener of this.listeners) listener();
  }
}
