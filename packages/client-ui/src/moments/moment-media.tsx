import type { Moment, MomentMediaItem, MomentMediaVariant } from "@agent-wechat/shared";
import { Maximize2, Play } from "lucide-react";
import { useEffect, useState } from "react";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { MediaDownloadButton } from "../media-download-button.tsx";
import { momentMediaDownloadVariant, saveMediaToDisk, suggestMediaFilename } from "../media-download.ts";
import { positiveAspectRatio } from "../media-frame-state.ts";
import { ProgressiveImage } from "../media-frame.tsx";
import { MediaLightbox } from "../media-lightbox.tsx";
import { StreamingVideo } from "../streaming-video.tsx";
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

/** One lazily loaded Moments image tile with progressive thumb-to-full loading and per-tile Retry. */
export function MomentMediaTile({
  connection,
  account,
  postId,
  index,
  variant,
  previewVariant,
  aspectRatio,
  fit = "cover",
  backdrop = false,
  alt,
  className = "",
  eager = false,
  compact = false,
}: {
  connection: Connection;
  account: string;
  postId: string;
  index: number;
  variant: MomentMediaVariant;
  /** Optional low-res preview variant (e.g. `"thumb"`) shown immediately while `"full"` loads. */
  previewVariant?: MomentMediaVariant;
  aspectRatio?: number;
  fit?: "cover" | "contain";
  backdrop?: boolean;
  alt: string;
  className?: string;
  eager?: boolean;
  compact?: boolean;
}) {
  const { element, visible } = useVisible<HTMLDivElement>();
  const [retryNonce, setRetryNonce] = useState(0);
  const shouldLoad = eager || visible;
  const loadPreview = Boolean(previewVariant && previewVariant !== variant);
  const preview = useMomentMedia(connection, account, postId, index, previewVariant ?? "thumb", shouldLoad && loadPreview, retryNonce);
  const target = useMomentMedia(connection, account, postId, index, variant, shouldLoad, retryNonce);

  return (
    <ProgressiveImage
      frameRef={element}
      src={target.url}
      previewSrc={loadPreview ? preview.url : ""}
      loading={target.loading || (loadPreview && preview.loading && !preview.url)}
      error={target.error}
      retryable={target.retryable}
      onRetry={() => setRetryNonce((value) => value + 1)}
      aspectRatio={aspectRatio}
      fit={fit}
      backdrop={backdrop}
      compact={compact}
      alt={alt}
      loadingLabel={t("moments.loadingMedia")}
      className={`moments-media-frame${className ? ` ${className}` : ""}`}
      imgClassName="moments-media-img"
    />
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
        const isSingle = layout === "single";
        const variant: MomentMediaVariant = isSingle && item.full ? "full" : "thumb";
        const previewVariant: MomentMediaVariant | undefined = variant === "full" ? "thumb" : undefined;
        const ratio = isSingle ? positiveAspectRatio(item.width, item.height) : undefined;
        const label = isLastWithOverflow
          ? t("moments.openMorePhotos", { count: overflow, total: media.length })
          : t("moments.openPhoto", { index: position + 1, total: media.length });
        return (
          <button
            key={item.index}
            type="button"
            className={`moments-photo-tile${isSingle ? " is-single" : ""}${layout === "three" || layout === "more" ? ` tile-${position}` : ""}`}
            style={isSingle && ratio ? { aspectRatio: String(ratio) } : undefined}
            aria-label={label}
            onClick={() => onOpenLightbox(position)}
          >
            <MomentMediaTile
              connection={connection}
              account={account}
              postId={postId}
              index={item.index}
              variant={variant}
              previewVariant={previewVariant}
              fit={isSingle ? "contain" : "cover"}
              backdrop={isSingle}
              alt=""
            />
            {isLastWithOverflow && (
              <span className="moments-photo-overflow" aria-hidden="true">
                +{overflow}
              </span>
            )}
            {detail && isSingle && (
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

/** Inline Moments video player with uncropped cover preview, Range-streamed playback, Download, and lightbox expand. */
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
  const duration = formatMomentDuration(item.durationSeconds);
  const ratio = positiveAspectRatio(item.width, item.height);

  return (
    <div ref={element} className={`moments-video${playing ? " is-playing" : ""}`} style={{ aspectRatio: String(ratio ?? 16 / 9) }}>
      {playing ? (
        <>
          <StreamingVideo
            connection={connection}
            accountId={account}
            target={{ kind: "moment", postId, index: item.index, variant: "full" }}
            poster={thumb.url || undefined}
            fillStage
            unavailableError={item.full ? undefined : t("moments.errorMediaFullNotOffered")}
            formatError={momentErrorMessage}
            isRetryable={isRetryableMediaError}
            autoPlay
            controls
            playsInline
            videoClassName="moments-video-el"
          />
          <div className="moments-video-playing-hud">
            <MomentMediaDownloadButton
              connection={connection}
              account={account}
              postId={postId}
              totalMedia={1}
              item={item}
              position={0}
              className="moments-video-download"
            />
            <button type="button" className="moments-video-expand" aria-label={t("moments.expandVideo")} onClick={onOpenLightbox}>
              <Maximize2 size={14} strokeWidth={1.8} />
            </button>
          </div>
        </>
      ) : (
        <div className="moments-video-poster-wrap">
          <ProgressiveImage
            src={thumb.url}
            loading={thumb.loading}
            error={thumb.error}
            retryable={thumb.retryable}
            onRetry={() => setRetryNonce((value) => value + 1)}
            dark
            fit="contain"
            backdrop
            alt=""
            loadingLabel={t("moments.loadingMedia")}
            className="moments-video-poster"
            imgClassName="moments-media-img"
          />
          {!thumb.error && (
            <button type="button" className="moments-video-poster-hit" aria-label={t("moments.playVideo")} onClick={() => setPlaying(true)}>
              <span className="moments-video-play" aria-hidden="true">
                <Play size={22} fill="currentColor" strokeWidth={1.5} />
              </span>
            </button>
          )}
          <div className="moments-video-hud">
            <span className="moments-video-duration">{duration}</span>
            <div className="moments-video-hud-actions">
              <MomentMediaDownloadButton
                connection={connection}
                account={account}
                postId={postId}
                totalMedia={1}
                item={item}
                position={0}
                className="moments-video-download"
              />
              <button type="button" className="moments-video-expand" aria-label={t("moments.expandVideo")} onClick={onOpenLightbox}>
                <Maximize2 size={14} strokeWidth={1.8} />
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/** Full-screen modal lightbox for a Moments post's photos, regular videos, and Channels videos. */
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
  const current = open ? items[activeIndex] : undefined;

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
      headerTools={
        current ? (
          <MomentMediaDownloadButton
            key={`${post.id}:${current.index}`}
            connection={connection}
            account={account}
            postId={post.id}
            totalMedia={post.media.length}
            item={current}
            position={activeIndex}
          />
        ) : undefined
      }
      renderStage={(item) => <MomentLightboxStage key={`${post.id}:${item.index}`} connection={connection} account={account} postId={post.id} item={item} />}
      renderThumbnail={(item) => (
        <MomentMediaTile connection={connection} account={account} postId={post.id} index={item.index} variant="thumb" alt="" eager compact />
      )}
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

function MomentMediaDownloadButton({
  connection,
  account,
  postId,
  totalMedia,
  item,
  position,
  className = "",
}: {
  connection: Connection;
  account: string;
  postId: string;
  totalMedia: number;
  item: MomentMediaItem;
  position: number;
  className?: string;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const unavailable = item.kind === "video" && !item.full;

  async function handleSave() {
    if (saving || unavailable) return;
    setSaving(true);
    setError("");
    try {
      const filename = suggestMediaFilename({
        kind: "moment",
        postId,
        mediaKind: item.kind,
        position,
        total: totalMedia,
      });
      await saveMediaToDisk({
        connection,
        accountId: account,
        target: {
          kind: "moment",
          postId,
          index: item.index,
          variant: momentMediaDownloadVariant(item),
        },
        filename,
      });
    } catch (err) {
      setError(momentErrorMessage(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <MediaDownloadButton
      state={unavailable ? "unavailable" : saving ? "saving" : "ready"}
      error={error}
      className={className}
      onClick={() => void handleSave()}
    />
  );
}

function MomentLightboxStage({ connection, account, postId, item }: { connection: Connection; account: string; postId: string; item: MomentMediaItem }) {
  const [retryNonce, setRetryNonce] = useState(0);
  const isVideo = item.kind === "video";
  const thumb = useMomentMedia(connection, account, postId, item.index, "thumb", true, retryNonce);
  const fullImage = useMomentMedia(connection, account, postId, item.index, "full", !isVideo && item.full, retryNonce);

  if (isVideo) {
    return (
      <StreamingVideo
        connection={connection}
        accountId={account}
        target={{ kind: "moment", postId, index: item.index, variant: "full" }}
        poster={thumb.url || undefined}
        fillStage
        unavailableError={item.full ? undefined : t("moments.errorMediaFullNotOffered")}
        formatError={momentErrorMessage}
        isRetryable={isRetryableMediaError}
        autoPlay
        controls
        playsInline
        videoClassName="media-preview moments-lightbox-video"
      />
    );
  }

  const target = item.full ? fullImage : thumb;
  return (
    <ProgressiveImage
      src={target.url}
      previewSrc={item.full ? thumb.url : ""}
      loading={target.loading || (item.full && thumb.loading && !thumb.url)}
      error={target.error}
      retryable={target.retryable}
      onRetry={() => setRetryNonce((value) => value + 1)}
      dark
      fit="contain"
      alt=""
      loadingLabel={t("moments.loadingMedia")}
      imgClassName="media-preview"
    />
  );
}
