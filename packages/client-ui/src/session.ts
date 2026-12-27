import {
  NativeApiError,
  NativeWeChatClient,
  isEventKind,
  isNativeTombstone,
  type NativeContact,
  type NativeGroup,
  type NativeEvent,
  type NativeMessage,
  type NativeSendIntent,
  type NativeThread,
  type TextMentions,
  type ThreadUnreadMark,
} from "@agent-wechat/shared";
import { allMentionProblem, canMentionAll, mentionOptions, type MentionToken } from "./mentions.ts";
import type { BrowserCache } from "./browser-cache.ts";
import { HISTORY_TTL_MS, HistoryCache } from "./history-cache.ts";
import { MEDIA_QUOTE_REFUSAL_CODES, isUnreceivedSendNotFound } from "./admission-errors.ts";
import { t } from "./i18n.ts";
import { messageSummary, threadBadgeCount } from "./thread-preview.ts";
import { canReply } from "./reply.ts";
import { isMediaReply, pendingQuotePreview, quoteTargetMatches } from "./quote-preview.ts";
import { buildQuoteSendReference, unwrapReplyDraft, type ReplyDraft } from "./selection-quote.ts";
import { ContactQueries } from "./contact-queries.ts";
import { SessionPeople } from "./session-people.ts";
import { compareMessages, mergeMessage, patchMessageInList, timestamp } from "./message-patch.ts";
export { mergeMessage };
import {
  linkAbortSignals,
  pause,
  revealInSession,
  type MessageRevealOutcome,
  type OlderPageResult,
  type RevealMatch,
  type ThreadOpenResult,
} from "./session-reveal.ts";
export { pause, type MessageRevealOutcome };
import {
  canDismissPendingSend,
  canRetryPendingSend,
  invalidatesAllMentionPermission,
  markSendCheckError,
  markSendNotReceived,
  markSendRetrying,
  markSendRetryOutcome,
  sendTextOptions,
  shouldCheckPendingSendOnActivate,
  type PendingSend,
} from "./pending-send-state.ts";
import { readableError } from "./readable-error.ts";
import { ConversationSight } from "./conversation-sight.ts";
import { inventory, isUnreadMarkUpdate, SessionRefreshCoordinator } from "./session-refresh.ts";

export { inventory, readableError, type PendingSend };

export type Account = {
  id: string;
  alias?: string;
  ownUsername?: string | null;
  authenticated?: boolean;
  connection?: string;
};
export type SessionState = {
  account: string | null;
  accounts: Account[];
  threads: NativeThread[];
  /** Every friend, in the hub's order, then the other people `HubSession.people` has read. */
  contacts: NativeContact[];
  messages: NativeMessage[];
  sends: PendingSend[];
  selected: string | null;
  selectedGroup: NativeGroup | null;
  nextMessages: string | null;
  loading: boolean;
  opening: boolean;
  connected: boolean;
  reconnecting: boolean;
  signInRequired: string | null;
  error: string | null;
  capabilities: Record<string, unknown>;
};
const initial = (): SessionState => ({
  account: null,
  accounts: [],
  threads: [],
  contacts: [],
  messages: [],
  sends: [],
  selected: null,
  selectedGroup: null,
  nextMessages: null,
  loading: false,
  opening: false,
  connected: false,
  reconnecting: false,
  signInRequired: null,
  error: null,
  capabilities: {},
});
/**
 * A `contact.updated` that changes chat-list details rather than a contact card a
 * person edited: a contact record from a sync with WeChat (a contact sync sends
 * many) or a mute set on a contact's chat.
 */
export function isContactListChange(event: NativeEvent): boolean {
  return isEventKind(event, "contact.updated") && (event.data.source === "remote_sync" || event.data.origin === "native_mutation");
}
function isSignOut(event: NativeEvent): boolean {
  return (
    ["account.updated", "account.connection", "account.push"].includes(event.kind) &&
    (event.data.authentication === "logged_out" ||
      event.data.authenticated === false ||
      event.data.state === "auth_required" ||
      event.data.reason === "auth_required")
  );
}

/** Each account activation and thread selection fences every late response. */
export class HubSession {
  readonly contactQueries: ContactQueries;
  readonly people: SessionPeople;
  private value = initial();
  private listeners = new Set<() => void>();
  private eventListeners = new Set<(event: NativeEvent, account: string) => void>();
  /** Observe committed account events without starting a second event stream. */
  onEvent = (listener: (event: NativeEvent, account: string) => void): (() => void) => {
    this.eventListeners.add(listener);
    return () => {
      this.eventListeners.delete(listener);
    };
  };
  /** Whether the selected conversation is seen. `automatic` loads, which nobody asked for, mark it read only then. */
  readonly sight = new ConversationSight();
  private eventGapListeners = new Set<(account: string) => void>();
  /** Refresh dependent views after rebuilding an expired event stream. */
  onEventGap = (listener: (account: string) => void): (() => void) => {
    this.eventGapListeners.add(listener);
    return () => {
      this.eventGapListeners.delete(listener);
    };
  };
  private signOutListeners = new Set<(account: string) => void>();
  onSignedOut = (listener: (account: string) => void): (() => void) => {
    this.signOutListeners.add(listener);
    return () => {
      this.signOutListeners.delete(listener);
    };
  };
  private mediaInvalidationListeners = new Set<(account: string, messageId: string) => void>();
  onMediaInvalidated = (listener: (account: string, messageId: string) => void): (() => void) => {
    this.mediaInvalidationListeners.add(listener);
    return () => {
      this.mediaInvalidationListeners.delete(listener);
    };
  };
  private invalidateMedia(account: string, messageId: string): void {
    for (const listener of this.mediaInvalidationListeners) listener(account, messageId);
  }
  private settingsListeners = new Set<(account: string) => void>();
  onAccountSettings = (listener: (account: string) => void): (() => void) => {
    this.settingsListeners.add(listener);
    return () => {
      this.settingsListeners.delete(listener);
    };
  };
  private mediaListeners = new Set<(assetId: string) => void>();
  onMediaReady = (listener: (assetId: string) => void): (() => void) => {
    this.mediaListeners.add(listener);
    return () => {
      this.mediaListeners.delete(listener);
    };
  };
  private generation = 0;
  private threadGeneration = 0;
  private olderRequest = 0;
  private groupRequest = 0;
  private accountRequest = 0;
  private accountsCheckedAt = -Infinity;
  private readonly refreshCoordinator: SessionRefreshCoordinator;
  private interactionReads = new Set<string>();
  private stream?: AbortController;
  private cursor = "0";
  private pending = new Map<string, PendingSend[]>();
  private retryingSends = new Set<string>();
  private sendRetryEpoch = new Map<string, number>();
  private histories = new HistoryCache();
  private historyLoaded = false;
  private selectFlight?: { threadGeneration: number; promise: Promise<ThreadOpenResult> };
  private historySource = "";
  private historyValidatedAt?: number;
  private stopped = false;
  private cache?: BrowserCache;
  private restoring = false;
  private activationRequest = 0;
  private reconcileFlight?: Promise<void>;
  private restored = new Set<string>();
  private replayReady = false;
  private readonly now: () => number;
  private historyRequest?: AbortController;
  private revealAbort?: AbortController;
  readonly client: NativeWeChatClient;
  private receipts?: {
    read(account: string): PendingSend[];
    write(account: string, sends: PendingSend[]): void;
  };
  constructor(
    client: NativeWeChatClient,
    receipts?: {
      read(account: string): PendingSend[];
      write(account: string, sends: PendingSend[]): void;
    },
    cache?: BrowserCache,
    now: () => number = Date.now,
    initialAccounts?: Account[],
  ) {
    this.client = client;
    this.contactQueries = new ContactQueries(client);
    this.receipts = receipts;
    this.cache = cache;
    this.now = now;
    this.refreshCoordinator = new SessionRefreshCoordinator({
      isCurrent: (account, generation) => this.current(account, generation),
      streamSignal: () => this.stream?.signal ?? new AbortController().signal,
      selectedThread: () => this.value.selected,
      currentThreads: () => this.value.threads,
      fetchThreads: (account, cursor) => this.client.threads(account, { cursor, limit: 200 }),
      publishThreads: (threads) => {
        this.publish({ threads });
        this.persist();
      },
      refreshSelectedGroup: (account, threadId, generation) => this.refreshGroup(account, threadId, generation, this.threadGeneration),
      fetchContacts: (account, cursor, signal) => this.client.contacts(account, { cursor, limit: 200, relation: "friend" }, signal),
      fetchCapabilities: (account) => this.client.capabilities(account),
      fetchAccountsIfStale: () => (this.now() - this.accountsCheckedAt < 5000 ? Promise.resolve({ items: this.value.accounts }) : this.client.accounts()),
      captureCatalogPrivacy: (account) => this.contactQueries.captureCatalog(account),
      applyCatalog: (account, generation, contacts, capabilities, accounts, applyPrivacy) => {
        this.acceptAccounts(accounts.filter((item) => typeof item.id === "string") as Account[]);
        if (!this.current(account, generation)) return;
        this.publish({ contacts: this.people.setFriends(contacts), capabilities });
        applyPrivacy(contacts);
        this.persist();
      },
    });
    this.people = new SessionPeople({
      client,
      isCurrent: (account, generation) => this.current(account, generation),
      selectedThread: () => this.value.selected,
      ownUsername: () => this.value.accounts.find((item) => item.id === this.value.account)?.ownUsername,
      publish: (contacts) => this.publish(contacts ? { contacts } : {}),
      capturePrivacy: (account) => this.contactQueries.captureCatalog(account),
      friendsIdle: () => this.refreshCoordinator.catalogIdle(),
      reloadFriends: (account, generation) => this.refreshCoordinator.scheduleCatalog(account, generation, "debounced"),
      now: this.now,
    });
    if (initialAccounts) {
      this.value.accounts = initialAccounts;
      this.accountsCheckedAt = this.now();
    }
  }
  snapshot = (): SessionState => this.value;
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private current(account: string, generation: number): boolean {
    return !this.stopped && generation === this.generation && account === this.value.account;
  }
  private publish(patch: Partial<SessionState>): void {
    if (this.stopped) return;
    this.value = { ...this.value, ...patch };
    if (patch.sends && this.value.account) {
      this.pending.set(this.value.account, patch.sends);
      this.receipts?.write(this.value.account, patch.sends);
    }
    for (const listener of this.listeners) listener();
  }
  clearError(): void {
    this.publish({ error: null });
  }
  private persist(): void {
    const account = this.value.account;
    if (!account || !this.cache || this.restoring || this.stopped) return;
    void this.cache.writeAccount(account, {
      threads: this.value.threads,
      contacts: this.value.contacts,
      histories: this.histories.export(account),
      cursor: this.cursor,
      ownUsername: this.value.accounts.find((item) => item.id === account)?.ownUsername ?? undefined,
    });
  }
  async clearLocalCache(account = this.value.account): Promise<void> {
    if (!account) return;
    if (account === this.value.account) this.contactQueries.invalidateAccount(account);
    this.histories.clear(account);
    this.restored.clear();
    await this.cache?.clearAccount(account);
  }
  invalidateLocalCache(account: string): void {
    this.histories.clear(account);
    this.restored.clear();
    if (this.value.account === account) {
      this.historyLoaded = false;
      this.historySource = "";
      this.historyValidatedAt = undefined;
    }
  }
  private remember(): void {
    const { account, selected, messages, nextMessages, selectedGroup } = this.value;
    if (this.historyLoaded && account && selected)
      this.histories.set(account, selected, {
        messages,
        nextMessages,
        group: selectedGroup,
        sourceGeneration: this.historySource,
        validatedAt: this.historyValidatedAt,
      });
    this.persist();
  }
  async accounts(): Promise<Account[]> {
    const request = ++this.accountRequest,
      generation = this.generation;
    const result = await this.client.accounts();
    const accounts = result.items.filter((item) => typeof item.id === "string") as Account[];
    if (!this.stopped && request === this.accountRequest && generation === this.generation) {
      this.accountsCheckedAt = this.now();
      this.acceptAccounts(accounts);
    }
    return accounts;
  }
  private acceptAccounts(accounts: Account[]): void {
    const account = this.value.account;
    if (account && accounts.some((item) => item.id === account && item.authenticated === false)) {
      this.value = { ...this.value, accounts };
      this.signedOut(account);
    } else this.publish({ accounts });
  }
  private signedOut(account: string, cursor?: string): void {
    if (this.value.account !== account) return;
    this.resetAccount(account, true, cursor);
    for (const listener of this.signOutListeners) listener(account);
  }
  close(): void {
    this.activationRequest++;
    this.generation++;
    this.threadGeneration++;
    this.olderRequest++;
    this.refreshCoordinator.reset();
    this.stream?.abort();
    this.historyRequest?.abort();
    this.revealAbort?.abort();
    this.revealAbort = undefined;
    this.selectFlight = undefined;
    this.contactQueries.reset(null);
    this.people.stop();
    this.publish(initial());
    this.stopped = true;
    this.mediaListeners.clear();
    this.settingsListeners.clear();
    this.mediaInvalidationListeners.clear();
    this.signOutListeners.clear();
    this.eventListeners.clear();
    this.eventGapListeners.clear();
    this.histories.clear();
    this.sendRetryEpoch.clear();
  }
  deactivate(account = this.value.account): void {
    this.resetAccount(account, false);
  }
  private resetAccount(account: string | null, signedOut: boolean, cursor?: string): void {
    this.activationRequest++;
    if (account) {
      if (this.value.account === account) this.remember();
      this.histories.clear(account);
      if (this.cache?.lastAccount() === account) this.cache.rememberAccount(null);
      void this.cache?.signedOut(account, cursor);
    }
    if (this.value.account !== account) return;
    this.generation++;
    this.threadGeneration++;
    this.olderRequest++;
    this.refreshCoordinator.reset();
    this.stream?.abort();
    this.historyRequest?.abort();
    this.revealAbort?.abort();
    this.revealAbort = undefined;
    this.selectFlight = undefined;
    this.historyLoaded = false;
    this.historySource = "";
    this.historyValidatedAt = undefined;
    this.restoring = false;
    this.replayReady = false;
    this.restored.clear();
    this.cursor = "0";
    this.contactQueries.reset(null);
    this.people.stop();
    this.publish({
      ...initial(),
      accounts: this.value.accounts.map((item) => (signedOut && item.id === account ? { ...item, authenticated: false, connection: "disconnected" } : item)),
      signInRequired: signedOut ? account : null,
    });
  }
  /** Opens an account. `preferred` is the conversation to open first, when the account lists it. */
  async activate(account: string, preferred?: string): Promise<void> {
    const activation = ++this.activationRequest;
    if (this.cache) {
      const accounts = this.now() - this.accountsCheckedAt < 5000 && this.now() >= this.accountsCheckedAt ? this.value.accounts : await this.accounts();
      if (activation !== this.activationRequest || this.stopped) return;
      if (!accounts.some((item) => item.id === account && item.authenticated === true)) {
        this.cache.rememberAccount(null);
        throw new NativeApiError(409, "auth_required");
      }
    }
    this.remember();
    this.historyLoaded = false;
    this.replayReady = false;
    this.historyValidatedAt = undefined;
    this.stream?.abort();
    this.historyRequest?.abort();
    this.revealAbort?.abort();
    this.revealAbort = undefined;
    this.selectFlight = undefined;
    const generation = ++this.generation;
    this.contactQueries.reset(account);
    this.people.start(account, generation);
    this.threadGeneration++;
    this.refreshCoordinator.reset();
    this.cursor = "0";
    const sends = this.pending.get(account) ?? this.receipts?.read(account) ?? [];
    this.publish({
      account,
      threads: [],
      contacts: [],
      messages: [],
      sends,
      selected: null,
      selectedGroup: null,
      nextMessages: null,
      loading: true,
      opening: false,
      connected: false,
      reconnecting: false,
      signInRequired: null,
      error: null,
      capabilities: {},
    });
    const controller = (this.stream = new AbortController());
    this.restoring = !!this.cache;
    this.cache?.rememberAccount(account);
    try {
      let saved = this.cache ? await this.cache.readAccount(account) : undefined;
      if (!this.current(account, generation)) return;
      const own = this.value.accounts.find((item) => item.id === account)?.ownUsername;
      if (saved && own && saved.ownUsername !== own) {
        await this.cache?.clearAccount(account);
        saved = undefined;
      }
      if (saved) {
        this.cursor = saved.cursor;
        this.publish({ threads: saved.threads, contacts: this.people.restore(saved.contacts) });
        for (const [thread, history] of saved.histories) {
          this.histories.set(account, thread, history);
          this.restored.add(JSON.stringify([account, thread]));
        }
      }
      const boundary = await this.refresh(account, generation, false);
      if (!this.current(account, generation)) return;
      if (saved) {
        try {
          if (BigInt(this.cursor) > BigInt(boundary)) throw new Error("Source journal rewound");
          for (let page = 0; BigInt(this.cursor) < BigInt(boundary); page++) {
            if (page >= 10) throw new Error("Catch-up exceeds cache limit");
            const events = await this.client.events(account, this.cursor, 200);
            if (!events.items.length) throw new Error("Incomplete cache catch-up");
            for (const event of events.items) {
              if (!this.current(account, generation)) return;
              // Events after this inventory's boundary belong to the live
              // stream; consuming them here would skip their sidebar updates.
              if (BigInt(event.cursor) > BigInt(boundary)) break;
              if (["message.committed", "message.updated", "message.recalled"].includes(event.kind)) {
                if (event.kind === "message.recalled" && typeof event.data.messageId === "string") {
                  this.invalidateMedia(account, event.data.messageId);
                  const histories = this.histories.export(account);
                  const original = histories.flatMap(([, history]) => history.messages).find((message) => message.id === event.data.messageId);
                  if (original?.serverId)
                    for (const [, history] of histories)
                      for (const message of history.messages)
                        if (message.threadId === original.threadId && message.quote?.serverId === original.serverId && !isMediaReply(message))
                          this.invalidateMedia(account, message.id);
                }
                const affected =
                  typeof event.data.threadId === "string"
                    ? event.data.threadId
                    : this.histories.export(account).find(([, history]) => history.messages.some((message) => message.id === event.data.messageId))?.[0];
                if (affected) this.histories.delete(account, affected);
                else this.histories.clear(account);
              } else if (
                !(saved.signedOut && isSignOut(event)) &&
                !["thread.read-state", "group.updated", "thread.updated", "metadata.changed"].includes(event.kind) &&
                !isContactListChange(event)
              )
                await this.consume(event, account, generation);
              if (!this.current(account, generation)) return;
              this.cursor = event.cursor;
            }
          }
        } catch {
          if (!this.current(account, generation)) return;
          this.histories.clear(account);
          this.restored.clear();
          await this.cache?.clearHistory(account);
          if (!this.current(account, generation)) return;
          this.cursor = boundary;
        }
      } else this.cursor = boundary;
      if (saved?.signedOut) {
        await this.accounts();
        if (!this.current(account, generation)) return;
      }
      this.replayReady = true;
      this.restoring = false;
      const previous = preferred && this.value.threads.some((thread) => thread.id === preferred) ? preferred : this.cache?.view(account).thread;
      const firstActive = this.value.threads.find((thread) => thread.folded !== true)?.id ?? this.value.threads[0]?.id;
      const target = previous && this.value.threads.some((thread) => thread.id === previous) ? previous : firstActive;
      if (target) await this.select(target, false, { automatic: true });
      else this.publish({ loading: false });
    } catch (error) {
      if (this.current(account, generation)) this.publish({ error: readableError(error), loading: false });
    }
    if (this.current(account, generation)) {
      this.restoring = false;
      this.persist();
      void this.watch(account, generation, controller.signal);
      void this.refreshCoordinator.scheduleCatalog(account, generation, "background").catch((error) => {
        if (!this.current(account, generation)) return;
        this.people.friendsSettled();
        // Friends saved by the last session stay usable, and the next changed contact loads the list again.
        if (!this.people.hasFriends()) this.publish({ error: readableError(error) });
      });
      for (const send of this.value.sends) if (shouldCheckPendingSendOnActivate(send)) void this.checkSend(send.key);
    }
  }
  async reconcile(): Promise<void> {
    if (this.reconcileFlight) return this.reconcileFlight;
    const account = this.value.account,
      generation = this.generation;
    if (!account || this.value.opening) return;
    this.reconcileFlight = (async () => {
      if (this.value.connected) {
        const selected = this.value.selected;
        if (selected && !this.revealAbort && !this.fresh(this.histories.get(account, selected))) await this.select(selected, true, { automatic: true });
        return;
      }
      await this.accounts();
      if (!this.current(account, generation)) return;
      const boundary = await this.refresh(account, generation, false);
      if (!this.current(account, generation)) return;
      if (BigInt(this.cursor) > BigInt(boundary)) await this.recover(account, generation);
      else if (this.value.selected && !this.revealAbort) await this.select(this.value.selected, true, { automatic: true });
    })()
      .catch(() => {})
      .finally(() => {
        this.reconcileFlight = undefined;
      });
    return this.reconcileFlight;
  }
  private fresh(history: { validatedAt?: number } | undefined): boolean {
    const at = history?.validatedAt;
    return at !== undefined && Number.isFinite(at) && this.now() >= at && this.now() - at < HISTORY_TTL_MS;
  }
  async select(threadId: string, force = false, options?: { automatic?: boolean }): Promise<void> {
    await this.openThread(threadId, force, options);
  }
  private openThread(threadId: string, force = false, options?: { automatic?: boolean }): Promise<ThreadOpenResult> {
    const account = this.value.account;
    if (!account) return Promise.resolve("cancelled");
    this.remember();
    const cached = this.histories.get(account, threadId);
    this.historyRequest?.abort();
    const request = (this.historyRequest = new AbortController());
    const restoredKey = JSON.stringify([account, threadId]);
    const fromDisk = this.restored.has(restoredKey);
    this.cache?.saveView(account, { thread: threadId });
    this.historyLoaded = !!cached && !fromDisk;
    this.historySource = cached?.sourceGeneration ?? "";
    this.historyValidatedAt = cached?.validatedAt;
    const previousGroup = this.value.selected === threadId ? this.value.selectedGroup : (cached?.group ?? null);
    const generation = this.generation,
      selected = ++this.threadGeneration;
    this.olderRequest++;
    const current = () => this.current(account, generation) && selected === this.threadGeneration;
    this.publish({
      selected: threadId,
      selectedGroup: previousGroup ? { ...previousGroup, canMentionAll: null } : null,
      messages: fromDisk ? [] : (cached?.messages ?? []),
      nextMessages: cached?.nextMessages ?? null,
      loading: true,
      opening: true,
      error: null,
    });
    this.people.open(threadId);
    let settled = false;
    const promise: Promise<ThreadOpenResult> = (async () => {
      try {
        for (let attempt = 0; attempt < 2; attempt++) {
          const baseline = attempt === 0 ? (cached?.messages ?? []) : this.value.messages;
          // Reuse a reconciled list entry only while its history is still fresh.
          const listed = this.value.threads.find((thread) => thread.id === threadId);
          const readBoundary =
            attempt === 0 && !force && listed && ((cached && this.value.connected && this.fresh(cached)) || (fromDisk && this.replayReady))
              ? listed
              : await this.refreshThread(account, threadId, generation, request.signal);
          if (!current()) return "cancelled";
          if (
            attempt === 0 &&
            cached &&
            (!fromDisk || this.replayReady) &&
            !force &&
            (this.value.connected || (fromDisk && this.replayReady)) &&
            this.fresh(cached) &&
            readBoundary.lastMessage !== undefined &&
            (readBoundary.lastMessage?.id ?? null) === (cached.messages.at(-1)?.id ?? null) &&
            threadBadgeCount(readBoundary) === 0
          ) {
            this.historyLoaded = true;
            this.restored.delete(restoredKey);
            this.publish({ messages: cached.messages, loading: false });
            return "loaded"; // Replay maintains this cache only until its history TTL expires.
          }
          const validatedAt = this.now();
          const page = await this.client.messages(account, threadId, { limit: 40 }, request.signal);
          if (!current()) return "cancelled";
          const latest = (page.items.filter((item) => !isNativeTombstone(item)) as NativeMessage[]).reduce(mergeMessage, []);
          // Preserve older loaded pages, replace the current server range, and apply
          // only events received after this request on top of its snapshot.
          const older =
            page.nextCursor && latest.length && this.historySource === page.sourceGeneration
              ? baseline.filter((item) => compareMessages(item, latest[0]) < 0)
              : [];
          const arrivals = this.value.messages.filter((item) => !baseline.includes(item));
          const removed = new Set(page.items.filter(isNativeTombstone).map((item) => item.id));
          const messages = arrivals.reduce(mergeMessage, latest.reduce(mergeMessage, older)).filter((item) => !removed.has(item.id));
          const sameSource = Boolean(this.historySource) && this.historySource === page.sourceGeneration;
          this.restored.delete(restoredKey);
          this.historyLoaded = true;
          this.historySource = page.sourceGeneration;
          this.historyValidatedAt = validatedAt;
          this.publish({
            messages,
            nextMessages: page.nextCursor && sameSource ? this.value.nextMessages : page.nextCursor,
            loading: false,
          });
          this.remember();
          if (threadBadgeCount(readBoundary) <= 0 || (options?.automatic && readBoundary.markedUnread === true)) return "loaded";
          if (this.sight.leavesUnread(threadId, options?.automatic)) return "loaded";
          try {
            await this.client.markRead(account, threadId, readBoundary.readStateVersion);
            if (this.current(account, generation)) await this.refreshThread(account, threadId, generation);
            return "loaded";
          } catch (error) {
            if (!current()) return "cancelled";
            // A conflict admits no read. Reload both version and history once;
            // never clear unseen messages by retrying only with a newer version.
            if (error instanceof NativeApiError && error.code === "read_state_conflict" && attempt === 0) continue;
            this.publish({
              error: t("session.couldnTClearUnreadStatus", { name: readableError(error) }),
            });
            return "loaded";
          }
        }
        return "loaded";
      } catch (error) {
        if (!current()) return "cancelled";
        this.publish({ error: readableError(error), loading: false });
        return "failed";
      } finally {
        settled = true;
        if (this.selectFlight?.threadGeneration === selected) this.selectFlight = undefined;
        if (current()) {
          this.publish({ opening: false });
          if (threadId.endsWith("@chatroom")) void this.refreshGroup(account, threadId, generation, selected).catch(() => {});
        }
      }
    })();
    this.selectFlight = settled ? undefined : { threadGeneration: selected, promise };
    return promise;
  }
  async older(): Promise<void> {
    await this.loadOlderPage();
  }
  private async loadOlderPage(signal?: AbortSignal, allowExpiredRecovery = true): Promise<OlderPageResult> {
    const { account, selected, nextMessages } = this.value,
      generation = this.generation,
      threadGeneration = this.threadGeneration;
    if (signal?.aborted) return { kind: "cancelled" };
    if (!account || !selected || !nextMessages || this.value.loading) return { kind: "skipped" };
    const olderId = ++this.olderRequest;
    this.publish({ loading: true });
    const linked = linkAbortSignals(this.historyRequest?.signal, signal);
    const onCallerAbort = () => {
      if (this.olderRequest === olderId && this.current(account, generation) && threadGeneration === this.threadGeneration) {
        this.olderRequest++;
        this.publish({ loading: false });
      }
    };
    signal?.addEventListener("abort", onCallerAbort, { once: true });
    try {
      const page = await this.client.messages(account, selected, { cursor: nextMessages, limit: 100 }, linked.signal);
      if (this.olderRequest !== olderId || !this.current(account, generation) || threadGeneration !== this.threadGeneration) {
        return signal?.aborted ? { kind: "cancelled" } : { kind: "reloaded" };
      }
      const messages = this.value.messages.reduce(
        mergeMessage,
        (page.items.filter((item) => !isNativeTombstone(item)) as NativeMessage[]).reduce(mergeMessage, []),
      );
      this.publish({ messages, nextMessages: page.nextCursor, loading: false });
      this.historySource = page.sourceGeneration;
      this.remember();
      return { kind: "loaded" };
    } catch (error) {
      if (this.olderRequest !== olderId || !this.current(account, generation) || threadGeneration !== this.threadGeneration) {
        return signal?.aborted ? { kind: "cancelled" } : { kind: "reloaded" };
      }
      if (signal?.aborted) {
        this.publish({ loading: false });
        return { kind: "cancelled" };
      }
      if (allowExpiredRecovery && error instanceof NativeApiError && error.code === "pagination_cursor_expired") {
        this.histories.clear(account);
        this.historyLoaded = false;
        this.historySource = "";
        this.historyValidatedAt = undefined;
        const promise = this.openThread(selected, true, { automatic: true });
        const expectedGen = this.threadGeneration;
        const result = await promise;
        if (!this.current(account, generation) || this.threadGeneration !== expectedGen) return { kind: "reloaded" };
        if (result === "loaded") return { kind: "cursor_expired_reloaded", threadGeneration: expectedGen };
        return result === "failed" ? { kind: "failed", threadGeneration: expectedGen } : { kind: "reloaded" };
      }
      this.publish({ loading: false, error: readableError(error) });
      return { kind: "failed" };
    } finally {
      signal?.removeEventListener("abort", onCallerAbort);
      linked.cleanup();
    }
  }
  private revealWhere(
    match: (messages: NativeMessage[], account: string, selected: string) => RevealMatch,
    signal: AbortSignal,
    maxPages?: number,
  ): Promise<MessageRevealOutcome> {
    if (signal.aborted) return Promise.resolve({ status: "cancelled" });
    const { account, selected } = this.value;
    if (!account || !selected) return Promise.resolve({ status: "cancelled" });
    this.revealAbort?.abort();
    const controller = new AbortController();
    this.revealAbort = controller;
    const linked = linkAbortSignals(controller.signal, signal);
    const generation = this.generation;
    return revealInSession(
      {
        account,
        selected,
        isAccountCurrent: () => this.current(account, generation),
        threadGeneration: () => this.threadGeneration,
        messages: () => this.value.messages,
        loading: () => this.value.loading,
        hasUsableHistory: () => this.historyLoaded,
        nextCursor: () => this.value.nextMessages,
        activeOpenFlight: () => this.selectFlight,
        openCurrentThread: () => ({ promise: this.openThread(selected, false), threadGeneration: this.threadGeneration }),
        loadOlderPage: (stepSignal, allowExpiredRecovery) => this.loadOlderPage(stepSignal, allowExpiredRecovery),
      },
      match,
      linked.signal,
      maxPages,
    ).finally(() => {
      linked.cleanup();
      if (this.revealAbort === controller) this.revealAbort = undefined;
    });
  }
  revealMessage(id: string, signal: AbortSignal): Promise<MessageRevealOutcome> {
    return this.revealWhere((messages, account, selected) => {
      const found = messages.find((m) => m.id === id && m.accountId === account && m.threadId === selected);
      return found ? { status: "found", message: found } : null;
    }, signal);
  }
  revealMessageByServerId(serverId: string, signal: AbortSignal, maxPages?: number): Promise<MessageRevealOutcome> {
    if (!serverId) return Promise.resolve({ status: "not_found" });
    return this.revealWhere(
      (messages, account, selected) => {
        const found = messages.find((m) => m.serverId === serverId && m.accountId === account && m.threadId === selected);
        return found ? { status: "found", message: found } : null;
      },
      signal,
      maxPages,
    );
  }
  revealQuote(parent: NativeMessage, signal: AbortSignal): Promise<MessageRevealOutcome> {
    const { account, selected } = this.value;
    if (!parent.quote) return Promise.resolve({ status: "not_found" });
    if (parent.accountId !== account || parent.threadId !== selected) return Promise.resolve({ status: "cancelled" });
    return this.revealWhere((messages) => {
      const matches = messages.filter((message) => quoteTargetMatches(parent, message));
      if (matches.length === 1) return { status: "found", message: matches[0] };
      if (matches.length > 1) return { status: "not_found" };
      return null;
    }, signal);
  }
  private async refreshThread(account: string, threadId: string, generation: number, signal?: AbortSignal): Promise<NativeThread> {
    const token = this.refreshCoordinator.beginPointRead(account, threadId);
    let thread: NativeThread;
    try {
      thread = await this.client.thread(account, threadId, signal);
    } catch (error) {
      if (!(error instanceof NativeApiError) || error.status !== 404) throw error;
      // A new direct conversation has no session row until its first message.
      return {
        id: threadId,
        accountId: account,
        peerId: threadId,
        kind: threadId.endsWith("@chatroom") ? "group" : "direct",
        displayName: null,
        unreadCount: 0,
        readStateVersion: "",
        history: {},
      };
    }
    if (this.current(account, generation) && this.refreshCoordinator.claimPointReadPublish(token)) {
      const found = this.value.threads.some((item) => item.id === threadId);
      this.publish({
        threads: found
          ? this.value.threads.map((item) => (item.id === threadId ? this.refreshCoordinator.mergePointReadThread(token, item, thread) : item))
          : [thread, ...this.value.threads],
      });
    }
    return thread;
  }
  private async refreshGroup(account: string, thread: string, generation: number, selected: number): Promise<void> {
    const request = this.invalidateAllMentionPermission();
    const group = await this.client.group(account, thread);
    if (
      this.current(account, generation) &&
      selected === this.threadGeneration &&
      thread === this.value.selected &&
      request === this.groupRequest &&
      group.id === thread
    ) {
      this.publish({ selectedGroup: group });
      this.remember();
    }
  }
  private invalidateAllMentionPermission(): number {
    const request = ++this.groupRequest;
    const group = this.value.selectedGroup;
    if (group && group.canMentionAll !== null) this.publish({ selectedGroup: { ...group, canMentionAll: null } });
    return request;
  }
  async markRead(threadId: string): Promise<unknown> {
    const account = this.value.account,
      generation = this.generation;
    if (!account) throw new Error("Select a conversation first.");
    const thread = await this.refreshThread(account, threadId, generation);
    const result = await this.client.markRead(account, threadId, thread.readStateVersion);
    if (this.current(account, generation)) {
      await this.refreshThread(account, threadId, generation);
      if (this.current(account, generation)) this.persist();
    }
    return result;
  }
  async markUnread(threadId: string): Promise<ThreadUnreadMark> {
    const account = this.value.account,
      generation = this.generation;
    if (!account) throw new Error("Select a conversation first.");
    const result = await this.client.markUnread(account, threadId);
    if (this.current(account, generation)) {
      await this.refreshThread(account, threadId, generation);
      if (this.current(account, generation)) this.persist();
    }
    return result;
  }
  async readOnInteraction(account: string, threadId: string): Promise<void> {
    if (this.stopped || account !== this.value.account || threadId !== this.value.selected || !this.historyLoaded || this.value.opening) return;
    const thread = this.value.threads.find((item) => item.id === threadId);
    if (!thread?.readStateVersion || threadBadgeCount(thread) <= 0) return;
    const generation = this.generation;
    const version = thread.readStateVersion;
    const key = JSON.stringify([account, threadId, version]);
    if (this.interactionReads.has(key)) return;
    this.interactionReads.add(key);
    try {
      // Focusing or replying acknowledges this view, never a newer unseen version.
      await this.client.markRead(account, threadId, version);
    } catch (error) {
      if (
        this.current(account, generation) &&
        this.value.selected === threadId &&
        !this.value.error &&
        !(error instanceof NativeApiError && error.code === "read_state_conflict")
      )
        this.publish({
          error: t("session.couldnTClearUnreadStatus", { name: readableError(error) }),
        });
    } finally {
      if (this.current(account, generation)) await this.refreshThread(account, threadId, generation).catch(() => {});
      this.interactionReads.delete(key);
    }
  }
  private loadCatalog(account: string, generation: number): Promise<void> {
    return this.refreshCoordinator.scheduleCatalog(account, generation, "explicit");
  }
  async refresh(account = this.value.account, generation = this.generation, catalog = true): Promise<string> {
    if (!account) return "0";
    if (catalog && this.current(account, generation) && this.value.selected?.endsWith("@chatroom")) this.invalidateAllMentionPermission();
    const threads = await this.refreshCoordinator.refreshThreads(account, generation);
    if (catalog && this.current(account, generation)) {
      this.people.expire();
      const selected = this.value.selected;
      await Promise.all([
        this.loadCatalog(account, generation),
        selected?.endsWith("@chatroom") ? this.refreshGroup(account, selected, generation, this.threadGeneration).catch(() => {}) : null,
      ]);
    }
    return threads.cursor;
  }
  /** One contact changed: the thread list shows its name, and the contact is read alone unless the friend list changed. */
  private async contactChanged(account: string, contactId: string | null | undefined): Promise<void> {
    if (!contactId) return this.refreshConversations(account, true);
    if (this.value.selected?.endsWith("@chatroom")) this.invalidateAllMentionPermission();
    await Promise.all([this.refreshCoordinator.scheduleThreads(account, this.generation, true), this.people.changed(contactId)]);
  }
  /** Coalesce metadata events and mutation completion without opening a chat. */
  refreshConversations(account = this.value.account, catalog = false, group?: string): Promise<void> {
    const generation = this.generation;
    if (!account || !this.current(account, generation)) return Promise.resolve();
    if (this.value.selected?.endsWith("@chatroom") && (catalog || group === this.value.selected)) this.invalidateAllMentionPermission();
    const threads = this.refreshCoordinator.scheduleThreads(account, generation, catalog, group);
    if (!catalog) return threads;
    const contacts = this.refreshCoordinator.scheduleCatalog(account, generation, "debounced");
    return Promise.all([threads, contacts]).then(() => {});
  }
  async refreshMessage(account: string, messageId: string): Promise<void> {
    if (this.value.account !== account) return;
    await this.canonical(account, messageId, this.generation);
  }
  /** Apply a confirmed local field update (such as a saved transcript or translation) to a message in memory and cache. */
  patchMessage(account: string, messageId: string, patch: (message: NativeMessage) => NativeMessage): void {
    let patchedSelected = false;
    if (this.value.account === account) {
      const next = patchMessageInList(this.value.messages, account, messageId, patch);
      if (next) {
        patchedSelected = true;
        this.publish({ messages: next });
        this.remember();
      }
    }
    let patchedBackground = false;
    for (const [thread, history] of this.histories.export(account)) {
      if (patchedSelected && thread === this.value.selected) continue;
      const next = patchMessageInList(history.messages, account, messageId, patch);
      if (next) {
        this.histories.set(account, thread, { ...history, messages: next });
        patchedBackground = true;
      }
    }
    if (patchedBackground && this.value.account === account) this.persist();
  }
  /**
   * Loads a message sent from here, so its pending copy can go. Rejects while the
   * hub can't return it, or the conversation's history is still loading.
   */
  async loadSent(account: string, messageId: string): Promise<void> {
    const generation = this.generation;
    const message = await this.client.message(account, messageId);
    if (!this.current(account, generation)) return;
    const open = message.threadId === this.value.selected;
    if (open && !this.historyLoaded) throw new Error("History is loading.");
    const cached = this.histories.get(account, message.threadId);
    const history = open ? this.value : cached;
    const oldest = history?.messages[0];
    if (
      !history ||
      history.messages.some((item) => item.id === message.id) ||
      // A message before the loaded page isn't on screen.
      (history.nextMessages && oldest && compareMessages(message, oldest) < 0)
    )
      return;
    const messages = mergeMessage(history.messages, message);
    if (open) {
      this.publish({ messages });
      this.remember();
    } else if (cached) this.histories.set(account, message.threadId, { ...cached, messages });
  }
  private async canonical(account: string, messageId: string, generation: number): Promise<NativeMessage | undefined> {
    const message = await this.client.message(account, messageId).catch((error) => {
      // A message that no longer exists, such as an upload notice its file removed, leaves the chat.
      if (!(error instanceof NativeApiError && error.status === 404)) throw error;
      if (this.current(account, generation)) this.removeMessage(account, messageId);
      return undefined;
    });
    if (!message || !this.current(account, generation)) return;
    if (message.recall) {
      this.invalidateMedia(account, messageId);
      const messages = message.threadId === this.value.selected ? this.value.messages : (this.histories.get(account, message.threadId)?.messages ?? []);
      const server = message.serverId ?? messages.find((item) => item.id === message.id)?.serverId;
      for (const quoted of messages) {
        if (server && quoted.accountId === account && quoted.threadId === message.threadId && quoted.quote?.serverId === server && !isMediaReply(quoted))
          this.invalidateMedia(account, quoted.id);
      }
    }
    if (message.threadId === this.value.selected) {
      this.publish({ messages: mergeMessage(this.value.messages, message) });
      this.remember();
    } else {
      const cached = this.histories.get(account, message.threadId);
      if (cached)
        this.histories.set(account, message.threadId, {
          ...cached,
          messages: mergeMessage(cached.messages, message),
        });
    }
    this.publish({
      sends: this.value.sends.filter((send) => send.intent?.localMessageId !== message.id && !(message.serverId && send.intent?.serverId === message.serverId)),
    });
    this.updatePreview(message);
    return message;
  }
  private removeMessage(account: string, messageId: string): void {
    this.invalidateMedia(account, messageId);
    if (this.value.account === account && this.value.messages.some((message) => message.id === messageId)) {
      this.publish({ messages: this.value.messages.filter((message) => message.id !== messageId) });
      this.remember();
    }
    for (const [thread, history] of this.histories.export(account))
      if (history.messages.some((message) => message.id === messageId))
        this.histories.set(account, thread, { ...history, messages: history.messages.filter((message) => message.id !== messageId) });
  }
  private updatePreview(message: NativeMessage): void {
    const senderName = this.people.knownName(message.senderId) ?? null;
    // The thread refresh that follows a message names a member who isn't known here yet.
    if (!senderName && message.senderId && message.direction === "incoming" && message.threadId.endsWith("@chatroom")) return;
    let updated = false;
    const threads = this.value.threads.map((thread) => {
      if (thread.id !== message.threadId) return thread;
      const last = thread.lastMessage;
      if (
        last &&
        last.id !== message.id &&
        (timestamp(last.createdAt) > timestamp(message.createdAt) ||
          (timestamp(last.createdAt) === timestamp(message.createdAt) && last.id.localeCompare(message.id, undefined, { numeric: true }) >= 0))
      )
        return thread;
      updated = true;
      return { ...thread, lastMessage: messageSummary(message, senderName) };
    });
    if (updated && this.value.account) this.refreshCoordinator.markPreviewUpdated(this.value.account, message.threadId);
    this.publish({ threads });
  }
  private async acceptReceipt(intent: NativeSendIntent, account: string, generation: number, key?: string): Promise<void> {
    if (!this.current(account, generation) || intent.accountId !== account) return;
    let sends = this.value.sends;
    const settled = sends.find((send) => send.intent?.id === intent.id)?.intent;
    // Accepted and cancelled intents cannot return to the queue. An admission
    // response or status read may arrive after cancellation or an SSE update.
    if (settled && ["accepted", "cancelled"].includes(settled.state) && intent.state !== settled.state) intent = settled;
    if (key && sends.some((send) => send.key === key)) sends = sends.filter((send) => send.key === key || send.intent?.id !== intent.id);
    const known = sends.some((send) => send.key === key || send.intent?.id === intent.id);
    if (!known && !key && !intent.localMessageId)
      sends = [
        ...sends,
        {
          key: `observed:${intent.id}`,
          text: t("session.messageAnotherClient"),
          threadId: intent.destination,
          intent,
        },
      ];
    this.publish({
      sends: sends.map((send) =>
        send.key === key || send.intent?.id === intent.id
          ? { ...send, intent, uncertain: false, failed: false, retrySubmission: undefined, error: undefined }
          : send,
      ),
    });
    if (intent.localMessageId) {
      await this.canonical(account, intent.localMessageId, generation);
      if (this.current(account, generation))
        this.publish({
          sends: this.value.sends.filter((send) => send.key !== key && send.intent?.id !== intent.id),
        });
      await this.refreshConversations(account);
    }
  }
  async consume(event: NativeEvent, account: string, generation = this.generation): Promise<void> {
    if (!this.current(account, generation)) return;
    for (const listener of this.eventListeners) {
      try {
        listener(event, account);
      } catch {
        /* Presentation observers cannot interrupt event processing. */
      }
    }
    if (isSignOut(event)) {
      this.signedOut(account, event.cursor);
      return;
    }
    if (event.kind === "contact.updated" && typeof event.data.contactId === "string") {
      const id = event.data.contactId;
      this.contactQueries.invalidate(account, id);
    }
    const contactsMayHaveChanged =
      (event.kind === "metadata.changed" && event.data.kind === "contacts") ||
      (event.kind === "projection.blocked" && event.data.stream === "contact") ||
      isEventKind(event, "contacts.labels.updated");
    if (contactsMayHaveChanged && !this.contactQueries.denied(account)) {
      this.contactQueries.invalidateAccount(account);
    }
    if (event.kind === "account.settings_updated") for (const listener of this.settingsListeners) listener(account);
    if (event.kind === "message.recalled" && typeof event.data.messageId === "string") this.invalidateMedia(account, event.data.messageId);
    if (event.kind === "media.ready" && typeof event.data.assetId === "string") {
      for (const listener of this.mediaListeners) listener(event.data.assetId);
    }
    if (event.kind === "message.recalled" && event.data.removed === true && typeof event.data.messageId === "string") {
      // A recalled pat's row is deleted: drop it here instead of reading it.
      this.removeMessage(account, event.data.messageId);
      if (this.current(account, generation)) await this.refreshConversations(account);
    } else if (
      (event.kind === "message.committed" || event.kind === "message.updated" || event.kind === "message.recalled") &&
      typeof event.data.messageId === "string"
    ) {
      const message = await this.canonical(account, event.data.messageId, generation);
      if (message && this.current(account, generation)) {
        await this.refreshConversations(account);
      }
    } else if (event.kind === "send.updated" && typeof event.data.id === "string") {
      await this.acceptReceipt(await this.client.send(account, event.data.id), account, generation);
    } else if (event.kind === "thread.read-state") {
      if (typeof event.data.threadId === "string") await this.refreshThread(account, event.data.threadId, generation);
      else await this.refresh(account, generation, false);
    } else if (isUnreadMarkUpdate(event)) {
      await this.refreshThread(account, event.data.threadId, generation);
    } else if (["thread.updated", "group.updated"].includes(event.kind)) {
      if (isEventKind(event, "group.updated")) this.people.membersChanged(event.data.groupId);
      await this.refreshConversations(
        account,
        false,
        typeof event.data.groupId === "string"
          ? event.data.groupId
          : event.kind === "group.updated" && typeof event.data.threadId === "string"
            ? event.data.threadId
            : undefined,
      );
    } else if (["account.updated", "account.connection"].includes(event.kind)) {
      await this.accounts();
    } else if (isEventKind(event, "contact.updated")) {
      const applied = this.contactChanged(account, event.data.contactId);
      if (!isContactListChange(event) || event.data.origin !== "contact_sync") return applied;
      void applied.catch((error) => {
        if (this.current(account, generation)) this.publish({ error: readableError(error) });
      });
    } else if (isEventKind(event, "contacts.labels.updated") || (event.kind === "metadata.changed" && event.data.kind !== "avatar")) {
      if (event.data.kind === "contacts") this.people.expire();
      if (event.data.kind === "members") this.people.membersChanged();
      await this.refreshConversations(account, true);
    }
    // Push hints and control diagnostics carry no conversation content.
  }
  private async recover(account: string, generation: number): Promise<void> {
    this.contactQueries.invalidateAccount(account);
    const boundary = await this.refresh(account, generation);
    if (!this.current(account, generation)) return;
    this.histories.clear(account);
    this.restored.clear();
    await this.cache?.clearHistory(account);
    if (!this.current(account, generation)) return;
    this.historyLoaded = false;
    const selected = this.value.selected;
    if (selected) await this.select(selected, false, { automatic: true });
    if (this.current(account, generation)) {
      this.cursor = boundary;
      for (const listener of this.eventGapListeners) {
        try {
          listener(account);
        } catch {
          /* View observers cannot interrupt recovery. */
        }
      }
    }
  }
  private async watch(account: string, generation: number, signal: AbortSignal): Promise<void> {
    while (!signal.aborted && this.current(account, generation)) {
      try {
        if (this.value.reconnecting) await this.refreshConversations(account);
        if (signal.aborted || !this.current(account, generation)) return;
        for await (const event of this.client.watch(account, this.cursor, signal, {
          onActivity: () => {
            if (this.current(account, generation) && !signal.aborted && !this.value.connected)
              this.publish({
                connected: true,
                reconnecting: false,
                error: null,
              });
          },
        })) {
          if (signal.aborted || !this.current(account, generation)) return;
          const unreadMarkUpdate = isUnreadMarkUpdate(event);
          const metadataOnly =
            (["thread.updated", "group.updated"].includes(event.kind) && !unreadMarkUpdate) ||
            event.kind === "contact.updated" ||
            isEventKind(event, "contacts.labels.updated") ||
            (event.kind === "metadata.changed" && event.data.kind !== "avatar");
          const applied = this.consume(event, account, generation);
          if (metadataOnly) {
            // Do not serialize an entire contact-sync burst into one read per
            // event. The shared refresh persists the final order when complete.
            void applied.catch((error) => {
              if (this.current(account, generation)) this.publish({ error: readableError(error) });
            });
          } else await applied;
          if (this.current(account, generation)) {
            this.cursor = event.cursor;
            if (metadataOnly) continue;
            if (
              ["message.committed", "message.updated", "message.recalled", "group.updated", "metadata.changed", "thread.read-state"].includes(event.kind) ||
              unreadMarkUpdate
            )
              this.persist();
            else void this.cache?.checkpoint(account, this.cursor);
          }
        }
        if (!signal.aborted && this.current(account, generation)) this.publish({ connected: false, reconnecting: true });
      } catch (error) {
        if (signal.aborted || !this.current(account, generation)) return;
        if (error instanceof NativeApiError && error.code === "auth_required") {
          this.signedOut(account);
          return;
        }
        if (error instanceof NativeApiError && [401, 403].includes(error.status)) {
          this.contactQueries.reset(account, error);
        }
        this.publish({
          connected: false,
          reconnecting: true,
          error: readableError(error),
        });
        if (error instanceof NativeApiError && ["cursor_expired", "event_cursor_expired"].includes(error.code)) {
          try {
            await this.recover(account, generation);
          } catch {
            /* Retry recovery on the next connection. */
          }
        }
      }
      await pause(1500, signal);
    }
  }
  async send(text: string, replyTo?: NativeMessage | ReplyDraft, tokens: MentionToken[] = []): Promise<boolean> {
    const account = this.value.account,
      threadId = this.value.selected,
      generation = this.generation;
    if (!account || !threadId || !text.trim()) return false;
    let mentions: TextMentions | undefined;
    try {
      mentions = mentionOptions(text, tokens);
    } catch (error) {
      this.publish({ error: error instanceof Error ? error.message : t("session.chooseMentionedMembersAgain") });
      return false;
    }
    if (mentions && (!threadId.endsWith("@chatroom") || this.value.capabilities.inlineTextMentions !== true)) {
      this.publish({ error: t("session.hubCannotSendInlineMentions") });
      return false;
    }
    if (mentions?.all && !canMentionAll(this.value.selectedGroup, threadId)) {
      this.publish({ error: allMentionProblem(this.value.selectedGroup, threadId) });
      return false;
    }
    if (this.value.selectedGroup?.isInGroup === false) {
      this.publish({
        error: t("session.noLongerGroupCachedHistory"),
      });
      return false;
    }
    const { message: replyMessage, partial: replyPartial } = unwrapReplyDraft(replyTo);
    const target = replyMessage && (this.value.messages.find((message) => message.id === replyMessage.id) ?? replyMessage);
    if (
      target &&
      (replyMessage?.accountId !== account ||
        replyMessage?.threadId !== threadId ||
        target.accountId !== account ||
        target.threadId !== threadId ||
        target.serverId !== replyMessage?.serverId ||
        !canReply(target) ||
        this.value.capabilities.quotedTextSend !== true ||
        (replyPartial && this.value.capabilities.quotedPartialTextSend !== true))
    ) {
      this.publish({ error: t("session.messageCanTQuotedChoose") });
      return false;
    }
    const quote = target ? buildQuoteSendReference({ message: target, ...(replyPartial ? { partial: replyPartial } : {}) }) : undefined;
    if (target && !quote) {
      this.publish({ error: t("session.messageCanTQuotedChoose") });
      return false;
    }
    const senderLabel = target?.direction === "outgoing" ? t("session.you") : (this.people.knownName(target?.senderId) ?? target?.senderId ?? null);
    const quotePreview = target ? pendingQuotePreview(target, senderLabel, replyPartial) : undefined;
    const key = crypto.randomUUID();
    this.publish({
      sends: [...this.value.sends, { key, text, threadId, ...(quote && { quote, quotePreview }), ...(mentions && { mentions }) }],
      error: null,
    });
    void this.readOnInteraction(account, threadId);
    try {
      const intent = await this.client.sendText(
        account,
        threadId,
        text,
        key,
        quote || mentions ? { ...(quote && { quote }), ...(mentions && { mentions }) } : undefined,
      );
      if (this.current(account, generation)) {
        await this.acceptReceipt(intent, account, generation, key);
        // Re-read after admission: send.updated can beat the POST response.
        await this.acceptReceipt(await this.client.send(account, intent.id), account, generation, key);
      } else {
        const sends = (this.pending.get(account) ?? []).map((send) => (send.key === key ? { ...send, intent } : send));
        this.pending.set(account, sends);
        this.receipts?.write(account, sends);
      }
    } catch (error) {
      if (this.current(account, generation) && error instanceof NativeApiError && error.code === "auth_required") this.signedOut(account);
      if (
        (quote || mentions) &&
        error instanceof NativeApiError &&
        !error.retryable &&
        [
          ...MEDIA_QUOTE_REFUSAL_CODES,
          "invalid_quote_request",
          "quote_sender_unavailable",
          "invalid_mentions",
          "invalid_mention_text",
          "mentions_require_group",
          "mention_member_unavailable",
          "mention_group_membership_unavailable",
          "mention_all_forbidden",
          "mention_all_permission_unavailable",
          "quote_mentions_unsupported",
          "invalid_request",
        ].includes(error.code)
      ) {
        // These admission errors occur before an intent exists. Preserve the
        // composer's text/reference instead of showing an uncertain send.
        if (this.current(account, generation)) {
          if (this.value.selected === threadId && ["mention_all_forbidden", "mention_all_permission_unavailable"].includes(error.code))
            this.invalidateAllMentionPermission();
          this.publish({
            sends: this.value.sends.filter((send) => send.key !== key),
            error: readableError(error),
          });
        } else {
          const sends = (this.pending.get(account) ?? []).filter((send) => send.key !== key);
          this.pending.set(account, sends);
          this.receipts?.write(account, sends);
        }
        return false;
      }
      const update = (sends: PendingSend[]) => sends.map((send) => (send.key === key ? { ...send, uncertain: true, error: readableError(error) } : send));
      if (this.current(account, generation)) this.publish({ sends: update(this.value.sends) });
      else {
        const sends = update(this.pending.get(account) ?? []);
        this.pending.set(account, sends);
        this.receipts?.write(account, sends);
      }
    }
    return true;
  }
  async checkSend(key: string): Promise<void> {
    const account = this.value.account,
      generation = this.generation;
    if (!account || this.retryingSends.has(key)) return;
    const entry = this.value.sends.find((send) => send.key === key);
    if (!entry) return;
    const epoch = this.sendRetryEpoch.get(key) ?? 0;
    const known = entry.intent;
    try {
      const receipt = known ? await this.client.send(account, known.id) : await this.client.sendByKey(account, key);
      if (!this.current(account, generation) || this.retryingSends.has(key) || (this.sendRetryEpoch.get(key) ?? 0) !== epoch) return;
      if (this.value.sends.find((send) => send.key === key)?.intent !== known) return;
      if ("clientId" in receipt) await this.acceptReceipt(receipt, account, generation, key);
    } catch (error) {
      if (!this.current(account, generation) || this.retryingSends.has(key) || (this.sendRetryEpoch.get(key) ?? 0) !== epoch) return;
      const latest = this.value.sends.find((send) => send.key === key);
      if (!latest || latest.intent !== known) return;
      if (!known && isUnreceivedSendNotFound(error)) {
        if (latest.failed && !latest.retrySubmission) return;
        this.publish({ sends: markSendNotReceived(this.value.sends, key) });
        return;
      }
      this.publish({ sends: markSendCheckError(this.value.sends, key, error) });
    }
  }
  async retrySend(key: string): Promise<void> {
    const account = this.value.account;
    if (!account || this.retryingSends.has(key)) return;
    const send = this.value.sends.find((entry) => entry.key === key);
    if (!send || !canRetryPendingSend(send)) return;
    this.sendRetryEpoch.set(key, (this.sendRetryEpoch.get(key) ?? 0) + 1);
    this.retryingSends.add(key);
    this.publish({ sends: markSendRetrying(this.value.sends, key) });
    try {
      const intent = await this.client.sendText(account, send.threadId, send.text, key, sendTextOptions(send));
      if (!this.stopped && this.value.account === account) {
        await this.acceptReceipt(intent, account, this.generation, key);
        try {
          const latestReceipt = await this.client.send(account, intent.id);
          if (!this.stopped && this.value.account === account) await this.acceptReceipt(latestReceipt, account, this.generation, key);
        } catch {
          /* The intent is already recorded; events or status check will update it. */
        }
      } else {
        const sends = (this.pending.get(account) ?? []).map((entry) =>
          entry.key === key ? { ...entry, intent, uncertain: false, failed: false, retrySubmission: undefined, error: undefined } : entry,
        );
        this.pending.set(account, sends);
        this.receipts?.write(account, sends);
      }
    } catch (error) {
      const isAuthError = error instanceof NativeApiError && error.code === "auth_required";
      if (!this.stopped && this.value.account === account && isAuthError) this.signedOut(account);
      if (!this.stopped && this.value.account === account) {
        const current = this.value.sends.find((entry) => entry.key === key);
        if (!current || current.intent) return;
        const outcome = markSendRetryOutcome(this.value.sends, key, error);
        if (outcome.definiteRefusal && this.value.selected === send.threadId && invalidatesAllMentionPermission(error)) this.invalidateAllMentionPermission();
        this.publish({ sends: outcome.sends });
      } else {
        const existing = this.pending.get(account) ?? [];
        const current = existing.find((entry) => entry.key === key);
        if (!current || current.intent) return;
        const outcome = markSendRetryOutcome(existing, key, error);
        this.pending.set(account, outcome.sends);
        this.receipts?.write(account, outcome.sends);
      }
    } finally {
      this.retryingSends.delete(key);
    }
  }
  async cancelSend(key: string): Promise<void> {
    const account = this.value.account,
      generation = this.generation,
      known = this.value.sends.find((send) => send.key === key)?.intent;
    if (!account || known?.state !== "queued") return;
    try {
      const receipt = await this.client.cancelSend(account, known.id);
      if ("clientId" in receipt) await this.acceptReceipt(receipt, account, generation, key);
    } catch (error) {
      if (this.current(account, generation) && this.value.sends.find((send) => send.key === key)?.intent === known)
        this.publish({
          sends: this.value.sends.map((send) => (send.key === key ? { ...send, uncertain: true, error: readableError(error) } : send)),
        });
    }
  }
  dismissSend(key: string): void {
    this.publish({
      sends: this.value.sends.map((send) => (send.key === key && canDismissPendingSend(send) ? { ...send, dismissed: true } : send)),
    });
  }
}
