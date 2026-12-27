import {
  NativeApiError,
  type FavoriteSummary,
  type Moment,
  type NativeContactRequest,
  type NativeContactSearch,
  type OfficialAccount,
  type OfficialAccountArticleItem,
  type OfficialAccountSearchResult,
} from "@agent-wechat/shared";
import { isUnsupportedHubRoute } from "../readable-error.ts";

/** Scope pills shown in the OmniSearch bar (`all` pinned + 8 scrollable local scopes). */
export type OmniScope = "all" | "contacts" | "groups" | "messages" | "favorites" | "moments" | "officialAccounts" | "articles" | "otherPeople";

/** Ordered local scopes rendered inside the horizontal scroller beside pinned `all`. */
export const SCROLLABLE_OMNI_SCOPES: readonly Exclude<OmniScope, "all">[] = [
  "contacts",
  "groups",
  "messages",
  "favorites",
  "moments",
  "officialAccounts",
  "articles",
  "otherPeople",
];

/**
 * Deterministic fast-to-content section display order in `All` scope so fast
 * identity matches stay anchored at the top while slower content scans append below.
 */
export type LocalSectionKind = Exclude<OmniScope, "all">;

export const LOCAL_SECTION_ORDER: readonly LocalSectionKind[] = [
  "contacts",
  "groups",
  "officialAccounts",
  "otherPeople",
  "messages",
  "favorites",
  "moments",
  "articles",
];

/** Maximum hits shown per local section in `All` before collapsing behind `See all`. */
export const ALL_SCOPE_SECTION_CAP = 3;

/** Local HTTP search debounce while typing. */
export const LOCAL_SEARCH_DEBOUNCE_MS = 150;

/** Backing daemon query sources for progressive local search. */
export type LocalSearchSource = "contacts" | "groups" | "officialAccounts" | "non_contact" | "unknown" | "messages" | "favorites" | "moments" | "articles";

export const SECTION_SOURCES: Record<LocalSectionKind, readonly LocalSearchSource[]> = {
  contacts: ["contacts"],
  groups: ["groups"],
  officialAccounts: ["officialAccounts"],
  otherPeople: ["non_contact", "unknown"],
  messages: ["messages"],
  favorites: ["favorites"],
  moments: ["moments"],
  articles: ["articles"],
};

/** Earliest hub version that supports local search for each 4.x scope. */
export const LOCAL_SCOPE_MIN_HUB_VERSION: Partial<Record<LocalSectionKind, string>> = {
  officialAccounts: "4.17.0",
  articles: "4.17.0",
  favorites: "4.17.0",
  moments: "4.17.0",
};

export type SourcePageState = {
  nextCursor: string | null;
  loading: boolean;
  error: string;
  unsupported?: boolean;
  scanComplete?: boolean;
};

export type FavoritesCoverage = {
  synced: boolean;
  pendingDetailsCount: number;
};

export type MomentsCoverage = {
  savedCount: number;
  partial: boolean;
};

/** Saved Official Account article selected from OmniSearch for in-place reading. */
export type OmniArticleSelection = {
  accountId: string;
  accountName: string;
  messageId: string;
  item: OfficialAccountArticleItem;
};

/** One local search hit rendered in the upper local-results area. */
export type LocalHit = {
  id: string;
  name: string;
  subtitle?: string;
  kind: LocalSectionKind;
  source?: LocalSearchSource;
  createdAt?: string;
  thread?: string;
  request?: NativeContactRequest;
  favorite?: FavoriteSummary;
  moment?: Moment;
  officialAccount?: OfficialAccount;
  article?: OmniArticleSelection;
};

/** Normalize any route/button scope string into a valid [`OmniScope`]. */
export function normalizeOmniScope(value: string): OmniScope {
  switch (value) {
    case "contacts":
    case "groups":
    case "messages":
    case "favorites":
    case "moments":
    case "officialAccounts":
    case "articles":
    case "otherPeople":
      return value;
    default:
      return "all";
  }
}

/** Explicit WeChat server lookup target (CGI 106 Person vs Official Account). */
export type WechatLookupTarget = "person" | "official_account";

/** Maximum trimmed query length offered for exact-ID WeChat lookups. */
export const MAX_WECHAT_LOOKUP_CHARS = 64;

const DIRECT_OA_ID_RE = /^gh_/i;
const PHONE_LIKE_RE = /^\+?\d[\d-]{6,14}$/;
const OPENIM_SUFFIX = "@openim";

/**
 * Determine which explicit **On WeChat** lookup choices to offer for `rawQuery`
 * in `scope`. Multi-word prose, empty queries, oversized queries, and local-only
 * scopes return `[]` so exact-ID WeChat lookup never clutters local results.
 */
export function classifyWechatLookupTargets(rawQuery: string, scope: OmniScope): WechatLookupTarget[] {
  const trimmed = rawQuery.trim();
  if (!trimmed || trimmed.length > MAX_WECHAT_LOOKUP_CHARS || /\s/.test(trimmed)) {
    return [];
  }
  const isGh = DIRECT_OA_ID_RE.test(trimmed);
  const isWecom = trimmed.toLowerCase().endsWith(OPENIM_SUFFIX) && trimmed.length > OPENIM_SUFFIX.length;
  const isPhone = PHONE_LIKE_RE.test(trimmed);

  if (scope === "otherPeople") {
    return isGh ? [] : ["person"];
  }
  if (scope === "officialAccounts") {
    return isWecom || isPhone ? [] : ["official_account"];
  }
  if (scope !== "all") {
    return [];
  }
  if (isGh) return ["official_account"];
  if (isWecom || isPhone) return ["person"];
  return ["person", "official_account"];
}

export type WechatLookupPayload = { target: "person"; result: NativeContactSearch } | { target: "official_account"; result: OfficialAccountSearchResult };

export type WechatLookupEntryState =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "found"; payload: WechatLookupPayload }
  | { status: "not_found" }
  | { status: "unsupported" }
  | { status: "error"; message: string; cooldownUntilMs?: number };

export const WECHAT_HIT_CACHE_MAX_MS = 5 * 60_000;
export const WECHAT_MISS_CACHE_MS = 60_000;
export const WECHAT_REF_SAFETY_MARGIN_MS = 30_000;
export const WECHAT_MIN_LOOKUP_INTERVAL_MS = 1_500;
export const WECHAT_REJECTION_COOLDOWN_MS = 10_000;
export const WECHAT_CACHE_MAX_ENTRIES = 32;

type CacheRecord = { kind: "found"; payload: WechatLookupPayload; expiresAtMs: number } | { kind: "not_found"; expiresAtMs: number };

function cacheKey(account: string, target: WechatLookupTarget, query: string): string {
  return `${account}\0${target}\0${query.trim().toLowerCase()}`;
}

/**
 * Bounded in-memory session cache for explicit **On WeChat** lookups so
 * switching scopes or retyping the same ID reuses a still-valid `recipientRef`
 * or `targetRef` (or recent `not_found`) without repeating CGI 106.
 */
export class OmniWechatCache {
  private readonly entries = new Map<string, CacheRecord>();

  get(account: string, target: WechatLookupTarget, query: string, nowMs = Date.now()): CacheRecord | null {
    const key = cacheKey(account, target, query);
    const entry = this.entries.get(key);
    if (!entry) return null;
    if (nowMs >= entry.expiresAtMs) {
      this.entries.delete(key);
      return null;
    }
    return entry;
  }

  setFound(account: string, payload: WechatLookupPayload, nowMs = Date.now(), query: string): void {
    const serverExpiryMs = Number(payload.result.expiresAt) * 1000;
    const refExpiryMs = Number.isFinite(serverExpiryMs) && serverExpiryMs > 0 ? serverExpiryMs - WECHAT_REF_SAFETY_MARGIN_MS : nowMs + WECHAT_HIT_CACHE_MAX_MS;
    const expiresAtMs = Math.min(nowMs + WECHAT_HIT_CACHE_MAX_MS, refExpiryMs);
    if (expiresAtMs <= nowMs) return;
    this.insert(cacheKey(account, payload.target, query), { kind: "found", payload, expiresAtMs });
  }

  setNotFound(account: string, target: WechatLookupTarget, query: string, nowMs = Date.now()): void {
    this.insert(cacheKey(account, target, query), { kind: "not_found", expiresAtMs: nowMs + WECHAT_MISS_CACHE_MS });
  }

  clearAccount(account?: string): void {
    if (!account) {
      this.entries.clear();
      return;
    }
    const prefix = `${account}\0`;
    for (const key of this.entries.keys()) {
      if (key.startsWith(prefix)) this.entries.delete(key);
    }
  }

  clearAccountTarget(account: string, target: WechatLookupTarget): void {
    const prefix = `${account}\0${target}\0`;
    for (const key of this.entries.keys()) {
      if (key.startsWith(prefix)) this.entries.delete(key);
    }
  }

  private insert(key: string, record: CacheRecord): void {
    this.entries.delete(key);
    this.entries.set(key, record);
    while (this.entries.size > WECHAT_CACHE_MAX_ENTRIES) {
      const oldest = this.entries.keys().next().value;
      if (oldest === undefined) break;
      this.entries.delete(oldest);
    }
  }
}

/** True when an error from a WeChat lookup indicates no matching person or Official Account. */
export function isWechatNotFoundError(error: unknown): boolean {
  if (!(error instanceof NativeApiError) || isUnsupportedHubRoute(error)) return false;
  return error.status === 404 || error.code === "official_account_not_found" || error.code === "contact_not_found" || error.code === "not_found";
}

/** True when a WeChat lookup failure indicates a rejection or rate limit that deserves a short cooldown. */
export function isWechatRateLimitedError(error: unknown): boolean {
  if (!(error instanceof NativeApiError)) return false;
  return error.status === 429 || error.code === "official_account_upstream_rejected" || error.code === "rate_limited";
}
