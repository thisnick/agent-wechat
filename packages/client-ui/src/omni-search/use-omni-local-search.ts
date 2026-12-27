import { NativeApiError } from "@agent-wechat/shared";
import { useEffect, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { isStaleCursorError } from "../history-search.ts";
import { isUnsupportedHubRoute } from "../readable-error.ts";
import { readableError } from "../session.ts";
import { fetchLocalSourcePage } from "./omni-local-fetch.ts";
import {
  LOCAL_SCOPE_MIN_HUB_VERSION,
  LOCAL_SEARCH_DEBOUNCE_MS,
  SECTION_SOURCES,
  type FavoritesCoverage,
  type LocalHit,
  type LocalSearchSource,
  type MomentsCoverage,
  type OmniScope,
  type SourcePageState,
} from "./omni-search-types.ts";

function sourcesForRequest(scope: OmniScope, search: string): LocalSearchSource[] {
  if (scope === "all") {
    // Empty query shows fast local starters only; never calls unfiltered /favorites or /moments.
    if (!search) return ["contacts", "groups", "officialAccounts"];
    return ["contacts", "groups", "officialAccounts", "non_contact", "unknown", "messages", "favorites", "moments", "articles"];
  }
  if (!search) {
    // Only purely local endpoints may list items before typing.
    if (scope === "contacts" || scope === "groups" || scope === "officialAccounts" || scope === "articles") {
      return [...SECTION_SOURCES[scope]];
    }
    return [];
  }
  return [...SECTION_SOURCES[scope]];
}

function isUnsupportedLocalSearchSource(source: LocalSearchSource, error: unknown): boolean {
  if (!Object.hasOwn(LOCAL_SCOPE_MIN_HUB_VERSION, source)) return false;
  if (isUnsupportedHubRoute(error)) return true;
  // `GET /favorites` and `GET /moments` existed in 4.1.0–4.16.0 with `deny_unknown_fields`,
  // so those hubs reject `?search=` via Axum's plain-text 400 (`request_failed`) rather than a coded JSON error.
  return (source === "favorites" || source === "moments") && error instanceof NativeApiError && error.status === 400 && error.code === "request_failed";
}

function pageLimitFor(scope: OmniScope, source: LocalSearchSource): number {
  if (scope !== "all") return 20;
  if (source === "contacts" || source === "non_contact" || source === "unknown") return 6;
  return 4;
}

export type OmniLocalSearchState = {
  hits: LocalHit[];
  pages: Partial<Record<LocalSearchSource, SourcePageState>>;
  anyLoading: boolean;
  /** True while `hits` still contains rows from an earlier query/scope (dimmed, non-selectable). */
  stale: boolean;
  /** True until the active query/scope settles its first local result or finishes all sources. */
  pending: boolean;
  favoritesCoverage: FavoritesCoverage | null;
  momentsCoverage: MomentsCoverage | null;
  readMore: (source: LocalSearchSource) => void;
};

/**
 * Progressive strictly-local search across saved Contacts, Groups, Followed Official Accounts,
 * Other people, Messages, Favorites, Moments, and Saved Articles.
 *
 * Debounces typing at 150 ms without flashing empty states (keeping prior results marked
 * `stale` so the dialog can dim and disable them until fresh matches arrive), ignores
 * trailing whitespace changes, pauses cleanly during IME composition, aborts stale requests
 * immediately, and never calls unfiltered `/favorites` or `/moments`.
 */
export function useOmniLocalSearch({
  connection,
  account,
  query,
  scope,
  composing,
  connected = true,
}: {
  connection: Connection;
  account: string;
  query: string;
  scope: OmniScope;
  composing: boolean;
  connected?: boolean;
}): OmniLocalSearchState {
  const search = query.trim();
  const requestKey = `${account}\0${scope}\0${search}`;
  const [hits, setHits] = useState<LocalHit[]>([]);
  const [hitsKey, setHitsKey] = useState<string | null>(null);
  const [pages, setPages] = useState<Partial<Record<LocalSearchSource, SourcePageState>>>({});
  const pagesRef = useRef(pages);
  pagesRef.current = pages;
  const wasConnectedRef = useRef(connected);
  const [debouncing, setDebouncing] = useState(false);
  const [favoritesCoverage, setFavoritesCoverage] = useState<FavoritesCoverage | null>(null);
  const [momentsCoverage, setMomentsCoverage] = useState<MomentsCoverage | null>(null);
  const readMoreRef = useRef<(source: LocalSearchSource) => void>(() => {});
  const previousRef = useRef<{ account: string; scope: OmniScope; search: string } | null>(null);

  useEffect(() => {
    if (composing) {
      setDebouncing(false);
      setPages((current) => {
        if (!Object.values(current).some((page) => page?.loading)) return current;
        const next: Partial<Record<LocalSearchSource, SourcePageState>> = {};
        for (const [key, page] of Object.entries(current) as [LocalSearchSource, SourcePageState | undefined][]) {
          if (page) next[key] = page.loading ? { ...page, loading: false } : page;
        }
        return next;
      });
      return;
    }

    const prev = previousRef.current;
    const isTypingUpdate = prev !== null && prev.account === account && prev.scope === scope && prev.search !== search && search.length > 0;
    previousRef.current = { account, scope, search };

    const abort = new AbortController();
    const pendingSources = new Set<LocalSearchSource>();
    const cursors = new Map<LocalSearchSource, string | null>();
    const sources = sourcesForRequest(scope, search);
    let replacedForKey = !isTypingUpdate;
    let initialRemaining = sources.length;

    async function read(source: LocalSearchSource, cursor?: string, isInitial = false) {
      if (pendingSources.has(source) || abort.signal.aborted) return;
      pendingSources.add(source);
      setPages((current) => ({
        ...current,
        [source]: {
          nextCursor: cursors.get(source) ?? null,
          loading: true,
          error: "",
          unsupported: current[source]?.unsupported,
          scanComplete: current[source]?.scanComplete,
        },
      }));
      try {
        const result = await fetchLocalSourcePage({
          connection,
          account,
          source,
          search,
          limit: pageLimitFor(scope, source),
          cursor,
          signal: abort.signal,
        });
        if (abort.signal.aborted) return;
        cursors.set(source, result.nextCursor);
        if (result.favoritesCoverage) setFavoritesCoverage(result.favoritesCoverage);
        if (result.momentsCoverage) setMomentsCoverage(result.momentsCoverage);
        if (isInitial) initialRemaining = Math.max(0, initialRemaining - 1);
        if (!replacedForKey) {
          if (result.rows.length > 0 || initialRemaining === 0) {
            replacedForKey = true;
            setHitsKey(requestKey);
            setHits(result.rows);
          }
        } else {
          if (isInitial && (result.rows.length > 0 || initialRemaining === 0)) {
            setHitsKey(requestKey);
          }
          setHits((current) => {
            const retained = cursor ? current : current.filter((hit) => hit.source !== source);
            const seen = new Set(retained.filter((hit) => hit.source === source).map((hit) => hit.id));
            return [
              ...retained,
              ...result.rows.filter((hit) => {
                if (seen.has(hit.id)) return false;
                seen.add(hit.id);
                return true;
              }),
            ];
          });
        }
        setPages((current) => ({
          ...current,
          [source]: { nextCursor: result.nextCursor, loading: false, error: "", scanComplete: result.scanComplete },
        }));
      } catch (error) {
        if (!abort.signal.aborted) {
          if (isInitial) initialRemaining = Math.max(0, initialRemaining - 1);
          const unsupported = isUnsupportedLocalSearchSource(source, error);
          const staleCursor = !unsupported && isStaleCursorError(error);
          if (staleCursor || unsupported) cursors.set(source, null);
          if (!replacedForKey && (!unsupported || initialRemaining === 0)) {
            replacedForKey = true;
            setHits([]);
          }
          if (isInitial && initialRemaining === 0) {
            setHitsKey(requestKey);
          }
          setPages((current) => ({
            ...current,
            [source]: {
              nextCursor: unsupported ? null : (cursors.get(source) ?? null),
              loading: false,
              error: unsupported ? "" : readableError(error),
              unsupported,
              scanComplete: staleCursor || unsupported ? undefined : current[source]?.scanComplete,
            },
          }));
        }
      } finally {
        pendingSources.delete(source);
      }
    }

    readMoreRef.current = (source) => {
      void read(source, cursors.get(source) ?? undefined, false);
    };

    const start = () => {
      setDebouncing(false);
      if (replacedForKey) {
        setHits([]);
        setHitsKey(sources.length === 0 ? requestKey : null);
      }
      pagesRef.current = {};
      setPages({});
      setFavoritesCoverage(null);
      setMomentsCoverage(null);
      if (sources.length === 0) {
        replacedForKey = true;
        setHits([]);
        setHitsKey(requestKey);
        return;
      }
      for (const source of sources) void read(source, undefined, true);
    };

    if (isTypingUpdate && sources.length > 0) {
      pagesRef.current = {};
      setDebouncing(true);
      const timer = setTimeout(start, LOCAL_SEARCH_DEBOUNCE_MS);
      return () => {
        clearTimeout(timer);
        abort.abort();
      };
    }

    start();
    return () => {
      abort.abort();
    };
  }, [connection, account, search, scope, composing, requestKey]);

  useEffect(() => {
    const wasConnected = wasConnectedRef.current;
    wasConnectedRef.current = connected;
    if (wasConnected || !connected || composing) return;
    const unsupportedSources = (Object.entries(pagesRef.current) as [LocalSearchSource, SourcePageState | undefined][])
      .filter(([, page]) => Boolean(page?.unsupported))
      .map(([source]) => source);
    for (const source of unsupportedSources) {
      readMoreRef.current(source);
    }
  }, [connected, composing]);

  const anyLoading = debouncing || Object.values(pages).some((page) => page?.loading);
  const pending = hitsKey !== requestKey;
  const stale = hits.length > 0 && pending;

  return {
    hits,
    pages,
    anyLoading,
    stale,
    pending,
    favoritesCoverage,
    momentsCoverage,
    readMore: (source) => readMoreRef.current(source),
  };
}
