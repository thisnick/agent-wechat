import { useEffect, useMemo, useRef, useState } from "react";
import { Plus, RefreshCw, Tag } from "lucide-react";
import { isClawBotChat, type NativeContact, type NativeContactLabel } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import type { ContactCardTarget } from "./contact-requests.tsx";
import type { ContactLabelsState } from "./contact-labels-queries.ts";
import { MAX_CONTACT_LABEL_UTF16, validateContactLabelName } from "./contact-label-helpers.ts";
import { ContactLabelDetailPane, labelValidationMessage } from "./contact-label-detail.tsx";
import { t } from "./i18n.ts";
import { Spinner } from "./primitives/spinner.tsx";
import { readableError } from "./session.ts";
import { Button } from "./ui.tsx";
import { isWeComContact } from "./wecom.ts";

/**
 * Contact Labels workspace at `/{server}/{account}/contacts/labels`:
 * browse labels with member counts, refresh from WeChat, create/rename/delete labels,
 * and add or remove ordinary contacts from a selected label.
 */
export function ContactLabelsView({
  connection,
  account,
  contacts,
  labelsState,
  onOpenContact,
  back,
}: {
  connection: Connection;
  account: string;
  contacts: NativeContact[];
  labelsState: ContactLabelsState;
  onOpenContact: (contact: ContactCardTarget) => void;
  back: () => void;
}) {
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [createName, setCreateName] = useState("");
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const createInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (createOpen) createInputRef.current?.focus();
  }, [createOpen]);

  const friends = useMemo(() => contacts.filter((c) => c.relation === "friend"), [contacts]);
  const ordinaryFriends = useMemo(() => friends.filter((c) => !isWeComContact(c) && !isClawBotChat(c.id)), [friends]);

  const membersByLabel = useMemo(() => {
    const map = new Map<number, NativeContact[]>();
    for (const friend of friends) {
      for (const ref of friend.labels) {
        const list = map.get(ref.id);
        if (list) list.push(friend);
        else map.set(ref.id, [friend]);
      }
    }
    return map;
  }, [friends]);

  useEffect(() => {
    if (labelsState.items.length === 0) {
      setSelectedId(null);
      return;
    }
    if (selectedId === null || !labelsState.items.some((item) => item.id === selectedId)) {
      setSelectedId(labelsState.items[0].id);
    }
  }, [labelsState.items, selectedId]);

  const selected: NativeContactLabel | null = labelsState.items.find((item) => item.id === selectedId) ?? null;
  const members = selected ? (membersByLabel.get(selected.id) ?? []) : [];

  function selectLabel(label: NativeContactLabel) {
    setSelectedId(label.id);
    setActionError(null);
  }

  async function handleCreate() {
    if (busy) return;
    const checked = validateContactLabelName(createName);
    if (!checked.ok) {
      setActionError(labelValidationMessage(checked.code));
      return;
    }
    setBusy(true);
    setActionError(null);
    try {
      const created = await labelsState.createLabel(checked.value);
      setCreateName("");
      setCreateOpen(false);
      if (created) setSelectedId(created.id);
    } catch (caught) {
      setActionError(readableError(caught));
    } finally {
      setBusy(false);
    }
  }

  const shownError = actionError || labelsState.error;

  return (
    <main className="workspace contact-labels-workspace">
      <header className="contact-labels-header">
        <div className="contact-labels-header-left">
          <Button icon="back" label={t("main.contacts")} className="back-btn" onClick={back} />
          <h2>{t("contactsUi.labelsTitle")}</h2>
        </div>
        <div className="contact-labels-header-actions">
          <button type="button" className="omni-action" disabled={labelsState.refreshing || busy} onClick={() => void labelsState.refresh()}>
            <RefreshCw size={14} strokeWidth={1.9} className={labelsState.refreshing ? "contact-spin-icon" : undefined} aria-hidden="true" />
            <span>{t("contactsUi.refreshLabels")}</span>
          </button>
          <button
            type="button"
            className="contact-primary-action"
            disabled={busy}
            onClick={() => {
              setCreateOpen((open) => !open);
              setCreateName("");
              setActionError(null);
            }}
          >
            <Plus size={14} strokeWidth={2.1} aria-hidden="true" />
            <span>{t("contactsUi.newLabel")}</span>
          </button>
        </div>
      </header>

      {labelsState.refreshPending && (
        <div className="contact-labels-syncing" role="status">
          <Spinner size="xs" />
          <span>{t("contactsUi.labelsSyncing")}</span>
        </div>
      )}

      {shownError && (
        <div className="contact-labels-error" role="alert">
          {shownError}
        </div>
      )}

      {createOpen && (
        <form
          className="contact-labels-inline-form"
          onSubmit={(e) => {
            e.preventDefault();
            void handleCreate();
          }}
        >
          <input
            ref={createInputRef}
            type="text"
            maxLength={MAX_CONTACT_LABEL_UTF16}
            value={createName}
            placeholder={t("contactsUi.newLabelPlaceholder")}
            aria-label={t("contactsUi.newLabelPlaceholder")}
            disabled={busy}
            onChange={(e) => {
              setCreateName(e.target.value);
              if (actionError) setActionError(null);
            }}
          />
          <button type="button" disabled={busy} onClick={() => setCreateOpen(false)}>
            {t("contactsUi.cancel")}
          </button>
          <button type="submit" className="contact-primary-action" disabled={busy || !createName.trim()}>
            {t("contactsUi.createLabel")}
          </button>
        </form>
      )}

      {labelsState.loading && labelsState.items.length === 0 ? (
        <p className="contact-labels-empty-state" role="status">
          {t("contactsUi.loadingLabels")}
        </p>
      ) : labelsState.items.length === 0 ? (
        <div className="contact-labels-empty-state">
          <Tag size={28} strokeWidth={1.6} aria-hidden="true" />
          <h3>{t("contactsUi.labelsEmptyTitle")}</h3>
          <p>{t("contactsUi.labelsEmptyDetail")}</p>
        </div>
      ) : (
        <div className="contact-labels-layout">
          <section className="contact-labels-list-pane" aria-label={t("contactsUi.labelsList")}>
            {labelsState.items.map((label) => {
              const count = membersByLabel.get(label.id)?.length ?? 0;
              return (
                <button
                  key={label.id}
                  type="button"
                  className={`contact-labels-item${selected?.id === label.id ? " is-selected" : ""}`}
                  aria-current={selected?.id === label.id ? "true" : undefined}
                  onClick={() => selectLabel(label)}
                >
                  <span className="contact-labels-item-name">
                    <Tag size={14} strokeWidth={1.8} aria-hidden="true" />
                    <span>{label.name}</span>
                  </span>
                  <span className="contact-labels-item-count">{count}</span>
                </button>
              );
            })}
          </section>

          {selected && (
            <ContactLabelDetailPane
              key={`${account}:${selected.id}`}
              connection={connection}
              account={account}
              label={selected}
              members={members}
              ordinaryFriends={ordinaryFriends}
              busy={busy}
              setBusy={setBusy}
              setActionError={setActionError}
              renameLabel={labelsState.renameLabel}
              deleteLabel={labelsState.deleteLabel}
              onOpenContact={onOpenContact}
            />
          )}
        </div>
      )}
    </main>
  );
}
