import { useEffect, useState } from "react";
import { Download, ImageOff, Loader2, RotateCw, X } from "lucide-react";
import type { FavoriteDataItem } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { fileSize } from "../file-size.ts";
import { t } from "../i18n.ts";
import { MediaLightbox } from "../media-lightbox.tsx";
import { classifyFavoriteMediaError, isFavoriteAssetCached, isFavoritePhotoLoading } from "./favorite-media-store.ts";
import { saveFavoriteAssetToDisk, useFavoriteAssetBlob, useFavoriteItemMedia } from "./use-favorite-media.ts";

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
  const [saving, setSaving] = useState(false);
  const [saveWhenReady, setSaveWhenReady] = useState(false);
  const [saveError, setSaveError] = useState("");

  const originalAsset = media.original;
  const target = originalAsset ?? media.thumbnail;
  const targetReady = isFavoriteAssetCached(target);
  const targetView = target === originalAsset ? media.originalView : media.thumbnailView;
  const downloading = targetView.kind === "downloading";
  const showLoadOriginal = Boolean(originalAsset && !isFavoriteAssetCached(originalAsset) && media.originalView.kind === "pending");
  const originalSize = media.originalView.byteLength;

  useEffect(() => {
    if (!saveWhenReady || !target || !isFavoriteAssetCached(target)) return;
    setSaveWhenReady(false);
    setSaving(true);
    setSaveError("");
    void saveFavoriteAssetToDisk(connection.session.client, target, item.title?.trim() || "photo.jpg")
      .catch((err) => setSaveError(classifyFavoriteMediaError(err).message))
      .finally(() => setSaving(false));
  }, [saveWhenReady, target, connection.session.client, item.title]);

  useEffect(() => {
    if (!saveWhenReady) return;
    if (targetView.kind === "failed" || targetView.kind === "expired" || targetView.kind === "unsupported" || targetView.kind === "not_found") {
      setSaveWhenReady(false);
      if (targetView.error) setSaveError(targetView.error.message);
    }
  }, [saveWhenReady, targetView.kind, targetView.error]);

  async function handleDownloadSave() {
    if (!target || saving || downloading) return;
    setSaveError("");
    if (targetReady) {
      setSaving(true);
      try {
        await saveFavoriteAssetToDisk(connection.session.client, target, item.title?.trim() || "photo.jpg");
      } catch (err) {
        setSaveError(classifyFavoriteMediaError(err).message);
      } finally {
        setSaving(false);
      }
      return;
    }
    if (targetView.kind === "pending" || (targetView.kind === "failed" && targetView.retryable)) {
      setSaveWhenReady(true);
      void media.download(target);
    }
  }

  return (
    <div className="fav-lightbox-tools">
      {showLoadOriginal && originalAsset && (
        <button type="button" className="fav-lightbox-btn" onClick={() => void media.download(originalAsset)}>
          {originalSize ? t("favorites.loadFullPhotoSize", { size: fileSize(originalSize) }) : t("favorites.loadFullPhoto")}
        </button>
      )}
      {downloading && target && (
        <span className="fav-lightbox-progress" role="status">
          <Loader2 size={13} className="fav-spin" aria-hidden="true" />
          <span>
            {targetView.progress !== undefined ? t("favorites.downloadingPercent", { percent: targetView.progress }) : t("favorites.downloadingFile")}
          </span>
          {targetView.canCancel && (
            <button
              type="button"
              className="fav-lightbox-cancel"
              aria-label={t("favorites.cancelDownload")}
              onClick={() => {
                setSaveWhenReady(false);
                void media.cancel(target.id);
              }}
            >
              <X size={12} aria-hidden="true" />
            </button>
          )}
        </span>
      )}
      {target && (targetReady || targetView.kind === "pending" || (targetView.kind === "failed" && targetView.retryable)) && (
        <button type="button" className="fav-lightbox-btn" disabled={saving || downloading} onClick={() => void handleDownloadSave()}>
          <Download size={13} aria-hidden="true" />
          <span>{saving ? t("favorites.savingFile") : targetReady ? t("favorites.saveFile") : t("favorites.downloadFile")}</span>
        </button>
      )}
      {saveError && (
        <span className="fav-lightbox-tool-error" role="alert">
          {saveError}
        </span>
      )}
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

  const displayAsset = isFavoriteAssetCached(media.original) ? media.original : isFavoriteAssetCached(media.thumbnail) ? media.thumbnail : undefined;
  const blob = useFavoriteAssetBlob(connection.favoriteMedia, displayAsset, Boolean(displayAsset));
  const primaryAsset = media.original ?? media.thumbnail;
  const primaryView = primaryAsset === media.original ? media.originalView : media.thumbnailView;

  if (blob.url) {
    return <img className="media-preview" src={blob.url} alt={item.title?.trim() || t("favorites.typeImage")} />;
  }

  if (isFavoritePhotoLoading(media.thumbnail, media.thumbnailView, primaryView, media.state, blob.loading)) {
    return (
      <div className="fav-lightbox-state media-placeholder" role="status" aria-label={t("favorites.loadingPhoto")}>
        <span className="media-spinner" />
      </div>
    );
  }

  const activeError = blob.error ?? primaryView.error ?? media.state.error;
  const isTerminal =
    primaryView.kind === "expired" ||
    primaryView.kind === "unsupported" ||
    primaryView.kind === "not_found" ||
    primaryView.kind === "failed" ||
    Boolean(blob.error);

  if (isTerminal) {
    const canRetry = Boolean(blob.error ? blob.error.retryable : primaryView.retryable);
    const handleRetry = () => {
      if (blob.error) {
        blob.retry();
      } else if (primaryAsset) {
        void media.download(primaryAsset);
      } else {
        void media.refresh();
      }
    };
    return (
      <div className="fav-lightbox-state" role="status">
        <ImageOff size={26} strokeWidth={1.6} aria-hidden="true" />
        <p>{activeError?.message || t("favorites.mediaFailed")}</p>
        {canRetry && (
          <button type="button" className="fav-lightbox-btn" onClick={handleRetry}>
            <RotateCw size={13} aria-hidden="true" />
            <span>{t("favorites.retry")}</span>
          </button>
        )}
      </div>
    );
  }

  if (primaryView.kind === "pending" && primaryAsset) {
    return (
      <div className="fav-lightbox-state" role="status">
        <button type="button" className="fav-lightbox-btn" onClick={() => void media.download(primaryAsset)}>
          {primaryView.byteLength ? t("favorites.loadFullPhotoSize", { size: fileSize(primaryView.byteLength) }) : t("favorites.loadFullPhoto")}
        </button>
      </div>
    );
  }

  return (
    <div className="fav-lightbox-state media-placeholder" role="status" aria-label={t("favorites.loadingPhoto")}>
      <span className="media-spinner" />
    </div>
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

  if (blob.url) {
    return <img className="media-preview" src={blob.url} alt="" />;
  }
  return (
    <div className="media-placeholder" aria-hidden="true">
      <span className="media-spinner" />
    </div>
  );
}
