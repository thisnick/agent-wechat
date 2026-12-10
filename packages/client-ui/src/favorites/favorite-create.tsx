import { useEffect, useRef, useState } from "react";
import { NativeApiError } from "@agent-wechat/shared";
import { Plus, Tag, X } from "lucide-react";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import { readableError } from "../session.ts";
import { Icon, Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import { ConfirmFavoriteActionDialog } from "./favorite-tags-popover.tsx";
import { NOTE_LINE_MAX_CHARS, NOTE_MAX_CHARS, TAG_MAX_CHARS, TEXT_MAX_BYTES, validateFavoriteNote, validateFavoriteText } from "./favorites-helpers.ts";
import type { FavoritesState } from "./use-favorites.ts";
import { useUnsavedLeaveGuard } from "./use-unsaved-guard.ts";

type CreateKind = "note" | "text";

/**
 * Distraction-free creator for a new plain-text Note (`POST /favorites { note }`)
 * or standalone Text snippet (`POST /favorites { text }`), preserving user input
 * if WeChat returns an `unconfirmed` outcome so the user avoids creating duplicates.
 */
export function FavoriteCreate({ here, favorites }: { here: { server: string; account: string }; favorites: FavoritesState }) {
  const [kind, setKind] = useState<CreateKind>("note");
  const [text, setText] = useState("");
  const [selectedTags, setSelectedTags] = useState<string[]>([]);
  const [tagDraft, setTagDraft] = useState("");
  const [addingTag, setAddingTag] = useState(false);
  const [busy, setBusy] = useState(false);
  const [unconfirmed, setUnconfirmed] = useState(false);
  const [error, setError] = useState("");
  const editorRef = useRef<HTMLTextAreaElement>(null);
  const tagInputRef = useRef<HTMLInputElement>(null);
  const saveBlockedUncertain = kind === "note" && unconfirmed;
  const dirty = text.trim().length > 0 || selectedTags.length > 0;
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

  const validation = kind === "note" ? validateFavoriteNote(text) : validateFavoriteText(text);
  const charCount = Array.from(text).length;
  const byteCount = kind === "text" ? new TextEncoder().encode(text).byteLength : 0;

  let limitWarning = "";
  if (validation === "nul") {
    limitWarning = t("favorites.validationNul");
  } else if (validation === "too_long") {
    limitWarning = kind === "note" ? t("favorites.validationNoteTooLong", { max: NOTE_MAX_CHARS.toLocaleString() }) : t("favorites.validationTextTooLong");
  } else if (validation === "line_too_long") {
    limitWarning = t("favorites.validationLineTooLong", { max: NOTE_LINE_MAX_CHARS.toLocaleString() });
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
    try {
      const payload = kind === "note" ? { note: { text } } : { text };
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
        // Keep the user's text intact so they can verify Favorites before retrying.
        setUnconfirmed(true);
        return;
      }
      setError(t("favorites.saveRefused"));
    } catch (err) {
      if (err instanceof NativeApiError && err.code === "favorite_change_uncertain") {
        setUnconfirmed(true);
      } else {
        setError(readableError(err));
      }
    } finally {
      setBusy(false);
    }
  }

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
            {busy ? t("favorites.saving") : t("accountSettings.save")}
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
