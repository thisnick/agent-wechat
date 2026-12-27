import { useState } from "react";
import type { MessageSummary, NativeMessage } from "@agent-wechat/shared";
import { ListOrdered } from "lucide-react";
import type { Connection } from "./connection.ts";
import { GroupNoteDialog } from "./group-note-dialog.tsx";
import { t } from "./i18n.ts";
import { MessageText } from "./message-text.tsx";
import "./group-note.css";

export type GroupNoteSummary = Extract<MessageSummary, { kind: "group_note" }>;

/** The note's text laid out as official clients write it, for a note whose body is empty. */
export function groupNoteText(summary: GroupNoteSummary): string {
  const head = [summary.title, summary.format].filter(Boolean).join("\n");
  const entries = summary.entries.map((entry, index) => `${index + 1}. ${entry.text}`).join("\n");
  return [head, entries, summary.extra].filter(Boolean).join("\n\n");
}

/** Whether this hub can send Group Notes to this chat. */
export function canSendGroupNote(capabilities: Record<string, unknown>, threadId: string | null | undefined): boolean {
  return capabilities.groupNoteSend === true && !!threadId?.endsWith("@chatroom");
}

/**
 * The newest loaded copy of a note: each entry posts a new copy, and joining builds on the newest,
 * as the official client does even when "Join" is clicked under an older copy.
 */
export function newestGroupNote(messages: readonly NativeMessage[], fallback: NativeMessage & { summary: GroupNoteSummary }) {
  let newest = fallback;
  for (const message of messages) {
    if (message.recall || message.threadId !== fallback.threadId || message.summary?.kind !== "group_note") continue;
    if (message.summary.noteId !== fallback.summary.noteId) continue;
    if ((message.createdAt ?? "") > (newest.createdAt ?? "")) newest = message as typeof fallback;
  }
  return newest;
}

/**
 * A Group Note (接龙): its whole text as the sender wrote it, then the entry count and, where the
 * hub can send one, "Join". Each new entry posts a new copy of the list, so every copy is its own
 * bubble.
 */
export function GroupNoteBubble({ message, connection }: { message: NativeMessage & { summary: GroupNoteSummary }; connection?: Connection }) {
  const [joining, setJoining] = useState<(NativeMessage & { summary: GroupNoteSummary }) | null>(null);
  const snapshot = connection?.session.snapshot();
  const joinable = !!snapshot?.account && canSendGroupNote(snapshot.capabilities, message.threadId);
  return (
    <div className="bubble group-note">
      <p>
        <MessageText text={message.body?.trim() ? message.body : groupNoteText(message.summary)} />
      </p>
      <div className="group-note-foot">
        <span className="group-note-count">
          <ListOrdered size={12} aria-hidden="true" />
          {t("messageSummary.groupNoteEntries", { count: message.summary.entries.length })}
        </span>
        {joinable && (
          <button
            type="button"
            className="group-note-join"
            onClick={() => connection && setJoining(newestGroupNote(connection.session.snapshot().messages, message))}
          >
            {t("groupNote.join")}
          </button>
        )}
      </div>
      {joining && connection && snapshot?.account && (
        <GroupNoteDialog
          connection={connection}
          account={snapshot.account}
          threadId={message.threadId}
          target={{ kind: "join", messageId: joining.id, summary: joining.summary }}
          close={() => setJoining(null)}
        />
      )}
    </div>
  );
}
