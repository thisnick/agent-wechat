import { desktop, saveDesktopFile } from "./desktop.ts";
import {
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  type MediaAsset,
  type MediaJob,
  type NativeMessage,
} from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { mediaPreviewIdentity } from "./media-preview-cache.ts";
import { readableError } from "./session.ts";
import { messageTime } from "./message-time.ts";
import { PendingMessage, type PendingStatus } from "./pending-send.tsx";
import { Button, Icon } from "./ui.tsx";
import type { MediaOutbox, PendingMedia } from "./media-outbox.ts";
import {
  standardImage,
  imagePreview,
  cachedVariant,
  canRetrieve,
  downloadAsset,
  cachedOriginal,
  isVideoMessage,
  videoAsset,
} from "./media-variants.ts";
import { useVisible } from "./visible.tsx";
import { useMediaViewer } from "./media-viewer-context.ts";
import type { IncomingMedia } from "./media-inbox.ts";

const ended = new Set([
  "available",
  "accepted",
  "failed",
  "cancelled",
  "needs_review",
  "partial",
  "expired",
  "unsupported",
]);
const size = (bytes: number) =>
  bytes < 1024 * 1024
    ? `${Math.ceil(bytes / 1024)} KB`
    : `${(bytes / 1024 / 1024).toFixed(1)} MB`;

export function PendingAttachments({
  connection,
  account,
  threadId,
  messages,
}: {
  connection: Connection;
  account: string;
  threadId: string | null;
  messages: NativeMessage[];
}) {
  const outbox = connection.mediaOutbox(account);
  const pending = useSyncExternalStore(outbox.subscribe, outbox.snapshot);
  const newest = messages.filter((message) => message.direction === "outgoing").at(-1)?.id;
  useEffect(() => {
    if (newest && threadId) outbox.refresh(threadId);
  }, [outbox, newest, threadId]);
  return (
    <>
      {pending
        .filter(
          (item) => item.threadId === threadId && !committed(item, messages),
        )
        .map((item) => (
          <PendingAttachment key={item.key} item={item} outbox={outbox} />
        ))}
    </>
  );
}
function PendingAttachment({ item, outbox }: { item: PendingMedia; outbox: MediaOutbox }) {
  const { job } = item;
  const notes = (job?.result as { chunks?: { state: string }[] } | null)?.chunks;
  const sent = Array.isArray(notes) ? notes.filter((note) => note.state === "accepted").length : 0;
  const failed =
    item.stage === "failed" || (!!job && ["failed", "expired", "unsupported"].includes(job.state));
  const accepted = job?.state === "accepted";
  // Anything else that has stopped leaves the outcome unknown, so nothing here sends again.
  const uncertain =
    !accepted &&
    (item.uncertain ||
      (!failed && !!item.error) ||
      job?.state === "needs_review" ||
      job?.state === "partial" ||
      (failed && sent > 0));
  const cancellable = item.stage === "uploading" || (!!job && !ended.has(job.state));
  const status: PendingStatus = uncertain
    ? { kind: "uncertain" }
    : failed
      ? { kind: "failed" }
      : accepted
        ? { kind: "sent", at: messageTime(job.createdAt) }
        : {
            kind: "sending",
            progress: job?.totalBytes
              ? Math.min(100, Math.round((job.completedBytes / job.totalBytes) * 100))
              : undefined,
            cancel: cancellable ? () => void outbox.cancel(item.key) : undefined,
            cancelling: job?.cancelRequested,
          };
  const check = t("media.checkConversationBeforeSendingAgain");
  const note = uncertain
    ? (
        <>
          {Array.isArray(notes) && notes.length > 1
            ? t("media.notesSentCheck", { sent, count: notes.length })
            : check}
          {item.error && <small className="send-explanation">{item.error}</small>}
        </>
      )
    : failed
      ? item.error || t("media.notSent")
      : accepted && item.unloaded
        ? t("media.acceptedLoadingMessage")
        : undefined;
  const dismiss = (
    <button onClick={() => outbox.dismiss(item.key)}>{t("media.dismiss")}</button>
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
              <button onClick={() => void outbox.check(item.key)}>
                {t("media.checkStatus")}
              </button>
            )}
            {dismiss}
          </>
        ) : failed ? (
          <>
            {job?.retryable && (
              <button onClick={() => void outbox.retry(item.key)}>{t("media.retry")}</button>
            )}
            {dismiss}
          </>
        ) : accepted && item.unloaded ? (
          dismiss
        ) : undefined
      }
    >
      <PendingContent item={item} file={outbox.preview(item.key)} />
    </PendingMessage>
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
          <small>{size(item.size)}</small>
        </span>
      </div>
    );
  const placeholder = (
    <div className="media-placeholder" role="img" aria-label={item.name}>
      <Icon name={item.kind === "image" ? "image" : "play"} />
    </div>
  );
  if (item.kind === "voice")
    return <div className="bubble media-card voice-card">{placeholder}</div>;
  return (
    <div className={`bubble media-card visual-media${item.kind === "video" ? " video-card" : ""}`}>
      {file ? (
        <LocalPreview url={file} video={item.kind === "video"} name={item.name} placeholder={placeholder} />
      ) : (
        placeholder
      )}
    </div>
  );
}
function LocalPreview({
  url,
  video,
  name,
  placeholder,
}: {
  url: string;
  video: boolean;
  name: string;
  placeholder: ReactNode;
}) {
  const [broken, setBroken] = useState(false);
  if (broken) return placeholder;
  if (!video)
    return <img className="media-preview" src={url} alt={name} onError={() => setBroken(true)} />;
  return (
    <div className="video-poster">
      <video
        className="media-preview"
        src={url}
        muted
        preload="metadata"
        aria-label={name}
        onError={() => setBroken(true)}
      />
      <span className="video-play">
        <Icon name="play" />
      </span>
    </div>
  );
}
function committed(item: PendingMedia, messages: NativeMessage[]): boolean {
  if (item.job?.state !== "accepted") return false;
  const ids = (item.job.result as { messageIds?: string[] })?.messageIds;
  return Array.isArray(ids) && ids.length > 0
    ? ids.every((id) => messages.some((message) => message.id === id))
    : !!item.job.serverMessageId &&
        messages.some(
          (message) => message.serverId === item.job!.serverMessageId,
        );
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
  const opening = useSyncExternalStore(
    connection.session.subscribe,
    connection.session.snapshot,
  ).opening;
  const model = connection.incomingMedia.get(message.accountId, message.id);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const gallery = useMediaViewer();
  const image = message.type === 3;
  const video = isVideoMessage(message);
  const sticker =
    message.type === 47 ||
    (message.type === 49 && message.appMessageType === 8);
  const voice = message.type === 34;
  const visual = image || sticker || video;
  const standard = standardImage(state.assets);
  const original = viewer ? cachedOriginal(state.assets) : undefined;
  const stickerOriginal = sticker
    ? state.assets.find((asset) => asset.variant === "original")
    : undefined;
  const asset = image
    ? viewer && (!standard || !cachedVariant(standard)) && original
      ? original
      : imagePreview(state.assets)
    : sticker
    ? cachedOriginal(state.assets) ??
      state.assets.find((asset) => asset.variant === "thumbnail") ??
      stickerOriginal
    : video
    ? videoAsset(state.assets, viewer)
    : state.assets.find(
        (asset) => asset.variant === (voice ? "normal" : "standard"),
      ) ?? state.assets[0];
  const working = !!asset && model.working(asset);
  useEffect(() => {
    if (visible || viewer) void model.load();
  }, [model, visible, viewer]);
  useEffect(() => {
    if (
      (visual || voice) &&
      !opening &&
      (visible || viewer) &&
      asset &&
      (!video || asset.variant !== "original")
    ) {
      model.ensure(asset);
      if (image && standard && standard.id !== asset.id) model.ensure(standard);
      if (stickerOriginal && stickerOriginal.id !== asset.id)
        model.ensure(stickerOriginal);
    }
  }, [
    model,
    asset,
    standard,
    stickerOriginal,
    image,
    opening,
    visible,
    viewer,
    visual,
    voice,
    video,
  ]);
  const available = asset && cachedVariant(asset);
  const outbox = connection.mediaOutbox(message.accountId);
  const file = useSyncExternalStore(outbox.subscribe, () => outbox.sentPreview(message.id));
  // A photo just sent from here shows the picked file until its own copy has loaded.
  const local = file && image && !viewer ? file : undefined;
  return (
    <div
      ref={element}
      className={`bubble media-card${visual ? " visual-media" : ""}${
        video ? " video-card" : ""
      }${sticker ? " sticker-card" : ""}${voice ? " voice-card" : ""}${
        viewer ? " viewer-media" : ""
      }`}
    >
      {!visual && !voice && (
        <div className="attachment-file">
          <Icon name="file" />
          <strong>{asset?.filename || t("media.attachment")}</strong>
        </div>
      )}
      {video && !viewer ? (
        <VideoPoster
          asset={available ? asset : undefined}
          connection={connection}
          open={
            !previewOnly && gallery ? () => gallery.open(message) : undefined
          }
        />
      ) : available && (visual || voice) ? (
        <AssetContent
          key={`${asset.id}:${asset.sha256}`}
          asset={asset}
          upgrade={original?.id !== asset.id ? original : undefined}
          connection={connection}
          local={local}
          open={
            image && !previewOnly && !viewer && gallery
              ? () => gallery.open(message)
              : undefined
          }
        />
      ) : local ? (
        <LocalPreview
          url={local}
          video={false}
          name={t("media.sharedImage")}
          placeholder={
            <div className="media-placeholder" role="status" aria-label={t("media.loadingImage")}>
              <span className="media-spinner" />
            </div>
          }
        />
      ) : visual || voice ? (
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
            <span className="media-spinner" />
          ) : !previewOnly && asset && canRetrieve(asset) ? (
            <button onClick={() => void model.retrieve(asset)}>
              {asset.state === "pending"
                ? t("media.load")
                : t("media.retry")}
            </button>
          ) : null}
        </div>
      ) : null}
      {!previewOnly && !voice && !image && !video && state.loaded && (
        <MediaDownload
          model={model}
          connection={connection}
          asset={downloadAsset(state.assets, asset)}
        />
      )}
      {voice &&
        !available &&
        state.loaded &&
        asset &&
        !working &&
        canRetrieve(asset) && (
          <button onClick={() => void model.retrieve(asset)}>
            {t("media.retryVoiceMessage")}
          </button>
        )}
      {state.error && (
        <span
          className="media-error-indicator"
          role="status"
          title={state.error}
        >
          <Icon name="help" />
          <span className="sr-only">{state.error}</span>
        </span>
      )}
    </div>
  );
}

function VideoPoster({
  asset,
  connection,
  open,
}: {
  asset?: MediaAsset;
  connection: Connection;
  open?: () => void;
}) {
  const content = (
    <>
      {asset && <AssetContent asset={asset} connection={connection} />}
      <span className="video-play">
        <Icon name="play" />
      </span>
    </>
  );
  return open ? (
    <button
      className="video-poster"
      aria-label={t("media.openVideo")}
      onClick={open}
    >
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
    frame = requestAnimationFrame(() =>
      frames > 1 ? after(frames - 1, run) : run(),
    );
  };
  const nudge = () => {
    // A hidden page runs no frames; the visibility listener nudges later.
    if (document.hidden) return;
    cancelAnimationFrame(frame);
    media.style.width = "";
    after(2, () => {
      media.style.width = `${media.getBoundingClientRect().width - 1}px`;
      after(2, () => {
        media.style.width = "";
      });
    });
  };
  media.addEventListener("loadedmetadata", nudge);
  document.addEventListener("visibilitychange", nudge);
  return () => {
    media.removeEventListener("loadedmetadata", nudge);
    document.removeEventListener("visibilitychange", nudge);
    cancelAnimationFrame(frame);
    media.style.width = "";
  };
}

export function AssetContent({
  asset,
  connection,
  open,
  upgrade,
  local,
}: {
  asset: MediaAsset;
  connection: Connection;
  open?: () => void;
  upgrade?: MediaAsset;
  local?: string;
}) {
  const cache = connection.incomingMedia.previews;
  const cached = cache.peek(asset);
  const [url, setUrl] = useState(cached?.url ?? "");
  const [error, setError] = useState("");
  const [baseReady, setBaseReady] = useState(!!cached);
  const [shownVariant, setShownVariant] = useState(asset.variant);
  const baseUrl = useRef(cached?.url ?? "");
  const type = asset.preview?.contentType ?? asset.contentType ?? "";
  const identity = mediaPreviewIdentity(asset);
  const upgradeIdentity = upgrade ? mediaPreviewIdentity(upgrade) : "";
  const inline =
    /^image\/(jpeg|png|gif|webp)$/.test(type) ||
    /^video\/mp4$/.test(type) ||
    /^audio\/(wav|mpeg|ogg)$/.test(type);
  useEffect(() => {
    if (!inline) return;
    let active = true;
    const lease = cache.acquire(asset);
    void lease.ready
      .then(async (content) => {
        if (!active) return;
        // Replace the placeholder only once the image has its size. An image
        // shown before then is briefly empty, which shortens the conversation
        // and can leave it scrolled away from the newest message.
        if (type.startsWith("image/")) {
          const decoded = new Image();
          decoded.src = content.url;
          // An image that can't be decoded is shown as before.
          await decoded.decode().catch(() => {});
          if (!active) return;
        }
        baseUrl.current = content.url;
        setUrl(content.url);
        setBaseReady(true);
        setError("");
      })
      .catch((error) => {
        if (active) setError(readableError(error));
      });
    return () => {
      active = false;
      lease.release();
    };
  }, [cache, identity, inline]);
  useEffect(() => {
    if (!baseReady || !upgrade || !cachedVariant(upgrade)) return;
    let active = true;
    const lease = cache.acquire(upgrade);
    void lease.ready
      .then(async (content) => {
        if (!active) return;
        const decoded = new Image();
        decoded.src = content.url;
        await decoded.decode();
        if (!active) return;
        setUrl(content.url);
        setShownVariant(upgrade.variant);
      })
      .catch(() => {
        /* A failed original preview keeps the visible standard image. */
      });
    return () => {
      active = false;
      lease.release();
      setUrl(baseUrl.current);
      setShownVariant(asset.variant);
    };
  }, [cache, baseReady, upgradeIdentity]);
  const loading = (
    <div
      className="media-placeholder"
      role="status"
      aria-label={t("media.loadingMedia")}
    >
      <span className="media-spinner" />
    </div>
  );
  const image = (
    <img
      className="media-preview"
      src={url}
      data-media-variant={shownVariant}
      alt={
        asset.kind === "sticker"
          ? t("media.sticker")
          : asset.filename || t("media.sharedImage")
      }
    />
  );
  return (
    <>
      {!inline && (
        <div
          className="media-placeholder"
          role="status"
          aria-label={t("media.previewUnavailable")}
        >
          <Icon name="image-off" />
        </div>
      )}
      {inline && !url && !error && (local ? (
        <LocalPreview
          url={local}
          video={false}
          name={t("media.sharedImage")}
          placeholder={loading}
        />
      ) : (
        loading
      ))}
      {url &&
        (type.startsWith("image/") ? (
          open ? (
            <button
              className="photo-open"
              onClick={open}
              aria-label={t("media.openPhoto")}
            >
              {image}
            </button>
          ) : (
            image
          )
        ) : type.startsWith("video/") ? (
          <video
            className="media-preview"
            src={url}
            controls
            preload="metadata"
          />
        ) : (
          <audio
            ref={relayoutNativeControls}
            className="media-audio"
            src={url}
            controls
            preload="metadata"
            aria-label={t("media.voiceMessage")}
          />
        ))}
      {error && (
        <div
          className="media-placeholder"
          role="status"
          aria-label={t("media.mediaUnavailable")}
          title={error}
        >
          <Icon name="image-off" />
        </div>
      )}
    </>
  );
}

export function MediaDownload({
  asset,
  model,
  connection,
}: {
  asset?: MediaAsset;
  model: IncomingMedia;
  connection: Connection;
}) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  if (!asset) return null;
  const standard = state.assets.find(
    (item) =>
      item.kind === asset.kind &&
      item.variant === (asset.kind === "video" ? "normal" : "standard") &&
      (cachedVariant(item) || canRetrieve(item)),
  );
  const fallback =
    asset.variant === "original" && !cachedVariant(asset)
      ? standard
      : undefined;
  return (
    <>
      {fallback && (
        <MediaDownloadAction
          key={fallback.id}
          asset={fallback}
          model={model}
          connection={connection}
        />
      )}
      {(!fallback || canRetrieve(asset) || model.working(asset)) && (
        <MediaDownloadAction
          key={asset.id}
          asset={asset}
          model={model}
          connection={connection}
        />
      )}
    </>
  );
}

function MediaDownloadAction({
  asset,
  model,
  connection,
}: {
  asset: MediaAsset;
  model: IncomingMedia;
  connection: Connection;
}) {
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const id = useId();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const ready = cachedVariant(asset);
  const working = model.working(asset);
  const job = state.jobs[asset.id];
  const original = asset.variant === "original";
  const downloadBytes =
    (ready && !original && asset.kind === "image"
      ? asset.preview?.byteLength
      : null) ??
    asset.byteLength ??
    asset.advertisedByteLength ??
    job?.totalBytes;
  const quality = original
    ? "original"
    : asset.kind === "image" || asset.kind === "video"
      ? "standard"
      : "";
  const label = saving
    ? t("media.saving")
    : working
      ? original
        ? t("media.gettingOriginal")
        : t("media.downloading")
      : ready
        ? t("media.download")
        : original && canRetrieve(asset)
          ? t("media.getOriginal")
          : canRetrieve(asset)
            ? t("media.download")
            : original
              ? t("media.originalUnavailable")
              : t("media.downloadUnavailable");
  const progress = job?.totalBytes
    ? Math.min(100, Math.round((job.completedBytes / job.totalBytes) * 100))
    : undefined;
  async function save() {
    if (!asset || saving || working) return;
    if (!ready) {
      void model.retrieve(asset);
      return;
    }
    setSaving(true);
    setError("");
    try {
      // Original downloads keep source bytes even when the viewer uses a preview.
      const representation =
        !original && asset.preview && asset.kind === "image"
          ? "preview"
          : "original";
      const content = await connection.session.client.mediaContent(
        asset.accountId,
        asset.id,
        { representation },
      );
      const blob = new Blob([new Uint8Array(content.bytes).buffer], { type: content.contentType });
      const filename = (representation === "preview" ? asset.preview?.filename : asset.filename) || "attachment";
      if (desktop) await saveDesktopFile(blob, filename);
      else {
        const href = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = href;
        link.download = filename;
        link.click();
        setTimeout(() => URL.revokeObjectURL(href), 30000);
      }
    } catch (error) {
      setError(readableError(error));
    } finally {
      setSaving(false);
    }
  }
  return (
    <div className="media-download">
      <button
        className="media-download-button"
        aria-describedby={id}
        disabled={saving || working || (!ready && !canRetrieve(asset))}
        onClick={() => void save()}
      >
        {working ? (
          <span className="media-spinner" aria-hidden="true" />
        ) : (
          <Icon name={original && !ready ? "cloud-download" : "download"} />
        )}
        <span>{label}</span>
      </button>
      <span className="download-disclosure" id={id} role="tooltip">
        {quality
          ? quality === "original"
            ? t("media.original")
            : t("media.compressed")
          : asset.filename || t("media.file2")}
        {downloadBytes
          ? ` · ${size(downloadBytes)}`
          : t("media.sizeUnknown")}
        {quality === "standard" &&
        !state.assets.some((item) => item.variant === "original")
          ? t("media.originalUnavailable2")
          : ""}
        {!ready && canRetrieve(asset)
          ? original
            ? t("media.makeOriginalAvailableDownload")
            : t("media.makeAvailableDownload")
          : ""}
      </span>
      {working && (
        <>
          <progress
            aria-label={
              original
                ? t("media.originalDownloadProgress")
                : t("media.downloadProgress")
            }
            value={progress}
            max={100}
          />
          {progress !== undefined && (
            <span className="download-percent">{progress}%</span>
          )}
          <button
            className="media-transfer-cancel"
            aria-label={
              original
                ? t("media.cancelOriginalDownload")
                : t("media.cancelDownload")
            }
            disabled={!job || job.cancelRequested}
            onClick={() => {
              void model
                .cancel(asset)
                .catch((error) => setError(readableError(error)));
            }}
          >
            {job?.cancelRequested
              ? t("media.cancelling")
              : t("media.cancel")}
          </button>
        </>
      )}
      {error && (
        <small className="attachment-error" role="alert">
          {error}
        </small>
      )}
    </div>
  );
}
