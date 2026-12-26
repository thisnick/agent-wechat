import type {
  Favorite,
  FavoriteChatMessage,
  FavoriteDataItem,
  FavoriteDataType,
  FavoriteSummary,
  FavoriteTag,
  FavoriteType,
  FavoritesSyncEvent,
} from "@agent-wechat/shared";
import { fileSize } from "../file-size.ts";
import { formatLocale, t } from "../i18n.ts";
import { sharedLinkTarget } from "../shared-link-target.ts";

export const FAVORITES_CHAT_TIP_ID = "favorites.chatTip";

/** Domain error carrying a user-facing Favorites action message. */
export class FavoriteActionError extends Error {}
export const NOTE_MAX_CHARS = 100_000;
export const NOTE_LINE_MAX_CHARS = 10_000;
export const NOTE_MEDIA_LIMIT = 30;
export const TEXT_MAX_BYTES = 512 * 1024;
export const TAG_MAX_CHARS = 28;

export type FavoriteFilterId =
  | "all"
  | "starred"
  | "note"
  | "link"
  | "media"
  | "file"
  | "chat_history"
  | "image"
  | "video"
  | "voice"
  | "location"
  | "text"
  | "mini_program"
  | "channels"
  | "music"
  | "sight";

export const FAVORITE_FILTER_PILLS: readonly FavoriteFilterId[] = [
  "all",
  "starred",
  "note",
  "link",
  "media",
  "file",
  "chat_history",
  "image",
  "video",
  "voice",
  "location",
  "text",
  "mini_program",
  "channels",
  "music",
  "sight",
];

const MEDIA_TYPES = new Set<FavoriteType>(["image", "video", "sight"]);

/** Returns the server-side `type` query parameter for a sidebar filter pill, or `undefined` when unfiltered. */
export function apiTypeForFilter(filter: FavoriteFilterId): FavoriteType | undefined {
  if (filter === "all" || filter === "starred" || filter === "media") return undefined;
  return filter;
}

/** Returns the server-side `starred` query parameter for a sidebar filter pill, or `undefined` when unfiltered. */
export function apiStarredForFilter(filter: FavoriteFilterId): boolean | undefined {
  return filter === "starred" ? true : undefined;
}

/** Client-side filter check matching server-filtered pills (`type`, `starred`) and the grouped `media` pill. */
export function matchesFavoriteFilter(item: Pick<FavoriteSummary, "type" | "starred">, filter: FavoriteFilterId): boolean {
  if (filter === "all") return true;
  if (filter === "starred") return item.starred === true;
  if (filter === "media") return MEDIA_TYPES.has(item.type);
  return item.type === filter;
}

/** Parse a URL segment into a valid positive 32-bit favorite ID, or `null`. */
export function parseFavoriteRouteId(value: string | null | undefined): number | null {
  if (!value || !/^[1-9]\d*$/.test(value)) return null;
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) && parsed <= 0xffff_ffff ? parsed : null;
}

export function favoriteFilterLabel(filter: FavoriteFilterId): string {
  const labels: Record<FavoriteFilterId, string> = {
    all: t("favorites.filterAll"),
    starred: t("favorites.filterStarred"),
    note: t("favorites.filterNotes"),
    link: t("favorites.filterLinks"),
    media: t("favorites.filterMedia"),
    file: t("favorites.filterFiles"),
    chat_history: t("favorites.filterChats"),
    image: t("favorites.filterPhotos"),
    video: t("favorites.filterVideos"),
    voice: t("favorites.filterVoice"),
    location: t("favorites.filterLocations"),
    text: t("favorites.filterText"),
    mini_program: t("favorites.filterMiniPrograms"),
    channels: t("favorites.filterChannels"),
    music: t("favorites.filterMusic"),
    sight: t("favorites.filterShortVideos"),
  };
  return labels[filter];
}

export function favoriteTypeLabel(type: FavoriteType | FavoriteDataType): string {
  const labels: Record<FavoriteType | FavoriteDataType, string> = {
    text: t("favorites.typeText"),
    image: t("favorites.typeImage"),
    voice: t("favorites.typeVoice"),
    video: t("favorites.typeVideo"),
    link: t("favorites.typeLink"),
    location: t("favorites.typeLocation"),
    music: t("favorites.typeMusic"),
    file: t("favorites.typeFile"),
    chat_history: t("favorites.typeChatHistory"),
    sight: t("favorites.typeSight"),
    note: t("favorites.typeNote"),
    mini_program: t("favorites.typeMiniProgram"),
    channels: t("favorites.typeChannels"),
    other: t("favorites.typeOther"),
  };
  return labels[type];
}

export type NoteValidationError = "empty" | "nul" | "too_long" | "line_too_long";

/** Validate note text against WeChat's limits (100,000 Unicode chars total, 10,000 per line, no NUL). */
export function validateFavoriteNote(text: string): NoteValidationError | null {
  if (text.includes("\0")) return "nul";
  const lines = text.split(/\r\n|\r|\n/);
  if (!lines.some((line) => line.trim().length > 0)) return "empty";
  if (Array.from(text).length > NOTE_MAX_CHARS) return "too_long";
  for (const line of lines) {
    if (Array.from(line).length > NOTE_LINE_MAX_CHARS) return "line_too_long";
  }
  return null;
}

export type TextValidationError = "empty" | "nul" | "too_long";

/** Validate a standalone text favorite (non-empty, no NUL, at most 512 KiB UTF-8). */
export function validateFavoriteText(text: string): TextValidationError | null {
  if (text.includes("\0")) return "nul";
  if (text.trim().length === 0) return "empty";
  if (new TextEncoder().encode(text).byteLength > TEXT_MAX_BYTES) return "too_long";
  return null;
}

export type TagValidationResult = { ok: true; name: string } | { ok: false; reason: "empty" | "too_long" | "unchanged" | "duplicate" };

/**
 * Validate a tag name (`1..=28` Unicode code points, unique, and never renamed to its
 * own current name because WeChat deletes a tag renamed to its current name).
 */
export function validateFavoriteTagName(
  raw: string,
  existingTags: readonly Pick<FavoriteTag, "id" | "name">[],
  currentTag?: Pick<FavoriteTag, "id" | "name">,
): TagValidationResult {
  const name = raw.trim();
  if (!name) return { ok: false, reason: "empty" };
  if (Array.from(name).length > TAG_MAX_CHARS) return { ok: false, reason: "too_long" };
  if (currentTag && name === currentTag.name) return { ok: false, reason: "unchanged" };
  if (existingTags.some((tag) => tag.id !== currentTag?.id && tag.name === name)) {
    return { ok: false, reason: "duplicate" };
  }
  return { ok: true, name };
}

/** Whether a `dataItem` is WeChat's `.htm` note body wrapper (not a `.md` note or user-attached HTML file). */
export function isNoteHtmlDataItem(item: Pick<FavoriteDataItem, "type" | "format" | "title"> & { htmlId?: string | null }): boolean {
  if (item.type !== "file") return false;
  const format = item.format?.trim().toLowerCase() ?? "";
  if (item.htmlId != null) {
    if (item.htmlId !== "WeNoteHtmlFile") return false;
    return !format || format === ".htm" || format === "htm" || format === ".html" || format === "html";
  }
  if (format === ".htm" || format === "htm" || format === ".html" || format === "html") return true;
  const title = item.title?.trim().toLowerCase() ?? "";
  return title.endsWith(".htm") || title.endsWith(".html");
}

/** Whether a `dataItem` is a Markdown note body (`WeNoteHtmlFile` with `.md` format). */
export function isNoteMarkdownDataItem(item: Pick<FavoriteDataItem, "type" | "format" | "title"> & { htmlId?: string | null }): boolean {
  if (item.type !== "file") return false;
  if (item.htmlId != null && item.htmlId !== "WeNoteHtmlFile") return false;
  const format = item.format?.trim().toLowerCase() ?? "";
  if (format === ".md" || format === "md") return true;
  const title = item.title?.trim().toLowerCase() ?? "";
  return title.endsWith(".md");
}

/** Whether a `dataItem` is any internal note body wrapper (`.htm` or `.md`). */
export function isNoteBodyDataItem(item: Pick<FavoriteDataItem, "type" | "format" | "title"> & { htmlId?: string | null }): boolean {
  return isNoteHtmlDataItem(item) || isNoteMarkdownDataItem(item);
}

/** Locate the downloadable `WeNoteHtmlFile` HTML body item of a note, if present with a `dataId`. */
export function findNoteHtmlBodyItem(favorite: Pick<Favorite, "type" | "dataItems">): FavoriteDataItem | null {
  if (favorite.type !== "note") return null;
  return favorite.dataItems.find((item) => Boolean(item.dataId) && isNoteHtmlDataItem(item)) ?? null;
}

/** Locate the first picture or video data item with a `dataId` suitable for a sidebar thumbnail. */
export function findSidebarThumbnailItem(item: Pick<FavoriteSummary, "type" | "status">, detail?: Favorite | null): FavoriteDataItem | null {
  if (item.status !== "complete" || !detail) return null;
  if (item.type !== "image" && item.type !== "video" && item.type !== "sight" && item.type !== "note") return null;
  return (
    detail.dataItems.find(
      (entry) => Boolean(entry.dataId) && !isNoteBodyDataItem(entry) && (entry.type === "image" || entry.type === "video" || entry.type === "sight"),
    ) ?? null
  );
}

/**
 * True when a note matches the plain-text shape: complete note, no title/description/link/location,
 * one `.htm` body item, at most one text item, and no non-text attachments.
 */
export function isPlainTextNote(favorite: Pick<Favorite, "type" | "status" | "title" | "description" | "link" | "location" | "dataItems">): boolean {
  if (favorite.type !== "note" || favorite.status !== "complete") return false;
  if (favorite.title || favorite.description || favorite.link || favorite.location) return false;
  let bodyItems = 0;
  let textItems = 0;
  for (const item of favorite.dataItems) {
    if (isNoteHtmlDataItem(item)) {
      bodyItems += 1;
    } else if (item.type === "text" && (item.htmlId == null || item.htmlId === "-1")) {
      textItems += 1;
    } else {
      return false;
    }
  }
  return bodyItems === 1 && textItems <= 1;
}

const EDITABLE_NOTE_MEDIA_TYPES = new Set<FavoriteDataType>(["image", "video", "file"]);

/**
 * True when a note matches `#1202`'s `FavoriteStoredNote::is_editable`:
 * complete note, no root title/description/link/location, one `.htm` body item (not `.md`),
 * at most one text abstract item, and zero unsupported attachments (pictures, videos and files
 * with distinct `dataId`s are editable; voice, location, link, chat history, etc. stay read-only).
 */
export function isEditableNote(favorite: Pick<Favorite, "type" | "status" | "title" | "description" | "link" | "location" | "dataItems">): boolean {
  if (favorite.type !== "note" || favorite.status !== "complete") return false;
  if (favorite.title || favorite.description || favorite.link || favorite.location) return false;
  let bodyItems = 0;
  let bodyDataId: string | null = null;
  let textItems = 0;
  const mediaDataIds = new Set<string>();
  for (const item of favorite.dataItems) {
    if (isNoteMarkdownDataItem(item)) return false;
    if (isNoteHtmlDataItem(item)) {
      bodyItems += 1;
      bodyDataId = item.dataId ?? null;
      continue;
    }
    if (item.type === "text" && (item.htmlId == null || item.htmlId === "-1")) {
      textItems += 1;
      continue;
    }
    if (EDITABLE_NOTE_MEDIA_TYPES.has(item.type) && item.dataId && item.dataId.trim().length > 0) {
      if (mediaDataIds.has(item.dataId)) return false;
      mediaDataIds.add(item.dataId);
      continue;
    }
    return false;
  }
  if (bodyItems !== 1 || textItems > 1) return false;
  if (bodyDataId && mediaDataIds.has(bodyDataId)) return false;
  return true;
}

/** Extract the plain-text body of a note from its text data items, falling back to description/title. */
export function noteBodyText(favorite: Pick<Favorite, "title" | "description" | "dataItems">): string {
  const blocks = favorite.dataItems
    .filter((item) => item.type === "text")
    .map((item) => item.description ?? item.title ?? "")
    .filter((value) => value.length > 0);
  if (blocks.length > 0) return blocks.join("\n\n");
  return favorite.description ?? favorite.title ?? "";
}

/** Non-text attachments carried by a mixed-media note (hiding WeChat's note body wrapper). */
export function noteVisibleAttachments(favorite: Pick<Favorite, "dataItems">): FavoriteDataItem[] {
  return favorite.dataItems.filter((item) => item.type !== "text" && !isNoteBodyDataItem(item));
}

/** Editable stored attachments (image, video, file with `dataId`) in saved order. */
export function noteEditableAttachments(favorite: Pick<Favorite, "dataItems">): (FavoriteDataItem & { dataId: string })[] {
  return noteVisibleAttachments(favorite).filter(
    (item): item is FavoriteDataItem & { dataId: string } => EDITABLE_NOTE_MEDIA_TYPES.has(item.type) && Boolean(item.dataId?.trim()),
  );
}

function firstNonEmptyLine(text: string | null | undefined): string {
  if (!text) return "";
  for (const line of text.split(/\r\n|\r|\n/)) {
    const trimmed = line.trim();
    if (trimmed) return trimmed;
  }
  return "";
}

function secondNonEmptyLine(text: string | null | undefined): string {
  if (!text) return "";
  let seenFirst = false;
  for (const line of text.split(/\r\n|\r|\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    if (!seenFirst) {
      seenFirst = true;
      continue;
    }
    return trimmed;
  }
  return "";
}

export function favoriteDisplayTitle(item: FavoriteSummary, detail?: Favorite | null): string {
  if (item.status === "pending") return t("favorites.loadingDetails");
  if (item.title?.trim()) return item.title.trim();
  if (detail?.type === "note") {
    const first = firstNonEmptyLine(noteBodyText(detail));
    if (first) return first;
  }
  if (item.description?.trim()) {
    const first = firstNonEmptyLine(item.description);
    if (first) return first;
  }
  if (detail?.location?.poiName?.trim()) return detail.location.poiName.trim();
  if (detail?.location?.label?.trim()) return detail.location.label.trim();
  if (detail?.link?.title?.trim()) return detail.link.title.trim();
  if (detail?.link?.url?.trim()) return sharedLinkTarget(detail.link.url)?.host ?? detail.link.url.trim();
  const channels = detail?.channels;
  if (channels?.description?.trim()) return firstNonEmptyLine(channels.description);
  if (channels?.author?.trim()) return channels.author.trim();
  const firstAttachment = detail?.dataItems.find((entry) => !isNoteBodyDataItem(entry) && entry.title?.trim());
  if (firstAttachment?.title?.trim()) return firstAttachment.title.trim();
  return favoriteTypeLabel(item.type);
}

export function favoriteDisplaySubtitle(item: FavoriteSummary, detail?: Favorite | null): string {
  if (item.status === "pending") return "";
  const title = favoriteDisplayTitle(item, detail);
  if (item.type === "note") {
    const body = detail ? noteBodyText(detail) : item.description;
    const second = secondNonEmptyLine(body);
    if (second) return second;
  }
  if (item.type === "text") {
    const second = secondNonEmptyLine(item.description);
    if (second) return second;
  }
  if (item.type === "channels") {
    const channels = detail?.channels;
    const base = channels?.kind === "live" ? t("messageSummary.channelsLive") : t("sharedLink.wechatChannels");
    return channels?.author?.trim() ? `${base} · ${channels.author.trim()}` : base;
  }
  if (item.type === "link") {
    const host = sharedLinkTarget(detail?.link?.url ?? null)?.host;
    if (host) return host;
  }
  if (item.type === "location") {
    const address = detail?.location?.label?.trim();
    if (address && address !== title) return address;
  }
  const desc = firstNonEmptyLine(item.description);
  if (desc && desc !== title) return desc;
  const attachment = detail?.dataItems.find((entry) => !isNoteBodyDataItem(entry) && entry.size != null && entry.size > 0);
  if (attachment?.size != null) return fileSize(attachment.size);
  return "";
}

export function matchesLocalSearch(item: FavoriteSummary, rawQuery: string, detail?: Favorite | null): boolean {
  const query = rawQuery.trim().toLowerCase();
  if (!query) return true;
  const parts: (string | null | undefined)[] = [
    item.title,
    item.description,
    item.source.from,
    item.source.chat,
    ...item.tags.map((tag) => tag.name),
    favoriteTypeLabel(item.type),
  ];
  if (detail) {
    const channels = detail.channels;
    parts.push(
      detail.link?.title,
      detail.link?.description,
      detail.link?.url,
      detail.location?.poiName,
      detail.location?.label,
      channels?.author,
      channels?.description,
    );
    if (detail.type === "note") parts.push(noteBodyText(detail));
    for (const data of detail.dataItems) parts.push(data.title, data.description);
    for (const msg of detail.chatHistory ?? []) parts.push(msg.senderName, msg.description);
  }
  return parts.some((part) => typeof part === "string" && part.toLowerCase().includes(query));
}

/** Format Favorites cloud quota bytes cleanly (e.g. `128 MB`, `2 GB`). */
export function formatQuotaBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const kb = 1024;
  const mb = kb * 1024;
  const gb = mb * 1024;
  const formatUnit = (value: number, unit: string) => {
    const rounded = Math.round(value * 10) / 10;
    return `${Number.isInteger(rounded) ? rounded : rounded.toFixed(1)} ${unit}`;
  };
  if (bytes < kb) return `${Math.round(bytes)} B`;
  if (bytes < mb) return `${Math.round(bytes / kb)} KB`;
  if (bytes < gb) return formatUnit(bytes / mb, "MB");
  return formatUnit(bytes / gb, "GB");
}

export function formatFavoriteShortDate(unixSeconds: number | null, now = new Date()): string {
  if (!unixSeconds || !Number.isFinite(unixSeconds)) return "";
  const date = new Date(unixSeconds * 1000);
  const sameYear = date.getFullYear() === now.getFullYear();
  return date.toLocaleDateString(formatLocale(), sameYear ? { month: "short", day: "numeric" } : { month: "short", day: "numeric", year: "numeric" });
}

export function formatFavoriteFullDate(unixSeconds: number | null): string {
  if (!unixSeconds || !Number.isFinite(unixSeconds)) return "";
  return new Date(unixSeconds * 1000).toLocaleDateString(formatLocale(), {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
}

/** Plain text copied to the clipboard when the user clicks Copy in Favorite Detail. */
export function favoriteCopyText(favorite: Favorite): string {
  if (favorite.type === "note") return noteBodyText(favorite);
  if (favorite.type === "text") return favorite.description ?? favorite.title ?? "";
  if (favorite.type === "link") {
    return [favorite.link?.title ?? favorite.title, favorite.link?.url, favorite.link?.description ?? favorite.description]
      .filter((part): part is string => Boolean(part?.trim()))
      .join("\n");
  }
  if (favorite.type === "location" && favorite.location) {
    const coords =
      favorite.location.latitude != null && favorite.location.longitude != null ? `${favorite.location.latitude}, ${favorite.location.longitude}` : null;
    return [favorite.location.poiName, favorite.location.label, coords].filter((part): part is string => Boolean(part?.trim())).join("\n");
  }
  if (favorite.type === "chat_history" && favorite.chatHistory?.length) {
    return favorite.chatHistory
      .map((msg) => {
        const prefix = [msg.senderName, msg.time].filter(Boolean).join(" · ");
        const body = msg.description?.trim() || `[${favoriteTypeLabel(msg.type)}]`;
        return prefix ? `${prefix}: ${body}` : body;
      })
      .join("\n");
  }
  return [favorite.title, favorite.description].filter((part): part is string => Boolean(part?.trim())).join("\n");
}

export type ChatHistoryRow =
  | { kind: "message"; index: number; message: FavoriteChatMessage }
  | { kind: "attachments"; index: number; senderName: string | null; time: string | null; items: FavoriteChatMessage[] };

/**
 * Group consecutive non-text nested attachments from the same sender inside a saved
 * chat history so they render as one compact metadata row with an info popover.
 */
export function groupChatHistoryMessages(messages: readonly FavoriteChatMessage[]): ChatHistoryRow[] {
  const rows: ChatHistoryRow[] = [];
  for (let i = 0; i < messages.length; i++) {
    const msg = messages[i];
    if (msg.type === "text") {
      rows.push({ kind: "message", index: i, message: msg });
      continue;
    }
    const previous = rows.at(-1);
    if (previous?.kind === "attachments" && previous.senderName === msg.senderName && previous.time === msg.time) {
      previous.items.push(msg);
    } else {
      rows.push({ kind: "attachments", index: i, senderName: msg.senderName, time: msg.time, items: [msg] });
    }
  }
  return rows;
}

export type FavoritesSyncDecision = {
  refresh: boolean;
  securityCheckRequired: boolean;
  retryUsage: boolean;
};

/**
 * Decide how the UI reacts to a `favorites.sync` SSE event without causing an
 * infinite refresh loop (`GET /favorites` without a cursor triggers another sync).
 */
export function shouldRefreshAfterFavoritesSync(event: FavoritesSyncEvent, hasUsage: boolean, alreadyRetriedUsage: boolean): FavoritesSyncDecision {
  if (event.state === "failed") {
    return {
      refresh: false,
      securityCheckRequired: event.errorCode === "favorites_security_check_required",
      retryUsage: false,
    };
  }
  const { report } = event;
  const changed = report.itemsAdded + report.itemsUpdated + report.itemsDeleted + report.detailsApplied + report.tagsSaved + report.tagsDeleted > 0;
  const retryUsage = !changed && !hasUsage && !alreadyRetriedUsage && report.usageError === null;
  return {
    refresh: changed || retryUsage,
    securityCheckRequired: false,
    retryUsage,
  };
}
