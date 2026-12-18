import { AlertCircle, ArrowUp, Camera } from "lucide-react";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { InfiniteScrollSentinel } from "../infinite-scroll.tsx";
import { PullToRefreshIndicator, usePullToRefresh } from "../pull-to-refresh.tsx";
import { router } from "../router.ts";
import type { ViewRoute } from "../routes.ts";
import type { Account, SessionState } from "../session.ts";
import { useMomentComposer } from "./moment-composer-context.tsx";
import { MomentPostRecoveryBanner } from "./moment-composer-pickers.tsx";
import { MomentComposerPrompt } from "./moment-composer-prompt.tsx";
import { resolveMomentAuthor } from "./moment-helpers.ts";
import { MomentPostCard } from "./moment-post-card.tsx";
import type { MomentPostControllerSnapshot } from "./moment-post-store.ts";
import { MomentsAlbum } from "./moments-album.tsx";
import { MomentsDetail } from "./moments-detail.tsx";
import { MomentsNotices } from "./moments-notices.tsx";
import { MomentsTopbar } from "./moments-topbar.tsx";
import { MomentsWideAside } from "./moments-wide-aside.tsx";
import {
  isFeedIndicatorShownInItems,
  planFeedLoadMarkRead,
  validMomentFeedReadCutoff,
  type MomentFeedStatusHandle,
  type MomentFeedStatusState,
} from "./use-moment-feed-status.ts";
import type { MomentNoticesHandle } from "./use-moment-notices.ts";
import { useMomentsList } from "./use-moments-data.ts";
import "./moments-card.css";
import "./moments-engagement.css";
import "./moments-layout.css";
import "./moments-notices.css";

const NOOP_SUBSCRIBE = () => () => {};
const NULL_POST_SNAPSHOT = (): MomentPostControllerSnapshot | null => null;

type MomentsRoute = Extract<ViewRoute, { name: "moments" | "moment-album" | "moment-notices" | "moment-detail" }>;

function feedIndicatorKey(status: Pick<MomentFeedStatusState, "latestMomentId" | "createdAt">): string {
  return `${status.latestMomentId ?? ""}:${status.createdAt ?? ""}`;
}

/** Primary workspace router for Moments Feed, Own/Friend Album, Notifications, and Post Detail. */
export function MomentsWorkspace({
  connection,
  state,
  account,
  here,
  view,
  notices,
  feedStatus,
  feedReloadToken = 0,
  onOpenChat,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  here: { server: string; account: string };
  view: MomentsRoute;
  notices: MomentNoticesHandle;
  feedStatus: MomentFeedStatusHandle;
  feedReloadToken?: number;
  onOpenChat: (threadId: string) => void;
}) {
  const accountId = state.account;
  const previousAccount = useRef<string | null>(accountId);

  useEffect(() => {
    if (previousAccount.current && previousAccount.current !== accountId) {
      connection.momentMedia.clear(previousAccount.current);
    }
    previousAccount.current = accountId;
  }, [connection, accountId]);

  if (!accountId) return null;

  const openFeed = () => router.push({ name: "moments", ...here });
  const openAlbum = (username: string) => router.push({ name: "moment-album", ...here, username });
  const openOwnAlbum = () => {
    if (account?.ownUsername) openAlbum(account.ownUsername);
  };
  const openNotices = () => router.push({ name: "moment-notices", ...here });
  const openDetail = (postId: string) => router.push({ name: "moment-detail", ...here, postId });
  const openMe = () => router.push({ name: "me", ...here });
  const backToFeed = () => router.up({ name: "moments", ...here });

  return (
    <main className="workspace moments-workspace">
      {view.name === "moments" && (
        <MomentsFeed
          key={`feed:${accountId}`}
          connection={connection}
          accountId={accountId}
          contacts={state.contacts}
          account={account}
          notices={notices}
          feedStatus={feedStatus}
          feedReloadToken={feedReloadToken}
          onOpenOwnAlbum={openOwnAlbum}
          onOpenNotices={openNotices}
          onOpenAlbum={openAlbum}
          onOpenDetail={openDetail}
        />
      )}
      {view.name === "moment-album" && (
        <MomentsAlbum
          key={`album:${accountId}:${view.username}`}
          connection={connection}
          accountId={accountId}
          username={view.username}
          contacts={state.contacts}
          account={account}
          onOpenFeed={openFeed}
          onOpenOwnAlbum={openOwnAlbum}
          onOpenNotices={openNotices}
          unreadCount={notices.unreadCount}
          unreadHasMore={notices.unreadHasMore}
          feedHasUnread={feedStatus.hasUnread}
          onOpenAlbum={openAlbum}
          onOpenDetail={openDetail}
          onOpenChat={onOpenChat}
          onOpenMe={openMe}
        />
      )}
      {view.name === "moment-notices" && (
        <MomentsNotices
          key={`notices:${accountId}`}
          connection={connection}
          accountId={accountId}
          contacts={state.contacts}
          account={account}
          notices={notices}
          feedHasUnread={feedStatus.hasUnread}
          onOpenFeed={openFeed}
          onOpenOwnAlbum={openOwnAlbum}
          onOpenNotices={openNotices}
          onOpenDetail={openDetail}
        />
      )}
      {view.name === "moment-detail" && (
        <MomentsDetail
          key={`detail:${accountId}:${view.postId}`}
          connection={connection}
          accountId={accountId}
          postId={view.postId}
          contacts={state.contacts}
          account={account}
          onBack={backToFeed}
          onOpenAlbum={openAlbum}
          onOpenDetail={openDetail}
        />
      )}
    </main>
  );
}

function MomentsFeed({
  connection,
  accountId,
  contacts,
  account,
  notices,
  feedStatus,
  feedReloadToken,
  onOpenOwnAlbum,
  onOpenNotices,
  onOpenAlbum,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  contacts: SessionState["contacts"];
  account: Account | undefined;
  notices: MomentNoticesHandle;
  feedStatus: MomentFeedStatusHandle;
  feedReloadToken: number;
  onOpenOwnAlbum: () => void;
  onOpenNotices: () => void;
  onOpenAlbum: (username: string) => void;
  onOpenDetail: (postId: string) => void;
}) {
  const feedStatusRef = useRef(feedStatus);
  feedStatusRef.current = feedStatus;
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const [clearingTarget, setClearingTarget] = useState<{ key: string | null; seq: number } | null>(null);

  const feed = useMomentsList(connection, accountId, undefined, {
    onFirstPageRequest: () => {
      const before = feedStatusRef.current.captureFetchBaseline();
      return (items) => {
        const after = feedStatusRef.current.captureFetchBaseline();
        const plan = planFeedLoadMarkRead(before, after, items);
        if (plan.action === "none") return;
        const clearsCurrent = plan.action === "mark_all" || plan.clearsCurrent;
        const useKey = after.status.hasUnread && (plan.action === "mark_up_to" || !after.refreshing);
        const target = clearsCurrent ? { key: useKey ? feedIndicatorKey(after.status) : null, seq: after.liveUpdateSeq } : null;
        if (target) setClearingTarget(target);
        const pending = plan.action === "mark_up_to" ? feedStatusRef.current.markRead(plan.upTo) : feedStatusRef.current.markRead();
        if (target) {
          void pending.finally(() => {
            if (mountedRef.current) setClearingTarget((current) => (current === target ? null : current));
          });
        }
      };
    },
  });
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pull = usePullToRefresh({
    containerRef: scrollRef,
    refreshing: feed.refreshing,
    disabled: feed.loading && feed.items.length === 0,
    onRefresh: async () => {
      await feed.refresh();
    },
  });
  const composer = useMomentComposer();
  const postState = useSyncExternalStore(
    composer ? composer.postController.subscribe : NOOP_SUBSCRIBE,
    composer ? composer.postController.snapshot : NULL_POST_SNAPSHOT,
  );
  const [asideRefreshKey, setAsideRefreshKey] = useState(0);
  const refreshRef = useRef(feed.refresh);
  refreshRef.current = feed.refresh;
  const removeRef = useRef(feed.removePost);
  removeRef.current = feed.removePost;
  const wide = useWideViewport();
  const ownUsername = account?.ownUsername ?? "";
  const showRecovery = postState?.receipt?.state === "needs_review" || postState?.receipt?.state === "uncertain";

  useEffect(() => {
    if (!composer) return;
    const stopPublished = composer.onPublished(() => {
      void refreshRef.current();
      setAsideRefreshKey((count) => count + 1);
    });
    const stopDeleted = composer.onDeleted((postId) => {
      removeRef.current(postId);
      setAsideRefreshKey((count) => count + 1);
    });
    return () => {
      stopPublished();
      stopDeleted();
    };
  }, [composer]);

  const handleRefreshClick = () => {
    void feed.refresh();
  };

  const scrollToTopAndRefresh = useCallback(() => {
    scrollRef.current?.scrollTo({ top: 0, behavior: "smooth" });
    void feed.refresh();
  }, [feed.refresh]);

  const lastReloadTokenRef = useRef(feedReloadToken);
  useEffect(() => {
    if (feedReloadToken === lastReloadTokenRef.current) return;
    lastReloadTokenRef.current = feedReloadToken;
    scrollToTopAndRefresh();
  }, [feedReloadToken, scrollToTopAndRefresh]);

  const feedItemsRef = useRef(feed.items);
  feedItemsRef.current = feed.items;

  const latestAlreadyShown = !feed.loading && !feed.error && isFeedIndicatorShownInItems(feedStatus, feed.items);
  const shownIndicatorKey = latestAlreadyShown ? feedIndicatorKey(feedStatus) : null;

  // Automatically clear the feed indicator if a delayed sync announces a post already shown on page 1.
  useEffect(() => {
    if (shownIndicatorKey === null) return;
    const live = feedStatusRef.current.captureFetchBaseline().status;
    if (!isFeedIndicatorShownInItems(live, feedItemsRef.current)) return;
    void feedStatusRef.current.markRead(validMomentFeedReadCutoff(live.createdAt));
  }, [shownIndicatorKey]);

  const isClearingCurrent =
    clearingTarget !== null &&
    (clearingTarget.key === null
      ? feedStatus.captureFetchBaseline().liveUpdateSeq === clearingTarget.seq
      : clearingTarget.key === feedIndicatorKey(feedStatus));
  const showWakeupPill = feedStatus.hasUnread && !latestAlreadyShown && !isClearingCurrent && !feed.loading && feed.items.length > 0;
  const wakeupAuthorName = feedStatus.author ? resolveMomentAuthor(feedStatus.author, feedStatus.authorName, contacts, account) : "";

  return (
    <div className="moments-view">
      <MomentsTopbar
        mode={{
          kind: "tabs",
          active: "feed",
          canOpenAlbum: Boolean(ownUsername),
          unreadCount: notices.unreadCount,
          unreadHasMore: notices.unreadHasMore,
          feedHasUnread: feedStatus.hasUnread,
          onOpenFeed: scrollToTopAndRefresh,
          onOpenOwnAlbum,
          onOpenNotices,
        }}
        refreshing={feed.refreshing}
        onRefresh={handleRefreshClick}
        onNewPost={composer ? () => composer.openComposer() : undefined}
      />

      <div ref={scrollRef} className="moments-scroll pull-to-refresh-container">
        <PullToRefreshIndicator pullDistance={pull.pullDistance} phase={pull.phase} refreshing={pull.refreshing} />
        <div className="moments-feed-layout">
          <section className="moments-column" aria-label={t("moments.feedTab")}>
            {showRecovery && postState?.receipt && composer && (
              <MomentPostRecoveryBanner
                receipt={postState.receipt}
                busy={postState.busy}
                canOpenAlbum={Boolean(ownUsername)}
                onOpenAlbum={onOpenOwnAlbum}
                onCheckStatus={() => void composer.postController.checkStatus()}
                onDismiss={() => composer.postController.dismiss()}
              />
            )}

            {composer && (
              <MomentComposerPrompt
                connection={connection}
                accountId={accountId}
                account={account}
                onOpen={(kind) => composer.openComposer(kind ? { kind } : undefined)}
              />
            )}

            {showWakeupPill && (
              <div className="moments-feed-wakeup-wrap">
                <button
                  type="button"
                  className="moments-feed-wakeup-pill"
                  aria-label={t("moments.newPostsBannerLabel")}
                  disabled={feed.refreshing}
                  onClick={scrollToTopAndRefresh}
                >
                  {feedStatus.author && (
                    <span className="moments-feed-wakeup-avatar" aria-hidden="true">
                      <HubAvatar connection={connection} account={accountId} username={feedStatus.author} name={wakeupAuthorName || feedStatus.author} />
                    </span>
                  )}
                  <span>{t("moments.newPostsAvailable")}</span>
                  {wakeupAuthorName && (
                    <>
                      <span className="moments-feed-wakeup-sep" aria-hidden="true">
                        ·
                      </span>
                      <span className="moments-feed-wakeup-author">{emojiText(t("moments.newPostsFromAuthor", { name: wakeupAuthorName }))}</span>
                    </>
                  )}
                  <span className="moments-feed-wakeup-action">
                    <ArrowUp size={13} strokeWidth={2.2} aria-hidden="true" />
                    <span>{t("moments.refresh")}</span>
                  </span>
                </button>
              </div>
            )}

            {feed.error && feed.items.length > 0 && (
              <div className="moments-banner-error" role="alert">
                <AlertCircle size={15} aria-hidden="true" />
                <span>{feed.error}</span>
                <button type="button" className="moments-retry-btn" onClick={handleRefreshClick}>
                  {t("moments.retry")}
                </button>
              </div>
            )}

            {feed.loading && feed.items.length === 0 ? (
              <div className="moments-skeleton-list" role="status" aria-label={t("moments.loading")}>
                <div className="moments-skeleton-card" />
                <div className="moments-skeleton-card" />
              </div>
            ) : feed.error && feed.items.length === 0 ? (
              <div className="moments-state-card" role="alert">
                <AlertCircle size={24} strokeWidth={1.6} aria-hidden="true" />
                <h2>{t("moments.loadErrorTitle")}</h2>
                <p>{feed.error}</p>
                <button type="button" className="moments-btn-primary" onClick={handleRefreshClick}>
                  {t("moments.retry")}
                </button>
              </div>
            ) : feed.items.length === 0 ? (
              <div className="moments-state-card">
                <Camera size={26} strokeWidth={1.5} aria-hidden="true" />
                <h2>{t("moments.emptyTitle")}</h2>
                <p>{t("moments.emptyFeed")}</p>
                <button type="button" className="moments-btn-secondary" onClick={handleRefreshClick}>
                  {t("moments.refresh")}
                </button>
              </div>
            ) : (
              <div className="moments-feed-list">
                {feed.items.map((post) => (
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
                    onPostUpdated={feed.updatePost}
                    onReloadPost={() => void feed.refreshPost(post.id)}
                    onPostDeleted={(postId, profileError) => {
                      feed.removePost(postId);
                      composer?.notifyDeleted(postId, profileError);
                    }}
                  />
                ))}
              </div>
            )}

            <InfiniteScrollSentinel
              hasMore={Boolean(feed.next)}
              cursor={feed.next}
              loading={feed.loadingMore}
              error={feed.loadMoreError}
              onLoadMore={feed.loadMore}
              loadingLabel={t("moments.loadingOlder")}
              retryLabel={t("moments.retry")}
            />
          </section>

          {wide && (
            <MomentsWideAside
              connection={connection}
              accountId={accountId}
              ownUsername={ownUsername}
              contacts={contacts}
              account={account}
              notices={notices}
              refreshKey={asideRefreshKey}
              onOpenNotices={onOpenNotices}
              onOpenOwnAlbum={onOpenOwnAlbum}
              onOpenDetail={onOpenDetail}
            />
          )}
        </div>
      </div>
    </div>
  );
}

function useWideViewport(): boolean {
  const [wide, setWide] = useState(() =>
    typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia("(min-width: 1440px)").matches : false,
  );
  useEffect(() => {
    if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
    const media = window.matchMedia("(min-width: 1440px)");
    const update = () => setWide(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  return wide;
}
