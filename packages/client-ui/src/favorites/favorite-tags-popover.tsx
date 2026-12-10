import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, Plus, Tag } from "lucide-react";
import type { Favorite, FavoriteSummary, FavoriteTag, FavoriteTagName } from "@agent-wechat/shared";
import { t } from "../i18n.ts";
import { readableError } from "../session.ts";
import { TAG_MAX_CHARS, favoriteDisplayTitle, validateFavoriteTagName } from "./favorites-helpers.ts";
import "./favorite-detail.css";

function tagValidationMessage(reason: "empty" | "too_long" | "unchanged" | "duplicate"): string {
  switch (reason) {
    case "empty":
      return t("favorites.tagNameEmpty");
    case "too_long":
      return t("favorites.tagNameTooLong", { max: TAG_MAX_CHARS });
    case "unchanged":
      return t("favorites.tagNameUnchanged");
    case "duplicate":
      return t("favorites.tagNameDuplicate");
  }
}

/** Inline `+ Add tag` popover shown beside a favorite's tag chips in the detail view. */
export function AddTagPopover({
  favorite,
  allTags,
  busy,
  onAddTag,
}: {
  favorite: Favorite;
  allTags: readonly FavoriteTag[];
  busy: boolean;
  onAddTag: (tag: FavoriteTagName) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [value, setValue] = useState("");
  const [error, setError] = useState("");
  const wrapperRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    inputRef.current?.focus();
    const onPointerDown = (event: PointerEvent) => {
      if (wrapperRef.current && !wrapperRef.current.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  const appliedIds = new Set(favorite.tags.map((tag) => tag.id));
  const query = value.trim().toLowerCase();
  const suggestions = allTags.filter((tag) => !appliedIds.has(tag.id) && (!query || tag.name.toLowerCase().includes(query)));
  const exactExisting = allTags.find((tag) => tag.name === value.trim());

  async function applyTag(tag: FavoriteTagName) {
    setError("");
    try {
      await onAddTag(tag);
      setValue("");
      setOpen(false);
    } catch (err) {
      setError(readableError(err));
    }
  }

  function submitNew(event: React.FormEvent) {
    event.preventDefault();
    if (busy) return;
    const trimmed = value.trim();
    if (exactExisting) {
      if (appliedIds.has(exactExisting.id)) {
        setError(t("favorites.tagAlreadyApplied"));
        return;
      }
      void applyTag(exactExisting.id);
      return;
    }
    const validation = validateFavoriteTagName(trimmed, allTags);
    if (!validation.ok) {
      setError(tagValidationMessage(validation.reason));
      return;
    }
    void applyTag(validation.name);
  }

  return (
    <div className="fav-tag-add" ref={wrapperRef}>
      <button
        type="button"
        className="fav-tag-add-btn"
        aria-expanded={open}
        disabled={busy}
        onClick={() => {
          setError("");
          setOpen((current) => !current);
        }}
      >
        <Plus size={12} aria-hidden="true" />
        <span>{t("favorites.addTag")}</span>
      </button>
      {open && (
        <div className="fav-popover" role="dialog" aria-label={t("favorites.addTag")}>
          <form className="fav-popover-form" onSubmit={submitNew}>
            <input
              ref={inputRef}
              type="text"
              value={value}
              maxLength={TAG_MAX_CHARS}
              placeholder={t("favorites.tagInputPlaceholder")}
              aria-label={t("favorites.tagNameLabel")}
              onChange={(event) => {
                setValue(event.target.value);
                setError("");
              }}
            />
            <button type="submit" className="fav-popover-submit" disabled={busy || !value.trim()}>
              {exactExisting ? t("favorites.apply") : t("favorites.create")}
            </button>
          </form>
          {error && (
            <p className="fav-popover-error" role="alert">
              {error}
            </p>
          )}
          {suggestions.length > 0 && (
            <div className="fav-popover-list">
              {suggestions.map((tag) => (
                <button key={tag.id} type="button" className="fav-popover-option" disabled={busy} onClick={() => void applyTag(tag.id)}>
                  <Tag size={12} aria-hidden="true" />
                  <span className="fav-popover-option-name">{tag.name}</span>
                  <span className="fav-popover-option-count">{tag.itemCount}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** Modal dialog for creating a new tag on an existing favorite from the sidebar `+` button. */
export function CreateTagDialog({
  allTags,
  items,
  detailsById,
  defaultItemId,
  onCreate,
  onClose,
}: {
  allTags: readonly FavoriteTag[];
  items: readonly FavoriteSummary[];
  detailsById: Record<number, Favorite>;
  defaultItemId: number | null;
  onCreate: (itemId: number, name: string) => Promise<void>;
  onClose: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const headingId = useId();
  const [name, setName] = useState("");
  const [targetId, setTargetId] = useState<number>(() => {
    if (defaultItemId != null && items.some((item) => item.id === defaultItemId)) return defaultItemId;
    return items[0]?.id ?? 0;
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const dialog = dialogRef.current;
    const focused = document.activeElement;
    dialog?.showModal();
    inputRef.current?.focus();
    return () => {
      dialog?.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, []);

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    if (busy || !targetId) return;
    const validation = validateFavoriteTagName(name, allTags);
    if (!validation.ok) {
      setError(tagValidationMessage(validation.reason));
      return;
    }
    setBusy(true);
    setError("");
    try {
      await onCreate(targetId, validation.name);
      onClose();
    } catch (err) {
      setError(readableError(err));
      setBusy(false);
    }
  }

  return createPortal(
    <dialog
      ref={dialogRef}
      className="modal fav-modal"
      aria-labelledby={headingId}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) onClose();
      }}
    >
      <h2 id={headingId}>{t("favorites.newTagTitle")}</h2>
      <p className="fav-modal-copy">{t("favorites.newTagDescription")}</p>
      <form onSubmit={(event) => void handleSubmit(event)}>
        <label className="field">
          {t("favorites.tagNameLabel")}
          <input
            ref={inputRef}
            type="text"
            value={name}
            maxLength={TAG_MAX_CHARS}
            placeholder={t("favorites.tagInputPlaceholder")}
            onChange={(event) => {
              setName(event.target.value);
              setError("");
            }}
          />
        </label>
        {items.length > 0 && (
          <label className="field">
            {t("favorites.newTagTargetItem")}
            <select className="fav-modal-select" value={targetId} onChange={(event) => setTargetId(Number(event.target.value))}>
              {items.map((item) => (
                <option key={item.id} value={item.id}>
                  {favoriteDisplayTitle(item, detailsById[item.id])}
                </option>
              ))}
            </select>
          </label>
        )}
        {error && (
          <p className="fav-modal-error" role="alert">
            {error}
          </p>
        )}
        <div className="fav-modal-actions">
          <button type="button" className="secondary" disabled={busy} onClick={onClose}>
            {t("messageActions.cancel")}
          </button>
          <button type="submit" className="primary" disabled={busy || !name.trim() || !targetId}>
            {busy ? t("favorites.saving") : t("favorites.createTag")}
          </button>
        </div>
      </form>
    </dialog>,
    document.body,
  );
}

/** Modal dialog for renaming a Favorites tag (`1..=28` chars, guarding against no-op rename). */
export function RenameTagDialog({
  tag,
  allTags,
  onRename,
  onClose,
}: {
  tag: FavoriteTag;
  allTags: readonly FavoriteTag[];
  onRename: (tagId: number, name: string) => Promise<void>;
  onClose: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const headingId = useId();
  const [name, setName] = useState(tag.name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const dialog = dialogRef.current;
    const focused = document.activeElement;
    dialog?.showModal();
    inputRef.current?.focus();
    return () => {
      dialog?.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, []);

  const validation = validateFavoriteTagName(name, allTags, tag);

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    if (busy) return;
    if (!validation.ok) {
      setError(tagValidationMessage(validation.reason));
      return;
    }
    setBusy(true);
    setError("");
    try {
      await onRename(tag.id, validation.name);
      onClose();
    } catch (err) {
      setError(readableError(err));
      setBusy(false);
    }
  }

  return createPortal(
    <dialog
      ref={dialogRef}
      className="modal fav-modal"
      aria-labelledby={headingId}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) onClose();
      }}
    >
      <h2 id={headingId}>{t("favorites.renameTagTitle")}</h2>
      <form onSubmit={(event) => void handleSubmit(event)}>
        <label className="field">
          {t("favorites.tagNameLabel")}
          <input
            ref={inputRef}
            type="text"
            value={name}
            maxLength={TAG_MAX_CHARS}
            onChange={(event) => {
              setName(event.target.value);
              setError("");
            }}
          />
        </label>
        <div className="fav-modal-hint">
          <span>
            {Array.from(name.trim()).length}/{TAG_MAX_CHARS}
          </span>
          {validation.ok && (
            <span className="fav-modal-ready">
              <Check size={12} aria-hidden="true" />
            </span>
          )}
        </div>
        {error && (
          <p className="fav-modal-error" role="alert">
            {error}
          </p>
        )}
        <div className="fav-modal-actions">
          <button type="button" className="secondary" disabled={busy} onClick={onClose}>
            {t("messageActions.cancel")}
          </button>
          <button type="submit" className="primary" disabled={busy || !validation.ok}>
            {busy ? t("favorites.saving") : t("accountSettings.save")}
          </button>
        </div>
      </form>
    </dialog>,
    document.body,
  );
}

/** Confirmation modal used for deleting a tag, deleting a favorite item, or discarding note edits. */
export function ConfirmFavoriteActionDialog({
  title,
  description,
  confirmLabel,
  cancelLabel,
  busyLabel,
  onConfirm,
  onClose,
}: {
  title: string;
  description: string;
  confirmLabel: string;
  cancelLabel?: string;
  busyLabel?: string;
  onConfirm: () => Promise<void> | void;
  onClose: () => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const headingId = useId();
  const descriptionId = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const dialog = dialogRef.current;
    const focused = document.activeElement;
    dialog?.showModal();
    cancelRef.current?.focus();
    return () => {
      dialog?.close();
      if (focused instanceof HTMLElement && focused.isConnected) focused.focus();
    };
  }, []);

  async function handleConfirm() {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await onConfirm();
      onClose();
    } catch (err) {
      setError(readableError(err));
      setBusy(false);
    }
  }

  return createPortal(
    <dialog
      ref={dialogRef}
      className="modal fav-modal"
      aria-labelledby={headingId}
      aria-describedby={descriptionId}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) onClose();
      }}
    >
      <h2 id={headingId}>{title}</h2>
      <p id={descriptionId} className="fav-modal-copy">
        {description}
      </p>
      {error && (
        <p className="fav-modal-error" role="alert">
          {error}
        </p>
      )}
      <div className="fav-modal-actions">
        <button ref={cancelRef} type="button" className="secondary" disabled={busy} onClick={onClose}>
          {cancelLabel ?? t("messageActions.cancel")}
        </button>
        <button type="button" className="primary danger-action" disabled={busy} onClick={() => void handleConfirm()}>
          {busy ? (busyLabel ?? t("favorites.deleting")) : confirmLabel}
        </button>
      </div>
    </dialog>,
    document.body,
  );
}
