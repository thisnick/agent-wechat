import { useState } from "react";
import { ArrowUpRight, Check, Copy, MapPin, Paperclip } from "lucide-react";
import type { Favorite, FavoriteDataItem } from "@agent-wechat/shared";
import { fileSize } from "../file-size.ts";
import { t } from "../i18n.ts";
import { InfoPopover } from "../info-popover.tsx";
import { googleMapsCoordinateTarget, googleMapsLocationTarget } from "../location-target.ts";
import { sharedLinkTarget } from "../shared-link-target.ts";
import { favoriteTypeLabel, groupChatHistoryMessages, noteBodyText, noteVisibleAttachments } from "./favorites-helpers.ts";
import { FavoriteTypeIcon } from "./favorites-sidebar.tsx";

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

/** Type-specific read-only body renderer for a favorite item. */
export function FavoriteDetailBody({ favorite }: { favorite: Favorite }) {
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
            dataId: null,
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
