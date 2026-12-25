import { isEventKind, type Moment } from "@agent-wechat/shared";
import { useCallback, useEffect, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { nextCursorGuard } from "../infinite-scroll-state.ts";
import { mergeRefreshedPage } from "../pull-to-refresh-state.ts";
import { isMomentNotFoundError, momentErrorMessage } from "./moment-errors.ts";
import { orderAlbumMoments } from "./moment-helpers.ts";

export type MomentsListState = {
  items: Moment[];
  next: string | null;
  notice: string | null;
  loading: boolean;
  refreshing: boolean;
  loadingMore: boolean;
  error: string;
  loadMoreError: string;
};

const EMPTY_LIST: MomentsListState = {
  items: [],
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
 */
export function useMomentsList(connection: Connection, account: string, author?: string, options?: MomentsListOptions) {
  const [state, setState] = useState<MomentsListState>(EMPTY_LIST);
  const generation = useRef(0);
  const controller = useRef<AbortController | null>(null);
  const moreController = useRef<AbortController | null>(null);
  const refreshingRef = useRef(false);
  const loadingMoreRef = useRef(false);
  const itemsRef = useRef<Moment[]>([]);
  itemsRef.current = state.items;
  const onFirstPageRequestRef = useRef(options?.onFirstPageRequest);
  onFirstPageRequestRef.current = options?.onFirstPageRequest;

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
        loading: prev.items.length === 0,
        refreshing: refresh || prev.items.length > 0,
        loadingMore: false,
        error: "",
        loadMoreError: "",
      }));
      try {
        const [page, pinnedPage] = await Promise.all([
          connection.session.client.moments(
            account,
            {
              ...(author ? { author } : {}),
              ...(refresh ? { refresh: true } : {}),
            },
            abort.signal,
          ),
          author
            ? connection.session.client
                .moments(
                  account,
                  {
                    author,
                    pinned: true,
                    ...(refresh ? { refresh: true } : {}),
                  },
                  abort.signal,
                )
                .catch(() => null)
            : Promise.resolve(null),
        ]);
        if (gen !== generation.current || abort.signal.aborted) return false;
        setState((prev) => {
          const merged =
            refresh && prev.items.length > 0
              ? mergeRefreshedPage(prev.items, page.items, (post) => post.id, prev.next, page.next)
              : { items: page.items, next: page.next };
          const authoritativePinned = pinnedPage && !pinnedPage.next ? new Set(pinnedPage.items.map((post) => post.id)) : undefined;
          const orderedItems = author ? orderAlbumMoments(merged.items, pinnedPage?.items ?? [], authoritativePinned) : merged.items;
          return {
            items: orderedItems,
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
    [connection, account, author],
  );

  useEffect(() => {
    setState(EMPTY_LIST);
    void loadFirst(false);
    return () => {
      generation.current += 1;
      controller.current?.abort();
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
      setState((prev) => {
        const merged = mergePosts(prev.items, page.items);
        return {
          ...prev,
          items: author ? orderAlbumMoments(merged) : merged,
          next: nextCursorGuard(cursor, page.next),
          notice: page.notice ?? prev.notice,
          loadingMore: false,
          loadMoreError: "",
        };
      });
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
      setState((prev) => {
        const next = prev.items.map((item) => (item.id === updated.id ? updated : item));
        return {
          ...prev,
          items: author ? orderAlbumMoments(next) : next,
        };
      });
    },
    [author],
  );

  const removePost = useCallback(
    (postId: string) => {
      connection.momentMedia.evictPost(account, postId);
      setState((prev) => ({
        ...prev,
        items: prev.items.filter((item) => item.id !== postId),
      }));
    },
    [connection, account],
  );

  const refreshPost = useCallback(
    async (postId: string) => {
      const gen = generation.current;
      try {
        const updated = await connection.session.client.moment(account, postId);
        if (gen !== generation.current) return;
        if (updated.deleted) {
          connection.momentMedia.evictPost(account, postId);
          setState((prev) => ({ ...prev, items: prev.items.filter((item) => item.id !== postId) }));
          return;
        }
        updatePost(updated);
      } catch (error) {
        if (gen !== generation.current) return;
        if (isMomentNotFoundError(error)) {
          connection.momentMedia.evictPost(account, postId);
          setState((prev) => ({ ...prev, items: prev.items.filter((item) => item.id !== postId) }));
        }
      }
    },
    [connection, account, updatePost],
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
    ...state,
    refresh,
    loadMore,
    updatePost,
    removePost,
    refreshPost,
  };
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
