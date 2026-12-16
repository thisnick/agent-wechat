import type { Moment, NativeContact } from "@agent-wechat/shared";
import { AlertCircle, Camera, Images, Play } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { InfiniteScrollSentinel } from "../infinite-scroll.tsx";
import type { Account } from "../session.ts";
import { useMomentComposer } from "../moments/moment-composer-context.tsx";
import { formatMomentDuration, groupMomentsByMonth } from "../moments/moment-helpers.ts";
import { MomentMediaTile } from "../moments/moment-media.tsx";
import { MomentPostCard } from "../moments/moment-post-card.tsx";
import { useMomentsList } from "../moments/use-moments-data.ts";
import "../moments/moments-card.css";
import "../moments/moments-engagement.css";
import "../moments/moments-layout.css";

/** Embedded own-Moments album rendered under the My Moments tab in Me Hub. */
export function MeMomentsPanel({
  connection,
  accountId,
  ownUsername,
  contacts,
  account,
  onOpenAlbum,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  ownUsername: string;
  contacts: readonly NativeContact[];
  account: Account | undefined;
  onOpenAlbum: (author: string) => void;
  onOpenDetail: (postId: string) => void;
}) {
  const [viewMode, setViewMode] = useState<"grid" | "feed">("grid");
  const list = useMomentsList(connection, accountId, ownUsername);
  const composer = useMomentComposer();
  const refreshRef = useRef(list.refresh);
  refreshRef.current = list.refresh;
  const removeRef = useRef(list.removePost);
  removeRef.current = list.removePost;

  useEffect(() => {
    if (!composer) return;
    const stopPublished = composer.onPublished(() => {
      void refreshRef.current();
    });
    const stopDeleted = composer.onDeleted((postId) => {
      removeRef.current(postId);
    });
    return () => {
      stopPublished();
      stopDeleted();
    };
  }, [composer]);

  const monthGroups = viewMode === "grid" ? groupMomentsByMonth(list.items) : [];

  return (
    <div>
      <div className="me-moments-bar">
        <span className="me-moments-count">
          {list.loading && list.items.length === 0 ? t("moments.loading") : t("moments.albumPostCount", { count: list.items.length })}
        </span>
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
      </div>

      {list.loading && list.items.length === 0 ? (
        <div className="moments-skeleton-list" role="status" aria-label={t("moments.loading")}>
          <div className="moments-skeleton-card" />
        </div>
      ) : list.error && list.items.length === 0 ? (
        <div className="moments-state-card" role="alert">
          <AlertCircle size={24} strokeWidth={1.6} aria-hidden="true" />
          <h2>{t("moments.loadErrorTitle")}</h2>
          <p>{list.error}</p>
          <button type="button" className="moments-btn-primary" onClick={() => void list.refresh()}>
            {t("moments.retry")}
          </button>
        </div>
      ) : list.items.length === 0 ? (
        <div className="moments-state-card">
          <Camera size={26} strokeWidth={1.5} aria-hidden="true" />
          <h2>{t("moments.emptyTitle")}</h2>
          <p>{t("moments.emptyOwnAlbum")}</p>
        </div>
      ) : viewMode === "grid" ? (
        <div className="moments-album-months">
          {monthGroups.map((group) => (
            <section key={group.key} className="moments-month-group">
              <h3 className="moments-month-heading">{group.label}</h3>
              <div className="moments-album-grid">
                {group.items.map((post) => (
                  <MeMomentTile key={post.id} connection={connection} accountId={accountId} post={post} onOpenDetail={onOpenDetail} />
                ))}
              </div>
            </section>
          ))}
        </div>
      ) : (
        <div className="moments-feed-list">
          {list.items.map((post) => (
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

      <InfiniteScrollSentinel
        hasMore={Boolean(list.next)}
        cursor={list.next}
        loading={list.loadingMore}
        error={list.loadMoreError}
        onLoadMore={list.loadMore}
        loadingLabel={t("moments.loadingOlder")}
        retryLabel={t("moments.retry")}
      />
    </div>
  );
}

function MeMomentTile({
  connection,
  accountId,
  post,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  post: Moment;
  onOpenDetail: (postId: string) => void;
}) {
  const cover = post.media[0];
  const duration = post.kind === "video" ? formatMomentDuration(cover?.durationSeconds) : "";
  const snippet = post.text.trim() || post.share?.title.trim() || t("moments.unsupportedPost");

  return (
    <button
      type="button"
      className={`moments-grid-tile${cover ? "" : " is-text"}`}
      aria-label={t("moments.openPostLabel")}
      onClick={() => onOpenDetail(post.id)}
    >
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
