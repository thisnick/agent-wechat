import { useEffect, useMemo, useRef, useState } from "react";
import { Pencil, Trash2, UserPlus, X } from "lucide-react";
import type { NativeContact, NativeContactLabel } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import type { ContactCardTarget } from "./contact-requests.tsx";
import { MAX_CONTACT_LABEL_UTF16, validateContactLabelName } from "./contact-label-helpers.ts";
import { waitForLabelOperation } from "./contact-labels-queries.ts";
import { HubAvatar } from "./avatars.tsx";
import { t } from "./i18n.ts";
import { readableError } from "./session.ts";

export function labelValidationMessage(code: "empty" | "too_long" | "invalid_character"): string {
  if (code === "too_long") return t("contactsUi.labelTooLong");
  if (code === "invalid_character") return t("contactsUi.labelInvalidChars");
  return t("contactsUi.labelNameRequired");
}

async function applyContactLabelChange(connection: Connection, account: string, contact: NativeContact, nextIds: number[], signal: AbortSignal) {
  const client = connection.session.client;
  let version = contact.privacyVersion;
  if (!version) {
    const fresh = await client.contact(account, contact.id, signal);
    version = fresh.privacyVersion;
  }
  if (!version) throw new Error(t("contactsUi.privacyReadFailed"));
  const op = await client.updateContact(account, contact.id, { labelIds: nextIds, expectedVersion: version });
  await waitForLabelOperation(connection, account, op, signal);
}

/**
 * Detail pane for one selected contact label: rename, delete with confirm,
 * add ordinary friends, and remove members.
 */
export function ContactLabelDetailPane({
  connection,
  account,
  label,
  members,
  ordinaryFriends,
  busy,
  setBusy,
  setActionError,
  renameLabel,
  deleteLabel,
  onOpenContact,
}: {
  connection: Connection;
  account: string;
  label: NativeContactLabel;
  members: NativeContact[];
  ordinaryFriends: NativeContact[];
  busy: boolean;
  setBusy: (busy: boolean) => void;
  setActionError: (error: string | null) => void;
  renameLabel: (id: number, name: string) => Promise<void>;
  deleteLabel: (id: number) => Promise<void>;
  onOpenContact: (contact: ContactCardTarget) => void;
}) {
  const [renaming, setRenaming] = useState(false);
  const [renameName, setRenameName] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [addMembersOpen, setAddMembersOpen] = useState(false);
  const [pickedIds, setPickedIds] = useState<string[]>([]);
  const renameInputRef = useRef<HTMLInputElement>(null);
  const abortRef = useRef<AbortController>(new AbortController());

  useEffect(() => {
    const controller = new AbortController();
    abortRef.current = controller;
    return () => controller.abort();
  }, []);

  useEffect(() => {
    if (renaming) renameInputRef.current?.focus();
  }, [renaming]);

  const memberIdSet = useMemo(() => new Set(members.map((m) => m.id)), [members]);
  const availableToAdd = useMemo(() => ordinaryFriends.filter((c) => !memberIdSet.has(c.id)), [ordinaryFriends, memberIdSet]);

  async function handleRename() {
    if (busy) return;
    const checked = validateContactLabelName(renameName);
    if (!checked.ok) {
      setActionError(labelValidationMessage(checked.code));
      return;
    }
    setBusy(true);
    setActionError(null);
    try {
      await renameLabel(label.id, checked.value);
      setRenaming(false);
    } catch (caught) {
      if (!abortRef.current.signal.aborted) setActionError(readableError(caught));
    } finally {
      if (!abortRef.current.signal.aborted) setBusy(false);
    }
  }

  async function handleDelete() {
    if (busy) return;
    setBusy(true);
    setActionError(null);
    try {
      await deleteLabel(label.id);
      setConfirmDelete(false);
    } catch (caught) {
      if (!abortRef.current.signal.aborted) setActionError(readableError(caught));
    } finally {
      if (!abortRef.current.signal.aborted) setBusy(false);
    }
  }

  async function handleRemoveMember(contact: NativeContact) {
    if (busy) return;
    setBusy(true);
    setActionError(null);
    const signal = abortRef.current.signal;
    try {
      const nextIds = contact.labels.map((l) => l.id).filter((id) => id !== label.id);
      await applyContactLabelChange(connection, account, contact, nextIds, signal);
      void connection.session.refreshConversations(account, true).catch(() => {});
    } catch (caught) {
      if (!signal.aborted) setActionError(readableError(caught));
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }

  async function handleAddMembers() {
    if (busy || pickedIds.length === 0) return;
    setBusy(true);
    setActionError(null);
    const signal = abortRef.current.signal;
    try {
      for (const contactId of pickedIds) {
        const contact = ordinaryFriends.find((c) => c.id === contactId);
        if (!contact) continue;
        const currentIds = contact.labels.map((l) => l.id);
        if (currentIds.includes(label.id)) continue;
        await applyContactLabelChange(connection, account, contact, [...currentIds, label.id], signal);
      }
      setPickedIds([]);
      setAddMembersOpen(false);
      void connection.session.refreshConversations(account, true).catch(() => {});
    } catch (caught) {
      if (!signal.aborted) setActionError(readableError(caught));
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }

  return (
    <section className="contact-labels-detail-pane" aria-label={label.name}>
      <div className="contact-labels-detail-head">
        {renaming ? (
          <form
            className="contact-labels-rename-form"
            onSubmit={(e) => {
              e.preventDefault();
              void handleRename();
            }}
          >
            <input
              ref={renameInputRef}
              type="text"
              maxLength={MAX_CONTACT_LABEL_UTF16}
              value={renameName}
              aria-label={t("contactsUi.renameLabel")}
              disabled={busy}
              onChange={(e) => {
                setRenameName(e.target.value);
                setActionError(null);
              }}
            />
            <button type="button" disabled={busy} onClick={() => setRenaming(false)}>
              {t("contactsUi.cancel")}
            </button>
            <button type="submit" className="contact-primary-action" disabled={busy || !renameName.trim()}>
              {t("contactsUi.saveLabels")}
            </button>
          </form>
        ) : (
          <>
            <div>
              <h3>{label.name}</h3>
              <p className="contact-labels-member-count">{t("contactsUi.labelMemberCount", { count: members.length })}</p>
            </div>
            <div className="contact-labels-detail-actions">
              <button
                type="button"
                className="omni-action"
                disabled={busy}
                onClick={() => {
                  setRenameName(label.name);
                  setRenaming(true);
                  setConfirmDelete(false);
                  setActionError(null);
                }}
              >
                <Pencil size={13} strokeWidth={1.9} aria-hidden="true" />
                <span>{t("contactsUi.renameLabel")}</span>
              </button>
              <button
                type="button"
                className="omni-action contact-danger-text"
                disabled={busy}
                onClick={() => {
                  setConfirmDelete((current) => !current);
                  setRenaming(false);
                }}
              >
                <Trash2 size={13} strokeWidth={1.9} aria-hidden="true" />
                <span>{t("contactsUi.deleteLabel")}</span>
              </button>
            </div>
          </>
        )}
      </div>

      {confirmDelete && (
        <section className="contact-block-confirm" aria-label={t("contactsUi.deleteLabel")}>
          <p>{t("contactsUi.deleteLabelConfirm", { name: label.name })}</p>
          <div className="contact-block-confirm-actions">
            <button type="button" disabled={busy} onClick={() => setConfirmDelete(false)}>
              {t("contactsUi.cancel")}
            </button>
            <button type="button" className="contact-danger-action" disabled={busy} onClick={() => void handleDelete()}>
              {t("contactsUi.deleteLabel")}
            </button>
          </div>
        </section>
      )}

      <div className="contact-labels-members-bar">
        <button
          type="button"
          className="omni-action"
          disabled={busy || availableToAdd.length === 0}
          onClick={() => {
            setPickedIds([]);
            setAddMembersOpen((open) => !open);
          }}
        >
          <UserPlus size={14} strokeWidth={1.9} aria-hidden="true" />
          <span>{t("contactsUi.addContactsToLabel")}</span>
        </button>
      </div>

      {addMembersOpen && (
        <section className="contact-labels-add-picker" aria-label={t("contactsUi.addContactsToLabel")}>
          <div className="contact-labels-popover-list">
            {availableToAdd.map((friend) => (
              <label className="contact-labels-option" key={friend.id}>
                <input
                  type="checkbox"
                  checked={pickedIds.includes(friend.id)}
                  onChange={() => setPickedIds((ids) => (ids.includes(friend.id) ? ids.filter((id) => id !== friend.id) : [...ids, friend.id]))}
                />
                <span>{friend.displayName || friend.id}</span>
              </label>
            ))}
          </div>
          <div className="contact-labels-popover-actions">
            <button type="button" disabled={busy} onClick={() => setAddMembersOpen(false)}>
              {t("contactsUi.cancel")}
            </button>
            <button type="button" className="contact-primary-action" disabled={busy || pickedIds.length === 0} onClick={() => void handleAddMembers()}>
              {t("contactsUi.addSelectedContacts")}
            </button>
          </div>
        </section>
      )}

      {members.length === 0 ? (
        <p className="contact-labels-empty">{t("contactsUi.labelNoMembers")}</p>
      ) : (
        <div className="contact-labels-members">
          {members.map((member) => {
            const memberName = member.displayName || member.id;
            return (
              <div className="contact-labels-member-row" key={member.id}>
                <button type="button" className="contact-labels-member-btn" onClick={() => onOpenContact({ id: member.id, displayName: memberName })}>
                  <HubAvatar connection={connection} account={account} username={member.id} name={memberName} />
                  <span>{memberName}</span>
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={t("contactsUi.removeFromLabel", { name: memberName })}
                  disabled={busy}
                  onClick={() => void handleRemoveMember(member)}
                >
                  <X size={14} strokeWidth={1.9} aria-hidden="true" />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
