import { isClawBotChat, type NativeThread } from "@agent-wechat/shared";
import { threadBadgeCount } from "./thread-preview.ts";

export type ThreadFoldSupport = "supported" | "wecom_group" | "unsupported_chat" | "capability_missing";

/**
 * Classifies whether a chat supports folding into Minimized Groups and why not when unsupported.
 * Excludes File Transfer, ClawBot chats, WeCom groups (`@im.chatroom`), and system/customer-service/business chats.
 */
export function threadFoldSupport(
  threadId: string,
  thread: Pick<NativeThread, "classification"> | undefined,
  capabilities: Record<string, unknown>,
): ThreadFoldSupport {
  if (!threadId || threadId === "filehelper" || isClawBotChat(threadId)) return "unsupported_chat";
  if (threadId.endsWith("@im.chatroom")) return "wecom_group";
  const category = thread?.classification?.category;
  if (category === "system" || category === "openim_customer_service" || category === "business") return "unsupported_chat";
  const targets = capabilities.threadNotificationTargets;
  return Array.isArray(targets) && targets.includes(threadId.endsWith("@chatroom") ? "group" : "direct") ? "supported" : "capability_missing";
}

/**
 * Whether a chat supports folding into Minimized Groups.
 * Excludes File Transfer, ClawBot chats, WeCom groups (`@im.chatroom`), and system/customer-service/business chats.
 */
export function isThreadFoldSupported(
  threadId: string,
  thread: Pick<NativeThread, "classification"> | undefined,
  capabilities: Record<string, unknown>,
): boolean {
  return threadFoldSupport(threadId, thread, capabilities) === "supported";
}

/** Last activity timestamp in epoch milliseconds, or 0 when missing/unparseable. */
export function threadActivityTime(thread: Pick<NativeThread, "lastMessage">): number {
  const value = thread.lastMessage?.createdAt;
  if (!value) return 0;
  if (/^\d+$/.test(value)) return Number(value) * 1000;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : 0;
}

export type MinimizedGroupEntry = {
  kind: "minimized";
  threads: NativeThread[];
  latest: NativeThread;
  unreadChats: number;
  unreadMessages: number;
};

export type ChatSidebarItem = { kind: "thread"; thread: NativeThread } | MinimizedGroupEntry;

/** Folded threads currently inside Minimized Groups. */
export function minimizedThreads(threads: readonly NativeThread[]): NativeThread[] {
  return threads.filter((thread) => thread.folded === true);
}

/**
 * Splits active (`folded !== true`) and folded (`folded === true`) chats and inserts a single
 * synthetic Minimized Groups row at the sort position of the newest folded chat's timestamp,
 * always below pinned threads.
 */
export function buildChatSidebarItems(threads: readonly NativeThread[]): ChatSidebarItem[] {
  const active: NativeThread[] = [];
  const folded: NativeThread[] = [];
  for (const thread of threads) {
    if (thread.folded === true) folded.push(thread);
    else active.push(thread);
  }
  if (!folded.length) return active.map((thread) => ({ kind: "thread", thread }));

  let latest = folded[0];
  let latestTime = threadActivityTime(latest);
  let unreadChats = 0;
  let unreadMessages = 0;
  for (const thread of folded) {
    const time = threadActivityTime(thread);
    if (time > latestTime) {
      latest = thread;
      latestTime = time;
    }
    const unread = threadBadgeCount(thread);
    if (unread > 0) {
      unreadChats += 1;
      unreadMessages += unread;
    }
  }

  let insertAt = 0;
  while (insertAt < active.length && active[insertAt].pinned === true) insertAt += 1;
  if (latestTime > 0) {
    while (insertAt < active.length && threadActivityTime(active[insertAt]) >= latestTime) insertAt += 1;
  } else {
    insertAt = active.length;
  }

  const items: ChatSidebarItem[] = active.map((thread) => ({ kind: "thread", thread }));
  items.splice(insertAt, 0, {
    kind: "minimized",
    threads: folded,
    latest,
    unreadChats,
    unreadMessages,
  });
  return items;
}
