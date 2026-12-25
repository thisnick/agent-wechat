import { NativeApiError, type NativeContact, type NativeContactLabel, type OwnProfileRegion, type TextStatusVisibility } from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { readableError } from "../session.ts";

export const MAX_PROFILE_IMAGE_BYTES = 10 * 1024 * 1024;
export const MAX_AVATAR_CROP_EDGE = 2560;
export const MAX_NICKNAME_BYTES = 64;
export const MAX_REGION_PART_BYTES = 64;
export const MAX_SIGNATURE_UNITS = 60;
export const MAX_PAT_SUFFIX_BYTES = 16;
export const MAX_STATUS_TEXT_UNITS = 2000;
export const MAX_STATUS_CUSTOM_LABEL_UNITS = 32;
export const CUSTOM_STATUS_ICON_ID = "userdefine";

const encoder = new TextEncoder();

/** UTF-8 byte length of a string (used for nickname and Tickle limits). */
export function utf8ByteLength(value: string): number {
  return encoder.encode(value).byteLength;
}

/** Half-width character units (ASCII = 1, non-ASCII = 2; WeChat signature limit is 60). */
export function halfWidthUnits(value: string): number {
  let units = 0;
  for (const ch of value) {
    units += (ch.codePointAt(0) ?? 0) > 127 ? 2 : 1;
  }
  return units;
}

/** Joins non-empty region parts with a middle dot. */
export function formatProfileRegion(region: OwnProfileRegion): string {
  return [region.country, region.province, region.city]
    .map((part) => part.trim())
    .filter(Boolean)
    .join(" · ");
}

/** Maps a stored WeChat cover offset (-10000..10000) to CSS object-position vertical percentage (0..100). */
export function coverOffsetPercent(offset: number): number {
  const clamped = Math.max(-10000, Math.min(10000, Number.isFinite(offset) ? offset : 0));
  return Math.round(((clamped / 10000) * 0.5 + 0.5) * 100);
}

/** Local image preparation/cropping error whose message is already user-facing. */
export class ProfileImageError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ProfileImageError";
  }
}

/** Human-readable error text for personal profile reads, edits, uploads and QR code actions. */
export function readableProfileError(error: unknown): string {
  if (error instanceof ProfileImageError) {
    return error.message;
  }
  if (error instanceof NativeApiError) {
    switch (error.code) {
      case "gender_cannot_be_cleared":
        return t("me.errGenderCannotClear");
      case "invalid_own_profile_field":
        return t("me.errInvalidField");
      case "invalid_own_profile_image":
        return t("me.errInvalidImage");
      case "image_size_limit":
        return t("me.errImageTooLarge");
      case "no_own_profile_change":
        return t("me.errNoChange");
      case "own_avatar_not_set":
        return t("me.errAvatarNotSet");
      case "own_avatar_upload_failed":
        return t("me.errAvatarUploadFailed");
      case "own_cover_not_set":
        return t("me.errCoverNotSet");
      case "own_cover_upload_failed":
        return t("me.errCoverUploadFailed");
      case "own_profile_unavailable":
        return t("me.errProfileUnavailable");
      case "own_profile_update_rejected":
        return t("me.errUpdateRejected");
      case "own_qr_code_unavailable":
        return t("me.errQrUnavailable");
      case "invalid_text_status":
        return t("me.errInvalidTextStatus");
      case "text_status_rejected":
        return t("me.errTextStatusRejected");
      case "text_status_uncertain":
        return t("me.errTextStatusUncertain");
      default:
        break;
    }
  }
  return readableError(error);
}

/** Generates a fresh idempotency key for a new personal text-status publish attempt. */
export function freshStatusKey(): string {
  return typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : `status-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

/** Builds a typed `TextStatusVisibility` payload from picker state. */
export function buildStatusVisibility(kind: TextStatusVisibility["kind"], users: string[], labelIds: number[]): TextStatusVisibility {
  if (kind === "everyone") return { kind: "everyone" };
  if (kind === "only_me") return { kind: "only_me" };
  if (kind === "visible_to") return { kind: "visible_to", users, labelIds };
  return { kind: "hidden_from", users, labelIds };
}

/** Human-readable audience summary for a 24-hour personal status. */
export function describeStatusVisibility(
  visibility: TextStatusVisibility,
  contacts: readonly NativeContact[] = [],
  labels: readonly NativeContactLabel[] = [],
): string {
  if (visibility.kind === "everyone") return t("me.statusAudienceEveryone");
  if (visibility.kind === "only_me") return t("me.statusAudienceOnlyMe");
  const contactNames = new Map(
    contacts.map((contact) => [contact.id, contact.displayName?.trim() || contact.nickname?.trim() || contact.username || contact.id]),
  );
  const labelNames = new Map(labels.map((label) => [label.id, label.name]));
  const items: string[] = [
    ...visibility.users.map((userId) => contactNames.get(userId) ?? userId),
    ...visibility.labelIds.map((labelId) => t("me.statusAudienceLabelPrefix", { name: labelNames.get(labelId) ?? String(labelId) })),
  ];
  const list = items.join(", ");
  return visibility.kind === "visible_to" ? t("me.statusAudienceVisibleTo", { list }) : t("me.statusAudienceHiddenFrom", { list });
}

/** Download filename for the account's own QR code image. */
export function ownQrFilename(name: string, contentType: string): string {
  const safe = name
    .trim()
    .replace(/[^a-zA-Z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  const ext = contentType.includes("jpeg") || contentType.includes("jpg") ? "jpg" : "png";
  return `wechat-qr-${safe || "me"}.${ext}`;
}

/**
 * Computes the square avatar crop output edge in pixels: matches the framed
 * source selection (`min(naturalWidth, naturalHeight) / zoom`), never enlarges
 * smaller selections, and caps at `maxEdge` (2560 px).
 */
export function avatarCropEdge(naturalWidth: number, naturalHeight: number, zoom: number, maxEdge = MAX_AVATAR_CROP_EDGE): number {
  const safeZoom = Number.isFinite(zoom) && zoom > 0 ? zoom : 1;
  const selected = Math.max(1, Math.floor(Math.min(naturalWidth, naturalHeight) / safeZoom));
  return Math.min(selected, maxEdge);
}

/**
 * Renders the currently framed portion of `image` onto an offscreen canvas and encodes an image without source metadata.
 * `panX` and `panY` are stage-pixel offsets from center; `stageWidth`/`stageHeight` are the viewport dimensions.
 */
export async function renderCroppedImage(
  image: HTMLImageElement,
  options: {
    format: "image/jpeg" | "image/png";
    stageWidth: number;
    stageHeight: number;
    outputWidth: number;
    outputHeight: number;
    zoom: number;
    panX: number;
    panY: number;
  },
): Promise<Blob> {
  const { stageWidth, stageHeight, outputWidth, outputHeight, zoom, panX, panY } = options;
  const natW = image.naturalWidth;
  const natH = image.naturalHeight;
  if (!natW || !natH) throw new ProfileImageError(t("me.errInvalidImage"));

  const baseScale = Math.max(stageWidth / natW, stageHeight / natH);
  const displayScale = baseScale * zoom;
  const drawnW = natW * displayScale;
  const drawnH = natH * displayScale;

  const leftInStage = (stageWidth - drawnW) / 2 + panX;
  const topInStage = (stageHeight - drawnH) / 2 + panY;

  const canvas = document.createElement("canvas");
  canvas.width = outputWidth;
  canvas.height = outputHeight;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new ProfileImageError(t("me.errInvalidImage"));

  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, outputWidth, outputHeight);
  const scaleX = outputWidth / stageWidth;
  const scaleY = outputHeight / stageHeight;
  ctx.drawImage(image, leftInStage * scaleX, topInStage * scaleY, drawnW * scaleX, drawnH * scaleY);

  const encode = (type: string) => new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, type, 0.9));
  let blob = await encode(options.format);
  if (options.format === "image/png" && (!blob || blob.size > MAX_PROFILE_IMAGE_BYTES)) {
    blob = await encode("image/jpeg");
  }
  if (!blob) throw new ProfileImageError(t("me.errInvalidImage"));
  if (blob.size > MAX_PROFILE_IMAGE_BYTES) throw new ProfileImageError(t("me.errImageTooLarge"));
  return blob;
}
