import { useEffect, useRef, useState } from "react";
import { NativeApiError } from "@agent-wechat/shared";
import { Plus, Tag, X } from "lucide-react";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import { readableError } from "../session.ts";
import { Icon, Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import { FavoriteNoteAttachments, useNoteDraftAttachments } from "./favorite-note-attachments.tsx";
import { buildFavoriteNoteInput, classifyNoteEditError, noteLimitWarning, uploadNoteDraftAttachments, validateRichNoteDraft } from "./favorite-note-helpers.ts";
import { ConfirmFavoriteActionDialog } from "./favorite-tags-popover.tsx";
import { NOTE_MAX_CHARS, TAG_MAX_CHARS, TEXT_MAX_BYTES, validateFavoriteText } from "./favorites-helpers.ts";
import type { FavoritesState } from "./use-favorites.ts";
import { useUnsavedLeaveGuard } from "./use-unsaved-guard.ts";
import "./favorite-note-editor.css";

type CreateKind = "note" | "text";

/**
 * Distraction-free creator for a new Note (`POST /favorites { note }`, supporting
 * text plus up to 30 pictures, videos and files) or standalone Text snippet
 * (`POST /favorites { text }`), preserving user input on `unconfirmed` outcomes.
 */
export function FavoriteCreate({
  connection,
  here,
  favorites,
}: {
  connection: Connection;
  here: { server: string; account: string };
  favorites: FavoritesState;
}) {
  const [kind, setKind] = useState<CreateKind>("note");
  const [text, setText] = useState("");
  const { attachments, attachmentError, addFiles, removeAttachment } = useNoteDraftAttachments();
  const [selectedTags, setSelectedTags] = useState<string[]>([]);
  const [tagDraft, setTagDraft] = useState("");
  const [addingTag, setAddingTag] = useState(false);
  const [busy, setBusy] = useState(false);
  const [uploadProgress, setUploadProgress] = useState<{ uploaded: number; total: number } | null>(null);
  const [unconfirmed, setUnconfirmed] = useState(false);
  const [error, setError] = useState("");
  const editorRef = useRef<HTMLTextAreaElement>(null);
  const tagInputRef = useRef<HTMLInputElement>(null);

  const noteAttachments = kind === "note" ? attachments : [];
  const saveBlockedUncertain = kind === "note" && unconfirmed;
  const dirty = text.trim().length > 0 || selectedTags.length > 0 || attachments.length > 0;
  const { pendingDiscard, runWithoutGuard, requestLeave, confirmDiscard, cancelDiscard } = useUnsavedLeaveGuard({
    dirty,
    busy,
    isAllowedRoute: (route) => route?.name === "favorite-new" && route.server === here.server && route.account === here.account,
  });

  useEffect(() => {
    editorRef.current?.focus();
  }, []);

  useEffect(() => {
    if (addingTag) tagInputRef.current?.focus();
  }, [addingTag]);

  const noteValidation = kind === "note" ? validateRichNoteDraft(text, noteAttachments.length) : null;
  const textValidation = kind === "text" ? validateFavoriteText(text) : null;
  const validation = kind === "note" ? noteValidation : textValidation;
  const charCount = Array.from(text).length;
  const byteCount = kind === "text" ? new TextEncoder().encode(text).byteLength : 0;

  let limitWarning = "";
  if (kind === "note") {
    limitWarning = noteLimitWarning(noteValidation);
  } else if (textValidation === "nul") {
    limitWarning = t("favorites.validationNul");
  } else if (textValidation === "too_long") {
    limitWarning = t("favorites.validationTextTooLong");
  }

  const showCounter = kind === "note" ? charCount > NOTE_MAX_CHARS * 0.8 : byteCount > TEXT_MAX_BYTES * 0.8;

  function toggleTag(name: string) {
    setSelectedTags((current) => (current.includes(name) ? current.filter((item) => item !== name) : [...current, name]));
  }

  function addCustomTag(event: React.FormEvent) {
    event.preventDefault();
    const trimmed = tagDraft.trim();
    if (!trimmed || Array.from(trimmed).length > TAG_MAX_CHARS) return;
    if (!selectedTags.includes(trimmed)) {
      setSelectedTags((current) => [...current, trimmed]);
    }
    setTagDraft("");
    setAddingTag(false);
  }

  async function save() {
    if (busy || validation !== null || saveBlockedUncertain) return;
    setBusy(true);
    setError("");
    setUnconfirmed(false);
    let uploadedIds: string[] = [];
    try {
      let payload: { text: string } | { note: ReturnType<typeof buildFavoriteNoteInput> };
      if (kind === "note") {
        if (noteAttachments.length > 0) {
          setUploadProgress({ uploaded: 0, total: noteAttachments.length });
          const uploaded = await uploadNoteDraftAttachments(connection.session.client, here.account, noteAttachments, (done, total) =>
            setUploadProgress({ uploaded: done, total }),
          );
          uploadedIds = uploaded.uploadedIds;
          setUploadProgress(null);
          payload = { note: buildFavoriteNoteInput(text, uploaded.resolved, false) };
        } else {
          payload = { note: { text } };
        }
      } else {
        payload = { text };
      }

      const { result } = await favorites.addFavorite(payload, selectedTags.length ? selectedTags : undefined);
      if (result.outcome === "applied") {
        runWithoutGuard(() => {
          if (result.id != null) {
            router.replace({ name: "favorite", ...here, favorite: String(result.id) });
          } else {
            router.replace({ name: "favorites", ...here });
          }
        });
        return;
      }
      if (result.outcome === "unconfirmed") {
        setUnconfirmed(true);
        return;
      }
      if (uploadedIds.length > 0) {
        void Promise.all(uploadedIds.map((id) => connection.session.client.releaseUpload(here.account, id).catch(() => {})));
      }
      setError(t("favorites.saveRefused"));
    } catch (err) {
      if (err instanceof NativeApiError && err.code === "favorite_change_uncertain") {
        setUnconfirmed(true);
      } else {
        if (uploadedIds.length > 0) {
          void Promise.all(uploadedIds.map((id) => connection.session.client.releaseUpload(here.account, id).catch(() => {})));
        }
        const classified = classifyNoteEditError(err);
        setError(classified.kind === "error" ? classified.message : readableError(err));
      }
    } finally {
      setUploadProgress(null);
      setBusy(false);
    }
  }

  const saveLabel = uploadProgress
    ? t("favorites.uploadingAttachment", { uploaded: Math.min(uploadProgress.uploaded + 1, uploadProgress.total), total: uploadProgress.total })
    : busy
      ? t("favorites.saving")
      : t("accountSettings.save");

  return (
    <div className="fav-create-shell">
      <header className="fav-detail-topbar fav-create-topbar">
        <div className="fav-detail-topbar-left">
          <button
            type="button"
            className="icon-btn back-btn"
            aria-label={t("favorites.backToFavorites")}
            disabled={busy}
            onClick={() => requestLeave(() => router.push({ name: "favorites", ...here }))}
          >
            <Icon name="back" />
          </button>
          <button type="button" className="fav-cancel-link" disabled={busy} onClick={() => requestLeave(() => router.push({ name: "favorites", ...here }))}>
            {t("messageActions.cancel")}
          </button>
          <div className="fav-kind-toggle" role="tablist" aria-label={t("favorites.createKindLabel")}>
            <button
              type="button"
              role="tab"
              aria-selected={kind === "note"}
              className={kind === "note" ? "active" : ""}
              disabled={busy}
              onClick={() => setKind("note")}
            >
              {t("favorites.createModeNote")}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={kind === "text"}
              className={kind === "text" ? "active" : ""}
              disabled={busy}
              onClick={() => setKind("text")}
            >
              {t("favorites.createModeText")}
            </button>
          </div>
        </div>
        <div className="fav-detail-actions">
          <button type="button" className="fav-save-btn" disabled={busy || validation !== null || saveBlockedUncertain} onClick={() => void save()}>
            {saveLabel}
          </button>
        </div>
      </header>

      <div className="fav-create-scroll">
        <div className="fav-create-canvas">
          {unconfirmed && (
            <div className="fav-inline-notice">
              <Notice tone="neutral">
                <NoticeTitle>{t("favorites.unconfirmedSaveTitle")}</NoticeTitle>
                <NoticeDescription>{t("favorites.unconfirmedSaveBody")}</NoticeDescription>
                <NoticeAction>
                  <button type="button" onClick={() => runWithoutGuard(() => router.push({ name: "favorites", ...here }))}>
                    {t("favorites.viewFavorites")}
                  </button>
                </NoticeAction>
              </Notice>
            </div>
          )}

          {error && (
            <div className="fav-inline-notice">
              <Notice tone="error">
                <NoticeDescription>{error}</NoticeDescription>
              </Notice>
            </div>
          )}

          <div className="fav-create-tags">
            {selectedTags.map((name) => (
              <span key={name} className="fav-tag-chip">
                <span>{name}</span>
                <button
                  type="button"
                  className="fav-tag-chip-remove"
                  aria-label={t("favorites.removeTagFromItem", { name })}
                  disabled={busy}
                  onClick={() => toggleTag(name)}
                >
                  <X size={11} aria-hidden="true" />
                </button>
              </span>
            ))}
            {favorites.tags
              .filter((tag) => !selectedTags.includes(tag.name))
              .slice(0, 6)
              .map((tag) => (
                <button key={tag.id} type="button" className="fav-tag-suggestion" disabled={busy} onClick={() => toggleTag(tag.name)}>
                  <Tag size={11} aria-hidden="true" />
                  <span>{tag.name}</span>
                </button>
              ))}
            {addingTag ? (
              <form className="fav-inline-tag-form" onSubmit={addCustomTag}>
                <input
                  ref={tagInputRef}
                  type="text"
                  value={tagDraft}
                  placeholder={t("favorites.tagInputPlaceholder")}
                  aria-label={t("favorites.tagNameLabel")}
                  onChange={(event) => setTagDraft(event.target.value)}
                  onBlur={() => {
                    if (!tagDraft.trim()) setAddingTag(false);
                  }}
                />
                <button type="submit" disabled={!tagDraft.trim()}>
                  {t("favorites.add")}
                </button>
              </form>
            ) : (
              <button type="button" className="fav-tag-add-btn" disabled={busy} onClick={() => setAddingTag(true)}>
                <Plus size={12} aria-hidden="true" />
                <span>{t("favorites.addTag")}</span>
              </button>
            )}
          </div>

          <textarea
            ref={editorRef}
            className="fav-editor"
            value={text}
            placeholder={kind === "note" ? t("favorites.notePlaceholder") : t("favorites.textPlaceholder")}
            aria-label={kind === "note" ? t("favorites.createModeNote") : t("favorites.createModeText")}
            disabled={busy}
            onChange={(event) => {
              setText(event.target.value);
              if (error) setError("");
              if (unconfirmed) setUnconfirmed(false);
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
                event.preventDefault();
                void save();
              } else if (event.key === "Escape") {
                event.preventDefault();
                requestLeave(() => router.push({ name: "favorites", ...here }));
              }
            }}
          />

          {kind === "note" && (
            <FavoriteNoteAttachments
              connection={connection}
              account={here.account}
              attachments={attachments}
              disabled={busy}
              error={attachmentError}
              onAddFiles={(files) => {
                addFiles(files);
                if (error) setError("");
                if (unconfirmed) setUnconfirmed(false);
              }}
              onRemove={(key) => {
                removeAttachment(key);
                if (error) setError("");
                if (unconfirmed) setUnconfirmed(false);
              }}
            />
          )}

          <div className="fav-editor-foot">
            {limitWarning ? (
              <span className="fav-editor-error" role="alert">
                {limitWarning}
              </span>
            ) : (
              <span className="fav-editor-hint">{t("favorites.saveShortcutHint")}</span>
            )}
            {showCounter && (
              <span className={`fav-editor-counter ${validation ? "over" : ""}`}>
                {kind === "note"
                  ? `${charCount.toLocaleString()} / ${NOTE_MAX_CHARS.toLocaleString()}`
                  : `${Math.round(byteCount / 1024)} / ${TEXT_MAX_BYTES / 1024} KB`}
              </span>
            )}
          </div>
        </div>
      </div>
      {pendingDiscard && (
        <ConfirmFavoriteActionDialog
          title={t("favorites.discardChangesTitle")}
          description={t("favorites.discardDraftBody")}
          confirmLabel={t("favorites.discardChanges")}
          cancelLabel={t("favorites.keepEditing")}
          busyLabel={t("favorites.discardChanges")}
          onConfirm={confirmDiscard}
          onClose={cancelDiscard}
        />
      )}
    </div>
  );
}
