import { useEffect, useMemo, useRef, useState } from "react";
import { Search } from "lucide-react";
import {
  NativeApiError,
  type MessageForwardMode,
  type NativeMessage,
} from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { ConversationAvatar, HubAvatar } from "./avatars.tsx";
import {
  canCombineMessage,
  canForwardMessage,
  forwardAttemptKey,
  forwardMessagePreviewText,
  shouldResetForwardKey,
  waitForwardOperation,
  type ForwardAttempt,
} from "./forward-helpers.ts";
import { canDownloadMessage } from "./download-helpers.ts";
import { isShareableContact } from "./contact-card-helpers.ts";
import { Icon } from "./ui.tsx";
import { t } from "./i18n.ts";
import { pause, readableError } from "./session.ts";
import { emojiText } from "./emoji-text.ts";
import "./forward-messages.css";

export function ForwardSelectionBar({
  selectedMessages,
  forwardEnabled = true,
  downloadEnabled = false,
  onForwardSeparate,
  onForwardCombine,
  onDownload,
  onCancel,
}: {
  selectedMessages: NativeMessage[];
  forwardEnabled?: boolean;
  downloadEnabled?: boolean;
  onForwardSeparate: () => void;
  onForwardCombine: () => void;
  onDownload?: () => void;
  onCancel: () => void;
}) {
  const count = selectedMessages.length;
  const forwardable =
    forwardEnabled && count > 0 && selectedMessages.every(canForwardMessage);
  const hasNonForwardable =
    forwardEnabled && count > 0 && !selectedMessages.every(canForwardMessage);
  const combinable =
    forwardable && selectedMessages.every(canCombineMessage);
  const hasNonCombinable = forwardable && !combinable;
  const downloadable =
    downloadEnabled && count > 0 && selectedMessages.every(canDownloadMessage);
  const hint = hasNonForwardable
    ? t("download.forwardDisabledHint")
    : hasNonCombinable
      ? t("forward.combineDisabledHint")
      : "";

  return (
    <section
      className="forward-selection-bar"
      aria-label={t("forward.selectionBar")}
    >
      <div className="forward-selection-meta">
        <strong>{t("forward.selectedCount", { count })}</strong>
        {hint && <small>{hint}</small>}
      </div>
      <div className="forward-selection-actions">
        {downloadEnabled && onDownload && (
          <button
            key="download"
            type="button"
            className={!forwardable && downloadable ? "forward-primary-btn" : undefined}
            disabled={!downloadable}
            onClick={onDownload}
          >
            <Icon name="download" />
            {t("download.download")}
          </button>
        )}
        {forwardEnabled && (
          <>
            <button
              key="separate"
              type="button"
              className={forwardable || !downloadEnabled ? "forward-primary-btn" : undefined}
              disabled={!forwardable}
              title={
                hasNonForwardable ? t("download.forwardDisabledHint") : undefined
              }
              onClick={onForwardSeparate}
            >
              <Icon name="forward" />
              {t("forward.forwardOneByOne")}
            </button>
            <button
              key="combine"
              type="button"
              disabled={!combinable}
              title={hint || undefined}
              onClick={onForwardCombine}
            >
              {t("forward.combineAndForward")}
            </button>
          </>
        )}
        <button key="cancel" type="button" onClick={onCancel}>
          {t("contactsUi.cancel")}
        </button>
      </div>
    </section>
  );
}

type DestinationOption = {
  id: string;
  label: string;
  subtitle: string;
  section: "recent" | "contact";
  avatarMembers?: { id: string; displayName: string }[];
};

export function ForwardMessagesDialog({
  connection,
  account,
  sourceThreadId,
  messages,
  initialMode,
  attempts,
  resolveName,
  close,
  forwarded,
}: {
  connection: Connection;
  account: string;
  sourceThreadId: string;
  messages: NativeMessage[];
  initialMode: MessageForwardMode;
  attempts?: Map<string, ForwardAttempt>;
  resolveName: (id: string) => string;
  close: () => void;
  forwarded: (destination: string) => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const allCombinable = useMemo(
    () => messages.length > 0 && messages.every(canCombineMessage),
    [messages],
  );
  const [mode, setMode] = useState<MessageForwardMode>(() =>
    initialMode === "combine" && allCombinable ? "combine" : "separate",
  );
  const [query, setQuery] = useState("");
  const [selectedDest, setSelectedDest] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const localAttempts = useRef(new Map<string, ForwardAttempt>());
  const forwardAttempts = attempts ?? localAttempts.current;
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
  const messageIds = useMemo(() => messages.map((m) => m.id), [messages]);
  const multiple = messages.length > 1;

  const { recentOptions, contactOptions } = useMemo(() => {
    const q = query.trim().toLowerCase();
    const seen = new Set<string>();
    const recent: DestinationOption[] = [];
    for (const thread of snap.threads) {
      seen.add(thread.id);
      const label = resolveName(thread.id);
      if (
        q &&
        !label.toLowerCase().includes(q) &&
        !thread.id.toLowerCase().includes(q) &&
        !(thread.displayName ?? "").toLowerCase().includes(q)
      ) {
        continue;
      }
      recent.push({
        id: thread.id,
        label,
        subtitle:
          thread.id.endsWith("@chatroom") || thread.id.endsWith("@im.chatroom")
            ? t("conversationRow.groupChat")
            : t("conversationRow.directChat"),
        section: "recent",
        avatarMembers: thread.avatarMembers,
      });
    }
    const ownUsername =
      snap.accounts.find((a) => a.id === account)?.ownUsername ?? null;
    const contacts: DestinationOption[] = [];
    for (const contact of snap.contacts) {
      if (seen.has(contact.id)) continue;
      if (ownUsername && contact.id === ownUsername) continue;
      if (!isShareableContact(contact)) continue;
      const label =
        contact.displayName?.trim() ||
        contact.nickname?.trim() ||
        contact.id;
      if (
        q &&
        !label.toLowerCase().includes(q) &&
        !(contact.nickname ?? "").toLowerCase().includes(q) &&
        !(contact.alias ?? "").toLowerCase().includes(q) &&
        !contact.id.toLowerCase().includes(q)
      ) {
        continue;
      }
      contacts.push({
        id: contact.id,
        label,
        subtitle: t("contactsUi.saved"),
        section: "contact",
      });
    }
    return { recentOptions: recent, contactOptions: contacts };
  }, [snap.threads, snap.contacts, snap.accounts, account, query, resolveName]);

  async function confirmForward() {
    if (!selectedDest || busy || messageIds.length === 0) return;
    abortRef.current?.abort();
    const abort = new AbortController();
    abortRef.current = abort;
    setBusy(true);
    setError("");
    const trimmedTitle = mode === "combine" ? title.trim() || undefined : undefined;
    const trimmedNote = note.trim() ? note : undefined;
    const attemptId = forwardAttemptKey(
      account,
      selectedDest,
      mode,
      messageIds,
      trimmedTitle,
      trimmedNote,
    );
    let attempt = forwardAttempts.get(attemptId);
    if (!attempt) {
      attempt = { key: crypto.randomUUID() };
      forwardAttempts.set(attemptId, attempt);
    }
    let hadOpId = !!attempt.operationId;
    try {
      const initial = attempt.operationId
        ? await connection.session.client.operation(
            account,
            attempt.operationId,
            abort.signal,
          )
        : await connection.session.client.forwardMessages(
            account,
            {
              destination: selectedDest,
              messageIds,
              sourceThreadId,
              mode,
              ...(trimmedTitle ? { title: trimmedTitle } : {}),
              ...(trimmedNote ? { note: trimmedNote } : {}),
            },
            attempt.key,
            abort.signal,
          );
      attempt.operationId = initial.id;
      hadOpId = true;
      await waitForwardOperation(connection.session.client, account, initial, {
        signal: abort.signal,
        pause,
        formatErrorCode: (code) => readableError(new NativeApiError(409, code)),
        fallbackMessage: t("forward.failed"),
        uncertainMessage: t("forward.uncertain"),
      });
      if (abort.signal.aborted) return;
      forwardAttempts.delete(attemptId);
      close();
      forwarded(selectedDest);
    } catch (e) {
      if (shouldResetForwardKey(e, hadOpId)) {
        forwardAttempts.delete(attemptId);
      }
      if (!abort.signal.aborted) setError(readableError(e));
    } finally {
      if (!abort.signal.aborted) setBusy(false);
    }
  }

  const selectedLabel = selectedDest ? resolveName(selectedDest) : "";
  const previewItems = messages.slice(0, 4);
  const extraCount = Math.max(0, messages.length - previewItems.length);

  return (
    <dialog
      ref={ref}
      className="contact-request-dialog forward-dialog"
      aria-label={t("forward.dialogTitle")}
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) close();
      }}
      onClose={close}
    >
      <div className="contact-request-heading">
        <h2>{t("forward.dialogTitle")}</h2>
        <button
          type="button"
          onClick={close}
          disabled={busy}
          aria-label={t("contactsUi.close")}
        >
          <Icon name="close" />
        </button>
      </div>

      <div className="forward-preview" aria-label={t("forward.previewLabel")}>
        <span className="forward-preview-heading">
          {messages.length === 1
            ? t("forward.previewSingle")
            : t("forward.previewMultiple", { count: messages.length })}
        </span>
        {previewItems.map((msg) => (
          <div key={msg.id} className="forward-preview-item">
            {emojiText(forwardMessagePreviewText(msg))}
          </div>
        ))}
        {extraCount > 0 && (
          <div className="forward-preview-more">
            {t("forward.previewMore", { count: extraCount })}
          </div>
        )}
      </div>

      {multiple && (
        <div className="forward-mode-row">
          <div
            className="forward-mode-toggle"
            role="group"
            aria-label={t("forward.modeLabel")}
          >
            <button
              key="mode-separate"
              type="button"
              aria-pressed={mode === "separate"}
              disabled={busy}
              onClick={() => setMode("separate")}
            >
              {t("forward.forwardOneByOne")}
            </button>
            <button
              key="mode-combine"
              type="button"
              aria-pressed={mode === "combine"}
              disabled={busy || !allCombinable}
              title={!allCombinable ? t("forward.combineDisabledHint") : undefined}
              onClick={() => setMode("combine")}
            >
              {t("forward.combineAndForward")}
            </button>
          </div>
          {!allCombinable && (
            <p className="forward-mode-hint">{t("forward.combineDisabledHint")}</p>
          )}
        </div>
      )}

      {mode === "combine" && (
        <label className="forward-field">
          <span>{t("forward.titleLabel")}</span>
          <input
            type="text"
            value={title}
            disabled={busy}
            maxLength={256}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={t("forward.titlePlaceholder")}
          />
        </label>
      )}

      <div className="contact-card-search">
        <Search size={14} aria-hidden="true" />
        <input
          type="search"
          value={query}
          disabled={busy}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t("forward.searchPlaceholder")}
          aria-label={t("forward.searchPlaceholder")}
        />
      </div>

      <div
        className="share-card-thread-list"
        role="listbox"
        aria-label={t("forward.selectDestination")}
      >
        {recentOptions.length > 0 && (
          <div key="heading-recent" className="forward-section-label">
            {t("forward.recentChats")}
          </div>
        )}
        {recentOptions.map((opt) => {
          const isSelected = selectedDest === opt.id;
          return (
            <button
              key={`recent:${opt.id}`}
              type="button"
              role="option"
              aria-selected={isSelected}
              disabled={busy}
              className={`contact-card-option${isSelected ? " is-selected" : ""}`}
              onClick={() => setSelectedDest(opt.id)}
            >
              <ConversationAvatar
                connection={connection}
                account={account}
                username={opt.id}
                name={opt.label}
                members={opt.avatarMembers}
              />
              <span className="contact-card-option-copy">
                <span className="contact-card-option-name">
                  <span>{emojiText(opt.label)}</span>
                </span>
                <small>{opt.subtitle}</small>
              </span>
            </button>
          );
        })}
        {contactOptions.length > 0 && (
          <div key="heading-contacts" className="forward-section-label">
            {t("forward.contacts")}
          </div>
        )}
        {contactOptions.map((opt) => {
          const isSelected = selectedDest === opt.id;
          return (
            <button
              key={`contact:${opt.id}`}
              type="button"
              role="option"
              aria-selected={isSelected}
              disabled={busy}
              className={`contact-card-option${isSelected ? " is-selected" : ""}`}
              onClick={() => setSelectedDest(opt.id)}
            >
              <HubAvatar
                connection={connection}
                account={account}
                username={opt.id}
                name={opt.label}
              />
              <span className="contact-card-option-copy">
                <span className="contact-card-option-name">
                  <span>{emojiText(opt.label)}</span>
                </span>
                <small>{opt.subtitle}</small>
              </span>
            </button>
          );
        })}
        {recentOptions.length === 0 && contactOptions.length === 0 && (
          <p className="contact-card-empty">{t("forward.noDestinations")}</p>
        )}
      </div>

      <label className="forward-field">
        <span>{t("forward.noteLabel")}</span>
        <textarea
          rows={2}
          value={note}
          disabled={busy}
          maxLength={4096}
          onChange={(e) => setNote(e.target.value)}
          placeholder={t("forward.notePlaceholder")}
        />
      </label>

      {error && (
        <p className="share-card-error" role="alert">
          {error}
        </p>
      )}

      <div className="contact-request-actions">
        <button key="cancel" type="button" disabled={busy} onClick={close}>
          {t("contactsUi.cancel")}
        </button>
        <button
          key="submit"
          type="button"
          className="contact-primary-action"
          disabled={!selectedDest || busy}
          onClick={() => void confirmForward()}
        >
          {busy
            ? t("forward.sending")
            : selectedDest
              ? t("forward.sendTo", { name: selectedLabel })
              : t("forward.forward")}
        </button>
      </div>
    </dialog>
  );
}
