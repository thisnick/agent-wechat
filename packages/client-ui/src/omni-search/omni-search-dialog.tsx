import { Command } from "cmdk";
import { type KeyboardEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { isClawBotChat, type NativeContact, type NativeContactRequest, type NativeContactSearch, type OfficialAccountSearchResult } from "@agent-wechat/shared";
import { webAddress } from "../article-markdown.ts";
import type { Connection } from "../connection.ts";
import { requestLabel, type RequestSelection } from "../contact-requests.tsx";
import { compareContactLabels, mergeOmniHits } from "../contact-sort.ts";
import { desktop, desktopInvoke } from "../desktop.ts";
import { t } from "../i18n.ts";
import { HorizontalScroller } from "../primitives/horizontal-scroller.tsx";
import { CloseButton } from "../primitives/icon-button.tsx";
import { Spinner } from "../primitives/spinner.tsx";
import { router } from "../router.ts";
import { Icon } from "../ui.tsx";
import { OmniLocalSections } from "./omni-local-sections.tsx";
import {
  ALL_SCOPE_SECTION_CAP,
  classifyWechatLookupTargets,
  LOCAL_SCOPE_MIN_HUB_VERSION,
  LOCAL_SECTION_ORDER,
  normalizeOmniScope,
  type OmniWechatCache,
  SCROLLABLE_OMNI_SCOPES,
  SECTION_SOURCES,
  type LocalHit,
  type LocalSectionKind,
  type OmniArticleSelection,
  type OmniScope,
  type WechatLookupTarget,
} from "./omni-search-types.ts";
import { OmniWechatSection } from "./omni-wechat-section.tsx";
import { useOmniPersonSync, type OmniContactSendEvent } from "./omni-wechat-sync.ts";
import { useOmniCommandSelection } from "./use-omni-command-selection.ts";
import { useOmniLocalSearch } from "./use-omni-local-search.ts";
import { useOmniWechatLookup } from "./use-omni-wechat-lookup.ts";
import "./omni-search.css";

function scopeLabel(scope: OmniScope): string {
  switch (scope) {
    case "all":
      return t("contactsUi.all");
    case "contacts":
      return t("contactsUi.friends");
    case "groups":
      return t("contactsUi.groups");
    case "messages":
      return t("contactsUi.messages");
    case "favorites":
      return t("favorites.title");
    case "moments":
      return t("moments.title");
    case "officialAccounts":
      return t("omniSearch.scopeOfficialAccounts");
    case "articles":
      return t("omniSearch.scopeArticles");
    case "otherPeople":
      return t("contactsUi.otherPeople");
  }
}

const scopeScrollStep = (viewportWidth: number) => Math.max(120, viewportWidth * 0.75);
const SCOPE_SCROLL_MARGIN = 16;

function scrollActiveScopeIntoView(scopesBar: HTMLElement) {
  const active = scopesBar.querySelector<HTMLElement>('.omni-scope-pill[aria-pressed="true"]');
  if (!active) return;
  const viewport = scopesBar.querySelector<HTMLElement>(".ui-horizontal-scroller-viewport");
  if (viewport?.contains(active) && viewport.scrollWidth > viewport.clientWidth) {
    const viewportRect = viewport.getBoundingClientRect();
    const activeRect = active.getBoundingClientRect();
    if (activeRect.left < viewportRect.left + SCOPE_SCROLL_MARGIN) {
      viewport.scrollLeft = Math.max(0, viewport.scrollLeft - (viewportRect.left + SCOPE_SCROLL_MARGIN - activeRect.left));
    } else if (activeRect.right > viewportRect.right - SCOPE_SCROLL_MARGIN) {
      viewport.scrollLeft = Math.min(
        viewport.scrollWidth - viewport.clientWidth,
        viewport.scrollLeft + (activeRect.right - (viewportRect.right - SCOPE_SCROLL_MARGIN)),
      );
    }
    return;
  }
  active.scrollIntoView?.({ block: "nearest", inline: "nearest" });
}

function requestKind(request: NativeContactRequest): "contacts" | "otherPeople" {
  return request.isContact ? "contacts" : "otherPeople";
}

function stopButtonCommandKey(event: KeyboardEvent) {
  if ((event.key === "Enter" || event.key === " ") && event.target instanceof Element && event.target.closest("button")) {
    event.stopPropagation();
  }
}

export function OmniSearchDialog({
  connection,
  account,
  here,
  initialScope,
  connected = true,
  requests,
  contacts = [],
  suspended,
  contactSendEvent,
  wechatCache,
  close,
  open,
  review,
  openArticle,
  previewOfficialAccount,
}: {
  connection: Connection;
  account: string;
  here: { server: string; account: string };
  initialScope: string;
  connected?: boolean;
  requests: NativeContactRequest[];
  contacts?: NativeContact[];
  suspended: boolean;
  contactSendEvent?: OmniContactSendEvent;
  wechatCache: OmniWechatCache;
  close: () => void;
  open: (thread: string, message?: string) => void;
  review: (selection: RequestSelection) => void;
  openArticle: (selection: OmniArticleSelection) => void;
  previewOfficialAccount: (result: OfficialAccountSearchResult) => void;
}) {
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState<OmniScope>(() => normalizeOmniScope(initialScope));
  const [composing, setComposing] = useState(false);
  const requestLimitsKey = `${account}\0${scope}\0${query}`;
  const [requestLimitsState, setRequestLimitsState] = useState({ key: requestLimitsKey, contacts: 15, otherPeople: 15 });
  const requestLimits = requestLimitsState.key === requestLimitsKey ? requestLimitsState : { key: requestLimitsKey, contacts: 15, otherPeople: 15 };
  const pendingPersonRefreshQueryRef = useRef<string | null>(null);
  const cardOpenedForQueryRef = useRef<string | null>(null);
  const [scopesBarEl, setScopesBarEl] = useState<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  const trimmed = query.trim();
  const queryKey = `${account}\0${scope}\0${trimmed}`;
  const lookupKey = `${account}\0${trimmed}`;

  const local = useOmniLocalSearch({ connection, account, query, scope, composing, connected });
  const wechat = useOmniWechatLookup({ connection, account, query, cache: wechatCache, connected });
  const { invalidateTarget, refreshFound } = wechat;
  const personEntry = wechat.entries.person;
  const foundPerson = personEntry.status === "found" && personEntry.payload.target === "person" ? personEntry.payload.result : null;
  const wechatTargets = useMemo(() => (composing ? [] : classifyWechatLookupTargets(query, scope)), [composing, query, scope]);
  const personTargetVisible = wechatTargets.includes("person");

  // Keep the active scope pill scrolled into view once the dialog portal mounts
  // (for example on phone widths or when opening Favorites / Official accounts / Other people).
  useEffect(() => {
    if (!scopesBarEl) return;
    scrollActiveScopeIntoView(scopesBarEl);
    if (typeof requestAnimationFrame !== "function") return;
    const frame = requestAnimationFrame(() => scrollActiveScopeIntoView(scopesBarEl));
    return () => cancelAnimationFrame(frame);
  }, [scope, scopesBarEl]);

  const filteredRequests = useMemo(() => {
    const folded = trimmed.toLowerCase();
    return requests.filter(
      (request) =>
        (scope === "all" || (scope === "contacts" && request.isContact) || (scope === "otherPeople" && !request.isContact)) &&
        (!folded || `${request.displayName} ${request.peerId} ${request.history.map((entry) => entry.message).join(" ")}`.toLowerCase().includes(folded)),
    );
  }, [requests, scope, trimmed]);

  const contactsLimit = requestLimits.contacts;
  const otherPeopleLimit = requestLimits.otherPeople;
  const visibleRequests = useMemo(
    () => [
      ...filteredRequests.filter((request) => requestKind(request) === "contacts").slice(0, contactsLimit),
      ...filteredRequests.filter((request) => requestKind(request) === "otherPeople").slice(0, otherPeopleLimit),
    ],
    [filteredRequests, contactsLimit, otherPeopleLimit],
  );

  const merged = useMemo(
    () =>
      mergeOmniHits(
        local.hits,
        local.stale ? [] : visibleRequests,
        (request): LocalHit => ({
          id: request.peerId,
          name: request.displayName,
          subtitle: requestLabel(request),
          kind: requestKind(request),
          request,
        }),
      ),
    [local.hits, local.stale, visibleRequests],
  );

  function sectionHits(kind: LocalSectionKind): LocalHit[] {
    const items = merged.filter((hit) => hit.kind === kind);
    return kind === "otherPeople" ? [...items].sort((a, b) => compareContactLabels(a.name, b.name, a.id, b.id)) : items;
  }

  function sectionHasError(kind: LocalSectionKind): boolean {
    return SECTION_SOURCES[kind].some((source) => Boolean(local.pages[source]?.error));
  }

  function sectionHasCursor(kind: LocalSectionKind): boolean {
    return SECTION_SOURCES[kind].some((source) => Boolean(local.pages[source]?.nextCursor));
  }

  function sectionHasMore(kind: LocalSectionKind): boolean {
    return (
      SECTION_SOURCES[kind].some((source) => Boolean(local.pages[source]?.nextCursor || local.pages[source]?.error)) ||
      ((kind === "contacts" || kind === "otherPeople") && filteredRequests.filter((request) => requestKind(request) === kind).length > requestLimits[kind])
    );
  }

  function sectionLoading(kind: LocalSectionKind): boolean {
    return SECTION_SOURCES[kind].some((source) => Boolean(local.pages[source]?.loading));
  }

  function sectionNeedsScanOlder(kind: LocalSectionKind): boolean {
    return SECTION_SOURCES[kind].some((source) => local.pages[source]?.scanComplete === false && Boolean(local.pages[source]?.nextCursor));
  }

  function loadMoreSection(kind: LocalSectionKind) {
    for (const source of SECTION_SOURCES[kind]) {
      if (local.pages[source]?.nextCursor || local.pages[source]?.error) {
        local.readMore(source);
      }
    }
    if (kind === "contacts" || kind === "otherPeople") {
      setRequestLimitsState((current) => {
        const base = current.key === requestLimitsKey ? current : { key: requestLimitsKey, contacts: 15, otherPeople: 15 };
        return { ...base, [kind]: base[kind] + 15 };
      });
    }
    inputRef.current?.focus();
  }

  const openContactDetails = (hit: LocalHit) => {
    pendingPersonRefreshQueryRef.current = null;
    cardOpenedForQueryRef.current = null;
    if (hit.request) review({ request: hit.request });
    else review({ contact: { id: hit.id, displayName: hit.name } });
  };

  const activateLocalHit = (hit: LocalHit) => {
    if (local.stale) return;
    if (hit.request && !hit.request.isContact) {
      pendingPersonRefreshQueryRef.current = null;
      cardOpenedForQueryRef.current = null;
      review({ request: hit.request });
      return;
    }
    // A ClawBot is no friend, but has a chat to open and no contact card.
    if (hit.kind === "otherPeople" && !isClawBotChat(hit.id)) {
      openContactDetails(hit);
      return;
    }
    if (hit.kind === "favorites" && hit.favorite) {
      close();
      router.push({ name: "favorite", ...here, favorite: String(hit.favorite.id) });
      return;
    }
    if (hit.kind === "moments" && hit.moment) {
      close();
      router.push({ name: "moment-detail", ...here, postId: hit.moment.id });
      return;
    }
    if (hit.kind === "officialAccounts") {
      close();
      router.push({ name: "official-account", ...here, officialAccount: hit.id });
      return;
    }
    if (hit.kind === "articles" && hit.article) {
      const selected = hit.article;
      close();
      if (selected.item.articleReadable) {
        openArticle(selected);
      } else {
        const safeUrl = selected.item.url ? webAddress(selected.item.url) : null;
        if (safeUrl) {
          if (desktop) {
            void desktopInvoke("plugin:opener|open_url", { url: safeUrl }).catch(() => open(selected.accountId, selected.messageId));
          } else {
            window.open(safeUrl, "_blank", "noopener,noreferrer");
          }
        } else {
          open(selected.accountId, selected.messageId);
        }
      }
      return;
    }
    close();
    open(hit.thread ?? hit.id, hit.kind === "messages" ? hit.id : undefined);
  };

  const selectWechatPerson = (result: NativeContactSearch) => {
    if (result.contactId) {
      close();
      open(result.contactId);
    } else if (result.request) {
      pendingPersonRefreshQueryRef.current = lookupKey;
      cardOpenedForQueryRef.current = lookupKey;
      review({ request: result.request });
    } else {
      pendingPersonRefreshQueryRef.current = lookupKey;
      cardOpenedForQueryRef.current = lookupKey;
      review({ discovery: result });
    }
  };

  const selectWechatOfficialAccount = (result: OfficialAccountSearchResult) => {
    if (result.followed && result.existingAccountId) {
      close();
      router.push({ name: "official-account", ...here, officialAccount: result.existingAccountId });
      return;
    }
    close();
    previewOfficialAccount(result);
  };

  const visibleSections = LOCAL_SECTION_ORDER.filter((kind) => {
    if (scope !== "all" && scope !== kind) return false;
    if (local.stale) return sectionHits(kind).length > 0;
    if (scope === "all") {
      return sectionHits(kind).length > 0 || sectionHasError(kind) || sectionHasCursor(kind);
    }
    return sectionHits(kind).length > 0 || sectionLoading(kind) || sectionHasMore(kind);
  });

  const selectableValues = useMemo(() => {
    const values: string[] = [];
    if (!local.stale) {
      for (const kind of visibleSections) {
        const items = merged.filter((hit) => hit.kind === kind);
        const ordered = kind === "otherPeople" ? [...items].sort((a, b) => compareContactLabels(a.name, b.name, a.id, b.id)) : items;
        const rendered = scope === "all" ? ordered.slice(0, ALL_SCOPE_SECTION_CAP) : ordered;
        for (const hit of rendered) values.push(`${kind}:${hit.id}`);
      }
    }
    for (const target of wechatTargets) {
      const entry = wechat.entries[target];
      if (entry.status === "idle") values.push(`wechat:${target}:find`);
      else if (entry.status === "found") values.push(`wechat:${target}:found`);
    }
    return values;
  }, [local.stale, visibleSections, merged, scope, wechatTargets, wechat.entries]);

  const selection = useOmniCommandSelection({
    queryKey,
    pending: local.pending,
    selectableValues,
    wechatEntries: wechat.entries,
  });
  const selectionValueRef = useRef(selection.value);
  selectionValueRef.current = selection.value;
  const trackPersonRefreshSelection = useCallback(() => {
    if (selectionValueRef.current === "wechat:person:found") {
      selection.trackWechatLookup("person");
    }
  }, [selection.trackWechatLookup]);

  useOmniPersonSync({
    connection,
    account,
    requests,
    contacts,
    foundPerson,
    lookupKey,
    personTargetVisible,
    suspended,
    contactSendEvent,
    pendingPersonRefreshQueryRef,
    cardOpenedForQueryRef,
    onRefreshStart: trackPersonRefreshSelection,
    refreshFound,
    invalidateTarget,
  });

  // Return focus to the search input whenever a disappearing button (`See all`,
  // `Cancel`, `Try again`) unmounts so arrow keys keep working immediately.
  const selectScopeAndFocus = (nextScope: OmniScope) => {
    setScope(nextScope);
    inputRef.current?.focus();
  };

  const triggerWechatLookup = (target: WechatLookupTarget) => {
    selection.trackWechatLookup(target);
    wechat.lookup(target);
    inputRef.current?.focus();
  };

  const cancelWechatLookup = (target: WechatLookupTarget) => {
    wechat.cancel(target);
    inputRef.current?.focus();
  };

  const retryLocalSource = (source: Parameters<typeof local.readMore>[0]) => {
    local.readMore(source);
    inputRef.current?.focus();
  };

  const hasAnyError = Object.values(local.pages).some((page) => Boolean(page?.error));
  const scopeUnsupported =
    scope !== "all" && Boolean(LOCAL_SCOPE_MIN_HUB_VERSION[scope]) && SECTION_SOURCES[scope].some((source) => Boolean(local.pages[source]?.unsupported));
  const needsQueryForScope = !trimmed && (scope === "messages" || scope === "favorites" || scope === "moments" || scope === "otherPeople");
  const showLocalEmptyAboveWechat =
    visibleSections.length === 0 &&
    !merged.length &&
    !local.anyLoading &&
    !local.pending &&
    !hasAnyError &&
    !scopeUnsupported &&
    !needsQueryForScope &&
    wechatTargets.length > 0;
  const showFullEmpty =
    visibleSections.length === 0 && !merged.length && !local.anyLoading && !local.pending && !hasAnyError && !scopeUnsupported && wechatTargets.length === 0;

  return (
    <Command.Dialog
      open={!suspended}
      onOpenChange={(value) => {
        if (!value) close();
      }}
      value={selection.value}
      onValueChange={selection.onValueChange}
      onKeyDown={selection.onDialogKeyDown}
      label={t("contactsUi.searchEverything")}
      contentClassName="omni-search"
      overlayClassName="omni-overlay"
      shouldFilter={false}
    >
      <div className="omni-input">
        <Icon name="search" />
        <Command.Input
          ref={inputRef}
          aria-label={t("contactsUi.searchEverything")}
          placeholder={t("contactsUi.searchPlaceholder")}
          value={query}
          onValueChange={setQuery}
          onCompositionStart={() => setComposing(true)}
          onCompositionEnd={() => setComposing(false)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && (composing || event.nativeEvent.isComposing || event.keyCode === 229)) {
              event.preventDefault();
              event.stopPropagation();
            }
          }}
        />
        {local.anyLoading && <Spinner size="xs" />}
        {query.length > 0 && (
          <CloseButton
            size="xs"
            shape="circle"
            label={t("omniSearch.clearQuery")}
            title={false}
            onKeyDown={stopButtonCommandKey}
            onClick={() => {
              setQuery("");
              inputRef.current?.focus();
            }}
          />
        )}
        <button type="button" className="omni-esc-btn" onKeyDown={stopButtonCommandKey} onClick={close} aria-label={t("contactsUi.close")}>
          Esc
        </button>
      </div>

      <div ref={setScopesBarEl} className="omni-scopes-bar" role="toolbar" aria-label={t("omniSearch.filterScope")} onKeyDown={stopButtonCommandKey}>
        <button type="button" className="omni-scope-pill" aria-pressed={scope === "all"} onClick={() => setScope("all")}>
          {scopeLabel("all")}
        </button>
        <HorizontalScroller
          className="filter-track"
          scrollLeftLabel={t("omniSearch.scrollScopesLeft")}
          scrollRightLabel={t("omniSearch.scrollScopesRight")}
          scrollStep={scopeScrollStep}
        >
          {SCROLLABLE_OMNI_SCOPES.map((item) => (
            <button key={item} type="button" className="omni-scope-pill" aria-pressed={scope === item} onClick={() => setScope(item)}>
              {scopeLabel(item)}
            </button>
          ))}
        </HorizontalScroller>
      </div>

      <Command.List
        aria-busy={local.anyLoading || undefined}
        onKeyDown={stopButtonCommandKey}
        onPointerMoveCapture={selection.onListPointerMove}
        onPointerMove={selection.clearListPointerInteraction}
        onClickCapture={selection.onListClick}
        onClick={selection.clearListPointerInteraction}
      >
        <OmniLocalSections
          connection={connection}
          account={account}
          here={here}
          scope={scope}
          trimmed={trimmed}
          stale={local.stale}
          visibleSections={visibleSections}
          scopeLabel={scopeLabel}
          sectionHits={sectionHits}
          sectionHasMore={sectionHasMore}
          sectionLoading={sectionLoading}
          sectionNeedsScanOlder={sectionNeedsScanOlder}
          pages={local.pages}
          favoritesCoverage={local.favoritesCoverage}
          momentsCoverage={local.momentsCoverage}
          onSelectScope={selectScopeAndFocus}
          onActivateHit={activateLocalHit}
          onDetailsHit={openContactDetails}
          onOpenChat={(id) => {
            close();
            open(id);
          }}
          onOpenOfficialAccount={(id) => {
            close();
            router.push({ name: "official-account", ...here, officialAccount: id });
          }}
          onLoadMoreSection={loadMoreSection}
          onRetrySource={retryLocalSource}
          onClose={close}
        />

        {showLocalEmptyAboveWechat && <div className="omni-local-empty">{t("omniSearch.noSavedMatches")}</div>}

        <OmniWechatSection
          query={trimmed}
          targets={wechatTargets}
          entries={wechat.entries}
          cooldownRemaining={wechat.cooldownRemaining}
          onLookup={triggerWechatLookup}
          onCancel={cancelWechatLookup}
          onSelectPerson={selectWechatPerson}
          onSelectOfficialAccount={selectWechatOfficialAccount}
        />

        {showFullEmpty && (
          <Command.Empty>{needsQueryForScope ? t("omniSearch.typeToSearchScope", { scope: scopeLabel(scope) }) : t("main.noMatches")}</Command.Empty>
        )}
      </Command.List>

      <div className="omni-foot" aria-hidden="true">
        <span className="omni-foot-keys">
          <span>
            <kbd>↑↓</kbd> {t("omniSearch.keyNavigate")}
          </span>
          <span>
            <kbd>↵</kbd> {t("omniSearch.keyOpen")}
          </span>
          <span>
            <kbd>Esc</kbd> {t("contactsUi.close")}
          </span>
        </span>
      </div>
    </Command.Dialog>
  );
}
