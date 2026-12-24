import { useMemo, useState } from "react";
import { ArrowUpRight, BookOpen, Check, Copy, Grid2x2, MapPin, Music, Paperclip } from "lucide-react";
import type { Favorite, FavoriteDataItem, FavoriteDataType, FavoriteType } from "@agent-wechat/shared";
import { isArticleUrl } from "../article-reader.ts";
import { ArticleReaderDialog } from "../article-reader.tsx";
import type { Connection } from "../connection.ts";
import { emojiText } from "../emoji-text.ts";
import { fileSize } from "../file-size.ts";
import { t } from "../i18n.ts";
import { googleMapsCoordinateTarget, googleMapsLocationTarget } from "../location-target.ts";
import { sharedLinkTarget } from "../shared-link-target.ts";
import { FavoriteChannelsView } from "./favorite-channels-view.tsx";
import { FavoriteMediaLightbox, type FavoritePhotoItem } from "./favorite-media-lightbox.tsx";
import { FavoriteDataItemView } from "./favorite-media-views.tsx";
import { FavoriteNoteBody } from "./favorite-note-body.tsx";
import { FavoriteTypeIcon } from "./favorites-sidebar.tsx";
import { favoriteDisplayTitle, favoriteTypeLabel, groupChatHistoryMessages, isNoteBodyDataItem } from "./favorites-helpers.ts";
import "../message-summary.css";

function FavoriteLocationBody({ favorite }: { favorite: Favorite }) {
  const loc = favorite.location;
  const [copied, setCopied] = useState(false);
  if (!loc) return null;
  const latitude = loc.latitude;
  const longitude = loc.longitude;
  const hasCoords = latitude != null && longitude != null;
  const mapPlace = hasCoords
    ? { latitude, longitude, wechatLatitude: loc.wechatLatitude ?? undefined, wechatLongitude: loc.wechatLongitude ?? undefined }
    : null;
  const coords = hasCoords ? `${latitude}, ${longitude}` : "";
  const mapTarget = mapPlace
    ? googleMapsLocationTarget({
        name: loc.poiName ?? "",
        address: loc.label ?? "",
        ...mapPlace,
      })
    : null;
  const pinTarget = mapPlace ? googleMapsCoordinateTarget(mapPlace) : null;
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

function keyDataItems(items: readonly FavoriteDataItem[]): { key: string; item: FavoriteDataItem }[] {
  const counts = new Map<string, number>();
  return items.map((item) => {
    const base = item.dataId ?? `${item.type}:${item.title ?? ""}:${item.format ?? ""}:${item.size ?? ""}:${item.description ?? ""}`;
    const seen = (counts.get(base) ?? 0) + 1;
    counts.set(base, seen);
    return { key: `${base}#${seen}`, item };
  });
}

function FavoriteReadOnlyCard({
  type,
  title,
  description,
  meta,
}: {
  type: FavoriteType | FavoriteDataType;
  title?: string | null;
  description?: string | null;
  meta?: string | null;
}) {
  const kindLabel = favoriteTypeLabel(type);
  const heading = title?.trim() || description?.trim() || kindLabel;
  const subline = description?.trim() && description.trim() !== heading ? description.trim() : meta?.trim() || "";
  return (
    <div className={`bubble summary-card fav-summary-card${type === "mini_program" ? " summary-miniprogram" : ""}`}>
      {type === "mini_program" ? (
        <div className="summary-card-stack">
          <div className="summary-card-head">
            <Grid2x2 size={13} aria-hidden="true" />
            <span>{kindLabel}</span>
          </div>
          <span className="summary-card-title">{emojiText(heading)}</span>
          {subline && <span className="summary-card-sub">{emojiText(subline)}</span>}
        </div>
      ) : (
        <div className="summary-card-body">
          <span className="summary-card-icon" aria-hidden="true">
            <FavoriteTypeIcon type={type} size={17} />
          </span>
          <div className="summary-card-copy">
            <span className="summary-card-title">{emojiText(heading)}</span>
            {subline && <span className="summary-card-sub">{emojiText(subline)}</span>}
          </div>
        </div>
      )}
      <div className="summary-card-foot">
        <span>{kindLabel}</span>
        <span>{t("messageSummary.viewInWechat")}</span>
      </div>
    </div>
  );
}

/** Type-specific read-only body renderer for a favorite item, with interactive media, Channels, and Article Reader. */
export function FavoriteDetailBody({ connection, account, favorite }: { connection: Connection; account: string; favorite: Favorite }) {
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null);
  const [readingArticle, setReadingArticle] = useState(false);

  const photos = useMemo<FavoritePhotoItem[]>(
    () => favorite.dataItems.filter((item): item is FavoritePhotoItem => item.type === "image" && Boolean(item.dataId) && !isNoteBodyDataItem(item)),
    [favorite.dataItems],
  );

  function openPhoto(dataId: string) {
    const found = photos.findIndex((item) => item.dataId === dataId);
    if (found >= 0) setLightboxIndex(found);
  }

  const lightbox =
    photos.length > 0 ? (
      <FavoriteMediaLightbox
        connection={connection}
        account={account}
        favoriteId={favorite.id}
        title={favoriteDisplayTitle(favorite, favorite)}
        photos={photos}
        index={lightboxIndex}
        onSelect={setLightboxIndex}
        onClose={() => setLightboxIndex(null)}
      />
    ) : null;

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
    return (
      <>
        <FavoriteNoteBody connection={connection} account={account} favorite={favorite} onOpenPhoto={openPhoto} />
        {lightbox}
      </>
    );
  }

  if (favorite.type === "text") {
    return <div className="fav-prose">{favorite.description ?? favorite.title ?? ""}</div>;
  }

  if (favorite.type === "channels" || favorite.channels) {
    return <FavoriteChannelsView connection={connection} account={account} favorite={favorite} />;
  }

  if (favorite.type === "link") {
    const target = sharedLinkTarget(favorite.link?.url ?? null);
    const linkTitle = favorite.link?.title?.trim() || favorite.title?.trim() || target?.host || t("favorites.typeLink");
    const linkDesc = favorite.link?.description?.trim() || favorite.description?.trim();
    const isArticle = Boolean(target && isArticleUrl(favorite.link?.url));

    if (target && isArticle) {
      return (
        <>
          <div className="fav-link-card is-article">
            <button
              type="button"
              className="fav-link-anchor fav-link-read-trigger"
              aria-haspopup="dialog"
              aria-label={linkTitle}
              onClick={() => setReadingArticle(true)}
            >
              <span className="fav-link-host">
                <span>{target.host}</span>
              </span>
              <strong className="fav-link-title">{emojiText(linkTitle)}</strong>
              {linkDesc && <p className="fav-link-desc">{emojiText(linkDesc)}</p>}
              <span className="fav-link-url">{target.href}</span>
            </button>
            <div className="fav-article-actions">
              <button
                type="button"
                className="shared-link-read"
                aria-haspopup="dialog"
                aria-label={t("articleReader.readTitle", { title: linkTitle })}
                onClick={() => setReadingArticle(true)}
              >
                <BookOpen aria-hidden="true" size={14} />
                {t("articleReader.read")}
              </button>
              <a className="fav-article-original" href={target.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
                <span>{t("articleReader.openOriginal")}</span>
                <ArrowUpRight aria-hidden="true" size={14} />
              </a>
            </div>
          </div>
          {readingArticle && (
            <ArticleReaderDialog
              source={{ kind: "favorite", accountId: account, favoriteId: favorite.id }}
              fallbackTitle={linkTitle}
              fallbackUrl={target.href}
              connection={connection}
              close={() => setReadingArticle(false)}
            />
          )}
        </>
      );
    }

    return (
      <div className={`fav-link-card${target ? "" : " is-static"}`}>
        {target ? (
          <a className="fav-link-anchor" href={target.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
            <span className="fav-link-host">
              <span>{target.host}</span>
              <ArrowUpRight size={14} aria-hidden="true" />
            </span>
            <strong className="fav-link-title">{emojiText(linkTitle)}</strong>
            {linkDesc && <p className="fav-link-desc">{emojiText(linkDesc)}</p>}
            <span className="fav-link-url">{target.href}</span>
          </a>
        ) : (
          <div className="fav-link-static">
            <strong className="fav-link-title">{emojiText(linkTitle)}</strong>
            {linkDesc && <p className="fav-link-desc">{emojiText(linkDesc)}</p>}
            <span className="fav-link-static-foot">{t("messageSummary.viewInWechat")}</span>
          </div>
        )}
      </div>
    );
  }

  if (favorite.type === "music") {
    const target = sharedLinkTarget(favorite.link?.url ?? null);
    const title = favorite.title?.trim() || favorite.dataItems[0]?.title?.trim() || t("favorites.typeMusic");
    const desc = favorite.description?.trim() || favorite.dataItems[0]?.description?.trim();
    if (target) {
      return (
        <div className="fav-link-card">
          <a className="fav-link-anchor" href={target.href} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer">
            <span className="fav-link-host">
              <Music size={13} aria-hidden="true" />
              <span>{target.host}</span>
              <ArrowUpRight size={14} aria-hidden="true" />
            </span>
            <strong className="fav-link-title">{emojiText(title)}</strong>
            {desc && <p className="fav-link-desc">{emojiText(desc)}</p>}
          </a>
        </div>
      );
    }
    return <FavoriteReadOnlyCard type="music" title={title} description={desc} />;
  }

  if (favorite.type === "mini_program" || favorite.type === "voice" || favorite.type === "other") {
    return <FavoriteReadOnlyCard type={favorite.type} title={favorite.title} description={favorite.description} />;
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
                <p className="fav-transcript-attachment-note">
                  <Paperclip size={13} aria-hidden="true" />
                  <span>{summary}</span>
                </p>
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
            htmlId: null,
            type: favorite.type,
            typeCode: favorite.typeCode,
            title: favorite.title,
            description: favorite.description,
            format: null,
            size: null,
          },
        ];

  const rows = keyDataItems(items);

  return (
    <div className="fav-prose-section">
      {favorite.description && favorite.description !== favorite.title && <p className="fav-prose">{favorite.description}</p>}
      <div className="fav-attachments">
        {rows.map(({ key, item }) => {
          if (item.dataId) {
            return <FavoriteDataItemView key={key} connection={connection} account={account} favoriteId={favorite.id} item={item} onOpenPhoto={openPhoto} />;
          }
          const meta = [item.format?.replace(/^\./, "").toUpperCase(), item.size != null && item.size > 0 ? fileSize(item.size) : null]
            .filter(Boolean)
            .join(" · ");
          return <FavoriteReadOnlyCard key={key} type={item.type} title={item.title} description={item.description} meta={meta} />;
        })}
      </div>
      {lightbox}
    </div>
  );
}
