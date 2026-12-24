import { WECHAT_MESSAGE_TYPE, type MediaBatchItemState, type NativeMessage } from "@agent-wechat/shared";
import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { collageLayout, MAX_COLLAGE_TILES } from "./media-groups.ts";
import { canRetryMediaSubmission, parseMediaBatchResult, type MediaOutbox, type PendingBatchItem, type PendingMedia } from "./media-outbox.ts";
import { cachedVariant, imagePreview, videoAsset } from "./media-variants.ts";
import { useAssetPreview } from "./media.tsx";
import { messageTime } from "./message-time.ts";
import { PendingMessage, type PendingStatus } from "./pending-send.tsx";
import { PlayBadge } from "./primitives/play-badge.tsx";
import { Spinner } from "./primitives/spinner.tsx";
import { PendingQuote } from "./quoted-reply.tsx";
import { Icon } from "./ui.tsx";
import "./media-collage.css";

const ended = new Set(["available", "accepted", "failed", "cancelled", "needs_review", "partial", "expired", "unsupported"]);

type TileOverlayKind = "none" | "sending" | "failed" | "uncertain";

function resolveTileOverlay({
  item,
  index,
  outcomeState,
  failed,
  uncertain,
}: {
  item: PendingMedia;
  index: number;
  outcomeState?: MediaBatchItemState;
  failed: boolean;
  uncertain: boolean;
}): TileOverlayKind {
  if (item.stage === "uploading") {
    return index < (item.batch?.uploadedCount ?? 0) ? "none" : "sending";
  }
  if (outcomeState) {
    if (outcomeState === "accepted") return "none";
    if (outcomeState === "pending" || outcomeState === "sending") return "sending";
    if (outcomeState === "needs_review") return "uncertain";
    return "failed";
  }
  if (item.stage === "submitting" || item.job?.state === "queued" || item.job?.state === "running") {
    return "sending";
  }
  if (uncertain) return "uncertain";
  if (failed) return "failed";
  return "none";
}

/** Outbox collage for a `send_batch` media set, showing per-tile upload/send/failure status. */
export function PendingBatchAttachment({
  item,
  outbox,
  connection,
  messages,
}: {
  item: PendingMedia;
  outbox: MediaOutbox;
  connection: Connection;
  messages: readonly NativeMessage[];
}) {
  const batch = item.batch;
  if (!batch) return null;
  const { job } = item;
  const batchResult = parseMediaBatchResult(job);
  const total = batch.items.length;
  const acceptedCount = batchResult ? batchResult.items.filter((entry) => entry.state === "accepted").length : 0;
  const failedCount = batchResult ? batchResult.items.filter((entry) => entry.state === "failed" || entry.state === "cancelled").length : 0;
  const settledCount = batchResult
    ? batchResult.items.filter(
        (entry) => entry.state === "accepted" || entry.state === "failed" || entry.state === "cancelled" || entry.state === "needs_review",
      ).length
    : 0;

  const partial = job?.state === "partial";
  const failed = item.stage === "failed" || (!!job && ["failed", "expired", "unsupported"].includes(job.state));
  const accepted = job?.state === "accepted";
  const uncertain = !accepted && !partial && (item.uncertain || (!failed && !!item.error) || job?.state === "needs_review");
  const cancellable = item.stage === "uploading" || (!!job && !ended.has(job.state));

  const progress =
    item.stage === "uploading"
      ? Math.min(100, Math.round((batch.uploadedCount / Math.max(total, 1)) * 100))
      : job?.totalBytes
        ? Math.min(100, Math.round((job.completedBytes / job.totalBytes) * 100))
        : batchResult && total > 0
          ? Math.min(100, Math.round((acceptedCount / total) * 100))
          : undefined;

  const status: PendingStatus = uncertain
    ? { kind: "uncertain" }
    : partial || failed
      ? { kind: "failed" }
      : accepted
        ? { kind: "sent", at: messageTime(job.createdAt) }
        : {
            kind: "sending",
            progress,
            cancel: cancellable ? () => void outbox.cancel(item.key) : undefined,
            cancelling: job?.cancelRequested,
          };

  const note = uncertain ? (
    <>
      {t("media.checkConversationBeforeSendingAgain")}
      {item.error && <small className="send-explanation">{item.error}</small>}
    </>
  ) : partial ? (
    <>
      {t("media.batchPartialSummary", { sent: acceptedCount, failed: failedCount })}
      {item.error && <small className="send-explanation">{item.error}</small>}
    </>
  ) : failed ? (
    item.error || t("media.notSent")
  ) : accepted && item.unloaded ? (
    t("media.acceptedLoadingMessage")
  ) : item.stage === "uploading" ? (
    t("media.batchUploadingProgress", { done: Math.min(batch.uploadedCount + 1, total), total })
  ) : item.stage === "submitting" || job?.state === "queued" || job?.state === "running" ? (
    t("media.batchSendingProgress", { done: Math.min(settledCount + 1, total), total })
  ) : undefined;

  const dismiss = (
    <button type="button" onClick={() => outbox.dismiss(item.key)}>
      {t("media.dismiss")}
    </button>
  );

  const previews = outbox.batchPreviews(item.key);
  const visibleItems = batch.items.slice(0, MAX_COLLAGE_TILES);
  const extraCount = Math.max(0, total - visibleItems.length);
  const layout = collageLayout(visibleItems.length);

  const collage = (
    <section className="media-collage" aria-label={t("mediaCollage.mediaSetCount", { count: total })}>
      <div className={`media-collage-grid layout-${layout}`}>
        {visibleItems.map((entry, index) => {
          const outcome = batchResult?.items.find((candidate) => candidate.index === index);
          const overlay = resolveTileOverlay({
            item,
            index,
            outcomeState: outcome?.state,
            failed,
            uncertain,
          });
          const acceptedMessage = outcome?.messageId ? messages.find((msg) => msg.id === outcome.messageId) : undefined;
          const isOverflowTile = index === MAX_COLLAGE_TILES - 1 && extraCount > 0;
          return (
            <PendingBatchTile
              key={entry.id ?? entry.sourceId ?? `${entry.name}:${entry.size}:${entry.kind}`}
              entry={entry}
              previewUrl={previews[index]}
              acceptedMessage={acceptedMessage}
              connection={connection}
              overlay={overlay}
              extraCount={isOverflowTile ? extraCount : 0}
            />
          );
        })}
      </div>
    </section>
  );

  return (
    <PendingMessage
      status={status}
      note={note}
      data-media-state={job?.state ?? item.stage}
      data-media-batch="true"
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
        ) : partial ? (
          <>
            {job?.retryable && (
              <button type="button" onClick={() => void outbox.retry(item.key)}>
                {t("media.retryUnsent")}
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
      {item.quote ? (
        <div className="media-reply">
          <PendingQuote preview={item.quotePreview} />
          {collage}
        </div>
      ) : (
        collage
      )}
    </PendingMessage>
  );
}

function PendingBatchTile({
  entry,
  previewUrl,
  acceptedMessage,
  connection,
  overlay,
  extraCount,
}: {
  entry: PendingBatchItem;
  previewUrl?: string;
  acceptedMessage?: NativeMessage;
  connection: Connection;
  overlay: TileOverlayKind;
  extraCount: number;
}) {
  const [broken, setBroken] = useState(false);
  const placeholder = (
    <div className="media-collage-tile-placeholder" role="img" aria-label={entry.name}>
      <Icon name={entry.kind === "video" ? "play" : "image"} />
    </div>
  );
  return (
    <div className="media-collage-tile is-static">
      {previewUrl && !broken ? (
        entry.kind === "video" ? (
          <>
            <video className="media-collage-local-preview" src={previewUrl} muted preload="metadata" aria-label={entry.name} onError={() => setBroken(true)}>
              <track kind="captions" />
            </video>
            {overlay === "none" && extraCount === 0 && <PlayBadge size="sm" className="video-play" />}
          </>
        ) : (
          <img className="media-collage-local-preview" src={previewUrl} alt={entry.name} onError={() => setBroken(true)} />
        )
      ) : acceptedMessage ? (
        <AcceptedBatchTileThumb message={acceptedMessage} connection={connection} fallback={placeholder} showPlay={overlay === "none" && extraCount === 0} />
      ) : (
        placeholder
      )}
      {extraCount > 0 ? (
        <span className="media-collage-more" aria-hidden="true">
          +{extraCount}
        </span>
      ) : overlay === "sending" ? (
        <span className="media-collage-tile-status" aria-hidden="true">
          <Spinner size="sm" tone="light" />
        </span>
      ) : overlay === "failed" ? (
        <span className="media-collage-tile-status">
          <span className="media-collage-status-pill">{t("media.batchTileFailed")}</span>
        </span>
      ) : overlay === "uncertain" ? (
        <span className="media-collage-tile-status">
          <span className="media-collage-status-pill is-uncertain">{t("media.batchTileUncertain")}</span>
        </span>
      ) : null}
    </div>
  );
}

function AcceptedBatchTileThumb({
  message,
  connection,
  fallback,
  showPlay,
}: {
  message: NativeMessage;
  connection: Connection;
  fallback: ReactNode;
  showPlay: boolean;
}) {
  const model = connection.incomingMedia.get(message.accountId, message.id);
  const state = useSyncExternalStore(model.subscribe, model.snapshot);
  const isVideo = message.type === WECHAT_MESSAGE_TYPE.VIDEO;
  const asset = isVideo ? videoAsset(state.assets, false) : imagePreview(state.assets);
  const ready = asset && cachedVariant(asset) ? asset : undefined;
  const preview = useAssetPreview(connection, ready, Boolean(ready));

  useEffect(() => {
    void model.load();
  }, [model]);

  if (!preview.url) return <>{fallback}</>;
  return (
    <>
      <img className="media-collage-local-preview" src={preview.url} alt="" />
      {isVideo && showPlay && <PlayBadge size="sm" className="video-play" />}
    </>
  );
}
