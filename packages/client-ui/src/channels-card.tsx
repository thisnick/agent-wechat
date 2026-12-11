import { ImageOff, Link2, Maximize2, Play, Radio, RotateCw } from "lucide-react";
import { type ReactNode, type Ref, useState } from "react";
import { channelsVideoSourceLine, channelsVideoTitle, formatChannelsDuration } from "./channels-card-helpers.ts";
import type { Connection } from "./connection.ts";
import { emojiText } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import { MediaDownloadButton } from "./media-download-button.tsx";
import { saveMediaToDisk } from "./media-download.ts";
import { MediaFrame } from "./media-frame.tsx";
import { MediaLightbox } from "./media-lightbox.tsx";
import { isRetryableMediaError, momentErrorMessage } from "./moments/moment-errors.ts";
import { StreamingVideo } from "./streaming-video.tsx";
import { type ChannelsMediaSource, useChannelsMedia } from "./use-channels-media.ts";
import type { MediaTicketInput } from "./use-media-stream.ts";
import { useVisible } from "./visible.tsx";
import "./message-summary.css";
import "./shared-link.css";

/**
 * Shared Channels video card used across Chat messages, Moments posts, and Favorites.
 * Keeps identical loading shimmer/spinner, cover framing, play overlay, duration badge,
 * cover-failed retry, and unavailable ("View in WeChat") presentation everywhere.
 */
export function ChannelsVideoCard({
  title,
  sourceName,
  durationSeconds,
  thumbnail,
  loading = false,
  failed = false,
  onRetry,
  artRef,
  playable = false,
  onPlay,
  compact = false,
  unavailableLabel,
}: {
  title?: string | null;
  sourceName?: string | null;
  durationSeconds?: number | null;
  thumbnail?: ReactNode;
  loading?: boolean;
  failed?: boolean;
  onRetry?: () => void;
  artRef?: Ref<HTMLSpanElement>;
  playable?: boolean;
  onPlay?: () => void;
  compact?: boolean;
  /** Optional muted right-aligned status text shown when the card is non-playable (defaults to `"View in WeChat"`). */
  unavailableLabel?: string;
}) {
  const resolvedTitle = channelsVideoTitle(title, sourceName, t("sharedLink.wechatChannels"));
  const duration = formatChannelsDuration(durationSeconds);
  const canPlay = playable && Boolean(onPlay);
  const showPlay = compact ? playable : canPlay;
  const sourceLine = channelsVideoSourceLine(t("sharedLink.wechatChannels"), sourceName, duration, showPlay);
  const loadingCover = loading && !thumbnail;
  const coverFailed = failed && !thumbnail && !loading;
  const resolvedUnavailable = !compact && !canPlay && !loadingCover ? (unavailableLabel ?? t("messageSummary.viewInWechat")) : undefined;

  const content = (
    <>
      <span className="shared-link-art" ref={artRef} aria-hidden="true">
        {thumbnail ??
          (loading ? (
            <MediaFrame loading compact dark ariaLabel={t("media.loadingImage")} />
          ) : coverFailed ? (
            <ImageOff strokeWidth={1.5} className="shared-link-art-failed" />
          ) : (
            <Link2 strokeWidth={1.5} />
          ))}
        {showPlay && !loadingCover && (
          <span className="shared-link-play">
            <Play size={18} fill="currentColor" />
          </span>
        )}
        {showPlay && !loadingCover && duration && <span className="shared-link-duration">{duration}</span>}
      </span>
      <span className="shared-link-copy">
        <strong>{emojiText(resolvedTitle)}</strong>
        <span className="shared-link-source">
          <span>{emojiText(sourceLine)}</span>
          {!canPlay && coverFailed && onRetry && !compact ? (
            <button type="button" className="shared-link-retry" onClick={onRetry}>
              <RotateCw size={11} strokeWidth={1.9} aria-hidden="true" />
              <span>{t("media.retry")}</span>
            </button>
          ) : (
            resolvedUnavailable && <span className="shared-link-unavailable">{resolvedUnavailable}</span>
          )}
        </span>
      </span>
    </>
  );

  if (compact) {
    return <div className="shared-link-card compact-link-card channels-video-card">{content}</div>;
  }
  if (canPlay && onPlay) {
    return (
      <button
        type="button"
        className="bubble shared-link-card channels-video-card"
        aria-label={t("sharedLink.playChannelsVideo", { title: resolvedTitle })}
        onClick={onPlay}
      >
        {content}
      </button>
    );
  }
  return <div className="bubble shared-link-card channels-video-card is-unavailable">{content}</div>;
}

/**
 * Shared Channels live card used across Chat messages, Moments posts, and Favorites.
 */
export function ChannelsLiveCard({ title, hostName, liveStatus }: { title?: string | null; hostName?: string | null; liveStatus?: string | null }) {
  return (
    <div className="bubble summary-card summary-channels-live">
      <div className="summary-card-stack">
        {hostName?.trim() && (
          <div className="summary-card-head">
            {liveStatus !== "ended" && <span className="summary-live-dot" aria-hidden="true" />}
            <span>{emojiText(hostName.trim())}</span>
          </div>
        )}
        <span className="summary-card-title">{emojiText(title?.trim() || t("messageSummary.channelsLive"))}</span>
      </div>
      <div className="summary-card-foot">
        <span className="summary-card-head">
          <Radio size={12} aria-hidden="true" />
          {t("messageSummary.channelsLive")}
        </span>
        <span>{t("messageSummary.viewInWechat")}</span>
      </div>
    </div>
  );
}

export function ChannelsDownloadButton({
  connection,
  account,
  target,
  filename,
  className = "",
}: {
  connection: Connection;
  account: string;
  target: MediaTicketInput;
  filename: string;
  className?: string;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  async function handleSave() {
    if (saving) return;
    setSaving(true);
    setError("");
    try {
      await saveMediaToDisk({
        connection,
        accountId: account,
        target,
        filename,
      });
    } catch (err) {
      setError(momentErrorMessage(err));
    } finally {
      setSaving(false);
    }
  }

  return <MediaDownloadButton state={saving ? "saving" : "ready"} error={error} className={className} onClick={() => void handleSave()} />;
}

/**
 * Unified Channels card component backed by `useChannelsMedia(source)` for Chat, Moments, and Favorites.
 * Handles cover loading, failure/retry, unavailable state, live cards, optional action bar, and
 * shared `MediaLightbox` + `StreamingVideo` playback when no external gallery opener is provided.
 */
export function ChannelsCard({
  source,
  compact = false,
  showActionsBar = false,
}: {
  source: ChannelsMediaSource;
  compact?: boolean;
  showActionsBar?: boolean;
}) {
  const { element, visible } = useVisible<HTMLSpanElement>();
  const media = useChannelsMedia(source, { visible });

  if (media.kind === "live") {
    return <ChannelsLiveCard title={media.title} hostName={media.sourceName} liveStatus={media.liveStatus} />;
  }

  const title = channelsVideoTitle(media.title, media.sourceName, t("sharedLink.wechatChannels"));
  const card = (
    <ChannelsVideoCard
      title={media.title}
      sourceName={media.sourceName}
      durationSeconds={media.durationSeconds}
      thumbnail={media.coverUrl ? <img src={media.coverUrl} alt="" onError={media.onCoverError} /> : undefined}
      loading={media.loading}
      failed={media.failed}
      onRetry={media.retry}
      artRef={element}
      playable={media.playable}
      onPlay={media.open}
      compact={compact}
    />
  );

  const hasBuiltInViewer = Boolean(!source.onOpen && media.playable && media.streamTarget);
  if (!showActionsBar && !hasBuiltInViewer) {
    return card;
  }

  return (
    <div className="fav-channels-block">
      {card}
      {showActionsBar && media.playable && media.streamTarget && (
        <div className="fav-photo-bar">
          <button type="button" className="fav-media-pill-btn fav-video-fullscreen-btn" aria-label={t("media.fullscreen")} onClick={media.open}>
            <Maximize2 size={12} aria-hidden="true" />
            <span>{t("media.fullscreen")}</span>
          </button>
          <ChannelsDownloadButton connection={media.connection} account={media.account} target={media.streamTarget} filename={media.downloadFilename} />
        </div>
      )}
      {hasBuiltInViewer && media.streamTarget && (
        <MediaLightbox
          open={media.viewerOpen}
          items={[media.itemKey]}
          index={0}
          getKey={(key) => key}
          isImage={() => false}
          getItemLabel={() => title}
          headerInfo={
            <>
              <strong>{media.sourceName || t("sharedLink.wechatChannels")}</strong>
              <span>{title}</span>
            </>
          }
          headerTools={
            <ChannelsDownloadButton connection={media.connection} account={media.account} target={media.streamTarget} filename={media.downloadFilename} />
          }
          renderStage={() => (
            <StreamingVideo
              connection={media.connection}
              accountId={media.account}
              target={media.streamTarget}
              poster={media.coverUrl || undefined}
              fillStage
              formatError={momentErrorMessage}
              isRetryable={isRetryableMediaError}
              autoPlay
              controls
              playsInline
              videoClassName="media-preview moments-lightbox-video"
            />
          )}
          renderThumbnail={() => null}
          canPrevious={false}
          canNext={false}
          onMove={() => {}}
          onSelect={() => {}}
          onClose={media.closeViewer}
        />
      )}
    </div>
  );
}
