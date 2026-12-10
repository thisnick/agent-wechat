import type { ReactNode, Ref } from "react";
import { Link2, Play, Radio } from "lucide-react";
import { channelsVideoSourceLine, channelsVideoTitle, formatChannelsDuration } from "./channels-card-helpers.ts";
import { emojiText } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import { MediaFrame } from "./media-frame.tsx";
import "./message-summary.css";
import "./shared-link.css";

/**
 * Shared Channels video card used in both chat messages and Moments posts.
 * Shows the cover art (or minimal shimmer/spinner while loading), optional play
 * overlay and duration badge when playable, 2-line title, and `WeChat Channels · <author>` footer.
 */
export function ChannelsVideoCard({
  title,
  sourceName,
  durationSeconds,
  thumbnail,
  loading = false,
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
  artRef?: Ref<HTMLSpanElement>;
  playable?: boolean;
  onPlay?: () => void;
  compact?: boolean;
  /** Optional muted right-aligned status text shown when the card is non-playable (e.g. `"View in WeChat"`). */
  unavailableLabel?: string;
}) {
  const resolvedTitle = channelsVideoTitle(title, sourceName, t("sharedLink.wechatChannels"));
  const duration = formatChannelsDuration(durationSeconds);
  const canPlay = playable && Boolean(onPlay);
  const showPlay = compact ? playable : canPlay;
  const sourceLine = channelsVideoSourceLine(t("sharedLink.wechatChannels"), sourceName, duration, showPlay);
  const loadingCover = loading && !thumbnail;

  const content = (
    <>
      <span className="shared-link-art" ref={artRef} aria-hidden="true">
        {thumbnail ?? (loading ? <MediaFrame loading compact ariaLabel={t("media.loadingImage")} /> : <Link2 strokeWidth={1.5} />)}
        {showPlay && !loadingCover && (
          <span className="shared-link-play">
            <Play size={18} fill="currentColor" />
          </span>
        )}
        {showPlay && duration && <span className="shared-link-duration">{duration}</span>}
      </span>
      <span className="shared-link-copy">
        <strong>{emojiText(resolvedTitle)}</strong>
        <span className="shared-link-source">
          <span>{emojiText(sourceLine)}</span>
          {!canPlay && unavailableLabel && <span className="shared-link-unavailable">{unavailableLabel}</span>}
        </span>
      </span>
    </>
  );

  if (compact) {
    return <div className="shared-link-card compact-link-card">{content}</div>;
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
  return <div className="bubble shared-link-card">{content}</div>;
}

/**
 * Shared Channels live card used in both chat messages and Moments posts.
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
