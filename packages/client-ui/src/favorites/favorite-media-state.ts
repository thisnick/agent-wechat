import { NativeApiError, type MediaAsset, type MediaJob } from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { mediaJobEnded } from "../media-inbox.ts";
import { readableError } from "../session.ts";

export type FavoriteMediaErrorKind = "expired" | "unsupported" | "not_found" | "failed";

export type FavoriteMediaErrorInfo = {
  kind: FavoriteMediaErrorKind;
  code: string | null;
  message: string;
  retryable: boolean;
};

export type FavoriteItemMediaState = {
  assets: MediaAsset[];
  jobs: Record<string, MediaJob>;
  starting: string[];
  assetErrors: Record<string, FavoriteMediaErrorInfo>;
  loaded: boolean;
  loading: boolean;
  error: FavoriteMediaErrorInfo | null;
};

export type FavoriteAssetViewKind = "loading" | "pending" | "downloading" | "available" | "expired" | "unsupported" | "failed" | "not_found";

export type FavoriteAssetView = {
  kind: FavoriteAssetViewKind;
  progress: number | undefined;
  error: FavoriteMediaErrorInfo | null;
  canCancel: boolean;
  cancelling: boolean;
  retryable: boolean;
  byteLength: number | null;
};

/** True when a favorite asset's bytes are verified and locally cached for its own variant. */
export function isFavoriteAssetCached(asset: MediaAsset | undefined): boolean {
  return Boolean(asset && asset.state === "available" && asset.actualVariant === asset.variant);
}

/**
 * Strictly enforce the Favorites auto-download contract:
 * only assets explicitly flagged `autoDownloadAllowed === true` by the daemon
 * (thumbnails and pictures <= 5 MiB) may download without a user tap.
 */
export function isFavoriteAutoDownloadEligible(asset: MediaAsset | undefined): boolean {
  return Boolean(asset && asset.state === "pending" && asset.autoDownloadAllowed === true);
}

/** Pick the thumbnail copy of a favorite item, if advertised. */
export function selectFavoriteThumbnail(assets: readonly MediaAsset[]): MediaAsset | undefined {
  return assets.find((asset) => asset.variant === "thumbnail");
}

/** Pick the original copy of a favorite item, if advertised. */
export function selectFavoriteOriginal(assets: readonly MediaAsset[]): MediaAsset | undefined {
  return assets.find((asset) => asset.variant === "original");
}

/** Stable cache key for one verified asset's blob URL. */
export function favoriteAssetBlobKey(asset: MediaAsset): string {
  return JSON.stringify([
    asset.accountId,
    asset.favoriteId ?? null,
    asset.itemId ?? null,
    asset.id,
    asset.variant,
    asset.actualVariant,
    asset.sha256,
    asset.contentType,
    asset.byteLength,
  ]);
}

/** Map a machine-readable daemon error/reason code to an honest localized message. */
export function classifyFavoriteMediaCode(
  code: string | null,
  fallbackKind: FavoriteMediaErrorKind,
  retryable: boolean,
  fallbackMessage?: string,
): FavoriteMediaErrorInfo {
  if (code === "media_expired") {
    return { kind: "expired", code, message: t("favorites.mediaExpired"), retryable: false };
  }
  if (code === "media_key_missing") {
    return { kind: "unsupported", code, message: t("favorites.mediaKeyMissing"), retryable: false };
  }
  if (code === "image_size_limit") {
    return { kind: "unsupported", code, message: t("favorites.mediaPhotoTooLarge"), retryable: false };
  }
  if (code === "media_metadata_invalid" || code === "media_metadata_unavailable" || code === "unsupported_media" || code === "unsupported_media_variant") {
    return { kind: "unsupported", code, message: t("favorites.mediaUnsupported"), retryable: false };
  }
  if (code === "favorite_not_found" || code === "favorite_item_not_found" || code === "media_asset_not_found") {
    return { kind: "not_found", code, message: t("favorites.mediaNotFound"), retryable: false };
  }
  if (code === "media_source_changed") {
    return { kind: "failed", code, message: t("favorites.mediaSourceChanged"), retryable: true };
  }
  if (code === "media_queue_full") {
    return { kind: "failed", code, message: t("favorites.mediaQueueFull"), retryable: true };
  }
  if (code === "media_disconnected" || code === "transport_unavailable") {
    return { kind: "failed", code, message: t("favorites.mediaDisconnected"), retryable: true };
  }
  const message =
    fallbackKind === "expired"
      ? t("favorites.mediaExpired")
      : fallbackKind === "unsupported"
        ? t("favorites.mediaUnsupported")
        : fallbackKind === "not_found"
          ? t("favorites.mediaNotFound")
          : fallbackMessage || t("favorites.mediaFailed");
  return {
    kind: fallbackKind,
    code,
    message,
    retryable: fallbackKind === "failed" ? retryable : false,
  };
}

/** Classify a thrown Favorites media API error using typed status and error codes. */
export function classifyFavoriteMediaError(error: unknown): FavoriteMediaErrorInfo {
  if (error instanceof NativeApiError) {
    if ((error.status === 410 && error.code !== "media_cancelled") || error.code === "media_expired") {
      return classifyFavoriteMediaCode(error.code, "expired", false);
    }
    if (error.status === 404 || error.code === "favorite_not_found" || error.code === "favorite_item_not_found") {
      return classifyFavoriteMediaCode(error.code, "not_found", false);
    }
    return classifyFavoriteMediaCode(error.code, "failed", error.retryable || error.code === "media_cancelled", readableError(error));
  }
  return { kind: "failed", code: null, message: readableError(error), retryable: true };
}

/** Compute the unified presentation state for one asset within a favorite item entry. */
export function resolveFavoriteAssetView(asset: MediaAsset | undefined, state: FavoriteItemMediaState): FavoriteAssetView {
  if (!state.loaded) {
    return { kind: "loading", progress: undefined, error: null, canCancel: false, cancelling: false, retryable: false, byteLength: null };
  }
  if (state.error && !asset) {
    return {
      kind: state.error.kind,
      progress: undefined,
      error: state.error,
      canCancel: false,
      cancelling: false,
      retryable: state.error.retryable,
      byteLength: null,
    };
  }
  if (!asset) {
    return {
      kind: "unsupported",
      progress: undefined,
      error: classifyFavoriteMediaCode("media_metadata_unavailable", "unsupported", false),
      canCancel: false,
      cancelling: false,
      retryable: false,
      byteLength: null,
    };
  }

  const job = state.jobs[asset.id];
  const byteLength = asset.byteLength ?? asset.advertisedByteLength ?? job?.totalBytes ?? null;
  if (isFavoriteAssetCached(asset)) {
    return { kind: "available", progress: 100, error: null, canCancel: false, cancelling: false, retryable: false, byteLength };
  }

  const activeJob = job && !mediaJobEnded(job) ? job : undefined;
  const working = state.starting.includes(asset.id) || Boolean(activeJob);
  if (working) {
    const progress =
      activeJob?.totalBytes && activeJob.totalBytes > 0 ? Math.min(100, Math.round((activeJob.completedBytes / activeJob.totalBytes) * 100)) : undefined;
    return {
      kind: "downloading",
      progress,
      error: null,
      canCancel: Boolean(activeJob && !activeJob.cancelRequested),
      cancelling: Boolean(activeJob?.cancelRequested),
      retryable: false,
      byteLength,
    };
  }

  const explicitError = state.assetErrors[asset.id];
  if (explicitError) {
    return {
      kind: explicitError.kind,
      progress: undefined,
      error: explicitError,
      canCancel: false,
      cancelling: false,
      retryable: explicitError.retryable,
      byteLength,
    };
  }

  const reason = asset.reason ?? job?.reason ?? null;
  if (asset.state === "expired" || job?.state === "expired" || reason === "media_expired") {
    const info = classifyFavoriteMediaCode(reason ?? "media_expired", "expired", false);
    return { kind: "expired", progress: undefined, error: info, canCancel: false, cancelling: false, retryable: false, byteLength };
  }
  if (asset.state === "unsupported" || job?.state === "unsupported") {
    const info = classifyFavoriteMediaCode(reason, "unsupported", false);
    return { kind: "unsupported", progress: undefined, error: info, canCancel: false, cancelling: false, retryable: false, byteLength };
  }
  if ((asset.state === "cancelled" || job?.state === "cancelled") && job?.state !== "failed") {
    return { kind: "pending", progress: undefined, error: null, canCancel: false, cancelling: false, retryable: true, byteLength };
  }
  if (asset.state === "failed" || job?.state === "failed") {
    const retryable = asset.retryable || job?.retryable === true;
    const info = classifyFavoriteMediaCode(reason, "failed", retryable);
    return { kind: "failed", progress: undefined, error: info, canCancel: false, cancelling: false, retryable: info.retryable, byteLength };
  }

  return { kind: "pending", progress: undefined, error: null, canCancel: false, cancelling: false, retryable: asset.retryable, byteLength };
}

/**
 * True while a photo card or lightbox stage should render a loading indicator instead of
 * showing a "Load full photo" prompt (for example, while a >5 MiB photo's thumbnail is downloading).
 */
export function isFavoritePhotoLoading(
  thumbnail: MediaAsset | undefined,
  thumbnailView: FavoriteAssetView,
  primaryView: FavoriteAssetView,
  state: FavoriteItemMediaState,
  blobLoading: boolean,
): boolean {
  if (primaryView.kind === "loading" || primaryView.kind === "downloading" || blobLoading) return true;
  if (thumbnailView.kind === "loading" || thumbnailView.kind === "downloading") return true;
  return Boolean(thumbnail && thumbnailView.kind === "pending" && isFavoriteAutoDownloadEligible(thumbnail) && !state.jobs[thumbnail.id]);
}
