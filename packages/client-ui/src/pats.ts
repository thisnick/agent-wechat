import { isClawBotChat, isPatMessage, type NativeMessage } from "@agent-wechat/shared";
import { messageDate } from "./message-time.ts";

/** How long the official client offers Recall on your own pat. */
export const PAT_RECALL_MS = 120_000;

/** Milliseconds left to recall this pat at `now`; 0 when it can't be recalled. */
export function patRecallRemaining(message: NativeMessage, now = Date.now()): number {
  if (!isPatMessage(message) || message.direction !== "outgoing") return 0;
  const sent = messageDate(message.createdAt).getTime();
  return Number.isFinite(sent) ? Math.max(0, sent + PAT_RECALL_MS - now) : 0;
}

/** Whether a message is a pat too old to recall. Other messages aren't limited here. */
export function patRecallClosed(message: NativeMessage, now = Date.now()): boolean {
  return isPatMessage(message) && patRecallRemaining(message, now) === 0;
}

/**
 * Who "Pat" on this message's avatar pats: its sender, this account for our own message, or
 * the peer of a direct chat when no sender is stored. Empty in a group (`@chatroom` or
 * `@im.chatroom`) without a known sender, so the group itself is never offered, and in a
 * ClawBot chat, which takes no pats.
 */
export function patTargetOf(message: Pick<NativeMessage, "senderId" | "direction" | "threadId">, ownUsername: string | null | undefined): string {
  if (isClawBotChat(message.threadId)) return "";
  const sender = message.senderId?.trim();
  if (sender) return sender;
  if (message.direction === "outgoing") return ownUsername ?? "";
  const group = message.threadId.endsWith("@chatroom") || message.threadId.endsWith("@im.chatroom");
  return group ? "" : message.threadId;
}
