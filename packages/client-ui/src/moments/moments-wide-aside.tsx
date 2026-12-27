import type { Moment, NativeContact } from "@agent-wechat/shared";
import { useEffect, useState } from "react";
import { HubAvatar } from "../avatars.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import type { Account } from "../session.ts";
import { usePeople } from "../session-people.ts";
import { formatMomentTime, resolveMomentAuthor } from "./moment-helpers.ts";
import { MomentMediaTile } from "./moment-media.tsx";
import { renderNoticeCopy } from "./moment-notice-copy.tsx";
import { formatNoticeBadgeCount, RECENT_NOTICES_LIMIT, type MomentNoticesHandle } from "./use-moment-notices.ts";

/**
 * Quiet 300px right aside shown on the Moments feed at `>=1440px`:
 * up to 3 latest Notifications with unread indicators + "View all" link,
 * and a compact My Album quick-link/preview when own posts exist.
 */
export function MomentsWideAside({
  connection,
  accountId,
  ownUsername,
  contacts,
  account,
  notices,
  refreshKey = 0,
  onOpenNotices,
  onOpenOwnAlbum,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  ownUsername: string;
  contacts: readonly NativeContact[];
  account: Account | undefined;
  notices: MomentNoticesHandle;
  refreshKey?: number;
  onOpenNotices: () => void;
  onOpenOwnAlbum: () => void;
  onOpenDetail: (postId: string) => void;
}) {
  const [ownPosts, setOwnPosts] = useState<Moment[]>([]);
  const loadRecent = notices.loadRecent;

  useEffect(() => {
    void loadRecent();
  }, [loadRecent]);

  useEffect(() => {
    if (!ownUsername) {
      setOwnPosts([]);
      return;
    }
    const abort = new AbortController();
    void connection.session.client
      .moments(accountId, { author: ownUsername, limit: 6, ...(refreshKey > 0 ? { refresh: true } : {}) }, abort.signal)
      .then((page) => {
        if (!abort.signal.aborted) setOwnPosts(page.items.slice(0, 6));
      })
      .catch(() => {
        if (!abort.signal.aborted) setOwnPosts([]);
      });
    return () => abort.abort();
  }, [connection, accountId, ownUsername, refreshKey]);

  const recentItems = notices.recent.slice(0, RECENT_NOTICES_LIMIT);
  usePeople(
    connection.session,
    recentItems.flatMap((notice) => [notice.from, notice.replyTo?.user]),
  );

  return (
    <aside className="moments-aside" aria-label={t("moments.notificationsTab")}>
      <section className="moments-aside-card">
        <div className="moments-aside-head">
          <div className="moments-aside-title-group">
            <h2>{t("moments.notificationsTab")}</h2>
            {notices.unreadCount > 0 && (
              <span className="moments-aside-pill" aria-hidden="true">
                {formatNoticeBadgeCount(notices.unreadCount, notices.unreadHasMore)}
              </span>
            )}
          </div>
          <button type="button" className="moments-aside-link" onClick={onOpenNotices}>
            {t("moments.viewAll")}
          </button>
        </div>

        {recentItems.length === 0 ? (
          <p className="moments-aside-empty">{t("moments.noticesEmptyShort")}</p>
        ) : (
          <div className="moments-aside-notices">
            {recentItems.map((notice) => {
              const actorName = resolveMomentAuthor(notice.from, notice.fromName, contacts, account);
              const excerpt = notice.text.trim();
              return (
                <button
                  key={notice.id}
                  type="button"
                  className={`moments-aside-notice${notice.unread ? " is-unread" : ""}`}
                  onClick={() => onOpenDetail(notice.momentId)}
                >
                  <span className="moments-aside-notice-dot" aria-hidden="true" />
                  <span className="moments-aside-notice-avatar">
                    <HubAvatar connection={connection} account={accountId} username={notice.from} name={actorName} />
                  </span>
                  <span className="moments-aside-notice-body">
                    <span className="moments-aside-notice-copy">{renderNoticeCopy(notice, contacts, account)}</span>
                    {excerpt && <span className="moments-aside-notice-excerpt">{emojiText(excerpt)}</span>}
                    <time className="moments-aside-notice-time">{formatMomentTime(notice.at)}</time>
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </section>

      {ownUsername && ownPosts.length > 0 && (
        <section className="moments-aside-card">
          <div className="moments-aside-head">
            <h2>{t("moments.myAlbumTab")}</h2>
            <button type="button" className="moments-aside-link" onClick={onOpenOwnAlbum}>
              {t("moments.viewAll")}
            </button>
          </div>
          <div className="moments-aside-grid">
            {ownPosts.map((post) => {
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
        </section>
      )}
    </aside>
  );
}
