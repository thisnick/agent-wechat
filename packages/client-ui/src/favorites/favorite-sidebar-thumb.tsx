import { useEffect, useState } from "react";
import { Play } from "lucide-react";
import type { Favorite, FavoriteDataItem, FavoriteSummary } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { MediaFrame } from "../media-frame.tsx";
import { useVisible } from "../visible.tsx";
import { isFavoriteAssetCached } from "./favorite-media-store.ts";
import { findSidebarThumbnailItem } from "./favorites-helpers.ts";
import { FavoriteTypeIcon } from "./favorites-sidebar.tsx";
import { useFavoriteAssetBlob, useFavoriteItemMedia } from "./use-favorite-media.ts";

const THUMB_ELIGIBLE_TYPES = new Set(["image", "video", "sight", "note"]);

/**
 * Lazily loaded rounded square thumbnail for a Favorites sidebar row (`image`, `video`,
 * `sight`, or `note` carrying a picture/video attachment), showing a shimmer/spinner while
 * loading and falling back to `FavoriteTypeIcon`.
 */
export function FavoriteSidebarThumb({
  connection,
  account,
  item,
  detail,
  ensureDetail,
}: {
  connection: Connection;
  account: string;
  item: FavoriteSummary;
  detail?: Favorite;
  ensureDetail: (favoriteId: number) => void;
}) {
  const { element, visible } = useVisible<HTMLSpanElement>();
  const [brokenUrl, setBrokenUrl] = useState("");

  const needsDetail = visible && item.status === "complete" && !detail && THUMB_ELIGIBLE_TYPES.has(item.type);
  useEffect(() => {
    if (needsDetail) ensureDetail(item.id);
  }, [needsDetail, ensureDetail, item.id]);

  const thumbItem = findSidebarThumbnailItem(item, detail);
  const media = useFavoriteItemMedia(connection.favoriteMedia, account, item.id, thumbItem?.dataId, {
    enabled: visible && Boolean(thumbItem?.dataId),
    autoDownload: true,
  });

  const displayAsset = isFavoriteAssetCached(media.thumbnail)
    ? media.thumbnail
    : isFavoriteAssetCached(media.original) && media.original?.kind === "image"
      ? media.original
      : undefined;
  const blob = useFavoriteAssetBlob(connection.favoriteMedia, displayAsset, visible);
  const broken = Boolean(blob.url && brokenUrl === blob.url);
  const isVideo = thumbItem?.type === "video" || thumbItem?.type === "sight";
  const thumbLoading =
    visible &&
    !broken &&
    !blob.url &&
    (needsDetail ||
      (Boolean(thumbItem?.dataId) &&
        (!media.state.loaded ||
          media.thumbnailView.kind === "loading" ||
          media.thumbnailView.kind === "downloading" ||
          (Boolean(displayAsset) && blob.loading))));

  if (blob.url && !broken) {
    return (
      <span ref={element} className="fav-row-thumb">
        <img src={blob.url} alt="" loading="lazy" onError={() => setBrokenUrl(blob.url)} />
        {isVideo && (
          <span className="fav-row-thumb-play" aria-hidden="true">
            <Play size={10} fill="currentColor" strokeWidth={1.5} />
          </span>
        )}
      </span>
    );
  }

  if (thumbLoading) {
    return (
      <span ref={element} className="fav-row-thumb">
        <MediaFrame loading compact ariaLabel={t("media.loadingImage")} />
      </span>
    );
  }

  return (
    <span ref={element} className="fav-row-icon">
      <FavoriteTypeIcon type={item.type} size={15} />
    </span>
  );
}

/** Compact thumbnail preview for an existing note attachment in the rich note editor. */
export function FavoriteAttachmentThumb({
  connection,
  account,
  favoriteId,
  item,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  item: FavoriteDataItem;
}) {
  const [brokenUrl, setBrokenUrl] = useState("");
  const isVisual = item.type === "image" || item.type === "video" || item.type === "sight";
  const media = useFavoriteItemMedia(connection.favoriteMedia, account, favoriteId, item.dataId, {
    enabled: isVisual && Boolean(item.dataId),
    autoDownload: isVisual,
  });

  const displayAsset = isFavoriteAssetCached(media.thumbnail)
    ? media.thumbnail
    : isFavoriteAssetCached(media.original) && media.original?.kind === "image"
      ? media.original
      : undefined;
  const blob = useFavoriteAssetBlob(connection.favoriteMedia, displayAsset, isVisual);
  const broken = Boolean(blob.url && brokenUrl === blob.url);
  const thumbLoading =
    isVisual &&
    Boolean(item.dataId) &&
    !broken &&
    !blob.url &&
    (!media.state.loaded || media.thumbnailView.kind === "loading" || media.thumbnailView.kind === "downloading" || (Boolean(displayAsset) && blob.loading));

  if (blob.url && !broken) {
    return (
      <span className="fav-note-att-thumb">
        <img src={blob.url} alt="" onError={() => setBrokenUrl(blob.url)} />
        {(item.type === "video" || item.type === "sight") && (
          <span className="fav-row-thumb-play" aria-hidden="true">
            <Play size={10} fill="currentColor" strokeWidth={1.5} />
          </span>
        )}
      </span>
    );
  }

  if (thumbLoading) {
    return (
      <span className="fav-note-att-thumb">
        <MediaFrame loading compact ariaLabel={t("media.loadingImage")} />
      </span>
    );
  }

  return (
    <span className="fav-note-att-icon">
      <FavoriteTypeIcon type={item.type} size={16} />
    </span>
  );
}
