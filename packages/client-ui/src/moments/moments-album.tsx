import type { Moment, NativeContact } from "@agent-wechat/shared";
import { AlertCircle, Camera, Images, MessageSquare, Pencil, Pin, Play } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { InfiniteScrollSentinel } from "../infinite-scroll.tsx";
import { OwnProfileHero } from "../me/own-profile-hero.tsx";
import { useOwnProfile } from "../me/use-own-profile.ts";
import { PullToRefreshIndicator, usePullToRefresh } from "../pull-to-refresh.tsx";
import type { Account } from "../session.ts";
import { usePeople } from "../session-people.ts";
import { useMomentComposer } from "./moment-composer-context.tsx";
import { formatMomentDuration, groupMomentsByMonth, resolveMomentAuthor } from "./moment-helpers.ts";
import { MomentMediaTile } from "./moment-media.tsx";
import { MomentPostCard } from "./moment-post-card.tsx";
import { MomentsTopbar } from "./moments-topbar.tsx";
import { useAlbumScrollAnchor, useMomentsList } from "./use-moments-data.ts";

/** Own Album (with Grid/Feed toggle) and Friend Album (with Message button and server notice). */
export function MomentsAlbum({
  connection,
  accountId,
  username,
  contacts,
  account,
  onOpenFeed,
  onOpenOwnAlbum,
  onOpenNotices,
  unreadCount,
  unreadHasMore,
  feedHasUnread = false,
  onOpenAlbum,
  onOpenDetail,
  onOpenChat,
  onOpenMe,
}: {
  connection: Connection;
  accountId: string;
  username: string;
  contacts: readonly NativeContact[];
  account: Account | undefined;
  onOpenFeed: () => void;
  onOpenOwnAlbum: () => void;
  onOpenNotices: () => void;
  unreadCount: number;
  unreadHasMore: boolean;
  feedHasUnread?: boolean;
  onOpenAlbum: (author: string) => void;
  onOpenDetail: (postId: string) => void;
  onOpenChat: (threadId: string) => void;
  onOpenMe?: () => void;
}) {
  const isOwnAlbum = Boolean(account?.ownUsername) && username === account?.ownUsername;
  const ownProfile = useOwnProfile(connection, isOwnAlbum ? accountId : null, account?.ownUsername);
  const [viewMode, setViewMode] = useState<"grid" | "feed">("grid");
  const list = useMomentsList(connection, accountId, username);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pull = usePullToRefresh({
    containerRef: scrollRef,
    refreshing: list.refreshing,
    disabled: list.loading && list.items.length === 0,
    onRefresh: async () => {
      await list.refresh();
    },
  });
  const composer = useMomentComposer();
  const refreshRef = useRef(list.refresh);
  refreshRef.current = list.refresh;
  const removeRef = useRef(list.removePost);
  removeRef.current = list.removePost;

  useEffect(() => {
    if (!composer) return;
    const stopPublished = composer.onPublished(() => {
      if (isOwnAlbum) void refreshRef.current();
    });
    const stopDeleted = composer.onDeleted((postId) => {
      removeRef.current(postId);
    });
    return () => {
      stopPublished();
      stopDeleted();
    };
  }, [composer, isOwnAlbum]);

  const handleRefreshClick = () => {
    void list.refresh();
  };

  usePeople(connection.session, [username]);
  const contact = contacts.find((item) => item.id === username || item.username === username);
  const authorName = resolveMomentAuthor(username, list.items[0]?.authorName, contacts, account);
  const pinnedPosts = list.pinned;
  const unpinnedPosts = list.unpinned;
  const ownSubtitle =
    list.loading && list.items.length === 0
      ? ""
      : pinnedPosts.length > 0
        ? t("moments.albumPostCountWithPinned", { count: list.items.length, pinned: pinnedPosts.length })
        : t("moments.albumPostCount", { count: list.items.length });
  const friendBase = contact?.signature?.trim() || (list.items.length > 0 ? t("moments.albumPostCount", { count: list.items.length }) : "");
  const subtitle = isOwnAlbum
    ? ownSubtitle
    : pinnedPosts.length > 0 && friendBase
      ? `${friendBase} · ${t("moments.pinnedCount", { count: pinnedPosts.length })}`
      : friendBase;

  const effectiveMode = isOwnAlbum ? viewMode : "feed";
  const monthGroups = effectiveMode === "grid" ? groupMomentsByMonth(unpinnedPosts) : [];
  const datedAnchorRef = useRef<HTMLElement | null>(null);
  const getScrollContainer = useCallback(() => scrollRef.current, []);
  const pinnedKey = pinnedPosts.map((post) => post.id).join(",");
  useAlbumScrollAnchor({
    getScrollContainer,
    anchorRef: datedAnchorRef,
    pinnedKey,
    resetKey: `${accountId}:${username}:${effectiveMode}`,
  });

  return (
    <div className="moments-view">
      <MomentsTopbar
        mode={
          isOwnAlbum
            ? {
                kind: "tabs",
                active: "album",
                canOpenAlbum: Boolean(account?.ownUsername),
                unreadCount,
                unreadHasMore,
                feedHasUnread,
                onOpenFeed,
                onOpenOwnAlbum,
                onOpenNotices,
              }
            : {
                kind: "back",
                title: authorName,
                onBack: onOpenFeed,
              }
        }
        refreshing={list.refreshing}
        onRefresh={handleRefreshClick}
        onNewPost={isOwnAlbum && composer ? () => composer.openComposer() : undefined}
      />

      <div ref={scrollRef} className="moments-scroll pull-to-refresh-container">
        <PullToRefreshIndicator pullDistance={pull.pullDistance} phase={pull.phase} refreshing={pull.refreshing} />
        <div className="moments-column">
          {isOwnAlbum ? (
            <OwnProfileHero
              connection={connection}
              accountId={accountId}
              account={account}
              ownProfile={ownProfile}
              subtitle={subtitle}
              actions={
                <>
                  <fieldset className="own-hero-segmented" aria-label={t("moments.albumViewMode")}>
                    <button
                      type="button"
                      className={`own-hero-segmented-btn${viewMode === "grid" ? " is-active" : ""}`}
                      aria-pressed={viewMode === "grid"}
                      onClick={() => setViewMode("grid")}
                    >
                      {t("moments.gridView")}
                    </button>
                    <button
                      type="button"
                      className={`own-hero-segmented-btn${viewMode === "feed" ? " is-active" : ""}`}
                      aria-pressed={viewMode === "feed"}
                      onClick={() => setViewMode("feed")}
                    >
                      {t("moments.feedView")}
                    </button>
                  </fieldset>
                  {onOpenMe && (
                    <button type="button" className="own-hero-action-btn" onClick={onOpenMe}>
                      <Pencil size={13} strokeWidth={1.9} aria-hidden="true" />
                      <span>{t("me.editProfile")}</span>
                    </button>
                  )}
                </>
              }
            />
          ) : (
            <section className="moments-album-banner" aria-label={authorName}>
              <div className="moments-album-identity">
                <span className="moments-album-avatar">
                  <HubAvatar connection={connection} account={accountId} username={username} name={authorName} />
                </span>
                <div className="moments-album-copy">
                  <h2>{emojiText(authorName)}</h2>
                  {subtitle && <p>{emojiText(subtitle)}</p>}
                </div>
              </div>
              <div className="moments-album-actions">
                <button type="button" className="moments-message-btn" onClick={() => onOpenChat(username)}>
                  <MessageSquare size={15} strokeWidth={1.8} aria-hidden="true" />
                  {t("moments.message")}
                </button>
              </div>
            </section>
          )}

          {list.error && list.items.length > 0 && (
            <div className="moments-banner-error" role="alert">
              <AlertCircle size={15} aria-hidden="true" />
              <span>{list.error}</span>
              <button type="button" className="moments-retry-btn" onClick={handleRefreshClick}>
                {t("moments.retry")}
              </button>
            </div>
          )}

          {list.loading && list.items.length === 0 ? (
            <div className="moments-skeleton-list" role="status" aria-label={t("moments.loading")}>
              <div className="moments-skeleton-card" />
              <div className="moments-skeleton-card" />
            </div>
          ) : list.error && list.items.length === 0 ? (
            <div className="moments-state-card" role="alert">
              <AlertCircle size={24} strokeWidth={1.6} aria-hidden="true" />
              <h2>{t("moments.loadErrorTitle")}</h2>
              <p>{list.error}</p>
              <button type="button" className="moments-btn-primary" onClick={handleRefreshClick}>
                {t("moments.retry")}
              </button>
            </div>
          ) : list.items.length === 0 ? (
            <div className="moments-state-card">
              <Camera size={26} strokeWidth={1.5} aria-hidden="true" />
              <h2>{t("moments.emptyTitle")}</h2>
              <p>{isOwnAlbum ? t("moments.emptyOwnAlbum") : t("moments.emptyFriendAlbum")}</p>
            </div>
          ) : effectiveMode === "grid" ? (
            <div className="moments-album-months">
              {pinnedPosts.length > 0 && (
                <section className="moments-month-group moments-pinned-group" aria-label={t("moments.pinned")}>
                  <h3 className="moments-month-heading moments-pinned-heading">
                    <Pin size={12} strokeWidth={2} aria-hidden="true" />
                    <span>{t("moments.pinned")}</span>
                  </h3>
                  <div className="moments-album-grid">
                    {pinnedPosts.map((post) => (
                      <AlbumGridTile key={post.id} connection={connection} accountId={accountId} post={post} pinned onOpenDetail={onOpenDetail} />
                    ))}
                  </div>
                </section>
              )}
              {monthGroups.map((group, index) => (
                <section key={group.key} ref={index === 0 ? datedAnchorRef : undefined} className="moments-month-group">
                  <h3 className="moments-month-heading">{group.label}</h3>
                  <div className="moments-album-grid">
                    {group.items.map((post) => (
                      <AlbumGridTile key={post.id} connection={connection} accountId={accountId} post={post} onOpenDetail={onOpenDetail} />
                    ))}
                  </div>
                </section>
              ))}
            </div>
          ) : (
            <div className="moments-feed-list">
              {pinnedPosts.length > 0 && (
                <div className="moments-feed-list">
                  {pinnedPosts.map((post) => (
                    <MomentPostCard
                      key={post.id}
                      connection={connection}
                      accountId={accountId}
                      post={post}
                      contacts={contacts}
                      account={account}
                      mode="feed"
                      onOpenAlbum={onOpenAlbum}
                      onOpenDetail={onOpenDetail}
                      onPostUpdated={list.updatePost}
                      onReloadPost={() => void list.refreshPost(post.id)}
                      onPostDeleted={(postId, profileError) => {
                        list.removePost(postId);
                        composer?.notifyDeleted(postId, profileError);
                      }}
                    />
                  ))}
                </div>
              )}
              {unpinnedPosts.length > 0 && (
                <div
                  ref={(node) => {
                    datedAnchorRef.current = node;
                  }}
                  className="moments-feed-list"
                >
                  {unpinnedPosts.map((post) => (
                    <MomentPostCard
                      key={post.id}
                      connection={connection}
                      accountId={accountId}
                      post={post}
                      contacts={contacts}
                      account={account}
                      mode="feed"
                      onOpenAlbum={onOpenAlbum}
                      onOpenDetail={onOpenDetail}
                      onPostUpdated={list.updatePost}
                      onReloadPost={() => void list.refreshPost(post.id)}
                      onPostDeleted={(postId, profileError) => {
                        list.removePost(postId);
                        composer?.notifyDeleted(postId, profileError);
                      }}
                    />
                  ))}
                </div>
              )}
            </div>
          )}

          <InfiniteScrollSentinel
            hasMore={Boolean(list.next)}
            cursor={list.next}
            loading={list.loadingMore}
            error={list.loadMoreError}
            onLoadMore={list.loadMore}
            loadingLabel={t("moments.loadingOlder")}
            retryLabel={t("moments.retry")}
          />

          {list.notice && (
            <footer className="moments-album-notice" role="note">
              {list.notice}
            </footer>
          )}
        </div>
      </div>
    </div>
  );
}

function AlbumGridTile({
  connection,
  accountId,
  post,
  pinned = false,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  post: Moment;
  pinned?: boolean;
  onOpenDetail: (postId: string) => void;
}) {
  const cover = post.media[0];
  const duration = post.kind === "video" ? formatMomentDuration(cover?.durationSeconds) : "";
  const snippet = post.text.trim() || post.share?.title.trim() || t("moments.unsupportedPost");

  return (
    <button
      type="button"
      className={`moments-grid-tile${cover ? "" : " is-text"}${pinned ? " is-pinned" : ""}`}
      aria-label={pinned ? t("moments.openPinnedPostLabel") : t("moments.openPostLabel")}
      onClick={() => onOpenDetail(post.id)}
    >
      {pinned && (
        <span className="moments-grid-pin-badge">
          <Pin size={11} strokeWidth={2} aria-hidden="true" />
          <span>{t("moments.pinned")}</span>
        </span>
      )}
      {cover ? (
        <>
          <MomentMediaTile connection={connection} account={accountId} postId={post.id} index={cover.index} variant="thumb" alt="" />
          {post.kind === "images" && post.media.length > 1 && (
            <span className="moments-grid-badge" aria-hidden="true">
              <Images size={11} strokeWidth={1.9} />
              {post.media.length}
            </span>
          )}
          {post.kind === "video" && (
            <span className="moments-grid-badge" aria-hidden="true">
              <Play size={10} fill="currentColor" strokeWidth={1.6} />
              {duration}
            </span>
          )}
        </>
      ) : (
        <span className="moments-grid-snippet">{emojiText(snippet)}</span>
      )}
    </button>
  );
}
