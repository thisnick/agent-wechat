import { useEffect, useState } from "react";
import { AlertCircle, Download, ImageOff, Loader2, Play, RotateCw, X } from "lucide-react";
import type { FavoriteDataItem } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { fileSize } from "../file-size.ts";
import { t } from "../i18n.ts";
import {
  classifyFavoriteMediaError,
  isFavoriteAssetCached,
  isFavoritePhotoLoading,
  resolveFavoriteAssetView,
  type FavoriteAssetView,
} from "./favorite-media-store.ts";
import { favoriteTypeLabel } from "./favorites-helpers.ts";
import { FavoriteTypeIcon } from "./favorites-sidebar.tsx";
import { saveFavoriteAssetToDisk, useFavoriteAssetBlob, useFavoriteItemMedia } from "./use-favorite-media.ts";
import "./favorite-media.css";

/** Compact metadata row fallback for non-downloadable or non-media attachments. */
export function FavoriteAttachmentFallbackRow({ item }: { item: FavoriteDataItem }) {
  const label = item.title?.trim() || item.description?.trim() || favoriteTypeLabel(item.type);
  const meta = [item.format?.replace(/^\./, "").toUpperCase(), item.size != null && item.size > 0 ? fileSize(item.size) : null].filter(Boolean).join(" · ");
  return (
    <div className="fav-meta-row">
      <span className="fav-meta-icon">
        <FavoriteTypeIcon type={item.type} size={15} />
      </span>
      <span className="fav-meta-copy">
        <strong className="fav-meta-name">{label}</strong>
        {meta && <span className="fav-meta-sub">{meta}</span>}
      </span>
    </div>
  );
}

/** Interactive picture preview card with thumbnail auto-load, on-demand full-res, and lightbox trigger. */
export function FavoritePhotoCard({
  connection,
  account,
  favoriteId,
  item,
  onOpenLightbox,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  item: FavoriteDataItem & { dataId: string };
  onOpenLightbox?: () => void;
}) {
  const media = useFavoriteItemMedia(connection.favoriteMedia, account, favoriteId, item.dataId, {
    enabled: true,
    autoDownload: true,
  });

  const originalAsset = media.original;
  const displayAsset = isFavoriteAssetCached(originalAsset) ? originalAsset : isFavoriteAssetCached(media.thumbnail) ? media.thumbnail : undefined;
  const blob = useFavoriteAssetBlob(connection.favoriteMedia, displayAsset, Boolean(displayAsset));
  const primaryAsset = originalAsset ?? media.thumbnail;
  const primaryView = primaryAsset === originalAsset ? media.originalView : media.thumbnailView;
  const originalCancelled = Boolean(originalAsset && (originalAsset.state === "cancelled" || media.state.jobs[originalAsset.id]?.state === "cancelled"));
  const originalNeedsTap = Boolean(
    originalAsset &&
      !isFavoriteAssetCached(originalAsset) &&
      media.originalView.kind === "pending" &&
      (originalAsset.autoDownloadAllowed !== true || originalCancelled),
  );
  const originalDownloading = Boolean(originalAsset && media.originalView.kind === "downloading");
  const originalError =
    originalAsset &&
    !isFavoriteAssetCached(originalAsset) &&
    (media.originalView.kind === "expired" ||
      media.originalView.kind === "unsupported" ||
      media.originalView.kind === "failed" ||
      media.originalView.kind === "not_found")
      ? media.originalView
      : null;

  const alt = item.title?.trim() || t("favorites.typeImage");

  if (blob.url) {
    return (
      <figure className="fav-photo-card">
        <div className="fav-photo-frame">
          {onOpenLightbox ? (
            <button type="button" className="fav-photo-trigger" aria-label={t("favorites.openPhoto")} onClick={onOpenLightbox}>
              <img src={blob.url} alt={alt} loading="lazy" />
            </button>
          ) : (
            <img src={blob.url} alt={alt} loading="lazy" />
          )}
        </div>
        {(originalNeedsTap || originalDownloading || originalError) && (
          <figcaption className="fav-photo-bar">
            {originalNeedsTap && originalAsset && (
              <button type="button" className="fav-media-pill-btn" onClick={() => void media.download(originalAsset)}>
                <Download size={12} aria-hidden="true" />
                <span>
                  {media.originalView.byteLength
                    ? t("favorites.loadFullPhotoSize", { size: fileSize(media.originalView.byteLength) })
                    : t("favorites.loadFullPhoto")}
                </span>
              </button>
            )}
            {originalDownloading && originalAsset && (
              <span className="fav-media-progress-inline" role="status">
                <Loader2 size={12} className="fav-spin" aria-hidden="true" />
                <span>
                  {media.originalView.progress !== undefined
                    ? t("favorites.downloadingPercent", { percent: media.originalView.progress })
                    : t("favorites.downloadingFile")}
                </span>
                {media.originalView.canCancel && (
                  <button type="button" className="fav-media-text-btn" onClick={() => void media.cancel(originalAsset.id)}>
                    {t("favorites.cancelDownload")}
                  </button>
                )}
              </span>
            )}
            {originalError && (
              <span className="fav-media-inline-error" role="status">
                <AlertCircle size={12} aria-hidden="true" />
                <span>{originalError.error?.message || t("favorites.mediaFailed")}</span>
                {originalError.retryable && originalAsset && (
                  <button type="button" className="fav-media-text-btn" onClick={() => void media.download(originalAsset)}>
                    {t("favorites.retry")}
                  </button>
                )}
              </span>
            )}
          </figcaption>
        )}
      </figure>
    );
  }

  const loading = isFavoritePhotoLoading(media.thumbnail, media.thumbnailView, primaryView, media.state, blob.loading);
  const loadingView = primaryView.kind === "downloading" ? primaryView : media.thumbnailView.kind === "downloading" ? media.thumbnailView : primaryView;
  const loadingAsset = loadingView === media.thumbnailView ? media.thumbnail : primaryAsset;
  const activeError = blob.error ?? primaryView.error ?? media.state.error;
  const canRetry = Boolean(blob.error ? blob.error.retryable : primaryView.retryable);
  function handleRetry() {
    if (blob.error) {
      blob.retry();
    } else if (primaryAsset) {
      void media.download(primaryAsset);
    } else {
      void media.refresh();
    }
  }

  return (
    <div className="fav-media-placeholder-card" role="status">
      {loading ? (
        <>
          <Loader2 size={18} className="fav-spin" aria-hidden="true" />
          <span>{loadingView.progress !== undefined ? t("favorites.downloadingPercent", { percent: loadingView.progress }) : t("favorites.loadingPhoto")}</span>
          {loadingView.canCancel && loadingAsset && (
            <button type="button" className="fav-subtle-btn" onClick={() => void media.cancel(loadingAsset.id)}>
              {t("favorites.cancelDownload")}
            </button>
          )}
        </>
      ) : !blob.error && primaryView.kind === "pending" && primaryAsset ? (
        <>
          <FavoriteTypeIcon type="image" size={20} />
          <button type="button" className="fav-subtle-btn" onClick={() => void media.download(primaryAsset)}>
            {primaryView.byteLength ? t("favorites.loadFullPhotoSize", { size: fileSize(primaryView.byteLength) }) : t("favorites.loadMedia")}
          </button>
        </>
      ) : (
        <>
          <ImageOff size={20} aria-hidden="true" />
          <span className="fav-media-error-text">{activeError?.message || t("favorites.mediaFailed")}</span>
          {canRetry && (
            <button type="button" className="fav-subtle-btn" onClick={handleRetry}>
              <RotateCw size={12} aria-hidden="true" />
              <span>{t("favorites.retry")}</span>
            </button>
          )}
        </>
      )}
    </div>
  );
}

function FavoriteVideoPosterStage({
  posterUrl,
  loading,
  progress,
  canCancel,
  errorMessage,
  canRetry,
  playDisabled,
  onPlay,
  onCancel,
}: {
  posterUrl: string;
  loading: boolean;
  progress: number | undefined;
  canCancel: boolean;
  errorMessage: string;
  canRetry: boolean;
  playDisabled: boolean;
  onPlay: () => void;
  onCancel: () => void;
}) {
  return (
    <div className="fav-video-poster-stage">
      {posterUrl && <img className="fav-video-poster-img" src={posterUrl} alt="" loading="lazy" />}
      <div className="fav-video-poster-overlay">
        {loading ? (
          <div className="fav-video-loading" role="status">
            <Loader2 size={22} className="fav-spin" aria-hidden="true" />
            <span>{progress !== undefined ? t("favorites.downloadingPercent", { percent: progress }) : t("favorites.loadingVideo")}</span>
            {progress !== undefined && <progress className="fav-media-progress" value={progress} max={100} />}
            {canCancel && (
              <button type="button" className="fav-video-overlay-btn" onClick={onCancel}>
                <X size={12} aria-hidden="true" />
                <span>{t("favorites.cancelDownload")}</span>
              </button>
            )}
          </div>
        ) : errorMessage ? (
          <div className="fav-video-error" role="status">
            <AlertCircle size={20} aria-hidden="true" />
            <span>{errorMessage}</span>
            {canRetry && (
              <button type="button" className="fav-video-overlay-btn" onClick={onPlay}>
                <RotateCw size={12} aria-hidden="true" />
                <span>{t("favorites.retry")}</span>
              </button>
            )}
          </div>
        ) : (
          <button type="button" className="fav-video-play-btn" aria-label={t("favorites.playVideo")} disabled={playDisabled} onClick={onPlay}>
            <Play size={22} fill="currentColor" strokeWidth={1.5} aria-hidden="true" />
          </button>
        )}
      </div>
    </div>
  );
}

/** 16:9 poster card that auto-loads cover thumbnail only, downloads video on Play, and plays inline. */
export function FavoriteVideoCard({
  connection,
  account,
  favoriteId,
  item,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  item: FavoriteDataItem & { dataId: string };
}) {
  const media = useFavoriteItemMedia(connection.favoriteMedia, account, favoriteId, item.dataId, {
    enabled: true,
    autoDownload: true,
  });
  const [wantsPlay, setWantsPlay] = useState(false);
  const [playError, setPlayError] = useState("");
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");

  const originalAsset = media.original;
  const posterBlob = useFavoriteAssetBlob(connection.favoriteMedia, media.thumbnail, isFavoriteAssetCached(media.thumbnail));
  const videoReady = isFavoriteAssetCached(originalAsset);
  const videoBlob = useFavoriteAssetBlob(connection.favoriteMedia, originalAsset, wantsPlay && videoReady);
  const label = item.title?.trim() || originalAsset?.filename?.trim() || favoriteTypeLabel(item.type);
  const sizeBytes = media.originalView.byteLength ?? item.size;
  const downloading = media.originalView.kind === "downloading";

  function handlePlayClick() {
    if (!originalAsset) {
      if (media.state.error?.retryable) void media.refresh();
      return;
    }
    setPlayError("");
    setSaveError("");
    setWantsPlay(true);
    if (videoReady && videoBlob.error) {
      videoBlob.retry();
      return;
    }
    if (!videoReady && (media.originalView.kind === "pending" || (media.originalView.kind === "failed" && media.originalView.retryable))) {
      void media.download(originalAsset);
    }
  }

  async function handleSave() {
    if (!originalAsset || saving) return;
    setSaveError("");
    if (!videoReady) {
      if (media.originalView.kind === "pending" || (media.originalView.kind === "failed" && media.originalView.retryable)) {
        void media.download(originalAsset);
      }
      return;
    }
    setSaving(true);
    try {
      await saveFavoriteAssetToDisk(connection.session.client, originalAsset, label || "video.mp4");
    } catch (err) {
      setSaveError(classifyFavoriteMediaError(err).message);
    } finally {
      setSaving(false);
    }
  }

  const terminalError: FavoriteAssetView | null =
    !videoReady &&
    (media.originalView.kind === "expired" ||
      media.originalView.kind === "unsupported" ||
      media.originalView.kind === "failed" ||
      media.originalView.kind === "not_found")
      ? media.originalView
      : null;

  const posterErrorMessage =
    terminalError || playError || videoBlob.error ? playError || videoBlob.error?.message || terminalError?.error?.message || t("favorites.mediaFailed") : "";

  return (
    <div className="fav-video-card">
      {wantsPlay && videoReady && videoBlob.url && !playError ? (
        <div className="fav-video-stage">
          <video
            className="fav-video-player"
            src={videoBlob.url}
            poster={posterBlob.url || undefined}
            controls
            playsInline
            autoPlay
            onError={() => setPlayError(t("favorites.videoPlayError"))}
          >
            <track kind="captions" />
          </video>
        </div>
      ) : (
        <FavoriteVideoPosterStage
          posterUrl={posterBlob.url}
          loading={downloading || (wantsPlay && videoReady && videoBlob.loading)}
          progress={media.originalView.progress}
          canCancel={Boolean(media.originalView.canCancel && originalAsset)}
          errorMessage={posterErrorMessage}
          canRetry={Boolean(terminalError?.retryable || (videoReady && videoBlob.error?.retryable && originalAsset))}
          playDisabled={!originalAsset && media.state.loaded}
          onPlay={handlePlayClick}
          onCancel={() => {
            setWantsPlay(false);
            if (originalAsset) void media.cancel(originalAsset.id);
          }}
        />
      )}

      <div className="fav-video-foot">
        <div className="fav-video-meta">
          <strong className="fav-meta-name">{label}</strong>
          {sizeBytes != null && sizeBytes > 0 && <span className="fav-meta-sub">{fileSize(sizeBytes)}</span>}
        </div>
        {originalAsset && (videoReady || media.originalView.kind === "pending" || (media.originalView.kind === "failed" && media.originalView.retryable)) && (
          <button type="button" className="fav-subtle-btn" disabled={saving || downloading} onClick={() => void handleSave()}>
            <Download size={13} aria-hidden="true" />
            <span>{saving ? t("favorites.savingFile") : videoReady ? t("favorites.saveFile") : t("favorites.downloadFile")}</span>
          </button>
        )}
      </div>
      {saveError && (
        <p className="fav-media-foot-error" role="alert">
          {saveError}
        </p>
      )}
    </div>
  );
}

/** Downloadable file card for file favorites and note file attachments (never auto-downloads). */
export function FavoriteFileCard({
  connection,
  account,
  favoriteId,
  item,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  item: FavoriteDataItem & { dataId: string };
}) {
  const media = useFavoriteItemMedia(connection.favoriteMedia, account, favoriteId, item.dataId, {
    enabled: true,
    autoDownload: false,
  });
  const [saving, setSaving] = useState(false);
  const [saveWhenReady, setSaveWhenReady] = useState(false);
  const [saveError, setSaveError] = useState("");

  const original = media.original ?? media.state.assets[0];
  const view = resolveFavoriteAssetView(original, media.state);
  const ready = isFavoriteAssetCached(original);
  const downloading = view.kind === "downloading";

  const filename = item.title?.trim() || original?.filename?.trim() || favoriteTypeLabel("file");
  const formatBadge = item.format?.replace(/^\./, "").trim().toUpperCase() || "";
  const sizeBytes = view.byteLength ?? item.size;

  useEffect(() => {
    if (!saveWhenReady || !original || !isFavoriteAssetCached(original)) return;
    setSaveWhenReady(false);
    setSaving(true);
    setSaveError("");
    void saveFavoriteAssetToDisk(connection.session.client, original, filename)
      .catch((err) => setSaveError(classifyFavoriteMediaError(err).message))
      .finally(() => setSaving(false));
  }, [saveWhenReady, original, connection.session.client, filename]);

  useEffect(() => {
    if (!saveWhenReady) return;
    if (view.kind === "failed" || view.kind === "expired" || view.kind === "unsupported" || view.kind === "not_found") {
      setSaveWhenReady(false);
    }
  }, [saveWhenReady, view.kind]);

  async function handleAction() {
    if (!original || saving || downloading) return;
    setSaveError("");
    if (ready) {
      setSaving(true);
      try {
        await saveFavoriteAssetToDisk(connection.session.client, original, filename);
      } catch (err) {
        setSaveError(classifyFavoriteMediaError(err).message);
      } finally {
        setSaving(false);
      }
      return;
    }
    if (view.kind === "pending" || (view.kind === "failed" && view.retryable)) {
      setSaveWhenReady(true);
      void media.download(original);
    }
  }

  const errorMessage =
    saveError ||
    (view.kind === "expired" || view.kind === "unsupported" || view.kind === "not_found" || view.kind === "failed"
      ? (view.error?.message ?? media.state.error?.message ?? "")
      : "");

  return (
    <div className="fav-file-card">
      <div className="fav-file-main">
        <span className="fav-meta-icon">
          <FavoriteTypeIcon type="file" size={16} />
        </span>
        <span className="fav-meta-copy">
          <strong className="fav-meta-name">{filename}</strong>
          <span className="fav-file-sub">
            {formatBadge && <span className="fav-format-badge">{formatBadge}</span>}
            {sizeBytes != null && sizeBytes > 0 && <span className="fav-meta-sub">{fileSize(sizeBytes)}</span>}
          </span>
        </span>
        <div className="fav-file-actions">
          {downloading && original ? (
            <>
              <span className="fav-media-progress-inline" role="status">
                <Loader2 size={12} className="fav-spin" aria-hidden="true" />
                <span>{view.progress !== undefined ? `${view.progress}%` : t("favorites.downloadingFile")}</span>
              </span>
              {(view.canCancel || view.cancelling) && (
                <button
                  type="button"
                  className="fav-subtle-btn"
                  disabled={view.cancelling}
                  onClick={() => {
                    setSaveWhenReady(false);
                    void media.cancel(original.id);
                  }}
                >
                  {view.cancelling ? t("favorites.cancellingDownload") : t("favorites.cancelDownload")}
                </button>
              )}
            </>
          ) : view.kind === "loading" ? (
            <Loader2 size={14} className="fav-spin fav-muted-icon" aria-hidden="true" />
          ) : ready ? (
            <button type="button" className="fav-subtle-btn" disabled={saving} onClick={() => void handleAction()}>
              <Download size={13} aria-hidden="true" />
              <span>{saving ? t("favorites.savingFile") : t("favorites.saveFile")}</span>
            </button>
          ) : view.kind === "pending" && original ? (
            <button type="button" className="fav-subtle-btn" onClick={() => void handleAction()}>
              <Download size={13} aria-hidden="true" />
              <span>{t("favorites.downloadFile")}</span>
            </button>
          ) : view.kind === "failed" && view.retryable && original ? (
            <button type="button" className="fav-subtle-btn" onClick={() => void handleAction()}>
              <RotateCw size={13} aria-hidden="true" />
              <span>{t("favorites.retry")}</span>
            </button>
          ) : null}
        </div>
      </div>
      {errorMessage && (
        <p className="fav-media-foot-error" role="status">
          <AlertCircle size={12} aria-hidden="true" />
          <span>{errorMessage}</span>
        </p>
      )}
    </div>
  );
}

/** Dispatch one favorite data item to its interactive photo, video, file, or fallback view. */
export function FavoriteDataItemView({
  connection,
  account,
  favoriteId,
  item,
  onOpenPhoto,
}: {
  connection: Connection;
  account: string;
  favoriteId: number;
  item: FavoriteDataItem;
  onOpenPhoto?: (dataId: string) => void;
}) {
  if (!item.dataId) {
    return <FavoriteAttachmentFallbackRow item={item} />;
  }
  const withId = { ...item, dataId: item.dataId };
  if (item.type === "image") {
    return (
      <FavoritePhotoCard
        connection={connection}
        account={account}
        favoriteId={favoriteId}
        item={withId}
        onOpenLightbox={onOpenPhoto ? () => onOpenPhoto(withId.dataId) : undefined}
      />
    );
  }
  if (item.type === "video" || item.type === "sight") {
    return <FavoriteVideoCard connection={connection} account={account} favoriteId={favoriteId} item={withId} />;
  }
  if (item.type === "file") {
    return <FavoriteFileCard connection={connection} account={account} favoriteId={favoriteId} item={withId} />;
  }
  return <FavoriteAttachmentFallbackRow item={item} />;
}
