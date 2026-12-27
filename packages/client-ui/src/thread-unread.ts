import { NativeApiError, type NativeThread } from "@agent-wechat/shared";
import { subscribeLanguage, t } from "./i18n.ts";
import { readableError, type HubSession } from "./session.ts";
import { threadBadgeCount } from "./thread-preview.ts";

const UNSUPPORTED_UNREAD_THREAD_IDS = new Set([
  "brandsessionholder",
  "brandservicesessionholder",
  "@placeholder_foldgroup",
  "@opencustomerservicemsg",
  "wa_app_kefu_message",
  "notifymessage",
  "notification_messages",
  "fmessage",
  "medianote",
  "floatbottle",
  "qmessage",
  "tmessage",
  "weibo",
  "qqmail",
  "mphelper",
  "readerapp",
  "qqsafe",
]);

/**
 * Whether the daemon's `PUT /threads/{thread}/unread-mark` supports marking this chat unread:
 * ordinary direct chats (including File Transfer), groups, WeCom and ClawBot chats — not official/business
 * accounts, customer-service chats, `@app` peers, built-in holders, or the account itself.
 */
export function supportsThreadUnreadMark(thread: Pick<NativeThread, "id" | "kind" | "classification"> | undefined, ownUsername?: string | null): boolean {
  if (!thread) return false;
  const id = thread.id.trim();
  if (!id || (ownUsername && id === ownUsername)) return false;
  if (UNSUPPORTED_UNREAD_THREAD_IDS.has(id)) return false;
  if (id.startsWith("gh_") || id.startsWith("phacct_")) return false;
  if (id.endsWith("@app") || id.endsWith("@kefu.openim")) return false;
  const category = thread.classification?.category;
  const namespace = thread.classification?.namespace;
  if (category === "business" || category === "openim_customer_service") return false;
  if (namespace === "openim_customer_service") return false;
  return true;
}

export type ThreadUnreadState = {
  supported: boolean;
  unread: boolean;
  canMarkRead: boolean;
  busy: boolean;
  disabled: boolean;
  permissionDenied: boolean;
  error: string;
  canRetry: boolean;
  announcement: string;
};

type PhoneNotificationResult = {
  projection?: unknown;
  phoneNotification?: {
    state?: string;
    retryable?: boolean;
  };
};

/**
 * Per-thread controller for manual Mark as unread (`PUT /unread-mark`) and Mark as read
 * (`POST /read-state`) actions in the chat list row menu.
 */
export class ThreadUnread {
  private value: ThreadUnreadState;
  private listeners = new Set<() => void>();
  private stopped = false;
  private busy = false;
  private permissionDenied = false;
  private error = "";
  private canRetry = false;
  private partialRemoteUnread = false;
  private lastAction: "unread" | "read" | null = null;
  private announcement = "";
  private stop: (() => void)[];
  private session: HubSession;
  private account: string;
  private threadId: string;

  constructor(session: HubSession, account: string, threadId: string) {
    this.session = session;
    this.account = account;
    this.threadId = threadId;
    this.value = this.read();
    this.stop = [session.subscribe(this.update), subscribeLanguage(this.update)];
  }

  snapshot = (): ThreadUnreadState => this.value;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  private read(): ThreadUnreadState {
    const snap = this.session.snapshot();
    const thread = snap.threads.find((item) => item.id === this.threadId);
    const ownUsername = snap.accounts.find((item) => item.id === this.account)?.ownUsername ?? null;
    const badge = thread ? threadBadgeCount(thread) : 0;
    const unread = badge > 0;
    const supported = supportsThreadUnreadMark(thread, ownUsername);
    const canMarkRead = unread && Boolean(thread?.readStateVersion);
    const disconnected = this.stopped || snap.account !== this.account || !snap.connected;
    const disabled = disconnected || this.busy || this.permissionDenied || (!unread && !supported) || (unread && !canMarkRead);

    return {
      supported,
      unread,
      canMarkRead,
      busy: this.busy,
      disabled,
      permissionDenied: this.permissionDenied,
      error: this.error,
      canRetry: this.canRetry,
      announcement: this.announcement,
    };
  }

  private update = (): void => {
    if (this.stopped) return;
    const snap = this.session.snapshot();
    const thread = snap.threads.find((item) => item.id === this.threadId);
    const unread = thread ? threadBadgeCount(thread) > 0 : false;
    // Clear stale retryable failures or partial-remote unread warnings once the thread reaches the desired state.
    // Keep non-retryable "Marked read here, but could not notify other devices" messages, which belong at badge 0.
    const clearUnreadWarning = !unread && (this.partialRemoteUnread || (this.lastAction === "read" && this.canRetry));
    const clearMarkUnreadFailure = unread && this.lastAction === "unread" && !this.partialRemoteUnread && this.canRetry;
    if (!this.busy && (clearUnreadWarning || clearMarkUnreadFailure)) {
      this.partialRemoteUnread = false;
      this.error = "";
      this.canRetry = false;
      this.lastAction = null;
    }
    const next = this.read();
    if ((Object.keys(next) as (keyof ThreadUnreadState)[]).some((key) => next[key] !== this.value[key])) {
      this.value = next;
      for (const listener of this.listeners) listener();
    }
  };

  async markUnread(): Promise<void> {
    if (this.stopped || this.busy || this.permissionDenied) return;
    const snap = this.session.snapshot();
    if (snap.account !== this.account || !snap.connected) return;
    const thread = snap.threads.find((item) => item.id === this.threadId);
    const ownUsername = snap.accounts.find((item) => item.id === this.account)?.ownUsername ?? null;
    if (!supportsThreadUnreadMark(thread, ownUsername)) return;

    const retryingPartial = this.partialRemoteUnread;
    this.busy = true;
    this.error = "";
    this.canRetry = false;
    this.partialRemoteUnread = false;
    this.lastAction = "unread";
    this.announcement = t("conversationRow.markingUnread");
    this.update();

    try {
      const result = await this.session.markUnread(this.threadId);
      if (this.stopped) return;
      if (result.remoteSync === "failed" || result.remoteSync === "rejected") {
        this.partialRemoteUnread = true;
        this.error = t("conversationRow.markedUnreadRemoteFailed");
        this.canRetry = result.remoteSync === "failed";
        this.announcement = this.error;
      } else {
        this.partialRemoteUnread = false;
        this.error = "";
        this.canRetry = false;
        this.lastAction = null;
        this.announcement = t("conversationRow.markedUnread");
      }
    } catch (caught) {
      if (this.stopped) return;
      if (caught instanceof NativeApiError && caught.status === 403) {
        this.permissionDenied = true;
        this.error = t("conversationRow.readStatePermission");
        this.canRetry = false;
      } else if (caught instanceof NativeApiError && caught.code === "ordinary_thread_required") {
        this.error = t("conversationRow.markUnreadUnsupported");
        this.canRetry = false;
      } else {
        this.error = readableError(caught);
        this.canRetry = true;
        // Other devices may still not know, so the chat being unread here doesn't settle this failure.
        this.partialRemoteUnread = retryingPartial;
      }
      this.announcement = this.error;
    } finally {
      this.busy = false;
      this.update();
    }
  }

  async markRead(): Promise<void> {
    if (this.stopped || this.busy || this.permissionDenied) return;
    const snap = this.session.snapshot();
    if (snap.account !== this.account || !snap.connected) return;

    this.busy = true;
    this.error = "";
    this.canRetry = false;
    this.partialRemoteUnread = false;
    this.lastAction = "read";
    this.announcement = t("conversationRow.markingRead");
    this.update();

    try {
      const result = (await this.session.markRead(this.threadId)) as PhoneNotificationResult | null | undefined;
      if (this.stopped) return;
      const notifyState = result?.phoneNotification?.state;
      if (result?.projection === null) {
        this.error = t("conversationRow.markReadFailed");
        this.canRetry = result?.phoneNotification?.retryable === true;
        this.announcement = this.error;
      } else if (notifyState === "needs_review" || notifyState === "rejected") {
        this.error = t("conversationRow.markedReadRemoteFailed");
        this.canRetry = false;
        this.announcement = this.error;
      } else {
        this.error = "";
        this.canRetry = false;
        this.lastAction = null;
        this.announcement = t("conversationRow.markedRead");
      }
    } catch (caught) {
      if (this.stopped) return;
      if (caught instanceof NativeApiError && caught.status === 403) {
        this.permissionDenied = true;
        this.error = t("conversationRow.readStatePermission");
        this.canRetry = false;
      } else {
        this.error = readableError(caught);
        this.canRetry = true;
      }
      this.announcement = this.error;
    } finally {
      this.busy = false;
      this.update();
    }
  }

  async toggle(): Promise<void> {
    if (this.value.unread) await this.markRead();
    else await this.markUnread();
  }

  async retry(): Promise<void> {
    if (this.lastAction === "read") await this.markRead();
    else if (this.lastAction === "unread") await this.markUnread();
  }

  dismiss(): void {
    this.partialRemoteUnread = false;
    this.error = "";
    this.canRetry = false;
    this.lastAction = null;
    this.update();
  }

  close(): void {
    this.stopped = true;
    for (const stop of this.stop) stop();
    this.listeners.clear();
  }
}
