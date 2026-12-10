import {
  isEventKind,
  type MomentNotice,
  type MomentNoticeReadEvent,
  type MomentNoticeRemoved,
  type MomentNoticesRead,
  type NativeEvent,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { nextCursorGuard } from "../infinite-scroll-state.ts";
import { mergeRefreshedPage } from "../pull-to-refresh-state.ts";
import { momentErrorMessage } from "./moment-errors.ts";
import { momentUnixSeconds } from "./moment-helpers.ts";

/** Maximum unread notices requested for the live badge count. */
export const UNREAD_COUNT_LIMIT = 50;
/** Page size for the full Moments notifications list. */
export const NOTICES_PAGE_LIMIT = 30;
/** Maximum notifications shown in the ultrawide Moments feed aside. */
export const RECENT_NOTICES_LIMIT = 3;

export type MomentNoticesFilter = "all" | "unread";

export type MomentNoticesClient = Pick<NativeWeChatClient, "momentNotices" | "markMomentNoticesRead">;

export type MomentNoticesState = {
  unreadCount: number;
  unreadHasMore: boolean;
  unreadLoaded: boolean;
  filter: MomentNoticesFilter;
  items: MomentNotice[];
  next: string | null;
  recent: MomentNotice[];
  recentLoaded: boolean;
  loading: boolean;
  refreshing: boolean;
  loadingMore: boolean;
  error: string;
  loadMoreError: string;
  markingRead: boolean;
  markReadError: string;
  remoteSyncWarning: string;
};

type BufferedUnreadEvent =
  | { kind: "committed"; notice: MomentNotice }
  | { kind: "removed"; removed: MomentNoticeRemoved }
  | { kind: "read"; read: MomentNoticeReadEvent };

export const EMPTY_MOMENT_NOTICES_STATE: MomentNoticesState = {
  unreadCount: 0,
  unreadHasMore: false,
  unreadLoaded: false,
  filter: "all",
  items: [],
  next: null,
  recent: [],
  recentLoaded: false,
  loading: false,
  refreshing: false,
  loadingMore: false,
  error: "",
  loadMoreError: "",
  markingRead: false,
  markReadError: "",
  remoteSyncWarning: "",
};

function isDecimalId(value: string): boolean {
  return /^\d+$/.test(value);
}

/** Format an unread count for compact rail and topbar badges (`50+` when capped, `99+` above 99). */
export function formatNoticeBadgeCount(count: number, hasMore = false): string {
  if (hasMore && count >= UNREAD_COUNT_LIMIT) return `${UNREAD_COUNT_LIMIT}+`;
  if (count > 99) return "99+";
  return String(Math.max(0, count));
}

/** Whether a notice with Unix timestamp `at` falls at or before a read cutoff (`null` clears all). */
export function isNoticeWithinReadCutoff(at: bigint | number, upTo: number | null): boolean {
  if (upTo === null) return true;
  return momentUnixSeconds(at) <= upTo;
}

/** Insert or update one notice in a newest-first list, deduplicating by `id`. */
export function upsertNotice(existing: readonly MomentNotice[], incoming: MomentNotice): MomentNotice[] {
  const index = existing.findIndex((item) => item.id === incoming.id);
  if (index >= 0) {
    const next = existing.slice();
    next[index] = incoming;
    return next;
  }
  if (isDecimalId(incoming.id) && existing.every((item) => isDecimalId(item.id))) {
    const incomingId = BigInt(incoming.id);
    const insertAt = existing.findIndex((item) => BigInt(item.id) < incomingId);
    if (insertAt === -1) return [...existing, incoming];
    const next = existing.slice();
    next.splice(insertAt, 0, incoming);
    return next;
  }
  return [incoming, ...existing];
}

/** Append an older page of notices to an existing list without duplicating IDs. */
export function mergeNoticePages(existing: readonly MomentNotice[], older: readonly MomentNotice[]): MomentNotice[] {
  const seen = new Set(existing.map((item) => item.id));
  const merged = existing.slice();
  for (const item of older) {
    if (!seen.has(item.id)) {
      seen.add(item.id);
      merged.push(item);
    }
  }
  return merged;
}

/**
 * Pure store and controller for one account's Moments notifications and live
 * unread badge count. Subscribes to `moment_notice.*` SSE events and stream
 * catch-up gaps so the left-rail badge, topbar pill, feed aside, and full
 * notifications screen stay synchronized.
 */
export class MomentNoticesController {
  private readonly client: MomentNoticesClient;
  private readonly account: string;
  private readonly onEvent: (listener: (event: NativeEvent, account: string) => void) => () => void;
  private readonly onEventGap: (listener: (account: string) => void) => () => void;
  private readonly listeners = new Set<() => void>();
  private readonly unreadById = new Map<string, number>();
  private state: MomentNoticesState = EMPTY_MOMENT_NOTICES_STATE;
  private closed = false;
  private listActivated = false;
  private recentActivated = false;
  private unreadGeneration = 0;
  private unreadInFlight = false;
  private bufferedUnreadEvents: BufferedUnreadEvent[] = [];
  private unreadAbort: AbortController | null = null;
  private listGeneration = 0;
  private listInFlight = false;
  private bufferedListEvents: BufferedUnreadEvent[] = [];
  private listAbort: AbortController | null = null;
  private moreAbort: AbortController | null = null;
  private recentGeneration = 0;
  private recentAbort: AbortController | null = null;
  private stopEvent: (() => void) | null = null;
  private stopGap: (() => void) | null = null;

  constructor(options: {
    client: MomentNoticesClient;
    account: string;
    onEvent: (listener: (event: NativeEvent, account: string) => void) => () => void;
    onEventGap: (listener: (account: string) => void) => () => void;
    autoStart?: boolean;
  }) {
    this.client = options.client;
    this.account = options.account;
    this.onEvent = options.onEvent;
    this.onEventGap = options.onEventGap;
    if (options.autoStart !== false) {
      this.start();
    }
  }

  /** Attach SSE event and gap listeners (idempotent; safe across React StrictMode remounts). */
  start(): void {
    this.closed = false;
    if (!this.stopEvent) {
      this.stopEvent = this.onEvent((event, eventAccount) => {
        if (!this.closed && eventAccount === this.account) this.handleEvent(event);
      });
    }
    if (!this.stopGap) {
      this.stopGap = this.onEventGap((gapAccount) => {
        if (!this.closed && gapAccount === this.account) this.handleEventGap();
      });
    }
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  snapshot = (): MomentNoticesState => this.state;

  /** Fetch the active unread count for the left-rail badge and topbar pill. */
  async refreshUnread(): Promise<void> {
    if (this.closed) return;
    const gen = ++this.unreadGeneration;
    this.unreadAbort?.abort();
    const abort = new AbortController();
    this.unreadAbort = abort;
    this.unreadInFlight = true;
    this.bufferedUnreadEvents = [];

    try {
      const page = await this.client.momentNotices(this.account, { unread: true, limit: UNREAD_COUNT_LIMIT }, abort.signal);
      if (this.closed || gen !== this.unreadGeneration || abort.signal.aborted) return;
      this.unreadById.clear();
      for (const notice of page.items) {
        if (notice.unread) this.unreadById.set(notice.id, momentUnixSeconds(notice.at));
      }
      let hasMore = page.next !== null;
      const buffered = this.bufferedUnreadEvents;
      this.unreadInFlight = false;
      this.bufferedUnreadEvents = [];
      for (const entry of buffered) {
        hasMore = this.applyUnreadEntry(entry, hasMore);
      }
      this.setState({
        ...this.state,
        unreadCount: this.unreadById.size,
        unreadHasMore: hasMore,
        unreadLoaded: true,
      });
    } catch {
      if (this.closed || gen !== this.unreadGeneration || abort.signal.aborted) return;
      this.unreadInFlight = false;
      this.bufferedUnreadEvents = [];
      if (!this.state.unreadLoaded) {
        this.setState({ ...this.state, unreadLoaded: true });
      }
    }
  }

  /** Load the first page of notices for `filter` (defaulting to the current filter). */
  async loadList(filter: MomentNoticesFilter = this.state.filter, options: { refresh?: boolean } = {}): Promise<void> {
    if (this.closed) return;
    this.listActivated = true;
    const filterChanged = filter !== this.state.filter;
    const refresh = options.refresh === true;
    if (refresh && !filterChanged && this.listInFlight && this.state.refreshing) return;
    const gen = ++this.listGeneration;
    this.listAbort?.abort();
    this.moreAbort?.abort();
    const abort = new AbortController();
    this.listAbort = abort;
    this.listInFlight = true;
    this.bufferedListEvents = [];

    this.setState({
      ...this.state,
      filter,
      items: filterChanged ? [] : this.state.items,
      next: filterChanged ? null : this.state.next,
      loading: filterChanged || (this.state.items.length === 0 && !refresh),
      refreshing: !filterChanged && (refresh || this.state.items.length > 0),
      loadingMore: false,
      error: "",
    });

    try {
      const page = await this.client.momentNotices(
        this.account,
        {
          limit: NOTICES_PAGE_LIMIT,
          ...(filter === "unread" ? { unread: true } : {}),
        },
        abort.signal,
      );
      if (this.closed || gen !== this.listGeneration || abort.signal.aborted) return;

      const buffered = this.bufferedListEvents;
      this.listInFlight = false;
      this.bufferedListEvents = [];

      const merged =
        refresh && !filterChanged && this.state.items.length > 0
          ? mergeRefreshedPage(this.state.items, page.items, (item) => item.id, this.state.next, page.next)
          : { items: page.items, next: page.next };
      let items = merged.items;
      let next = merged.next;
      let recent = filter === "all" ? page.items.slice(0, RECENT_NOTICES_LIMIT) : this.state.recent;
      let unreadCount = this.state.unreadCount;
      let unreadHasMore = this.state.unreadHasMore;
      const syncUnreadFromPage = filter === "unread" && page.next === null && !this.unreadInFlight;
      if (syncUnreadFromPage) {
        this.unreadById.clear();
        for (const notice of page.items) {
          if (notice.unread) this.unreadById.set(notice.id, momentUnixSeconds(notice.at));
        }
        unreadHasMore = false;
      }

      for (const entry of buffered) {
        if (syncUnreadFromPage) {
          unreadHasMore = this.applyUnreadEntry(entry, unreadHasMore);
        }
        if (entry.kind === "committed") {
          items =
            filter === "unread"
              ? entry.notice.unread
                ? upsertNotice(items, entry.notice)
                : items.filter((item) => item.id !== entry.notice.id)
              : upsertNotice(items, entry.notice);
          if (filter === "all") recent = upsertNotice(recent, entry.notice).slice(0, RECENT_NOTICES_LIMIT);
        } else if (entry.kind === "removed") {
          items = items.filter((item) => item.id !== entry.removed.id);
          if (filter === "all") recent = items.slice(0, RECENT_NOTICES_LIMIT);
        } else {
          const upTo = entry.read.upTo;
          const markRead = (item: MomentNotice): MomentNotice => (item.unread && isNoticeWithinReadCutoff(item.at, upTo) ? { ...item, unread: false } : item);
          items = filter === "unread" ? items.filter((item) => !isNoticeWithinReadCutoff(item.at, upTo)) : items.map(markRead);
          if (filter === "all") recent = recent.map(markRead);
        }
      }
      if (syncUnreadFromPage) {
        unreadCount = this.unreadById.size;
      }
      if (filter === "unread" && this.unreadById.size === 0 && !unreadHasMore) {
        next = null;
      }

      this.setState({
        ...this.state,
        filter,
        items,
        next,
        recent,
        recentLoaded: filter === "all" ? true : this.state.recentLoaded,
        unreadCount,
        unreadHasMore,
        loading: false,
        refreshing: false,
        loadingMore: false,
        error: "",
        loadMoreError: "",
      });
    } catch (error) {
      if (this.closed || gen !== this.listGeneration || abort.signal.aborted) return;
      this.listInFlight = false;
      this.bufferedListEvents = [];
      this.setState({
        ...this.state,
        loading: false,
        refreshing: false,
        loadingMore: false,
        error: momentErrorMessage(error),
        loadMoreError: "",
      });
    }
  }

  /** Switch the Notices screen filter (`All` | `Unread`) and load its first page. */
  setFilter(filter: MomentNoticesFilter): void {
    if (filter === this.state.filter && this.listActivated) return;
    void this.loadList(filter);
  }

  /** Reload both the unread badge count and the active notices list. */
  refresh(): Promise<void> {
    return Promise.all([this.refreshUnread(), this.loadList(this.state.filter, { refresh: true })]).then(() => {});
  }

  /** Load the next older page of notices when `state.next` is non-null. */
  async loadMore(): Promise<void> {
    if (this.closed || !this.state.next || this.state.loadingMore || this.state.loading) return;
    const gen = this.listGeneration;
    const cursor = this.state.next;
    const filter = this.state.filter;
    this.moreAbort?.abort();
    const abort = new AbortController();
    this.moreAbort = abort;
    this.setState({ ...this.state, loadingMore: true, loadMoreError: "" });
    try {
      const page = await this.client.momentNotices(
        this.account,
        {
          before: cursor,
          limit: NOTICES_PAGE_LIMIT,
          ...(filter === "unread" ? { unread: true } : {}),
        },
        abort.signal,
      );
      if (this.closed || gen !== this.listGeneration || abort.signal.aborted) return;
      this.setState({
        ...this.state,
        items: mergeNoticePages(this.state.items, page.items),
        next: nextCursorGuard(cursor, page.next),
        loadingMore: false,
        loadMoreError: "",
      });
    } catch (error) {
      if (this.closed || gen !== this.listGeneration || abort.signal.aborted) return;
      this.setState({
        ...this.state,
        loadingMore: false,
        loadMoreError: momentErrorMessage(error),
      });
    }
  }

  /** Load the latest 3 notices for the ultrawide Moments feed aside. */
  async loadRecent(force = false): Promise<void> {
    if (this.closed) return;
    this.recentActivated = true;
    if (!force && this.state.recentLoaded) return;
    const gen = ++this.recentGeneration;
    this.recentAbort?.abort();
    const abort = new AbortController();
    this.recentAbort = abort;
    try {
      const page = await this.client.momentNotices(this.account, { limit: RECENT_NOTICES_LIMIT }, abort.signal);
      if (this.closed || gen !== this.recentGeneration || abort.signal.aborted) return;
      this.setState({
        ...this.state,
        recent: page.items.slice(0, RECENT_NOTICES_LIMIT),
        recentLoaded: true,
      });
    } catch {
      if (this.closed || gen !== this.recentGeneration || abort.signal.aborted) return;
      if (!this.state.recentLoaded) {
        this.setState({ ...this.state, recentLoaded: true });
      }
    }
  }

  /** Mark all unread Moments notices read in the official profile and sync to other devices. */
  async markAllRead(): Promise<MomentNoticesRead | null> {
    if (this.closed || this.state.markingRead) return null;
    this.setState({
      ...this.state,
      markingRead: true,
      markReadError: "",
      remoteSyncWarning: "",
    });
    try {
      const result = await this.client.markMomentNoticesRead(this.account);
      if (this.closed) return null;
      const listWasLoading = this.listInFlight;
      // Fence any stale unread, list, or recent fetches started before markAllRead finished.
      this.unreadGeneration += 1;
      this.unreadAbort?.abort();
      this.unreadInFlight = false;
      this.bufferedUnreadEvents = [];
      this.listGeneration += 1;
      this.listAbort?.abort();
      this.moreAbort?.abort();
      this.listInFlight = false;
      this.bufferedListEvents = [];
      this.recentGeneration += 1;
      this.recentAbort?.abort();
      const remoteSyncWarning = result.remoteSync === "failed" || result.remoteSync === "rejected" ? t("moments.noticesMarkReadRemoteFailed") : "";
      this.applyReadCutoff(result.upTo, {
        loading: false,
        refreshing: false,
        loadingMore: false,
        markingRead: false,
        markReadError: "",
        remoteSyncWarning,
      });
      if (listWasLoading && this.listActivated && this.state.filter === "all") {
        void this.loadList("all", { refresh: true });
      }
      return result;
    } catch (error) {
      if (this.closed) return null;
      this.setState({
        ...this.state,
        markingRead: false,
        markReadError: momentErrorMessage(error),
      });
      return null;
    }
  }

  /** Dismiss the non-blocking remote phone sync warning banner. */
  dismissRemoteSyncWarning(): void {
    if (!this.state.remoteSyncWarning) return;
    this.setState({ ...this.state, remoteSyncWarning: "" });
  }

  /** Detach SSE subscriptions and abort any in-flight requests without clearing React store subscribers. */
  stop(): void {
    this.closed = true;
    this.unreadGeneration += 1;
    this.listGeneration += 1;
    this.recentGeneration += 1;
    this.unreadInFlight = false;
    this.bufferedUnreadEvents = [];
    this.listInFlight = false;
    this.bufferedListEvents = [];
    this.unreadAbort?.abort();
    this.listAbort?.abort();
    this.moreAbort?.abort();
    this.recentAbort?.abort();
    this.stopEvent?.();
    this.stopEvent = null;
    this.stopGap?.();
    this.stopGap = null;
  }

  /** Permanently stop all subscriptions, abort in-flight requests, and clear listeners. */
  close(): void {
    this.stop();
    this.listeners.clear();
  }

  private handleEvent(event: NativeEvent): void {
    if (isEventKind(event, "moment_notice.committed")) {
      this.applyCommitted(event.data);
      return;
    }
    if (isEventKind(event, "moment_notice.removed")) {
      this.applyRemoved(event.data);
      return;
    }
    if (isEventKind(event, "moment_notice.read")) {
      this.applyReadEvent(event.data);
    }
  }

  private handleEventGap(): void {
    void this.refreshUnread();
    if (this.listActivated) {
      void this.loadList(this.state.filter, { refresh: true });
    } else if (this.recentActivated) {
      void this.loadRecent(true);
    }
  }

  private applyUnreadEntry(entry: BufferedUnreadEvent, currentHasMore: boolean): boolean {
    if (entry.kind === "committed") {
      if (entry.notice.unread) {
        this.unreadById.set(entry.notice.id, momentUnixSeconds(entry.notice.at));
      } else {
        this.unreadById.delete(entry.notice.id);
      }
      return currentHasMore;
    }
    if (entry.kind === "removed") {
      this.unreadById.delete(entry.removed.id);
      return currentHasMore;
    }
    const upTo = entry.read.upTo;
    if (upTo === null) {
      this.unreadById.clear();
      return false;
    }
    for (const [id, at] of [...this.unreadById]) {
      if (at <= upTo) this.unreadById.delete(id);
    }
    return currentHasMore && this.unreadById.size > 0;
  }

  private applyCommitted(notice: MomentNotice): void {
    const entry: BufferedUnreadEvent = { kind: "committed", notice };
    if (this.unreadInFlight) this.bufferedUnreadEvents.push(entry);
    if (this.listInFlight) this.bufferedListEvents.push(entry);
    const unreadHasMore = this.applyUnreadEntry(entry, this.state.unreadHasMore);
    const recent = upsertNotice(this.state.recent, notice).slice(0, RECENT_NOTICES_LIMIT);
    let items = this.state.items;
    if (this.listActivated) {
      if (this.state.filter === "unread") {
        items = notice.unread ? upsertNotice(items, notice) : items.filter((item) => item.id !== notice.id);
      } else {
        items = upsertNotice(items, notice);
      }
    }
    this.setState({
      ...this.state,
      unreadCount: this.unreadById.size,
      unreadHasMore,
      items,
      recent,
    });
  }

  private applyRemoved(removed: MomentNoticeRemoved): void {
    const entry: BufferedUnreadEvent = { kind: "removed", removed };
    if (this.unreadInFlight) this.bufferedUnreadEvents.push(entry);
    if (this.listInFlight) this.bufferedListEvents.push(entry);
    const hadMore = this.state.unreadHasMore;
    const unreadHasMore = this.applyUnreadEntry(entry, hadMore);
    const items = this.state.items.filter((item) => item.id !== removed.id);
    const recent =
      this.listActivated && this.state.filter === "all" ? items.slice(0, RECENT_NOTICES_LIMIT) : this.state.recent.filter((item) => item.id !== removed.id);
    this.setState({
      ...this.state,
      unreadCount: this.unreadById.size,
      unreadHasMore,
      items,
      recent,
    });
    if (hadMore && this.unreadById.size < UNREAD_COUNT_LIMIT) {
      void this.refreshUnread();
    }
  }

  private applyReadEvent(read: MomentNoticeReadEvent): void {
    const entry: BufferedUnreadEvent = { kind: "read", read };
    if (this.unreadInFlight) this.bufferedUnreadEvents.push(entry);
    if (this.listInFlight) this.bufferedListEvents.push(entry);
    const hadMore = this.state.unreadHasMore;
    this.applyReadCutoff(read.upTo);
    if (hadMore && read.upTo !== null && this.unreadById.size > 0) {
      void this.refreshUnread();
    }
  }

  private applyReadCutoff(upTo: number | null, extra: Partial<MomentNoticesState> = {}): void {
    const unreadHasMore = this.applyUnreadEntry({ kind: "read", read: { origin: "local", upTo, updated: 0 } }, this.state.unreadHasMore);
    const markRead = (item: MomentNotice): MomentNotice => (item.unread && isNoticeWithinReadCutoff(item.at, upTo) ? { ...item, unread: false } : item);
    const recent = this.state.recent.map(markRead);
    const items = this.state.filter === "unread" ? this.state.items.filter((item) => !isNoticeWithinReadCutoff(item.at, upTo)) : this.state.items.map(markRead);
    const next = this.state.filter === "unread" && this.unreadById.size === 0 && !unreadHasMore ? null : this.state.next;
    this.setState({
      ...this.state,
      ...extra,
      unreadCount: this.unreadById.size,
      unreadHasMore,
      items,
      next,
      recent,
    });
  }

  private setState(next: MomentNoticesState): void {
    this.state = next;
    for (const listener of this.listeners) listener();
  }
}
