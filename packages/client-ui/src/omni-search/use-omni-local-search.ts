import { useEffect, useRef, useState } from "react";
import {
  isNativeTombstone,
  type NativeContact,
  type NativeGroup,
  type NativeMessage,
} from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { favoriteDisplaySubtitle, favoriteDisplayTitle } from "../favorites/favorites-helpers.ts";
import { t } from "../i18n.ts";
import { formatMomentLocation, momentUnixSeconds, resolveMomentAuthor } from "../moments/moment-helpers.ts";
import { readableError } from "../session.ts";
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

function toIsoDate(value: string | number | bigint | null | undefined): string | undefined {
  if (value === null || value === undefined || value === "") return undefined;
  if (typeof value === "number" || typeof value === "bigint") {
    const seconds = Number(value);
    if (!Number.isFinite(seconds) || seconds <= 0) return undefined;
    return new Date(seconds * 1000).toISOString();
  }
  const date = new Date(/^\d+$/.test(value) ? Number(value) * 1000 : value);
  return Number.isFinite(date.getTime()) ? date.toISOString() : undefined;
}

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
 * Debounces typing at 150 ms, pauses while IME composition is active, aborts stale requests
 * immediately, and never calls unfiltered `/favorites` or `/moments` (so local search never
 * triggers a WeChat network fetch).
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
  const [hits, setHits] = useState<LocalHit[]>([]);
  const [pages, setPages] = useState<Partial<Record<LocalSearchSource, SourcePageState>>>({});
  const [favoritesCoverage, setFavoritesCoverage] = useState<FavoritesCoverage | null>(null);
  const [momentsCoverage, setMomentsCoverage] = useState<MomentsCoverage | null>(null);
  const readMoreRef = useRef<(source: LocalSearchSource) => void>(() => {});
  const previousRef = useRef<{ account: string; scope: OmniScope; query: string } | null>(null);

  useEffect(() => {
    if (composing) return;

    const search = query.trim();
    const prev = previousRef.current;
    const isTypingUpdate = prev !== null && prev.account === account && prev.scope === scope && prev.query !== query && search.length > 0;
    previousRef.current = { account, scope, query };

    const abort = new AbortController();
    const client = connection.session.client;
    const pending = new Set<LocalSearchSource>();
    const cursors = new Map<LocalSearchSource, string | null>();
    const sources = sourcesForRequest(scope, search);

    setHits([]);
    setPages({});
    setFavoritesCoverage(null);
    setMomentsCoverage(null);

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
      const limit = pageLimitFor(scope, source);
      try {
        let rows: LocalHit[] = [];
        let nextCursor: string | null = null;
        let scanComplete: boolean | undefined;

        if (source === "groups") {
          const page = await client.groups(account, { query: search, limit, cursor }, abort.signal);
          rows = page.items
            .filter((group): group is NativeGroup => !isNativeTombstone(group))
            .map((group) => ({
              id: group.id,
              name: group.displayName ?? group.id,
              subtitle: t("contactsUi.group"),
              kind: "groups",
              source,
            }));
          nextCursor = page.nextCursor;
        } else if (source === "officialAccounts") {
          const page = await client.officialAccounts(account, { ...(search ? { q: search } : {}), limit, cursor }, abort.signal);
          rows = page.items.map((oa) => ({
            id: oa.id,
            name: oa.displayName,
            subtitle: oa.signature?.trim() || oa.alias?.trim() || undefined,
            kind: "officialAccounts",
            source,
            officialAccount: oa,
          }));
          nextCursor = page.nextCursor;
        } else if (source === "messages") {
          const page = await client.searchMessages(account, { query: search, limit, cursor }, abort.signal);
          const snapshot = connection.session.snapshot();
          rows = page.items
            .filter((msg): msg is NativeMessage => !isNativeTombstone(msg))
            .map((msg) => ({
              id: msg.id,
              thread: msg.threadId,
              kind: "messages",
              source,
              name:
                snapshot.account === account
                  ? (snapshot.threads.find((thread) => thread.id === msg.threadId)?.displayName ??
                    snapshot.contacts.find((contact) => contact.id === msg.threadId)?.displayName ??
                    msg.threadId)
                  : msg.threadId,
              subtitle: msg.body ?? "",
              createdAt: toIsoDate(msg.createdAt),
            }));
          nextCursor = page.nextCursor;
          if ("scanComplete" in page && typeof page.scanComplete === "boolean") {
            scanComplete = page.scanComplete;
          }
        } else if (source === "favorites") {
          const page = await client.favorites(account, { search, limit, cursor }, abort.signal);
          rows = page.items.map((fav) => ({
            id: String(fav.id),
            name: favoriteDisplayTitle(fav),
            subtitle: favoriteDisplaySubtitle(fav) || undefined,
            kind: "favorites",
            source,
            createdAt: toIsoDate(fav.updatedAt ?? fav.createdAt),
            favorite: fav,
          }));
          nextCursor = page.nextCursor;
          scanComplete = page.scanComplete;
          if (!abort.signal.aborted && (typeof page.synced === "boolean" || typeof page.pendingDetailsCount === "number")) {
            setFavoritesCoverage({
              synced: page.synced ?? true,
              pendingDetailsCount: page.pendingDetailsCount ?? 0,
            });
          }
        } else if (source === "moments") {
          const page = await client.moments(account, { search, limit, ...(cursor ? { before: cursor } : {}) }, abort.signal);
          const snapshot = connection.session.snapshot();
          const contacts = snapshot.account === account ? snapshot.contacts : [];
          rows = page.items.map((moment) => {
            const author = resolveMomentAuthor(moment.author, moment.authorName, contacts);
            const firstComment = moment.comments.find((c) => !c.deleted && c.text.trim())?.text.trim();
            const location = formatMomentLocation(moment.location);
            const snippet = moment.text.trim() || moment.share?.title?.trim() || firstComment || location || "";
            return {
              id: moment.id,
              name: author,
              subtitle: snippet || undefined,
              kind: "moments",
              source,
              createdAt: toIsoDate(momentUnixSeconds(moment.createdAt)),
              moment,
            };
          });
          nextCursor = page.next;
          scanComplete = page.scanComplete;
          if (!abort.signal.aborted && (typeof page.savedCount === "number" || typeof page.partial === "boolean")) {
            setMomentsCoverage({
              savedCount: page.savedCount ?? 0,
              partial: page.partial ?? false,
            });
          }
        } else if (source === "articles") {
          const page = await client.officialAccountsFeed(account, { ...(search ? { search } : {}), limit, cursor }, abort.signal);
          rows = page.items.flatMap((push) =>
            push.articles.map((item) => {
              const title = item.title.trim() || item.digest?.trim() || t("officialAccounts.articlePosition", { index: item.index + 1 });
              const digest = item.digest?.trim();
              return {
                id: `${push.messageId}:${item.index}`,
                name: title,
                subtitle: digest && digest !== title ? digest : undefined,
                kind: "articles",
                source,
                createdAt: toIsoDate(push.createdAt),
                article: {
                  accountId: push.accountId,
                  accountName: push.accountName,
                  messageId: push.messageId,
                  item,
                },
              };
            }),
          );
          nextCursor = page.nextCursor;
          scanComplete = page.scanComplete;
        } else {
          const relation = source === "contacts" ? "friend" : source;
          const page = await client.contacts(account, { query: search, limit, relation, cursor }, abort.signal);
          rows = page.items
            .filter((contact): contact is NativeContact => !isNativeTombstone(contact) && contact.relation === relation)
            .map((contact) => ({
              id: contact.id,
              name: contact.displayName ?? contact.id,
              source,
              kind: source === "contacts" ? "contacts" : "otherPeople",
              subtitle: t(
                source === "contacts"
                  ? "contactsUi.saved"
                  : source === "non_contact"
                    ? "contactsUi.notFriendsYet"
                    : "contactsUi.fromLocalHistory",
              ),
            }));
          nextCursor = page.nextCursor;
        }

        if (abort.signal.aborted) return;
        cursors.set(source, nextCursor);
        setHits((current) => {
          const retained = cursor ? current : current.filter((hit) => hit.source !== source);
          const seen = new Set(retained.filter((hit) => hit.source === source).map((hit) => hit.id));
          return [
            ...retained,
            ...rows.filter((hit) => {
              if (seen.has(hit.id)) return false;
              seen.add(hit.id);
              return true;
            }),
          ];
        });
        setPages((current) => ({
          ...current,
          [source]: { nextCursor, loading: false, error: "", scanComplete },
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
      for (const source of sources) void read(source);
    };
    const timer = isTypingUpdate ? setTimeout(start, LOCAL_SEARCH_DEBOUNCE_MS) : null;
    if (!timer) start();

    return () => {
      if (timer) clearTimeout(timer);
      abort.abort();
    };
  }, [connection, account, query, scope, composing]);

  const anyLoading = Object.values(pages).some((page) => page?.loading);

  return {
    hits,
    pages,
    anyLoading,
    favoritesCoverage,
    momentsCoverage,
    readMore: (source) => readMoreRef.current(source),
  };
}
