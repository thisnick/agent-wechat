import type { Favorite, FavoriteSummary, FavoriteType, FavoriteUsage, NativeWeChatClient } from "@agent-wechat/shared";

export const FAVORITES_PAGE_LIMIT = 50;
export const MAX_REFRESH_PAGES = 10;
export const UNTITLED_FAVORITE_BATCH_SIZE = 6;

/**
 * Whether a favorite summary carries neither a `<title>` nor `<desc>` and needs a fast local
 * `GET /favorites/{id}` profile read to display its title and preview line.
 */
export function isUntitledCompleteFavorite(item: Pick<FavoriteSummary, "status" | "title" | "description">): boolean {
  return item.status === "complete" && !item.title?.trim() && !item.description?.trim();
}

/**
 * Loads local `GET /favorites/{id}` details for untitled complete favorites in bounded batches
 * of 6, skipping items already cached at the same `updatedAt` and stopping on abort or staleness.
 */
export async function fetchUntitledFavoriteDetails(
  client: Partial<Pick<NativeWeChatClient, "favorite">>,
  account: string,
  items: readonly FavoriteSummary[],
  options: {
    knownDetails?: Readonly<Record<number, Favorite>>;
    signal?: AbortSignal;
    isStale?: () => boolean;
    types?: ReadonlySet<FavoriteType>;
  } = {},
): Promise<Favorite[]> {
  const readDetail = client.favorite;
  if (typeof readDetail !== "function") return [];
  const { knownDetails, signal, isStale, types } = options;
  const pending = items.filter(
    (item) => isUntitledCompleteFavorite(item) && (!types || types.has(item.type)) && knownDetails?.[item.id]?.updatedAt !== item.updatedAt,
  );
  if (pending.length === 0) return [];
  const loaded: Favorite[] = [];
  for (let index = 0; index < pending.length; index += UNTITLED_FAVORITE_BATCH_SIZE) {
    if (signal?.aborted || isStale?.()) break;
    const batch = await Promise.all(
      pending.slice(index, index + UNTITLED_FAVORITE_BATCH_SIZE).map((item) => readDetail.call(client, account, item.id, signal).catch(() => null)),
    );
    for (const detail of batch) {
      if (detail) loaded.push(detail);
    }
  }
  if (signal?.aborted) {
    throw signal.reason ?? new DOMException("The operation was aborted.", "AbortError");
  }
  return isStale?.() ? [] : loaded;
}

/** Tracks the latest in-flight detail request token independently per favorite ID. */
export class DetailRequestTracker {
  private readonly latest = new Map<number, number>();
  private counter = 0;

  start(favoriteId: number): number {
    const token = ++this.counter;
    this.latest.set(favoriteId, token);
    return token;
  }

  isLatest(favoriteId: number, token: number): boolean {
    return this.latest.get(favoriteId) === token;
  }

  reset(): void {
    this.latest.clear();
    this.counter += 1;
  }
}

export type FavoritePagesResult = {
  items: FavoriteSummary[];
  nextCursor: string | null;
  usage: FavoriteUsage | null;
  pagesLoaded: number;
};

/**
 * Fetches `pages` consecutive Favorites list pages (1..MAX_REFRESH_PAGES),
 * preserving loaded items past page 1 across silent refreshes and stopping
 * immediately if `isStale()` becomes true.
 */
export async function fetchFavoritePages(
  client: Pick<NativeWeChatClient, "favorites">,
  account: string,
  options: {
    type?: FavoriteType;
    tag?: number;
    starred?: boolean;
    pages: number;
    limit?: number;
    isStale?: () => boolean;
  },
): Promise<FavoritePagesResult | null> {
  const targetPages = Math.max(1, Math.min(options.pages, MAX_REFRESH_PAGES));
  const limit = options.limit ?? FAVORITES_PAGE_LIMIT;
  const seen = new Set<number>();
  const items: FavoriteSummary[] = [];
  let cursor: string | undefined;
  let nextCursor: string | null = null;
  let usage: FavoriteUsage | null = null;
  let pagesLoaded = 0;

  for (let pageIndex = 0; pageIndex < targetPages; pageIndex += 1) {
    const page = await client.favorites(account, {
      type: options.type,
      tag: options.tag,
      starred: options.starred,
      cursor,
      limit,
    });
    if (options.isStale?.()) return null;
    pagesLoaded += 1;
    if (page.usage) usage = page.usage;
    for (const item of page.items) {
      if (seen.has(item.id)) continue;
      seen.add(item.id);
      items.push(item);
    }
    nextCursor = page.nextCursor;
    if (!nextCursor) break;
    cursor = nextCursor;
  }

  return { items, nextCursor, usage, pagesLoaded };
}

/** Removes one favorite ID from the cached detail map without mutating the input. */
export function removeFavoriteDetail(detailsById: Record<number, Favorite>, favoriteId: number): Record<number, Favorite> {
  if (!(favoriteId in detailsById)) return detailsById;
  const next = { ...detailsById };
  delete next[favoriteId];
  return next;
}
