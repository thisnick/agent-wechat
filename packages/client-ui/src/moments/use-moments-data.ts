import { isEventKind, type Moment } from "@agent-wechat/shared";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import type { Connection } from "../connection.ts";
import { nextCursorGuard } from "../infinite-scroll-state.ts";
import { mergeRefreshedPage } from "../pull-to-refresh-state.ts";
import { isMomentNotFoundError, momentErrorMessage } from "./moment-errors.ts";
import { combineAlbumMoments, compareMomentsNewestFirst } from "./moment-helpers.ts";

export type MomentsListState = {
  items: Moment[];
  pinned: Moment[];
  unpinned: Moment[];
  next: string | null;
  notice: string | null;
  loading: boolean;
  refreshing: boolean;
  loadingMore: boolean;
  error: string;
  loadMoreError: string;
};

type InternalMomentsListState = {
  /** Chronological paginated posts from `/moments`, never reordered by pin status. */
  datedItems: Moment[];
  /** Album pinned posts kept apart from `datedItems` and combined only for display. */
  pinnedItems: Moment[];
  /** True once a complete `?pinned=true` response (`!next`) has been received. */
  pinnedAuthoritative: boolean;
  next: string | null;
  notice: string | null;
  loading: boolean;
  refreshing: boolean;
  loadingMore: boolean;
  error: string;
  loadMoreError: string;
};

const EMPTY_LIST: InternalMomentsListState = {
  datedItems: [],
  pinnedItems: [],
  pinnedAuthoritative: false,
  next: null,
  notice: null,
  loading: true,
  refreshing: false,
  loadingMore: false,
  error: "",
  loadMoreError: "",
};

function mergePosts(existing: readonly Moment[], incoming: readonly Moment[]): Moment[] {
  const byId = new Map<string, Moment>();
  for (const post of existing) byId.set(post.id, post);
  for (const post of incoming) byId.set(post.id, post);
  return [...byId.values()];
}

export type MomentsListOptions = {
  /** Called right before a page-1 load starts; returns a callback invoked only when that load succeeds. */
  onFirstPageRequest?: () => ((items: readonly Moment[]) => void) | undefined;
};

/**
 * Loads and paginates the Moments feed (when `author` is omitted) or one
 * user's album (when `author` is provided), and keeps open posts updated from
 * `moment_notice.*` SSE events and event-stream gaps.
 *
 * For albums, pinned posts are fetched and stored separately from the
 * chronological `datedItems` list so page 1 renders immediately without waiting
 * on `?pinned=true`, failed pinned reads keep previous pins, and refreshes
 * never drop older pinned posts.
 */
export function useMomentsList(connection: Connection, account: string, author?: string, options?: MomentsListOptions) {
  const [state, setState] = useState<InternalMomentsListState>(EMPTY_LIST);
  const generation = useRef(0);
  const pinnedGeneration = useRef(0);
  const pinnedInFlightRef = useRef<{ refresh: boolean } | null>(null);
  const controller = useRef<AbortController | null>(null);
  const pinnedController = useRef<AbortController | null>(null);
  const moreController = useRef<AbortController | null>(null);
  const refreshingRef = useRef(false);
  const loadingMoreRef = useRef(false);
  const onFirstPageRequestRef = useRef(options?.onFirstPageRequest);
  onFirstPageRequestRef.current = options?.onFirstPageRequest;

  const display = useMemo(() => {
    if ((state.loading || Boolean(state.error)) && state.datedItems.length === 0) {
      return { pinned: [] as Moment[], unpinned: [] as Moment[], items: [] as Moment[] };
    }
    if (!author) {
      return { pinned: [] as Moment[], unpinned: state.datedItems, items: state.datedItems };
    }
    return combineAlbumMoments(state.datedItems, state.pinnedItems, state.pinnedAuthoritative);
  }, [author, state.datedItems, state.pinnedItems, state.pinnedAuthoritative, state.loading, state.error]);

  const itemsRef = useRef<Moment[]>([]);
  itemsRef.current = display.items;
  const pinnedIdsRef = useRef<Set<string>>(new Set());
  pinnedIdsRef.current = new Set(display.pinned.map((post) => post.id));

  const loadPinned = useCallback(
    (gen: number, refresh: boolean): void => {
      if (!author) return;
      const pinnedGen = ++pinnedGeneration.current;
      pinnedController.current?.abort();
      const pinnedAbort = new AbortController();
      pinnedController.current = pinnedAbort;
      pinnedInFlightRef.current = { refresh };
      void connection.session.client
        .moments(
          account,
          {
            author,
            pinned: true,
            ...(refresh ? { refresh: true } : {}),
          },
          pinnedAbort.signal,
        )
        .then((pinnedPage) => {
          if (gen !== generation.current || pinnedGen !== pinnedGeneration.current || pinnedAbort.signal.aborted) return;
          const pinnedIds = new Set(pinnedPage.items.map((post) => post.id));
          const pinnedById = new Map(pinnedPage.items.map((post) => [post.id, post.pinned ? post : { ...post, pinned: true }]));
          const authoritative = !pinnedPage.next;
          setState((prev) => ({
            ...prev,
            datedItems: prev.datedItems.map((post) => {
              const fresh = pinnedById.get(post.id);
              if (fresh) return fresh;
              return authoritative && post.pinned && !pinnedIds.has(post.id) ? { ...post, pinned: false } : post;
            }),
            pinnedItems: [...pinnedById.values()],
            pinnedAuthoritative: authoritative,
          }));
        })
        .catch(() => {
          // Best-effort pinned fetch: keep any prior pinned posts on refresh and let the album work normally.
        })
        .finally(() => {
          if (pinnedGen === pinnedGeneration.current) {
            pinnedInFlightRef.current = null;
          }
        });
    },
    [connection, account, author],
  );

  const loadFirst = useCallback(
    async (refresh: boolean): Promise<boolean> => {
      if (refresh && refreshingRef.current) return false;
      const gen = ++generation.current;
      controller.current?.abort();
      moreController.current?.abort();
      loadingMoreRef.current = false;
      refreshingRef.current = refresh;
      const abort = new AbortController();
      controller.current = abort;
      const onLoaded = onFirstPageRequestRef.current?.();
      setState((prev) => ({
        ...prev,
        loading: prev.datedItems.length === 0,
        refreshing: refresh || prev.datedItems.length > 0,
        loadingMore: false,
        error: "",
        loadMoreError: "",
      }));

      // Run the album's live pinned query independently so page 1 never blocks on it.
      if (author) loadPinned(gen, refresh);

      try {
        const page = await connection.session.client.moments(
          account,
          {
            ...(author ? { author } : {}),
            ...(refresh ? { refresh: true } : {}),
          },
          abort.signal,
        );
        if (gen !== generation.current || abort.signal.aborted) return false;
        const freshById = new Map(page.items.map((post) => [post.id, post]));
        setState((prev) => {
          const merged =
            refresh && prev.datedItems.length > 0
              ? mergeRefreshedPage(prev.datedItems, page.items, (post) => post.id, prev.next, page.next)
              : { items: page.items, next: page.next };
          // Decide each post by the newest answer about it: page 1 is the newest answer for posts it contains
          // (dropping a post whose fresh copy says pinned: false, adding fresh pinned: true), while keeping
          // older pinned posts that page 1 does not contain.
          const nextPinned: Moment[] = [];
          if (author) {
            const seenPinned = new Set<string>();
            for (const post of prev.pinnedItems) {
              const fresh = freshById.get(post.id);
              if (fresh) {
                if (fresh.pinned) {
                  seenPinned.add(fresh.id);
                  nextPinned.push(fresh);
                }
              } else {
                seenPinned.add(post.id);
                nextPinned.push(post);
              }
            }
            for (const fresh of page.items) {
              if (fresh.pinned && !seenPinned.has(fresh.id)) {
                seenPinned.add(fresh.id);
                nextPinned.push(fresh);
              }
            }
          }
          return {
            ...prev,
            datedItems: merged.items,
            pinnedItems: nextPinned,
            next: merged.next,
            notice: page.notice,
            loading: false,
            refreshing: false,
            loadingMore: false,
            error: "",
            loadMoreError: "",
          };
        });
        onLoaded?.(page.items);
        return true;
      } catch (error) {
        if (gen !== generation.current || abort.signal.aborted) return false;
        setState((prev) => ({
          ...prev,
          loading: false,
          refreshing: false,
          error: momentErrorMessage(error),
        }));
        return false;
      } finally {
        if (gen === generation.current) refreshingRef.current = false;
      }
    },
    [connection, account, author, loadPinned],
  );

  useEffect(() => {
    setState(EMPTY_LIST);
    void loadFirst(false);
    return () => {
      generation.current += 1;
      pinnedGeneration.current += 1;
      pinnedInFlightRef.current = null;
      controller.current?.abort();
      pinnedController.current?.abort();
      moreController.current?.abort();
      refreshingRef.current = false;
      loadingMoreRef.current = false;
    };
  }, [loadFirst]);

  const loadMore = useCallback(async () => {
    if (!state.next || state.loadingMore || state.loading || loadingMoreRef.current) return;
    const gen = generation.current;
    const cursor = state.next;
    loadingMoreRef.current = true;
    moreController.current?.abort();
    const abort = new AbortController();
    moreController.current = abort;
    setState((prev) => ({ ...prev, loadingMore: true, loadMoreError: "" }));
    try {
      const page = await connection.session.client.moments(
        account,
        {
          ...(author ? { author } : {}),
          before: cursor,
        },
        abort.signal,
      );
      if (gen !== generation.current || abort.signal.aborted) return;
      setState((prev) => ({
        ...prev,
        datedItems: mergePosts(prev.datedItems, page.items),
        next: nextCursorGuard(cursor, page.next),
        notice: page.notice ?? prev.notice,
        loadingMore: false,
        loadMoreError: "",
      }));
    } catch (error) {
      if (gen !== generation.current || abort.signal.aborted) return;
      setState((prev) => ({
        ...prev,
        loadingMore: false,
        loadMoreError: momentErrorMessage(error),
      }));
    } finally {
      if (gen === generation.current) loadingMoreRef.current = false;
    }
  }, [connection, account, author, state.next, state.loadingMore, state.loading]);

  const updatePost = useCallback(
    (updated: Moment) => {
      const wasPinnedInRef = pinnedIdsRef.current.has(updated.id);
      const pinChanged = Boolean(author) && wasPinnedInRef !== Boolean(updated.pinned);
      if (pinChanged) {
        if (updated.pinned) pinnedIdsRef.current.add(updated.id);
        else pinnedIdsRef.current.delete(updated.id);
      }
      setState((prev) => {
        const hadInDated = prev.datedItems.some((item) => item.id === updated.id);
        const wasPinned = prev.pinnedItems.some((item) => item.id === updated.id);
        let datedItems = hadInDated ? prev.datedItems.map((item) => (item.id === updated.id ? updated : item)) : prev.datedItems;
        // If an older pinned-only post is unpinned after all pages have been loaded, place it back chronologically.
        if (author && !hadInDated && !updated.pinned && !prev.next) {
          datedItems = [...datedItems, updated].sort(compareMomentsNewestFirst);
        }
        let pinnedItems = prev.pinnedItems;
        if (author) {
          if (updated.pinned) {
            pinnedItems = wasPinned ? prev.pinnedItems.map((item) => (item.id === updated.id ? updated : item)) : [...prev.pinnedItems, updated];
          } else if (wasPinned) {
            pinnedItems = prev.pinnedItems.filter((item) => item.id !== updated.id);
          }
        }
        return {
          ...prev,
          datedItems,
          pinnedItems,
        };
      });
      // If a pin/unpin aborted an unfinished ?pinned=true read, restart it now that the local change settled
      // so older pinned posts beyond page 1 are still discovered.
      if (pinChanged && pinnedInFlightRef.current) {
        loadPinned(generation.current, pinnedInFlightRef.current.refresh);
      }
    },
    [author, loadPinned],
  );

  const removePost = useCallback(
    (postId: string) => {
      connection.momentMedia.evictPost(account, postId);
      pinnedIdsRef.current.delete(postId);
      setState((prev) => ({
        ...prev,
        datedItems: prev.datedItems.filter((item) => item.id !== postId),
        pinnedItems: prev.pinnedItems.filter((item) => item.id !== postId),
      }));
      if (author && pinnedInFlightRef.current) {
        loadPinned(generation.current, pinnedInFlightRef.current.refresh);
      }
    },
    [connection, account, author, loadPinned],
  );

  const refreshPost = useCallback(
    async (postId: string) => {
      const gen = generation.current;
      try {
        const updated = await connection.session.client.moment(account, postId);
        if (gen !== generation.current) return;
        if (updated.deleted) {
          removePost(postId);
          return;
        }
        updatePost(updated);
      } catch (error) {
        if (gen !== generation.current) return;
        if (isMomentNotFoundError(error)) {
          removePost(postId);
        }
      }
    },
    [connection, account, updatePost, removePost],
  );

  // Live updates from Moments SSE events and stream catch-up gaps.
  useEffect(() => {
    const stopEvent = connection.session.onEvent((event, eventAccount) => {
      if (eventAccount !== account) return;
      if (isEventKind(event, "moment_notice.committed") || isEventKind(event, "moment_notice.removed")) {
        const postId = event.data.momentId;
        if (itemsRef.current.some((item) => item.id === postId)) {
          void refreshPost(postId);
        }
      }
    });
    const stopGap = connection.session.onEventGap((gapAccount) => {
      if (gapAccount === account) void loadFirst(true);
    });
    return () => {
      stopEvent();
      stopGap();
    };
  }, [connection, account, refreshPost, loadFirst]);

  const refresh = useCallback(() => loadFirst(true), [loadFirst]);

  return {
    items: display.items,
    pinned: display.pinned,
    unpinned: display.unpinned,
    next: state.next,
    notice: state.notice,
    loading: state.loading,
    refreshing: state.refreshing,
    loadingMore: state.loadingMore,
    error: state.error,
    loadMoreError: state.loadMoreError,
    refresh,
    loadMore,
    updatePost,
    removePost,
    refreshPost,
  };
}

/**
 * Keeps the reader's scroll position steady when an album's asynchronous Pinned section
 * inserts or changes above the dated posts while scrolled down. Uses visual top delta so
 * it never double-adjusts when browser CSS overflow-anchor has already compensated.
 */
export function useAlbumScrollAnchor({
  getScrollContainer,
  anchorRef,
  pinnedKey,
  resetKey,
}: {
  getScrollContainer: () => HTMLElement | null;
  anchorRef: RefObject<HTMLElement | null>;
  pinnedKey: string;
  resetKey: string;
}) {
  const prevStateRef = useRef<{
    resetKey: string;
    pinnedKey: string;
    anchorContentTop: number;
    scrollTop: number;
  } | null>(null);

  useEffect(() => {
    const scrollEl = getScrollContainer();
    if (!scrollEl) return;
    const onScroll = () => {
      if (prevStateRef.current) {
        prevStateRef.current.scrollTop = scrollEl.scrollTop;
      }
    };
    scrollEl.addEventListener("scroll", onScroll, { passive: true });
    return () => scrollEl.removeEventListener("scroll", onScroll);
  }, [getScrollContainer]);

  useLayoutEffect(() => {
    const scrollEl = getScrollContainer();
    const anchorEl = anchorRef.current;
    if (!scrollEl || !anchorEl || typeof scrollEl.getBoundingClientRect !== "function" || typeof anchorEl.getBoundingClientRect !== "function") {
      prevStateRef.current = null;
      return;
    }
    const visualTop = anchorEl.getBoundingClientRect().top - scrollEl.getBoundingClientRect().top;
    const prev = prevStateRef.current;
    if (prev && prev.resetKey === resetKey && prev.pinnedKey !== pinnedKey && prev.scrollTop > 0) {
      const prevVisualTop = prev.anchorContentTop - prev.scrollTop;
      const shift = visualTop - prevVisualTop;
      if (Math.abs(shift) > 0.5) {
        scrollEl.scrollTop = Math.max(0, scrollEl.scrollTop + shift);
      }
    }
    const settledVisualTop = anchorEl.getBoundingClientRect().top - scrollEl.getBoundingClientRect().top;
    prevStateRef.current = {
      resetKey,
      pinnedKey,
      anchorContentTop: settledVisualTop + scrollEl.scrollTop,
      scrollTop: scrollEl.scrollTop,
    };
  });
}

export type MomentDetailState = {
  post: Moment | null;
  loading: boolean;
  refreshing: boolean;
  deleted: boolean;
  error: string;
};

/** Loads one Moments post by ID and refreshes it live on `moment_notice.*` SSE events. */
export function useMomentDetail(connection: Connection, account: string, postId: string) {
  const [state, setState] = useState<MomentDetailState>({
    post: null,
    loading: true,
    refreshing: false,
    deleted: false,
    error: "",
  });
  const generation = useRef(0);
  const controller = useRef<AbortController | null>(null);

  const load = useCallback(
    async (refresh: boolean, silent = false) => {
      const gen = ++generation.current;
      controller.current?.abort();
      const abort = new AbortController();
      controller.current = abort;
      if (!silent) {
        setState((prev) => ({
          ...prev,
          loading: !prev.post && !refresh,
          refreshing: refresh || Boolean(prev.post),
          error: "",
        }));
      }
      try {
        const post = await connection.session.client.moment(account, postId, {
          ...(refresh ? { refresh: true } : {}),
          signal: abort.signal,
        });
        if (gen !== generation.current || abort.signal.aborted) return;
        if (post.deleted) {
          connection.momentMedia.evictPost(account, postId);
          setState({ post: null, loading: false, refreshing: false, deleted: true, error: "" });
          return;
        }
        setState({ post, loading: false, refreshing: false, deleted: false, error: "" });
      } catch (error) {
        if (gen !== generation.current || abort.signal.aborted) return;
        if (isMomentNotFoundError(error)) {
          connection.momentMedia.evictPost(account, postId);
          setState({ post: null, loading: false, refreshing: false, deleted: true, error: "" });
          return;
        }
        setState((prev) => ({
          ...prev,
          loading: false,
          refreshing: false,
          error: momentErrorMessage(error),
        }));
      }
    },
    [connection, account, postId],
  );

  useEffect(() => {
    setState({ post: null, loading: true, refreshing: false, deleted: false, error: "" });
    void load(false);
    return () => {
      generation.current += 1;
      controller.current?.abort();
    };
  }, [load]);

  useEffect(() => {
    const stopEvent = connection.session.onEvent((event, eventAccount) => {
      if (eventAccount !== account) return;
      if ((isEventKind(event, "moment_notice.committed") || isEventKind(event, "moment_notice.removed")) && event.data.momentId === postId) {
        void load(false, true);
      }
    });
    const stopGap = connection.session.onEventGap((gapAccount) => {
      if (gapAccount === account) void load(true, true);
    });
    return () => {
      stopEvent();
      stopGap();
    };
  }, [connection, account, postId, load]);

  const setPost = useCallback((updated: Moment) => {
    setState((prev) => ({ ...prev, post: updated, deleted: updated.deleted, error: "" }));
  }, []);

  const markDeleted = useCallback(() => {
    connection.momentMedia.evictPost(account, postId);
    setState({ post: null, loading: false, refreshing: false, deleted: true, error: "" });
  }, [connection, account, postId]);

  return {
    ...state,
    refresh: () => void load(true),
    reloadSilent: () => void load(false, true),
    setPost,
    markDeleted,
  };
}
