import {
  isEventKind,
  isNativeTombstone,
  type NativeContact,
  type NativeEvent,
  type NativePage,
  type NativeThread,
  type NativeThreadMessage,
  type ThreadUpdatedEvent,
} from "@agent-wechat/shared";
import { timestamp } from "./message-patch.ts";
import { linkAbortSignals, pause } from "./session-reveal.ts";

/**
 * Read every page of a cursor-paginated inventory until exhausted or stopped.
 * When `shouldStop` returns true, pagination exits early without reading further pages
 * while preserving page 1's `asOfEventCursor` once page 1 has resolved.
 */
export async function inventory<T>(read: (cursor?: string) => Promise<NativePage<T>>, shouldStop?: () => boolean): Promise<{ items: T[]; cursor: string }> {
  const items = new Map<string, T>();
  let next: string | undefined;
  let boundary = "0";
  const seen = new Set<string>();
  while (true) {
    if (shouldStop?.()) return { items: [], cursor: boundary };
    const page = await read(next);
    if (!next) boundary = page.asOfEventCursor ?? "0";
    if (shouldStop?.()) return { items: [], cursor: boundary };
    for (const item of page.items) {
      if (isNativeTombstone(item)) items.delete(item.id);
      else items.set((item as { id: string }).id, item);
    }
    if (!page.nextCursor) return { items: [...items.values()], cursor: boundary };
    if (seen.has(page.nextCursor)) throw new Error("Repeated inventory cursor");
    seen.add(page.nextCursor);
    next = page.nextCursor;
  }
}

/**
 * A `thread.updated` emitted purely for a manual unread mark (here or from another device).
 * It changes only `SessionTable.status` on one thread — never list order, pinning, or contacts.
 */
export function isUnreadMarkUpdate(event: NativeEvent): event is NativeEvent & { kind: "thread.updated"; data: ThreadUpdatedEvent } {
  return (
    isEventKind(event, "thread.updated") &&
    typeof event.data.threadId === "string" &&
    event.data.markedUnread === true &&
    event.data.pinned === undefined &&
    event.data.refetchRequired !== true
  );
}

function threadKey(account: string, threadId: string): string {
  return JSON.stringify([account, threadId]);
}

function isStrictlyNewerSummary(candidate: NativeThreadMessage | null | undefined, existing: NativeThreadMessage | null | undefined): boolean {
  if (!candidate) return false;
  if (!existing) return true;
  // Same message id may carry a newer recall or edit written by updatePreview().
  if (candidate.id === existing.id) return false;
  const diff = timestamp(candidate.createdAt) - timestamp(existing.createdAt);
  if (diff !== 0) return diff > 0;
  return candidate.id.localeCompare(existing.id, undefined, { numeric: true }) > 0;
}

type LaneWaiter = {
  targetPass: number;
  resolve: () => void;
  reject: (error: unknown) => void;
};

function addWaiter(waiters: LaneWaiter[], targetPass: number): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    waiters.push({ targetPass, resolve, reject });
  });
}

function resolveWaitersUpTo(waiters: LaneWaiter[], completedPass: number): void {
  const remaining: LaneWaiter[] = [];
  for (const waiter of waiters) {
    if (waiter.targetPass <= completedPass) waiter.resolve();
    else remaining.push(waiter);
  }
  waiters.splice(0, waiters.length, ...remaining);
}

function rejectWaitersUpTo(waiters: LaneWaiter[], completedPass: number, error: unknown): void {
  const remaining: LaneWaiter[] = [];
  for (const waiter of waiters) {
    if (waiter.targetPass <= completedPass) waiter.reject(error);
    else remaining.push(waiter);
  }
  waiters.splice(0, waiters.length, ...remaining);
}

function resolveAllWaiters(waiters: LaneWaiter[]): void {
  const pending = waiters.splice(0, waiters.length);
  for (const waiter of pending) waiter.resolve();
}

function clampWaiters(waiters: LaneWaiter[], maxTargetPass: number): void {
  for (const waiter of waiters) {
    waiter.targetPass = Math.min(waiter.targetPass, maxTargetPass);
  }
}

type ThreadsWork = {
  account: string;
  generation: number;
  running: boolean;
  again: boolean;
  selectedGroup: boolean;
  groups: Set<string>;
  completedPass: number;
  waiters: LaneWaiter[];
};

export type CatalogMode = "background" | "debounced" | "explicit";

type CatalogWork = {
  account: string;
  generation: number;
  activeMode: CatalogMode | null;
  activeRequest: number;
  nextMode: CatalogMode | null;
  completedPass: number;
  debounceAbort?: AbortController;
  waiters: LaneWaiter[];
};

export type PointReadToken = {
  key: string;
  seq: number;
  previewRevision: number;
};

export type SessionRefreshDeps = {
  isCurrent: (account: string, generation: number) => boolean;
  streamSignal: () => AbortSignal;
  selectedThread: () => string | null;
  currentThreads: () => NativeThread[];
  fetchThreads: (account: string, cursor?: string) => Promise<NativePage<NativeThread>>;
  publishThreads: (threads: NativeThread[]) => void;
  refreshSelectedGroup: (account: string, threadId: string, generation: number) => Promise<void>;
  fetchContacts: (account: string, cursor: string | undefined, signal: AbortSignal) => Promise<NativePage<NativeContact>>;
  fetchCapabilities: (account: string) => Promise<Record<string, unknown>>;
  fetchAccountsIfStale: () => Promise<{ items: Record<string, unknown>[] }>;
  captureCatalogPrivacy: (account: string) => (contacts: NativeContact[]) => void;
  applyCatalog: (
    account: string,
    generation: number,
    contacts: NativeContact[],
    capabilities: Record<string, unknown>,
    accounts: Record<string, unknown>[],
    applyPrivacy: (contacts: NativeContact[]) => void,
  ) => void;
};

/**
 * Coordinates single-thread point reads, full thread-list inventories, and contact catalog loads.
 *
 * Thread inventories and contact catalog loads run on independent coalesced lanes so a multi-page
 * contact catalog reload never delays single-thread read/unread updates or thread-list refreshes.
 * Callers awaiting either lane settle once one pass covering their request completes, while later
 * events coalesce into a follow-up pass without aborting or starving an active pass.
 */
export class SessionRefreshCoordinator {
  private readonly deps: SessionRefreshDeps;
  private threadStateSeq = 0;
  private publishedInventorySeq = 0;
  private threadsRequest = 0;
  private detailsRequest = 0;
  private threadRequests = new Map<string, number>();
  private publishedPointReads = new Map<string, number>();
  private previewRequests = new Map<string, number>();
  private threadsWork?: ThreadsWork;
  private catalogWork?: CatalogWork;
  private catalogAbort?: AbortController;

  constructor(deps: SessionRefreshDeps) {
    this.deps = deps;
  }

  /** Fence all in-flight thread inventories, point reads, and catalog loads (account switch/reset/close). */
  reset(): void {
    this.threadsRequest++;
    this.threadStateSeq++;
    this.publishedInventorySeq = this.threadStateSeq;
    this.detailsRequest++;
    this.catalogAbort?.abort();
    this.catalogWork?.debounceAbort?.abort();
  }

  /** Start a single-thread point read, returning a fence token checked before publishing. */
  beginPointRead(account: string, threadId: string): PointReadToken {
    const key = threadKey(account, threadId);
    const seq = ++this.threadStateSeq;
    this.threadRequests.set(key, (this.threadRequests.get(key) ?? 0) + 1);
    return { key, seq, previewRevision: this.previewRequests.get(key) ?? 0 };
  }

  /** Record that `updatePreview()` wrote a newer `lastMessage` summary onto one thread. */
  markPreviewUpdated(account: string, threadId: string): void {
    const key = threadKey(account, threadId);
    this.previewRequests.set(key, (this.previewRequests.get(key) ?? 0) + 1);
  }

  /**
   * Claim the right to publish a point read into `threads`; the caller must publish when this returns true.
   * Only a full thread inventory or a read of the same thread that started AFTER this point read and
   * actually published supersedes it. A newer read still in flight does not drop it: an action that
   * awaited its own read, such as Mark as unread, must find its result in `threads` once it settles.
   */
  claimPointReadPublish(token: PointReadToken): boolean {
    if (token.seq < this.publishedInventorySeq || token.seq < (this.publishedPointReads.get(token.key) ?? 0)) return false;
    this.publishedPointReads.set(token.key, token.seq);
    return true;
  }

  /** Merge a point-read thread without regressing a `lastMessage` updated while the read was in flight. */
  mergePointReadThread(token: PointReadToken, current: NativeThread, incoming: NativeThread): NativeThread {
    const merged = { ...current, ...incoming };
    if (
      (this.previewRequests.get(token.key) ?? 0) !== token.previewRevision &&
      current.lastMessage &&
      !isStrictlyNewerSummary(incoming.lastMessage, current.lastMessage)
    ) {
      return { ...merged, lastMessage: current.lastMessage };
    }
    return merged;
  }

  /** Load the authoritative thread list; restarts from page 1 if a point read raced with pagination. */
  async refreshThreads(account: string, generation: number): Promise<{ cursor: string; request: number }> {
    while (true) {
      const request = ++this.threadsRequest;
      const inventorySeq = ++this.threadStateSeq;
      const revisions = new Map(this.threadRequests);
      const previewRevisions = new Map(this.previewRequests);
      const threads = await inventory(
        (cursor) => this.deps.fetchThreads(account, cursor),
        () => !this.deps.isCurrent(account, generation) || request !== this.threadsRequest,
      );
      if (!this.deps.isCurrent(account, generation) || request !== this.threadsRequest) {
        return { cursor: threads.cursor, request };
      }
      // A point read begun during this inventory may carry a newer read state, pin, or new row.
      // Restart at page one instead of splicing it into an older page order.
      const pointReadChanged = (thread: NativeThread) => {
        const key = threadKey(account, thread.id);
        return revisions.get(key) !== this.threadRequests.get(key);
      };
      if (threads.items.some(pointReadChanged) || this.deps.currentThreads().some(pointReadChanged)) {
        continue;
      }
      const published = this.mergeNewerPreviews(account, threads.items, previewRevisions);
      this.publishedInventorySeq = inventorySeq;
      this.deps.publishThreads(published);
      return { cursor: threads.cursor, request };
    }
  }

  /** Preserve newer `lastMessage` previews written by `updatePreview()` during a multi-page threads read. */
  private mergeNewerPreviews(account: string, incoming: NativeThread[], beforePreviews: Map<string, number>): NativeThread[] {
    const touched = new Map<string, NativeThread>();
    for (const thread of this.deps.currentThreads()) {
      const key = threadKey(account, thread.id);
      if (beforePreviews.get(key) !== this.previewRequests.get(key)) {
        touched.set(thread.id, thread);
      }
    }
    if (touched.size === 0) return incoming;
    const seen = new Set<string>();
    const merged = incoming.map((thread) => {
      seen.add(thread.id);
      const current = touched.get(thread.id);
      if (!current?.lastMessage || isStrictlyNewerSummary(thread.lastMessage, current.lastMessage)) return thread;
      return { ...thread, lastMessage: current.lastMessage };
    });
    const missing = [...touched.values()].filter((thread) => !seen.has(thread.id));
    if (!missing.length) return merged;
    const missingPinned = missing.filter((thread) => thread.pinned === true);
    const missingOrdinary = missing.filter((thread) => thread.pinned !== true);
    const firstOrdinary = merged.findIndex((thread) => thread.pinned !== true);
    const at = firstOrdinary === -1 ? merged.length : firstOrdinary;
    return [...missingPinned, ...merged.slice(0, at), ...missingOrdinary, ...merged.slice(at)];
  }

  /** Coalesce thread-list (and optional selected-group) refreshes without waiting on contact catalog pages. */
  scheduleThreads(account: string, generation: number, refreshSelectedGroup: boolean, group?: string): Promise<void> {
    const previous = this.threadsWork;
    if (previous?.account === account && previous.generation === generation) {
      if (previous.running) {
        previous.again = true;
      } else {
        // Still waiting in debounce: invalidate older external inventories before the timer fires.
        this.threadsRequest++;
      }
      previous.selectedGroup ||= refreshSelectedGroup;
      if (group) previous.groups.add(group);
      const targetPass = previous.running ? previous.completedPass + 2 : previous.completedPass + 1;
      return addWaiter(previous.waiters, targetPass);
    }
    // Invalidate older external thread inventories immediately, before the debounce pause.
    this.threadsRequest++;
    const work: ThreadsWork = {
      account,
      generation,
      running: false,
      again: false,
      selectedGroup: refreshSelectedGroup,
      groups: new Set(group ? [group] : []),
      completedPass: 0,
      waiters: [],
    };
    this.threadsWork = work;
    const result = addWaiter(work.waiters, 1);
    void (async () => {
      try {
        await pause(50, this.deps.streamSignal());
        do {
          if (!this.deps.isCurrent(account, generation)) return;
          work.again = false;
          work.running = true;
          const withSelectedGroup = work.selectedGroup;
          work.selectedGroup = false;
          const groups = [...work.groups];
          work.groups.clear();
          try {
            const completed = await this.refreshThreads(account, generation);
            if (!this.deps.isCurrent(account, generation)) return;
            if (completed.request !== this.threadsRequest) {
              // An external refresh() superseded this pass before it published; retry for the same pass.
              work.again = true;
              work.selectedGroup ||= withSelectedGroup;
              for (const item of groups) work.groups.add(item);
              clampWaiters(work.waiters, work.completedPass + 1);
              work.running = false;
              continue;
            }
            const selected = this.deps.selectedThread();
            if (selected?.endsWith("@chatroom") && (withSelectedGroup || groups.includes(selected))) {
              await this.deps.refreshSelectedGroup(account, selected, generation).catch(() => {});
            }
            if (!this.deps.isCurrent(account, generation)) return;
            work.completedPass++;
            work.running = false;
            resolveWaitersUpTo(work.waiters, work.completedPass);
          } catch (error) {
            work.running = false;
            if (!this.deps.isCurrent(account, generation)) return;
            work.completedPass++;
            rejectWaitersUpTo(work.waiters, work.completedPass, error);
          }
        } while (work.again || work.selectedGroup || work.groups.size);
      } finally {
        if (this.threadsWork === work) this.threadsWork = undefined;
        resolveAllWaiters(work.waiters);
      }
    })();
    return result;
  }

  /**
   * Coalesce contact catalog reloads so at most one multi-page contact inventory runs at a time.
   * Each caller's promise settles as soon as one pass covering its request completes, while events
   * arriving during that pass coalesce into one background follow-up pass without aborting it.
   */
  scheduleCatalog(account: string, generation: number, mode: CatalogMode): Promise<void> {
    const previous = this.catalogWork;
    if (previous?.account === account && previous.generation === generation) {
      const passInProgress = previous.activeMode !== null && previous.activeRequest === this.detailsRequest;
      if (passInProgress) {
        if (mode === "explicit" && previous.activeMode !== "explicit") {
          // Explicit refresh() or recover() over a stale background/debounced pass:
          // abort the stale pass once and start a fresh pass right away.
          this.detailsRequest++;
          this.catalogAbort?.abort();
          previous.nextMode = "explicit";
          const nextPass = previous.completedPass + 1;
          clampWaiters(previous.waiters, nextPass);
          return addWaiter(previous.waiters, nextPass);
        }
        previous.nextMode = mode === "explicit" || previous.nextMode === "explicit" ? "explicit" : "debounced";
        return addWaiter(previous.waiters, previous.completedPass + 2);
      }
      if (mode === "explicit") {
        previous.nextMode = "explicit";
        previous.debounceAbort?.abort();
      } else if (previous.nextMode === null) {
        previous.nextMode = mode;
      }
      return addWaiter(previous.waiters, previous.completedPass + 1);
    }

    const work: CatalogWork = {
      account,
      generation,
      activeMode: null,
      activeRequest: 0,
      nextMode: mode,
      completedPass: 0,
      waiters: [],
    };
    this.catalogWork = work;
    const result = addWaiter(work.waiters, 1);
    void (async () => {
      try {
        while (work.nextMode !== null) {
          if (work.nextMode === "debounced") {
            await this.pauseCatalogDebounce(work);
          }
          if (!this.deps.isCurrent(account, generation)) return;
          if (work.nextMode === null) break;
          const passMode = work.nextMode;
          work.nextMode = null;
          const request = ++this.detailsRequest;
          work.activeMode = passMode;
          work.activeRequest = request;
          try {
            const completed = await this.runCatalogOnce(account, generation, request);
            work.activeMode = null;
            if (!this.deps.isCurrent(account, generation)) return;
            if (completed && request === this.detailsRequest) {
              work.completedPass++;
              resolveWaitersUpTo(work.waiters, work.completedPass);
            }
          } catch (error) {
            work.activeMode = null;
            if (!this.deps.isCurrent(account, generation)) return;
            if (request === this.detailsRequest) {
              work.completedPass++;
              rejectWaitersUpTo(work.waiters, work.completedPass, error);
            }
          }
        }
      } finally {
        work.debounceAbort = undefined;
        if (this.catalogWork === work) this.catalogWork = undefined;
        resolveAllWaiters(work.waiters);
      }
    })();
    return result;
  }

  /** Resolves once the catalog pass now waiting or running has ended, whatever its outcome. */
  async catalogIdle(): Promise<void> {
    const work = this.catalogWork;
    if (work) await addWaiter(work.waiters, work.completedPass + 1).catch(() => {});
  }

  private async pauseCatalogDebounce(work: CatalogWork): Promise<void> {
    const controller = new AbortController();
    work.debounceAbort = controller;
    const linked = linkAbortSignals(this.deps.streamSignal(), controller.signal);
    try {
      await pause(50, linked.signal);
    } finally {
      linked.cleanup();
      if (work.debounceAbort === controller) work.debounceAbort = undefined;
    }
  }

  private async runCatalogOnce(account: string, generation: number, request: number): Promise<boolean> {
    const controller = new AbortController();
    this.catalogAbort = controller;
    const { signal } = controller;
    const applyPrivacy = this.deps.captureCatalogPrivacy(account);
    const aborted = new Promise<never>((_resolve, reject) => {
      const rejectAbort = () => reject(new DOMException("Aborted", "AbortError"));
      if (signal.aborted) rejectAbort();
      else signal.addEventListener("abort", rejectAbort, { once: true });
    });
    aborted.catch(() => {});
    try {
      const load = Promise.all([
        inventory(
          (cursor) => this.deps.fetchContacts(account, cursor, signal),
          () => signal.aborted || !this.deps.isCurrent(account, generation) || request !== this.detailsRequest,
        ),
        this.deps.fetchCapabilities(account),
        this.deps.fetchAccountsIfStale(),
      ]);
      load.catch(() => {});
      const [contacts, capabilities, accounts] = await Promise.race([load, aborted]);
      if (signal.aborted || !this.deps.isCurrent(account, generation) || request !== this.detailsRequest) return false;
      this.deps.applyCatalog(account, generation, contacts.items, capabilities, accounts.items, applyPrivacy);
      return true;
    } catch (error) {
      if (signal.aborted || !this.deps.isCurrent(account, generation)) return false;
      controller.abort();
      throw error;
    } finally {
      if (this.catalogAbort === controller) this.catalogAbort = undefined;
    }
  }
}
