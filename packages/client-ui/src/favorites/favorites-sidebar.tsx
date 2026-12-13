import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Bookmark,
  ChevronDown,
  ChevronRight,
  FileText,
  Grid2x2,
  Image,
  Link2,
  MapPin,
  MessageSquare,
  Mic,
  Music,
  Pencil,
  Plus,
  Radio,
  RefreshCw,
  Search,
  StickyNote,
  Tag,
  Trash2,
  Video,
  X,
} from "lucide-react";
import type { FavoriteTag, FavoriteType } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import type { LocalHubStatus } from "../desktop.ts";
import { t } from "../i18n.ts";
import { InfiniteScrollSentinel } from "../infinite-scroll.tsx";
import { PullToRefreshIndicator, usePullToRefresh } from "../pull-to-refresh.tsx";
import { router } from "../router.ts";
import type { Account, SessionState } from "../session.ts";
import { CloseButton, Icon } from "../ui.tsx";
import {
  FAVORITE_FILTER_PILLS,
  FavoriteActionError,
  favoriteDisplaySubtitle,
  favoriteDisplayTitle,
  favoriteFilterLabel,
  formatFavoriteShortDate,
  formatQuotaBytes,
  matchesFavoriteFilter,
  matchesLocalSearch,
  type FavoriteFilterId,
} from "./favorites-helpers.ts";
import { ConfirmFavoriteActionDialog, CreateTagDialog, RenameTagDialog } from "./favorite-tags-popover.tsx";
import { FavoriteSidebarThumb } from "./favorite-sidebar-thumb.tsx";
import type { FavoritesState } from "./use-favorites.ts";
import "../primitives/spinner.css";
import "./favorites-sidebar.css";

export function FavoriteTypeIcon({ type, size = 15 }: { type: FavoriteType; size?: number }) {
  switch (type) {
    case "note":
      return <StickyNote size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "link":
      return <Link2 size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "image":
      return <Image size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "video":
    case "sight":
      return <Video size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "file":
      return <FileText size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "voice":
      return <Mic size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "location":
      return <MapPin size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "chat_history":
      return <MessageSquare size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "music":
      return <Music size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "mini_program":
      return <Grid2x2 size={size} strokeWidth={1.75} aria-hidden="true" />;
    case "channels":
      return <Radio size={size} strokeWidth={1.75} aria-hidden="true" />;
    default:
      return <Bookmark size={size} strokeWidth={1.75} aria-hidden="true" />;
  }
}

function FavoritesFilterStrip({ selected, onChange }: { selected: FavoriteFilterId; onChange: (filter: FavoriteFilterId) => void }) {
  const track = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const chips = useRef<HTMLDivElement>(null);
  const [overflow, setOverflow] = useState(false);
  const [edges, setEdges] = useState({ start: true, end: true });

  const updateEdges = useCallback(() => {
    const list = scroller.current;
    if (!list) return;
    const start = list.scrollLeft < 1;
    const end = list.scrollWidth - list.clientWidth - list.scrollLeft < 1;
    setEdges((current) => (current.start === start && current.end === end ? current : { start, end }));
  }, []);

  useEffect(() => {
    const container = track.current;
    const row = chips.current;
    const list = scroller.current;
    if (!container || !row || !list) return;
    const observer = new ResizeObserver(() => {
      setOverflow(row.offsetWidth > container.clientWidth);
      updateEdges();
    });
    observer.observe(container);
    observer.observe(row);
    observer.observe(list);
    return () => observer.disconnect();
  }, [updateEdges]);

  function scrollByDir(direction: -1 | 1) {
    const list = scroller.current;
    if (!list) return;
    list.scrollBy({
      left: direction * Math.max(120, list.clientWidth * 0.75),
      behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth",
    });
  }

  return (
    <div className="conversation-filters fav-filters" role="toolbar" aria-label={t("favorites.filterByType")}>
      <button type="button" className="filter-chip" aria-pressed={selected === "all"} onClick={() => onChange("all")}>
        {favoriteFilterLabel("all")}
      </button>
      <div className="filter-track" ref={track}>
        {overflow && (
          <button
            type="button"
            className="filter-scroll previous"
            aria-label={t("favorites.scrollFiltersLeft")}
            disabled={edges.start}
            onClick={() => scrollByDir(-1)}
          >
            <Icon name="chevron" />
          </button>
        )}
        <div className="filter-scroller" data-can-scroll-left={!edges.start} data-can-scroll-right={!edges.end} ref={scroller} onScroll={updateEdges}>
          <div className="filter-chips" ref={chips}>
            {FAVORITE_FILTER_PILLS.slice(1).map((id) => (
              <button key={id} type="button" className="filter-chip" aria-pressed={selected === id} onClick={() => onChange(selected === id ? "all" : id)}>
                {favoriteFilterLabel(id)}
              </button>
            ))}
          </div>
        </div>
        {overflow && (
          <button type="button" className="filter-scroll" aria-label={t("favorites.scrollFiltersRight")} disabled={edges.end} onClick={() => scrollByDir(1)}>
            <Icon name="chevron" />
          </button>
        )}
      </div>
    </div>
  );
}

/** Two-pane Favorites sidebar: header, search, type pills, collapsible tags, list and quota bar. */
export function FavoritesSidebar({
  connection,
  state,
  account,
  simulator,
  here,
  selectedId,
  favorites,
  localHubBanner,
  localHubStatus,
  setFocusTroubleshoot,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  simulator: boolean;
  here: { server: string; account: string };
  selectedId: number | null;
  favorites: FavoritesState;
  localHubBanner: string | null;
  localHubStatus: LocalHubStatus | null;
  setFocusTroubleshoot: (focus: boolean) => void;
}) {
  const [tagsOpen, setTagsOpen] = useState(true);
  const [creatingTag, setCreatingTag] = useState(false);
  const [renamingTag, setRenamingTag] = useState<FavoriteTag | null>(null);
  const [deletingTag, setDeletingTag] = useState<FavoriteTag | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pull = usePullToRefresh({
    containerRef: scrollRef,
    refreshing: favorites.refreshing,
    disabled: favorites.loading && favorites.items.length === 0,
    onRefresh: favorites.refresh,
  });

  const visibleItems = useMemo(
    () =>
      favorites.items.filter(
        (item) => matchesFavoriteFilter(item, favorites.filter) && matchesLocalSearch(item, favorites.searchQuery, favorites.detailsById[item.id]),
      ),
    [favorites.items, favorites.filter, favorites.searchQuery, favorites.detailsById],
  );

  const activeTag = favorites.selectedTagId != null ? favorites.tags.find((tag) => tag.id === favorites.selectedTagId) : undefined;
  const quotaPercent =
    favorites.usage && favorites.usage.totalBytes > 0 ? Math.min(100, Math.max(0, (favorites.usage.usedBytes / favorites.usage.totalBytes) * 100)) : 0;

  return (
    <aside className="sidebar fav-sidebar">
      <div className="side-head fav-side-head">
        <div className="eyebrow">{account?.alias || "AgentWechat"}</div>
        <div className="title-row fav-title-row">
          <h1>{t("favorites.title")}</h1>
          <div className="fav-title-actions">
            <button
              type="button"
              className={`fav-refresh-btn${favorites.refreshing ? " is-spinning" : ""}`}
              aria-label={t("main.refresh")}
              title={t("main.refresh")}
              disabled={favorites.refreshing}
              onClick={() => void favorites.refresh()}
            >
              <RefreshCw size={14} strokeWidth={1.9} aria-hidden="true" />
            </button>
            <button type="button" className="fav-new-btn" onClick={() => router.push({ name: "favorite-new", ...here })}>
              <Plus size={14} strokeWidth={2.2} aria-hidden="true" />
              <span>{t("favorites.newNoteShort")}</span>
            </button>
          </div>
        </div>
        <div className="search fav-search">
          <Search size={15} strokeWidth={1.8} aria-hidden="true" />
          <input
            type="search"
            value={favorites.searchQuery}
            placeholder={t("favorites.filterPlaceholder")}
            aria-label={t("favorites.filterPlaceholder")}
            onChange={(event) => favorites.setSearchQuery(event.target.value)}
          />
          {favorites.searchQuery && (
            <CloseButton
              size="xs"
              shape="circle"
              className="fav-search-clear"
              label={t("favorites.clearFilter")}
              title={false}
              onClick={() => favorites.setSearchQuery("")}
            />
          )}
        </div>
        <FavoritesFilterStrip selected={favorites.filter} onChange={favorites.setFilter} />
      </div>

      <div ref={scrollRef} className="fav-sidebar-scroll pull-to-refresh-container">
        <PullToRefreshIndicator
          pullDistance={pull.pullDistance}
          phase={pull.phase}
          refreshing={pull.refreshing}
          error={favorites.refreshError}
          onRetry={() => void favorites.refresh()}
          retryLabel={t("favorites.retry")}
          compact
        />
        <section className="fav-tags-section" aria-label={t("favorites.tagsHeading")}>
          <div className="fav-section-bar">
            <button type="button" className="fav-section-toggle" aria-expanded={tagsOpen} onClick={() => setTagsOpen((current) => !current)}>
              {tagsOpen ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
              <span>{t("favorites.tagsHeading")}</span>
              {favorites.tags.length > 0 && <span className="fav-section-count">{favorites.tags.length}</span>}
            </button>
            <button
              type="button"
              className="fav-section-add"
              aria-label={t("favorites.newTagTitle")}
              title={favorites.items.length === 0 ? t("favorites.newTagNeedsItem") : t("favorites.newTagTitle")}
              disabled={favorites.items.length === 0}
              onClick={() => setCreatingTag(true)}
            >
              <Plus size={13} strokeWidth={2} aria-hidden="true" />
            </button>
          </div>
          {tagsOpen && (
            <div className="fav-tag-list">
              {favorites.tags.length === 0 ? (
                <p className="fav-tag-empty">{t("favorites.noTagsYet")}</p>
              ) : (
                favorites.tags.map((tag) => {
                  const active = favorites.selectedTagId === tag.id;
                  return (
                    <div key={tag.id} className={`fav-tag-row ${active ? "active" : ""}`}>
                      <button type="button" className="fav-tag-select" aria-pressed={active} onClick={() => favorites.setSelectedTagId(active ? null : tag.id)}>
                        <Tag size={12} aria-hidden="true" />
                        <span className="fav-tag-name">{tag.name}</span>
                        <span className="fav-tag-count">{tag.itemCount}</span>
                      </button>
                      <div className="fav-tag-actions">
                        <button
                          type="button"
                          className="fav-tag-icon-btn"
                          aria-label={t("favorites.renameTagFor", { name: tag.name })}
                          title={t("favorites.renameTagTitle")}
                          onClick={() => setRenamingTag(tag)}
                        >
                          <Pencil size={12} aria-hidden="true" />
                        </button>
                        <button
                          type="button"
                          className="fav-tag-icon-btn danger"
                          aria-label={t("favorites.deleteTagFor", { name: tag.name })}
                          title={t("favorites.deleteTagTitle")}
                          onClick={() => setDeletingTag(tag)}
                        >
                          <Trash2 size={12} aria-hidden="true" />
                        </button>
                      </div>
                    </div>
                  );
                })
              )}
            </div>
          )}
        </section>

        <section className="fav-items-section" aria-label={t("favorites.itemsHeading")}>
          <div className="fav-items-head">
            <span>{t("favorites.itemsCount", { count: visibleItems.length })}</span>
            {activeTag && (
              <button type="button" className="fav-active-tag-clear" onClick={() => favorites.setSelectedTagId(null)}>
                <span>{activeTag.name}</span>
                <X size={11} aria-hidden="true" />
              </button>
            )}
          </div>

          {favorites.loading && favorites.items.length === 0 ? (
            <div className="fav-list-skeleton" role="status" aria-label={t("favorites.loadingList")}>
              <div className="fav-shimmer-row" />
              <div className="fav-shimmer-row" />
              <div className="fav-shimmer-row" />
            </div>
          ) : visibleItems.length === 0 ? (
            <p className="no-results fav-no-results">
              {favorites.searchQuery || favorites.filter !== "all" || favorites.selectedTagId != null
                ? t("favorites.noMatchingItems")
                : t("favorites.noItemsInList")}
            </p>
          ) : (
            <div className="fav-list">
              {visibleItems.map((item) => {
                const detail = favorites.detailsById[item.id];
                const selected = selectedId === item.id;
                const title = favoriteDisplayTitle(item, detail);
                const subtitle = favoriteDisplaySubtitle(item, detail);
                const dateLabel = formatFavoriteShortDate(item.createdAt ?? item.updatedAt);
                return (
                  <button
                    key={item.id}
                    type="button"
                    className={`fav-row ${selected ? "selected" : ""} ${item.status === "pending" ? "pending" : ""}`}
                    aria-current={selected ? "page" : undefined}
                    onClick={() => {
                      favorites.clearNotice();
                      router.push({ name: "favorite", ...here, favorite: String(item.id) });
                    }}
                  >
                    <FavoriteSidebarThumb connection={connection} account={here.account} item={item} detail={detail} ensureDetail={favorites.ensureDetail} />
                    <span className="fav-row-copy">
                      <span className="fav-row-top">
                        <strong className="fav-row-title">{title}</strong>
                        {dateLabel && <time className="fav-row-date">{dateLabel}</time>}
                      </span>
                      {item.status === "pending" ? (
                        <span className="fav-row-shimmer" aria-hidden="true" />
                      ) : (
                        subtitle && <span className="fav-row-preview">{subtitle}</span>
                      )}
                      {item.tags.length > 0 && (
                        <span className="fav-row-tags">
                          {item.tags.slice(0, 2).map((tag) => (
                            <span key={tag.id} className="fav-row-tag">
                              {tag.name ?? `#${tag.id}`}
                            </span>
                          ))}
                        </span>
                      )}
                    </span>
                  </button>
                );
              })}
            </div>
          )}
          <InfiniteScrollSentinel
            hasMore={Boolean(favorites.nextCursor)}
            cursor={favorites.nextCursor}
            loading={favorites.loadingMore}
            error={favorites.loadMoreError}
            onLoadMore={favorites.loadMore}
            loadingLabel={t("favorites.loadingMore")}
            retryLabel={t("favorites.retry")}
            compact
          />
        </section>
      </div>

      {favorites.usage && (
        <section className="fav-quota" aria-label={t("favorites.cloudStorage")}>
          <div className="fav-quota-top">
            <span className="fav-quota-text">
              {t("favorites.quotaSummary", {
                used: formatQuotaBytes(favorites.usage.usedBytes),
                total: formatQuotaBytes(favorites.usage.totalBytes),
              })}
            </span>
          </div>
          <div
            className="fav-quota-bar"
            role="progressbar"
            aria-valuenow={Math.round(quotaPercent)}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-label={t("favorites.cloudStorage")}
          >
            <div className="fav-quota-fill" style={{ width: `${quotaPercent}%` }} />
          </div>
        </section>
      )}

      <div className="side-footer">
        {localHubBanner ? (
          <button
            type="button"
            className="side-footer-action"
            onClick={() => {
              setFocusTroubleshoot(true);
              router.push({ name: "settings", ...here });
            }}
          >
            <i className="status-dot off" />
            {localHubStatus?.state === "starting"
              ? t("main.localHubFooterStarting")
              : localHubStatus?.state === "official_conflict"
                ? t("main.localHubFooterOfficial")
                : t("main.localHubFooterStopped")}
          </button>
        ) : (
          <span>
            <i className={`status-dot ${!state.connected ? "off" : ""}`} />
            {state.connected ? t("main.agentWechatHubConnected") : state.reconnecting ? t("main.reconnectingLiveUpdates") : t("main.connectingAgentWechatHub")}
          </span>
        )}
        {simulator && <span className="sim-label">{t("main.simulator")}</span>}
      </div>

      {creatingTag && (
        <CreateTagDialog
          allTags={favorites.tags}
          items={favorites.items}
          detailsById={favorites.detailsById}
          defaultItemId={selectedId}
          onCreate={async (itemId, name) => {
            await favorites.updateItemTags(itemId, { addTags: [name] });
          }}
          onClose={() => setCreatingTag(false)}
        />
      )}
      {renamingTag && (
        <RenameTagDialog
          tag={renamingTag}
          allTags={favorites.tags}
          onRename={async (tagId, name) => {
            const reply = await favorites.renameTag(tagId, name);
            if (reply.outcome !== "applied") {
              throw new FavoriteActionError(reply.outcome === "unconfirmed" ? t("favorites.changeUnconfirmed") : t("favorites.changeRefused"));
            }
          }}
          onClose={() => setRenamingTag(null)}
        />
      )}
      {deletingTag && (
        <ConfirmFavoriteActionDialog
          title={t("favorites.deleteTagConfirmTitle", { name: deletingTag.name })}
          description={t("favorites.deleteTagConfirmBody")}
          confirmLabel={t("favorites.deleteTagConfirmButton")}
          onConfirm={async () => {
            const reply = await favorites.deleteTag(deletingTag.id);
            if (reply.outcome !== "applied") {
              throw new FavoriteActionError(reply.outcome === "unconfirmed" ? t("favorites.changeUnconfirmed") : t("favorites.changeRefused"));
            }
          }}
          onClose={() => setDeletingTag(null)}
        />
      )}
    </aside>
  );
}
