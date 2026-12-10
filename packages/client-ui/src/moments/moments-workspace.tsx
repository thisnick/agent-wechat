import type { Moment } from "@agent-wechat/shared";
import { AlertCircle, Camera } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import type { ViewRoute } from "../routes.ts";
import type { Account, SessionState } from "../session.ts";
import { MomentMediaTile } from "./moment-media.tsx";
import { MomentPostCard } from "./moment-post-card.tsx";
import { MomentsAlbum } from "./moments-album.tsx";
import { MomentsDetail } from "./moments-detail.tsx";
import { MomentsTopbar } from "./moments-topbar.tsx";
import { useMomentsList } from "./use-moments-data.ts";
import "./moments-card.css";
import "./moments-engagement.css";
import "./moments-layout.css";

type MomentsRoute = Extract<ViewRoute, { name: "moments" | "moment-album" | "moment-detail" }>;

/** Primary workspace router for Moments Feed, Own/Friend Album, and Post Detail. */
export function MomentsWorkspace({
  connection,
  state,
  account,
  here,
  view,
  onOpenChat,
}: {
  connection: Connection;
  state: SessionState;
  account: Account | undefined;
  here: { server: string; account: string };
  view: MomentsRoute;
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
  const openDetail = (postId: string) => router.push({ name: "moment-detail", ...here, postId });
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
          onOpenFeed={openFeed}
          onOpenOwnAlbum={openOwnAlbum}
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
          onOpenAlbum={openAlbum}
          onOpenDetail={openDetail}
          onOpenChat={onOpenChat}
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
  onOpenFeed,
  onOpenOwnAlbum,
  onOpenAlbum,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  contacts: SessionState["contacts"];
  account: Account | undefined;
  onOpenFeed: () => void;
  onOpenOwnAlbum: () => void;
  onOpenAlbum: (username: string) => void;
  onOpenDetail: (postId: string) => void;
}) {
  const feed = useMomentsList(connection, accountId);
  const wide = useWideViewport();
  const ownUsername = account?.ownUsername ?? "";

  return (
    <div className="moments-view">
      <MomentsTopbar
        mode={{
          kind: "tabs",
          active: "feed",
          canOpenAlbum: Boolean(ownUsername),
          onOpenFeed,
          onOpenOwnAlbum,
        }}
        refreshing={feed.refreshing}
        onRefresh={feed.refresh}
      />

      <div className="moments-scroll">
        <div className="moments-feed-layout">
          <section className="moments-column" aria-label={t("moments.feedTab")}>
            {feed.error && feed.items.length > 0 && (
              <div className="moments-banner-error" role="alert">
                <AlertCircle size={15} aria-hidden="true" />
                <span>{feed.error}</span>
                <button type="button" className="moments-retry-btn" onClick={feed.refresh}>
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
                <button type="button" className="moments-btn-primary" onClick={feed.refresh}>
                  {t("moments.retry")}
                </button>
              </div>
            ) : feed.items.length === 0 ? (
              <div className="moments-state-card">
                <Camera size={26} strokeWidth={1.5} aria-hidden="true" />
                <h2>{t("moments.emptyTitle")}</h2>
                <p>{t("moments.emptyFeed")}</p>
                <button type="button" className="moments-btn-secondary" onClick={feed.refresh}>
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
                  />
                ))}
              </div>
            )}

            {feed.next && (
              <div className="moments-load-more-wrap">
                <button type="button" className="moments-load-more" disabled={feed.loadingMore} onClick={feed.loadMore}>
                  {feed.loadingMore ? t("moments.loadingOlder") : t("moments.loadOlder")}
                </button>
              </div>
            )}
          </section>

          {wide && ownUsername && (
            <MomentsWideAside
              connection={connection}
              accountId={accountId}
              ownUsername={ownUsername}
              onOpenOwnAlbum={onOpenOwnAlbum}
              onOpenDetail={onOpenDetail}
            />
          )}
        </div>
      </div>
    </div>
  );
}

const ASIDE_SKELETON_SLOTS = ["slot-1", "slot-2", "slot-3", "slot-4", "slot-5", "slot-6"] as const;

/** Quiet right aside shown at >=1440px with a 6-tile preview of the user's own album. */
function MomentsWideAside({
  connection,
  accountId,
  ownUsername,
  onOpenOwnAlbum,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  ownUsername: string;
  onOpenOwnAlbum: () => void;
  onOpenDetail: (postId: string) => void;
}) {
  const [items, setItems] = useState<Moment[]>([]);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    const abort = new AbortController();
    setLoaded(false);
    void connection.session.client
      .moments(accountId, { author: ownUsername, limit: 6 }, abort.signal)
      .then((page) => {
        if (abort.signal.aborted) return;
        setItems(page.items.slice(0, 6));
        setLoaded(true);
      })
      .catch(() => {
        if (!abort.signal.aborted) setLoaded(true);
      });
    return () => abort.abort();
  }, [connection, accountId, ownUsername]);

  return (
    <aside className="moments-aside" aria-label={t("moments.myAlbumTab")}>
      <section className="moments-aside-card">
        <div className="moments-aside-head">
          <h2>{t("moments.myAlbumTab")}</h2>
          <button type="button" className="moments-aside-link" onClick={onOpenOwnAlbum}>
            {t("moments.viewAll")}
          </button>
        </div>
        {!loaded ? (
          <div className="moments-aside-grid" aria-hidden="true">
            {ASIDE_SKELETON_SLOTS.map((slot) => (
              <span key={slot} className="moments-aside-tile is-skeleton" />
            ))}
          </div>
        ) : items.length === 0 ? (
          <p className="moments-aside-empty">{t("moments.emptyTitle")}</p>
        ) : (
          <div className="moments-aside-grid">
            {items.map((post) => {
              const cover = post.media[0];
              return (
                <button
                  key={post.id}
                  type="button"
                  className={`moments-aside-tile${cover ? "" : " is-text"}`}
                  aria-label={t("moments.openPostLabel")}
                  onClick={() => onOpenDetail(post.id)}
                >
                  {cover ? (
                    <MomentMediaTile connection={connection} account={accountId} postId={post.id} index={cover.index} variant="thumb" alt="" />
                  ) : (
                    <span>{emojiText(post.text.trim() || post.share?.title.trim() || t("moments.unsupportedPost"))}</span>
                  )}
                </button>
              );
            })}
          </div>
        )}
      </section>
    </aside>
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
