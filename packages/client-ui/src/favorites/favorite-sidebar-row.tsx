import { Star } from "lucide-react";
import type { Favorite, FavoriteSummary } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import { favoriteDisplaySubtitle, favoriteDisplayTitle, formatFavoriteShortDate } from "./favorites-helpers.ts";
import { FavoriteSidebarThumb } from "./favorite-sidebar-thumb.tsx";

/** One saved favorite row in the Favorites sidebar, showing a filled star only when `starred === true`. */
export function FavoriteSidebarRow({
  connection,
  here,
  item,
  detail,
  selected,
  ensureDetail,
  onSelect,
}: {
  connection: Connection;
  here: { server: string; account: string };
  item: FavoriteSummary;
  detail: Favorite | undefined;
  selected: boolean;
  ensureDetail: (favoriteId: number) => void;
  onSelect: () => void;
}) {
  const title = favoriteDisplayTitle(item, detail);
  const subtitle = favoriteDisplaySubtitle(item, detail);
  const dateLabel = formatFavoriteShortDate(item.createdAt ?? item.updatedAt);

  return (
    <button
      type="button"
      className={`fav-row ${selected ? "selected" : ""} ${item.status === "pending" ? "pending" : ""}`}
      aria-current={selected ? "page" : undefined}
      onClick={() => {
        onSelect();
        router.push({ name: "favorite", ...here, favorite: String(item.id) });
      }}
    >
      <FavoriteSidebarThumb connection={connection} account={here.account} item={item} detail={detail} ensureDetail={ensureDetail} />
      <span className="fav-row-copy">
        <span className="fav-row-top">
          <strong className="fav-row-title">{title}</strong>
          <span className="fav-row-meta">
            {item.starred === true && (
              <span className="fav-row-star" title={t("favorites.starred")}>
                <Star size={12} strokeWidth={1.9} aria-hidden="true" />
                <span className="sr-only">{t("favorites.starred")}</span>
              </span>
            )}
            {dateLabel && <time className="fav-row-date">{dateLabel}</time>}
          </span>
        </span>
        {item.status === "pending" ? <span className="fav-row-shimmer" aria-hidden="true" /> : subtitle && <span className="fav-row-preview">{subtitle}</span>}
        {item.tags.length > 0 && (
          <span className="fav-row-tags">
            {item.tags.slice(0, 2).map((tag) => (
              <span key={tag.id} className="fav-row-tag">
                {tag.name ?? `#${tag.id}`}
              </span>
            ))}
          </span>
        )}
      </span>
    </button>
  );
}
