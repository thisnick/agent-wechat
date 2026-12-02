import { useEffect, useMemo, useRef, useState } from "react";
import { ContactRound, Search } from "lucide-react";
import {
  NativeApiError,
  type NativeSendIntent,
  type NativeWeChatClient,
} from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { ConversationAvatar, HubAvatar } from "./avatars.tsx";
import { ContactCardSurface } from "./message-summary.tsx";
import {
  contactToCardSummary,
  isOfficialAccountContact,
  isShareableContact,
  shouldResetContactCardSendKey,
  waitContactCardSend as waitContactCardSendIntent,
  type ContactCardDraft,
  type ShareCardTarget,
} from "./contact-card-helpers.ts";
import { Button, Icon } from "./ui.tsx";
import { t } from "./i18n.ts";
import { pause, readableError } from "./session.ts";
import { emojiText } from "./emoji-text.ts";
import "./contact-cards.css";

export async function waitContactCardSend(
  client: NativeWeChatClient,
  account: string,
  initial: NativeSendIntent,
  signal?: AbortSignal,
): Promise<NativeSendIntent> {
  return waitContactCardSendIntent(client, account, initial, {
    signal,
    pause,
    formatErrorCode: (code) => readableError(new NativeApiError(409, code)),
    fallbackMessage: t("contactCards.shareFailed"),
  });
}

export function ContactCardDraftPreview({
  connection,
  account,
  draft,
  remove,
}: {
  connection: Connection;
  account: string;
  draft: ContactCardDraft;
  remove: () => void;
}) {
  return (
    <section
      className="contact-card-draft"
      aria-label={t("contactCards.draft")}
    >
      <ContactCardSurface
        summary={draft.summary}
        connection={connection}
        account={account}
      />
      <div className="contact-card-draft-meta">
        <span>
          {draft.busy
            ? t("contactCards.sending")
            : t("contactCards.readyToSend")}
        </span>
        {draft.error && <small role="alert">{draft.error}</small>}
      </div>
      <Button
        icon="close"
        label={t("contactCards.discardDraft")}
        disabled={draft.busy}
        onClick={remove}
      />
    </section>
  );
}

type PickerFilter = "all" | "contacts" | "official";

export function ContactCardPicker({
  connection,
  account,
  enabled,
  stage,
}: {
  connection: Connection;
  account: string;
  enabled: boolean;
  stage: (draft: ContactCardDraft) => void;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<PickerFilter>("all");
  const root = useRef<HTMLDivElement>(null);
  const searchInput = useRef<HTMLInputElement>(null);

  useEffect(() => {
    setOpen(false);
  }, [account, connection]);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setFilter("all");
    const timer = setTimeout(() => searchInput.current?.focus(), 0);
    const dismiss = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", dismiss);
    document.addEventListener("keydown", onKey);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("pointerdown", dismiss);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const snap = connection.session.snapshot();
  const accountRecord = snap.accounts.find((a) => a.id === account);
  const ownUsername = accountRecord?.ownUsername ?? null;
  const ownContact = ownUsername
    ? snap.contacts.find((c) => c.id === ownUsername)
    : undefined;
  const ownDisplayName =
    ownContact?.nickname?.trim() ||
    ownContact?.displayName?.trim() ||
    accountRecord?.alias?.trim() ||
    ownUsername ||
    t("contactCards.myContactCard");

  const shareableContacts = useMemo(() => {
    const q = query.trim().toLowerCase();
    return snap.contacts.filter((c) => {
      if (ownUsername && c.id === ownUsername) return false;
      if (!isShareableContact(c)) return false;
      const official = isOfficialAccountContact(c);
      if (filter === "contacts" && official) return false;
      if (filter === "official" && !official) return false;
      if (!q) return true;
      return (
        (c.displayName ?? "").toLowerCase().includes(q) ||
        (c.nickname ?? "").toLowerCase().includes(q) ||
        (c.alias ?? "").toLowerCase().includes(q) ||
        c.id.toLowerCase().includes(q)
      );
    });
  }, [snap.contacts, ownUsername, filter, query]);

  const showSelfRow = useMemo(() => {
    if (filter === "official") return false;
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return (
      ownDisplayName.toLowerCase().includes(q) ||
      t("contactCards.myContactCard").toLowerCase().includes(q) ||
      (ownUsername ?? "").toLowerCase().includes(q)
    );
  }, [filter, query, ownDisplayName, ownUsername]);

  function pickSelf() {
    stage({
      key: crypto.randomUUID(),
      contactId: "self",
      summary: {
        kind: "contact_card",
        cardKind: "personal",
        nickname: ownDisplayName,
        username: ownUsername ?? undefined,
        alias: ownContact?.alias?.trim() || undefined,
        contactId: ownUsername ?? undefined,
        isSelf: true,
        avatarAvailable: true,
      },
    });
    setOpen(false);
  }

  function pickContact(contact: (typeof shareableContacts)[number]) {
    stage({
      key: crypto.randomUUID(),
      contactId: contact.id,
      summary: contactToCardSummary(contact),
    });
    setOpen(false);
  }

  return (
    <div className="contact-card-picker" ref={root}>
      <button
        type="button"
        className="icon-btn"
        aria-label={t("contactCards.openPicker")}
        title={t("contactCards.openPicker")}
        aria-expanded={open}
        aria-haspopup="dialog"
        disabled={!enabled}
        onClick={() => setOpen((v) => !v)}
      >
        <ContactRound className="icon" aria-hidden="true" strokeWidth={1.7} />
      </button>
      {open && (
        <section
          className="contact-card-tray"
          role="dialog"
          aria-label={t("contactCards.pickerTitle")}
        >
          <div className="contact-card-tray-head">
            <div className="contact-card-search">
              <Search size={14} aria-hidden="true" />
              <input
                ref={searchInput}
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("contactCards.searchPlaceholder")}
                aria-label={t("contactCards.searchPlaceholder")}
              />
            </div>
            <div
              className="contact-card-filters"
              role="tablist"
              aria-label={t("contactCards.pickerTitle")}
            >
              {(
                [
                  ["all", t("contactCards.filterAll")],
                  ["contacts", t("contactCards.filterContacts")],
                  ["official", t("contactCards.filterOfficial")],
                ] as const
              ).map(([value, label]) => (
                <button
                  key={value}
                  type="button"
                  role="tab"
                  aria-selected={filter === value}
                  onClick={() => setFilter(value)}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>
          <div className="contact-card-list" role="listbox">
            {showSelfRow && (
              <button
                type="button"
                className="contact-card-option is-self"
                role="option"
                aria-selected={false}
                onClick={pickSelf}
              >
                <HubAvatar
                  connection={connection}
                  account={account}
                  username={ownUsername ?? account}
                  name={ownDisplayName}
                />
                <span className="contact-card-option-copy">
                  <span className="contact-card-option-name">
                    <span>{emojiText(ownDisplayName)}</span>
                    <span className="contact-card-you-badge">
                      {t("contactCards.youBadge")}
                    </span>
                  </span>
                  <small>{t("contactCards.shareYourOwnCard")}</small>
                </span>
              </button>
            )}
            {shareableContacts.map((contact) => {
              const official = isOfficialAccountContact(contact);
              const contactName = contact.displayName?.trim() || contact.nickname?.trim() || contact.id;
              return (
                <button
                  key={contact.id}
                  type="button"
                  className="contact-card-option"
                  role="option"
                  aria-selected={false}
                  onClick={() => pickContact(contact)}
                >
                  <HubAvatar
                    connection={connection}
                    account={account}
                    username={contact.id}
                    name={contactName}
                  />
                  <span className="contact-card-option-copy">
                    <span className="contact-card-option-name">
                      <span>{emojiText(contactName)}</span>
                      {official && (
                        <span className="summary-badge">
                          {t("conversationFilters.official")}
                        </span>
                      )}
                    </span>
                    <small>
                      {contact.alias?.trim() ||
                        (contact.nickname?.trim() &&
                        contact.nickname.trim() !== contactName
                          ? contact.nickname.trim()
                          : contact.id)}
                    </small>
                  </span>
                </button>
              );
            })}
            {!showSelfRow && shareableContacts.length === 0 && (
              <p className="contact-card-empty">
                {t("contactCards.noMatchingContacts")}
              </p>
            )}
          </div>
        </section>
      )}
    </div>
  );
}

export function ShareContactCardDialog({
  connection,
  account,
  target,
  resolveName,
  close,
  sent,
}: {
  connection: Connection;
  account: string;
  target: ShareCardTarget;
  resolveName: (id: string) => string;
  close: () => void;
  sent: (threadId: string) => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState("");
  const [selectedThread, setSelectedThread] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const sendAttempts = useRef(
    new Map<string, { key: string; sendId?: string }>(),
  );
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => {
      abortRef.current?.abort();
      dialog.close();
    };
  }, []);

  const snap = connection.session.snapshot();
  const threads = useMemo(() => {
    const q = query.trim().toLowerCase();
    return snap.threads.filter((thread) => {
      if (!q) return true;
      const label = resolveName(thread.id).toLowerCase();
      return (
        label.includes(q) ||
        thread.id.toLowerCase().includes(q) ||
        (thread.displayName ?? "").toLowerCase().includes(q)
      );
    });
  }, [snap.threads, query, resolveName]);

  async function confirmSend() {
    if (!selectedThread || busy) return;
    abortRef.current?.abort();
    const abort = new AbortController();
    abortRef.current = abort;
    setBusy(true);
    setError("");
    const intentKeyId = `${selectedThread}:${target.contactId ?? target.sourceMessageId ?? ""}`;
    let attempt = sendAttempts.current.get(intentKeyId);
    if (!attempt) {
      attempt = { key: crypto.randomUUID() };
      sendAttempts.current.set(intentKeyId, attempt);
    }
    let hadSendId = !!attempt.sendId;
    try {
      const intent = attempt.sendId
        ? await connection.session.client.send(
            account,
            attempt.sendId,
            abort.signal,
          )
        : await connection.session.client.sendContactCard(
            account,
            {
              kind: "contact_card",
              threadId: selectedThread,
              ...(target.contactId
                ? { contactId: target.contactId }
                : { sourceMessageId: target.sourceMessageId }),
            },
            attempt.key,
            abort.signal,
          );
      attempt.sendId = intent.id;
      hadSendId = true;
      await waitContactCardSend(
        connection.session.client,
        account,
        intent,
        abort.signal,
      );
      if (abort.signal.aborted) return;
      sendAttempts.current.delete(intentKeyId);
      close();
      sent(selectedThread);
    } catch (e) {
      if (shouldResetContactCardSendKey(e, hadSendId)) {
        sendAttempts.current.delete(intentKeyId);
      }
      if (!abort.signal.aborted) setError(readableError(e));
    } finally {
      if (!abort.signal.aborted) setBusy(false);
    }
  }

  const selectedLabel = selectedThread ? resolveName(selectedThread) : "";

  return (
    <dialog
      ref={ref}
      className="contact-request-dialog share-card-dialog"
      aria-label={t("contactCards.shareDialogTitle")}
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) close();
      }}
      onClose={close}
    >
      <div className="contact-request-heading">
        <h2>{t("contactCards.shareDialogTitle")}</h2>
        <button
          type="button"
          onClick={close}
          disabled={busy}
          aria-label={t("contactsUi.close")}
        >
          <Icon name="close" />
        </button>
      </div>
      <div className="share-card-preview">
        <ContactCardSurface
          summary={target.summary}
          connection={connection}
          account={account}
          messageId={target.sourceMessageId}
        />
      </div>
      <div className="contact-card-search">
        <Search size={14} aria-hidden="true" />
        <input
          type="search"
          value={query}
          disabled={busy}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t("contactCards.shareSearchPlaceholder")}
          aria-label={t("contactCards.shareSearchPlaceholder")}
        />
      </div>
      <div
        className="share-card-thread-list"
        role="listbox"
        aria-label={t("contactCards.shareSelectChat")}
      >
        {threads.map((thread) => {
          const label = resolveName(thread.id);
          const isSelected = selectedThread === thread.id;
          return (
            <button
              key={thread.id}
              type="button"
              role="option"
              aria-selected={isSelected}
              disabled={busy}
              className={`contact-card-option${isSelected ? " is-selected" : ""}`}
              onClick={() => setSelectedThread(thread.id)}
            >
              <ConversationAvatar
                connection={connection}
                account={account}
                username={thread.id}
                name={label}
                members={thread.avatarMembers}
              />
              <span className="contact-card-option-copy">
                <span className="contact-card-option-name">
                  <span>{emojiText(label)}</span>
                </span>
                <small>
                  {thread.id.endsWith("@chatroom")
                    ? t("conversationRow.groupChat")
                    : t("conversationRow.directChat")}
                </small>
              </span>
            </button>
          );
        })}
        {threads.length === 0 && (
          <p className="contact-card-empty">{t("contactCards.shareNoChats")}</p>
        )}
      </div>
      {error && <p className="share-card-error" role="alert">{error}</p>}
      <div className="contact-request-actions">
        <button type="button" disabled={busy} onClick={close}>
          {t("contactsUi.cancel")}
        </button>
        <button
          type="button"
          className="contact-primary-action"
          disabled={!selectedThread || busy}
          onClick={() => void confirmSend()}
        >
          {busy
            ? t("contactCards.shareSending")
            : selectedThread
              ? t("contactCards.shareSendTo", { name: selectedLabel })
              : t("main.send2")}
        </button>
      </div>
    </dialog>
  );
}
