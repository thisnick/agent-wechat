import { ArrowLeft, Plus, RefreshCw } from "lucide-react";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import "../primitives/spinner.css";
import { formatNoticeBadgeCount } from "./moment-notices-store.ts";

export type MomentsTopbarMode =
  | {
      kind: "tabs";
      active: "feed" | "album" | "notices";
      canOpenAlbum: boolean;
      unreadCount: number;
      unreadHasMore?: boolean;
      feedHasUnread?: boolean;
      onOpenFeed: () => void;
      onOpenOwnAlbum: () => void;
      onOpenNotices: () => void;
    }
  | {
      kind: "back";
      title: string;
      onBack: () => void;
    };

/** Sticky header shared across the Moments feed, albums, notifications, and post detail views. */
export function MomentsTopbar({
  mode,
  refreshing,
  onRefresh,
  onNewPost,
}: {
  mode: MomentsTopbarMode;
  refreshing: boolean;
  onRefresh: () => void;
  onNewPost?: () => void;
}) {
  return (
    <header className={`moments-topbar${mode.kind === "tabs" ? " has-tabs" : ""}`}>
      <div className="moments-topbar-left">
        {mode.kind === "back" ? (
          <>
            <button type="button" className="moments-icon-btn" aria-label={t("moments.back")} onClick={mode.onBack}>
              <ArrowLeft size={18} strokeWidth={1.8} />
            </button>
            <h1 className="moments-topbar-title">{emojiText(mode.title)}</h1>
          </>
        ) : (
          <>
            <h1 className="moments-topbar-title">{t("moments.title")}</h1>
            <nav className="moments-tabs" aria-label={t("moments.sections")}>
              <button
                type="button"
                className={`moments-tab${mode.active === "feed" ? " is-active" : ""}`}
                aria-current={mode.active === "feed" ? "page" : undefined}
                aria-label={mode.feedHasUnread ? t("moments.feedTabNewPosts") : undefined}
                onClick={mode.onOpenFeed}
              >
                <span>{t("moments.feedTab")}</span>
                {mode.feedHasUnread && <span className="moments-tab-dot" aria-hidden="true" />}
              </button>
              <button
                type="button"
                className={`moments-tab${mode.active === "album" ? " is-active" : ""}`}
                aria-current={mode.active === "album" ? "page" : undefined}
                disabled={!mode.canOpenAlbum}
                onClick={mode.onOpenOwnAlbum}
              >
                {t("moments.myAlbumTab")}
              </button>
              <button
                type="button"
                className={`moments-tab moments-tab-notices${mode.active === "notices" ? " is-active" : ""}`}
                aria-current={mode.active === "notices" ? "page" : undefined}
                aria-label={
                  mode.unreadCount > 0
                    ? mode.unreadHasMore
                      ? t("moments.notificationsTabUnreadMore", { count: mode.unreadCount })
                      : t("moments.notificationsTabUnread", { count: mode.unreadCount })
                    : undefined
                }
                onClick={mode.onOpenNotices}
              >
                <span>{t("moments.notificationsTab")}</span>
                {mode.unreadCount > 0 && (
                  <span className="moments-tab-badge" aria-hidden="true">
                    {formatNoticeBadgeCount(mode.unreadCount, mode.unreadHasMore)}
                  </span>
                )}
              </button>
            </nav>
          </>
        )}
      </div>
      <div className="moments-topbar-right">
        {onNewPost && (
          <button type="button" className="moments-new-post-btn" aria-label={t("moments.newPost")} onClick={onNewPost}>
            <Plus size={15} strokeWidth={2.2} aria-hidden="true" />
            <span className="moments-new-post-label">{t("moments.newPost")}</span>
          </button>
        )}
        <button
          type="button"
          className={`moments-icon-btn${refreshing ? " is-spinning" : ""}`}
          aria-label={t("moments.refresh")}
          disabled={refreshing}
          onClick={onRefresh}
        >
          <RefreshCw size={16} strokeWidth={1.8} />
        </button>
      </div>
    </header>
  );
}
