import { useCallback, useEffect, useRef, useState } from "react";
import {
  NativeApiError,
  isEventKind,
  type Favorite,
  type FavoriteAdd,
  type FavoriteChange,
  type FavoriteNoteChange,
  type FavoriteNoteInput,
  type FavoriteSummary,
  type FavoriteTag,
  type FavoriteTagName,
  type FavoriteTagsChange,
  type FavoriteUsage,
} from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { nextCursorGuard } from "../infinite-scroll-state.ts";
import { readableError } from "../session.ts";
import { apiStarredForFilter, apiTypeForFilter, shouldRefreshAfterFavoritesSync, type FavoriteFilterId } from "./favorites-helpers.ts";
import { DetailRequestTracker, FAVORITES_PAGE_LIMIT, fetchFavoritePages, removeFavoriteDetail } from "./favorites-state.ts";

/**
 * Plain-text WeChat notes carry no `<title>` or `<desc>` on their `<favitem>` root, so
 * `GET /favorites` summaries omit their text until `GET /favorites/{id}` (a fast local
 * profile read) is fetched. Prefetch those details in small bounded batches so real notes
 * display their first lines cleanly in the sidebar.
 */
async function prefetchUntitledNotes(
  client: Connection["session"]["client"],
  account: string,
  pageItems: readonly FavoriteSummary[],
  knownDetails: Readonly<Record<number, Favorite>>,
  isCurrent: () => boolean,
  onLoaded: (loaded: Favorite[]) => void,
): Promise<void> {
  const pending = pageItems.filter(
    (item) => item.type === "note" && item.status === "complete" && !item.title && !item.description && knownDetails[item.id]?.updatedAt !== item.updatedAt,
  );
  if (pending.length === 0) return;
  const loaded: Favorite[] = [];
  for (let index = 0; index < pending.length; index += 6) {
    if (!isCurrent()) return;
    const batch = await Promise.all(pending.slice(index, index + 6).map((item) => client.favorite(account, item.id).catch(() => null)));
    for (const detail of batch) {
      if (detail) loaded.push(detail);
    }
  }
  if (loaded.length > 0 && isCurrent()) onLoaded(loaded);
}

export type FavoritesState = {
  items: FavoriteSummary[];
  nextCursor: string | null;
  usage: FavoriteUsage | null;
  tags: FavoriteTag[];
  loading: boolean;
  refreshing: boolean;
  loadingMore: boolean;
  error: string | null;
  refreshError: string | null;
  loadMoreError: string | null;
  securityCheckRequired: boolean;
  filter: FavoriteFilterId;
  selectedTagId: number | null;
  searchQuery: string;
  detailsById: Record<number, Favorite>;
  activeDetail: Favorite | null;
  detailLoading: boolean;
  detailError: string | null;
  notice: string | null;
  clearNotice: () => void;
  setFilter: (filter: FavoriteFilterId) => void;
  setSelectedTagId: (tagId: number | null) => void;
  setSearchQuery: (query: string) => void;
  refresh: () => Promise<void>;
  loadMore: () => Promise<void>;
  retry: () => void;
  ensureDetail: (favoriteId: number) => void;
  refreshItem: (favoriteId: number) => Promise<Favorite | null>;
  addFavorite: (input: { text: string } | { note: FavoriteNoteInput }, tagNames?: string[]) => Promise<{ result: FavoriteAdd; tagError: string | null }>;
  editFavoriteNote: (favoriteId: number, input: string | FavoriteNoteInput) => Promise<FavoriteNoteChange>;
  deleteFavorite: (favoriteId: number) => Promise<FavoriteChange>;
  updateItemTags: (favoriteId: number, change: { addTags?: FavoriteTagName[]; removeTags?: FavoriteTagName[] }) => Promise<FavoriteTagsChange>;
  setFavoriteStarred: (favoriteId: number, starred: boolean) => Promise<FavoriteTagsChange>;
  renameTag: (tagId: number, name: string) => Promise<FavoriteChange>;
  deleteTag: (tagId: number) => Promise<FavoriteChange>;
};

export function useFavorites({
  connection,
  account,
  active,
  selectedId,
}: {
  connection: Connection;
  account: string | null;
  active: boolean;
  selectedId: number | null;
}): FavoritesState {
  const { session } = connection;
  const [items, setItems] = useState<FavoriteSummary[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [usage, setUsage] = useState<FavoriteUsage | null>(null);
  const [tags, setTags] = useState<FavoriteTag[]>([]);
  const [loading, setLoading] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const [loadMoreError, setLoadMoreError] = useState<string | null>(null);
  const [securityCheckRequired, setSecurityCheckRequired] = useState(false);
  const [filter, setFilter] = useState<FavoriteFilterId>("all");
  const [selectedTagId, setSelectedTagId] = useState<number | null>(null);
  const [searchQuery, setSearchQuery] = useState("");
  const [detailsById, setDetailsById] = useState<Record<number, Favorite>>({});
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const generationRef = useRef(0);
  const listRequestRef = useRef(0);
  const refreshingRef = useRef(false);
  const loadingMoreRef = useRef(false);
  const loadedPagesRef = useRef(1);
  const tagsRequestRef = useRef(0);
  const detailRequestsRef = useRef(new DetailRequestTracker());
  const lazyDetailsInflightRef = useRef(new Set<number>());
  const usageRef = useRef<FavoriteUsage | null>(null);
  usageRef.current = usage;
  const usageRetriedRef = useRef(false);
  const filterRef = useRef(filter);
  filterRef.current = filter;
  const tagRef = useRef(selectedTagId);
  tagRef.current = selectedTagId;
  const selectedIdRef = useRef(selectedId);
  selectedIdRef.current = selectedId;
  const detailsByIdRef = useRef(detailsById);
  detailsByIdRef.current = detailsById;

  const mergePrefetchedDetails = useCallback((loaded: Favorite[]) => {
    setDetailsById((current) => {
      const next = { ...current };
      for (const detail of loaded) {
        if (!next[detail.id] || next[detail.id].updatedAt < detail.updatedAt) {
          next[detail.id] = detail;
        }
      }
      return next;
    });
  }, []);

  const resetAll = useCallback(() => {
    generationRef.current += 1;
    listRequestRef.current += 1;
    refreshingRef.current = false;
    loadingMoreRef.current = false;
    loadedPagesRef.current = 1;
    tagsRequestRef.current += 1;
    detailRequestsRef.current.reset();
    lazyDetailsInflightRef.current.clear();
    usageRetriedRef.current = false;
    setItems([]);
    setNextCursor(null);
    setUsage(null);
    setTags([]);
    setLoading(false);
    setRefreshing(false);
    setLoadingMore(false);
    setError(null);
    setRefreshError(null);
    setLoadMoreError(null);
    setSecurityCheckRequired(false);
    setFilter("all");
    setSelectedTagId(null);
    setSearchQuery("");
    setDetailsById({});
    setDetailLoading(false);
    setDetailError(null);
    setNotice(null);
  }, []);

  const lastScopeRef = useRef<string | null>(null);
  useEffect(() => {
    const scope = `${connection.serverId}:${account ?? ""}`;
    if (lastScopeRef.current === scope) return;
    lastScopeRef.current = scope;
    resetAll();
  }, [account, connection, resetAll]);

  const fetchTags = useCallback(
    async (targetAccount: string, generation: number) => {
      const request = ++tagsRequestRef.current;
      try {
        const reply = await session.client.favoriteTags(targetAccount);
        if (generation !== generationRef.current || request !== tagsRequestRef.current) return;
        setTags(reply.tags);
      } catch (err) {
        if (generation !== generationRef.current || request !== tagsRequestRef.current) return;
        if (err instanceof NativeApiError && err.code === "favorites_security_check_required") {
          setSecurityCheckRequired(true);
        }
      }
    },
    [session.client],
  );

  const fetchList = useCallback(
    async (targetAccount: string, generation: number, targetFilter: FavoriteFilterId, targetTagId: number | null, silent = false, userRefresh = false) => {
      const request = ++listRequestRef.current;
      loadingMoreRef.current = false;
      const pagesToFetch = silent ? loadedPagesRef.current : 1;
      if (!silent) {
        loadedPagesRef.current = 1;
        setLoading(true);
        setLoadingMore(false);
        setError(null);
        setRefreshError(null);
        setLoadMoreError(null);
      } else if (userRefresh) {
        setRefreshError(null);
      }
      try {
        const result = await fetchFavoritePages(session.client, targetAccount, {
          type: apiTypeForFilter(targetFilter),
          tag: targetTagId ?? undefined,
          starred: apiStarredForFilter(targetFilter),
          pages: pagesToFetch,
          limit: FAVORITES_PAGE_LIMIT,
          isStale: () => generation !== generationRef.current || request !== listRequestRef.current,
        });
        if (!result || generation !== generationRef.current || request !== listRequestRef.current) return;
        loadedPagesRef.current = result.pagesLoaded;
        setItems(result.items);
        setNextCursor(result.nextCursor);
        if (result.usage) setUsage(result.usage);
        setError(null);
        setRefreshError(null);
        setLoading(false);
        void prefetchUntitledNotes(
          session.client,
          targetAccount,
          result.items,
          detailsByIdRef.current,
          () => generation === generationRef.current && request === listRequestRef.current,
          mergePrefetchedDetails,
        );
      } catch (err) {
        if (generation !== generationRef.current || request !== listRequestRef.current) return;
        if (err instanceof NativeApiError && err.code === "favorites_security_check_required") {
          setSecurityCheckRequired(true);
        }
        const message = readableError(err);
        if (userRefresh) {
          setRefreshError(message);
        } else {
          setError(message);
        }
        setLoading(false);
      }
    },
    [session.client, mergePrefetchedDetails],
  );

  const fetchDetail = useCallback(
    async (targetAccount: string, generation: number, favoriteId: number, silent = false) => {
      const request = detailRequestsRef.current.start(favoriteId);
      if (!silent && favoriteId === selectedIdRef.current) {
        setDetailLoading(true);
        setDetailError(null);
      }
      try {
        const detail = await session.client.favorite(targetAccount, favoriteId);
        if (generation !== generationRef.current || !detailRequestsRef.current.isLatest(favoriteId, request)) return;
        setDetailsById((current) => ({ ...current, [detail.id]: detail }));
        if (favoriteId === selectedIdRef.current) {
          setDetailError(null);
          setDetailLoading(false);
        }
      } catch (err) {
        if (generation !== generationRef.current || !detailRequestsRef.current.isLatest(favoriteId, request)) return;
        if (err instanceof NativeApiError && err.code === "favorites_security_check_required") {
          setSecurityCheckRequired(true);
        }
        if (err instanceof NativeApiError && err.code === "favorite_not_found") {
          setDetailsById((current) => removeFavoriteDetail(current, favoriteId));
          setItems((current) => current.filter((item) => item.id !== favoriteId));
        }
        if (favoriteId === selectedIdRef.current) {
          setDetailError(readableError(err));
          setDetailLoading(false);
        }
      }
    },
    [session.client],
  );

  useEffect(() => {
    if (!active || !account) return;
    const generation = generationRef.current;
    void fetchList(account, generation, filter, selectedTagId);
    void fetchTags(account, generation);
  }, [active, account, filter, selectedTagId, fetchList, fetchTags]);

  useEffect(() => {
    if (!active || !account || selectedId == null) {
      setDetailLoading(false);
      setDetailError(null);
      return;
    }
    const generation = generationRef.current;
    void fetchDetail(account, generation, selectedId);
  }, [active, account, selectedId, fetchDetail]);

  useEffect(() => {
    if (!account) return;
    const generation = generationRef.current;
    const offEvent = session.onEvent((event, eventAccount) => {
      if (eventAccount !== account || !isEventKind(event, "favorites.sync")) return;
      const decision = shouldRefreshAfterFavoritesSync(event.data, usageRef.current !== null, usageRetriedRef.current);
      if (decision.securityCheckRequired) {
        setSecurityCheckRequired(true);
        return;
      }
      if (event.data.state === "complete") {
        setSecurityCheckRequired(false);
      }
      if (!active || !decision.refresh) return;
      if (decision.retryUsage) usageRetriedRef.current = true;
      void fetchList(account, generation, filterRef.current, tagRef.current, true);
      void fetchTags(account, generation);
      if (selectedIdRef.current != null) {
        void fetchDetail(account, generation, selectedIdRef.current, true);
      }
    });
    const offGap = session.onEventGap((gapAccount) => {
      if (gapAccount !== account || !active) return;
      void fetchList(account, generation, filterRef.current, tagRef.current, true);
      void fetchTags(account, generation);
      if (selectedIdRef.current != null) {
        void fetchDetail(account, generation, selectedIdRef.current, true);
      }
    });
    const offSignOut = session.onSignedOut((signedOutAccount) => {
      if (signedOutAccount === account) resetAll();
    });
    return () => {
      offEvent();
      offGap();
      offSignOut();
    };
  }, [account, active, session, fetchList, fetchTags, fetchDetail, resetAll]);

  const loadMore = useCallback(async () => {
    if (!account || !nextCursor || loadingMore || loading || loadingMoreRef.current) return;
    const generation = generationRef.current;
    const request = listRequestRef.current;
    const cursor = nextCursor;
    loadingMoreRef.current = true;
    setLoadingMore(true);
    setLoadMoreError(null);
    try {
      const page = await session.client.favorites(account, {
        type: apiTypeForFilter(filter),
        tag: selectedTagId ?? undefined,
        starred: apiStarredForFilter(filter),
        cursor,
        limit: FAVORITES_PAGE_LIMIT,
      });
      if (generation !== generationRef.current || request !== listRequestRef.current) return;
      loadedPagesRef.current += 1;
      setItems((current) => {
        const seen = new Set(current.map((item) => item.id));
        const appended = page.items.filter((item) => !seen.has(item.id));
        return [...current, ...appended];
      });
      setNextCursor(nextCursorGuard(cursor, page.nextCursor));
      if (page.usage) setUsage(page.usage);
      void prefetchUntitledNotes(
        session.client,
        account,
        page.items,
        detailsByIdRef.current,
        () => generation === generationRef.current && request === listRequestRef.current,
        mergePrefetchedDetails,
      );
    } catch (err) {
      if (generation !== generationRef.current || request !== listRequestRef.current) return;
      setLoadMoreError(readableError(err));
    } finally {
      if (generation === generationRef.current && request === listRequestRef.current) {
        loadingMoreRef.current = false;
        setLoadingMore(false);
      }
    }
  }, [account, nextCursor, loadingMore, loading, filter, selectedTagId, session.client, mergePrefetchedDetails]);

  const refresh = useCallback(async () => {
    if (!account || refreshingRef.current) return;
    const generation = generationRef.current;
    refreshingRef.current = true;
    setRefreshing(true);
    setRefreshError(null);
    try {
      await Promise.all([
        fetchList(account, generation, filterRef.current, tagRef.current, true, true),
        fetchTags(account, generation),
        selectedIdRef.current != null ? fetchDetail(account, generation, selectedIdRef.current, true) : Promise.resolve(),
      ]);
    } finally {
      if (generation === generationRef.current) {
        refreshingRef.current = false;
        setRefreshing(false);
      }
    }
  }, [account, fetchList, fetchTags, fetchDetail]);

  const retry = useCallback(() => {
    if (!account) return;
    usageRetriedRef.current = false;
    setSecurityCheckRequired(false);
    setError(null);
    setRefreshError(null);
    setLoadMoreError(null);
    setDetailError(null);
    setNotice(null);
    const generation = generationRef.current;
    void fetchList(account, generation, filterRef.current, tagRef.current);
    void fetchTags(account, generation);
    if (selectedIdRef.current != null) {
      void fetchDetail(account, generation, selectedIdRef.current);
    }
  }, [account, fetchList, fetchTags, fetchDetail]);

  const ensureDetail = useCallback(
    (favoriteId: number) => {
      if (!account || !active) return;
      if (detailsByIdRef.current[favoriteId] || lazyDetailsInflightRef.current.has(favoriteId)) return;
      const generation = generationRef.current;
      lazyDetailsInflightRef.current.add(favoriteId);
      void session.client
        .favorite(account, favoriteId)
        .then((detail) => {
          if (generation !== generationRef.current) return;
          setDetailsById((current) => (current[detail.id] && current[detail.id].updatedAt >= detail.updatedAt ? current : { ...current, [detail.id]: detail }));
        })
        .catch(() => {})
        .finally(() => {
          if (generation === generationRef.current) {
            lazyDetailsInflightRef.current.delete(favoriteId);
          }
        });
    },
    [account, active, session.client],
  );

  const addFavorite = useCallback(
    async (input: { text: string } | { note: FavoriteNoteInput }, tagNames?: string[]) => {
      if (!account) throw new NativeApiError(409, "auth_required");
      setNotice(null);
      const generation = generationRef.current;
      const result = await session.client.addFavorite(account, input);
      let tagError: string | null = null;
      if (result.outcome === "applied") {
        const created = result.favorite;
        if (created && generation === generationRef.current) {
          setDetailsById((current) => ({ ...current, [created.id]: created }));
        }
        if (result.id != null && tagNames && tagNames.length > 0) {
          try {
            await session.client.updateFavoriteTags(account, result.id, { addTags: tagNames });
            if (generation === generationRef.current) {
              await fetchDetail(account, generation, result.id, true);
            }
          } catch (err) {
            tagError = readableError(err);
            if (generation === generationRef.current) setNotice(tagError);
          }
        }
        if (generation === generationRef.current) {
          void fetchList(account, generation, filterRef.current, tagRef.current, true);
          void fetchTags(account, generation);
        }
      }
      return { result, tagError };
    },
    [account, session.client, fetchDetail, fetchList, fetchTags],
  );

  const refreshItem = useCallback(
    async (favoriteId: number) => {
      if (!account) return null;
      const generation = generationRef.current;
      const request = detailRequestsRef.current.start(favoriteId);
      const detail = await session.client.favorite(account, favoriteId);
      if (generation !== generationRef.current) return null;
      if (detailRequestsRef.current.isLatest(favoriteId, request)) {
        setDetailsById((current) => ({ ...current, [detail.id]: detail }));
        if (favoriteId === selectedIdRef.current) {
          setDetailError(null);
          setDetailLoading(false);
        }
      }
      void fetchList(account, generation, filterRef.current, tagRef.current, true);
      return detail;
    },
    [account, session.client, fetchList],
  );

  const editFavoriteNote = useCallback(
    async (favoriteId: number, input: string | FavoriteNoteInput) => {
      if (!account) throw new NativeApiError(409, "auth_required");
      setNotice(null);
      const generation = generationRef.current;
      try {
        const result = await session.client.editFavoriteNote(account, favoriteId, input);
        if (generation === generationRef.current) {
          if (result.outcome === "applied") {
            connection.favoriteMedia.invalidateFavorite(account, favoriteId);
            await Promise.all([fetchDetail(account, generation, favoriteId, true), fetchList(account, generation, filterRef.current, tagRef.current, true)]);
          } else if (result.outcome === "conflict_copy") {
            await Promise.all([fetchList(account, generation, filterRef.current, tagRef.current, true), fetchTags(account, generation)]);
          }
        }
        return result;
      } catch (err) {
        if (generation === generationRef.current && err instanceof NativeApiError && err.code === "favorites_security_check_required") {
          setSecurityCheckRequired(true);
        }
        throw err;
      }
    },
    [account, connection.favoriteMedia, session.client, fetchDetail, fetchList, fetchTags],
  );

  const deleteFavorite = useCallback(
    async (favoriteId: number) => {
      if (!account) throw new NativeApiError(409, "auth_required");
      const generation = generationRef.current;
      const result = await session.client.deleteFavorite(account, favoriteId);
      if (result.outcome === "applied" && generation === generationRef.current) {
        connection.favoriteMedia.invalidateFavorite(account, favoriteId);
        setItems((current) => current.filter((item) => item.id !== favoriteId));
        setDetailsById((current) => {
          const next = { ...current };
          delete next[favoriteId];
          return next;
        });
        void fetchTags(account, generation);
        void fetchList(account, generation, filterRef.current, tagRef.current, true);
      }
      return result;
    },
    [account, connection.favoriteMedia, session.client, fetchTags, fetchList],
  );

  const updateItemTags = useCallback(
    async (favoriteId: number, change: { addTags?: FavoriteTagName[]; removeTags?: FavoriteTagName[] }) => {
      if (!account) throw new NativeApiError(409, "auth_required");
      setNotice(null);
      const generation = generationRef.current;
      const result = await session.client.updateFavoriteTags(account, favoriteId, change);
      if (generation === generationRef.current) {
        await Promise.all([
          fetchDetail(account, generation, favoriteId, true),
          fetchTags(account, generation),
          fetchList(account, generation, filterRef.current, tagRef.current, true),
        ]);
      }
      return result;
    },
    [account, session.client, fetchDetail, fetchTags, fetchList],
  );

  const setFavoriteStarred = useCallback(
    async (favoriteId: number, starred: boolean) => {
      if (!account) throw new NativeApiError(409, "auth_required");
      setNotice(null);
      const generation = generationRef.current;
      const result = await session.client.setFavoriteStarred(account, favoriteId, starred);
      if (generation === generationRef.current && result.starred !== undefined) {
        const nextStarred = result.starred;
        setItems((current) => current.map((item) => (item.id === favoriteId ? { ...item, starred: nextStarred } : item)));
        setDetailsById((current) => {
          const existing = current[favoriteId];
          return existing ? { ...current, [favoriteId]: { ...existing, starred: nextStarred } } : current;
        });
      }
      return result;
    },
    [account, session.client],
  );

  const renameTag = useCallback(
    async (tagId: number, name: string) => {
      if (!account) throw new NativeApiError(409, "auth_required");
      const generation = generationRef.current;
      const result = await session.client.renameFavoriteTag(account, tagId, name);
      if (result.outcome === "applied" && generation === generationRef.current) {
        void fetchTags(account, generation);
        void fetchList(account, generation, filterRef.current, tagRef.current, true);
        if (selectedIdRef.current != null) {
          void fetchDetail(account, generation, selectedIdRef.current, true);
        }
      }
      return result;
    },
    [account, session.client, fetchTags, fetchList, fetchDetail],
  );

  const deleteTag = useCallback(
    async (tagId: number) => {
      if (!account) throw new NativeApiError(409, "auth_required");
      const generation = generationRef.current;
      const result = await session.client.deleteFavoriteTag(account, tagId);
      if (result.outcome === "applied" && generation === generationRef.current) {
        const nextTag = tagRef.current === tagId ? null : tagRef.current;
        if (tagRef.current === tagId) setSelectedTagId(null);
        void fetchTags(account, generation);
        void fetchList(account, generation, filterRef.current, nextTag, true);
        if (selectedIdRef.current != null) {
          void fetchDetail(account, generation, selectedIdRef.current, true);
        }
      }
      return result;
    },
    [account, session.client, fetchTags, fetchList, fetchDetail],
  );

  const clearNotice = useCallback(() => setNotice(null), []);

  return {
    items,
    nextCursor,
    usage,
    tags,
    loading,
    refreshing,
    loadingMore,
    error,
    refreshError,
    loadMoreError,
    securityCheckRequired,
    filter,
    selectedTagId,
    searchQuery,
    detailsById,
    activeDetail: selectedId != null ? (detailsById[selectedId] ?? null) : null,
    detailLoading,
    detailError,
    notice,
    clearNotice,
    setFilter,
    setSelectedTagId,
    setSearchQuery,
    refresh,
    loadMore,
    retry,
    ensureDetail,
    refreshItem,
    addFavorite,
    editFavoriteNote,
    deleteFavorite,
    updateItemTags,
    setFavoriteStarred,
    renameTag,
    deleteTag,
  };
}
