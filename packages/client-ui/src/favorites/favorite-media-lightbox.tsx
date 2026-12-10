import type { FavoriteDataItem } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { fileSize } from "../file-size.ts";
import { t } from "../i18n.ts";
import { ProgressiveImage } from "../media-frame.tsx";
import { MediaLightbox } from "../media-lightbox.tsx";
import { isFavoriteAssetCached, isFavoritePhotoLoading } from "./favorite-media-store.ts";
import { FavoriteDownloadControl } from "./favorite-media-views.tsx";
import { useFavoriteAssetBlob, useFavoriteItemMedia } from "./use-favorite-media.ts";

export type FavoritePhotoItem = FavoriteDataItem & { dataId: string };

/** Full-screen modal lightbox for photos in a favorite or note, reusing `MediaLightbox`. */
export function FavoriteMediaLightbox({
  connection,
  account,
  favoriteId,
  title,
  photos,
  index,
  onSelect,
  onClose,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  title: string;
  photos: readonly FavoritePhotoItem[];
  index: number | null;
  onSelect: (nextIndex: number) => void;
  onClose: () => void;
}) {
  const open = index !== null && index >= 0 && index < photos.length;
  const activeIndex = open ? index : 0;
  const current = open ? photos[activeIndex] : undefined;

  return (
    <MediaLightbox
      open={open}
      items={photos}
      index={activeIndex}
      getKey={(item) => `${favoriteId}:${item.dataId}`}
      isImage={() => true}
      getItemLabel={(item, position) => item.title?.trim() || `${t("photoViewer.photo")} ${position + 1}`}
      headerInfo={
        current && (
          <>
            <strong>{current.title?.trim() || title}</strong>
            <span aria-live="polite">{t("favorites.photoCounter", { index: activeIndex + 1, total: photos.length })}</span>
          </>
        )
      }
      headerTools={
        current ? (
          <FavoriteLightboxTools key={`${favoriteId}:${current.dataId}`} connection={connection} account={account} favoriteId={favoriteId} item={current} />
        ) : undefined
      }
      renderStage={(item) => (
        <FavoriteLightboxStage key={`${favoriteId}:${item.dataId}`} connection={connection} account={account} favoriteId={favoriteId} item={item} />
      )}
      renderThumbnail={(item) => <FavoriteLightboxThumb connection={connection} account={account} favoriteId={favoriteId} item={item} />}
      canPrevious={activeIndex > 0}
      canNext={activeIndex < photos.length - 1}
      onMove={(direction) => {
        const next = activeIndex + direction;
        if (next >= 0 && next < photos.length) onSelect(next);
      }}
      onSelect={onSelect}
      onClose={onClose}
    />
  );
}

function FavoriteLightboxTools({
  connection,
  account,
  favoriteId,
  item,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  item: FavoritePhotoItem;
}) {
  const media = useFavoriteItemMedia(connection.favoriteMedia, account, favoriteId, item.dataId, {
    enabled: true,
    autoDownload: true,
  });

  const originalAsset = media.original;
  const target = originalAsset ?? media.thumbnail;
  const targetView = target === originalAsset ? media.originalView : media.thumbnailView;
  const showLoadOriginal = Boolean(originalAsset && !isFavoriteAssetCached(originalAsset) && media.originalView.kind === "pending");
  const originalSize = media.originalView.byteLength;

  return (
    <div className="fav-lightbox-tools">
      {showLoadOriginal && originalAsset && (
        <button type="button" className="fav-lightbox-btn" onClick={() => void media.download(originalAsset)}>
          {originalSize ? t("favorites.loadFullPhotoSize", { size: fileSize(originalSize) }) : t("favorites.loadFullPhoto")}
        </button>
      )}
      <FavoriteDownloadControl
        connection={connection}
        account={account}
        asset={target}
        view={targetView}
        mediaKind="image"
        fallbackName={item.title?.trim()}
        onDownload={media.download}
        onCancel={media.cancel}
      />
    </div>
  );
}

function FavoriteLightboxStage({
  connection,
  account,
  favoriteId,
  item,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  item: FavoritePhotoItem;
}) {
  const media = useFavoriteItemMedia(connection.favoriteMedia, account, favoriteId, item.dataId, {
    enabled: true,
    autoDownload: true,
  });

  const thumbBlob = useFavoriteAssetBlob(connection.favoriteMedia, media.thumbnail, isFavoriteAssetCached(media.thumbnail));
  const origBlob = useFavoriteAssetBlob(connection.favoriteMedia, media.original, isFavoriteAssetCached(media.original));
  const primaryAsset = media.original ?? media.thumbnail;
  const primaryView = primaryAsset === media.original ? media.originalView : media.thumbnailView;

  const hasVisual = Boolean(thumbBlob.url || origBlob.url);
  const origUpgrading = Boolean(media.original && (media.originalView.kind === "downloading" || (isFavoriteAssetCached(media.original) && origBlob.loading)));
  const initialLoading =
    !hasVisual && isFavoritePhotoLoading(media.thumbnail, media.thumbnailView, primaryView, media.state, thumbBlob.loading || origBlob.loading);

  if (!hasVisual && !initialLoading && !origBlob.error && !thumbBlob.error && primaryView.kind === "pending" && primaryAsset) {
    return (
      <div className="fav-lightbox-state" role="status">
        <button type="button" className="fav-lightbox-btn" onClick={() => void media.download(primaryAsset)}>
          {primaryView.byteLength ? t("favorites.loadFullPhotoSize", { size: fileSize(primaryView.byteLength) }) : t("favorites.loadFullPhoto")}
        </button>
      </div>
    );
  }

  const activeError = origBlob.error ?? (hasVisual ? media.originalView.error : (thumbBlob.error ?? primaryView.error ?? media.state.error));
  const isTerminal =
    primaryView.kind === "expired" ||
    primaryView.kind === "unsupported" ||
    primaryView.kind === "not_found" ||
    primaryView.kind === "failed" ||
    Boolean(origBlob.error) ||
    Boolean(!hasVisual && thumbBlob.error);
  const canRetry = Boolean(origBlob.error ? origBlob.error.retryable : thumbBlob.error ? thumbBlob.error.retryable : primaryView.retryable);

  const handleRetry = () => {
    if (origBlob.error) {
      origBlob.retry();
    } else if (thumbBlob.error) {
      thumbBlob.retry();
    } else if (primaryAsset) {
      void media.download(primaryAsset);
    } else {
      void media.refresh();
    }
  };

  return (
    <ProgressiveImage
      src={origBlob.url}
      previewSrc={thumbBlob.url}
      loading={initialLoading || origUpgrading}
      error={isTerminal ? activeError?.message || t("favorites.mediaFailed") : ""}
      retryable={canRetry}
      onRetry={handleRetry}
      dark
      fit="contain"
      alt={item.title?.trim() || t("favorites.typeImage")}
      loadingLabel={t("favorites.loadingPhoto")}
      imgClassName="media-preview"
    />
  );
}

function FavoriteLightboxThumb({
  connection,
  account,
  favoriteId,
  item,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  item: FavoritePhotoItem;
}) {
  const media = useFavoriteItemMedia(connection.favoriteMedia, account, favoriteId, item.dataId, {
    enabled: true,
    autoDownload: true,
  });
  const thumbAsset = isFavoriteAssetCached(media.thumbnail) ? media.thumbnail : isFavoriteAssetCached(media.original) ? media.original : undefined;
  const blob = useFavoriteAssetBlob(connection.favoriteMedia, thumbAsset, Boolean(thumbAsset));
  const loading = !blob.url && (!media.state.loaded || media.thumbnailView.kind === "downloading" || media.originalView.kind === "downloading" || blob.loading);

  return <ProgressiveImage src={blob.url} loading={loading} compact dark alt="" loadingLabel={t("favorites.loadingPhoto")} imgClassName="media-preview" />;
}
