import { AlertCircle, RotateCw } from "lucide-react";
import { useCallback, useEffect, useRef } from "react";
import { t } from "./i18n.ts";
import { shouldTriggerInfiniteLoad } from "./infinite-scroll-state.ts";
import { Spinner } from "./primitives/spinner.tsx";
import "./infinite-scroll.css";

const DEFAULT_ROOT_MARGIN = "0px 0px 320px 0px";

function findScrollContainer(element: HTMLElement): Element | null {
  let current = element.parentElement;
  while (current) {
    const style = window.getComputedStyle(current);
    const overflowY = style.overflowY;
    if (overflowY === "auto" || overflowY === "scroll" || overflowY === "overlay") {
      return current;
    }
    current = current.parentElement;
  }
  return null;
}

export type UseInfiniteScrollOptions = {
  hasMore: boolean;
  cursor: string | null;
  loading: boolean;
  error?: string | null;
  onLoadMore: () => void | Promise<void>;
  rootMargin?: string;
};

/**
 * Shared IntersectionObserver hook for paged lists.
 * Triggers `onLoadMore` once per cursor as the sentinel nears the bottom of its
 * scrollable container, keeps at most one request in flight, stops when there is
 * no next cursor, and pauses auto-fetching on error until `triggerRetry()` is called.
 */
export function useInfiniteScroll({ hasMore, cursor, loading, error = null, onLoadMore, rootMargin = DEFAULT_ROOT_MARGIN }: UseInfiniteScrollOptions) {
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const intersectingRef = useRef(false);
  const inFlightRef = useRef(false);
  const lastAutoCursorRef = useRef<string | null>(null);
  const stateRef = useRef({ hasMore, cursor, loading, error });
  stateRef.current = { hasMore, cursor, loading, error };
  const onLoadMoreRef = useRef(onLoadMore);
  onLoadMoreRef.current = onLoadMore;

  const maybeLoadRef = useRef<() => void>(() => {});

  const startLoad = useCallback((expectedCursor: string) => {
    inFlightRef.current = true;
    lastAutoCursorRef.current = expectedCursor;
    void Promise.resolve(onLoadMoreRef.current()).finally(() => {
      inFlightRef.current = false;
      queueMicrotask(() => maybeLoadRef.current());
    });
  }, []);

  const maybeLoad = useCallback(() => {
    const current = stateRef.current;
    if (
      shouldTriggerInfiniteLoad({
        hasMore: current.hasMore,
        cursor: current.cursor,
        loading: current.loading,
        error: current.error,
        intersecting: intersectingRef.current,
        inFlight: inFlightRef.current,
        lastAutoCursor: lastAutoCursorRef.current,
      }) &&
      current.cursor
    ) {
      startLoad(current.cursor);
    }
  }, [startLoad]);
  maybeLoadRef.current = maybeLoad;

  // Reset cursor memory when pagination resets (e.g. account/filter switch or refresh).
  useEffect(() => {
    if (!hasMore || !cursor) {
      lastAutoCursorRef.current = null;
    }
  }, [hasMore, cursor]);

  // Attach IntersectionObserver to the nearest scroll container (or viewport).
  useEffect(() => {
    const target = sentinelRef.current;
    if (!target || !hasMore || typeof IntersectionObserver === "undefined") {
      intersectingRef.current = false;
      return;
    }
    const root = findScrollContainer(target);
    const observer = new IntersectionObserver(
      (entries) => {
        const isIntersecting = entries.some((entry) => entry.isIntersecting);
        intersectingRef.current = isIntersecting;
        if (isIntersecting) maybeLoad();
      },
      { root, rootMargin },
    );
    observer.observe(target);
    return () => {
      observer.disconnect();
      intersectingRef.current = false;
    };
  }, [hasMore, rootMargin, maybeLoad]);

  // If the sentinel is still in view after a page finishes and a fresh cursor exists, load the next page.
  useEffect(() => {
    if (!loading && !error && hasMore && cursor && intersectingRef.current) {
      maybeLoad();
    }
  }, [loading, error, hasMore, cursor, maybeLoad]);

  const triggerRetry = useCallback(() => {
    const current = stateRef.current;
    if (!current.hasMore || !current.cursor || current.loading || inFlightRef.current) return;
    lastAutoCursorRef.current = null;
    startLoad(current.cursor);
  }, [startLoad]);

  return { sentinelRef, triggerRetry };
}

export type InfiniteScrollSentinelProps = {
  hasMore: boolean;
  cursor: string | null;
  loading: boolean;
  error?: string | null;
  onLoadMore: () => void | Promise<void>;
  loadingLabel?: string;
  retryLabel?: string;
  compact?: boolean;
  className?: string;
};

/**
 * Shared bottom sentinel for infinite-scroll paged lists:
 * invisible 1px trigger while idle, compact spinner row while loading,
 * inline error + Retry on failure, and renders nothing once no cursor remains.
 */
export function InfiniteScrollSentinel({
  hasMore,
  cursor,
  loading,
  error = null,
  onLoadMore,
  loadingLabel,
  retryLabel,
  compact = false,
  className = "",
}: InfiniteScrollSentinelProps) {
  const { sentinelRef, triggerRetry } = useInfiniteScroll({
    hasMore,
    cursor,
    loading,
    error,
    onLoadMore,
  });

  if (!hasMore && !loading && !error) return null;

  return (
    <div ref={sentinelRef} className={`infinite-scroll-sentinel${className ? ` ${className}` : ""}`}>
      {loading ? (
        <div className={`infinite-scroll-row is-loading${compact ? " is-compact" : ""}`} role="status" aria-label={loadingLabel || t("moments.loadingOlder")}>
          <Spinner size={compact ? "xs" : "sm"} className="infinite-scroll-spinner" />
        </div>
      ) : error ? (
        <div className={`infinite-scroll-row is-error${compact ? " is-compact" : ""}`} role="alert">
          <AlertCircle size={compact ? 13 : 14} aria-hidden="true" />
          <span className="infinite-scroll-error-text">{error}</span>
          <button type="button" className="infinite-scroll-retry" onClick={triggerRetry}>
            <RotateCw size={12} strokeWidth={1.8} aria-hidden="true" />
            <span>{retryLabel || t("media.retry")}</span>
          </button>
        </div>
      ) : null}
    </div>
  );
}
