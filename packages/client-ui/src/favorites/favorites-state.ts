import type { Favorite, FavoriteSummary, FavoriteType, FavoriteUsage, NativeWeChatClient } from "@agent-wechat/shared";

export const FAVORITES_PAGE_LIMIT = 50;
export const MAX_REFRESH_PAGES = 10;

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
