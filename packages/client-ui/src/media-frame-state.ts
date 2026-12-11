/**
 * Pure state helpers for `MediaFrame`, `ProgressiveImage`, and `StreamingVideo`.
 * Kept free of JSX/CSS so unit tests run directly under Node.
 */

export const IMAGE_DECODE_FAILED_SENTINEL = "__image_decode_failed__";

const MAX_DECODED_URL_CACHE = 256;
const decodedUrlCache = new Set<string>();

/** Remember that an image URL has already finished loading and decoding in this session. */
export function markImageDecoded(url: string): void {
  if (!url) return;
  if (decodedUrlCache.has(url)) {
    decodedUrlCache.delete(url);
  }
  decodedUrlCache.add(url);
  while (decodedUrlCache.size > MAX_DECODED_URL_CACHE) {
    const oldest = decodedUrlCache.values().next().value;
    if (oldest === undefined) break;
    decodedUrlCache.delete(oldest);
  }
}

/** Forget a previously recorded decoded image URL (for example if it later errors). */
export function forgetDecodedImage(url: string): void {
  decodedUrlCache.delete(url);
}

/** True when this URL was already decoded earlier in the page session. */
export function isImageDecoded(url: string): boolean {
  return Boolean(url) && decodedUrlCache.has(url);
}

/** Clear the in-memory decoded URL cache (used in tests). */
export function clearDecodedImageCache(): void {
  decodedUrlCache.clear();
}

/** Return a valid positive `width / height` aspect ratio when both dimensions are known. */
export function positiveAspectRatio(width: number | null | undefined, height: number | null | undefined): number | undefined {
  if (typeof width !== "number" || typeof height !== "number") return undefined;
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) return undefined;
  return width / height;
}

/**
 * Return `url` only when it is safe to interpolate into a CSS `url("...")`
 * backdrop value (same-origin relative paths, `blob:`, or `http(s):` URLs with
 * no quotes, parens, backslashes, or whitespace).
 */
export function safeCssBackdropUrl(url: string): string {
  if (!url) return "";
  if (!/^(?:blob:|https?:\/\/|\/)/.test(url)) return "";
  if (/["'()\\\s\u0000-\u001f]/.test(url)) return "";
  return url;
}

export type PreloadImageElement = {
  src: string;
  complete?: boolean;
  naturalWidth?: number;
  onload: ((...args: never[]) => unknown) | null;
  onerror: ((...args: never[]) => unknown) | null;
  decode?: () => Promise<void>;
};

/**
 * Preload and decode an image URL before swapping it into the DOM so full-res
 * upgrades transition cleanly with zero white flash or layout jump.
 */
export function preloadImage(url: string, createImage?: () => PreloadImageElement): Promise<boolean> {
  if (!url) return Promise.resolve(false);
  if (isImageDecoded(url)) return Promise.resolve(true);

  const factory: () => PreloadImageElement =
    createImage ??
    (() => {
      if (typeof Image === "function") return new Image();
      throw new Error("Image constructor unavailable");
    });

  return new Promise<boolean>((resolve) => {
    let settled = false;
    const finish = (ok: boolean) => {
      if (settled) return;
      settled = true;
      if (ok) markImageDecoded(url);
      resolve(ok);
    };

    let img: PreloadImageElement;
    try {
      img = factory();
    } catch {
      finish(true);
      return;
    }

    const settleLoaded = () => {
      if (typeof img.decode === "function") {
        void img
          .decode()
          .catch(() => {
            /* Some valid images fail decode() after onload; still render them. */
          })
          .finally(() => finish(true));
      } else {
        finish(true);
      }
    };

    img.onload = settleLoaded;
    img.onerror = () => finish(false);
    img.src = url;
    if (img.complete && typeof img.naturalWidth === "number" && img.naturalWidth > 0) {
      settleLoaded();
    }
  });
}

export type ProgressiveImageInput = {
  src?: string;
  previewSrc?: string;
  decodedSrc: string;
  decodedPreviewSrc?: string;
  failedSrc: string;
  brokenPreviewSrc: string;
  loading?: boolean;
  upgrading?: boolean;
  error?: string;
  blurPreview?: boolean;
};

export type ProgressiveImageViewState =
  | { kind: "ready"; displayUrl: string; blurred: false; showSpinner: false; upgradeError: "" }
  | { kind: "preview"; displayUrl: string; blurred: boolean; showSpinner: boolean; upgradeError: string }
  | { kind: "loading" }
  | { kind: "error"; message: string }
  | { kind: "empty" };

/**
 * Pure state machine for `ProgressiveImage`:
 * - Once `src` is decoded, swaps cleanly to `src` (`ready`, no blur, no spinner).
 * - While `src` is loading or decoding and `previewSrc` is decoded (or callers do not track
 *   `decodedPreviewSrc`), shows `previewSrc` with subtle blur + minimal spinner overlay.
 * - While `previewSrc` itself is still decoding (when `decodedPreviewSrc` is tracked), keeps the
 *   loading skeleton visible so an intrinsic bubble never collapses to 0px before decode finishes.
 * - If `previewSrc` is visible and the full-res upgrade fails, keeps `previewSrc` visible
 *   crisp with a compact retry overlay rather than hiding the preview.
 * - If no `previewSrc` is available, shows shimmer + spinner while loading, or clear failed state on error.
 */
export function resolveProgressiveImageState(input: ProgressiveImageInput): ProgressiveImageViewState {
  const src = input.src ?? "";
  const previewSrc = input.previewSrc ?? "";
  const validPreview = previewSrc && previewSrc !== input.brokenPreviewSrc ? previewSrc : "";
  const srcReady = Boolean(src && (input.decodedSrc === src || isImageDecoded(src)));
  const srcFailed = Boolean(src && input.failedSrc === src);
  const srcDecoding = Boolean(src && !srcReady && !srcFailed);
  const previewFailed = Boolean(previewSrc && input.brokenPreviewSrc === previewSrc);
  const previewReady = Boolean(
    validPreview && (input.decodedPreviewSrc === undefined || input.decodedPreviewSrc === validPreview || isImageDecoded(validPreview)),
  );
  const previewDecoding = Boolean(validPreview && !previewReady);

  if (srcReady) {
    return {
      kind: "ready",
      displayUrl: src,
      blurred: false,
      showSpinner: false,
      upgradeError: "",
    };
  }

  if (previewReady) {
    const isUpgrading = Boolean(input.loading || input.upgrading || srcDecoding);
    const upgradeError = !isUpgrading ? input.error || (srcFailed ? IMAGE_DECODE_FAILED_SENTINEL : "") : "";
    return {
      kind: "preview",
      displayUrl: validPreview,
      blurred: isUpgrading && input.blurPreview !== false,
      showSpinner: isUpgrading,
      upgradeError,
    };
  }

  if (input.loading || srcDecoding || previewDecoding) {
    return { kind: "loading" };
  }

  if (input.error || srcFailed || previewFailed) {
    return { kind: "error", message: input.error || IMAGE_DECODE_FAILED_SENTINEL };
  }

  return { kind: "empty" };
}

export type StreamingVideoStateInput = {
  streamUrl: string;
  streamLoading: boolean;
  streamError: string;
  streamRetryable: boolean;
  unavailableError?: string;
  buffering: boolean;
  playbackError: boolean;
};

export type StreamingVideoViewState =
  | { kind: "error"; message: string; retryable: boolean; isPlaybackError: boolean }
  | { kind: "resolving" }
  | { kind: "video"; url: string; showSpinner: boolean };

/** Pure presentation state for `StreamingVideo`: resolving ticket -> video (+ buffering spinner) or error + Retry. */
export function resolveStreamingVideoState(input: StreamingVideoStateInput): StreamingVideoViewState {
  if (input.unavailableError) {
    return { kind: "error", message: input.unavailableError, retryable: false, isPlaybackError: false };
  }
  if (input.streamError) {
    return { kind: "error", message: input.streamError, retryable: input.streamRetryable, isPlaybackError: false };
  }
  if (input.playbackError) {
    return { kind: "error", message: "", retryable: true, isPlaybackError: true };
  }
  if (!input.streamUrl) {
    return { kind: "resolving" };
  }
  return {
    kind: "video",
    url: input.streamUrl,
    showSpinner: input.buffering || input.streamLoading,
  };
}
