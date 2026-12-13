import { ImageOff, RotateCw } from "lucide-react";
import { useEffect, useRef, useState, type CSSProperties, type ReactNode, type Ref } from "react";
import { t } from "./i18n.ts";
import {
  forgetDecodedImage,
  IMAGE_DECODE_FAILED_SENTINEL,
  isImageDecoded,
  preloadImage,
  resolveProgressiveImageState,
  safeCssBackdropUrl,
} from "./media-frame-state.ts";
import { Spinner } from "./primitives/spinner.tsx";
import "./media-frame.css";

export type MediaFrameProps = {
  loading?: boolean;
  error?: string;
  retryable?: boolean;
  onRetry?: () => void;
  /** Positive `width / height` aspect ratio when dimensions are known. */
  aspectRatio?: number;
  /** Compact mode for small art slots (Channels cards, sidebar thumbs, filmstrip). */
  compact?: boolean;
  /** Dark backdrop mode for lightboxes and video stages. */
  dark?: boolean;
  /** Intrinsic sizing mode (for shrink-wrapped chat bubbles / favorite photo frames). */
  intrinsic?: boolean;
  /** Accessible status label while loading (no visible text is rendered during load). */
  ariaLabel?: string;
  className?: string;
  frameRef?: Ref<HTMLDivElement>;
  children?: ReactNode;
  overlay?: ReactNode;
};

function aspectRatioStyle(aspectRatio?: number): CSSProperties | undefined {
  if (typeof aspectRatio !== "number" || !Number.isFinite(aspectRatio) || aspectRatio <= 0) return undefined;
  return { aspectRatio: String(aspectRatio) };
}

/**
 * Shared minimal media container providing shimmer skeleton + subtle spinner while loading
 * (zero visible text), and an `ImageOff` + concise error + optional `Retry` state when failed.
 */
export function MediaFrame({
  loading = false,
  error = "",
  retryable = true,
  onRetry,
  aspectRatio,
  compact = false,
  dark = false,
  intrinsic = false,
  ariaLabel,
  className = "",
  frameRef,
  children,
  overlay,
}: MediaFrameProps) {
  const hasChildren = Boolean(children);
  const stateClass = !hasChildren && loading ? " is-loading" : !hasChildren && error ? " is-error" : hasChildren ? " is-ready" : "";
  const classes = `media-frame${stateClass}${compact ? " is-compact" : ""}${dark ? " is-dark" : ""}${intrinsic ? " is-intrinsic" : ""}${
    className ? ` ${className}` : ""
  }`;
  const style = aspectRatioStyle(aspectRatio);

  if (!hasChildren && loading) {
    return (
      <div ref={frameRef} className={classes} style={style} role="status" aria-label={ariaLabel || t("media.loadingMedia")}>
        <span className="media-frame-shimmer" aria-hidden="true" />
        <Spinner size={compact ? "xs" : "sm"} tone={dark ? "light" : "current"} className="media-frame-spinner" />
        {overlay}
      </div>
    );
  }

  if (!hasChildren && error) {
    return (
      <div ref={frameRef} className={classes} style={style} role="status" title={compact ? error : undefined}>
        <div className="media-frame-error">
          <ImageOff size={compact ? 16 : 20} strokeWidth={1.7} aria-hidden="true" />
          {!compact && <span className="media-frame-error-text">{error}</span>}
          {!compact && retryable && onRetry && (
            <button
              type="button"
              className="media-frame-retry"
              onClick={(event) => {
                event.stopPropagation();
                onRetry();
              }}
            >
              <RotateCw size={12} strokeWidth={1.8} aria-hidden="true" />
              <span>{t("media.retry")}</span>
            </button>
          )}
        </div>
        {overlay}
      </div>
    );
  }

  return (
    <div ref={frameRef} className={classes} style={style}>
      {children}
      {overlay}
    </div>
  );
}

export type ProgressiveImageProps = {
  /** Target full/standard image URL (empty string while still fetching). */
  src?: string;
  /** Low-resolution thumbnail URL already available while `src` loads/decodes. */
  previewSrc?: string;
  /** True while the upstream fetch for `src` (or initial thumbnail) is in flight. */
  loading?: boolean;
  /** True while upgrading `previewSrc` to a higher-resolution copy. */
  upgrading?: boolean;
  /** Error message when loading failed. */
  error?: string;
  /** Offer a Retry action when failed (default `true` when `onRetry` is given). */
  retryable?: boolean;
  onRetry?: () => void;
  /** Apply a subtle soft blur to `previewSrc` while upgrading (default `true`). */
  blurPreview?: boolean;
  aspectRatio?: number;
  compact?: boolean;
  dark?: boolean;
  intrinsic?: boolean;
  /** How the rendered image fits its container (`cover` for tiles, `contain` for chat bubbles & lightboxes). */
  fit?: "cover" | "contain";
  /** Render a subtle blurred backdrop behind `fit="contain"` letterboxed images without adding a second `<img>`. */
  backdrop?: boolean;
  alt: string;
  className?: string;
  imgClassName?: string;
  dataMediaVariant?: string;
  loadingLabel?: string;
  /** Rendered when there is no image, not loading, and no error (e.g. Link2 icon on cards without cover art). */
  fallback?: ReactNode;
  frameRef?: Ref<HTMLDivElement>;
  onReady?: (url: string) => void;
};

/**
 * Shared progressive image component:
 * - Renders `previewSrc` immediately with subtle blur + minimal translucent spinner while `src` loads/decodes
 * - Preloads & decodes `src` before swapping to prevent white flashes or layout jumps
 * - Falls back to shimmer skeleton + subtle spinner (zero visible text) when no thumbnail exists yet
 * - Keeps `previewSrc` visible with a compact Retry overlay if only the full-res upgrade fails.
 */
export function ProgressiveImage({
  src = "",
  previewSrc = "",
  loading = false,
  upgrading = false,
  error = "",
  retryable = true,
  onRetry,
  blurPreview = true,
  aspectRatio,
  compact = false,
  dark = false,
  intrinsic = false,
  fit = "cover",
  backdrop = false,
  alt,
  className = "",
  imgClassName = "",
  dataMediaVariant,
  loadingLabel,
  fallback,
  frameRef,
  onReady,
}: ProgressiveImageProps) {
  const [decodedSrc, setDecodedSrc] = useState(() => (src && isImageDecoded(src) ? src : ""));
  const [decodedPreviewSrc, setDecodedPreviewSrc] = useState(() => (previewSrc && isImageDecoded(previewSrc) ? previewSrc : ""));
  const [failedSrc, setFailedSrc] = useState("");
  const [brokenPreviewSrc, setBrokenPreviewSrc] = useState("");
  const [decodeNonce, setDecodeNonce] = useState(0);
  const onReadyRef = useRef(onReady);
  onReadyRef.current = onReady;

  useEffect(() => {
    if (!src) return;
    if (isImageDecoded(src) && decodeNonce === 0) {
      setDecodedSrc(src);
      setFailedSrc((prev) => (prev === src ? "" : prev));
      onReadyRef.current?.(src);
      return;
    }
    let active = true;
    void preloadImage(src).then((ok) => {
      if (!active) return;
      if (ok) {
        setDecodedSrc(src);
        setFailedSrc((prev) => (prev === src ? "" : prev));
        onReadyRef.current?.(src);
      } else {
        setFailedSrc(src);
      }
    });
    return () => {
      active = false;
    };
  }, [src, decodeNonce]);

  useEffect(() => {
    if (!previewSrc || previewSrc === brokenPreviewSrc) return;
    if (isImageDecoded(previewSrc) && decodeNonce === 0) {
      setDecodedPreviewSrc(previewSrc);
      return;
    }
    let active = true;
    void preloadImage(previewSrc).then((ok) => {
      if (!active) return;
      if (ok) {
        setDecodedPreviewSrc(previewSrc);
      } else {
        setBrokenPreviewSrc(previewSrc);
      }
    });
    return () => {
      active = false;
    };
  }, [previewSrc, brokenPreviewSrc, decodeNonce]);

  const view = resolveProgressiveImageState({
    src,
    previewSrc,
    decodedSrc,
    decodedPreviewSrc,
    failedSrc,
    brokenPreviewSrc,
    loading,
    upgrading,
    error,
    blurPreview,
  });

  if (view.kind === "loading") {
    return (
      <MediaFrame
        loading
        aspectRatio={aspectRatio}
        compact={compact}
        dark={dark}
        intrinsic={intrinsic}
        ariaLabel={loadingLabel || t("media.loadingImage")}
        className={className}
        frameRef={frameRef}
      />
    );
  }

  if (view.kind === "error") {
    const message = view.message === IMAGE_DECODE_FAILED_SENTINEL ? t("media.imageUnavailable") : view.message;
    return (
      <MediaFrame
        error={message}
        retryable={retryable}
        onRetry={
          onRetry
            ? () => {
                setFailedSrc("");
                setBrokenPreviewSrc("");
                setDecodeNonce((current) => current + 1);
                onRetry();
              }
            : undefined
        }
        aspectRatio={aspectRatio}
        compact={compact}
        dark={dark}
        intrinsic={intrinsic}
        className={className}
        frameRef={frameRef}
      />
    );
  }

  if (view.kind === "empty") {
    return (
      <MediaFrame aspectRatio={aspectRatio} compact={compact} dark={dark} intrinsic={intrinsic} className={className} frameRef={frameRef}>
        {fallback}
      </MediaFrame>
    );
  }

  const upgradeMessage = view.upgradeError === IMAGE_DECODE_FAILED_SENTINEL ? t("media.imageUnavailable") : view.upgradeError;
  const backdropUrl = backdrop && fit === "contain" ? safeCssBackdropUrl(view.displayUrl) : "";
  const imgClasses = `${imgClassName ? `${imgClassName} ` : ""}media-frame-img${view.blurred ? " is-preview-blur" : ""}`;
  const stateClasses = `media-frame${view.kind === "preview" ? " is-preview" : " is-ready"}${compact ? " is-compact" : ""}${dark ? " is-dark" : ""}${
    intrinsic ? " is-intrinsic" : ""
  }${fit === "contain" ? " is-contain" : ""}${backdropUrl ? " has-backdrop" : ""}${className ? ` ${className}` : ""}`;

  return (
    <div ref={frameRef} className={stateClasses} style={aspectRatioStyle(aspectRatio)}>
      {backdropUrl && <span className="media-frame-backdrop" style={{ backgroundImage: `url("${backdropUrl}")` }} aria-hidden="true" />}
      <img
        className={imgClasses}
        src={view.displayUrl}
        alt={alt}
        data-media-variant={dataMediaVariant}
        onError={() => {
          forgetDecodedImage(view.displayUrl);
          if (view.kind === "ready") {
            setDecodedSrc("");
            setFailedSrc(view.displayUrl);
          } else {
            setDecodedPreviewSrc("");
            setBrokenPreviewSrc(view.displayUrl);
          }
        }}
      />
      {view.showSpinner && (
        <span className="media-frame-spinner-overlay" role="status" aria-label={loadingLabel || t("media.loadingImage")}>
          <span className="media-frame-spinner-pill" aria-hidden="true">
            <Spinner size={compact ? "xs" : "sm"} tone="light" className="media-frame-spinner" />
          </span>
        </span>
      )}
      {upgradeMessage && !compact && (
        <span className="media-frame-upgrade-error" role="status" title={upgradeMessage}>
          <ImageOff size={12} strokeWidth={1.8} aria-hidden="true" />
          <span>{upgradeMessage}</span>
          {retryable && onRetry && (
            <button
              type="button"
              className="media-frame-upgrade-retry"
              onClick={(event) => {
                event.stopPropagation();
                setFailedSrc("");
                setBrokenPreviewSrc("");
                setDecodeNonce((current) => current + 1);
                onRetry();
              }}
            >
              <RotateCw size={11} strokeWidth={1.8} aria-hidden="true" />
              <span>{t("media.retry")}</span>
            </button>
          )}
        </span>
      )}
    </div>
  );
}
