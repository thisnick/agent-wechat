import { useState, type CSSProperties, type Ref } from "react";
import { t } from "./i18n.ts";
import { MediaFrame } from "./media-frame.tsx";
import { resolveStreamingVideoState } from "./media-frame-state.ts";
import { useMediaStreamUrl, type MediaStreamConnection, type MediaTicketInput } from "./use-media-stream.ts";
import "./media-frame.css";

/** Request native full-screen playback on a `<video>` element (standard Fullscreen API + WebKit/iOS fallback). */
export function requestVideoFullscreen(video: HTMLVideoElement | null): void {
  if (!video) return;
  if (typeof video.requestFullscreen === "function") {
    void video.requestFullscreen().catch(() => {});
    return;
  }
  const webkitVideo = video as HTMLVideoElement & { webkitEnterFullscreen?: () => void };
  if (typeof webkitVideo.webkitEnterFullscreen === "function") {
    webkitVideo.webkitEnterFullscreen();
  }
}

export type StreamingVideoProps = {
  connection: MediaStreamConnection;
  accountId: string;
  target: MediaTicketInput | null;
  enabled?: boolean;
  poster?: string;
  aspectRatio?: number;
  /** Fill parent stage dimensions (`100% × 100%`) without imposing an inline aspect-ratio box. */
  fillStage?: boolean;
  autoPlay?: boolean;
  controls?: boolean;
  playsInline?: boolean;
  preload?: "none" | "metadata" | "auto";
  className?: string;
  videoClassName?: string;
  videoRef?: Ref<HTMLVideoElement>;
  ariaLabel?: string;
  /** Pre-determined non-retryable unavailable message (e.g. `moment_media_full_not_offered`). */
  unavailableError?: string;
  formatError?: (error: unknown) => string;
  isRetryable?: (error: unknown) => boolean;
  isDesktop?: boolean;
  isWindows?: boolean;
};

function aspectRatioStyle(aspectRatio?: number): CSSProperties | undefined {
  if (typeof aspectRatio !== "number" || !Number.isFinite(aspectRatio) || aspectRatio <= 0) return undefined;
  return { aspectRatio: String(aspectRatio) };
}

/**
 * Shared HTTP `Range` streaming `<video>` player for Chat, Favorites, Moments, and Channels videos.
 * Never buffers full videos in JS RAM on hubs that support media tickets or Tauri `wxmedia`.
 * Shows only a minimal translucent spinner while minting/buffering (zero loading text),
 * and a clear failed state with Retry on error.
 */
export function StreamingVideo({
  connection,
  accountId,
  target,
  enabled = true,
  poster,
  aspectRatio,
  fillStage = false,
  autoPlay = false,
  controls = true,
  playsInline = true,
  preload = "metadata",
  className = "",
  videoClassName = "",
  videoRef,
  ariaLabel,
  unavailableError,
  formatError,
  isRetryable,
  isDesktop,
  isWindows,
}: StreamingVideoProps) {
  const stream = useMediaStreamUrl(connection, accountId, target, {
    enabled: enabled && !unavailableError,
    formatError,
    isRetryable,
    isDesktop,
    isWindows,
  });
  const [playbackNonce, setPlaybackNonce] = useState(0);
  const instanceKey = `${stream.url}#${stream.attempt}#${playbackNonce}`;
  const [bufferingKey, setBufferingKey] = useState("");
  const [errorKey, setErrorKey] = useState("");
  const wrapStyle = fillStage ? undefined : aspectRatioStyle(aspectRatio);

  const view = resolveStreamingVideoState({
    streamUrl: stream.url,
    streamLoading: stream.loading,
    streamError: stream.error,
    streamRetryable: stream.retryable,
    unavailableError,
    buffering: Boolean(stream.url) && bufferingKey === instanceKey,
    playbackError: Boolean(stream.url) && errorKey === instanceKey,
  });

  const handleRetry = () => {
    setErrorKey("");
    setBufferingKey("");
    setPlaybackNonce((current) => current + 1);
    stream.retry();
  };

  if (view.kind === "error") {
    const errorMessage = view.message || t("media.videoPlaybackFailed");
    return (
      <MediaFrame
        error={errorMessage}
        retryable={view.retryable}
        onRetry={view.retryable ? handleRetry : undefined}
        aspectRatio={fillStage ? undefined : aspectRatio}
        dark
        className={className}
      />
    );
  }

  if (view.kind === "resolving") {
    return (
      <div
        className={`streaming-video-wrap is-resolving${fillStage ? " is-fill-stage" : ""}${className ? ` ${className}` : ""}`}
        style={wrapStyle}
        role="status"
        aria-label={t("media.loadingVideo")}
      >
        {poster ? <img className="streaming-video-poster" src={poster} alt="" /> : <MediaFrame loading dark ariaLabel={t("media.loadingVideo")} />}
        <span className="media-frame-spinner-overlay" aria-hidden="true">
          <span className="media-frame-spinner-pill">
            <span className="media-frame-spinner" />
          </span>
        </span>
      </div>
    );
  }

  return (
    <div className={`streaming-video-wrap${fillStage ? " is-fill-stage" : ""}${className ? ` ${className}` : ""}`} style={wrapStyle}>
      <video
        ref={videoRef}
        key={instanceKey}
        className={videoClassName || "streaming-video-el"}
        src={view.url}
        poster={poster || undefined}
        controls={controls}
        playsInline={playsInline}
        autoPlay={autoPlay}
        preload={preload}
        aria-label={ariaLabel}
        onLoadStart={() => {
          if (autoPlay) setBufferingKey(instanceKey);
        }}
        onWaiting={() => setBufferingKey(instanceKey)}
        onLoadedMetadata={() => setBufferingKey("")}
        onLoadedData={() => setBufferingKey("")}
        onCanPlay={() => setBufferingKey("")}
        onPlaying={() => setBufferingKey("")}
        onSuspend={() => setBufferingKey("")}
        onPause={() => setBufferingKey("")}
        onError={() => {
          setBufferingKey("");
          setErrorKey(instanceKey);
        }}
      >
        <track kind="captions" />
      </video>
      {view.showSpinner && (
        <span className="media-frame-spinner-overlay" role="status" aria-label={t("media.loadingVideo")}>
          <span className="media-frame-spinner-pill" aria-hidden="true">
            <span className="media-frame-spinner" />
          </span>
        </span>
      )}
    </div>
  );
}
