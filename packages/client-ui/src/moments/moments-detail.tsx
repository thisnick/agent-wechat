import type { NativeContact } from "@agent-wechat/shared";
import { AlertCircle, FileX } from "lucide-react";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import type { Account } from "../session.ts";
import { useMomentComposer } from "./moment-composer-context.tsx";
import { MomentPostCard } from "./moment-post-card.tsx";
import { MomentsTopbar } from "./moments-topbar.tsx";
import { useMomentDetail } from "./use-moments-data.ts";

/** Full single-post Moments detail view with threaded comments, likes, and deleted-post recovery. */
export function MomentsDetail({
  connection,
  accountId,
  postId,
  contacts,
  account,
  onBack,
  onOpenAlbum,
  onOpenDetail,
}: {
  connection: Connection;
  accountId: string;
  postId: string;
  contacts: readonly NativeContact[];
  account: Account | undefined;
  onBack: () => void;
  onOpenAlbum: (username: string) => void;
  onOpenDetail: (id: string) => void;
}) {
  const detail = useMomentDetail(connection, accountId, postId);
  const composer = useMomentComposer();

  return (
    <div className="moments-view">
      <MomentsTopbar mode={{ kind: "back", title: t("moments.postTitle"), onBack }} refreshing={detail.refreshing} onRefresh={detail.refresh} />

      <div className="moments-scroll">
        <div className="moments-column">
          {detail.loading && !detail.post ? (
            <div className="moments-skeleton-list" role="status" aria-label={t("moments.loading")}>
              <div className="moments-skeleton-card is-detail" />
            </div>
          ) : detail.deleted ? (
            <div className="moments-state-card" role="status">
              <FileX size={26} strokeWidth={1.5} aria-hidden="true" />
              <h2>{t("moments.deletedTitle")}</h2>
              <p>{t("moments.deletedDetail")}</p>
              <button type="button" className="moments-btn-primary" onClick={onBack}>
                {t("moments.backToFeed")}
              </button>
            </div>
          ) : detail.error && !detail.post ? (
            <div className="moments-state-card" role="alert">
              <AlertCircle size={24} strokeWidth={1.6} aria-hidden="true" />
              <h2>{t("moments.loadErrorTitle")}</h2>
              <p>{detail.error}</p>
              <div className="moments-state-actions">
                <button type="button" className="moments-btn-secondary" onClick={onBack}>
                  {t("moments.backToFeed")}
                </button>
                <button type="button" className="moments-btn-primary" onClick={detail.refresh}>
                  {t("moments.retry")}
                </button>
              </div>
            </div>
          ) : detail.post ? (
            <MomentPostCard
              connection={connection}
              accountId={accountId}
              post={detail.post}
              contacts={contacts}
              account={account}
              mode="detail"
              onOpenAlbum={onOpenAlbum}
              onOpenDetail={onOpenDetail}
              onPostUpdated={detail.setPost}
              onReloadPost={detail.reloadSilent}
              onPostDeleted={(deletedId, profileError) => {
                detail.markDeleted();
                composer?.notifyDeleted(deletedId, profileError);
                onBack();
              }}
            />
          ) : null}
        </div>
      </div>
    </div>
  );
}
