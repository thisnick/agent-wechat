import type { Moment, MomentMediaItem, MomentMediaVariant } from "@agent-wechat/shared";
import { ImageOff, Maximize2, Play, RotateCw } from "lucide-react";
import { useEffect, useState } from "react";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { MediaLightbox } from "../media-lightbox.tsx";
import { useVisible } from "../visible.tsx";
import { isRetryableMediaError, momentErrorMessage } from "./moment-errors.ts";
import { formatMomentDetailTime, formatMomentDuration, photoCollageLayout } from "./moment-helpers.ts";

type MediaLeaseState = {
  url: string;
  loading: boolean;
  error: string;
  retryable: boolean;
};

/** Lazily loads one Moments media item through `MomentMediaCache` once visible. */
export function useMomentMedia(
  connection: Connection,
  account: string,
  postId: string,
  index: number,
  variant: MomentMediaVariant,
  visible: boolean,
  retryNonce = 0,
): MediaLeaseState {
  const cached = connection.momentMedia.peek(account, postId, index, variant);
  const [state, setState] = useState<MediaLeaseState>(() => ({
    url: cached?.url ?? "",
    loading: !cached && visible,
    error: "",
    retryable: true,
  }));

  useEffect(() => {
    const peeked = connection.momentMedia.peek(account, postId, index, variant);
    if (!visible || retryNonce < 0) {
      setState({ url: peeked?.url ?? "", loading: false, error: "", retryable: true });
      return;
    }
    let active = true;
    const lease = connection.momentMedia.acquire(account, postId, index, variant);
    if (peeked) {
      setState({ url: peeked.url, loading: false, error: "", retryable: true });
    } else {
      setState({ url: "", loading: true, error: "", retryable: true });
    }
    void lease.ready
      .then((value) => {
        if (active) setState({ url: value.url, loading: false, error: "", retryable: true });
      })
      .catch((error: unknown) => {
        if (!active) return;
        if (error instanceof DOMException && error.name === "AbortError") return;
        setState({
          url: "",
          loading: false,
          error: momentErrorMessage(error),
          retryable: isRetryableMediaError(error),
        });
      });
    return () => {
      active = false;
      lease.release();
    };
  }, [connection, account, postId, index, variant, visible, retryNonce]);

  return state;
}

/** One lazily loaded Moments image tile with loading placeholder and per-tile Retry fallback. */
export function MomentMediaTile({
  connection,
  account,
  postId,
  index,
  variant,
  alt,
  className = "",
  eager = false,
}: {
  connection: Connection;
  account: string;
  postId: string;
  index: number;
  variant: MomentMediaVariant;
  alt: string;
  className?: string;
  eager?: boolean;
}) {
  const { element, visible } = useVisible<HTMLDivElement>();
  const [retryNonce, setRetryNonce] = useState(0);
  const shouldLoad = eager || visible;
  const { url, loading, error, retryable } = useMomentMedia(connection, account, postId, index, variant, shouldLoad, retryNonce);

  if (error) {
    return (
      <div ref={element} className={`moments-media-error ${className}`} role="status">
        <span className="moments-media-error-icon" aria-hidden="true">
          <ImageOff size={18} strokeWidth={1.7} />
        </span>
        <div className="moments-media-error-copy">
          <strong>{t("moments.mediaFailedTitle")}</strong>
          <span>{error}</span>
        </div>
        {retryable && (
          <button
            type="button"
            className="moments-retry-btn"
            onClick={(event) => {
              event.stopPropagation();
              setRetryNonce((value) => value + 1);
            }}
          >
            <RotateCw size={13} aria-hidden="true" />
            {t("moments.retry")}
          </button>
        )}
      </div>
    );
  }

  return (
    <div ref={element} className={`moments-media-frame ${loading || !url ? "media-placeholder" : ""} ${className}`}>
      {url ? <img src={url} alt={alt} className="moments-media-img" /> : <span className="moments-media-skeleton" aria-hidden="true" />}
    </div>
  );
}

/** Responsive media-first photo collage for 1–9 Moments photos. */
export function MomentPhotoGrid({
  connection,
  account,
  postId,
  media,
  detail = false,
  onOpenLightbox,
}: {
  connection: Connection;
  account: string;
  postId: string;
  media: readonly MomentMediaItem[];
  detail?: boolean;
  onOpenLightbox: (index: number) => void;
}) {
  if (media.length === 0) return null;
  const layout = photoCollageLayout(media.length);
  const visibleCount = layout === "more" ? 3 : media.length;
  const visibleItems = media.slice(0, visibleCount);
  const overflow = media.length - visibleCount;

  return (
    <div className={`moments-photos moments-photos-${layout}${detail ? " is-detail" : ""}`}>
      {visibleItems.map((item, position) => {
        const isLastWithOverflow = overflow > 0 && position === visibleItems.length - 1;
        const variant: MomentMediaVariant = layout === "single" && item.full ? "full" : "thumb";
        const label = isLastWithOverflow
          ? t("moments.openMorePhotos", { count: overflow, total: media.length })
          : t("moments.openPhoto", { index: position + 1, total: media.length });
        return (
          <button
            key={item.index}
            type="button"
            className={`moments-photo-tile${layout === "three" || layout === "more" ? ` tile-${position}` : ""}`}
            aria-label={label}
            onClick={() => onOpenLightbox(position)}
          >
            <MomentMediaTile connection={connection} account={account} postId={postId} index={item.index} variant={variant} alt="" />
            {isLastWithOverflow && (
              <span className="moments-photo-overflow" aria-hidden="true">
                +{overflow}
              </span>
            )}
            {detail && layout === "single" && (
              <span className="moments-lightbox-cue" aria-hidden="true">
                <Maximize2 size={12} strokeWidth={1.9} />
                {t("moments.lightbox")}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
}

/** Inline 16:9 Moments video player with poster preview, full playback and lightbox expand. */
export function MomentVideoPlayer({
  connection,
  account,
  postId,
  item,
  onOpenLightbox,
}: {
  connection: Connection;
  account: string;
  postId: string;
  item: MomentMediaItem;
  onOpenLightbox: () => void;
}) {
  const { element, visible } = useVisible<HTMLDivElement>();
  const [playing, setPlaying] = useState(false);
  const [retryNonce, setRetryNonce] = useState(0);
  const thumb = useMomentMedia(connection, account, postId, item.index, "thumb", visible, retryNonce);
  const full = useMomentMedia(connection, account, postId, item.index, "full", playing, retryNonce);
  const duration = formatMomentDuration(item.durationSeconds);

  return (
    <div ref={element} className="moments-video">
      {playing && full.url ? (
        <video className="moments-video-el" controls playsInline autoPlay poster={thumb.url || undefined} src={full.url}>
          <track kind="captions" />
        </video>
      ) : (
        <div className="moments-video-poster-wrap">
          {thumb.error ? (
            <div className="moments-media-error moments-video-error" role="status">
              <span className="moments-media-error-icon" aria-hidden="true">
                <ImageOff size={18} strokeWidth={1.7} />
              </span>
              <div className="moments-media-error-copy">
                <strong>{t("moments.videoFailedTitle")}</strong>
                <span>{thumb.error}</span>
              </div>
              {thumb.retryable && (
                <button type="button" className="moments-retry-btn" onClick={() => setRetryNonce((value) => value + 1)}>
                  <RotateCw size={13} aria-hidden="true" />
                  {t("moments.retry")}
                </button>
              )}
            </div>
          ) : (
            <div className={`moments-video-poster${thumb.loading || !thumb.url ? " media-placeholder" : ""}`}>
              {thumb.url && <img src={thumb.url} alt="" className="moments-media-img" />}
            </div>
          )}
          <button
            type="button"
            className="moments-video-play"
            aria-label={t("moments.playVideo")}
            disabled={playing && full.loading}
            onClick={() => setPlaying(true)}
          >
            <Play size={22} fill="currentColor" strokeWidth={1.5} />
          </button>
          <div className="moments-video-hud">
            <span className="moments-video-duration">{duration}</span>
            <button type="button" className="moments-video-expand" aria-label={t("moments.expandVideo")} onClick={onOpenLightbox}>
              <Maximize2 size={14} strokeWidth={1.8} />
            </button>
          </div>
          {playing && full.error && (
            <div className="moments-video-inline-error" role="status">
              <span>{full.error}</span>
              {full.retryable && (
                <button type="button" className="moments-retry-btn" onClick={() => setRetryNonce((value) => value + 1)}>
                  {t("moments.retry")}
                </button>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** Full-screen modal lightbox for a Moments post's photos and videos, reusing `MediaLightbox`. */
export function MomentLightbox({
  connection,
  account,
  post,
  authorName,
  index,
  onSelect,
  onClose,
}: {
  connection: Connection;
  account: string;
  post: Moment;
  authorName: string;
  index: number | null;
  onSelect: (nextIndex: number) => void;
  onClose: () => void;
}) {
  const items = post.media;
  const open = index !== null && index >= 0 && index < items.length;
  const activeIndex = open ? index : 0;

  return (
    <MediaLightbox
      open={open}
      items={items}
      index={activeIndex}
      getKey={(item) => `${post.id}:${item.index}`}
      isImage={(item) => item.kind === "image"}
      getItemLabel={(item, position) => `${item.kind === "video" ? t("photoViewer.video") : t("photoViewer.photo")} ${position + 1}`}
      headerInfo={
        <>
          <strong>{authorName}</strong>
          <span aria-live="polite">
            {`${activeIndex + 1} / ${items.length}`}
            {` · ${formatMomentDetailTime(post.createdAt)}`}
          </span>
        </>
      }
      renderStage={(item) => <MomentLightboxStage key={`${post.id}:${item.index}`} connection={connection} account={account} postId={post.id} item={item} />}
      renderThumbnail={(item) => <MomentMediaTile connection={connection} account={account} postId={post.id} index={item.index} variant="thumb" alt="" eager />}
      canPrevious={activeIndex > 0}
      canNext={activeIndex < items.length - 1}
      onMove={(direction) => {
        const next = activeIndex + direction;
        if (next >= 0 && next < items.length) onSelect(next);
      }}
      onSelect={onSelect}
      onClose={onClose}
    />
  );
}

function MomentLightboxStage({ connection, account, postId, item }: { connection: Connection; account: string; postId: string; item: MomentMediaItem }) {
  const [retryNonce, setRetryNonce] = useState(0);
  const stageVariant: MomentMediaVariant = item.kind === "video" ? "full" : item.full ? "full" : "thumb";
  const stage = useMomentMedia(connection, account, postId, item.index, stageVariant, true, retryNonce);
  const poster = useMomentMedia(connection, account, postId, item.index, "thumb", item.kind === "video", retryNonce);

  if (stage.error) {
    return (
      <div className="moments-lightbox-error" role="status">
        <ImageOff size={24} strokeWidth={1.6} aria-hidden="true" />
        <p>{stage.error}</p>
        {stage.retryable && (
          <button type="button" className="moments-retry-btn" onClick={() => setRetryNonce((value) => value + 1)}>
            <RotateCw size={13} aria-hidden="true" />
            {t("moments.retry")}
          </button>
        )}
      </div>
    );
  }
  if (!stage.url) {
    return <div className="moments-lightbox-loading media-placeholder" role="status" aria-label={t("moments.loadingMedia")} />;
  }
  if (item.kind === "video") {
    return (
      <video className="media-preview moments-lightbox-video" controls playsInline autoPlay poster={poster.url || undefined} src={stage.url}>
        <track kind="captions" />
      </video>
    );
  }
  return <img className="media-preview" src={stage.url} alt="" />;
}
