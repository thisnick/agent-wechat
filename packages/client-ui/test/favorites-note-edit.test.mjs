import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { readableError } from "../src/session.ts";
import { isPlainTextNote, NOTE_LINE_MAX_CHARS, NOTE_MAX_CHARS, validateFavoriteNote } from "../src/favorites/favorites-helpers.ts";
import {
  canSubmitNoteEdit,
  classifyNoteEditError,
  doesReloadedNoteMatchDraft,
  doesReloadedRichNoteMatchDraft,
  hasUnsavedNoteChanges,
  initialNoteEditText,
  interpretNoteEditResult,
  isNoteTextChanged,
  normalizeNoteText,
  noteLimitWarning,
} from "../src/favorites/favorite-note-helpers.ts";

const htm = { type: "file", typeCode: 8, title: "simnote0.htm", description: "186B", format: ".htm", size: 186 };
const textItem = {
  type: "text",
  typeCode: 1,
  title: null,
  description: "Kyoto autumn checklist\n• ICOCA card on phone wallet\n• Early train to Arashiyama (6:40am)",
  format: null,
  size: null,
};
const photoItem = { type: "image", typeCode: 2, title: "map.jpg", description: null, format: "jpg", size: 2048 };

function baseNote(overrides = {}) {
  return {
    id: 1002,
    type: "note",
    typeCode: 18,
    title: null,
    description: null,
    tags: [{ id: 1, name: "Travel" }],
    source: { from: "sim_personal", chat: null, sourceId: "sim_seed_note_1" },
    createdAt: 1700000000,
    updatedAt: 1700000000,
    status: "complete",
    link: null,
    location: null,
    dataItems: [htm, textItem],
    chatHistory: null,
    ...overrides,
  };
}

test("isPlainTextNote matches #1186 eligibility rules strictly", () => {
  assert.equal(isPlainTextNote(baseNote()), true);
  // Body-only note (1 .htm, 0 text items) is editable on the backend.
  assert.equal(isPlainTextNote(baseNote({ dataItems: [htm] })), true);

  // Pending note cannot be edited until details finish syncing.
  assert.equal(isPlainTextNote(baseNote({ status: "pending", dataItems: [] })), false);
  // Non-note favorites are not editable as notes.
  assert.equal(isPlainTextNote(baseNote({ type: "text", typeCode: 1 })), false);
  // Notes with embedded media/attachments stay read-only.
  assert.equal(isPlainTextNote(baseNote({ dataItems: [htm, textItem, photoItem] })), false);
  // Notes with a root <title> (including official conflict copies) are refused by #1186.
  assert.equal(isPlainTextNote(baseNote({ title: "Conflicting edit(2026-12-9)" })), false);
  // Notes with a root <desc>, link, or location carry extra fields #1186 rejects.
  assert.equal(isPlainTextNote(baseNote({ description: "Extra desc" })), false);
  assert.equal(isPlainTextNote(baseNote({ link: { url: "https://example.invalid", title: null, description: null } })), false);
  assert.equal(isPlainTextNote(baseNote({ location: { label: "Place", poiName: null, latitude: 1, longitude: 2 } })), false);
  // Missing or duplicate body items, or multiple text items, are not plain-text editable.
  assert.equal(isPlainTextNote(baseNote({ dataItems: [textItem] })), false);
  assert.equal(isPlainTextNote(baseNote({ dataItems: [htm, htm, textItem] })), false);
  assert.equal(isPlainTextNote(baseNote({ dataItems: [htm, textItem, textItem] })), false);
});

test("initialNoteEditText preserves every line faithfully without duplicating or dropping line 1", () => {
  const note = baseNote();
  const initial = initialNoteEditText(note);
  assert.equal(initial, "Kyoto autumn checklist\n• ICOCA card on phone wallet\n• Early train to Arashiyama (6:40am)");
  assert.equal(initial.split("\n").length, 3);
  assert.equal(initial.split("\n")[0], "Kyoto autumn checklist");

  // Single-line note and CRLF normalization preserve exact line content.
  assert.equal(initialNoteEditText(baseNote({ dataItems: [htm, { ...textItem, description: "Only line\r\nSecond line" }] })), "Only line\nSecond line");
  assert.equal(initialNoteEditText(baseNote({ dataItems: [htm] })), "");
});

test("unchanged guard and unsaved-changes detection handle line endings, validation and saved conflict copies", () => {
  const initial = "Line 1\r\nLine 2";
  assert.equal(normalizeNoteText(initial), "Line 1\nLine 2");
  assert.equal(isNoteTextChanged(initial, "Line 1\nLine 2"), false);
  assert.equal(isNoteTextChanged(initial, "Line 1\nLine 2\nLine 3"), true);

  // Unchanged text disables Save and has no unsaved changes.
  assert.equal(hasUnsavedNoteChanges(initial, "Line 1\nLine 2", null), false);
  assert.equal(canSubmitNoteEdit(initial, "Line 1\nLine 2", null, false), false);

  // Edited valid text enables Save and activates the unsaved-changes guard.
  const edited = "Line 1\nLine 2\nLine 3";
  assert.equal(hasUnsavedNoteChanges(initial, edited, null), true);
  assert.equal(canSubmitNoteEdit(initial, edited, null, false), true);
  assert.equal(canSubmitNoteEdit(initial, edited, null, true), false);

  // Invalid edits (empty, NUL, line too long, total too long) stay dirty but block Save.
  assert.equal(canSubmitNoteEdit(initial, "   \n  ", null, false), false);
  assert.equal(canSubmitNoteEdit(initial, "Line 1\0bad", null, false), false);
  assert.equal(canSubmitNoteEdit(initial, "a".repeat(NOTE_LINE_MAX_CHARS + 1), null, false), false);
  const tooLong = Array.from({ length: 12 }, () => "x".repeat(9_000)).join("\n");
  assert.ok(Array.from(tooLong).length > NOTE_MAX_CHARS);
  assert.equal(canSubmitNoteEdit(initial, tooLong, null, false), false);
  assert.ok(noteLimitWarning(validateFavoriteNote("a\0b")).length > 0);
  assert.ok(noteLimitWarning(validateFavoriteNote("a".repeat(NOTE_LINE_MAX_CHARS + 1))).length > 0);
  assert.ok(noteLimitWarning(validateFavoriteNote(tooLong)).length > 0);
  assert.equal(noteLimitWarning(null), "");

  // Once the exact draft was saved as a conflict copy, leaving does not warn unless edited further.
  assert.equal(hasUnsavedNoteChanges(initial, edited, edited), false);
  assert.equal(canSubmitNoteEdit(initial, edited, edited, false), false);
  assert.equal(hasUnsavedNoteChanges(initial, `${edited}\nMore`, edited), true);
  assert.equal(canSubmitNoteEdit(initial, `${edited}\nMore`, edited, false), true);
});

test("interpretNoteEditResult handles all four FavoriteNoteChangeOutcome values cleanly", () => {
  assert.deepEqual(interpretNoteEditResult({ id: 1002, outcome: "applied", conflictCopyId: null, serviceCode: null, profileError: null }, "New text"), {
    kind: "applied",
    profilePending: false,
  });
  assert.deepEqual(interpretNoteEditResult({ id: 1002, outcome: "applied", conflictCopyId: null, serviceCode: null, profileError: "locked" }, "New text"), {
    kind: "applied",
    profilePending: true,
  });

  assert.deepEqual(interpretNoteEditResult({ id: 1002, outcome: "conflict_copy", conflictCopyId: 1099, serviceCode: null, profileError: null }, "Draft text"), {
    kind: "banner",
    banner: {
      kind: "conflict_copy",
      conflictCopyId: 1099,
      profilePending: false,
      savedDraft: "Draft text",
    },
  });
  assert.deepEqual(
    interpretNoteEditResult({ id: 1002, outcome: "conflict_copy", conflictCopyId: null, serviceCode: null, profileError: "write failed" }, "Draft text"),
    {
      kind: "banner",
      banner: {
        kind: "conflict_copy",
        conflictCopyId: null,
        profilePending: true,
        savedDraft: "Draft text",
      },
    },
  );

  assert.deepEqual(interpretNoteEditResult({ id: 1002, outcome: "unconfirmed", conflictCopyId: null, serviceCode: null, profileError: null }, "Draft text"), {
    kind: "banner",
    banner: { kind: "unconfirmed" },
  });

  assert.deepEqual(interpretNoteEditResult({ id: 1002, outcome: "refused", conflictCopyId: null, serviceCode: -399, profileError: null }, "Draft text"), {
    kind: "banner",
    banner: { kind: "refused", serviceCode: -399 },
  });
  assert.deepEqual(interpretNoteEditResult({ id: 1002, outcome: "refused", conflictCopyId: null, serviceCode: null, profileError: null }, "Draft text"), {
    kind: "banner",
    banner: { kind: "refused", serviceCode: null },
  });
});

test("typed note-edit error codes map cleanly without branching on error text", () => {
  const unsupported = classifyNoteEditError(new NativeApiError(400, "unsupported_favorite_note", "opaque internal details"));
  assert.equal(unsupported.kind, "error");
  assert.equal(unsupported.code, "unsupported_favorite_note");
  assert.match(unsupported.message, /unsupported items|edited/i);

  const conflictUnsaved = classifyNoteEditError(new NativeApiError(409, "favorite_note_conflict_unsaved", "opaque details"));
  assert.equal(conflictUnsaved.kind, "conflict_unsaved");
  assert.match(conflictUnsaved.message, /conflict copy/i);
  assert.match(conflictUnsaved.message, /draft/i);

  const uncertain = classifyNoteEditError(new NativeApiError(502, "favorite_change_uncertain", "fence failed"));
  assert.deepEqual(uncertain, { kind: "unconfirmed" });

  assert.match(readableError(new NativeApiError(400, "favorite_not_a_note")), /notes/i);
  assert.match(readableError(new NativeApiError(409, "favorite_details_incomplete")), /syncing/i);
  assert.match(readableError(new NativeApiError(502, "favorite_details_failed")), /refresh/i);
  assert.match(readableError(new NativeApiError(409, "favorites_security_check_required")), /security check/i);
  assert.match(readableError(new NativeApiError(404, "favorite_not_found")), /wasn’t found/i);
});

test("doesReloadedNoteMatchDraft recognizes landed edits without false positives", () => {
  assert.equal(doesReloadedNoteMatchDraft("Line 1", "Line 1\nLine 2", "Line 1\nLine 2"), true);
  // Trailing newline trimmed by WeChat's <datadesc> matches when the note actually changed.
  assert.equal(doesReloadedNoteMatchDraft("Line 1", "Line 1\nLine 2\n", "Line 1\nLine 2"), true);
  // Whitespace-only edit where reloaded note still equals initialText does NOT claim success.
  assert.equal(doesReloadedNoteMatchDraft("Line 1", "Line 1\n", "Line 1"), false);
  // A different remote edit does not discard the user's draft.
  assert.equal(doesReloadedNoteMatchDraft("Line 1", "Line 1\nMine", "Line 1\nOther device"), false);
});

test("doesReloadedRichNoteMatchDraft preserves unchanged-text guard for whitespace-only edits", () => {
  const existingPhoto = { ...photoItem, dataId: "img_1", htmlId: "WeNote_1" };
  const existingDraft = [{ kind: "existing", key: "existing:img_1", dataId: "img_1", item: existingPhoto }];
  const noteWithPhoto = (description) => baseNote({ dataItems: [htm, { ...textItem, description }, existingPhoto] });
  const noteWithoutPhoto = (description) => baseNote({ dataItems: [htm, { ...textItem, description }] });

  // Failed whitespace-only text edit with unchanged attachments must NOT falsely confirm.
  assert.equal(doesReloadedRichNoteMatchDraft("Line 1", ["img_1"], "Line 1\n", existingDraft, noteWithPhoto("Line 1")), false);
  // Real text edit whose trailing newline was trimmed by WeChat matches once text actually changed.
  assert.equal(doesReloadedRichNoteMatchDraft("Line 1", ["img_1"], "Line 1\nLine 2\n", existingDraft, noteWithPhoto("Line 1\nLine 2")), true);
  // Whitespace-only text edit paired with an attachment removal confirms once the attachment is gone.
  assert.equal(doesReloadedRichNoteMatchDraft("Line 1", ["img_1"], "Line 1\n", [], noteWithoutPhoto("Line 1")), true);
  // Failed attachment removal where the attachment is still present does NOT confirm.
  assert.equal(doesReloadedRichNoteMatchDraft("Line 1", ["img_1"], "Line 1", [], noteWithPhoto("Line 1")), false);
});
