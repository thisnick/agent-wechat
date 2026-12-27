import type { Moment, MomentNotice, NativeContact } from "@agent-wechat/shared";
import { AlertCircle, Bell, CheckCheck, FileText, ImageOff, Link2, MessageSquare } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { InfiniteScrollSentinel } from "../infinite-scroll.tsx";
import { PlayBadge } from "../primitives/play-badge.tsx";
import { PullToRefreshIndicator, usePullToRefresh } from "../pull-to-refresh.tsx";
import type { Account } from "../session.ts";
import { usePeople } from "../session-people.ts";
import { useVisible } from "../visible.tsx";
import { useMomentComposer } from "./moment-composer-context.tsx";
import { isMomentNotFoundError } from "./moment-errors.ts";
import { formatMomentTime, resolveMomentAuthor } from "./moment-helpers.ts";
import { useMomentMedia } from "./moment-media.tsx";
import { NoticeKindIcon, renderNoticeCopy } from "./moment-notice-copy.tsx";
import { MomentsTopbar } from "./moments-topbar.tsx";
import type { MomentNoticesHandle } from "./use-moment-notices.ts";

type CachedPost = Moment | "missing";

const POST_CACHE_MAX = 200;
const POST_FETCH_BATCH = 4;
const NOTICE_SKELETON_ROWS = ["row-1", "row-2", "row-3", "row-4"] as const;

/** Lazily loads and caches referenced Moments posts (deduplicated per `momentId`) for notice thumbnails. */
function useNoticePosts(connection: Connection, accountId: string, notices: readonly MomentNotice[]): ReadonlyMap<string, CachedPost> {
  const [posts, setPosts] = useState<Map<string, CachedPost>>(() => new Map());
  const postsRef = useRef(posts);
  postsRef.current = posts;
  const inFlightRef = useRef<Set<string>>(new Set());
  const scopeRef = useRef({ connection, accountId });

  const momentIdsKey = useMemo(() => {
    const unique = new Set<string>();
    for (const notice of notices) unique.add(notice.momentId);
    return [...unique].join("\0");
  }, [notices]);

  useEffect(() => {
    const scopeChanged = scopeRef.current.connection !== connection || scopeRef.current.accountId !== accountId;
    if (scopeChanged) {
      scopeRef.current = { connection, accountId };
      postsRef.current = new Map();
      inFlightRef.current = new Set();
      setPosts(new Map());
    }
    if (!momentIdsKey) return;
    const ids = momentIdsKey.split("\0").filter((id) => id && !postsRef.current.has(id) && !inFlightRef.current.has(id));
    if (ids.length === 0) return;

    const abort = new AbortController();
    for (const id of ids) inFlightRef.current.add(id);

    void (async () => {
      try {
        for (let offset = 0; offset < ids.length; offset += POST_FETCH_BATCH) {
          if (abort.signal.aborted) return;
          const chunk = ids.slice(offset, offset + POST_FETCH_BATCH);
          const resolved = await Promise.all(
            chunk.map(async (id): Promise<[string, CachedPost | null]> => {
              try {
                const post = await connection.session.client.moment(accountId, id, { signal: abort.signal });
                return [id, post.deleted ? "missing" : post];
              } catch (error) {
                return [id, isMomentNotFoundError(error) ? "missing" : null];
              }
            }),
          );
          if (abort.signal.aborted) return;
          setPosts((prev) => {
            const next = new Map(prev);
            for (const [id, value] of resolved) {
              if (value !== null) next.set(id, value);
              inFlightRef.current.delete(id);
            }
            while (next.size > POST_CACHE_MAX) {
              const oldest = next.keys().next().value;
              if (oldest === undefined) break;
              next.delete(oldest);
            }
            return next;
          });
        }
      } finally {
        for (const id of ids) inFlightRef.current.delete(id);
      }
    })();

    return () => {
      abort.abort();
      for (const id of ids) inFlightRef.current.delete(id);
    };
  }, [connection, accountId, momentIdsKey]);

  return posts;
}

/** Moments Notifications screen: filter (`All` | `Unread`), mark-all-read + sync popover, and paginated notice rows. */
export function MomentsNotices({
  connection,
  accountId,
  contacts,
  account,
  notices,
  feedHasUnread = false,
  onOpenFeed,
  onOpenOwnAlbum,
  onOpenNotices,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  contacts: readonly NativeContact[];
  account: Account | undefined;
  notices: MomentNoticesHandle;
  feedHasUnread?: boolean;
  onOpenFeed: () => void;
  onOpenOwnAlbum: () => void;
  onOpenNotices: () => void;
  onOpenDetail: (postId: string) => void;
}) {
  const ownUsername = account?.ownUsername ?? "";
  const composer = useMomentComposer();
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pull = usePullToRefresh({
    containerRef: scrollRef,
    refreshing: notices.refreshing,
    disabled: notices.loading && notices.items.length === 0,
    onRefresh: notices.refresh,
  });
  const loadList = notices.loadList;
  const initialFilter = useRef(notices.filter);

  useEffect(() => {
    void loadList(initialFilter.current);
  }, [loadList]);

  const postsById = useNoticePosts(connection, accountId, notices.items);
  const canMarkRead = !notices.markingRead && (notices.unreadCount > 0 || Boolean(notices.markReadError) || Boolean(notices.remoteSyncWarning));
  const handleRefreshClick = () => {
    void notices.refresh();
  };

  return (
    <div className="moments-view">
      <MomentsTopbar
        mode={{
          kind: "tabs",
          active: "notices",
          canOpenAlbum: Boolean(ownUsername),
          unreadCount: notices.unreadCount,
          unreadHasMore: notices.unreadHasMore,
          feedHasUnread,
          onOpenFeed,
          onOpenOwnAlbum,
          onOpenNotices,
        }}
        refreshing={notices.refreshing}
        onRefresh={handleRefreshClick}
        onNewPost={composer ? () => composer.openComposer() : undefined}
      />

      <div ref={scrollRef} className="moments-scroll pull-to-refresh-container">
        <PullToRefreshIndicator pullDistance={pull.pullDistance} phase={pull.phase} refreshing={pull.refreshing} />
        <div className="moments-column">
          <section className="moments-notices-toolbar" aria-label={t("moments.notificationsTab")}>
            <div className="moments-notices-heading">
              <h2>{t("moments.notificationsTab")}</h2>
              {notices.unreadCount > 0 && (
                <span className="moments-notices-unread-summary">
                  {notices.unreadHasMore
                    ? t("moments.noticesUnreadCountMore", { count: notices.unreadCount })
                    : t("moments.noticesUnreadCount", { count: notices.unreadCount })}
                </span>
              )}
            </div>

            <div className="moments-notices-actions">
              <fieldset className="moments-notices-filter" aria-label={t("moments.noticesFilterLabel")}>
                <button
                  type="button"
                  className={`moments-notices-filter-btn${notices.filter === "all" ? " is-active" : ""}`}
                  aria-pressed={notices.filter === "all"}
                  onClick={() => notices.setFilter("all")}
                >
                  {t("moments.noticesFilterAll")}
                </button>
                <button
                  type="button"
                  className={`moments-notices-filter-btn${notices.filter === "unread" ? " is-active" : ""}`}
                  aria-pressed={notices.filter === "unread"}
                  onClick={() => notices.setFilter("unread")}
                >
                  {t("moments.noticesFilterUnread")}
                </button>
              </fieldset>

              <button type="button" className="moments-notices-mark-btn" disabled={!canMarkRead} onClick={() => void notices.markAllRead()}>
                <CheckCheck size={15} strokeWidth={1.8} aria-hidden="true" />
                <span>{notices.markingRead ? t("moments.markingAllRead") : t("moments.markAllRead")}</span>
              </button>
            </div>
          </section>

          {notices.markReadError && (
            <div className="moments-banner-error" role="alert">
              <AlertCircle size={15} aria-hidden="true" />
              <span>{notices.markReadError}</span>
              <button type="button" className="moments-retry-btn" disabled={notices.markingRead} onClick={() => void notices.markAllRead()}>
                {t("moments.retry")}
              </button>
            </div>
          )}

          {notices.remoteSyncWarning && (
            <div className="moments-notices-warning" role="status">
              <AlertCircle size={15} aria-hidden="true" />
              <span>{notices.remoteSyncWarning}</span>
              <button type="button" className="moments-retry-btn" disabled={notices.markingRead} onClick={() => void notices.markAllRead()}>
                {t("moments.retry")}
              </button>
              <button type="button" className="moments-notices-dismiss-btn" onClick={notices.dismissRemoteSyncWarning}>
                {t("moments.dismiss")}
              </button>
            </div>
          )}

          {notices.error && notices.items.length > 0 && (
            <div className="moments-banner-error" role="alert">
              <AlertCircle size={15} aria-hidden="true" />
              <span>{notices.error}</span>
              <button type="button" className="moments-retry-btn" onClick={handleRefreshClick}>
                {t("moments.retry")}
              </button>
            </div>
          )}

          {notices.loading && notices.items.length === 0 ? (
            <div className="moments-notices-card moments-notices-skeletons" role="status" aria-label={t("moments.noticesLoading")}>
              {NOTICE_SKELETON_ROWS.map((row) => (
                <div key={row} className="moments-notice-skeleton-row">
                  <span className="moments-notice-skeleton-avatar" aria-hidden="true" />
                  <div className="moments-notice-skeleton-lines" aria-hidden="true">
                    <span className="moments-notice-skeleton-line is-wide" />
                    <span className="moments-notice-skeleton-line is-short" />
                  </div>
                  <span className="moments-notice-skeleton-thumb" aria-hidden="true" />
                </div>
              ))}
            </div>
          ) : notices.error && notices.items.length === 0 ? (
            <div className="moments-state-card" role="alert">
              <AlertCircle size={24} strokeWidth={1.6} aria-hidden="true" />
              <h2>{t("moments.noticesLoadErrorTitle")}</h2>
              <p>{notices.error}</p>
              <button type="button" className="moments-btn-primary" onClick={handleRefreshClick}>
                {t("moments.retry")}
              </button>
            </div>
          ) : notices.items.length === 0 ? (
            <div className="moments-state-card">
              <Bell size={26} strokeWidth={1.5} aria-hidden="true" />
              <h2>{notices.filter === "unread" ? t("moments.noticesEmptyUnreadTitle") : t("moments.noticesEmptyTitle")}</h2>
              <p>{notices.filter === "unread" ? t("moments.noticesEmptyUnread") : t("moments.noticesEmptyAll")}</p>
            </div>
          ) : (
            <div className="moments-notices-card">
              <ul className="moments-notices-list">
                {notices.items.map((notice) => (
                  <li key={notice.id} className="moments-notice-item">
                    <MomentNoticeRow
                      connection={connection}
                      accountId={accountId}
                      notice={notice}
                      post={postsById.get(notice.momentId)}
                      contacts={contacts}
                      account={account}
                      onOpenDetail={onOpenDetail}
                    />
                  </li>
                ))}
              </ul>
            </div>
          )}

          <InfiniteScrollSentinel
            hasMore={Boolean(notices.next)}
            cursor={notices.next}
            loading={notices.loadingMore}
            error={notices.loadMoreError}
            onLoadMore={notices.loadMore}
            loadingLabel={t("moments.loadingOlder")}
            retryLabel={t("moments.retry")}
          />
        </div>
      </div>
    </div>
  );
}

function MomentNoticeRow({
  connection,
  accountId,
  notice,
  post,
  contacts,
  account,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  notice: MomentNotice;
  post: CachedPost | undefined;
  contacts: readonly NativeContact[];
  account: Account | undefined;
  onOpenDetail: (postId: string) => void;
}) {
  usePeople(connection.session, [notice.from, notice.replyTo?.user]);
  const actorName = resolveMomentAuthor(notice.from, notice.fromName, contacts, account);
  const excerpt = notice.text.trim();

  return (
    <button type="button" className={`moments-notice-row${notice.unread ? " is-unread" : ""}`} onClick={() => onOpenDetail(notice.momentId)}>
      <span className="moments-notice-dot" aria-hidden="true" />
      <span className="moments-notice-avatar">
        <HubAvatar connection={connection} account={accountId} username={notice.from} name={actorName} />
      </span>
      <span className="moments-notice-body">
        <span className="moments-notice-copy">{renderNoticeCopy(notice, contacts, account)}</span>
        {excerpt && <span className="moments-notice-excerpt">{emojiText(excerpt)}</span>}
        <span className="moments-notice-meta">
          <NoticeKindIcon kind={notice.kind} size={12} />
          <time>{formatMomentTime(notice.at)}</time>
        </span>
      </span>
      <NoticeThumbnail connection={connection} accountId={accountId} post={post} />
    </button>
  );
}

function NoticeThumbnail({ connection, accountId, post }: { connection: Connection; accountId: string; post: CachedPost | undefined }) {
  const { element, visible } = useVisible<HTMLSpanElement>();
  const cover = post && post !== "missing" ? post.media[0] : undefined;
  const media = useMomentMedia(connection, accountId, post && post !== "missing" ? post.id : "", cover?.index ?? 0, "thumb", Boolean(cover) && visible);

  if (post === undefined) {
    return <span ref={element} className="moments-notice-thumb media-placeholder" aria-hidden="true" />;
  }

  if (cover && !media.error) {
    return (
      <span ref={element} className={`moments-notice-thumb${media.url ? "" : " media-placeholder"}`} aria-hidden="true">
        {media.url && <img src={media.url} alt="" className="moments-notice-thumb-img" />}
        {media.url && cover.kind === "video" && <PlayBadge size="xs" className="moments-notice-thumb-play" />}
      </span>
    );
  }

  return (
    <span ref={element} className="moments-notice-thumb is-fallback" aria-hidden="true">
      {cover && media.error ? (
        <ImageOff size={16} strokeWidth={1.7} />
      ) : post !== "missing" && post.share ? (
        <Link2 size={16} strokeWidth={1.7} />
      ) : post !== "missing" ? (
        <FileText size={16} strokeWidth={1.7} />
      ) : (
        <MessageSquare size={16} strokeWidth={1.7} />
      )}
    </span>
  );
}
