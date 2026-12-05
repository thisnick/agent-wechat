import type { MessageSummary } from "@agent-wechat/shared";
import { ListOrdered } from "lucide-react";
import { emojiText } from "./emoji-text.ts";
import { t } from "./i18n.ts";
import "./group-note.css";

export type GroupNoteSummary = Extract<MessageSummary, { kind: "group_note" }>;

/** The note's text laid out as official clients write it, for a note whose body is empty. */
export function groupNoteText(summary: GroupNoteSummary): string {
  const head = [summary.title, summary.format].filter(Boolean).join("\n");
  const entries = summary.entries.map((entry, index) => `${index + 1}. ${entry.text}`).join("\n");
  return [head, entries, summary.extra].filter(Boolean).join("\n\n");
}

/**
 * A Group Note (接龙): its whole text as the sender wrote it, then the entry count. Each new
 * entry posts a new copy of the list, so every copy is its own bubble.
 */
export function GroupNoteBubble({ body, summary }: { body: string; summary: GroupNoteSummary }) {
  return (
    <div className="bubble group-note">
      <p>{emojiText(body.trim() ? body : groupNoteText(summary))}</p>
      <div className="group-note-foot">
        <span className="group-note-count">
          <ListOrdered size={12} aria-hidden="true" />
          {t("messageSummary.groupNoteEntries", { count: summary.entries.length })}
        </span>
      </div>
    </div>
  );
}
