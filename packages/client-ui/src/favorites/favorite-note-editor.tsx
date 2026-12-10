import { useEffect, useRef, useState } from "react";
import { Check, CircleAlert, Copy, RefreshCw, Tag } from "lucide-react";
import type { Favorite } from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import { Icon, Notice, NoticeAction, NoticeDescription, NoticeTitle } from "../ui.tsx";
import {
  canSubmitNoteEdit,
  classifyNoteEditError,
  doesReloadedNoteMatchDraft,
  hasUnsavedNoteChanges,
  initialNoteEditText,
  interpretNoteEditResult,
  normalizeNoteText,
  noteLimitWarning,
  type NoteEditBanner,
} from "./favorite-note-helpers.ts";
import { ConfirmFavoriteActionDialog } from "./favorite-tags-popover.tsx";
import { NOTE_MAX_CHARS, formatFavoriteFullDate, validateFavoriteNote } from "./favorites-helpers.ts";
import type { FavoritesState } from "./use-favorites.ts";
import "./favorite-note-editor.css";

function NoteEditStatusBanner({
  banner,
  busy,
  reloading,
  copiedDraft,
  onOpenConflictCopy,
  onReloadOriginal,
  onReloadNote,
  onCopyDraft,
}: {
  banner: NoteEditBanner;
  busy: boolean;
  reloading: boolean;
  copiedDraft: boolean;
  onOpenConflictCopy: (copyId: number) => void;
  onReloadOriginal: () => void;
  onReloadNote: () => void;
  onCopyDraft: () => void;
}) {
  if (banner.kind === "conflict_copy") {
    const conflictCopyId = banner.conflictCopyId;
    return (
      <div className="fav-conflict-banner" role="status">
        <div className="fav-conflict-main">
          <CircleAlert size={16} strokeWidth={1.9} className="fav-conflict-icon" aria-hidden="true" />
          <div className="fav-conflict-copy">
            <strong className="fav-conflict-title">{t("favorites.conflictEditTitle")}</strong>
            <p className="fav-conflict-desc">{t("favorites.conflictEditBody")}</p>
            {banner.profilePending && <p className="fav-conflict-sub">{t("favorites.conflictEditProfilePending")}</p>}
          </div>
        </div>
        <div className="fav-conflict-actions">
          <button type="button" className="fav-conflict-secondary" disabled={busy || reloading} onClick={onReloadOriginal}>
            {reloading ? t("favorites.reloading") : t("favorites.reloadOriginal")}
          </button>
          {conflictCopyId != null && (
            <button type="button" className="fav-conflict-primary" disabled={busy || reloading} onClick={() => onOpenConflictCopy(conflictCopyId)}>
              {t("favorites.openConflictCopy")}
            </button>
          )}
        </div>
      </div>
    );
  }

  if (banner.kind === "unconfirmed") {
    return (
      <div className="fav-conflict-banner" role="status">
        <div className="fav-conflict-main">
          <CircleAlert size={16} strokeWidth={1.9} className="fav-conflict-icon" aria-hidden="true" />
          <div className="fav-conflict-copy">
            <strong className="fav-conflict-title">{t("favorites.editUnconfirmedTitle")}</strong>
            <p className="fav-conflict-desc">{t("favorites.editUnconfirmed")}</p>
          </div>
        </div>
        <div className="fav-conflict-actions">
          <button type="button" className="fav-conflict-secondary" disabled={busy || reloading} onClick={onReloadNote}>
            <RefreshCw size={13} aria-hidden="true" />
            <span>{reloading ? t("favorites.reloading") : t("favorites.reloadNote")}</span>
          </button>
        </div>
      </div>
    );
  }

  if (banner.kind === "conflict_unsaved") {
    return (
      <Notice tone="error">
        <NoticeTitle>{t("favorites.conflictUnsavedTitle")}</NoticeTitle>
        <NoticeDescription>{banner.message}</NoticeDescription>
        <NoticeAction>
          <button type="button" onClick={onCopyDraft}>
            {copiedDraft ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
            <span>{copiedDraft ? t("messageActions.copied") : t("favorites.copyDraft")}</span>
          </button>
        </NoticeAction>
      </Notice>
    );
  }

  if (banner.kind === "refused") {
    return (
      <Notice tone="error">
        <NoticeDescription>
          {banner.serviceCode != null ? t("favorites.editRefusedWithCode", { code: banner.serviceCode }) : t("favorites.editRefused")}
        </NoticeDescription>
      </Notice>
    );
  }

  return (
    <Notice tone="error">
      <NoticeDescription>{banner.message}</NoticeDescription>
    </Notice>
  );
}

/**
 * Distraction-free plain-text note editor (`PUT /v1/accounts/{account}/favorites/{id}/note`)
 * with unchanged guard, unsaved-changes confirmation across cancel/route switches, and
 * full conflict-copy, unconfirmed, refused, and typed error UX.
 */
export function FavoriteNoteEditor({
  here,
  favorite,
  favorites,
  onSaved,
  onReloadedOriginal,
  onCancel,
}: {
  here: { server: string; account: string };
  favorite: Favorite;
  favorites: FavoritesState;
  onSaved: (statusMessage: string) => void;
  onReloadedOriginal: () => void;
  onCancel: () => void;
}) {
  const [initialText] = useState(() => initialNoteEditText(favorite));
  const [draft, setDraft] = useState(initialText);
  const [busy, setBusy] = useState(false);
  const [reloading, setReloading] = useState(false);
  const [banner, setBanner] = useState<NoteEditBanner | null>(null);
  const [reloadStatus, setReloadStatus] = useState("");
  const [copiedDraft, setCopiedDraft] = useState(false);
  const [pendingDiscard, setPendingDiscard] = useState<(() => void) | null>(null);
  const editorRef = useRef<HTMLTextAreaElement>(null);
  const bypassGuardRef = useRef(false);

  const savedConflictDraft = banner?.kind === "conflict_copy" && banner.conflictCopyId != null ? banner.savedDraft : null;
  const dirty = hasUnsavedNoteChanges(initialText, draft, savedConflictDraft);
  const validation = validateFavoriteNote(draft);
  const canSave = canSubmitNoteEdit(initialText, draft, savedConflictDraft, busy || reloading);
  const charCount = Array.from(draft).length;
  const limitWarning = noteLimitWarning(validation);
  const showCounter = charCount > NOTE_MAX_CHARS * 0.8;
  const savedDate = formatFavoriteFullDate(favorite.createdAt ?? favorite.updatedAt);

  useEffect(() => {
    editorRef.current?.focus();
  }, []);

  useEffect(() => {
    if (!dirty) return;
    const unregister = router.guard((route, proceed) => {
      if (bypassGuardRef.current || route.name === "settings" || route.name === "new-chat") return false;
      setPendingDiscard(() => proceed);
      return true;
    });
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      if (bypassGuardRef.current) return;
      event.preventDefault();
      event.returnValue = "";
    };
    if (typeof window !== "undefined") {
      window.addEventListener("beforeunload", onBeforeUnload);
    }
    return () => {
      unregister();
      if (typeof window !== "undefined") {
        window.removeEventListener("beforeunload", onBeforeUnload);
      }
    };
  }, [dirty]);

  function runWithoutGuard(action: () => void) {
    bypassGuardRef.current = true;
    try {
      action();
    } finally {
      bypassGuardRef.current = false;
    }
  }

  function requestLeave(action: () => void) {
    if (busy || reloading) return;
    if (!dirty) {
      action();
      return;
    }
    setPendingDiscard(() => action);
  }

  async function handleSave() {
    if (!canSave) return;
    const submittedText = normalizeNoteText(draft);
    setBusy(true);
    setReloadStatus("");
    setBanner(null);
    try {
      const result = await favorites.editFavoriteNote(favorite.id, submittedText);
      const resolution = interpretNoteEditResult(result, submittedText);
      if (resolution.kind === "applied") {
        runWithoutGuard(() => {
          onSaved(resolution.profilePending ? t("favorites.noteSavedProfilePending") : t("favorites.noteSaved"));
        });
        return;
      }
      setBanner(resolution.banner);
    } catch (err) {
      setBanner(classifyNoteEditError(err));
    } finally {
      setBusy(false);
    }
  }

  function handleOpenConflictCopy(copyId: number) {
    requestLeave(() => {
      runWithoutGuard(() => {
        favorites.clearNotice();
        router.push({ name: "favorite", ...here, favorite: String(copyId) });
      });
    });
  }

  async function reloadOriginalNow() {
    if (busy || reloading) return;
    setReloading(true);
    setReloadStatus("");
    try {
      await favorites.refreshItem(favorite.id);
      runWithoutGuard(onReloadedOriginal);
    } catch (err) {
      setBanner(classifyNoteEditError(err));
    } finally {
      setReloading(false);
    }
  }

  function handleReloadOriginal() {
    requestLeave(() => void reloadOriginalNow());
  }

  async function handleReloadNote() {
    if (busy || reloading) return;
    setReloading(true);
    setReloadStatus("");
    try {
      const fresh = await favorites.refreshItem(favorite.id);
      if (fresh && doesReloadedNoteMatchDraft(initialText, draft, initialNoteEditText(fresh))) {
        runWithoutGuard(() => onSaved(t("favorites.noteSaved")));
        return;
      }
      // Never discard the user's draft if WeChat doesn't show it yet.
      setReloadStatus(t("favorites.reloadStillPendingDraftKept"));
    } catch (err) {
      setBanner(classifyNoteEditError(err));
    } finally {
      setReloading(false);
    }
  }

  function handleCopyDraft() {
    void navigator.clipboard
      .writeText(draft)
      .then(() => {
        setCopiedDraft(true);
        setTimeout(() => setCopiedDraft(false), 1800);
      })
      .catch(() => setReloadStatus(t("messageActions.couldnTCopyText")));
  }

  return (
    <div className="fav-create-shell">
      <header className="fav-detail-topbar fav-create-topbar">
        <div className="fav-detail-topbar-left">
          <button
            type="button"
            className="icon-btn back-btn"
            aria-label={t("favorites.backToFavorites")}
            disabled={busy || reloading}
            onClick={() => requestLeave(() => router.push({ name: "favorites", ...here }))}
          >
            <Icon name="back" />
          </button>
          <span className="fav-edit-heading">{t("favorites.editNoteHeading")}</span>
          {savedDate && <span className="fav-saved-date">{t("favorites.savedOn", { date: savedDate })}</span>}
          {dirty && <span className="fav-edit-unsaved-dot">{t("favorites.unsavedChanges")}</span>}
        </div>
        <div className="fav-detail-actions">
          <button type="button" className="fav-action-btn" disabled={busy || reloading} onClick={() => requestLeave(onCancel)}>
            {t("messageActions.cancel")}
          </button>
          <button type="button" className="fav-save-btn" disabled={!canSave} onClick={() => void handleSave()}>
            {busy ? t("favorites.saving") : t("accountSettings.save")}
          </button>
        </div>
      </header>

      <div className="fav-create-scroll">
        <div className="fav-create-canvas fav-note-edit-canvas">
          {banner && (
            <NoteEditStatusBanner
              banner={banner}
              busy={busy}
              reloading={reloading}
              copiedDraft={copiedDraft}
              onOpenConflictCopy={handleOpenConflictCopy}
              onReloadOriginal={handleReloadOriginal}
              onReloadNote={() => void handleReloadNote()}
              onCopyDraft={handleCopyDraft}
            />
          )}

          {reloadStatus && (
            <p className="fav-action-status" role="status">
              {reloadStatus}
            </p>
          )}

          {favorite.tags.length > 0 && (
            <div className="fav-edit-tags">
              {favorite.tags.map((tag) => (
                <span key={tag.id} className="fav-edit-tag-pill">
                  <Tag size={11} aria-hidden="true" />
                  <span>{tag.name ?? `#${tag.id}`}</span>
                </span>
              ))}
            </div>
          )}

          <textarea
            ref={editorRef}
            className="fav-editor"
            value={draft}
            placeholder={t("favorites.notePlaceholder")}
            aria-label={t("favorites.editNoteBodyLabel")}
            disabled={busy || reloading}
            onChange={(event) => {
              setDraft(event.target.value);
              if (reloadStatus) setReloadStatus("");
              if (banner && banner.kind !== "conflict_copy") setBanner(null);
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
                event.preventDefault();
                void handleSave();
              } else if (event.key === "Escape") {
                event.preventDefault();
                requestLeave(onCancel);
              }
            }}
          />

          <div className="fav-editor-foot">
            {limitWarning ? (
              <span className="fav-editor-error" role="alert">
                {limitWarning}
              </span>
            ) : validation === "empty" && dirty ? (
              <span className="fav-editor-error" role="alert">
                {t("favorites.validationNoteEmpty")}
              </span>
            ) : (
              <span className="fav-editor-hint">{t("favorites.saveShortcutHint")}</span>
            )}
            {showCounter && (
              <span className={`fav-editor-counter ${validation ? "over" : ""}`}>
                {charCount.toLocaleString()} / {NOTE_MAX_CHARS.toLocaleString()}
              </span>
            )}
          </div>
        </div>
      </div>

      {pendingDiscard && (
        <ConfirmFavoriteActionDialog
          title={t("favorites.discardChangesTitle")}
          description={t("favorites.discardChangesBody")}
          confirmLabel={t("favorites.discardChanges")}
          cancelLabel={t("favorites.keepEditing")}
          busyLabel={t("favorites.discardChanges")}
          onConfirm={() => {
            const action = pendingDiscard;
            setPendingDiscard(null);
            runWithoutGuard(action);
          }}
          onClose={() => setPendingDiscard(null)}
        />
      )}
    </div>
  );
}
