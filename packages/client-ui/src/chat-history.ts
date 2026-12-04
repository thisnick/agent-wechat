// Text and choices for forwarded chat histories (Combine and Forward), kept free of React
// so the tests can check them.
import type {
  ChatHistoryItem,
  ChatHistoryItemKind,
  MediaAsset,
} from "@agent-wechat/shared";
import { formatBytes } from "./download-helpers.ts";
import { formatLocale, t } from "./i18n.ts";
import { canRetrieve } from "./media-variants.ts";

/** How many items the card lists under its title, as the official clients' card does. */
export const CARD_LINES = 4;

/** Kinds whose items list attachments on their own route. */
export const MEDIA_KINDS: ReadonlySet<ChatHistoryItemKind> = new Set([
  "image",
  "video",
  "file",
]);

/** The name of an item's kind, such as `Image` or `Contact card`. */
export function itemKindName(kind: ChatHistoryItemKind): string {
  switch (kind) {
    case "text":
      return t("chatHistory.kindText");
    case "image":
      return t("chatHistory.kindImage");
    case "voice":
      return t("chatHistory.kindVoice");
    case "video":
      return t("chatHistory.kindVideo");
    case "link":
      return t("chatHistory.kindLink");
    case "location":
      return t("chatHistory.kindLocation");
    case "music":
      return t("chatHistory.kindMusic");
    case "file":
      return t("chatHistory.kindFile");
    case "contact_card":
      return t("chatHistory.kindContactCard");
    case "chat_history":
      return t("chatHistory.kindChatHistory");
    case "mini_program":
      return t("chatHistory.kindMiniProgram");
    case "note":
      return t("chatHistory.kindNote");
    case "channels":
      return t("chatHistory.kindChannels");
    case "channels_live":
      return t("chatHistory.kindChannelsLive");
    case "sticker":
      return t("chatHistory.kindSticker");
    default:
      return t("chatHistory.kindOther");
  }
}

const clean = (value: string | undefined) =>
  value?.replace(/\s+/g, " ").trim() || undefined;

/**
 * One line for an item: a text item's text, otherwise its kind in brackets and, where it
 * has one, its title, such as `[File] notes.pdf`. Images, videos and stickers show only
 * their kind, as their titles are file names nobody chose.
 */
export function itemSummary(item: ChatHistoryItem): string {
  if (item.kind === "text")
    return clean(item.text) ?? clean(item.title) ?? "";
  const label = t("chatHistory.bracketed", { kind: itemKindName(item.kind) });
  const detail = ["image", "video", "voice", "sticker"].includes(item.kind)
    ? undefined
    : clean(item.title) ?? clean(item.text);
  return detail ? t("chatHistory.labelled", { label, detail }) : label;
}

/** Up to two initials of a sender's saved name, such as `MC` for `Mei Chen`. */
export function senderInitials(name: string | undefined): string {
  const words = clean(name)?.split(/[ _-]+/) ?? [];
  return words.map((word) => [...word][0] ?? "").join("").slice(0, 2).toUpperCase() || "?";
}

/** A card line: `Sender: summary`, or the summary alone when the sender is unknown. */
export function cardLine(item: ChatHistoryItem): string {
  const sender = clean(item.senderName);
  const text = itemSummary(item);
  return sender ? t("chatHistory.cardLine", { sender, text }) : text;
}

const sentDate = (item: ChatHistoryItem) => {
  const time = item.sentAt ? Date.parse(item.sentAt) : NaN;
  return Number.isFinite(time) ? new Date(time) : undefined;
};
const dayKey = (date: Date) => date.toLocaleDateString(formatLocale());

/** Whether the items were sent on more than one day, so each needs its date. */
export function spansDays(items: ChatHistoryItem[]): boolean {
  const days = items.map(sentDate).filter((d): d is Date => !!d).map(dayKey);
  return new Set(days).size > 1;
}

/** The days the items were sent, such as `Nov 14, 2023`, or null when none says. */
export function historyDates(items: ChatHistoryItem[]): string | null {
  const dates = items.map(sentDate).filter((d): d is Date => !!d);
  if (!dates.length) return null;
  const times = dates.map((d) => d.getTime());
  const format = (time: number) =>
    new Date(time).toLocaleDateString(formatLocale(), {
      year: "numeric",
      month: "short",
      day: "numeric",
    });
  const first = format(Math.min(...times));
  const last = format(Math.max(...times));
  return first === last ? first : t("chatHistory.dateRange", { first, last });
}

/**
 * When the item was sent: its time, with the date when the history spans days. The text the
 * sender's client wrote stands in when the history saved no time.
 */
export function itemTime(item: ChatHistoryItem, withDate: boolean): string {
  const date = sentDate(item);
  if (!date) return clean(item.sentAtText) ?? "";
  return date.toLocaleString(formatLocale(), {
    ...(withDate && { month: "short", day: "numeric" }),
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** A video's length as `m:ss`, or null when unknown. */
export function itemDuration(item: ChatHistoryItem): string | null {
  const seconds = item.durationSeconds;
  if (seconds === undefined || seconds < 0) return null;
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** The size the sender advertised for a file, or null when it gave none. */
export function itemSize(item: ChatHistoryItem): string | null {
  const bytes = Number(item.advertisedByteLength ?? NaN);
  return Number.isFinite(bytes) && bytes > 0 ? formatBytes(bytes) : null;
}

const usable = (asset: MediaAsset) =>
  asset.state === "available" || (asset.state === "pending" && canRetrieve(asset));

/**
 * The copy to show in the list: the thumbnail, or an image's full copy when there is no
 * thumbnail or it can't be had. When neither can, the thumbnail, so its state is what the row
 * says. A video's list row never fetches the video itself, only its thumbnail.
 */
export function itemPreviewAsset(
  assets: MediaAsset[],
  kind: ChatHistoryItemKind,
): MediaAsset | undefined {
  const thumbnail = assets.find((asset) => asset.variant === "thumbnail");
  if (kind === "video") return thumbnail;
  const full = itemFullAsset(assets);
  return (
    [thumbnail, full].find((asset) => asset && usable(asset)) ??
    thumbnail ??
    full
  );
}

/** The item's full copy: an image's original, a video or a file. */
export function itemFullAsset(assets: MediaAsset[]): MediaAsset | undefined {
  return assets.find((asset) => asset.variant !== "thumbnail");
}

/**
 * What a copy that can't be shown says: still loading, never offered, expired, failed or
 * not supported. Null for a copy that is available or can still be fetched.
 */
export function itemMediaProblem(
  asset: MediaAsset | undefined,
  loaded: boolean,
): string | null {
  if (!loaded) return null;
  if (!asset) return t("chatHistory.mediaNotOffered");
  switch (asset.state) {
    case "available":
    case "pending":
      return null;
    case "expired":
      return t("chatHistory.mediaExpired");
    case "unsupported":
      return t("chatHistory.mediaUnsupported");
    default:
      return t("chatHistory.mediaFailed");
  }
}
