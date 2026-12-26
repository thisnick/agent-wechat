import { Command } from "cmdk";
import { useEffect, useRef, useState } from "react";
import {
  isNativeTombstone,
  type NativeContact,
  type NativeGroup,
  type NativeMessage,
  type NativeContactRequest,
  type NativeContactSearch,
} from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { contactDiscoveryError } from "./contact-privacy.ts";
import { t, formatLocale } from "./i18n.ts";
import { isStaleCursorError } from "./history-search.ts";
import { readableError } from "./session.ts";
import { Icon } from "./ui.tsx";
import { compareContactLabels, mergeOmniHits } from "./contact-sort.ts";
import { requestAction, requestLabel, type RequestSelection } from "./contact-requests.tsx";

const scopeLabel = (scope: string) =>
  ({
    all: t("contactsUi.all"),
    contacts: t("contactsUi.friends"),
    groups: t("contactsUi.groups"),
    messages: t("contactsUi.messages"),
    discovery: t("contactsUi.addSomeoneOnWechat"),
    otherPeople: t("contactsUi.otherPeople"),
  })[scope];
type SearchSource = "contacts" | "groups" | "messages" | "non_contact" | "unknown";
const sectionSources: Record<string, SearchSource[]> = {
  contacts: ["contacts"],
  groups: ["groups"],
  messages: ["messages"],
  otherPeople: ["non_contact", "unknown"],
  discovery: [],
};
type SearchPage = { nextCursor: string | null; loading: boolean; error: string };
function messageSearchDate(value: string | null): string | undefined {
  if (!value) return undefined;
  const date = new Date(/^\d+$/.test(value) ? Number(value) * 1000 : value);
  return Number.isFinite(date.getTime()) ? date.toISOString() : undefined;
}
type Hit = {
  id: string;
  name: string;
  subtitle?: string;
  kind: "contacts" | "groups" | "messages" | "discovery" | "otherPeople";
  source?: SearchSource;
  createdAt?: string;
  thread?: string;
  request?: NativeContactRequest;
  discovery?: NativeContactSearch;
};
export function OmniSearch({
  connection,
  account,
  initialScope,
  requests,
  suspended,
  close,
  open,
  review,
}: {
  connection: Connection;
  account: string;
  initialScope: string;
  requests: NativeContactRequest[];
  suspended: boolean;
  close: () => void;
  open: (thread: string, message?: string) => void;
  review: (selection: RequestSelection) => void;
}) {
  const [query, setQuery] = useState(""),
    [scope, setScope] = useState(initialScope),
    [hits, setHits] = useState<Hit[]>([]),
    [remote, setRemote] = useState<NativeContactSearch | null>(null),
    [pages, setPages] = useState<Partial<Record<SearchSource, SearchPage>>>({}),
    [requestLimits, setRequestLimits] = useState({ contacts: 15, otherPeople: 15 }),
    [remoteError, setRemoteError] = useState(""),
    [loading, setLoading] = useState(false),
    // From typing until the debounced WeChat lookup answers; its result can still add a row.
    [lookupPending, setLookupPending] = useState(false);
  const readMore = useRef<(source: SearchSource) => void>(() => {});
  useEffect(() => {
    const abort = new AbortController();
    setHits([]);
    setPages({});
    setRequestLimits({ contacts: 15, otherPeople: 15 });
    const search = query.trim();
    const client = connection.session.client;
    const pending = new Set<SearchSource>();
    const cursors = new Map<SearchSource, string | null>();
    async function read(source: SearchSource, cursor?: string) {
      if (pending.has(source) || abort.signal.aborted) return;
      pending.add(source);
      setPages((current) => ({ ...current, [source]: { nextCursor: cursors.get(source) ?? null, loading: true, error: "" } }));
      try {
        let rows: Hit[], nextCursor: string | null;
        if (source === "groups") {
          const page = await client.groups(account, { query: search, limit: 20, cursor }, abort.signal);
          rows = page.items
            .filter((g): g is NativeGroup => !isNativeTombstone(g))
            .map((g) => ({
              id: g.id,
              name: g.displayName ?? g.id,
              subtitle: t("contactsUi.group"),
              kind: "groups",
              source,
            }));
          nextCursor = page.nextCursor;
        } else if (source === "messages") {
          const page = await client.searchMessages(account, { query: search, limit: 20, cursor }, abort.signal);
          rows = page.items
            .filter((m): m is NativeMessage => !isNativeTombstone(m))
            .map((m) => {
              const snapshot = connection.session.snapshot();
              return {
                id: m.id,
                thread: m.threadId,
                kind: "messages",
                source,
                name:
                  snapshot.account === account
                    ? (snapshot.threads.find((thread) => thread.id === m.threadId)?.displayName ??
                      snapshot.contacts.find((contact) => contact.id === m.threadId)?.displayName ??
                      m.threadId)
                    : m.threadId,
                subtitle: m.body ?? "",
                createdAt: messageSearchDate(m.createdAt),
              };
            });
          nextCursor = page.nextCursor;
        } else {
          const relation = source === "contacts" ? "friend" : source;
          const page = await client.contacts(account, { query: search, limit: source === "contacts" ? 30 : 15, relation, cursor }, abort.signal);
          rows = page.items
            .filter((c): c is NativeContact => !isNativeTombstone(c) && c.relation === relation)
            .map((c) => ({
              id: c.id,
              name: c.displayName ?? c.id,
              source,
              kind: source === "contacts" ? "contacts" : "otherPeople",
              subtitle: t(source === "contacts" ? "contactsUi.saved" : source === "non_contact" ? "contactsUi.notFriendsYet" : "contactsUi.fromLocalHistory"),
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
        setPages((current) => ({ ...current, [source]: { nextCursor, loading: false, error: "" } }));
      } catch (error) {
        if (!abort.signal.aborted) {
          if (isStaleCursorError(error)) cursors.set(source, null);
          setPages((current) => ({ ...current, [source]: { nextCursor: cursors.get(source) ?? null, loading: false, error: readableError(error) } }));
        }
      } finally {
        pending.delete(source);
      }
    }
    readMore.current = (source) => {
      void read(source, cursors.get(source) ?? undefined);
    };
    if (scope === "all" || scope === "contacts") void read("contacts");
    if (search && (scope === "all" || scope === "otherPeople")) {
      void read("non_contact");
      void read("unknown");
    }
    if (scope === "all" || scope === "groups") void read("groups");
    if (search && (scope === "all" || scope === "messages")) void read("messages");
    return () => abort.abort();
  }, [connection, account, query, scope]);
  useEffect(() => {
    const abort = new AbortController();
    const search = query.trim();
    const lookup = !!search && ["all", "otherPeople"].includes(scope);
    setRemote(null);
    setRemoteError("");
    setLoading(false);
    setLookupPending(lookup);
    const timer = setTimeout(() => {
      if (!lookup) return;
      setLoading(true);
      void connection.session.client
        .searchContacts(account, search, abort.signal)
        .then((r) => {
          if (!abort.signal.aborted) setRemote(r);
        })
        .catch((e) => {
          if (!abort.signal.aborted) setRemoteError(contactDiscoveryError(e));
        })
        .finally(() => {
          if (abort.signal.aborted) return;
          setLoading(false);
          setLookupPending(false);
        });
    }, 600);
    return () => {
      clearTimeout(timer);
      abort.abort();
      setLoading(false);
    };
  }, [connection, account, query, scope, requests]);
  const filteredRequests = requests.filter(
    (r) =>
      (scope === "all" || (scope === "contacts" && r.isContact) || (scope === "otherPeople" && !r.isContact)) &&
      (!query.trim() || `${r.displayName} ${r.peerId} ${r.history.map((h) => h.message).join(" ")}`.toLowerCase().includes(query.trim().toLowerCase())),
  );
  const requestKind = (r: NativeContactRequest): Hit["kind"] => (r.isContact ? "contacts" : "otherPeople");
  const visibleRequests = (["contacts", "otherPeople"] as const).flatMap((kind) =>
    filteredRequests.filter((r) => requestKind(r) === kind).slice(0, requestLimits[kind]),
  );
  const merged = mergeOmniHits(
    hits,
    visibleRequests,
    (r): Hit => ({
      id: r.peerId,
      name: r.displayName,
      subtitle: requestLabel(r),
      kind: requestKind(r),
      request: r,
    }),
  );
  if (remote?.request) {
    const r = remote.request;
    if (!merged.some((h) => h.request?.id === r.id || h.id === r.peerId))
      merged.push({
        id: r.peerId,
        name: r.displayName,
        subtitle: requestLabel(r),
        kind: requestKind(r),
        request: r,
      });
  } else if (remote?.contactId) {
    if (!merged.some((h) => h.id === remote.contactId))
      merged.push({
        id: remote.contactId,
        name: remote.displayName,
        subtitle: t("contactsUi.saved"),
        kind: "contacts",
      });
  } else if (remote)
    merged.push({
      id: "discovery",
      name: remote.displayName,
      kind: "discovery",
      discovery: remote,
    });
  function sectionHasMore(kind: string) {
    return (
      sectionSources[kind].some((source) => pages[source]?.nextCursor || pages[source]?.error) ||
      ((kind === "contacts" || kind === "otherPeople") && filteredRequests.filter((r) => requestKind(r) === kind).length > requestLimits[kind])
    );
  }
  function sectionLoading(kind: string) {
    return sectionSources[kind].some((source) => pages[source]?.loading);
  }
  function more(kind: string) {
    for (const source of sectionSources[kind]) if (pages[source]?.nextCursor || pages[source]?.error) readMore.current(source);
    if (kind === "contacts" || kind === "otherPeople") setRequestLimits((current) => ({ ...current, [kind]: current[kind] + 15 }));
  }
  const details = (h: Hit) => {
    if (h.discovery) review({ discovery: h.discovery });
    else if (h.request) review({ request: h.request });
    else review({ contact: { id: h.id, displayName: h.name } });
  };
  const activate = (h: Hit) => {
    if (h.discovery) review({ discovery: h.discovery });
    else if (h.request && !h.request.isContact) review({ request: h.request });
    else if (h.kind === "otherPeople") details(h);
    else {
      close();
      open(h.thread ?? h.id, h.kind === "messages" ? h.id : undefined);
    }
  };
  return (
    <Command.Dialog
      open={!suspended}
      onOpenChange={(value) => {
        if (!value) close();
      }}
      label={t("contactsUi.searchEverything")}
      contentClassName="omni-search"
      overlayClassName="omni-overlay"
      shouldFilter={false}
    >
      <div className="omni-input">
        <Icon name="search" />
        <Command.Input aria-label={t("contactsUi.searchEverything")} placeholder={t("contactsUi.searchPlaceholder")} value={query} onValueChange={setQuery} />
        <button onClick={close} aria-label={t("contactsUi.close")}>
          Esc
        </button>
      </div>
      <div className="omni-scopes">
        {(["all", "contacts", "otherPeople", "groups", "messages"] as const).map((s) => (
          <button key={s} aria-pressed={scope === s} onClick={() => setScope(s)}>
            {scopeLabel(s)}
          </button>
        ))}
      </div>
      <Command.List aria-busy={lookupPending || undefined}>
        {(["contacts", "groups", "messages", "otherPeople", "discovery"] as const)
          .filter((kind) => merged.some((hit) => hit.kind === kind) || sectionLoading(kind) || sectionHasMore(kind))
          .map((kind) => (
            <Command.Group key={kind} heading={scopeLabel(kind)}>
              {merged
                .filter((h) => h.kind === kind)
                .sort((a, b) => (kind === "otherPeople" ? compareContactLabels(a.name, b.name, a.id, b.id) : 0))
                .map((h) => (
                  <Command.Item key={`${kind}:${h.id}`} value={`${kind}:${h.id}`} onSelect={() => activate(h)}>
                    <span className="omni-result-copy">
                      <strong>{h.name}</strong>
                      {h.subtitle && <span className={h.kind === "messages" ? "omni-message-snippet" : undefined}>{h.subtitle}</span>}
                      {h.createdAt && (
                        <time dateTime={h.createdAt}>
                          {new Date(h.createdAt).toLocaleString(formatLocale(), {
                            year: "numeric",
                            month: "short",
                            day: "numeric",
                            hour: "numeric",
                            minute: "2-digit",
                          })}
                        </time>
                      )}
                    </span>
                    {(h.kind === "contacts" || h.kind === "otherPeople") && !h.discovery && (!h.request || h.request.isContact) ? (
                      <span className="omni-result-actions">
                        {h.kind === "contacts" && (
                          <button
                            className="omni-action"
                            onClick={(e) => {
                              e.stopPropagation();
                              activate(h);
                            }}
                          >
                            <Icon name="chat" />
                            {t("contactsUi.message")}
                          </button>
                        )}
                        <button
                          className="omni-action"
                          aria-label={t("contactsUi.detailsFor", {
                            name: h.name,
                          })}
                          onKeyDown={(e) => {
                            if (e.key === "Enter" || e.key === " ") e.stopPropagation();
                          }}
                          onClick={(e) => {
                            e.stopPropagation();
                            details(h);
                          }}
                        >
                          <Icon name="panel" />
                        </button>
                      </span>
                    ) : (
                      <span className="omni-action">
                        {h.discovery ? (
                          h.discovery.recipientRef ? (
                            t("main.findPerson")
                          ) : (
                            t("contactsUi.view")
                          )
                        ) : h.request ? (
                          requestAction(h.request)
                        ) : h.kind === "messages" ? (
                          t("contactsUi.view")
                        ) : (
                          <>
                            <Icon name="chat" />
                            {t("contactsUi.message")}
                          </>
                        )}
                      </span>
                    )}
                  </Command.Item>
                ))}
              {sectionSources[kind].map(
                (source) =>
                  pages[source]?.error && (
                    <p key={source} role="alert">
                      {pages[source]!.error}
                    </p>
                  ),
              )}
              {(sectionHasMore(kind) || sectionLoading(kind)) && (
                <button
                  className="omni-load-more"
                  aria-label={t("contactsUi.loadMoreSection", { section: scopeLabel(kind) })}
                  disabled={sectionLoading(kind)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") e.stopPropagation();
                  }}
                  onClick={() => more(kind)}
                >
                  {t(sectionLoading(kind) ? "contactsUi.loadingResults" : "contactsUi.loadMore")}
                </button>
              )}
            </Command.Group>
          ))}
        {!merged.length && !Object.values(pages).some((page) => page?.loading || page?.error || page?.nextCursor) && !loading && (
          <Command.Empty>{t("main.noMatches")}</Command.Empty>
        )}
      </Command.List>
      <div className="omni-foot" aria-live="polite">
        {loading ? t("contactsUi.searchingWechat") : remoteError ? remoteError : t("contactsUi.contactsIncludeWechat")}
      </div>
    </Command.Dialog>
  );
}
