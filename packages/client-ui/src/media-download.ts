import { NATIVE_MAX_SOURCE_BYTES, type Moment, type MomentMediaItem } from "@agent-wechat/shared";
import { desktop, saveDesktopContent, saveDesktopFile } from "./desktop.ts";
import {
  appendQueryParam,
  isTicketEndpointUnsupported,
  mediaContentPath,
  requestMediaTicket,
  resolveBrowserMediaUrl,
  type MediaStreamConnection,
  type MediaTicketInput,
} from "./use-media-stream.ts";

function delayWithSignal(ms: number, signal?: AbortSignal): Promise<void> {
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

const CONTENT_TYPE_EXTENSIONS: Record<string, string> = {
  "image/jpeg": ".jpg",
  "image/jpg": ".jpg",
  "image/png": ".png",
  "image/webp": ".webp",
  "image/gif": ".gif",
  "image/heic": ".heic",
  "image/heif": ".heif",
  "image/avif": ".avif",
  "image/bmp": ".bmp",
  "image/svg+xml": ".svg",
  "video/mp4": ".mp4",
  "video/quicktime": ".mov",
  "video/webm": ".webm",
  "video/3gpp": ".3gp",
  "video/x-matroska": ".mkv",
  "audio/mpeg": ".mp3",
  "audio/wav": ".wav",
  "audio/x-wav": ".wav",
  "audio/ogg": ".ogg",
  "audio/mp4": ".m4a",
  "audio/x-m4a": ".m4a",
  "application/pdf": ".pdf",
  "text/plain": ".txt",
  "text/html": ".html",
};

const MAX_FILENAME_BYTES = 180;
const UTF8_ENCODER = new TextEncoder();

function truncateUtf8Bytes(input: string, maxBytes: number): string {
  if (UTF8_ENCODER.encode(input).length <= maxBytes) return input;
  let result = "";
  let bytes = 0;
  for (const ch of input) {
    const chBytes = UTF8_ENCODER.encode(ch).length;
    if (bytes + chBytes > maxBytes) break;
    result += ch;
    bytes += chBytes;
  }
  return result.trim();
}
const DEFAULT_REVOKE_DELAY_MS = 30_000;
const DEFAULT_MULTI_DOWNLOAD_DELAY_MS = 250;

/** Infer a standard file extension (including leading `.`) from a MIME `Content-Type` header. */
export function extensionForContentType(contentType: string | null | undefined): string {
  if (!contentType) return "";
  const normalized = contentType.split(";")[0]?.trim().toLowerCase() ?? "";
  return CONTENT_TYPE_EXTENSIONS[normalized] ?? "";
}

function hasFileExtension(name: string): boolean {
  const dot = name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) return false;
  return /^[a-z0-9]{1,8}$/i.test(name.slice(dot + 1));
}

/** Strip directory prefixes, control characters and Windows-illegal characters from a filename. */
export function sanitizeFilename(raw: string): string {
  const leaf = raw.split(/[/\\]/).pop() ?? "";
  const cleaned = leaf
    .replace(/[\u0000-\u001f\u007f]/g, "")
    .replace(/[<>:"|?*]+/g, "_")
    .replace(/\.{2,}/g, ".")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/^\.+/, "")
    .replace(/\.+$/, "")
    .trim();
  if (!cleaned || cleaned === "." || cleaned === "..") return "";
  if (UTF8_ENCODER.encode(cleaned).length <= MAX_FILENAME_BYTES) return cleaned;
  const dot = cleaned.lastIndexOf(".");
  if (dot > 0) {
    const ext = cleaned.slice(dot);
    const extBytes = UTF8_ENCODER.encode(ext).length;
    if (extBytes <= 10 && extBytes < MAX_FILENAME_BYTES) {
      const stem = truncateUtf8Bytes(cleaned.slice(0, dot), MAX_FILENAME_BYTES - extBytes);
      return stem ? `${stem}${ext}` : truncateUtf8Bytes(cleaned, MAX_FILENAME_BYTES);
    }
  }
  return truncateUtf8Bytes(cleaned, MAX_FILENAME_BYTES);
}

function sanitizeIdFragment(raw: string): string {
  return raw
    .replace(/[^a-zA-Z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
}

export type SuggestMediaFilenameInput =
  | {
      kind: "asset";
      assetId: string;
      mediaKind?: string | null;
      filename?: string | null;
      contentType?: string | null;
      fallbackName?: string | null;
    }
  | {
      kind: "moment";
      postId: string;
      mediaKind: "image" | "video";
      /** 0-based position in `post.media`. */
      position?: number;
      /** Total items in `post.media`; values > 1 produce `-1` .. `-N` suffixes. */
      total?: number;
      contentType?: string | null;
    }
  | {
      kind: "favorite_channels";
      favoriteId: number;
      fallbackName?: string | null;
      contentType?: string | null;
    };

/**
 * Produce a safe, descriptive download filename with a proper extension inferred
 * from `contentType` (or media kind) when missing:
 * - Chat / Favorites: verified `filename`, else `photo-<id>.jpg` / `video-<id>.mp4` / `attachment`
 * - Moments: `moment-<postId>.jpg`, `moment-<postId>-1.jpg` .. `-N.jpg`, or `moment-<postId>.mp4`.
 */
export function suggestMediaFilename(input: SuggestMediaFilenameInput): string {
  const extFromType = extensionForContentType(input.contentType);

  if (input.kind === "moment") {
    const ext = extFromType || (input.mediaKind === "video" ? ".mp4" : ".jpg");
    const safePostId = sanitizeIdFragment(input.postId) || "media";
    if (input.mediaKind === "video" || !input.total || input.total <= 1) {
      return `moment-${safePostId}${ext}`;
    }
    const number = Math.max(1, (input.position ?? 0) + 1);
    return `moment-${safePostId}-${number}${ext}`;
  }

  if (input.kind === "favorite_channels") {
    const ext = extFromType || ".mp4";
    const fallback = sanitizeFilename(input.fallbackName ?? "");
    if (fallback) {
      return hasFileExtension(fallback) ? fallback : `${fallback}${ext}`;
    }
    return `favorite-channels-${input.favoriteId}${ext}`;
  }

  const candidate = sanitizeFilename(input.filename ?? "");
  if (candidate) {
    if (!hasFileExtension(candidate) && extFromType) {
      return `${candidate}${extFromType}`;
    }
    return candidate;
  }

  const fallback = sanitizeFilename(input.fallbackName ?? "");
  if (fallback) {
    if (!hasFileExtension(fallback)) {
      const inferred = extFromType || (input.mediaKind === "image" ? ".jpg" : input.mediaKind === "video" || input.mediaKind === "sight" ? ".mp4" : "");
      if (inferred) return `${fallback}${inferred}`;
    }
    return fallback;
  }

  const safeId = sanitizeIdFragment(input.assetId);
  const isImage = input.mediaKind === "image" || Boolean(input.contentType?.toLowerCase().startsWith("image/"));
  const isVideo = input.mediaKind === "video" || input.mediaKind === "sight" || Boolean(input.contentType?.toLowerCase().startsWith("video/"));
  if (isImage) {
    const ext = extFromType || ".jpg";
    return safeId ? `photo-${safeId}${ext}` : `photo${ext}`;
  }
  if (isVideo) {
    const ext = extFromType || ".mp4";
    return safeId ? `video-${safeId}${ext}` : `video${ext}`;
  }
  return extFromType ? `attachment${extFromType}` : "attachment";
}

function defaultTriggerWebDownload(href: string, filename: string): void {
  const link = document.createElement("a");
  link.href = href;
  link.download = filename;
  link.rel = "noopener";
  link.style.display = "none";
  document.body.appendChild(link);
  link.click();
  link.remove();
}

export type SaveMediaToDiskOptions = {
  connection: MediaStreamConnection;
  accountId: string;
  target?: MediaTicketInput;
  filename: string;
  /** Already-available in-memory blob (for local saves without a hub content path). */
  blob?: Blob;
  signal?: AbortSignal;
  isDesktop?: boolean;
  saveDesktopContentFn?: (connectionId: string, contentPath: string, name: string) => Promise<boolean>;
  saveDesktopFileFn?: (blob: Blob, name: string) => Promise<void>;
  triggerWebDownload?: (href: string, filename: string) => void;
  createObjectURL?: (blob: Blob) => string;
  revokeObjectURL?: (url: string) => void;
  revokeDelayMs?: number;
};

/**
 * Save a hub media item (Chat, Favorites, or Moments) to disk:
 * - Tauri desktop: streams directly from hub into the native Save dialog via `desktop_save_download`
 * - Web: mints a media ticket and triggers `<a href="...?ticket=...&download=1" download>`
 * - Legacy fallback (404/405 on `/media-tickets` or in-memory blob): bounded blob download.
 *
 * Returns `true` when the save was saved/triggered, or `false` if the user cancelled a native Save dialog.
 */
export async function saveMediaToDisk(options: SaveMediaToDiskOptions): Promise<boolean> {
  const {
    connection,
    accountId,
    target,
    filename,
    blob: providedBlob,
    signal,
    isDesktop: desktopOverride,
    saveDesktopContentFn = saveDesktopContent,
    saveDesktopFileFn = saveDesktopFile,
    triggerWebDownload = defaultTriggerWebDownload,
    createObjectURL = (blob: Blob) => URL.createObjectURL(blob),
    revokeObjectURL = (url: string) => URL.revokeObjectURL(url),
    revokeDelayMs = DEFAULT_REVOKE_DELAY_MS,
  } = options;

  const useDesktop = desktopOverride ?? desktop;
  const safeName = sanitizeFilename(filename) || "attachment";

  if (useDesktop && connection.desktopId && target) {
    const contentPath = mediaContentPath(accountId, target);
    return saveDesktopContentFn(connection.desktopId, contentPath, safeName);
  }

  if (useDesktop && providedBlob && !target) {
    await saveDesktopFileFn(providedBlob, safeName);
    return true;
  }

  if (!useDesktop && target) {
    try {
      const ticket = await requestMediaTicket(connection.session.client, accountId, target, signal);
      const baseHref = resolveBrowserMediaUrl(connection, ticket.url);
      const downloadHref = appendQueryParam(appendQueryParam(baseHref, "download", "1"), "filename", safeName);
      triggerWebDownload(downloadHref, safeName);
      return true;
    } catch (error) {
      if (!isTicketEndpointUnsupported(error)) {
        throw error;
      }
      // Older hub without /media-tickets: fall through to bounded blob fetch.
    }
  }

  let blob = providedBlob;
  let resolvedName = safeName;
  if (!blob) {
    if (!target) {
      throw new Error("No media target or blob provided for download");
    }
    const client = connection.session.client;
    const content =
      target.kind === "asset"
        ? await client.mediaContent?.(accountId, target.assetId, {
            representation: target.representation,
            maxBytes: NATIVE_MAX_SOURCE_BYTES,
            signal,
          })
        : target.kind === "favorite_channels"
          ? await client.favoriteChannelsMediaContent?.(accountId, target.favoriteId, target.variant, signal)
          : await client.momentMediaContent?.(accountId, target.postId, target.index, {
              variant: target.variant,
              maxBytes: NATIVE_MAX_SOURCE_BYTES,
              signal,
            });
    if (!content) {
      throw new Error("Media download is not supported by this client");
    }
    const copy = new Uint8Array(content.bytes.byteLength);
    copy.set(content.bytes);
    blob = new Blob([copy.buffer], { type: content.contentType || "application/octet-stream" });
    if (!hasFileExtension(resolvedName)) {
      const ext = extensionForContentType(content.contentType);
      if (ext) resolvedName = `${resolvedName}${ext}`;
    }
  }

  if (useDesktop) {
    await saveDesktopFileFn(blob, resolvedName);
    return true;
  }

  const objectUrl = createObjectURL(blob);
  triggerWebDownload(objectUrl, resolvedName);
  setTimeout(() => revokeObjectURL(objectUrl), revokeDelayMs);
  return true;
}

/** Whether a Moments media item offers downloadable bytes (excludes videos whose full copy is not offered). */
export function isMomentMediaDownloadable(item: Pick<MomentMediaItem, "kind" | "full">): boolean {
  return item.kind !== "video" || item.full !== false;
}

/** Choose the download variant for a Moments media item without asking for an unoffered full copy on share-card thumbnails. */
export function momentMediaDownloadVariant(item: Pick<MomentMediaItem, "kind" | "full">): "full" | "thumb" {
  return item.kind === "image" && item.full === false ? "thumb" : "full";
}

export type MomentPostDownloadAction = { kind: "all"; count: number } | { kind: "single"; mediaKind: "image" | "video" };

/** Describe the overflow-menu download action for a Moments post (`null` when the post has no downloadable media). */
export function momentPostDownloadAction(post: Pick<Moment, "media">): MomentPostDownloadAction | null {
  const downloadable = post.media.filter(isMomentMediaDownloadable);
  if (downloadable.length === 0) return null;
  if (downloadable.length > 1) return { kind: "all", count: downloadable.length };
  const first = downloadable[0];
  return first ? { kind: "single", mediaKind: first.kind } : null;
}

/** Whether a `MomentPostCard` should render its `...` overflow menu button. */
export function momentPostHasOverflowMenu(post: Pick<Moment, "media">, mode: "feed" | "detail", isOwnPost: boolean): boolean {
  return mode === "feed" || isOwnPost || post.media.some(isMomentMediaDownloadable);
}

export type DownloadAllProgress = {
  completed: number;
  total: number;
  currentIndex: number;
};

export type DownloadAllMomentResult = {
  saved: number;
  cancelled: number;
  failed: Array<{ index: number; error: unknown }>;
};

export type DownloadAllMomentOptions = {
  connection: MediaStreamConnection;
  accountId: string;
  post: Pick<Moment, "id" | "media">;
  signal?: AbortSignal;
  onProgress?: (progress: DownloadAllProgress) => void;
  delayMs?: number;
  pauseFn?: (ms: number, signal?: AbortSignal) => Promise<void>;
  isDesktop?: boolean;
  saveFn?: (options: SaveMediaToDiskOptions) => Promise<boolean>;
};

/**
 * Sequentially download every media item in a Moments post.
 * Adds short spacing between browser anchor downloads so browsers do not suppress multi-file triggers,
 * stops early if a native desktop Save dialog is cancelled, and reports any per-item failures.
 */
export async function downloadAllMomentMedia(options: DownloadAllMomentOptions): Promise<DownloadAllMomentResult> {
  const {
    connection,
    accountId,
    post,
    signal,
    onProgress,
    delayMs = DEFAULT_MULTI_DOWNLOAD_DELAY_MS,
    pauseFn = delayWithSignal,
    isDesktop: desktopOverride,
    saveFn = saveMediaToDisk,
  } = options;
  const items = post.media.filter(isMomentMediaDownloadable);
  const useDesktop = desktopOverride ?? desktop;
  let saved = 0;
  let cancelled = 0;
  const failed: Array<{ index: number; error: unknown }> = [];

  for (let position = 0; position < items.length; position += 1) {
    if (signal?.aborted) break;
    const item = items[position];
    if (!item) continue;
    onProgress?.({ completed: position, total: items.length, currentIndex: item.index });
    const filename = suggestMediaFilename({
      kind: "moment",
      postId: post.id,
      mediaKind: item.kind,
      position,
      total: items.length,
    });
    try {
      const ok = await saveFn({
        connection,
        accountId,
        target: {
          kind: "moment",
          postId: post.id,
          index: item.index,
          variant: momentMediaDownloadVariant(item),
        },
        filename,
        signal,
        isDesktop: useDesktop,
      });
      if (ok) {
        saved += 1;
      } else {
        cancelled += 1;
        // Stop prompting additional native Save dialogs after the user cancels one.
        break;
      }
    } catch (error) {
      if (signal?.aborted || (error instanceof DOMException && error.name === "AbortError")) {
        break;
      }
      failed.push({ index: item.index, error });
    }
    if (!useDesktop && delayMs > 0 && position < items.length - 1 && !signal?.aborted) {
      await pauseFn(delayMs, signal);
    }
  }

  onProgress?.({ completed: items.length, total: items.length, currentIndex: items.length });
  return { saved, cancelled, failed };
}
