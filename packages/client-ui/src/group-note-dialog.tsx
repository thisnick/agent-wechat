import { useEffect, useRef, useState } from "react";
import { NativeApiError, type GroupNoteSendRequest } from "@agent-wechat/shared";
import type { Connection } from "./connection.ts";
import { shouldResetContactCardSendKey, waitContactCardSend } from "./contact-card-helpers.ts";
import { emojiText } from "./emoji-text.ts";
import type { GroupNoteSummary } from "./group-note.tsx";
import { t } from "./i18n.ts";
import { pause, readableError } from "./session.ts";
import { Button, Icon } from "./ui.tsx";
import "./contact-requests.css";
import "./group-note.css";

/** Start a new note, or join the newest copy of one (`messageId` and its `summary`). */
export type GroupNoteDialogTarget = { kind: "start" } | { kind: "join"; messageId: string; summary: GroupNoteSummary };

/**
 * The Group Note (接龙) dialog. Joining shows the newest copy of the note and adds one entry; the
 * daemon builds the new copy from the newest one it has, so every earlier entry is kept.
 */
export function GroupNoteDialog({
  connection,
  account,
  threadId,
  target,
  close,
}: {
  connection: Connection;
  account: string;
  threadId: string;
  target: GroupNoteDialogTarget;
  close: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const abort = useRef<AbortController | null>(null);
  // One idempotency key per attempt, kept while a send may still be in flight.
  const attempt = useRef<{ key: string; sendId?: string }>({ key: crypto.randomUUID() });
  const [title, setTitle] = useState("");
  const [format, setFormat] = useState("");
  const [extra, setExtra] = useState("");
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    dialog.showModal();
    return () => {
      abort.current?.abort();
      dialog.close();
    };
  }, []);
  const join = target.kind === "join" ? target : null;
  const ready = !!text.trim() && (join || title.trim()) && !busy;

  async function send() {
    if (!ready) return;
    abort.current?.abort();
    const controller = new AbortController();
    abort.current = controller;
    setBusy(true);
    setError("");
    const request: GroupNoteSendRequest = join
      ? { kind: "group_note", threadId, joinMessageId: join.messageId, text: text.trim() }
      : {
          kind: "group_note",
          threadId,
          title: title.trim(),
          text: text.trim(),
          ...(format.trim() && { format: format.trim() }),
          ...(extra.trim() && { extra: extra.trim() }),
        };
    let hadSendId = !!attempt.current.sendId;
    try {
      const client = connection.session.client;
      const intent = attempt.current.sendId
        ? await client.send(account, attempt.current.sendId, controller.signal)
        : await client.sendGroupNote(account, request, attempt.current.key, controller.signal);
      attempt.current.sendId = intent.id;
      hadSendId = true;
      await waitContactCardSend(client, account, intent, {
        signal: controller.signal,
        pause,
        formatErrorCode: (code) => readableError(new NativeApiError(409, code)),
        fallbackMessage: t("groupNote.sendFailed"),
      });
      if (!controller.signal.aborted) close();
    } catch (cause) {
      if (shouldResetContactCardSendKey(cause, hadSendId)) attempt.current = { key: crypto.randomUUID() };
      if (!controller.signal.aborted) setError(readableError(cause));
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  const heading = join ? t("groupNote.joinTitle") : t("groupNote.startTitle");
  return (
    <dialog
      ref={ref}
      className="contact-request-dialog group-note-dialog"
      aria-label={heading}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) close();
      }}
      onClose={close}
    >
      <div className="contact-request-heading">
        <h2>{heading}</h2>
        <button type="button" onClick={close} disabled={busy} aria-label={t("contactsUi.close")}>
          <Icon name="close" />
        </button>
      </div>
      {join ? (
        <div className="group-note-current">
          <p className="group-note-heading">{emojiText([join.summary.title, join.summary.format].filter(Boolean).join(" · "))}</p>
          <ol>
            {join.summary.entries.map((entry) => (
              <li key={`${entry.senderId ?? ""}:${entry.createdAt ?? ""}:${entry.text}`}>{emojiText(entry.text)}</li>
            ))}
          </ol>
          {join.summary.extra && <p className="group-note-extra">{emojiText(join.summary.extra)}</p>}
        </div>
      ) : (
        <div className="group-note-fields">
          <label>
            {t("groupNote.title")}
            <input value={title} maxLength={200} disabled={busy} onChange={(event) => setTitle(event.target.value)} />
          </label>
          <label>
            {t("groupNote.format")}
            <input
              value={format}
              maxLength={200}
              disabled={busy}
              placeholder={t("groupNote.formatPlaceholder")}
              onChange={(event) => setFormat(event.target.value)}
            />
          </label>
          <label>
            {t("groupNote.extra")}
            <textarea value={extra} maxLength={2000} disabled={busy} onChange={(event) => setExtra(event.target.value)} />
          </label>
        </div>
      )}
      <label className="group-note-entry">
        <span>{join ? `${join.summary.entries.length + 1}.` : "1."}</span>
        <input
          autoFocus
          value={text}
          maxLength={2000}
          disabled={busy}
          aria-label={t("groupNote.yourEntry")}
          placeholder={t("groupNote.yourEntry")}
          onChange={(event) => setText(event.target.value.replace(/[\r\n]+/g, " "))}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.nativeEvent.isComposing) void send();
          }}
        />
      </label>
      {error && (
        <p className="group-note-error" role="alert">
          {error}
        </p>
      )}
      <div className="contact-request-actions">
        <button type="button" disabled={busy} onClick={close}>
          {t("contactsUi.cancel")}
        </button>
        <button type="button" className="contact-primary-action" disabled={!ready} onClick={() => void send()}>
          {busy ? t("groupNote.sending") : join ? t("groupNote.addEntry") : t("groupNote.start")}
        </button>
      </div>
    </dialog>
  );
}

/** The composer's "Group Note" button, which opens the dialog to start a note in this group. */
export function GroupNoteStarter({ connection, account, threadId, enabled }: { connection: Connection; account: string; threadId: string; enabled: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button icon="list-ordered" label={t("groupNote.startTitle")} disabled={!enabled} onClick={() => setOpen(true)} />
      {open && <GroupNoteDialog connection={connection} account={account} threadId={threadId} target={{ kind: "start" }} close={() => setOpen(false)} />}
    </>
  );
}
