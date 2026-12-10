import { useEffect, useRef, useState } from "react";
import { AlertCircle, Download, Maximize2, Play, RotateCw, X } from "lucide-react";
import type { FavoriteDataItem, MediaAsset } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import { fileSize } from "../file-size.ts";
import { t } from "../i18n.ts";
import { MediaDownloadButton } from "../media-download-button.tsx";
import { saveMediaToDisk, suggestMediaFilename } from "../media-download.ts";
import { MediaFrame, ProgressiveImage } from "../media-frame.tsx";
import { requestVideoFullscreen, StreamingVideo } from "../streaming-video.tsx";
import {
  classifyFavoriteMediaError,
  isFavoriteAssetCached,
  isFavoritePhotoLoading,
  resolveFavoriteAssetView,
  type FavoriteAssetView,
} from "./favorite-media-store.ts";
import { favoriteTypeLabel } from "./favorites-helpers.ts";
import { FavoriteTypeIcon } from "./favorites-sidebar.tsx";
import { useFavoriteAssetBlob, useFavoriteItemMedia } from "./use-favorite-media.ts";
import "./favorite-media.css";

/** Compact non-interactive metadata fallback for non-downloadable attachments inside notes. */
function FavoriteAttachmentFallbackRow({ item }: { item: FavoriteDataItem }) {
  const label = item.title?.trim() || item.description?.trim() || favoriteTypeLabel(item.type);
  const meta = [
    item.format?.replace(/^\./, "").toUpperCase(),
    item.size != null && item.size > 0 ? fileSize(item.size) : null,
    t("messageSummary.viewInWechat"),
  ]
    .filter(Boolean)
    .join(" · ");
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

/** Shared Favorites download control built on `MediaDownloadButton` and `saveMediaToDisk`. */
export function FavoriteDownloadControl({
  connection,
  account,
  asset,
  view,
  mediaKind,
  fallbackName,
  onDownload,
  onCancel,
  autoSaveAfterTransfer = true,
  className = "",
}: {
  connection: Connection;
  account: string;
  asset: MediaAsset | undefined;
  view: FavoriteAssetView;
  mediaKind?: string;
  fallbackName?: string;
  onDownload: (asset: MediaAsset) => Promise<void>;
  onCancel: (assetId: string) => Promise<void>;
  autoSaveAfterTransfer?: boolean;
  className?: string;
}) {
  const [saving, setSaving] = useState(false);
  const [saveWhenReady, setSaveWhenReady] = useState(false);
  const [saveError, setSaveError] = useState("");

  const ready = isFavoriteAssetCached(asset);
  const downloading = view.kind === "downloading";
  const pending = view.kind === "pending";
  const failedRetryable = view.kind === "failed" && view.retryable;

  useEffect(() => {
    if (!saveWhenReady || !asset || !ready) return;
    setSaveWhenReady(false);
    setSaving(true);
    setSaveError("");
    const filename = suggestMediaFilename({
      kind: "asset",
      assetId: asset.id,
      mediaKind: mediaKind ?? asset.kind,
      filename: asset.filename,
      contentType: asset.contentType,
      fallbackName,
    });
    void saveMediaToDisk({
      connection,
      accountId: account,
      target: { kind: "asset", assetId: asset.id, representation: "original" },
      filename,
    })
      .catch((err) => setSaveError(classifyFavoriteMediaError(err).message))
      .finally(() => setSaving(false));
  }, [saveWhenReady, asset, ready, connection, account, mediaKind, fallbackName]);

  useEffect(() => {
    if (!saveWhenReady) return;
    if (view.kind === "failed" || view.kind === "expired" || view.kind === "unsupported" || view.kind === "not_found") {
      setSaveWhenReady(false);
      if (view.error) setSaveError(view.error.message);
    }
  }, [saveWhenReady, view.kind, view.error]);

  if (!asset || (!ready && !downloading && !pending && !failedRetryable)) {
    return null;
  }

  async function handleAction() {
    if (!asset || saving || downloading) return;
    setSaveError("");
    if (ready) {
      setSaving(true);
      try {
        const filename = suggestMediaFilename({
          kind: "asset",
          assetId: asset.id,
          mediaKind: mediaKind ?? asset.kind,
          filename: asset.filename,
          contentType: asset.contentType,
          fallbackName,
        });
        await saveMediaToDisk({
          connection,
          accountId: account,
          target: { kind: "asset", assetId: asset.id, representation: "original" },
          filename,
        });
      } catch (err) {
        setSaveError(classifyFavoriteMediaError(err).message);
      } finally {
        setSaving(false);
      }
      return;
    }
    if (pending || failedRetryable) {
      if (autoSaveAfterTransfer) setSaveWhenReady(true);
      void onDownload(asset);
    }
  }

  const buttonState = saving ? "saving" : downloading ? "downloading" : ready ? "ready" : failedRetryable ? "failed" : "pending";
  const label = saving
    ? t("favorites.savingFile")
    : downloading
      ? t("favorites.downloadingFile")
      : failedRetryable
        ? t("favorites.retry")
        : t("favorites.downloadFile");
  const icon = failedRetryable ? "retry" : !ready && pending ? "cloud-download" : "download";

  return (
    <MediaDownloadButton
      state={buttonState}
      label={label}
      icon={icon}
      progress={view.progress}
      canCancel={view.canCancel}
      cancelling={view.cancelling}
      cancelLabel={t("favorites.cancelDownload")}
      onCancel={() => {
        setSaveWhenReady(false);
        void onCancel(asset.id);
      }}
      disclosure={view.byteLength ? fileSize(view.byteLength) : undefined}
      error={saveError}
      onClick={() => void handleAction()}
      className={className}
    />
  );
}

/** Interactive picture preview card with progressive thumbnail-to-original loading and lightbox trigger. */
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
  const thumbAsset = media.thumbnail;
  const thumbBlob = useFavoriteAssetBlob(connection.favoriteMedia, thumbAsset, isFavoriteAssetCached(thumbAsset));
  const origBlob = useFavoriteAssetBlob(connection.favoriteMedia, originalAsset, isFavoriteAssetCached(originalAsset));

  const primaryAsset = originalAsset ?? thumbAsset;
  const primaryView = primaryAsset === originalAsset ? media.originalView : media.thumbnailView;
  const originalCancelled = Boolean(originalAsset && (originalAsset.state === "cancelled" || media.state.jobs[originalAsset.id]?.state === "cancelled"));
  const originalNeedsTap = Boolean(
    originalAsset &&
      !isFavoriteAssetCached(originalAsset) &&
      media.originalView.kind === "pending" &&
      (originalAsset.autoDownloadAllowed !== true || originalCancelled),
  );
  const originalDownloading = Boolean(originalAsset && media.originalView.kind === "downloading");
  const originalUpgrading = Boolean(originalAsset && (originalDownloading || (isFavoriteAssetCached(originalAsset) && origBlob.loading)));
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
  const hasVisual = Boolean(thumbBlob.url || origBlob.url);
  const initialLoading = !hasVisual && isFavoritePhotoLoading(thumbAsset, media.thumbnailView, primaryView, media.state, thumbBlob.loading || origBlob.loading);

  function handleRetry() {
    if (origBlob.error) {
      origBlob.retry();
    } else if (thumbBlob.error) {
      thumbBlob.retry();
    } else if (primaryAsset) {
      void media.download(primaryAsset);
    } else {
      void media.refresh();
    }
  }

  if (hasVisual || initialLoading) {
    const upgradeError = origBlob.error?.message || originalError?.error?.message || "";
    const upgradeRetryable = Boolean(origBlob.error ? origBlob.error.retryable : originalError?.retryable);
    const progressive = (
      <ProgressiveImage
        src={origBlob.url}
        previewSrc={thumbBlob.url}
        loading={initialLoading || originalUpgrading}
        error={upgradeError}
        retryable={upgradeRetryable}
        onRetry={handleRetry}
        intrinsic
        fit="contain"
        alt={alt}
        loadingLabel={t("favorites.loadingPhoto")}
      />
    );
    const loadingView = primaryView.kind === "downloading" ? primaryView : media.thumbnailView.kind === "downloading" ? media.thumbnailView : primaryView;
    const loadingAsset = loadingView === media.thumbnailView ? thumbAsset : primaryAsset;
    const showInitialTransferPill = initialLoading && loadingView.kind === "downloading" && (loadingView.progress !== undefined || loadingView.canCancel);

    return (
      <figure className="fav-photo-card">
        <div className="fav-photo-frame">
          {onOpenLightbox && hasVisual ? (
            <button type="button" className="fav-photo-trigger" aria-label={t("favorites.openPhoto")} onClick={onOpenLightbox}>
              {progressive}
            </button>
          ) : (
            progressive
          )}
        </div>
        {(showInitialTransferPill || hasVisual) && (
          <figcaption className="fav-photo-bar">
            {showInitialTransferPill && loadingAsset && (
              <span className="fav-media-progress-inline" role="status">
                {loadingView.progress !== undefined && <span>{t("favorites.downloadingPercent", { percent: loadingView.progress })}</span>}
                {loadingView.canCancel && (
                  <button type="button" className="fav-media-text-btn" onClick={() => void media.cancel(loadingAsset.id)}>
                    {t("favorites.cancelDownload")}
                  </button>
                )}
              </span>
            )}
            {hasVisual && originalNeedsTap && originalAsset && (
              <button type="button" className="fav-media-pill-btn" onClick={() => void media.download(originalAsset)}>
                <Download size={12} aria-hidden="true" />
                <span>
                  {media.originalView.byteLength
                    ? t("favorites.loadFullPhotoSize", { size: fileSize(media.originalView.byteLength) })
                    : t("favorites.loadFullPhoto")}
                </span>
              </button>
            )}
            {hasVisual && primaryAsset && (
              <FavoriteDownloadControl
                connection={connection}
                account={account}
                asset={primaryAsset}
                view={primaryView}
                mediaKind="image"
                fallbackName={item.title?.trim()}
                onDownload={media.download}
                onCancel={media.cancel}
              />
            )}
          </figcaption>
        )}
      </figure>
    );
  }

  if (!origBlob.error && !thumbBlob.error && primaryView.kind === "pending" && primaryAsset) {
    return (
      <div className="fav-media-placeholder-card" role="status">
        <FavoriteTypeIcon type="image" size={20} />
        <button type="button" className="fav-subtle-btn" onClick={() => void media.download(primaryAsset)}>
          {primaryView.byteLength ? t("favorites.loadFullPhotoSize", { size: fileSize(primaryView.byteLength) }) : t("favorites.loadMedia")}
        </button>
      </div>
    );
  }

  const activeError = origBlob.error ?? thumbBlob.error ?? primaryView.error ?? media.state.error;
  const canRetry = Boolean(origBlob.error ? origBlob.error.retryable : thumbBlob.error ? thumbBlob.error.retryable : primaryView.retryable);
  return (
    <div className="fav-photo-frame">
      <MediaFrame
        error={activeError?.message || t("favorites.mediaFailed")}
        retryable={canRetry}
        onRetry={handleRetry}
        intrinsic
        className="fav-media-error-frame"
      />
    </div>
  );
}

function FavoriteVideoPosterStage({
  posterUrl,
  posterLoading,
  downloading,
  progress,
  canCancel,
  errorMessage,
  canRetry,
  playDisabled,
  onPlay,
  onCancel,
}: {
  posterUrl: string;
  posterLoading: boolean;
  downloading: boolean;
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
      <ProgressiveImage
        src={posterUrl}
        loading={posterLoading}
        dark
        alt=""
        loadingLabel={t("favorites.loadingVideo")}
        className="fav-video-poster-frame"
        imgClassName="fav-video-poster-img"
      />
      {downloading || errorMessage ? (
        <div className="fav-video-poster-overlay">
          {downloading ? (
            <div className="fav-video-loading" role="status" aria-label={t("favorites.loadingVideo")}>
              <span className="media-spinner" aria-hidden="true" />
              {progress !== undefined && (
                <>
                  <span>{t("favorites.downloadingPercent", { percent: progress })}</span>
                  <progress className="fav-media-progress" value={progress} max={100} />
                </>
              )}
              {canCancel && (
                <button type="button" className="fav-video-overlay-btn" onClick={onCancel}>
                  <X size={12} aria-hidden="true" />
                  <span>{t("favorites.cancelDownload")}</span>
                </button>
              )}
            </div>
          ) : (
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
          )}
        </div>
      ) : !posterLoading ? (
        <button type="button" className="fav-video-poster-overlay is-playable" aria-label={t("favorites.playVideo")} disabled={playDisabled} onClick={onPlay}>
          <span className="fav-video-play-btn" aria-hidden="true">
            <Play size={22} fill="currentColor" strokeWidth={1.5} />
          </span>
        </button>
      ) : null}
    </div>
  );
}

/** 16:9 poster card that auto-loads cover thumbnail only, downloads video on Play, and streams inline via HTTP Range. */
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
  const videoRef = useRef<HTMLVideoElement | null>(null);

  const originalAsset = media.original;
  const posterBlob = useFavoriteAssetBlob(connection.favoriteMedia, media.thumbnail, isFavoriteAssetCached(media.thumbnail));
  const videoReady = isFavoriteAssetCached(originalAsset);
  const label = item.title?.trim() || originalAsset?.filename?.trim() || favoriteTypeLabel(item.type);
  const sizeBytes = media.originalView.byteLength ?? item.size;
  const downloading = media.originalView.kind === "downloading";
  const posterLoading =
    !posterBlob.url &&
    (media.thumbnailView.kind === "loading" || media.thumbnailView.kind === "downloading" || (isFavoriteAssetCached(media.thumbnail) && posterBlob.loading));

  useEffect(() => {
    if (!wantsPlay || !originalAsset || videoReady) return;
    if (media.originalView.kind === "pending" || (media.originalView.kind === "failed" && media.originalView.retryable)) {
      void media.download(originalAsset);
    }
  }, [wantsPlay, originalAsset, videoReady, media.originalView.kind, media.originalView.retryable, media.download]);

  function handlePlayClick() {
    setWantsPlay(true);
    if (!originalAsset) {
      if (media.state.error?.retryable) void media.refresh();
      return;
    }
    if (!videoReady && (media.originalView.kind === "pending" || (media.originalView.kind === "failed" && media.originalView.retryable))) {
      void media.download(originalAsset);
    }
  }

  function handleFullscreenClick() {
    if (wantsPlay && videoReady && videoRef.current) {
      requestVideoFullscreen(videoRef.current);
      return;
    }
    handlePlayClick();
  }

  const terminalError: FavoriteAssetView | null =
    !videoReady &&
    (media.originalView.kind === "expired" ||
      media.originalView.kind === "unsupported" ||
      media.originalView.kind === "failed" ||
      media.originalView.kind === "not_found")
      ? media.originalView
      : null;

  return (
    <div className="fav-video-card">
      {wantsPlay && videoReady && originalAsset ? (
        <div className="fav-video-stage">
          <StreamingVideo
            connection={connection}
            accountId={account}
            target={{ kind: "asset", assetId: originalAsset.id, representation: "original" }}
            poster={posterBlob.url || undefined}
            fillStage
            videoRef={videoRef}
            autoPlay
            controls
            playsInline
            videoClassName="fav-video-player"
            formatError={(err) => classifyFavoriteMediaError(err).message}
            isRetryable={(err) => classifyFavoriteMediaError(err).retryable}
          />
        </div>
      ) : (
        <FavoriteVideoPosterStage
          posterUrl={posterBlob.url}
          posterLoading={posterLoading}
          downloading={downloading}
          progress={media.originalView.progress}
          canCancel={Boolean(media.originalView.canCancel && originalAsset)}
          errorMessage={terminalError?.error?.message ?? ""}
          canRetry={Boolean(terminalError?.retryable)}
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
        <div className="fav-video-actions">
          <button
            type="button"
            className="fav-media-pill-btn fav-video-fullscreen-btn"
            aria-label={t("media.fullscreen")}
            disabled={!originalAsset && media.state.loaded}
            onClick={handleFullscreenClick}
          >
            <Maximize2 size={12} aria-hidden="true" />
            <span>{t("media.fullscreen")}</span>
          </button>
          <FavoriteDownloadControl
            connection={connection}
            account={account}
            asset={originalAsset}
            view={media.originalView}
            mediaKind={item.type}
            fallbackName={label}
            onDownload={media.download}
            onCancel={media.cancel}
          />
        </div>
      </div>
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

  const original = media.original ?? media.state.assets[0];
  const view = resolveFavoriteAssetView(original, media.state);
  const filename = item.title?.trim() || original?.filename?.trim() || favoriteTypeLabel("file");
  const formatBadge = item.format?.replace(/^\./, "").trim().toUpperCase() || "";
  const sizeBytes = view.byteLength ?? item.size;

  const errorMessage =
    view.kind === "expired" || view.kind === "unsupported" || view.kind === "not_found" || view.kind === "failed"
      ? (view.error?.message ?? media.state.error?.message ?? "")
      : "";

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
          {view.kind === "loading" ? (
            <span className="media-spinner" role="status" aria-label={t("media.loadingMedia")} />
          ) : (
            <FavoriteDownloadControl
              connection={connection}
              account={account}
              asset={original}
              view={view}
              mediaKind="file"
              fallbackName={filename}
              onDownload={media.download}
              onCancel={media.cancel}
            />
          )}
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
