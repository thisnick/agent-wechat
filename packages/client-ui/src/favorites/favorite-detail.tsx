import { useEffect, useRef, useState } from "react";
import { NativeApiError } from "@agent-wechat/shared";
import { AlertCircle, Check, Copy, Pencil, Share2, Star, Trash2 } from "lucide-react";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { InfoPopover } from "../info-popover.tsx";
import { useMomentComposer } from "../moments/moment-composer-context.tsx";
import { prefillFromFavorite } from "../moments/moment-composer-state.ts";
import { Spinner } from "../primitives/spinner.tsx";
import { router } from "../router.ts";
import { readableError } from "../session.ts";
import { CloseButton, Icon, Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import { FavoriteDetailBody } from "./favorite-detail-body.tsx";
import { FavoriteNoteEditor } from "./favorite-note-editor.tsx";
import { FavoriteActionError, favoriteCopyText, favoriteDisplayTitle, favoriteTypeLabel, formatFavoriteFullDate, isEditableNote } from "./favorites-helpers.ts";
import { FavoriteTypeIcon } from "./favorites-sidebar.tsx";
import { AddTagPopover, ConfirmFavoriteActionDialog } from "./favorite-tags-popover.tsx";
import type { FavoritesState } from "./use-favorites.ts";
import "./favorite-detail.css";

/** Editorial detail pane for one saved favorite item (`favorite` route). */
export function FavoriteDetail({
  connection,
  here,
  favoriteId,
  favorites,
}: {
  connection: Connection;
  here: { server: string; account: string };
  favoriteId: number;
  favorites: FavoritesState;
}) {
  const detail = favorites.activeDetail;
  const summary = favorites.items.find((item) => item.id === favoriteId);
  const momentComposer = useMomentComposer();
  const [copied, setCopied] = useState(false);
  const [tagBusy, setTagBusy] = useState(false);
  const [starBusy, setStarBusy] = useState(false);
  const [starError, setStarError] = useState("");
  const [starPermissionDenied, setStarPermissionDenied] = useState(false);
  const [actionStatus, setActionStatus] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [editing, setEditing] = useState(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  if (editing && detail) {
    return (
      <FavoriteNoteEditor
        key={detail.id}
        connection={connection}
        here={here}
        favorite={detail}
        favorites={favorites}
        onSaved={(message) => {
          setEditing(false);
          setActionStatus(message);
        }}
        onReloadedOriginal={() => {
          setEditing(false);
          setActionStatus(t("favorites.originalReloaded"));
        }}
        onCancel={() => setEditing(false)}
      />
    );
  }

  const activeItem = detail ?? summary ?? null;
  const copyText = detail ? favoriteCopyText(detail) : "";
  const savedDate = formatFavoriteFullDate(detail?.createdAt ?? detail?.updatedAt ?? summary?.createdAt ?? summary?.updatedAt ?? null);
  const canEditNote = detail != null && isEditableNote(detail);
  const readOnlyNote = detail?.type === "note" && detail.status === "complete" && !canEditNote;
  const momentPrefill = detail && momentComposer ? prefillFromFavorite(detail) : null;

  async function toggleStar() {
    if (!detail || starBusy || starPermissionDenied) return;
    const nextStarred = detail.starred !== true;
    setStarBusy(true);
    setStarError("");
    try {
      await favorites.setFavoriteStarred(detail.id, nextStarred);
    } catch (err) {
      if (!mountedRef.current) return;
      if (err instanceof NativeApiError && err.status === 403) {
        setStarPermissionDenied(true);
        setStarError(t("favorites.starPermissionDenied"));
      } else {
        setStarError(readableError(err));
      }
    } finally {
      if (mountedRef.current) setStarBusy(false);
    }
  }

  async function removeTag(tagId: number) {
    if (!detail || tagBusy) return;
    setTagBusy(true);
    setActionStatus("");
    try {
      const reply = await favorites.updateItemTags(detail.id, { removeTags: [tagId] });
      if (reply.tags.some((entry) => entry.outcome !== "applied")) {
        setActionStatus(t("favorites.tagChangePending"));
      }
    } catch (err) {
      setActionStatus(readableError(err));
    } finally {
      setTagBusy(false);
    }
  }

  return (
    <div className="fav-detail-shell">
      <header className="fav-detail-topbar">
        <div className="fav-detail-topbar-left">
          <button
            type="button"
            className="icon-btn back-btn"
            aria-label={t("favorites.backToFavorites")}
            onClick={() => router.push({ name: "favorites", ...here })}
          >
            <Icon name="back" />
          </button>
          {activeItem && (
            <span className="fav-type-pill">
              <FavoriteTypeIcon type={activeItem.type} size={13} />
              <span>{favoriteTypeLabel(activeItem.type)}</span>
            </span>
          )}
          {savedDate && <span className="fav-saved-date">{t("favorites.savedOn", { date: savedDate })}</span>}
          {detail && detail.starred === null && (
            <span className="fav-star-unknown-note">
              <InfoPopover label={t("favorites.starUnknownLabel")} placement="bottom" align="start">
                <p>{t("favorites.starUnknownBody")}</p>
              </InfoPopover>
            </span>
          )}
          {readOnlyNote && (
            <span className="fav-readonly-wrap">
              <span className="fav-readonly-pill">{t("favorites.readOnly")}</span>
              <InfoPopover label={t("favorites.readOnlyNoteLabel")} title={t("favorites.readOnlyNoteTitle")} placement="bottom" align="start">
                <p>{t("favorites.readOnlyNoteBody")}</p>
              </InfoPopover>
            </span>
          )}
        </div>
        {detail && (
          <div className="fav-detail-actions">
            <button
              type="button"
              className={`fav-action-btn fav-star-btn${!starBusy && detail.starred === true ? " is-starred" : ""}`}
              aria-label={starBusy ? t("favorites.savingStar") : detail.starred === true ? t("favorites.starred") : t("favorites.star")}
              aria-pressed={detail.starred === true}
              disabled={starBusy || starPermissionDenied}
              title={starPermissionDenied ? t("favorites.starPermissionDenied") : detail.starred === true ? t("favorites.starred") : t("favorites.star")}
              onClick={() => void toggleStar()}
            >
              {starBusy ? <Spinner size="xs" tone="accent" /> : <Star size={14} strokeWidth={1.8} aria-hidden="true" />}
              <span>{starBusy ? t("favorites.savingStar") : detail.starred === true ? t("favorites.starred") : t("favorites.star")}</span>
            </button>
            {momentPrefill && momentComposer && (
              <button
                type="button"
                className="fav-action-btn"
                aria-label={t("moments.shareToMoments")}
                title={t("moments.shareToMoments")}
                onClick={() => momentComposer.openComposer(momentPrefill)}
              >
                <Share2 size={14} aria-hidden="true" />
                <span>{t("moments.shareToMoments")}</span>
              </button>
            )}
            {canEditNote && (
              <button
                type="button"
                className="fav-action-btn"
                aria-label={t("favorites.edit")}
                title={t("favorites.edit")}
                onClick={() => {
                  setActionStatus("");
                  favorites.clearNotice();
                  setEditing(true);
                }}
              >
                <Pencil size={14} aria-hidden="true" />
                <span>{t("favorites.edit")}</span>
              </button>
            )}
            {copyText && (
              <button
                type="button"
                className="fav-action-btn"
                aria-label={copied ? t("messageActions.copied") : t("favorites.copy")}
                title={copied ? t("messageActions.copied") : t("favorites.copy")}
                onClick={() => {
                  void navigator.clipboard
                    .writeText(copyText)
                    .then(() => {
                      setCopied(true);
                      setTimeout(() => setCopied(false), 1800);
                    })
                    .catch(() => setActionStatus(t("messageActions.couldnTCopyText")));
                }}
              >
                {copied ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                <span>{copied ? t("messageActions.copied") : t("favorites.copy")}</span>
              </button>
            )}
            <button
              type="button"
              className="fav-action-btn danger"
              aria-label={t("favorites.deleteItem")}
              title={t("favorites.delete")}
              onClick={() => setConfirmDelete(true)}
            >
              <Trash2 size={14} aria-hidden="true" />
              <span>{t("favorites.delete")}</span>
            </button>
          </div>
        )}
      </header>

      <div className="fav-detail-scroll">
        {favorites.securityCheckRequired && (
          <div className="fav-inline-notice">
            <Notice tone="error">
              <NoticeTitle>{t("favorites.securityCheckTitle")}</NoticeTitle>
              <NoticeDescription>{t("favorites.securityCheckBody")}</NoticeDescription>
              <NoticeAction>
                <button type="button" onClick={favorites.retry}>
                  {t("favorites.retry")}
                </button>
              </NoticeAction>
            </Notice>
          </div>
        )}

        {favorites.detailLoading && !detail ? (
          <div className="fav-detail-card">
            <div className="fav-detail-pending" role="status">
              <div className="fav-shimmer-line title" />
              <div className="fav-shimmer-line long" />
              <div className="fav-shimmer-line medium" />
            </div>
          </div>
        ) : favorites.detailError && !detail ? (
          <div className="fav-detail-card">
            <Notice tone="error">
              <NoticeTitle>{t("favorites.couldntLoadItem")}</NoticeTitle>
              <NoticeDescription>{favorites.detailError}</NoticeDescription>
              <NoticeAction>
                <button type="button" onClick={favorites.retry}>
                  {t("favorites.retry")}
                </button>
              </NoticeAction>
            </Notice>
          </div>
        ) : detail ? (
          <article className="fav-detail-card">
            {starError && (
              <div className="fav-star-error" role="alert">
                <AlertCircle size={15} strokeWidth={1.8} aria-hidden="true" />
                <span>{starError}</span>
              </div>
            )}
            <h2 className="fav-detail-title">{favoriteDisplayTitle(detail, detail)}</h2>
            <div className="fav-detail-tags">
              {detail.tags.map((tag) => (
                <span key={tag.id} className="fav-tag-chip">
                  <span>{tag.name ?? `#${tag.id}`}</span>
                  <CloseButton
                    size="2xs"
                    shape="circle"
                    className="fav-tag-chip-remove"
                    label={t("favorites.removeTagFromItem", { name: tag.name ?? `#${tag.id}` })}
                    title={false}
                    disabled={tagBusy}
                    onClick={() => void removeTag(tag.id)}
                  />
                </span>
              ))}
              <AddTagPopover
                favorite={detail}
                allTags={favorites.tags}
                busy={tagBusy}
                onAddTag={async (tag) => {
                  setTagBusy(true);
                  setActionStatus("");
                  try {
                    const reply = await favorites.updateItemTags(detail.id, { addTags: [tag] });
                    if (reply.tags.some((entry) => entry.outcome !== "applied")) {
                      setActionStatus(t("favorites.tagChangePending"));
                    }
                  } finally {
                    setTagBusy(false);
                  }
                }}
              />
            </div>

            {(actionStatus || favorites.notice) && (
              <p className="fav-action-status" role="status">
                {actionStatus || favorites.notice}
              </p>
            )}

            <FavoriteDetailBody key={detail.id} connection={connection} account={here.account} favorite={detail} />
          </article>
        ) : null}
      </div>

      {confirmDelete && detail && (
        <ConfirmFavoriteActionDialog
          title={t("favorites.deleteItemConfirmTitle")}
          description={t("favorites.deleteItemConfirmBody")}
          confirmLabel={t("favorites.deleteItem")}
          onConfirm={async () => {
            const reply = await favorites.deleteFavorite(detail.id);
            if (reply.outcome === "applied") {
              router.replace({ name: "favorites", ...here });
              return;
            }
            throw new FavoriteActionError(reply.outcome === "unconfirmed" ? t("favorites.deleteUnconfirmed") : t("favorites.changeRefused"));
          }}
          onClose={() => setConfirmDelete(false)}
        />
      )}
    </div>
  );
}
