import { useEffect, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { readableError } from "../session.ts";
import { fetchLocalSourcePage } from "./omni-local-fetch.ts";
import {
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

function pageLimitFor(scope: OmniScope, source: LocalSearchSource): number {
  if (scope !== "all") return 20;
  if (source === "contacts" || source === "non_contact" || source === "unknown") return 6;
  return 4;
}

export type OmniLocalSearchState = {
  hits: LocalHit[];
  pages: Partial<Record<LocalSearchSource, SourcePageState>>;
  anyLoading: boolean;
  favoritesCoverage: FavoritesCoverage | null;
  momentsCoverage: MomentsCoverage | null;
  readMore: (source: LocalSearchSource) => void;
};

/**
 * Progressive strictly-local search across saved Contacts, Groups, Followed Official Accounts,
 * Other people, Messages, Favorites, Moments, and Saved Articles.
 *
 * Debounces typing at 150 ms without flashing empty states, ignores trailing whitespace
 * changes, pauses cleanly during IME composition, aborts stale requests immediately, and
 * never calls unfiltered `/favorites` or `/moments`.
 */
export function useOmniLocalSearch({
  connection,
  account,
  query,
  scope,
  composing,
}: {
  connection: Connection;
  account: string;
  query: string;
  scope: OmniScope;
  composing: boolean;
}): OmniLocalSearchState {
  const search = query.trim();
  const [hits, setHits] = useState<LocalHit[]>([]);
  const [pages, setPages] = useState<Partial<Record<LocalSearchSource, SourcePageState>>>({});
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
    const pending = new Set<LocalSearchSource>();
    const cursors = new Map<LocalSearchSource, string | null>();
    const sources = sourcesForRequest(scope, search);

    async function read(source: LocalSearchSource, cursor?: string) {
      if (pending.has(source) || abort.signal.aborted) return;
      pending.add(source);
      setPages((current) => ({
        ...current,
        [source]: {
          nextCursor: cursors.get(source) ?? null,
          loading: true,
          error: "",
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
        setPages((current) => ({
          ...current,
          [source]: { nextCursor: result.nextCursor, loading: false, error: "", scanComplete: result.scanComplete },
        }));
      } catch (error) {
        if (!abort.signal.aborted) {
          setPages((current) => ({
            ...current,
            [source]: {
              nextCursor: cursors.get(source) ?? null,
              loading: false,
              error: readableError(error),
              scanComplete: current[source]?.scanComplete,
            },
          }));
        }
      } finally {
        pending.delete(source);
      }
    }

    readMoreRef.current = (source) => {
      void read(source, cursors.get(source) ?? undefined);
    };

    const start = () => {
      setDebouncing(false);
      setHits([]);
      setPages({});
      setFavoritesCoverage(null);
      setMomentsCoverage(null);
      for (const source of sources) void read(source);
    };

    if (isTypingUpdate && sources.length > 0) {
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
  }, [connection, account, search, scope, composing]);

  const anyLoading = debouncing || Object.values(pages).some((page) => page?.loading);

  return {
    hits,
    pages,
    anyLoading,
    favoritesCoverage,
    momentsCoverage,
    readMore: (source) => readMoreRef.current(source),
  };
}
