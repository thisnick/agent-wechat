import { isNativeTombstone, type Favorite, type NativeGroup, type NativeMessage } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { isOfficialAccountContact } from "../contact-card-helpers.ts";
import { favoriteDisplaySubtitle, favoriteDisplayTitle } from "../favorites/favorites-helpers.ts";
import { t } from "../i18n.ts";
import { formatMomentLocation, momentUnixSeconds, resolveMomentAuthor } from "../moments/moment-helpers.ts";
import type { FavoritesCoverage, LocalHit, LocalSearchSource, MomentsCoverage } from "./omni-search-types.ts";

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

export type LocalSourcePageResult = {
  rows: LocalHit[];
  nextCursor: string | null;
  scanComplete?: boolean;
  favoritesCoverage?: FavoritesCoverage;
  momentsCoverage?: MomentsCoverage;
};

const FAVORITE_ENRICH_BATCH_SIZE = 6;

async function fetchFavoritesSourcePage({
  client,
  account,
  search,
  limit,
  cursor,
  signal,
}: {
  client: Connection["session"]["client"];
  account: string;
  search: string;
  limit: number;
  cursor?: string;
  signal: AbortSignal;
}): Promise<LocalSourcePageResult> {
  const page = await client.favorites(account, { search, limit, cursor }, signal);
  const detailsById = new Map<number, Favorite>();
  if (typeof client.favorite === "function") {
    const untitled = page.items.filter((fav) => fav.status === "complete" && !fav.title?.trim() && !fav.description?.trim());
    for (let index = 0; index < untitled.length; index += FAVORITE_ENRICH_BATCH_SIZE) {
      if (signal.aborted) break;
      const batch = await Promise.all(
        untitled.slice(index, index + FAVORITE_ENRICH_BATCH_SIZE).map((fav) => client.favorite(account, fav.id, signal).catch(() => null)),
      );
      for (const detail of batch) {
        if (detail) detailsById.set(detail.id, detail);
      }
    }
    if (signal.aborted) {
      throw signal.reason ?? new DOMException("The operation was aborted.", "AbortError");
    }
  }
  const rows: LocalHit[] = page.items.map((fav) => {
    const detail = detailsById.get(fav.id);
    return {
      id: String(fav.id),
      name: favoriteDisplayTitle(fav, detail),
      subtitle: favoriteDisplaySubtitle(fav, detail) || undefined,
      kind: "favorites",
      source: "favorites",
      createdAt: toIsoDate(fav.updatedAt ?? fav.createdAt),
      favorite: fav,
    };
  });
  const favoritesCoverage =
    typeof page.synced === "boolean" || typeof page.pendingDetailsCount === "number"
      ? { synced: page.synced ?? true, pendingDetailsCount: page.pendingDetailsCount ?? 0 }
      : undefined;
  return { rows, nextCursor: page.nextCursor ?? null, scanComplete: page.scanComplete, favoritesCoverage };
}

/** Fetch one page of strictly local results for a single OmniSearch source. */
export async function fetchLocalSourcePage({
  connection,
  account,
  source,
  search,
  limit,
  cursor,
  signal,
}: {
  connection: Connection;
  account: string;
  source: LocalSearchSource;
  search: string;
  limit: number;
  cursor?: string;
  signal: AbortSignal;
}): Promise<LocalSourcePageResult> {
  const client = connection.session.client;

  if (source === "groups") {
    const page = await client.groups(account, { query: search, limit, cursor }, signal);
    const rows: LocalHit[] = page.items
      .filter((group): group is NativeGroup => !isNativeTombstone(group))
      .map((group) => ({
        id: group.id,
        name: group.displayName ?? group.id,
        subtitle: t("contactsUi.group"),
        kind: "groups",
        source,
      }));
    return { rows, nextCursor: page.nextCursor ?? null };
  }

  if (source === "officialAccounts") {
    const page = await client.officialAccounts(account, { ...(search ? { q: search } : {}), limit, cursor }, signal);
    const rows: LocalHit[] = page.items.map((oa) => ({
      id: oa.id,
      name: oa.displayName,
      subtitle: oa.signature?.trim() || oa.alias?.trim() || undefined,
      kind: "officialAccounts",
      source,
      officialAccount: oa,
    }));
    return { rows, nextCursor: page.nextCursor ?? null };
  }

  if (source === "messages") {
    const page = await client.searchMessages(account, { query: search, limit, cursor }, signal);
    const snapshot = connection.session.snapshot();
    const rows: LocalHit[] = page.items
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
    const scanComplete = "scanComplete" in page && typeof page.scanComplete === "boolean" ? page.scanComplete : undefined;
    return { rows, nextCursor: page.nextCursor ?? null, scanComplete };
  }

  if (source === "favorites") {
    return fetchFavoritesSourcePage({ client, account, search, limit, cursor, signal });
  }

  if (source === "moments") {
    const page = await client.moments(account, { search, limit, ...(cursor ? { before: cursor } : {}) }, signal);
    const snapshot = connection.session.snapshot();
    const contacts = snapshot.account === account ? snapshot.contacts : [];
    const ownAccount = snapshot.accounts?.find((entry) => entry.id === account);
    const rows: LocalHit[] = page.items.map((moment) => {
      const author = resolveMomentAuthor(moment.author, moment.authorName, contacts, ownAccount);
      const firstComment = moment.comments.find((c) => c.text.trim())?.text.trim();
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
    const momentsCoverage =
      typeof page.savedCount === "number" || typeof page.partial === "boolean"
        ? { savedCount: page.savedCount ?? 0, partial: page.partial ?? false }
        : undefined;
    return { rows, nextCursor: page.next ?? null, scanComplete: page.scanComplete, momentsCoverage };
  }

  if (source === "articles") {
    const page = await client.officialAccountsFeed(account, { ...(search ? { search } : {}), limit, cursor }, signal);
    const rows: LocalHit[] = page.items.flatMap((push) =>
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
    return { rows, nextCursor: page.nextCursor ?? null, scanComplete: page.scanComplete };
  }

  const MAX_CONTACT_FILTER_PAGES = 5;
  const relation = source === "contacts" ? "friend" : source;
  const rows: LocalHit[] = [];
  let pageCursor = cursor;
  let nextCursor: string | null = null;
  for (let attempt = 0; attempt < MAX_CONTACT_FILTER_PAGES; attempt += 1) {
    const page = await client.contacts(account, { query: search, limit, relation, cursor: pageCursor }, signal);
    nextCursor = page.nextCursor ?? null;
    let filteredOfficial = 0;
    for (const contact of page.items) {
      if (isNativeTombstone(contact) || contact.relation !== relation) continue;
      if (isOfficialAccountContact(contact)) {
        filteredOfficial += 1;
        continue;
      }
      rows.push({
        id: contact.id,
        name: contact.displayName ?? contact.id,
        source,
        kind: source === "contacts" ? "contacts" : "otherPeople",
        subtitle: t(source === "contacts" ? "contactsUi.saved" : source === "non_contact" ? "contactsUi.notFriendsYet" : "contactsUi.fromLocalHistory"),
      });
    }
    if (rows.length > 0 || filteredOfficial === 0 || !nextCursor) break;
    pageCursor = nextCursor;
  }
  return { rows, nextCursor };
}
