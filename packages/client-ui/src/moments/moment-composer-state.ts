import {
  NATIVE_MAX_SOURCE_BYTES,
  WECHAT_APP_SUBTYPE,
  WECHAT_MESSAGE_TYPE,
  type Favorite,
  type MomentContent,
  type MomentCover,
  type MomentPostRequest,
  type MomentVisibility,
  type NativeMessage,
} from "@agent-wechat/shared";
import { isArticleLink } from "../article-reader.ts";
import { t } from "../i18n.ts";
import { sharedLinkTarget } from "../shared-link-target.ts";

/** Maximum number of photos in one Moments post (`MAX_POST_PHOTOS`). */
export const MAX_MOMENT_PHOTOS = 9;
/** Maximum source file size for a Moments photo or cover image (64 MiB, matching `MAX_PHOTO_SOURCE_BYTES`). */
export const MAX_MOMENT_PHOTO_BYTES = 64 * 1024 * 1024;
/** Minimum video length in seconds (strictly greater than 1s, matching daemon validation). */
export const MIN_MOMENT_VIDEO_SECONDS = 1;
/** Maximum video length in seconds (inclusive, matching daemon validation). */
export const MAX_MOMENT_VIDEO_SECONDS = 30;
/** Maximum number of friends mentioned in one Moments post (`MAX_POST_MENTIONS`). */
export const MAX_MOMENT_MENTIONS = 10;
/** Maximum UTF-8 byte length of post text (`MAX_POST_TEXT_BYTES`). */
export const MAX_MOMENT_TEXT_BYTES = 64 * 1024;
/** Maximum number of items allowed in a Favorites note payload. */
const MAX_MOMENT_NOTE_ITEMS = 200;
const ARTICLE_HOST = "mp.weixin.qq.com";

export const MOMENT_COMPOSER_KINDS = ["text", "images", "video", "link", "article"] as const;
export type MomentComposerKind = (typeof MOMENT_COMPOSER_KINDS)[number];
export type MomentVisibilityKind = MomentVisibility["kind"];

export type MomentComposerPhoto = {
  id: string;
  file: File;
  previewUrl: string;
  name: string;
  size: number;
};

export type MomentComposerVideo = {
  file: File;
  previewUrl: string;
  name: string;
  size: number;
  durationSeconds: number | null;
  checking: boolean;
  durationError: string | null;
};

export type MomentComposerCover =
  | { mode: "none" }
  | { mode: "url"; url: string }
  | { mode: "file"; file: File; previewUrl: string; name: string; size: number };

export type MomentComposerPrefill = {
  kind?: MomentComposerKind;
  text?: string;
  title?: string;
  url?: string;
  accountName?: string;
  account?: string;
  coverUrl?: string;
  visibility?: MomentVisibility;
  mentions?: string[];
  advancedJson?: string;
  fromShare?: boolean;
};

export type MomentComposerDraft = {
  kind: MomentComposerKind;
  text: string;
  photos: MomentComposerPhoto[];
  video: MomentComposerVideo | null;
  title: string;
  url: string;
  accountName: string;
  account: string;
  cover: MomentComposerCover;
  visibilityKind: MomentVisibilityKind;
  visibilityUsers: string[];
  visibilityLabelIds: number[];
  mentions: string[];
  advancedOpen: boolean;
  advancedJson: string;
  fromShare: boolean;
};

export type VideoDurationCheck = { ok: true; durationSeconds: number | null } | { ok: false; reason: "too_short" | "too_long"; message: string };

/** Create an initial composer draft, optionally seeded from a launch trigger or Share-to-Moments prefill. */
export function createComposerDraft(prefill?: MomentComposerPrefill): MomentComposerDraft {
  const vis = prefill?.visibility;
  const visibilityKind: MomentVisibilityKind = vis?.kind ?? "everyone";
  const visibilityUsers = vis && (vis.kind === "visible_to" || vis.kind === "hidden_from") ? [...new Set(vis.users)] : [];
  const visibilityLabelIds = vis && (vis.kind === "visible_to" || vis.kind === "hidden_from") ? [...new Set(vis.labelIds)] : [];
  const mentions = visibilityKind === "only_me" ? [] : [...new Set(prefill?.mentions ?? [])].slice(0, MAX_MOMENT_MENTIONS);
  const cover: MomentComposerCover = prefill?.coverUrl?.trim() ? { mode: "url", url: prefill.coverUrl.trim() } : { mode: "none" };
  return {
    kind: prefill?.kind ?? "text",
    text: prefill?.text ?? "",
    photos: [],
    video: null,
    title: prefill?.title ?? "",
    url: prefill?.url ?? "",
    accountName: prefill?.accountName ?? "",
    account: prefill?.account ?? "",
    cover,
    visibilityKind,
    visibilityUsers,
    visibilityLabelIds,
    mentions,
    advancedOpen: Boolean(prefill?.advancedJson?.trim()),
    advancedJson: prefill?.advancedJson ?? "",
    fromShare: prefill?.fromShare === true,
  };
}

/** Whether closing the composer should confirm discarding unsaved content. */
export function isComposerDraftDirty(draft: MomentComposerDraft): boolean {
  if (draft.text.trim().length > 0) return true;
  if (draft.photos.length > 0 || draft.video !== null) return true;
  if (draft.title.trim().length > 0 || draft.url.trim().length > 0 || draft.accountName.trim().length > 0) return true;
  if (draft.cover.mode === "file" || (draft.cover.mode === "url" && draft.cover.url.trim().length > 0)) return true;
  if (draft.advancedJson.trim().length > 0) return true;
  return false;
}

/** Normalize line endings (`\r\n` / `\r` -> `\n`) and check text length & disallowed control characters. */
export function normalizeMomentText(raw: string): { ok: true; text: string } | { ok: false; error: string } {
  const text = raw.replace(/\r\n?/g, "\n");
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if ((code < 0x20 || code === 0x7f) && code !== 0x0a && code !== 0x09) {
      return { ok: false, error: t("moments.errorInvalidPost") };
    }
  }
  if (new TextEncoder().encode(text).length > MAX_MOMENT_TEXT_BYTES) {
    return { ok: false, error: t("moments.textTooLong") };
  }
  return { ok: true, text };
}

/**
 * Validate a Moments video duration (`> 1` and `<= 30` seconds, matching daemon preparation).
 * When the webview cannot decode the codec (e.g. HEVC `.mov` on WebKitGTK), `durationSeconds`
 * is `null` and submission stays allowed so the daemon can probe and validate with FFprobe.
 */
export function validateVideoDuration(durationSeconds: number | null | undefined): VideoDurationCheck {
  if (typeof durationSeconds !== "number" || !Number.isFinite(durationSeconds) || durationSeconds <= 0) {
    return { ok: true, durationSeconds: null };
  }
  if (durationSeconds > MAX_MOMENT_VIDEO_SECONDS) {
    return { ok: false, reason: "too_long", message: t("moments.videoTooLong") };
  }
  if (durationSeconds <= MIN_MOMENT_VIDEO_SECONDS) {
    return { ok: false, reason: "too_short", message: t("moments.videoTooShort") };
  }
  return { ok: true, durationSeconds };
}

/** Toggle a friend in the mentions list, enforcing the 10-friend cap and deduplication. */
export function toggleMention(current: readonly string[], userId: string): { next: string[]; limitReached: boolean } {
  if (current.includes(userId)) {
    return { next: current.filter((item) => item !== userId), limitReached: false };
  }
  if (current.length >= MAX_MOMENT_MENTIONS) {
    return { next: [...current], limitReached: true };
  }
  return { next: [...current, userId], limitReached: false };
}

/** Append selected photos while enforcing the 9-photo limit; rejected entries are returned for URL cleanup. */
export function addComposerPhotos(
  existing: readonly MomentComposerPhoto[],
  incoming: readonly MomentComposerPhoto[],
): { next: MomentComposerPhoto[]; rejected: MomentComposerPhoto[]; truncated: number; oversized: number } {
  const remaining = Math.max(0, MAX_MOMENT_PHOTOS - existing.length);
  const accepted: MomentComposerPhoto[] = [];
  const rejected: MomentComposerPhoto[] = [];
  let oversized = 0;
  let truncated = 0;
  for (const photo of incoming) {
    if (photo.size <= 0 || photo.size > MAX_MOMENT_PHOTO_BYTES) {
      oversized += 1;
      rejected.push(photo);
      continue;
    }
    if (accepted.length >= remaining) {
      truncated += 1;
      rejected.push(photo);
      continue;
    }
    accepted.push(photo);
  }
  return { next: [...existing, ...accepted], rejected, truncated, oversized };
}

/** Sanitize a filename for `POST /uploads` (non-empty, `<= 255` chars, no slashes or line breaks). */
export function sanitizeUploadFilename(name: string, fallback: string): string {
  const cleaned = name
    .replace(/[\r\n/\\]/g, "_")
    .trim()
    .slice(0, 255);
  return cleaned || fallback;
}

/** Whether a string is a valid ordinary WeChat identity (`1..=256`, no whitespace or control characters). */
function isOrdinaryIdentity(value: unknown): value is string {
  if (typeof value !== "string" || value.length === 0 || value.length > 256) return false;
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x20 || code === 0x7f) return false;
  }
  return true;
}

/** Build the exact `MomentVisibility` payload from draft state. */
export function buildComposerVisibility(
  draft: Pick<MomentComposerDraft, "visibilityKind" | "visibilityUsers" | "visibilityLabelIds">,
): { ok: true; visibility?: MomentVisibility } | { ok: false; error: string } {
  switch (draft.visibilityKind) {
    case "everyone":
      return { ok: true, visibility: undefined };
    case "only_me":
      return { ok: true, visibility: { kind: "only_me" } };
    case "visible_to":
    case "hidden_from": {
      const users = [...new Set(draft.visibilityUsers.filter(isOrdinaryIdentity))];
      const labelIds = [...new Set(draft.visibilityLabelIds.filter((id) => Number.isInteger(id) && id > 0))];
      if (users.length === 0 && labelIds.length === 0) {
        return { ok: false, error: t("moments.visibilityAudienceRequired") };
      }
      return {
        ok: true,
        visibility: {
          kind: draft.visibilityKind,
          users,
          labelIds,
        },
      };
    }
  }
}

/** Check whether the composer is currently in active Advanced JSON override mode. */
export function isAdvancedPayloadActive(draft: Pick<MomentComposerDraft, "advancedOpen" | "advancedJson">): boolean {
  return draft.advancedOpen && draft.advancedJson.trim().length > 0;
}

/** Validate the composer draft before uploading media or submitting. */
export function validateComposerDraft(
  draft: MomentComposerDraft,
): { ok: true; mode: "standard" } | { ok: true; mode: "advanced"; request: MomentPostRequest } | { ok: false; error: string } {
  if (isAdvancedPayloadActive(draft)) {
    const parsed = parseAdvancedMomentPayload(draft.advancedJson);
    if (!parsed.ok) return parsed;
    return { ok: true, mode: "advanced", request: parsed.request };
  }

  const normalizedText = normalizeMomentText(draft.text);
  if (!normalizedText.ok) return normalizedText;

  const vis = buildComposerVisibility(draft);
  if (!vis.ok) return vis;

  if (draft.visibilityKind !== "only_me" && draft.mentions.length > MAX_MOMENT_MENTIONS) {
    return { ok: false, error: t("moments.mentionsMaxReached", { max: MAX_MOMENT_MENTIONS }) };
  }

  switch (draft.kind) {
    case "text":
      if (!normalizedText.text.trim()) return { ok: false, error: t("moments.textRequired") };
      return { ok: true, mode: "standard" };
    case "images":
      if (draft.photos.length === 0) return { ok: false, error: t("moments.composerPhotosRequired") };
      if (draft.photos.length > MAX_MOMENT_PHOTOS) {
        return { ok: false, error: t("moments.composerPhotosTooMany", { max: MAX_MOMENT_PHOTOS }) };
      }
      return { ok: true, mode: "standard" };
    case "video":
      if (!draft.video) return { ok: false, error: t("moments.composerVideoRequired") };
      if (draft.video.size <= 0 || draft.video.size > NATIVE_MAX_SOURCE_BYTES) {
        return { ok: false, error: t("moments.fileTooLarge") };
      }
      if (draft.video.checking) return { ok: false, error: t("moments.composerVideoChecking") };
      if (draft.video.durationError) return { ok: false, error: draft.video.durationError };
      {
        const duration = validateVideoDuration(draft.video.durationSeconds);
        if (!duration.ok) return { ok: false, error: duration.message };
      }
      return { ok: true, mode: "standard" };
    case "link":
    case "article": {
      if (!draft.title.trim()) return { ok: false, error: t("moments.composerTitleRequired") };
      if (!sharedLinkTarget(draft.url.trim())) return { ok: false, error: t("moments.composerUrlInvalid") };
      if (draft.cover.mode === "url" && draft.cover.url.trim() && !sharedLinkTarget(draft.cover.url.trim())) {
        return { ok: false, error: t("moments.composerCoverUrlInvalid") };
      }
      if (draft.cover.mode === "file" && (draft.cover.size <= 0 || draft.cover.size > MAX_MOMENT_PHOTO_BYTES)) {
        return { ok: false, error: t("moments.fileTooLarge") };
      }
      return { ok: true, mode: "standard" };
    }
  }
}

/**
 * Active field validation error to show inline while editing (without nagging
 * about required fields the user has not yet filled in).
 */
export function liveComposerValidationError(draft: MomentComposerDraft): string {
  if (isAdvancedPayloadActive(draft)) {
    const parsed = parseAdvancedMomentPayload(draft.advancedJson);
    return parsed.ok ? "" : parsed.error;
  }

  const normalizedText = normalizeMomentText(draft.text);
  if (!normalizedText.ok) return normalizedText.error;

  const vis = buildComposerVisibility(draft);
  if (!vis.ok) return vis.error;

  if (draft.visibilityKind !== "only_me" && draft.mentions.length > MAX_MOMENT_MENTIONS) {
    return t("moments.mentionsMaxReached", { max: MAX_MOMENT_MENTIONS });
  }

  if (draft.kind === "video" && draft.video) {
    if (draft.video.size <= 0 || draft.video.size > NATIVE_MAX_SOURCE_BYTES) return t("moments.fileTooLarge");
    if (!draft.video.checking && draft.video.durationError) return draft.video.durationError;
  }

  if (draft.kind === "link" || draft.kind === "article") {
    if (draft.url.trim().length > 0 && !sharedLinkTarget(draft.url.trim())) {
      return t("moments.composerUrlInvalid");
    }
    if (draft.cover.mode === "url" && draft.cover.url.trim().length > 0 && !sharedLinkTarget(draft.cover.url.trim())) {
      return t("moments.composerCoverUrlInvalid");
    }
    if (draft.cover.mode === "file" && (draft.cover.size <= 0 || draft.cover.size > MAX_MOMENT_PHOTO_BYTES)) {
      return t("moments.fileTooLarge");
    }
  }

  return "";
}

/** Build the final `MomentPostRequest` after any staged uploads have succeeded. */
export function buildMomentPostRequest(
  draft: MomentComposerDraft,
  uploaded: { photoSources?: readonly string[]; videoSource?: string; coverSource?: string } = {},
): { ok: true; request: MomentPostRequest } | { ok: false; error: string } {
  const checked = validateComposerDraft(draft);
  if (!checked.ok) return checked;
  if (checked.mode === "advanced") return { ok: true, request: checked.request };

  const normalized = normalizeMomentText(draft.text);
  if (!normalized.ok) return normalized;
  const text = normalized.text;
  const vis = buildComposerVisibility(draft);
  if (!vis.ok) return vis;

  const mentions = draft.visibilityKind === "only_me" ? [] : [...new Set(draft.mentions.filter(isOrdinaryIdentity))].slice(0, MAX_MOMENT_MENTIONS);

  let content: MomentContent;
  switch (draft.kind) {
    case "text":
      content = { kind: "text", text };
      break;
    case "images": {
      const sources = [...(uploaded.photoSources ?? [])];
      if (sources.length < 1 || sources.length > MAX_MOMENT_PHOTOS) {
        return { ok: false, error: t("moments.composerPhotosRequired") };
      }
      content = { kind: "images", ...(text ? { text } : {}), sources };
      break;
    }
    case "video": {
      if (!uploaded.videoSource) return { ok: false, error: t("moments.composerVideoRequired") };
      content = { kind: "video", ...(text ? { text } : {}), source: uploaded.videoSource };
      break;
    }
    case "link": {
      const cover = buildCover(draft.cover, uploaded.coverSource);
      const target = sharedLinkTarget(draft.url.trim());
      if (!target) return { ok: false, error: t("moments.composerUrlInvalid") };
      content = {
        kind: "link",
        ...(text ? { text } : {}),
        title: draft.title.trim(),
        url: target.href,
        ...(cover ? { cover } : {}),
      };
      break;
    }
    case "article": {
      const cover = buildCover(draft.cover, uploaded.coverSource);
      const target = sharedLinkTarget(draft.url.trim());
      if (!target) return { ok: false, error: t("moments.composerUrlInvalid") };
      const accountName = draft.accountName.trim();
      const account = draft.account.trim();
      content = {
        kind: "article",
        ...(text ? { text } : {}),
        title: draft.title.trim(),
        url: target.href,
        ...(account ? { account } : {}),
        ...(accountName ? { accountName } : {}),
        ...(cover ? { cover } : {}),
      };
      break;
    }
  }

  return {
    ok: true,
    request: {
      content,
      ...(vis.visibility ? { visibility: vis.visibility } : {}),
      ...(mentions.length > 0 ? { mentions } : {}),
    },
  };
}

function buildCover(cover: MomentComposerCover, uploadedSource?: string): MomentCover | undefined {
  if (cover.mode === "file" && uploadedSource) return { source: uploadedSource };
  if (cover.mode === "url") {
    const target = sharedLinkTarget(cover.url.trim());
    if (target) return { url: target.href };
  }
  return undefined;
}

function validateCoverObject(value: unknown, fieldName: string, required = false): string | null {
  if (value === undefined) return required ? `${fieldName} is required` : null;
  if (!value || typeof value !== "object" || Array.isArray(value)) return `${fieldName} must be an object`;
  const cover = value as Record<string, unknown>;
  for (const key of Object.keys(cover)) {
    if (key !== "source" && key !== "url") return `Unknown field ${fieldName}.${key}`;
  }
  const hasSource = typeof cover.source === "string" && cover.source.length > 0;
  const hasUrl = typeof cover.url === "string" && cover.url.length > 0;
  if (hasSource === hasUrl) return `${fieldName} must set either source or url`;
  if (hasUrl && !sharedLinkTarget(cover.url as string)) return `${fieldName}.url must be http:// or https://`;
  return null;
}

function validateAdvancedContent(content: Record<string, unknown>): string | null {
  const kind = content.kind;
  if (typeof kind !== "string") return "content.kind is required";
  if (content.text !== undefined) {
    if (typeof content.text !== "string") return "content.text must be a string";
    const checked = normalizeMomentText(content.text);
    if (!checked.ok) return checked.error;
  }
  switch (kind) {
    case "text":
      return typeof content.text === "string" && content.text.trim().length > 0 ? null : "text post requires non-empty content.text";
    case "images":
      return Array.isArray(content.sources) &&
        content.sources.length >= 1 &&
        content.sources.length <= MAX_MOMENT_PHOTOS &&
        content.sources.every((item) => typeof item === "string" && item.length > 0)
        ? null
        : "images post requires 1–9 upload source IDs";
    case "video":
      return typeof content.source === "string" && content.source.length > 0 ? null : "video post requires content.source";
    case "link":
    case "article": {
      if (typeof content.title !== "string" || !content.title.trim()) return `${kind} requires content.title`;
      if (typeof content.url !== "string" || !sharedLinkTarget(content.url)) return `${kind} requires a valid http:// or https:// content.url`;
      const coverErr = validateCoverObject(content.cover, "content.cover");
      if (coverErr) return coverErr;
      if (kind === "article" && content.photoSet !== undefined) {
        if (!content.photoSet || typeof content.photoSet !== "object" || Array.isArray(content.photoSet)) return "content.photoSet must be an object";
        const set = content.photoSet as Record<string, unknown>;
        if (!Number.isInteger(set.count) || (set.count as number) < 1) return "content.photoSet.count must be >= 1";
        const setCoverErr = validateCoverObject(set.cover, "content.photoSet.cover", true);
        if (setCoverErr) return setCoverErr;
      }
      return null;
    }
    case "channels_video":
      if (typeof content.objectId !== "string" || !content.objectId) return "channels_video requires content.objectId";
      if (typeof content.objectNonceId !== "string" || !content.objectNonceId) return "channels_video requires content.objectNonceId";
      return null;
    case "channels_live":
      for (const req of ["liveId", "username", "objectId", "nonceId"] as const) {
        if (typeof content[req] !== "string" || !(content[req] as string)) return `channels_live requires content.${req}`;
      }
      return null;
    case "lite_app": {
      if (typeof content.title !== "string" || !content.title.trim()) return "lite_app requires content.title";
      if (typeof content.liteAppId !== "string" || !content.liteAppId) return "lite_app requires content.liteAppId";
      if (content.url !== undefined && (typeof content.url !== "string" || !sharedLinkTarget(content.url)))
        return "lite_app content.url must be http:// or https://";
      return validateCoverObject(content.cover, "content.cover");
    }
    case "note": {
      if (typeof content.title !== "string" || !content.title.trim()) return "note requires content.title";
      if (!Number.isInteger(content.favoriteId) || (content.favoriteId as number) < 0) return "note requires non-negative integer content.favoriteId";
      if (!Array.isArray(content.items) || content.items.length > MAX_MOMENT_NOTE_ITEMS)
        return `note requires content.items array (at most ${MAX_MOMENT_NOTE_ITEMS})`;
      return validateCoverObject(content.cover, "content.cover");
    }
    default:
      return `Unsupported content.kind "${kind}"`;
  }
}

function validateAdvancedVisibility(value: unknown): string | null {
  if (value === undefined) return null;
  if (!value || typeof value !== "object" || Array.isArray(value)) return "visibility must be an object";
  const vis = value as Record<string, unknown>;
  if (vis.kind === "everyone" || vis.kind === "only_me") {
    return Object.keys(vis).length === 1 ? null : `visibility.${vis.kind} takes no extra fields`;
  }
  if (vis.kind === "visible_to" || vis.kind === "hidden_from") {
    for (const key of Object.keys(vis)) {
      if (key !== "kind" && key !== "users" && key !== "labelIds") return `Unknown field visibility.${key}`;
    }
    const users = vis.users ?? [];
    const labelIds = vis.labelIds ?? [];
    if (!Array.isArray(users) || !users.every(isOrdinaryIdentity)) return "visibility.users must be an array of valid WeChat IDs";
    if (!Array.isArray(labelIds) || !labelIds.every((id) => Number.isInteger(id) && (id as number) > 0)) {
      return "visibility.labelIds must be an array of positive integer label IDs";
    }
    if (users.length === 0 && labelIds.length === 0) return `visibility.${vis.kind} requires at least one user or labelId`;
    return null;
  }
  return 'visibility.kind must be "everyone", "only_me", "visible_to", or "hidden_from"';
}

/** Parse and validate a raw JSON `MomentPostRequest` pasted in the Advanced payload disclosure. */
export function parseAdvancedMomentPayload(raw: string): { ok: true; request: MomentPostRequest } | { ok: false; error: string } {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { ok: false, error: t("moments.composerAdvancedInvalidJson") };
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: "top-level value must be a JSON object" }) };
  }
  const obj = parsed as Record<string, unknown>;
  for (const key of Object.keys(obj)) {
    if (key !== "content" && key !== "visibility" && key !== "mentions") {
      return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: `unknown field "${key}"` }) };
    }
  }
  if (!obj.content || typeof obj.content !== "object" || Array.isArray(obj.content)) {
    return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: "content object is required" }) };
  }
  const contentErr = validateAdvancedContent(obj.content as Record<string, unknown>);
  if (contentErr) return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: contentErr }) };

  const visErr = validateAdvancedVisibility(obj.visibility);
  if (visErr) return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: visErr }) };

  if (obj.mentions !== undefined) {
    if (!Array.isArray(obj.mentions) || !obj.mentions.every(isOrdinaryIdentity)) {
      return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: "mentions must be an array of WeChat IDs" }) };
    }
    if (obj.mentions.length > MAX_MOMENT_MENTIONS) {
      return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: `at most ${MAX_MOMENT_MENTIONS} mentions allowed` }) };
    }
    if (new Set(obj.mentions).size !== obj.mentions.length) {
      return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: "duplicate mentions are not allowed" }) };
    }
    const visKind = (obj.visibility as { kind?: string } | undefined)?.kind;
    if (visKind === "only_me" && obj.mentions.length > 0) {
      return { ok: false, error: t("moments.composerAdvancedInvalidPayload", { reason: "mentions are not allowed with only_me visibility" }) };
    }
  }

  return { ok: true, request: parsed as MomentPostRequest };
}

/** Whether a URL points to an Official Account article (`mp.weixin.qq.com`). */
export function isOfficialAccountArticleUrl(url: string | null | undefined): boolean {
  if (!url) return false;
  try {
    const parsed = new URL(url);
    return ["http:", "https:"].includes(parsed.protocol) && parsed.hostname === ARTICLE_HOST && !parsed.port && !parsed.username && !parsed.password;
  } catch {
    return false;
  }
}

/**
 * Whether a saved chat message can be shared to Moments: non-recalled shared link or
 * Official Account article (`type === APP`, `appMessageType === LINK`, valid http/https URL).
 */
export function canShareMessageToMoments(message: Pick<NativeMessage, "type" | "appMessageType" | "link" | "recall">): boolean {
  if (message.recall) return false;
  if (message.type !== WECHAT_MESSAGE_TYPE.APP) return false;
  if (message.appMessageType !== WECHAT_APP_SUBTYPE.LINK) return false;
  if (message.link?.music) return false;
  return Boolean(sharedLinkTarget(message.link?.url ?? null));
}

/** Build a `MomentComposerPrefill` from a chat link or Official Account article message. */
export function prefillFromMessage(message: Pick<NativeMessage, "type" | "appMessageType" | "link" | "recall">): MomentComposerPrefill | null {
  if (!canShareMessageToMoments(message)) return null;
  const target = sharedLinkTarget(message.link?.url ?? null);
  if (!target) return null;
  const article = isArticleLink(message);
  const title = message.link?.title?.trim() || target.host;
  const accountName = article ? message.link?.sourceName?.trim() || undefined : undefined;
  return {
    kind: article ? "article" : "link",
    title,
    url: target.href,
    ...(accountName ? { accountName } : {}),
    fromShare: true,
  };
}

/** Whether a saved Favorite item can be shared to Moments (complete link/article item with valid URL). */
export function canShareFavoriteToMoments(favorite: Pick<Favorite, "type" | "status" | "link">): boolean {
  if (favorite.status !== "complete" || favorite.type !== "link") return false;
  return Boolean(sharedLinkTarget(favorite.link?.url ?? null));
}

/** Build a `MomentComposerPrefill` from a saved Favorite link/article item. */
export function prefillFromFavorite(favorite: Pick<Favorite, "type" | "status" | "title" | "link">): MomentComposerPrefill | null {
  if (!canShareFavoriteToMoments(favorite)) return null;
  const target = sharedLinkTarget(favorite.link?.url ?? null);
  if (!target) return null;
  const article = isOfficialAccountArticleUrl(target.href);
  const title = favorite.link?.title?.trim() || favorite.title?.trim() || target.host;
  return {
    kind: article ? "article" : "link",
    title,
    url: target.href,
    fromShare: true,
  };
}

/** Concise human summary stored on a durable `moment_post` receipt (never storing file bytes). */
export function summarizeMomentPostRequest(request: MomentPostRequest): string {
  const text = request.content.text?.trim();
  if (text) return text.slice(0, 80);
  if ("title" in request.content && typeof request.content.title === "string" && request.content.title.trim()) {
    return request.content.title.trim().slice(0, 80);
  }
  switch (request.content.kind) {
    case "images":
      return t("moments.photoCount", { count: request.content.sources.length });
    case "video":
      return t("moments.composerKindVideo");
    default:
      return t("moments.composerTitle");
  }
}
