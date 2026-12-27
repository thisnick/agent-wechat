import type { Moment, MomentComment, MomentLike, MomentLocation, NativeContact } from "@agent-wechat/shared";
import { formatLocale, t } from "../i18n.ts";
import { sharedLinkTarget } from "../shared-link-target.ts";
import type { Account } from "../session.ts";

/** Maximum length before feed copy collapses behind "Show more". */
export const MOMENT_COPY_COLLAPSE_CHARS = 280;
export const MOMENT_COPY_COLLAPSE_LINES = 5;

export type CollageLayout = "single" | "two" | "three" | "four" | "more";

/**
 * Convert a generated `bigint` Unix-seconds field (which arrives as a JS number
 * from JSON.parse) safely to milliseconds.
 */
export function momentUnixSeconds(value: bigint | number | string | null | undefined): number {
  if (typeof value === "number") return Number.isFinite(value) ? value : 0;
  if (typeof value === "bigint") return Number(value);
  if (typeof value === "string" && /^\d+$/.test(value)) return Number(value);
  return 0;
}

/** Resolve a Moments author, liker, or commenter display name from saved contacts first. */
export function resolveMomentAuthor(username: string, fallbackName: string | null | undefined, contacts: readonly NativeContact[], account?: Account): string {
  const contact = contacts.find((item) => item.id === username || item.username === username);
  if (contact?.displayName?.trim()) return contact.displayName.trim();
  if (account?.ownUsername && username === account.ownUsername) {
    if (fallbackName?.trim() && fallbackName.trim() !== username) return fallbackName.trim();
    if (account.alias?.trim()) return account.alias.trim();
  }
  if (fallbackName?.trim()) return fallbackName.trim();
  return username;
}

/** Everyone a post names: its author, who liked it, and who commented or was replied to. */
export function momentPeople(post: Pick<Moment, "author" | "likes" | "comments">): string[] {
  const commenters = post.comments.flatMap((comment) => [comment.user, comment.replyTo?.user]);
  return [...new Set([post.author, ...post.likes.map((like) => like.user), ...commenters])].filter((user): user is string => !!user);
}

/** Name the person a comment replies to, whose own comment on the post also carries it. */
export function resolveReplyTarget(user: string, comments: readonly MomentComment[], contacts: readonly NativeContact[], account?: Account): string {
  return resolveMomentAuthor(user, comments.find((comment) => comment.user === user)?.name, contacts, account);
}

/** Format a Moments Unix timestamp as a concise relative string for feed cards and comments. */
export function formatMomentTime(unixSeconds: bigint | number, nowMs: number = Date.now()): string {
  const seconds = momentUnixSeconds(unixSeconds);
  if (seconds <= 0) return "";
  const ms = seconds * 1000;
  const diffSeconds = Math.floor((nowMs - ms) / 1000);
  if (diffSeconds < 60 && diffSeconds >= -60) return t("moments.timeJustNow");
  if (diffSeconds >= 60 && diffSeconds < 3600) {
    return t("moments.timeMinutesAgo", { count: Math.floor(diffSeconds / 60) });
  }
  if (diffSeconds >= 3600 && diffSeconds < 86_400) {
    const nowDate = new Date(nowMs);
    const postDate = new Date(ms);
    if (nowDate.toDateString() === postDate.toDateString()) {
      return t("moments.timeHoursAgo", { count: Math.floor(diffSeconds / 3600) });
    }
  }
  const nowDate = new Date(nowMs);
  const postDate = new Date(ms);
  const yesterday = new Date(nowDate);
  yesterday.setDate(nowDate.getDate() - 1);
  if (postDate.toDateString() === yesterday.toDateString()) return t("moments.timeYesterday");
  const sameYear = postDate.getFullYear() === nowDate.getFullYear();
  return postDate.toLocaleDateString(formatLocale(), sameYear ? { month: "short", day: "numeric" } : { year: "numeric", month: "short", day: "numeric" });
}

/** Format a fuller timestamp for Post Detail headers (`Today 17:42` or `Nov 14, 17:42`). */
export function formatMomentDetailTime(unixSeconds: bigint | number, nowMs: number = Date.now()): string {
  const seconds = momentUnixSeconds(unixSeconds);
  if (seconds <= 0) return "";
  const postDate = new Date(seconds * 1000);
  const nowDate = new Date(nowMs);
  const time = postDate.toLocaleTimeString(formatLocale(), { hour: "2-digit", minute: "2-digit", hour12: false });
  if (postDate.toDateString() === nowDate.toDateString()) {
    return t("moments.timeTodayAt", { time });
  }
  const yesterday = new Date(nowDate);
  yesterday.setDate(nowDate.getDate() - 1);
  if (postDate.toDateString() === yesterday.toDateString()) {
    return t("moments.timeYesterdayAt", { time });
  }
  const sameYear = postDate.getFullYear() === nowDate.getFullYear();
  const date = postDate.toLocaleDateString(formatLocale(), sameYear ? { month: "short", day: "numeric" } : { year: "numeric", month: "short", day: "numeric" });
  return `${date} ${time}`;
}

/** Format the most concise place label for a Moments post location. */
export function formatMomentLocation(location: MomentLocation | null): string {
  if (!location) return "";
  const name = location.name?.trim();
  const city = location.city?.trim();
  if (name) return name;
  if (city) return city;
  return location.address?.trim() ?? "";
}

/** Format video duration seconds as `m:ss` (e.g., `0:21`, `1:36`). */
export function formatMomentDuration(seconds: number | null | undefined): string {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds <= 0) return "";
  const whole = Math.round(seconds);
  const mins = Math.floor(whole / 60);
  const secs = whole % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

/** Whether post text is long enough to collapse behind "Show more" in the feed. */
export function shouldCollapseCopy(text: string): boolean {
  if (text.length > MOMENT_COPY_COLLAPSE_CHARS) return true;
  return text.split("\n").length > MOMENT_COPY_COLLAPSE_LINES;
}

/** Choose the responsive photo collage layout for 1–9 photos. */
export function photoCollageLayout(count: number): CollageLayout {
  if (count <= 1) return "single";
  if (count === 2) return "two";
  if (count === 3) return "three";
  if (count === 4) return "four";
  return "more";
}

/** Summarize likes cleanly (`Mei Chen, Daniel Park, and 12 others`). */
export function formatLikesSummary(likes: readonly MomentLike[], contacts: readonly NativeContact[], account?: Account): string {
  if (likes.length === 0) return "";
  const names = likes.map((like) => resolveMomentAuthor(like.user, like.name, contacts, account));
  if (names.length === 1) return names[0];
  if (names.length === 2) return t("moments.likesTwo", { first: names[0], second: names[1] });
  if (names.length === 3) return t("moments.likesThree", { first: names[0], second: names[1], third: names[2] });
  return t("moments.likesMany", { first: names[0], second: names[1], count: names.length - 2 });
}

/** Parse a safe `http:` or `https:` share target (returns `null` for unsafe or missing URLs). */
export function safeMomentShareTarget(url: string | null | undefined): { href: string; host: string } | null {
  return sharedLinkTarget(url ?? null);
}

/** Compare two Moments posts newest-first by `createdAt` and descending numeric ID. */
export function compareMomentsNewestFirst(a: Pick<Moment, "id" | "createdAt">, b: Pick<Moment, "id" | "createdAt">): number {
  const timeDiff = momentUnixSeconds(b.createdAt) - momentUnixSeconds(a.createdAt);
  if (timeDiff !== 0) return timeDiff;
  if (/^\d+$/.test(a.id) && /^\d+$/.test(b.id)) {
    const aBig = BigInt(a.id);
    const bBig = BigInt(b.id);
    return bBig > aBig ? 1 : bBig < aBig ? -1 : 0;
  }
  return b.id.localeCompare(a.id);
}

/**
 * Combine an album's chronological `datedItems` and separate `pinnedItems` strictly for display.
 *
 * `datedItems` remains in chronological pagination order inside `useMomentsList` so refresh merges
 * never mistake an older pinned post for a deleted page-1 post. When `pinnedAuthoritative` is true
 * (a complete `?pinned=true` response with no next cursor), stale `pinned: true` flags on dated
 * posts absent from `pinnedItems` are cleared so posts unpinned on the phone return to their month.
 */
export function combineAlbumMoments(
  datedItems: readonly Moment[],
  pinnedItems: readonly Moment[],
  pinnedAuthoritative: boolean,
): { pinned: Moment[]; unpinned: Moment[]; items: Moment[] } {
  const pinnedById = new Map<string, Moment>();
  for (const post of pinnedItems) {
    pinnedById.set(post.id, post.pinned ? post : { ...post, pinned: true });
  }
  if (!pinnedAuthoritative) {
    for (const post of datedItems) {
      if (post.pinned && !pinnedById.has(post.id)) {
        pinnedById.set(post.id, post);
      }
    }
  }

  const pinned = [...pinnedById.values()].sort(compareMomentsNewestFirst);
  const unpinned: Moment[] = [];
  for (const post of datedItems) {
    if (pinnedById.has(post.id)) continue;
    unpinned.push(post.pinned ? { ...post, pinned: false } : post);
  }
  return { pinned, unpinned, items: [...pinned, ...unpinned] };
}

/** Group album posts by year and month for the My Album grid view. */
export function groupMomentsByMonth(posts: readonly Moment[]): Array<{ key: string; label: string; items: Moment[] }> {
  const groups: Array<{ key: string; label: string; items: Moment[] }> = [];
  const byKey = new Map<string, { key: string; label: string; items: Moment[] }>();
  for (const post of posts) {
    const seconds = momentUnixSeconds(post.createdAt);
    const date = seconds > 0 ? new Date(seconds * 1000) : null;
    const key = date ? `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}` : "unknown";
    let group = byKey.get(key);
    if (!group) {
      const label = date ? date.toLocaleDateString(formatLocale(), { year: "numeric", month: "long" }) : t("moments.albumUnknownDate");
      group = { key, label, items: [] };
      byKey.set(key, group);
      groups.push(group);
    }
    group.items.push(post);
  }
  return groups;
}
