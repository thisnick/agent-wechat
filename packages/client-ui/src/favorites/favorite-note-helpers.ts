import {
  NATIVE_MAX_SOURCE_BYTES,
  NativeApiError,
  type Favorite,
  type FavoriteDataItem,
  type FavoriteNoteBlock,
  type FavoriteNoteChange,
  type FavoriteNoteInput,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { readableError } from "../session.ts";
import {
  NOTE_LINE_MAX_CHARS,
  NOTE_MAX_CHARS,
  NOTE_MEDIA_LIMIT,
  type NoteValidationError,
  noteBodyText,
  noteEditableAttachments,
  validateFavoriteNote,
} from "./favorites-helpers.ts";

export const NOTE_FILE_MAX_BYTES = NATIVE_MAX_SOURCE_BYTES;
export type NoteUploadMediaKind = "image" | "video" | "file";
export type RichNoteValidationError = NoteValidationError | "too_many_attachments";

export type NoteDraftAttachment =
  | {
      kind: "existing";
      key: string;
      dataId: string;
      item: FavoriteDataItem;
    }
  | {
      kind: "new";
      key: string;
      mediaKind: NoteUploadMediaKind;
      file: File;
      name: string;
      size: number;
      contentType: string;
      previewUrl: string | null;
    };

export type ResolvedNoteAttachment = { kind: "existing"; dataId: string } | { kind: NoteUploadMediaKind; sourceId: string };

/** Normalize line endings so CRLF/CR differences do not trigger false dirty state. */
export function normalizeNoteText(text: string): string {
  return text.replace(/\r\n?/g, "\n");
}

/** True when the user's draft differs from the initial note text after line-ending normalization. */
export function isNoteTextChanged(initialText: string, draftText: string): boolean {
  return normalizeNoteText(draftText) !== normalizeNoteText(initialText);
}

/**
 * True when a reloaded note after an `unconfirmed` save confirms that the user's draft arrived.
 * Handles WeChat trimming leading/trailing whitespace in `<datadesc>` without falsely matching
 * when the reloaded note still equals `initialText`.
 */
export function doesReloadedNoteMatchDraft(initialText: string, draftText: string, reloadedText: string): boolean {
  if (!isNoteTextChanged(reloadedText, draftText)) return true;
  if (!isNoteTextChanged(initialText, reloadedText)) return false;
  return normalizeNoteText(reloadedText) === normalizeNoteText(draftText).trim();
}

/** Initial editor content for a note, preserving every line without duplicating the first line. */
export function initialNoteEditText(favorite: Pick<Favorite, "title" | "description" | "dataItems">): string {
  return normalizeNoteText(noteBodyText(favorite));
}

/** Initial existing attachments for an editable rich note, preserving saved order. */
export function initialNoteEditAttachments(favorite: Pick<Favorite, "dataItems">): NoteDraftAttachment[] {
  return noteEditableAttachments(favorite).map((item) => ({
    kind: "existing",
    key: `existing:${item.dataId}`,
    dataId: item.dataId,
    item,
  }));
}

/** Classify a user-selected file for a Favorites note block (`image`, `video`, or `file`). */
export function classifyNoteAttachmentFile(file: Pick<File, "name" | "type">): NoteUploadMediaKind {
  const mime = (file.type || "").toLowerCase().split(";", 1)[0].trim();
  if (["image/jpeg", "image/png", "image/gif", "image/webp", "image/bmp"].includes(mime)) return "image";
  if (["video/mp4", "video/quicktime", "video/3gpp", "video/3gpp2", "video/mj2"].includes(mime)) return "video";
  if (mime && mime !== "application/octet-stream") return "file";
  const ext = file.name.split(".").at(-1)?.toLowerCase() ?? "";
  if (["jpg", "jpeg", "png", "gif", "webp", "bmp"].includes(ext)) return "image";
  if (["mp4", "mov", "3gp", "3g2", "mj2"].includes(ext)) return "video";
  return "file";
}

/** Produce a bounded single-segment filename acceptable to `POST /v1/accounts/{account}/uploads`. */
export function sanitizeNoteUploadFilename(name: string, kind: NoteUploadMediaKind): string {
  const fallback = kind === "image" ? "photo.jpg" : kind === "video" ? "video.mp4" : "attachment.bin";
  const cleaned = name.replace(/[\u0000-\u001f\u007f/\\]+/g, "_").trim();
  if (!cleaned || cleaned === "." || cleaned === "..") return fallback;
  const encoder = new TextEncoder();
  if (encoder.encode(cleaned).byteLength <= 255) return cleaned;
  const dot = cleaned.lastIndexOf(".");
  const ext = dot > 0 && cleaned.length - dot <= 16 ? cleaned.slice(dot) : "";
  let stem = dot > 0 ? cleaned.slice(0, dot) : cleaned;
  while (stem.length > 1 && encoder.encode(`${stem}${ext}`).byteLength > 255) {
    stem = stem.slice(0, -1);
  }
  const bounded = `${stem}${ext}`;
  return encoder.encode(bounded).byteLength <= 255 ? bounded : fallback;
}

/** Validate a rich note draft against WeChat's character, line, and 30-attachment limits. */
export function validateRichNoteDraft(text: string, attachmentCount: number): RichNoteValidationError | null {
  if (attachmentCount > NOTE_MEDIA_LIMIT) return "too_many_attachments";
  if (text.includes("\0")) return "nul";
  const lines = text.split(/\r\n|\r|\n/);
  const hasText = lines.some((line) => line.trim().length > 0);
  if (!hasText && attachmentCount === 0) return "empty";
  if (Array.from(text).length > NOTE_MAX_CHARS) return "too_long";
  for (const line of lines) {
    if (Array.from(line).length > NOTE_LINE_MAX_CHARS) return "line_too_long";
  }
  return null;
}

/** Stable fingerprint covering both normalized text and ordered attachments for dirty tracking. */
export function noteDraftFingerprint(text: string, attachments: readonly Pick<NoteDraftAttachment, "kind" | "key">[]): string {
  return JSON.stringify([normalizeNoteText(text), attachments.map((item) => item.key)]);
}

/** True when leaving the rich note editor would drop unsaved text or attachment edits. */
export function hasUnsavedRichNoteChanges(initialFingerprint: string, draftFingerprint: string, savedConflictFingerprint: string | null): boolean {
  if (draftFingerprint === initialFingerprint) return false;
  if (savedConflictFingerprint !== null && draftFingerprint === savedConflictFingerprint) return false;
  return true;
}

/** True when Save should be enabled in the rich note editor. */
export function canSubmitRichNoteEdit(
  initialFingerprint: string,
  draftFingerprint: string,
  savedConflictFingerprint: string | null,
  text: string,
  attachmentCount: number,
  busy: boolean,
): boolean {
  if (busy) return false;
  if (validateRichNoteDraft(text, attachmentCount) !== null) return false;
  return hasUnsavedRichNoteChanges(initialFingerprint, draftFingerprint, savedConflictFingerprint);
}

/**
 * True when leaving the editor would drop unsaved user edits.
 * Returns `false` when the draft matches either the original note or a draft that was
 * already saved on WeChat as a conflict copy.
 */
export function hasUnsavedNoteChanges(initialText: string, draftText: string, savedConflictDraft: string | null): boolean {
  if (!isNoteTextChanged(initialText, draftText)) return false;
  if (savedConflictDraft !== null && !isNoteTextChanged(savedConflictDraft, draftText)) return false;
  return true;
}

/** True when Save should be enabled in the plain-text note editor. */
export function canSubmitNoteEdit(initialText: string, draftText: string, savedConflictDraft: string | null, busy: boolean): boolean {
  if (busy) return false;
  if (validateFavoriteNote(draftText) !== null) return false;
  return hasUnsavedNoteChanges(initialText, draftText, savedConflictDraft);
}

/** Build the ordered `FavoriteNoteBlock[]` payload for rich note creation or editing. */
export function buildFavoriteNoteBlocks(text: string, attachments: readonly ResolvedNoteAttachment[]): FavoriteNoteBlock[] {
  const normalized = normalizeNoteText(text);
  const blocks: FavoriteNoteBlock[] = [];
  const hasText = normalized.split("\n").some((line) => line.trim().length > 0);
  if (hasText || attachments.length === 0) {
    blocks.push({ kind: "text", text: normalized });
  }
  for (const attachment of attachments) {
    if (attachment.kind === "existing") {
      blocks.push({ kind: "existing", dataId: attachment.dataId });
    } else {
      blocks.push({ kind: attachment.kind, sourceId: attachment.sourceId });
    }
  }
  return blocks;
}

/**
 * Build the `FavoriteNoteInput` payload:
 * - plain `{ text }` when a note has no attachments and had none initially,
 * - `{ blocks }` whenever attachments are kept, added, or removed.
 */
export function buildFavoriteNoteInput(text: string, attachments: readonly ResolvedNoteAttachment[], hadInitialAttachments: boolean): FavoriteNoteInput {
  if (!hadInitialAttachments && attachments.length === 0) {
    return { text: normalizeNoteText(text) };
  }
  return { blocks: buildFavoriteNoteBlocks(text, attachments) };
}

/** Check whether a reloaded favorite after an `unconfirmed` save matches the submitted rich draft. */
export function doesReloadedRichNoteMatchDraft(
  initialText: string,
  initialExistingIds: readonly string[],
  draftText: string,
  draftAttachments: readonly NoteDraftAttachment[],
  reloaded: Pick<Favorite, "title" | "description" | "dataItems">,
): boolean {
  const reloadedText = initialNoteEditText(reloaded);
  const reloadedIds = noteEditableAttachments(reloaded).map((item) => item.dataId);
  const keptIds = draftAttachments
    .filter((item): item is Extract<NoteDraftAttachment, { kind: "existing" }> => item.kind === "existing")
    .map((item) => item.dataId);
  const newCount = draftAttachments.filter((item) => item.kind === "new").length;
  if (reloadedIds.length !== keptIds.length + newCount) return false;
  for (const id of keptIds) {
    if (!reloadedIds.includes(id)) return false;
  }
  const expectedTextChanged = isNoteTextChanged(initialText, draftText);
  const attachmentsChanged = newCount > 0 || keptIds.length !== initialExistingIds.length || keptIds.some((id, idx) => id !== initialExistingIds[idx]);
  if (!expectedTextChanged && attachmentsChanged) {
    return !isNoteTextChanged(reloadedText, initialText) || normalizeNoteText(reloadedText) === normalizeNoteText(initialText).trim();
  }
  if (!isNoteTextChanged(reloadedText, draftText)) return true;
  if (!expectedTextChanged) return false;
  if (!attachmentsChanged && !isNoteTextChanged(initialText, reloadedText)) return false;
  return normalizeNoteText(reloadedText) === normalizeNoteText(draftText).trim();
}

/** Validate and append newly picked files to a note's draft attachment list up to 30 items. */
export function selectNoteFilesToAdd<T extends Pick<File, "name" | "size" | "type">>(
  currentCount: number,
  files: readonly T[],
): { accepted: { file: T; mediaKind: NoteUploadMediaKind }[]; error: string } {
  const accepted: { file: T; mediaKind: NoteUploadMediaKind }[] = [];
  let error = "";
  let remaining = Math.max(0, NOTE_MEDIA_LIMIT - currentCount);

  for (const file of files) {
    const label = file.name || t("favorites.typeFile");
    if (!Number.isSafeInteger(file.size) || file.size <= 0) {
      if (!error) error = t("favorites.fileEmpty", { name: label });
      continue;
    }
    if (file.size > NOTE_FILE_MAX_BYTES) {
      if (!error) error = t("favorites.fileTooLarge", { name: label });
      continue;
    }
    if (remaining <= 0) {
      if (!error) error = t("favorites.attachmentsLimitReached", { max: NOTE_MEDIA_LIMIT });
      break;
    }
    remaining -= 1;
    accepted.push({ file, mediaKind: classifyNoteAttachmentFile(file) });
  }
  return { accepted, error };
}

/** Upload all newly added files in a note draft sequentially and release uploads if any step fails. */
export async function uploadNoteDraftAttachments(
  client: Pick<NativeWeChatClient, "upload" | "releaseUpload">,
  account: string,
  attachments: readonly NoteDraftAttachment[],
  onProgress?: (uploaded: number, total: number) => void,
  signal?: AbortSignal,
): Promise<{ resolved: ResolvedNoteAttachment[]; uploadedIds: string[] }> {
  const totalUploads = attachments.filter((item) => item.kind === "new").length;
  const resolved: ResolvedNoteAttachment[] = [];
  const uploadedIds: string[] = [];
  let uploadedCount = 0;

  try {
    for (const item of attachments) {
      if (item.kind === "existing") {
        resolved.push({ kind: "existing", dataId: item.dataId });
        continue;
      }
      const safeName = sanitizeNoteUploadFilename(item.name, item.mediaKind);
      const source = await client.upload(account, item.file, safeName, item.contentType || "application/octet-stream", signal);
      uploadedIds.push(source.id);
      uploadedCount += 1;
      onProgress?.(uploadedCount, totalUploads);
      resolved.push({ kind: item.mediaKind, sourceId: source.id });
    }
    return { resolved, uploadedIds };
  } catch (error) {
    await Promise.all(uploadedIds.map((id) => client.releaseUpload(account, id).catch(() => {})));
    throw error;
  }
}

/** Localized validation warning for a note limit error, or empty string when valid/empty. */
export function noteLimitWarning(validation: RichNoteValidationError | null): string {
  if (validation === "too_many_attachments") return t("favorites.attachmentsLimitReached", { max: NOTE_MEDIA_LIMIT });
  if (validation === "nul") return t("favorites.validationNul");
  if (validation === "too_long") return t("favorites.validationNoteTooLong", { max: NOTE_MAX_CHARS.toLocaleString() });
  if (validation === "line_too_long") return t("favorites.validationLineTooLong", { max: NOTE_LINE_MAX_CHARS.toLocaleString() });
  return "";
}

export type NoteEditBanner =
  | { kind: "conflict_copy"; conflictCopyId: number | null; profilePending: boolean; savedDraft: string }
  | { kind: "unconfirmed" }
  | { kind: "refused"; serviceCode: number | null }
  | { kind: "conflict_unsaved"; message: string }
  | { kind: "error"; code: string | null; message: string };

export type NoteEditResolution = { kind: "applied"; profilePending: boolean } | { kind: "banner"; banner: NoteEditBanner };

/** Interpret all four `FavoriteNoteChangeOutcome` values into UI state transitions. */
export function interpretNoteEditResult(result: FavoriteNoteChange, submittedKey: string): NoteEditResolution {
  switch (result.outcome) {
    case "applied":
      return { kind: "applied", profilePending: result.profileError !== null };
    case "conflict_copy":
      return {
        kind: "banner",
        banner: {
          kind: "conflict_copy",
          conflictCopyId: result.conflictCopyId,
          profilePending: result.profileError !== null,
          savedDraft: submittedKey,
        },
      };
    case "unconfirmed":
      return { kind: "banner", banner: { kind: "unconfirmed" } };
    case "refused":
      return { kind: "banner", banner: { kind: "refused", serviceCode: result.serviceCode } };
  }
}

/** Classify a thrown note-edit error using its typed `NativeApiError.code` (never branching on text). */
export function classifyNoteEditError(error: unknown): NoteEditBanner {
  const code = error instanceof NativeApiError ? error.code : null;
  if (code === "favorite_change_uncertain") {
    return { kind: "unconfirmed" };
  }
  if (code === "favorite_note_conflict_unsaved") {
    return { kind: "conflict_unsaved", message: readableError(error) };
  }
  if (code === "favorite_note_media_limit") {
    return { kind: "error", code, message: t("favorites.noteMediaLimit", { max: NOTE_MEDIA_LIMIT }) };
  }
  if (code === "favorite_media_too_large") {
    return { kind: "error", code, message: t("favorites.noteMediaTooLarge") };
  }
  if (code === "favorite_note_item_not_found") {
    return { kind: "error", code, message: t("favorites.noteItemNotFound") };
  }
  if (code === "invalid_favorite_note") {
    return { kind: "error", code, message: t("favorites.validationNoteOrMediaEmpty") };
  }
  return { kind: "error", code, message: readableError(error) };
}
