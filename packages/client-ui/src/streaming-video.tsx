import { useCallback, useEffect, useRef, useState, type CSSProperties, type Ref } from "react";
import { t } from "./i18n.ts";
import { MediaFrame } from "./media-frame.tsx";
import { resolveStreamingVideoState } from "./media-frame-state.ts";
import {
  DEFAULT_TICKET_RENEW_LEAD_MS,
  computeTicketRenewalDelayMs,
  targetCacheKey,
  useMediaStreamUrl,
  type MediaStreamConnection,
  type MediaTicketInput,
} from "./use-media-stream.ts";
import "./media-frame.css";

type PlaybackSnapshot = {
  time: number;
  shouldPlay: boolean;
  rate: number;
};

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
  /** Lead time before `expiresAt` to proactively renew idle media tickets (defaults to 2 minutes). */
  ticketRenewLeadMs?: number;
};

function aspectRatioStyle(aspectRatio?: number): CSSProperties | undefined {
  if (typeof aspectRatio !== "number" || !Number.isFinite(aspectRatio) || aspectRatio <= 0) return undefined;
  return { aspectRatio: String(aspectRatio) };
}

/**
 * Shared HTTP `Range` streaming `<video>` player for Chat, Favorites, Moments, and Channels videos.
 * Never buffers full videos in JS RAM on hubs that support media tickets or Tauri `wxmedia`.
 * Proactively renews idle web media tickets before `expiresAt` and auto-recovers once on a
 * ticketed playback error while restoring `currentTime`, playback rate, and play/pause state.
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
  ticketRenewLeadMs = DEFAULT_TICKET_RENEW_LEAD_MS,
}: StreamingVideoProps) {
  const stream = useMediaStreamUrl(connection, accountId, target, {
    enabled: enabled && !unavailableError,
    formatError,
    isRetryable,
    isDesktop,
    isWindows,
  });
  const rawTargetKey = targetCacheKey(target);
  const targetKey = rawTargetKey && accountId ? `${accountId}:${rawTargetKey}` : "";
  const [playbackNonce, setPlaybackNonce] = useState(0);
  const instanceKey = `${stream.url}#${stream.attempt}#${playbackNonce}`;
  const [bufferingKey, setBufferingKey] = useState("");
  const [errorKey, setErrorKey] = useState("");
  const wrapStyle = fillStage ? undefined : aspectRatioStyle(aspectRatio);

  const localVideoRef = useRef<HTMLVideoElement | null>(null);
  const playbackRef = useRef<PlaybackSnapshot>({ time: 0, shouldPlay: autoPlay, rate: 1 });
  const pendingRestoreRef = useRef<PlaybackSnapshot | null>(null);
  const awaitingRestoreSeekRef = useRef(false);
  const autoRecoveryCountRef = useRef(0);
  const needsRenewalOnPauseRef = useRef(false);
  const lastTargetKeyRef = useRef(targetKey);

  if (lastTargetKeyRef.current !== targetKey) {
    lastTargetKeyRef.current = targetKey;
    playbackRef.current = { time: 0, shouldPlay: autoPlay, rate: 1 };
    pendingRestoreRef.current = null;
    awaitingRestoreSeekRef.current = false;
    autoRecoveryCountRef.current = 0;
    needsRenewalOnPauseRef.current = false;
  }

  const assignVideoRef = useCallback(
    (node: HTMLVideoElement | null) => {
      localVideoRef.current = node;
      if (typeof videoRef === "function") {
        videoRef(node);
      } else if (videoRef && "current" in videoRef) {
        (videoRef as { current: HTMLVideoElement | null }).current = node;
      }
    },
    [videoRef],
  );

  const captureSnapshot = useCallback((shouldPlayOverride?: boolean): PlaybackSnapshot => {
    const video = localVideoRef.current;
    const rawTime = video && Number.isFinite(video.currentTime) && video.currentTime > 0 ? video.currentTime : playbackRef.current.time;
    const rawRate = video && Number.isFinite(video.playbackRate) && video.playbackRate > 0 ? video.playbackRate : playbackRef.current.rate;
    const shouldPlay = shouldPlayOverride ?? playbackRef.current.shouldPlay;
    return { time: rawTime, shouldPlay, rate: rawRate };
  }, []);

  const renewWithRestore = useCallback(
    (snapshot: PlaybackSnapshot) => {
      if (snapshot.time > 0 || snapshot.shouldPlay || snapshot.rate !== 1) {
        pendingRestoreRef.current = snapshot;
      }
      needsRenewalOnPauseRef.current = false;
      setErrorKey("");
      setBufferingKey("");
      stream.retry();
    },
    [stream.retry],
  );

  // Proactively refresh idle/paused web tickets shortly before `expiresAt` so long-mounted
  // videos do not hit 401 when the user later presses play or seeks.
  useEffect(() => {
    if (!stream.isTicketed || !stream.url || !stream.expiresAt) return;
    const delayMs = computeTicketRenewalDelayMs(stream.expiresAt, Date.now(), ticketRenewLeadMs);
    if (delayMs === null) return;
    const timer = setTimeout(() => {
      const video = localVideoRef.current;
      if (!video || video.paused || video.ended) {
        renewWithRestore(captureSnapshot(false));
      } else {
        needsRenewalOnPauseRef.current = true;
      }
    }, delayMs);
    return () => clearTimeout(timer);
  }, [stream.isTicketed, stream.url, stream.expiresAt, ticketRenewLeadMs, captureSnapshot, renewWithRestore]);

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
    const snap = captureSnapshot();
    if (snap.time > 0 || snap.shouldPlay || snap.rate !== 1) {
      pendingRestoreRef.current = snap;
    }
    awaitingRestoreSeekRef.current = false;
    autoRecoveryCountRef.current = 0;
    needsRenewalOnPauseRef.current = false;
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
        ref={assignVideoRef}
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
        onLoadedMetadata={(event) => {
          setBufferingKey("");
          const restore = pendingRestoreRef.current;
          if (!restore) {
            awaitingRestoreSeekRef.current = false;
            autoRecoveryCountRef.current = 0;
            return;
          }
          pendingRestoreRef.current = null;
          const video = event.currentTarget;
          if (restore.rate > 0 && Number.isFinite(restore.rate)) {
            video.playbackRate = restore.rate;
          }
          if (restore.time > 0 && Number.isFinite(restore.time)) {
            awaitingRestoreSeekRef.current = true;
            const clamped = Number.isFinite(video.duration) && video.duration > 0 ? Math.min(restore.time, video.duration) : restore.time;
            video.currentTime = clamped;
          } else {
            awaitingRestoreSeekRef.current = false;
            autoRecoveryCountRef.current = 0;
          }
          if (restore.shouldPlay && typeof video.play === "function") {
            void Promise.resolve(video.play()).catch(() => {});
          }
        }}
        onLoadedData={() => {
          setBufferingKey("");
          if (!pendingRestoreRef.current && !awaitingRestoreSeekRef.current) {
            autoRecoveryCountRef.current = 0;
          }
        }}
        onCanPlay={() => setBufferingKey("")}
        onPlay={() => {
          playbackRef.current.shouldPlay = true;
        }}
        onPlaying={() => {
          setBufferingKey("");
          if (!pendingRestoreRef.current && !awaitingRestoreSeekRef.current) {
            autoRecoveryCountRef.current = 0;
          }
          playbackRef.current.shouldPlay = true;
        }}
        onTimeUpdate={(event) => {
          const time = event.currentTarget.currentTime;
          if (Number.isFinite(time) && time > 0) playbackRef.current.time = time;
        }}
        onSeeked={(event) => {
          awaitingRestoreSeekRef.current = false;
          autoRecoveryCountRef.current = 0;
          const time = event.currentTarget.currentTime;
          if (Number.isFinite(time)) playbackRef.current.time = time;
        }}
        onRateChange={(event) => {
          const rate = event.currentTarget.playbackRate;
          if (Number.isFinite(rate) && rate > 0) playbackRef.current.rate = rate;
        }}
        onSuspend={() => setBufferingKey("")}
        onPause={(event) => {
          setBufferingKey("");
          const video = event.currentTarget;
          if (!video.error) {
            playbackRef.current.shouldPlay = false;
            if (Number.isFinite(video.currentTime)) playbackRef.current.time = video.currentTime;
            if (needsRenewalOnPauseRef.current && stream.isTicketed) {
              renewWithRestore(captureSnapshot(false));
            }
          }
        }}
        onError={() => {
          setBufferingKey("");
          if (stream.isTicketed && autoRecoveryCountRef.current < 1) {
            autoRecoveryCountRef.current += 1;
            renewWithRestore(captureSnapshot());
            return;
          }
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
