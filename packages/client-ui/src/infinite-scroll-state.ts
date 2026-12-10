/**
 * Pure pagination-trigger guards for `useInfiniteScroll` and paged list stores.
 * Kept free of JSX/DOM so unit tests run directly under Node.
 */

export type InfiniteScrollTriggerInput = {
  hasMore: boolean;
  cursor: string | null;
  loading: boolean;
  error: string | null | undefined;
  intersecting: boolean;
  inFlight: boolean;
  lastAutoCursor: string | null;
};

/**
 * Return true only when the sentinel is intersecting and it is safe to auto-fetch
 * the next page: `hasMore`, a non-empty cursor, nothing in flight, no inline error
 * awaiting manual retry, and this cursor hasn't already been auto-requested.
 */
export function shouldTriggerInfiniteLoad(input: InfiniteScrollTriggerInput): boolean {
  if (!input.hasMore || !input.cursor) return false;
  if (input.loading || input.inFlight) return false;
  if (input.error) return false;
  if (!input.intersecting) return false;
  if (input.lastAutoCursor === input.cursor) return false;
  return true;
}

/**
 * Guard against a server returning the exact same pagination cursor again,
 * which would otherwise cause an infinite fetch loop.
 */
export function nextCursorGuard(currentCursor: string | null, incomingNext: string | null | undefined): string | null {
  if (!incomingNext) return null;
  if (currentCursor && incomingNext === currentCursor) return null;
  return incomingNext;
}
