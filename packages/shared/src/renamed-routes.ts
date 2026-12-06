// Paths of renamed daemon routes. A hub from before the rename serves `media-jobs` and
// `account-operations` only at their older `jobs` and `operations` paths. The client asks again at
// the older path when the hub answers the new one as an unknown route, and keeps using the older paths.

/** Renamed route segments and the names a hub from before the rename uses. */
const OLDER_SEGMENTS: Record<string, string> = { "media-jobs": "jobs", "account-operations": "operations" };

/** The older path of a request to a renamed route, or null for any other path. */
export function olderPath(path: string): string | null {
  const match = /^(v1\/accounts\/[^/]+\/)(media-jobs|account-operations)(\/.*)$/.exec(path);
  return match ? `${match[1]}${OLDER_SEGMENTS[match[2]]}${match[3]}` : null;
}
