import {
  NativeApiError,
  isDownloadableMessage,
  type DownloadBundleReason,
  type DownloadFallbackReason,
  type DownloadItemKind,
  type DownloadItemReason,
  type DownloadItemState,
  type DownloadOriginalUpgrade,
  type DownloadVariant,
  type MessageDownload,
  type MessageDownloadSummary,
  type NativeMessage,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import { canForwardMessage } from "./forward-helpers.ts";
import { t } from "./i18n.ts";
import { canRecall } from "./message-recall.ts";
import { readableError } from "./session.ts";

export const MAX_SELECTED_MESSAGES = 100;

/** Whether a message can be selected in multi-select mode given active account capabilities. */
export function canSelectMessage(
  message: Pick<NativeMessage, "type" | "appMessageType" | "recall" | "summary"> & Partial<Pick<NativeMessage, "direction" | "serverId">>,
  capabilities: { forwardEnabled: boolean; downloadEnabled: boolean; recallEnabled?: boolean },
): boolean {
  if (capabilities.downloadEnabled && isDownloadableMessage(message)) {
    return true;
  }
  if (capabilities.forwardEnabled && canForwardMessage(message)) {
    return true;
  }
  if (capabilities.recallEnabled && message.direction !== undefined && canRecall(message as NativeMessage)) {
    return true;
  }
  return false;
}

/** Whether a stored message can be downloaded (single or batch). */
export function canDownloadMessage(message: Pick<NativeMessage, "type" | "recall">): boolean {
  return isDownloadableMessage(message);
}

/** Formats a byte count into a concise human-readable string. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  return `${value >= 100 ? value.toFixed(0) : value >= 10 ? value.toFixed(1) : value.toFixed(2)} ${units[index]}`;
}

/** Formats the estimated total download size, explicitly showing "Unknown" when metadata is missing. */
export function formatDownloadSizeEstimate(summary: MessageDownloadSummary): string {
  const knownBytes = summary.cachedBytes + summary.fetchBytes;
  if (summary.unknownSizeCount > 0) {
    if (knownBytes === 0) {
      return t("download.sizeUnknown");
    }
    return t("download.sizeWithUnknown", { size: formatBytes(knownBytes) });
  }
  if (summary.fetchCount > 0) {
    return t("download.sizeApprox", { size: formatBytes(knownBytes) });
  }
  return formatBytes(knownBytes);
}

/** Formats the extra size delta shown beside the Original files toggle, or empty when none. */
export function formatOriginalUpgradeNote(upgrade: DownloadOriginalUpgrade): string {
  if (upgrade.upgradableCount === 0) {
    return "";
  }
  if (upgrade.unknownSizeCount > 0 && upgrade.additionalBytes > 0) {
    return t("download.originalsUpgradeMixed", {
      size: formatBytes(upgrade.additionalBytes),
    });
  }
  if (upgrade.unknownSizeCount > 0) {
    return t("download.originalsUpgradeUnknown");
  }
  if (upgrade.additionalBytes === 0) {
    return "";
  }
  return t("download.originalsUpgradeBytes", {
    size: formatBytes(upgrade.additionalBytes),
  });
}

/** Localized short label for a download variant. */
export function formatDownloadVariant(variant: DownloadVariant | null): string {
  switch (variant) {
    case "text":
      return t("download.variantText");
    case "original":
      return t("download.variantOriginal");
    case "standard":
      return t("download.variantStandard");
    case "normal":
      return t("download.variantNormal");
    case "thumbnail":
      return t("download.variantThumbnail");
    case "encoded":
      return t("download.variantEncoded");
    default:
      return "";
  }
}

/** Localized short label for a download item kind (used when no archive path is assigned). */
export function formatDownloadKind(kind: DownloadItemKind): string {
  switch (kind) {
    case "text":
      return t("download.kindText");
    case "image":
      return t("download.kindImage");
    case "video":
      return t("download.kindVideo");
    case "file":
      return t("download.kindFile");
    case "voice":
      return t("download.kindVoice");
    case "sticker":
      return t("download.kindSticker");
  }
}

/** Localized short status pill label for one item state. */
export function formatDownloadItemState(state: DownloadItemState): string {
  switch (state) {
    case "ready":
      return t("download.statusReady");
    case "needs_fetch":
      return t("download.statusNeedsFetch");
    case "queued":
      return t("download.statusQueued");
    case "downloading":
      return t("download.statusDownloading");
    case "fallback_ready":
      return t("download.statusFallback");
    case "skipped":
      return t("download.statusSkipped");
    case "failed":
      return t("download.statusFailed");
    case "cancelled":
      return t("download.statusCancelled");
  }
}

/** Localized explanation of a fallback reason. */
export function formatFallbackReason(reason: DownloadFallbackReason): string {
  switch (reason) {
    case "original_not_offered":
      return t("download.fallbackOriginalNotOffered");
    case "original_expired":
      return t("download.fallbackOriginalExpired");
    case "original_failed":
      return t("download.fallbackOriginalFailed");
    case "original_not_cached":
      return t("download.fallbackOriginalNotCached");
    case "standard_unavailable":
      return t("download.fallbackStandardUnavailable");
  }
}

/** Localized explanation of a typed item skip or failure reason. */
export function formatDownloadSkipReason(reason: DownloadItemReason | null): string {
  switch (reason) {
    case "media_expired":
      return t("download.reasonExpired");
    case "media_not_cached":
      return t("download.reasonNotCached");
    case "media_disconnected":
      return t("download.reasonDisconnected");
    case "unsupported_media":
      return t("download.reasonUnsupported");
    case "media_transfer_failed":
      return t("download.reasonTransferFailed");
    case "media_integrity_failed":
      return t("download.reasonIntegrityFailed");
    case "media_cancelled":
      return t("download.reasonCancelled");
    case "media_unavailable":
    case null:
      return t("download.reasonUnavailable");
  }
}

/** Localized explanation of a bundle-level failure reason. */
export function formatDownloadBundleReason(reason: DownloadBundleReason | null): string {
  switch (reason) {
    case "no_downloadable_items":
      return t("download.nothingDownloadable");
    case "download_finalize_failed":
    case null:
      return t("download.failed");
  }
}

/** Maps daemon download API errors to localized download-specific messages. */
export function readableDownloadError(error: unknown): string {
  if (error instanceof NativeApiError) {
    const mapped: Record<string, string> = {
      message_recalled: t("download.errorRecalled"),
      invalid_download_request: t("download.errorInvalidRequest"),
      download_source_thread_mismatch: t("download.errorSourceMismatch"),
      unsupported_download_message_type: t("download.errorUnsupportedType"),
      download_not_found: t("download.errorNotFound"),
      download_not_ready: t("download.errorNotReady"),
      media_disconnected: t("download.errorDisconnected"),
      media_integrity_failed: t("download.errorIntegrityFailed"),
      message_not_found: t("download.errorMessageNotFound"),
      forbidden: t("download.errorMediaScope"),
    };
    const match = mapped[error.code];
    if (match) return match;
  }
  return readableError(error);
}

/** Localized error for saving a ready download bundle on web or desktop. */
export function readableSaveError(error: unknown): string {
  if (error instanceof NativeApiError) {
    return readableDownloadError(error);
  }
  return t("download.saveFailed");
}

function defaultPause(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (signal?.aborted) {
      resolve();
      return;
    }
    const done = () => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", done);
      resolve();
    };
    const timer = setTimeout(done, ms);
    signal?.addEventListener("abort", done, { once: true });
  });
}

export type WaitDownloadOptions = {
  signal?: AbortSignal;
  pollMs?: number;
  onUpdate?: (bundle: MessageDownload) => void;
  pause?: (ms: number, signal?: AbortSignal) => Promise<void>;
};

/** Polls an ephemeral download bundle until it leaves `preparing` or the caller aborts. */
export async function waitDownloadBundle(
  client: Pick<NativeWeChatClient, "messageDownload">,
  account: string,
  initial: MessageDownload,
  options: WaitDownloadOptions = {},
): Promise<MessageDownload> {
  const { signal, pollMs = 250, onUpdate, pause = defaultPause } = options;
  let current = initial;
  onUpdate?.(current);
  while (current.state === "preparing") {
    if (signal?.aborted) {
      throw new DOMException("Download cancelled", "AbortError");
    }
    await pause(pollMs, signal);
    if (signal?.aborted) {
      throw new DOMException("Download cancelled", "AbortError");
    }
    current = await client.messageDownload(account, current.id, signal);
    onUpdate?.(current);
  }
  return current;
}

/**
 * Compact web-preview saver: reads the bounded `/content` stream and triggers a
 * browser file download, then promptly revokes the temporary object URL.
 * Desktop builds bypass this entirely via `saveDesktopDownload` in Rust.
 */
export async function saveWebDownloadStream(
  client: Pick<NativeWeChatClient, "messageDownloadContentStream">,
  account: string,
  bundle: MessageDownload,
  signal?: AbortSignal,
): Promise<boolean> {
  const content = await client.messageDownloadContentStream(account, bundle.id, {
    signal,
  });
  const parts: BlobPart[] = [];
  try {
    for await (const chunk of content.stream) {
      const copy = new Uint8Array(chunk.byteLength);
      copy.set(chunk);
      parts.push(copy);
    }
  } catch (error) {
    await content.cancel().catch(() => {});
    throw error;
  }
  const blob = new Blob(parts, { type: content.contentType });
  const url = URL.createObjectURL(blob);
  try {
    const link = document.createElement("a");
    link.href = url;
    link.download = bundle.suggestedFilename;
    link.rel = "noopener";
    document.body.appendChild(link);
    link.click();
    link.remove();
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
  return true;
}
