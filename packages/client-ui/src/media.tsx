import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE, type MediaAsset, type NativeMessage } from "@agent-wechat/shared";
import { type ReactNode, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { MediaDownload } from "./chat-media-download.tsx";
import type { Connection } from "./connection.ts";
import { ConversationItem } from "./conversation-scroll.tsx";
import { fileSize } from "./file-size.ts";
import { t } from "./i18n.ts";
import { MediaFrame, ProgressiveImage } from "./media-frame.tsx";
import { MessageTranslationPanel } from "./message-translation.tsx";
import { VoiceTranscriptButton, VoiceTranscriptPanel } from "./voice-transcript.tsx";
import type { IncomingMedia } from "./media-inbox.ts";
import { canRetryMediaSubmission, pendingMediaCommitted, type MediaOutbox, type PendingMedia } from "./media-outbox.ts";
import { PendingBatchAttachment } from "./pending-media-batch.tsx";
import { mediaPreviewIdentity } from "./media-preview-cache.ts";
import {
  cachedOriginal,
  cachedVariant,
  canAutoRetrieve,
  canRetrieve,
  canStreamVideo,
  downloadAsset,
  imagePreview,
  isVideoMessage,
  standardImage,
  videoAsset,
} from "./media-variants.ts";
import { useMediaViewer } from "./media-viewer-context.ts";
import { messageTime } from "./message-time.ts";
import { PlayBadge } from "./primitives/play-badge.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { PendingMessage, type PendingStatus } from "./pending-send.tsx";
import { PendingQuote } from "./quoted-reply.tsx";
import { readableError } from "./session.ts";
import { StreamingVideo } from "./streaming-video.tsx";
import { Icon } from "./ui.tsx";
import { usePictureOnScreen, useVisible } from "./visible.tsx";

export { MediaDownload } from "./chat-media-download.tsx";

const ended = new Set(["available", "accepted", "failed", "cancelled", "needs_review", "partial", "expired", "unsupported"]);

export function PendingAttachments({
  connection,
  account,
  threadId,
  messages,
  empty,
}: {
  connection: Connection;
  account: string;
  threadId: string | null;
  messages: NativeMessage[];
  empty?: ReactNode;
}) {
  const outbox = connection.mediaOutbox(account);
  const pending = useSyncExternalStore(outbox.subscribe, outbox.snapshot);
  const newest = messages.filter((message) => message.direction === "outgoing").at(-1)?.id;
  useEffect(() => {
    if (newest && threadId) outbox.refresh(threadId);
  }, [outbox, newest, threadId]);
  const visible = pending.filter((item) => item.threadId === threadId && !pendingMediaCommitted(item, messages));
  if (visible.length === 0) return <>{empty}</>;
  return (
    <>
      {visible.map((item) => (
        <ConversationItem key={item.key} messageId={`pending-media:${item.key}`}>
          {item.batch ? (
            <PendingBatchAttachment item={item} outbox={outbox} connection={connection} messages={messages} />
          ) : (
            <PendingAttachment item={item} outbox={outbox} />
          )}
        </ConversationItem>
      ))}
    </>
  );
}

function PendingAttachment({ item, outbox }: { item: PendingMedia; outbox: MediaOutbox }) {
  const { job } = item;
  const notes = (job?.result as { chunks?: { state: string }[] } | null)?.chunks;
  const sent = Array.isArray(notes) ? notes.filter((note) => note.state === "accepted").length : 0;
  const failed = item.stage === "failed" || (!!job && ["failed", "expired", "unsupported"].includes(job.state));
  const accepted = job?.state === "accepted";
  // Anything else that has stopped leaves the outcome unknown, so nothing here sends again.
  const uncertain =
    !accepted && (item.uncertain || (!failed && !!item.error) || job?.state === "needs_review" || job?.state === "partial" || (failed && sent > 0));
  const cancellable = item.stage === "uploading" || (!!job && !ended.has(job.state));
  const status: PendingStatus = uncertain
    ? { kind: "uncertain" }
    : failed
      ? { kind: "failed" }
      : accepted
        ? { kind: "sent", at: messageTime(job.createdAt) }
        : {
            kind: "sending",
            progress: job?.totalBytes ? Math.min(100, Math.round((job.completedBytes / job.totalBytes) * 100)) : undefined,
            cancel: cancellable ? () => void outbox.cancel(item.key) : undefined,
            cancelling: job?.cancelRequested,
          };
  const check = t("media.checkConversationBeforeSendingAgain");
  const note = uncertain ? (
    <>
      {Array.isArray(notes) && notes.length > 1 ? t("media.notesSentCheck", { sent, count: notes.length }) : check}
      {item.error && <small className="send-explanation">{item.error}</small>}
    </>
  ) : failed ? (
    item.error || t("media.notSent")
  ) : accepted && item.unloaded ? (
    t("media.acceptedLoadingMessage")
  ) : undefined;
  const dismiss = (
    <button type="button" onClick={() => outbox.dismiss(item.key)}>
      {t("media.dismiss")}
    </button>
  );
  return (
    <PendingMessage
      status={status}
      note={note}
      data-media-state={job?.state ?? item.stage}
      actions={
        uncertain ? (
          <>
            {(item.sourceId || job) && (
              <button type="button" onClick={() => void outbox.check(item.key)}>
                {t("media.checkStatus")}
              </button>
            )}
            {dismiss}
          </>
        ) : failed ? (
          <>
            {(job?.retryable || canRetryMediaSubmission(item)) && (
              <button type="button" onClick={() => void outbox.retry(item.key)}>
                {t("media.retry")}
              </button>
            )}
            {dismiss}
          </>
        ) : accepted && item.unloaded ? (
          dismiss
        ) : undefined
      }
    >
      <PendingContentWithQuote item={item} file={outbox.preview(item.key)} />
    </PendingMessage>
  );
}

function PendingContentWithQuote({ item, file }: { item: PendingMedia; file?: string }) {
  const content = <PendingContent item={item} file={file} />;
  if (!item.quote) return content;
  return (
    <div className="media-reply">
      <PendingQuote preview={item.quotePreview} />
      {content}
    </div>
  );
}

/** The picked photo or video, which only this page has, or a stand-in after a reload. */
function PendingContent({ item, file }: { item: PendingMedia; file?: string }) {
  if (item.kind === "file")
    return (
      <div className="bubble attachment-file">
        <Icon name="file" />
        <span>
          <strong>{item.name}</strong>
          <small>{fileSize(item.size)}</small>
        </span>
      </div>
    );
  const placeholder = (
    <div className="media-placeholder" role="img" aria-label={item.name}>
      <Icon name={item.kind === "image" ? "image" : "play"} />
    </div>
  );
  if (item.kind === "voice") return <div className="bubble media-card voice-card">{placeholder}</div>;
  return (
    <div className={`bubble media-card visual-media${item.kind === "video" ? " video-card" : ""}`}>
      {file ? <LocalPreview url={file} video={item.kind === "video"} name={item.name} placeholder={placeholder} /> : placeholder}
    </div>
  );
}

function LocalPreview({ url, video, name, placeholder }: { url: string; video: boolean; name: string; placeholder: ReactNode }) {
  const [broken, setBroken] = useState(false);
  if (broken) return placeholder;
  if (!video) return <img className="media-preview" src={url} alt={name} onError={() => setBroken(true)} />;
  return (
    <div className="video-poster">
      <video className="media-preview" src={url} muted preload="metadata" aria-label={name} onError={() => setBroken(true)}>
        <track kind="captions" />
      </video>
      <PlayBadge size="md" className="video-play" />
    </div>
  );
}

type AssetPreviewState = {
  url: string;
  loading: boolean;
  error: string;
  retry: () => void;
};

/** Acquire a cached image or audio blob URL from `MediaPreviewCache` (never used for streaming video). */
export function useAssetPreview(connection: Connection, asset: MediaAsset | undefined, enabled = true): AssetPreviewState {
  const cache = connection.incomingMedia.previews;
  const readyAsset = enabled && asset && cachedVariant(asset) ? asset : undefined;
  const identity = readyAsset ? mediaPreviewIdentity(readyAsset) : "";
  const [retryNonce, setRetryNonce] = useState(0);
  const loadKey = identity ? `${identity}#${retryNonce}` : "";
  const assetRef = useRef(readyAsset);
  assetRef.current = readyAsset;
  const peeked = readyAsset ? cache.peek(readyAsset) : undefined;
  const [state, setState] = useState<{ key: string; url: string; loading: boolean; error: string }>(() => ({
    key: loadKey,
    url: peeked?.url ?? "",
    loading: Boolean(readyAsset && !peeked),
    error: "",
  }));

  useEffect(() => {
    const update = (next: { key: string; url: string; loading: boolean; error: string }) =>
      setState((prev) => (prev.key === next.key && prev.url === next.url && prev.loading === next.loading && prev.error === next.error ? prev : next));
    const target = loadKey ? assetRef.current : undefined;
    if (!target) {
      update({ key: "", url: "", loading: false, error: "" });
      return;
    }
    const current = cache.peek(target);
    if (current) {
      update({ key: loadKey, url: current.url, loading: false, error: "" });
    } else {
      update({ key: loadKey, url: "", loading: true, error: "" });
    }
    let active = true;
    const lease = cache.acquire(target);
    void lease.ready
      .then((content) => {
        if (!active) return;
        update({ key: loadKey, url: content.url, loading: false, error: "" });
      })
      .catch((err) => {
        if (!active) return;
        if (err instanceof DOMException && err.name === "AbortError") return;
        update({ key: loadKey, url: "", loading: false, error: readableError(err) });
      });
    return () => {
      active = false;
      lease.release();
    };
  }, [cache, loadKey]);

  const retry = useCallback(() => {
    setRetryNonce((current) => current + 1);
  }, []);

  const matched = state.key === loadKey;
  const resolvedUrl = readyAsset ? (matched ? state.url : "") || peeked?.url || "" : "";
  const resolvedError = readyAsset && matched ? state.error : "";
  const resolvedLoading = Boolean(readyAsset && !resolvedUrl && !resolvedError && (!matched || state.loading));

  return {
    url: resolvedUrl,
    loading: resolvedLoading,
    error: resolvedError,
    retry,
  };
}

function ChatPhotoContent({
  model,
  connection,
  viewer,
  previewOnly,
  local,
  open,
}: {
  model: IncomingMedia;
  connection: Connection;
  viewer: boolean;
  previewOnly: boolean;
  local?: string;
  open?: () => void;
}) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const thumbAsset = state.assets.find((item) => item.variant === "thumbnail");
  const standardAsset = standardImage(state.assets);
  const originalAsset = viewer ? cachedOriginal(state.assets) : undefined;

  const targetAsset = originalAsset ?? (standardAsset && cachedVariant(standardAsset) ? standardAsset : undefined);
  const previewAsset = originalAsset
    ? standardAsset && cachedVariant(standardAsset)
      ? standardAsset
      : thumbAsset && cachedVariant(thumbAsset)
        ? thumbAsset
        : undefined
    : thumbAsset && cachedVariant(thumbAsset)
      ? thumbAsset
      : undefined;

  const targetPreview = useAssetPreview(connection, targetAsset, Boolean(targetAsset));
  const previewPreview = useAssetPreview(connection, previewAsset, Boolean(previewAsset));

  const standardWorking = Boolean(standardAsset && model.working(standardAsset));
  const thumbWorking = Boolean(thumbAsset && model.working(thumbAsset));
  const anyWorking = standardWorking || thumbWorking;
  const fallbackAsset = imagePreview(state.assets);
  const retryAsset = standardAsset && canRetrieve(standardAsset) ? standardAsset : thumbAsset && canRetrieve(thumbAsset) ? thumbAsset : undefined;

  const hasVisual = Boolean(targetPreview.url || previewPreview.url || local);
  const effectivePreview = previewPreview.url || local || "";
  const loading =
    !state.loaded ||
    anyWorking ||
    targetPreview.loading ||
    (!targetPreview.url && previewPreview.loading) ||
    (!hasVisual && Boolean(fallbackAsset && fallbackAsset.state === "pending" && canAutoRetrieve(fallbackAsset)));

  const handleRetry = () => {
    if (targetPreview.error) {
      targetPreview.retry();
    } else if (previewPreview.error) {
      previewPreview.retry();
    } else if (retryAsset) {
      void model.retrieve(retryAsset);
    } else {
      void model.load(true);
    }
  };

  if (!hasVisual && !loading && !targetPreview.error && !previewPreview.error && !previewOnly && retryAsset?.state === "pending") {
    return (
      <div className="media-placeholder" role="status" aria-label={t("media.imageUnavailable")}>
        <Icon name="image-off" />
        <button type="button" onClick={() => void model.retrieve(retryAsset)}>
          {t("media.load")}
        </button>
      </div>
    );
  }

  const error = targetPreview.error || (!hasVisual ? previewPreview.error || (!loading && state.loaded ? t("media.imageUnavailable") : "") : "");
  const canOfferRetry = Boolean(targetPreview.error || previewPreview.error || (!previewOnly && retryAsset));
  const shownVariant = targetPreview.url ? targetAsset?.variant : previewPreview.url ? previewAsset?.variant : undefined;
  const alt = targetAsset?.filename || previewAsset?.filename || fallbackAsset?.filename || t("media.sharedImage");

  const imageNode = (
    <ProgressiveImage
      src={targetPreview.url}
      previewSrc={effectivePreview}
      blurPreview={Boolean(previewPreview.url)}
      loading={loading}
      upgrading={Boolean(previewPreview.url && !targetPreview.url && standardWorking)}
      error={error}
      retryable={canOfferRetry}
      onRetry={canOfferRetry ? handleRetry : undefined}
      compact={previewOnly}
      dark={viewer}
      intrinsic={!previewOnly && !viewer}
      fit={previewOnly ? "cover" : "contain"}
      alt={alt}
      loadingLabel={t("media.loadingImage")}
      imgClassName="media-preview"
      dataMediaVariant={shownVariant}
    />
  );

  if (open && hasVisual) {
    return (
      <button type="button" className="photo-open" onClick={open} aria-label={t("media.openPhoto")}>
        {imageNode}
      </button>
    );
  }
  return imageNode;
}

export function MediaCard({
  message,
  connection,
  previewOnly = false,
  viewer = false,
}: {
  message: NativeMessage;
  connection: Connection;
  previewOnly?: boolean;
  viewer?: boolean;
}) {
  const { element, visible } = useVisible<HTMLDivElement>();
  const opening = useSyncExternalStore(connection.session.subscribe, connection.session.snapshot).opening;
  const model = connection.incomingMedia.get(message.accountId, message.id);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const gallery = useMediaViewer();
  const image = message.type === WECHAT_MESSAGE_TYPE.IMAGE;
  const video = isVideoMessage(message);
  const sticker =
    message.type === WECHAT_MESSAGE_TYPE.STICKER || (message.type === WECHAT_MESSAGE_TYPE.APP && message.appMessageType === WECHAT_APP_SUBTYPE.STICKER);
  const voice = message.type === WECHAT_MESSAGE_TYPE.VOICE;
  const visual = image || sticker || video;
  const standard = standardImage(state.assets);
  const original = viewer ? cachedOriginal(state.assets) : undefined;
  const stickerOriginal = sticker ? state.assets.find((item) => item.variant === "original") : undefined;
  const videoThumb = video ? state.assets.find((item) => item.variant === "thumbnail") : undefined;
  const asset = image
    ? viewer && (!standard || !cachedVariant(standard)) && original
      ? original
      : imagePreview(state.assets)
    : sticker
      ? (cachedOriginal(state.assets) ?? state.assets.find((item) => item.variant === "thumbnail") ?? stickerOriginal)
      : video
        ? videoAsset(state.assets, viewer)
        : (state.assets.find((item) => item.variant === (voice ? "normal" : "standard")) ?? state.assets[0]);
  const working = !!asset && model.working(asset);

  const available = Boolean(asset && cachedVariant(asset));
  const streamableVideo = Boolean(video && viewer && asset && canStreamVideo(asset));

  useEffect(() => {
    if (visible || viewer) void model.load();
  }, [model, visible, viewer]);

  usePictureOnScreen(element, image && !viewer ? model : undefined);
  useEffect(() => (image && viewer ? model.show("open") : undefined), [model, image, viewer]);

  useEffect(() => {
    if ((visual || voice) && !opening && (visible || viewer) && asset && !streamableVideo && (!video || asset.variant !== "original")) {
      model.ensure(asset);
      if (image && standard && standard.id !== asset.id) model.ensure(standard);
      if (stickerOriginal && stickerOriginal.id !== asset.id) model.ensure(stickerOriginal);
    }
  }, [model, asset, standard, stickerOriginal, image, opening, visible, viewer, visual, voice, video, streamableVideo]);
  const outbox = connection.mediaOutbox(message.accountId);
  const file = useSyncExternalStore(outbox.subscribe, () => outbox.sentPreview(message.id));
  // A photo just sent from here shows the picked file until its own copy has loaded.
  const local = file && image && !viewer ? file : undefined;
  const videoPosterPreview = useAssetPreview(connection, videoThumb, Boolean(video && viewer && videoThumb && cachedVariant(videoThumb)));
  const videoThumbLoading =
    video &&
    !viewer &&
    (!state.loaded || Boolean(videoThumb && (model.working(videoThumb) || (videoThumb.state === "pending" && canAutoRetrieve(videoThumb)))));

  const voiceInline = voice && !previewOnly && !viewer;
  const mediaBody = image ? (
    <ChatPhotoContent
      model={model}
      connection={connection}
      viewer={viewer}
      previewOnly={previewOnly}
      local={local}
      open={!previewOnly && !viewer && gallery ? () => gallery.open(message) : undefined}
    />
  ) : video && !viewer ? (
    <VideoPoster
      asset={videoThumb && cachedVariant(videoThumb) ? videoThumb : undefined}
      loading={videoThumbLoading}
      connection={connection}
      compact={previewOnly}
      open={!previewOnly && gallery ? () => gallery.open(message) : undefined}
    />
  ) : (available || streamableVideo) && asset && (visual || voice) ? (
    <AssetContent
      key={video && viewer ? asset.id : `${asset.id}:${asset.sha256}`}
      asset={asset}
      upgrade={original?.id !== asset.id ? original : undefined}
      posterUrl={video && viewer ? videoPosterPreview.url : undefined}
      autoPlay={video && viewer}
      connection={connection}
      local={local}
    />
  ) : visual || voice ? (
    video && viewer ? (
      !state.loaded || working ? (
        <div className="streaming-video-wrap is-resolving is-fill-stage" role="status" aria-label={t("media.loadingVideo")}>
          {videoPosterPreview.url ? (
            <img className="streaming-video-poster" src={videoPosterPreview.url} alt="" />
          ) : (
            <MediaFrame loading dark ariaLabel={t("media.loadingVideo")} />
          )}
          <span className="media-frame-spinner-overlay" aria-hidden="true">
            <span className="media-frame-spinner-pill">
              <Spinner size="sm" tone="light" className="media-frame-spinner" />
            </span>
          </span>
        </div>
      ) : !previewOnly && asset && canRetrieve(asset) ? (
        <MediaFrame error={t("media.videoPlaybackFailed")} retryable onRetry={() => void model.retrieve(asset)} dark />
      ) : (
        <MediaFrame error={t("media.videoUnavailable")} retryable={false} dark />
      )
    ) : (
      <div
        className="media-placeholder"
        role="status"
        aria-label={
          !state.loaded || working
            ? voice
              ? t("media.loadingVoiceMessage")
              : video
                ? t("media.loadingVideo")
                : t("media.loadingImage")
            : voice
              ? t("media.voiceMessageUnavailable")
              : video
                ? t("media.videoUnavailable")
                : t("media.imageUnavailable")
        }
      >
        <Icon name={voice || video ? "play" : "image-off"} />
        {!state.loaded || working ? (
          <Spinner size="sm" />
        ) : !previewOnly && asset && canRetrieve(asset) ? (
          <button type="button" onClick={() => void model.retrieve(asset)}>
            {asset.state === "pending" ? t("media.load") : t("media.retry")}
          </button>
        ) : null}
      </div>
    )
  ) : null;

  return (
    <div
      ref={element}
      className={`bubble media-card${visual ? " visual-media" : ""}${video ? " video-card" : ""}${sticker ? " sticker-card" : ""}${voice ? " voice-card" : ""}${
        viewer ? " viewer-media" : ""
      }`}
    >
      {!visual && !voice && (
        <div className="attachment-file">
          <Icon name="file" />
          <strong>{asset?.filename || t("media.attachment")}</strong>
        </div>
      )}
      {voiceInline ? (
        <div className="voice-player-row">
          {mediaBody}
          <VoiceTranscriptButton message={message} connection={connection} />
        </div>
      ) : (
        mediaBody
      )}
      {!previewOnly && !voice && !image && !video && state.loaded && (
        <MediaDownload model={model} connection={connection} asset={downloadAsset(state.assets, asset)} />
      )}
      {voice && !available && state.loaded && asset && !working && canRetrieve(asset) && (
        <button type="button" onClick={() => void model.retrieve(asset)}>
          {t("media.retryVoiceMessage")}
        </button>
      )}
      {state.error && (
        <span className="media-error-indicator" role="status" title={state.error}>
          <Icon name="help" />
          <span className="sr-only">{state.error}</span>
        </span>
      )}
      {voiceInline && (
        <>
          <VoiceTranscriptPanel message={message} connection={connection} />
          <MessageTranslationPanel message={message} connection={connection} />
        </>
      )}
    </div>
  );
}

function VideoPoster({
  asset,
  loading = false,
  connection,
  compact = false,
  open,
}: {
  asset?: MediaAsset;
  loading?: boolean;
  connection: Connection;
  compact?: boolean;
  open?: () => void;
}) {
  const preview = useAssetPreview(connection, asset, Boolean(asset));
  const showLoading = (loading || preview.loading) && !preview.url;
  const content = (
    <>
      <ProgressiveImage
        src={preview.url}
        loading={showLoading}
        compact={compact}
        dark
        alt=""
        loadingLabel={t("media.loadingVideo")}
        imgClassName="media-preview"
      />
      {!showLoading && <PlayBadge size={compact ? "sm" : "md"} className="video-play" />}
    </>
  );
  return open ? (
    <button type="button" className="video-poster" aria-label={t("media.openVideo")} onClick={open}>
      {content}
    </button>
  ) : (
    <div className="video-poster">{content}</div>
  );
}

/**
 * WebKit (Safari and the macOS app's web view) lays out its native audio
 * controls in script. It enables the overflow (>>) button once the media has
 * loaded, but does not always lay the controls out again, and it skips layout
 * entirely while the page is hidden. The button's container then stays at
 * x = 0 and is drawn over the play button. Any size change makes WebKit lay the
 * controls out again, so after metadata loads, and whenever the page becomes
 * visible again, narrow the player by a pixel for a few frames. Video is left
 * alone: its height follows its width, so the nudge would reflow the message
 * list.
 */
function relayoutNativeControls(media: HTMLAudioElement | null) {
  if (!media) return;
  let frame = 0;
  const after = (frames: number, run: () => void) => {
    frame = requestAnimationFrame(() => (frames > 1 ? after(frames - 1, run) : run()));
  };
  const clear = () => {
    cancelAnimationFrame(frame);
    frame = 0;
    media.style.width = "";
    delete media.dataset.controlsRelayout;
  };
  const nudge = () => {
    clear();
    // A hidden page runs no frames; the visibility listener nudges later.
    if (document.hidden) return;
    media.dataset.controlsRelayout = "pending";
    after(2, () => {
      media.style.width = `${media.getBoundingClientRect().width - 1}px`;
      after(2, () => {
        media.style.width = "";
        delete media.dataset.controlsRelayout;
      });
    });
  };
  media.addEventListener("loadedmetadata", nudge);
  document.addEventListener("visibilitychange", nudge);
  return () => {
    media.removeEventListener("loadedmetadata", nudge);
    document.removeEventListener("visibilitychange", nudge);
    clear();
  };
}

export function AssetContent({
  asset,
  connection,
  open,
  upgrade,
  local,
  posterUrl,
  autoPlay = false,
}: {
  asset: MediaAsset;
  connection: Connection;
  open?: () => void;
  upgrade?: MediaAsset;
  local?: string;
  posterUrl?: string;
  autoPlay?: boolean;
}) {
  const type = asset.preview?.contentType ?? asset.contentType ?? "";
  const isImage = /^image\/(jpeg|png|gif|webp)$/.test(type);
  const isVideo = !isImage && ((asset.kind === "video" && asset.variant !== "thumbnail") || /^video\/(mp4|webm|quicktime)$/.test(type));
  const isAudio = /^audio\/(wav|mpeg|ogg)$/.test(type);

  const basePreview = useAssetPreview(connection, asset, isImage || isAudio);
  const upgradePreview = useAssetPreview(connection, upgrade, isImage && Boolean(upgrade && cachedVariant(upgrade)));

  if (isVideo) {
    return (
      <StreamingVideo
        connection={connection}
        accountId={asset.accountId}
        target={{
          kind: "asset",
          assetId: asset.id,
          representation: asset.preview ? "preview" : "original",
        }}
        poster={posterUrl || undefined}
        fillStage
        autoPlay={autoPlay}
        controls
        playsInline
        preload="metadata"
        videoClassName="media-preview"
      />
    );
  }

  if (isImage) {
    const hasUpgrade = Boolean(upgrade && cachedVariant(upgrade));
    const src = hasUpgrade ? upgradePreview.url : basePreview.url;
    const previewSrc = hasUpgrade ? basePreview.url || local : local;
    const imageNode = (
      <ProgressiveImage
        src={src}
        previewSrc={previewSrc}
        blurPreview={Boolean(hasUpgrade && basePreview.url)}
        loading={hasUpgrade ? basePreview.loading || upgradePreview.loading : basePreview.loading}
        error={hasUpgrade ? upgradePreview.error || (!basePreview.url ? basePreview.error : "") : basePreview.error}
        retryable
        onRetry={() => {
          if (hasUpgrade && upgradePreview.error) upgradePreview.retry();
          else basePreview.retry();
        }}
        intrinsic
        fit="contain"
        alt={asset.kind === "sticker" ? t("media.sticker") : asset.filename || t("media.sharedImage")}
        loadingLabel={t("media.loadingMedia")}
        imgClassName="media-preview"
        dataMediaVariant={hasUpgrade && upgradePreview.url ? upgrade?.variant : asset.variant}
      />
    );
    return open && (src || previewSrc) ? (
      <button type="button" className="photo-open" onClick={open} aria-label={t("media.openPhoto")}>
        {imageNode}
      </button>
    ) : (
      imageNode
    );
  }

  if (isAudio) {
    if (basePreview.error) {
      return (
        <div className="media-placeholder" role="status" aria-label={t("media.mediaUnavailable")} title={basePreview.error}>
          <Icon name="image-off" />
        </div>
      );
    }
    if (!basePreview.url) {
      return (
        <div className="media-placeholder" role="status" aria-label={t("media.loadingMedia")}>
          <Spinner size="sm" />
        </div>
      );
    }
    return (
      <audio ref={relayoutNativeControls} className="media-audio" src={basePreview.url} controls preload="metadata" aria-label={t("media.voiceMessage")} />
    );
  }

  return (
    <div className="media-placeholder" role="status" aria-label={t("media.previewUnavailable")}>
      <Icon name="image-off" />
    </div>
  );
}
