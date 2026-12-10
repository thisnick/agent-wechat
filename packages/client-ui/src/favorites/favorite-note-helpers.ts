import { NativeApiError, type Favorite, type FavoriteNoteChange } from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { readableError } from "../session.ts";
import { NOTE_LINE_MAX_CHARS, NOTE_MAX_CHARS, type NoteValidationError, noteBodyText, validateFavoriteNote } from "./favorites-helpers.ts";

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

/** Initial editor content for a plain-text note, preserving every line without duplicating the first line. */
export function initialNoteEditText(favorite: Pick<Favorite, "title" | "description" | "dataItems">): string {
  return normalizeNoteText(noteBodyText(favorite));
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

/** Localized validation warning for a plain-text note limit error, or empty string when valid/empty. */
export function noteLimitWarning(validation: NoteValidationError | null): string {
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
export function interpretNoteEditResult(result: FavoriteNoteChange, submittedText: string): NoteEditResolution {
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
          savedDraft: submittedText,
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
  return { kind: "error", code, message: readableError(error) };
}
