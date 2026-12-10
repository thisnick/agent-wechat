import { useState } from "react";
import { ArrowUpRight, Check, Copy, MapPin, Paperclip, Trash2, X } from "lucide-react";
import type { Favorite, FavoriteDataItem } from "@agent-wechat/shared";
import { fileSize } from "../file-size.ts";
import { t } from "../i18n.ts";
import { InfoPopover } from "../info-popover.tsx";
import { googleMapsCoordinateTarget, googleMapsLocationTarget } from "../location-target.ts";
import { router } from "../router.ts";
import { readableError } from "../session.ts";
import { sharedLinkTarget } from "../shared-link-target.ts";
import { Icon, Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import {
  FavoriteActionError,
  favoriteCopyText,
  favoriteDisplayTitle,
  favoriteTypeLabel,
  formatFavoriteFullDate,
  groupChatHistoryMessages,
  isPlainTextNote,
  noteBodyText,
  noteVisibleAttachments,
} from "./favorites-helpers.ts";
import { FavoriteTypeIcon } from "./favorites-sidebar.tsx";
import { AddTagPopover, ConfirmFavoriteActionDialog } from "./favorite-tags-popover.tsx";
import type { FavoritesState } from "./use-favorites.ts";
import "./favorite-detail.css";

function AttachmentMetadataRows({ items, title, body }: { items: readonly FavoriteDataItem[]; title: string; body: string }) {
  if (items.length === 0) return null;
  const counts = new Map<string, number>();
  const rows = items.map((item) => {
    const base = `${item.type}:${item.title ?? ""}:${item.format ?? ""}:${item.size ?? ""}:${item.description ?? ""}`;
    const seen = (counts.get(base) ?? 0) + 1;
    counts.set(base, seen);
    return { key: `${base}#${seen}`, item };
  });
  return (
    <div className="fav-attachments">
      {rows.map(({ key, item }) => {
        const label = item.title?.trim() || item.description?.trim() || favoriteTypeLabel(item.type);
        const meta = [item.format?.replace(/^\./, "").toUpperCase(), item.size != null && item.size > 0 ? fileSize(item.size) : null]
          .filter(Boolean)
          .join(" · ");
        return (
          <div key={key} className="fav-meta-row">
            <span className="fav-meta-icon">
              <FavoriteTypeIcon type={item.type} size={15} />
            </span>
            <span className="fav-meta-copy">
              <strong className="fav-meta-name">{label}</strong>
              {meta && <span className="fav-meta-sub">{meta}</span>}
            </span>
            <InfoPopover label={title} title={title} placement="bottom" align="end">
              <p>{body}</p>
            </InfoPopover>
          </div>
        );
      })}
    </div>
  );
}

function FavoriteLocationBody({ favorite }: { favorite: Favorite }) {
  const loc = favorite.location;
  const [copied, setCopied] = useState(false);
  if (!loc) return null;
  const latitude = loc.latitude;
  const longitude = loc.longitude;
  const hasCoords = latitude != null && longitude != null;
  const coords = hasCoords ? `${latitude}, ${longitude}` : "";
  const mapTarget = hasCoords
    ? googleMapsLocationTarget({
        name: loc.poiName ?? "",
        address: loc.label ?? "",
        latitude,
        longitude,
      })
    : null;
  const pinTarget = hasCoords ? googleMapsCoordinateTarget({ latitude, longitude }) : null;
  const openTarget = mapTarget ?? pinTarget;

  return (
    <div className="fav-location-card">
      <div className="fav-location-head">
        <MapPin size={16} strokeWidth={1.8} aria-hidden="true" />
        <div>
          <strong>{loc.poiName?.trim() || t("locationMessage.sharedLocation")}</strong>
          {loc.label?.trim() && loc.label.trim() !== loc.poiName?.trim() && <p>{loc.label.trim()}</p>}
        </div>
      </div>
      {hasCoords && (
        <div className="fav-location-foot">
          <span>{coords}</span>
          <div className="fav-location-actions">
            {openTarget && (
              <a className="fav-link-action" href={openTarget} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
                <span>{t("locationMessage.viewPin")}</span>
                <ArrowUpRight size={13} aria-hidden="true" />
              </a>
            )}
            <button
              type="button"
              className="fav-subtle-btn"
              onClick={() => {
                void navigator.clipboard
                  .writeText(coords)
                  .then(() => {
                    setCopied(true);
                    setTimeout(() => setCopied(false), 1800);
                  })
                  .catch(() => {});
              }}
            >
              {copied ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
              <span>{copied ? t("locationMessage.copied") : t("favorites.copy")}</span>
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function FavoriteDetailBody({ favorite }: { favorite: Favorite }) {
  if (favorite.status === "pending") {
    return (
      <div className="fav-detail-pending" role="status">
        <div className="fav-shimmer-line long" />
        <div className="fav-shimmer-line medium" />
        <div className="fav-shimmer-line short" />
        <p>{t("favorites.loadingItemDetails")}</p>
      </div>
    );
  }

  if (favorite.type === "note") {
    const body = noteBodyText(favorite);
    const attachments = noteVisibleAttachments(favorite);
    return (
      <div className="fav-prose-section">
        {body && <div className="fav-prose">{body}</div>}
        <AttachmentMetadataRows items={attachments} title={t("favorites.metadataOnlyTitle")} body={t("favorites.metadataOnlyBody")} />
      </div>
    );
  }

  if (favorite.type === "text") {
    return <div className="fav-prose">{favorite.description ?? favorite.title ?? ""}</div>;
  }

  if (favorite.type === "link") {
    const target = sharedLinkTarget(favorite.link?.url ?? null);
    const linkTitle = favorite.link?.title?.trim() || favorite.title?.trim() || target?.host || t("favorites.typeLink");
    const linkDesc = favorite.link?.description?.trim() || favorite.description?.trim();
    return (
      <div className="fav-link-card">
        {target ? (
          <a className="fav-link-anchor" href={target.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
            <span className="fav-link-host">
              <span>{target.host}</span>
              <ArrowUpRight size={14} aria-hidden="true" />
            </span>
            <strong className="fav-link-title">{linkTitle}</strong>
            {linkDesc && <p className="fav-link-desc">{linkDesc}</p>}
            <span className="fav-link-url">{target.href}</span>
          </a>
        ) : (
          <div className="fav-link-anchor">
            <strong className="fav-link-title">{linkTitle}</strong>
            {linkDesc && <p className="fav-link-desc">{linkDesc}</p>}
            {favorite.link?.url && <span className="fav-link-url">{favorite.link.url}</span>}
          </div>
        )}
      </div>
    );
  }

  if (favorite.type === "location") {
    return <FavoriteLocationBody favorite={favorite} />;
  }

  if (favorite.type === "chat_history") {
    const rows = groupChatHistoryMessages(favorite.chatHistory ?? []);
    return (
      <div className="fav-transcript">
        {rows.length === 0 ? (
          <p className="fav-muted-note">{favorite.description || t("favorites.emptyChatHistory")}</p>
        ) : (
          rows.map((row) => {
            if (row.kind === "message") {
              return (
                <article key={row.index} className="fav-transcript-row">
                  <header className="fav-transcript-head">
                    <strong>{row.message.senderName?.trim() || t("favorites.unknownSender")}</strong>
                    {row.message.time && <time>{row.message.time}</time>}
                  </header>
                  <p className="fav-transcript-text">{row.message.description ?? ""}</p>
                </article>
              );
            }
            const names = row.items.map((entry) => entry.description?.trim()).filter((value): value is string => Boolean(value));
            const summary =
              row.items.length === 1
                ? names[0] || favoriteTypeLabel(row.items[0].type)
                : names.length > 0
                  ? t("favorites.nestedAttachmentsNamed", {
                      count: row.items.length,
                      names: names.slice(0, 2).join(", "),
                    })
                  : t("favorites.nestedAttachmentsCount", { count: row.items.length });
            return (
              <div key={row.index} className="fav-transcript-attachment">
                {(row.senderName || row.time) && (
                  <div className="fav-transcript-head">
                    <strong>{row.senderName?.trim() || t("favorites.unknownSender")}</strong>
                    {row.time && <time>{row.time}</time>}
                  </div>
                )}
                <div className="fav-meta-row compact">
                  <span className="fav-meta-icon">
                    <Paperclip size={14} aria-hidden="true" />
                  </span>
                  <span className="fav-meta-copy">
                    <span className="fav-meta-name">{summary}</span>
                  </span>
                  <InfoPopover label={t("favorites.nestedAttachmentsInfoLabel")} title={t("favorites.nestedAttachmentsTitle")} placement="bottom" align="end">
                    <p>{t("favorites.nestedAttachmentsBody")}</p>
                  </InfoPopover>
                </div>
              </div>
            );
          })
        )}
      </div>
    );
  }

  const items: FavoriteDataItem[] =
    favorite.dataItems.length > 0
      ? favorite.dataItems
      : [
          {
            type: favorite.type,
            typeCode: favorite.typeCode,
            title: favorite.title,
            description: favorite.description,
            format: null,
            size: null,
          },
        ];

  return (
    <div className="fav-prose-section">
      {favorite.description && favorite.description !== favorite.title && <p className="fav-prose">{favorite.description}</p>}
      <AttachmentMetadataRows items={items} title={t("favorites.metadataOnlyTitle")} body={t("favorites.metadataOnlyBody")} />
    </div>
  );
}

/** Editorial detail pane for one saved favorite item (`favorite` route). */
export function FavoriteDetail({ here, favoriteId, favorites }: { here: { server: string; account: string }; favoriteId: number; favorites: FavoritesState }) {
  const detail = favorites.activeDetail;
  const summary = favorites.items.find((item) => item.id === favoriteId);
  const [copied, setCopied] = useState(false);
  const [tagBusy, setTagBusy] = useState(false);
  const [actionStatus, setActionStatus] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);

  const activeItem = detail ?? summary ?? null;
  const copyText = detail ? favoriteCopyText(detail) : "";
  const savedDate = formatFavoriteFullDate(detail?.createdAt ?? detail?.updatedAt ?? summary?.createdAt ?? summary?.updatedAt ?? null);
  const readOnlyNote = detail?.type === "note" && !isPlainTextNote(detail);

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
            {copyText && (
              <button
                type="button"
                className="fav-action-btn"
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
            <button type="button" className="fav-action-btn danger" aria-label={t("favorites.deleteItem")} onClick={() => setConfirmDelete(true)}>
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
            <h2 className="fav-detail-title">{favoriteDisplayTitle(detail, detail)}</h2>
            <div className="fav-detail-tags">
              {detail.tags.map((tag) => (
                <span key={tag.id} className="fav-tag-chip">
                  <span>{tag.name ?? `#${tag.id}`}</span>
                  <button
                    type="button"
                    className="fav-tag-chip-remove"
                    aria-label={t("favorites.removeTagFromItem", { name: tag.name ?? `#${tag.id}` })}
                    disabled={tagBusy}
                    onClick={() => void removeTag(tag.id)}
                  >
                    <X size={11} aria-hidden="true" />
                  </button>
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

            <FavoriteDetailBody favorite={detail} />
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
