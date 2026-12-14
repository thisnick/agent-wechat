import { WECHAT_MESSAGE_TYPE, type NativeMessage } from "@agent-wechat/shared";
import { messageDate } from "./message-time.ts";

/** Maximum number of tiles rendered directly inside a collage bubble before `+N` overflow. */
export const MAX_COLLAGE_TILES = 9;

export type CollageLayout = "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9";

export type ConversationEntry =
  | { kind: "message"; id: string; message: NativeMessage }
  | { kind: "collage"; id: string; groupId: string; messages: NativeMessage[] };

/** True when a message is a non-recalled photo or video that can render inside a collage. */
export function isGroupableVisualMedia(message: NativeMessage): boolean {
  return !message.recall && (message.type === WECHAT_MESSAGE_TYPE.IMAGE || message.type === WECHAT_MESSAGE_TYPE.VIDEO);
}

/** Normalized non-empty media group ID for a visual media message or a recalled group member. */
export function mediaGroupId(message: NativeMessage): string | null {
  if (!isGroupableVisualMedia(message) && !message.recall) return null;
  const id = message.mediaGroup?.id?.trim();
  return id ? id : null;
}

/** Adaptive borderless grid layout token for a collage of `count` items (`>= 2`). */
export function collageLayout(count: number): CollageLayout {
  if (count <= 2) return "2";
  if (count === 3) return "3";
  if (count === 4) return "4";
  if (count === 5) return "5";
  if (count === 6) return "6";
  if (count === 7) return "7";
  if (count === 8) return "8";
  return "9";
}

function sameCalendarDay(a: string | null, b: string | null): boolean {
  return messageDate(a).toDateString() === messageDate(b).toDateString();
}

function senderKey(message: NativeMessage): string {
  return `${message.direction ?? ""}\0${(message.senderId ?? "").trim()}`;
}

/**
 * Group consecutive messages in a conversation that share a non-empty `mediaGroup.id`.
 *
 * Recalled rows that preserve `mediaGroup` stay visible as their normal recall notice and
 * never split the remaining non-recalled photos/videos on either side of them. If only one
 * non-recalled photo or video remains in a run, every row in the run renders as a normal
 * individual message rather than a degenerate collage.
 */
export function groupConversationMessages(messages: readonly NativeMessage[]): ConversationEntry[] {
  const entries: ConversationEntry[] = [];
  let index = 0;
  while (index < messages.length) {
    const first = messages[index];
    const groupId = mediaGroupId(first);
    if (!groupId) {
      entries.push({ kind: "message", id: first.id, message: first });
      index += 1;
      continue;
    }

    let anchorSender = isGroupableVisualMedia(first) ? senderKey(first) : null;
    let end = index + 1;
    while (end < messages.length) {
      const next = messages[end];
      if (
        next.accountId !== first.accountId ||
        next.threadId !== first.threadId ||
        mediaGroupId(next) !== groupId ||
        !sameCalendarDay(first.createdAt, next.createdAt)
      ) {
        break;
      }
      if (isGroupableVisualMedia(next)) {
        const nextSender = senderKey(next);
        if (anchorSender === null) {
          anchorSender = nextSender;
        } else if (anchorSender !== nextSender) {
          break;
        }
      }
      end += 1;
    }

    const run = messages.slice(index, end);
    const mediaItems = run.filter(isGroupableVisualMedia);
    if (mediaItems.length < 2) {
      for (const message of run) {
        entries.push({ kind: "message", id: message.id, message });
      }
    } else {
      const firstMediaIndex = run.findIndex(isGroupableVisualMedia);
      for (const leading of run.slice(0, firstMediaIndex)) {
        entries.push({ kind: "message", id: leading.id, message: leading });
      }
      entries.push({
        kind: "collage",
        id: mediaItems[0].id,
        groupId,
        messages: mediaItems,
      });
      for (const remaining of run.slice(firstMediaIndex)) {
        if (!isGroupableVisualMedia(remaining)) {
          entries.push({ kind: "message", id: remaining.id, message: remaining });
        }
      }
    }
    index = end;
  }
  return entries;
}

/** Map every message ID (including collage members) to its rendered `ConversationItem` anchor ID. */
export function buildMessageAnchorMap(entries: readonly ConversationEntry[]): Map<string, string> {
  const anchors = new Map<string, string>();
  for (const entry of entries) {
    if (entry.kind === "message") {
      anchors.set(entry.message.id, entry.id);
    } else {
      for (const message of entry.messages) {
        anchors.set(message.id, entry.id);
      }
    }
  }
  return anchors;
}

export function entryCreatedAt(entry: ConversationEntry): string | null {
  return entry.kind === "message" ? entry.message.createdAt : entry.messages[0].createdAt;
}

export function entryLastCreatedAt(entry: ConversationEntry): string | null {
  return entry.kind === "message" ? entry.message.createdAt : entry.messages[entry.messages.length - 1].createdAt;
}
