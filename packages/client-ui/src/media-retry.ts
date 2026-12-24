import type { ImageSendQuality, MediaBatchItem, MediaKind, VideoSendQuality } from "@agent-wechat/shared";
import { t } from "./i18n.ts";
import type { PendingMedia } from "./media-outbox.ts";

function itemQualityFields(kind: MediaKind, videoQuality?: VideoSendQuality, imageQuality?: ImageSendQuality) {
  if (kind === "video") return { videoQuality: videoQuality ?? ("normal" as const) };
  if (kind === "image" && imageQuality === "original") return { imageQuality: "original" as const };
  return {};
}

export function hasUploadedSources(item: PendingMedia): boolean {
  if (!item.sourceId) return false;
  if (item.batch) {
    const minItems = item.batch.asSet ? 3 : 2;
    return item.batch.items.length >= minItems && item.batch.items.every((entry) => Boolean(entry.sourceId));
  }
  return true;
}

/** True when a media or batch send can be resubmitted with its original key and uploaded source IDs. */
export function canRetryMediaSubmission(item: PendingMedia): boolean {
  return item.stage === "failed" && !item.uncertain && !item.job && Boolean(item.retrySubmission) && hasUploadedSources(item);
}

export function buildSingleMediaRequest(item: PendingMedia) {
  if (!item.sourceId) return null;
  return {
    threadId: item.threadId,
    kind: item.kind,
    sourceId: item.sourceId,
    standardSourceId: null,
    thumbnailSourceId: null,
    playSeconds: null,
    durationMs: null,
    ...itemQualityFields(item.kind, item.videoQuality, item.imageQuality),
    ...(item.quote ? { quote: item.quote } : {}),
  };
}

export function buildBatchMediaRequest(item: PendingMedia) {
  const batch = item.batch;
  if (!batch) return null;
  const items: MediaBatchItem[] = [];
  for (const entry of batch.items) {
    if (!entry.sourceId) return null;
    items.push({
      kind: entry.kind,
      sourceId: entry.sourceId,
      ...itemQualityFields(entry.kind, item.videoQuality, item.imageQuality),
    });
  }
  return {
    threadId: item.threadId,
    asSet: batch.asSet,
    ...(item.quote ? { quote: item.quote } : {}),
    items,
  };
}

export function uploadGoneError(item: PendingMedia): string {
  return item.batch ? t("mediaOutbox.batchUploadsExpiredAttachAgain") : t("mediaOutbox.uploadExpiredAttachAgain");
}

export function clearedUploadPatch(item: PendingMedia): Partial<PendingMedia> {
  return {
    sourceId: undefined,
    ...(item.batch
      ? {
          batch: {
            ...item.batch,
            items: item.batch.items.map((entry) => ({ ...entry, sourceId: undefined })),
          },
        }
      : {}),
  };
}
