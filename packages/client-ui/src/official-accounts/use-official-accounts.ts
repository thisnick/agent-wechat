import { useCallback, useEffect, useRef, useState } from "react";
import { isEventKind, type OfficialAccount, type OfficialAccountFeedItem } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { nextCursorGuard } from "../infinite-scroll-state.ts";
import { readableError } from "../session.ts";

export type OfficialAccountFilterId = "all" | "subscription" | "service" | "starred";

const ACCOUNTS_LIMIT = 200;
const MAX_ACCOUNT_PAGES = 20;
const FEED_PAGE_LIMIT = 30;

export type OfficialAccountsState = {
  accounts: OfficialAccount[];
  accountsLoading: boolean;
  accountsError: string | null;
  selectedAccount: OfficialAccount | null;
  selectedAccountLoading: boolean;
  filter: OfficialAccountFilterId;
  searchQuery: string;
  setFilter: (filter: OfficialAccountFilterId) => void;
  setSearchQuery: (query: string) => void;
  feedItems: OfficialAccountFeedItem[];
  feedNextCursor: string | null;
  feedLoading: boolean;
  feedLoadingMore: boolean;
  feedError: string | null;
  feedLoadMoreError: string | null;
  refreshingAccountId: string | null;
  refreshNotice: string | null;
  refreshError: string | null;
  clearRefreshFeedback: () => void;
  reloadAll: () => void;
  loadMoreFeed: () => Promise<void>;
  refreshAccount: (id: string) => Promise<void>;
};

export function useOfficialAccounts({
  connection,
  account,
  active,
  selectedId,
}: {
  connection: Connection;
  account: string | null;
  active: boolean;
  selectedId: string | null;
}): OfficialAccountsState {
  const { session } = connection;
  const [accounts, setAccounts] = useState<OfficialAccount[]>([]);
  const [accountsLoading, setAccountsLoading] = useState(false);
  const [accountsError, setAccountsError] = useState<string | null>(null);
  const [fallbackAccount, setFallbackAccount] = useState<OfficialAccount | null>(null);
  const [fallbackLoading, setFallbackLoading] = useState(false);
  const [filter, setFilter] = useState<OfficialAccountFilterId>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [feedItems, setFeedItems] = useState<OfficialAccountFeedItem[]>([]);
  const [feedNextCursor, setFeedNextCursor] = useState<string | null>(null);
  const [feedLoading, setFeedLoading] = useState(false);
  const [feedLoadingMore, setFeedLoadingMore] = useState(false);
  const [feedError, setFeedError] = useState<string | null>(null);
  const [feedLoadMoreError, setFeedLoadMoreError] = useState<string | null>(null);
  const [refreshingAccountId, setRefreshingAccountId] = useState<string | null>(null);
  const [refreshNotice, setRefreshNotice] = useState<{ accountId: string; status: string } | null>(null);
  const [refreshError, setRefreshError] = useState<{ accountId: string; message: string } | null>(null);

  const generationRef = useRef(0);
  const accountsRequestRef = useRef(0);
  const fallbackRequestRef = useRef(0);
  const feedRequestRef = useRef(0);
  const silentFeedRequestRef = useRef(0);
  const feedPagedRef = useRef(false);
  const loadingMoreRef = useRef(false);
  const selectedIdRef = useRef(selectedId);
  selectedIdRef.current = selectedId;
  const followedIdsRef = useRef<Set<string>>(new Set());
  followedIdsRef.current = new Set(accounts.map((item) => item.id));
  const feedItemsRef = useRef<OfficialAccountFeedItem[]>([]);
  feedItemsRef.current = feedItems;

  const resetAll = useCallback(() => {
    generationRef.current += 1;
    accountsRequestRef.current += 1;
    fallbackRequestRef.current += 1;
    feedRequestRef.current += 1;
    silentFeedRequestRef.current += 1;
    feedPagedRef.current = false;
    loadingMoreRef.current = false;
    setAccounts([]);
    setAccountsLoading(false);
    setAccountsError(null);
    setFallbackAccount(null);
    setFallbackLoading(false);
    setFilter("all");
    setSearchQuery("");
    setFeedItems([]);
    setFeedNextCursor(null);
    setFeedLoading(false);
    setFeedLoadingMore(false);
    setFeedError(null);
    setFeedLoadMoreError(null);
    setRefreshingAccountId(null);
    setRefreshNotice(null);
    setRefreshError(null);
  }, []);

  const lastScopeRef = useRef<string | null>(null);
  useEffect(() => {
    const scope = `${connection.serverId}:${account ?? ""}`;
    if (lastScopeRef.current === scope) return;
    lastScopeRef.current = scope;
    resetAll();
  }, [account, connection.serverId, resetAll]);

  const fetchAccounts = useCallback(
    async (targetAccount: string, generation: number, silent = false) => {
      const request = ++accountsRequestRef.current;
      if (!silent) {
        setAccountsLoading(true);
        setAccountsError(null);
      }
      try {
        const collected: OfficialAccount[] = [];
        const seen = new Set<string>();
        let cursor: string | undefined;
        for (let page = 0; page < MAX_ACCOUNT_PAGES; page++) {
          const reply = await session.client.officialAccounts(targetAccount, {
            limit: ACCOUNTS_LIMIT,
            ...(cursor ? { cursor } : {}),
          });
          if (generation !== generationRef.current || request !== accountsRequestRef.current) return;
          for (const item of reply.items) {
            if (!seen.has(item.id)) {
              seen.add(item.id);
              collected.push(item);
            }
          }
          const next = nextCursorGuard(cursor ?? null, reply.nextCursor ?? null);
          if (!next) break;
          cursor = next;
        }
        setAccounts(collected);
        setAccountsError(null);
        setAccountsLoading(false);
      } catch (err) {
        if (generation !== generationRef.current || request !== accountsRequestRef.current) return;
        setAccountsError(readableError(err));
        setAccountsLoading(false);
      }
    },
    [session.client],
  );

  const fetchFeed = useCallback(
    async (targetAccount: string, generation: number, targetOfficialAccountId: string | null, options: { silent?: boolean; clearExisting?: boolean } = {}) => {
      const { silent = false, clearExisting = false } = options;
      if (silent) {
        const baseFeedRequest = feedRequestRef.current;
        const silentRequest = ++silentFeedRequestRef.current;
        try {
          const reply = await session.client.officialAccountsFeed(targetAccount, {
            ...(targetOfficialAccountId ? { accountId: targetOfficialAccountId } : {}),
            limit: FEED_PAGE_LIMIT,
          });
          if (generation !== generationRef.current || baseFeedRequest !== feedRequestRef.current || silentRequest !== silentFeedRequestRef.current) {
            return;
          }
          const current = feedItemsRef.current;
          const pagedOrLoading = feedPagedRef.current || loadingMoreRef.current;
          const currentIds = new Set(current.map((item) => item.messageId));
          const overlaps = reply.items.some((item) => currentIds.has(item.messageId));
          if (!pagedOrLoading || (!overlaps && reply.nextCursor)) {
            if (pagedOrLoading) {
              // No overlap with the paged tail: reset to page 1 so scrolling does not leave a gap,
              // and cancel any in-flight loadMoreFeed targeting the obsolete cursor.
              feedRequestRef.current += 1;
              feedPagedRef.current = false;
              loadingMoreRef.current = false;
              setFeedLoadingMore(false);
            }
            setFeedItems(reply.items);
            setFeedNextCursor(reply.nextCursor ?? null);
            setFeedLoadMoreError(null);
          } else {
            const incomingIds = new Set(reply.items.map((item) => item.messageId));
            setFeedItems((prev) => [...reply.items, ...prev.filter((item) => !incomingIds.has(item.messageId))]);
          }
          setFeedError(null);
          setFeedLoading(false);
        } catch (err) {
          if (generation !== generationRef.current || baseFeedRequest !== feedRequestRef.current || silentRequest !== silentFeedRequestRef.current) {
            return;
          }
          if (feedItemsRef.current.length === 0) {
            setFeedError(readableError(err));
          }
          setFeedLoading(false);
        }
        return;
      }

      const request = ++feedRequestRef.current;
      silentFeedRequestRef.current += 1;
      feedPagedRef.current = false;
      loadingMoreRef.current = false;
      setFeedLoadingMore(false);
      if (clearExisting) {
        setFeedItems([]);
        setFeedNextCursor(null);
      }
      setFeedLoading(true);
      setFeedError(null);
      setFeedLoadMoreError(null);
      try {
        const reply = await session.client.officialAccountsFeed(targetAccount, {
          ...(targetOfficialAccountId ? { accountId: targetOfficialAccountId } : {}),
          limit: FEED_PAGE_LIMIT,
        });
        if (generation !== generationRef.current || request !== feedRequestRef.current) return;
        setFeedItems(reply.items);
        setFeedNextCursor(reply.nextCursor ?? null);
        setFeedError(null);
        setFeedLoading(false);
      } catch (err) {
        if (generation !== generationRef.current || request !== feedRequestRef.current) return;
        setFeedError(readableError(err));
        setFeedLoading(false);
      }
    },
    [session.client],
  );

  useEffect(() => {
    if (!active || !account) return;
    const generation = generationRef.current;
    void fetchAccounts(account, generation);
  }, [active, account, fetchAccounts]);

  useEffect(() => {
    if (!active || !account) return;
    setRefreshNotice(null);
    setRefreshError(null);
    const generation = generationRef.current;
    void fetchFeed(account, generation, selectedId, { clearExisting: true });
  }, [active, account, selectedId, fetchFeed]);

  const inListSelected = selectedId ? (accounts.find((item) => item.id === selectedId) ?? null) : null;

  // Fetch an individual Official Account when selected directly (e.g. an unfollowed
  // saved account or one beyond the sidebar list) so detail views do not show a false error.
  useEffect(() => {
    const request = ++fallbackRequestRef.current;
    if (!active || !account || !selectedId || inListSelected || accountsLoading) {
      setFallbackAccount(null);
      setFallbackLoading(false);
      return;
    }
    const generation = generationRef.current;
    setFallbackLoading(true);
    setFallbackAccount(null);
    void session.client
      .officialAccount(account, selectedId)
      .then((detail) => {
        if (generation !== generationRef.current || request !== fallbackRequestRef.current) return;
        setFallbackAccount(detail);
        setFallbackLoading(false);
      })
      .catch(() => {
        if (generation !== generationRef.current || request !== fallbackRequestRef.current) return;
        setFallbackAccount(null);
        setFallbackLoading(false);
      });
  }, [active, account, selectedId, inListSelected, accountsLoading, session.client]);

  useEffect(() => {
    if (!account) return;
    const generation = generationRef.current;
    const offEvent = session.onEvent((event, eventAccount) => {
      if (eventAccount !== account || !active) return;
      if (isEventKind(event, "message.committed")) {
        const target = selectedIdRef.current;
        const threadId = event.data.threadId;
        const relevant = target ? threadId === target : followedIdsRef.current.has(threadId);
        if (!relevant) return;
        void fetchFeed(account, generation, target, { silent: true });
      } else if (isEventKind(event, "contact.updated")) {
        void fetchAccounts(account, generation, true);
      }
    });
    const offGap = session.onEventGap((gapAccount) => {
      if (gapAccount !== account || !active) return;
      void fetchAccounts(account, generation, true);
      void fetchFeed(account, generation, selectedIdRef.current, { silent: true });
    });
    const offSignOut = session.onSignedOut((signedOutAccount) => {
      if (signedOutAccount === account) resetAll();
    });
    return () => {
      offEvent();
      offGap();
      offSignOut();
    };
  }, [account, active, session, fetchAccounts, fetchFeed, resetAll]);

  const loadMoreFeed = useCallback(async () => {
    if (!account || !feedNextCursor || feedLoading || feedLoadingMore || loadingMoreRef.current) return;
    const generation = generationRef.current;
    const request = feedRequestRef.current;
    const cursor = feedNextCursor;
    loadingMoreRef.current = true;
    setFeedLoadingMore(true);
    setFeedLoadMoreError(null);
    try {
      const page = await session.client.officialAccountsFeed(account, {
        ...(selectedId ? { accountId: selectedId } : {}),
        limit: FEED_PAGE_LIMIT,
        cursor,
      });
      if (generation !== generationRef.current || request !== feedRequestRef.current) return;
      feedPagedRef.current = true;
      setFeedItems((current) => {
        const seen = new Set(current.map((item) => item.messageId));
        return [...current, ...page.items.filter((item) => !seen.has(item.messageId))];
      });
      setFeedNextCursor(nextCursorGuard(cursor, page.nextCursor ?? null));
    } catch (err) {
      if (generation !== generationRef.current || request !== feedRequestRef.current) return;
      setFeedLoadMoreError(readableError(err));
    } finally {
      if (generation === generationRef.current && request === feedRequestRef.current) {
        loadingMoreRef.current = false;
        setFeedLoadingMore(false);
      }
    }
  }, [account, feedNextCursor, feedLoading, feedLoadingMore, selectedId, session.client]);

  const refreshAccount = useCallback(
    async (id: string) => {
      if (!account || refreshingAccountId) return;
      const generation = generationRef.current;
      setRefreshingAccountId(id);
      setRefreshNotice(null);
      setRefreshError(null);
      try {
        const updated = await session.client.refreshOfficialAccount(account, id);
        if (generation !== generationRef.current) return;
        setAccounts((current) => {
          const exists = current.some((item) => item.id === updated.id);
          return exists ? current.map((item) => (item.id === updated.id ? updated : item)) : current;
        });
        setFallbackAccount((current) => (current?.id === updated.id ? updated : current));
        if (selectedIdRef.current === id) {
          setRefreshNotice({ accountId: id, status: "updated" });
        }
      } catch (err) {
        if (generation !== generationRef.current) return;
        if (selectedIdRef.current === id) {
          setRefreshError({ accountId: id, message: readableError(err) });
        }
      } finally {
        if (generation === generationRef.current) {
          setRefreshingAccountId(null);
        }
      }
    },
    [account, refreshingAccountId, session.client],
  );

  const reloadAll = useCallback(() => {
    if (!account) return;
    const generation = generationRef.current;
    void fetchAccounts(account, generation);
    void fetchFeed(account, generation, selectedIdRef.current);
  }, [account, fetchAccounts, fetchFeed]);

  const clearRefreshFeedback = useCallback(() => {
    setRefreshNotice(null);
    setRefreshError(null);
  }, []);

  const selectedAccount = inListSelected ?? (fallbackAccount?.id === selectedId ? fallbackAccount : null);
  const selectedAccountLoading = Boolean(selectedId && !selectedAccount && (accountsLoading || fallbackLoading));

  return {
    accounts,
    accountsLoading,
    accountsError,
    selectedAccount,
    selectedAccountLoading,
    filter,
    searchQuery,
    setFilter,
    setSearchQuery,
    feedItems,
    feedNextCursor,
    feedLoading,
    feedLoadingMore,
    feedError,
    feedLoadMoreError,
    refreshingAccountId,
    refreshNotice: refreshNotice?.accountId === selectedId ? refreshNotice.status : null,
    refreshError: refreshError?.accountId === selectedId ? refreshError.message : null,
    clearRefreshFeedback,
    reloadAll,
    loadMoreFeed,
    refreshAccount,
  };
}
