import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Plus, Tag } from "lucide-react";
import type { NativeContactLabelRef } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { t } from "./i18n.ts";
import { readableError } from "./session.ts";
import { MAX_CONTACT_LABEL_UTF16, sameLabelIds, validateContactLabelName } from "./contact-label-helpers.ts";
import { useContactLabels } from "./contact-labels-queries.ts";

function labelValidationMessage(code: "empty" | "too_long" | "invalid_character"): string {
  if (code === "too_long") return t("contactsUi.labelTooLong");
  if (code === "invalid_character") return t("contactsUi.labelInvalidChars");
  return t("contactsUi.labelNameRequired");
}

/**
 * Contact labels chips row and inline `+ Label` picker popover.
 * Shown for ordinary saved friends only (WeCom contacts take no labels).
 */
export function ContactLabelsPicker({
  connection,
  account,
  labels,
  pendingLabelIds,
  disabled,
  status,
  detail,
  onSave,
}: {
  connection: Connection;
  account: string;
  labels: NativeContactLabelRef[];
  pendingLabelIds?: number[];
  disabled: boolean;
  status?: ReactNode;
  detail?: string | null;
  onSave: (labelIds: number[]) => void;
}) {
  const [open, setOpen] = useState(false);
  const [draftIds, setDraftIds] = useState<number[]>([]);
  const [newName, setNewName] = useState("");
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const accountLabels = useContactLabels(connection, account, open || pendingLabelIds !== undefined);

  const displayedLabels: NativeContactLabelRef[] = useMemo(() => {
    if (!pendingLabelIds) return labels;
    const byId = new Map<number, string>();
    for (const item of labels) byId.set(item.id, item.name);
    for (const item of accountLabels.items) byId.set(item.id, item.name);
    return pendingLabelIds.map((id) => ({ id, name: byId.get(id) ?? `#${id}` }));
  }, [labels, pendingLabelIds, accountLabels.items]);

  const currentIds = useMemo(() => pendingLabelIds ?? labels.map((item) => item.id), [labels, pendingLabelIds]);

  function openPicker() {
    setDraftIds(currentIds);
    setNewName("");
    setCreateError(null);
    setOpen(true);
  }

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  function toggleId(id: number) {
    setDraftIds((ids) => (ids.includes(id) ? ids.filter((item) => item !== id) : [...ids, id]));
  }

  async function handleCreate() {
    if (creating) return;
    const checked = validateContactLabelName(newName);
    if (!checked.ok) {
      setCreateError(labelValidationMessage(checked.code));
      return;
    }
    setCreating(true);
    setCreateError(null);
    try {
      const created = await accountLabels.createLabel(checked.value);
      if (created) {
        setDraftIds((ids) => (ids.includes(created.id) ? ids : [...ids, created.id]));
      }
      setNewName("");
    } catch (caught) {
      setCreateError(readableError(caught));
    } finally {
      setCreating(false);
    }
  }

  function handleSave() {
    setOpen(false);
    if (!sameLabelIds(draftIds, currentIds)) {
      onSave(draftIds);
    }
  }

  return (
    <div ref={wrapRef} className="contact-labels-section">
      <div className="contact-labels-row">
        {displayedLabels.map((label) => (
          <span className="contact-label-chip" key={label.id}>
            <Tag size={11} strokeWidth={2} aria-hidden="true" />
            <span>{label.name}</span>
          </span>
        ))}
        <button type="button" className="contact-label-add-btn" disabled={disabled} aria-expanded={open} onClick={() => (open ? setOpen(false) : openPicker())}>
          <Plus size={12} strokeWidth={2.2} aria-hidden="true" />
          <span>{t("contactsUi.addLabel")}</span>
        </button>
        {status}
      </div>
      {detail && (
        <small className="contact-field-problem" role="alert">
          {detail}
        </small>
      )}
      {open && (
        <section className="contact-labels-popover" aria-label={t("contactsUi.chooseLabels")}>
          <div className="contact-labels-popover-list">
            {accountLabels.loading && accountLabels.items.length === 0 ? (
              <p className="contact-labels-empty" role="status">
                {t("contactsUi.loadingLabels")}
              </p>
            ) : accountLabels.error ? (
              <p className="contact-field-problem" role="alert">
                {accountLabels.error}
              </p>
            ) : accountLabels.items.length === 0 ? (
              <p className="contact-labels-empty">{t("contactsUi.noLabelsYet")}</p>
            ) : (
              accountLabels.items.map((label) => (
                <label className="contact-labels-option" key={label.id}>
                  <input type="checkbox" checked={draftIds.includes(label.id)} onChange={() => toggleId(label.id)} />
                  <span>{label.name}</span>
                </label>
              ))
            )}
          </div>
          <div className="contact-labels-create">
            <input
              type="text"
              value={newName}
              maxLength={MAX_CONTACT_LABEL_UTF16}
              placeholder={t("contactsUi.newLabelPlaceholder")}
              aria-label={t("contactsUi.newLabelPlaceholder")}
              disabled={creating}
              onChange={(e) => {
                setNewName(e.target.value);
                if (createError) setCreateError(null);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void handleCreate();
                }
              }}
            />
            <button type="button" disabled={creating || !newName.trim()} onClick={() => void handleCreate()}>
              {t("contactsUi.createLabel")}
            </button>
          </div>
          {createError && (
            <small className="contact-field-problem" role="alert">
              {createError}
            </small>
          )}
          <div className="contact-labels-popover-actions">
            <button type="button" onClick={() => setOpen(false)}>
              {t("contactsUi.cancel")}
            </button>
            <button type="button" className="contact-primary-action" onClick={handleSave}>
              {t("contactsUi.saveLabels")}
            </button>
          </div>
        </section>
      )}
    </div>
  );
}
