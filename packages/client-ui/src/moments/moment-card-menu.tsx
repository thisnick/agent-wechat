import { Download, MoreHorizontal, Pin, PinOff, Trash2 } from "lucide-react";
import { useRef } from "react";
import { t } from "../i18n.ts";
import type { MomentPostDownloadAction } from "../media-download.ts";
import { Spinner } from "../primitives/spinner.tsx";
import { useDismissableLayer } from "../use-dismissable-layer.ts";

/**
 * Overflow menu (`···`) for `MomentPostCard`: Pin/Unpin to album (own posts only),
 * View post (feed mode), Download media, and Delete (own posts only).
 */
export function MomentCardMenu({
  mode,
  isOwnPost,
  pinned,
  pinPending,
  pinPermissionDenied,
  downloadAction,
  downloadingMedia,
  open,
  onToggleOpen,
  onClose,
  onViewDetail,
  onTogglePin,
  onDownloadMedia,
  onDelete,
}: {
  mode: "feed" | "detail";
  isOwnPost: boolean;
  pinned: boolean;
  pinPending: boolean;
  pinPermissionDenied: boolean;
  downloadAction: MomentPostDownloadAction | null;
  downloadingMedia: boolean;
  open: boolean;
  onToggleOpen: () => void;
  onClose: () => void;
  onViewDetail: () => void;
  onTogglePin: () => void;
  onDownloadMedia: () => void;
  onDelete: () => void;
}) {
  const menuRef = useRef<HTMLDivElement>(null);

  useDismissableLayer(open, {
    isInside: (target) => Boolean(menuRef.current?.contains(target)),
    onDismiss: onClose,
  });

  return (
    <div ref={menuRef} className="moments-card-menu-wrap">
      <button
        type="button"
        className="moments-more-btn"
        aria-label={t("moments.postActions")}
        aria-expanded={open}
        aria-haspopup="menu"
        aria-busy={downloadingMedia || pinPending || undefined}
        onClick={onToggleOpen}
      >
        {downloadingMedia ? <Spinner size="xs" /> : <MoreHorizontal size={18} strokeWidth={1.8} />}
      </button>
      {open && (
        <div className="moments-card-menu" role="menu">
          {isOwnPost && (
            <button
              type="button"
              role="menuitem"
              disabled={pinPending || pinPermissionDenied}
              title={pinPermissionDenied ? t("moments.pinPermissionDenied") : undefined}
              onClick={() => {
                onClose();
                onTogglePin();
              }}
            >
              {pinned ? <PinOff size={14} strokeWidth={1.8} aria-hidden="true" /> : <Pin size={14} strokeWidth={1.8} aria-hidden="true" />}
              <span>{pinned ? t("moments.unpinFromAlbum") : t("moments.pinToAlbum")}</span>
            </button>
          )}
          {mode === "feed" && (
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                onClose();
                onViewDetail();
              }}
            >
              {t("moments.viewPost")}
            </button>
          )}
          {downloadAction && (
            <button
              type="button"
              role="menuitem"
              disabled={downloadingMedia}
              onClick={() => {
                onClose();
                onDownloadMedia();
              }}
            >
              <Download size={14} strokeWidth={1.8} aria-hidden="true" />
              <span>
                {downloadAction.kind === "all"
                  ? t("moments.downloadAll")
                  : downloadAction.mediaKind === "video"
                    ? t("moments.downloadVideo")
                    : t("moments.downloadPhoto")}
              </span>
            </button>
          )}
          {isOwnPost && (
            <button
              type="button"
              role="menuitem"
              className="is-danger"
              onClick={() => {
                onClose();
                onDelete();
              }}
            >
              <Trash2 size={14} strokeWidth={1.8} aria-hidden="true" />
              <span>{t("moments.delete")}</span>
            </button>
          )}
        </div>
      )}
    </div>
  );
}
