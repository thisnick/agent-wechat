import { isRemindableMessage, NativeApiError, type MessageReminder, type NativeMessage, type NativeWeChatClient } from "@agent-wechat/shared";
import { formatLocale, t } from "./i18n.ts";
import { isUnsupportedHubRoute, readableError } from "./readable-error.ts";
import { MAX_REVEAL_PAGES, type MessageRevealOutcome } from "./session-reveal.ts";

/** WeChat requires reminders to be strictly more than five minutes ahead. */
export const MIN_REMINDER_LEAD_SECONDS = 300;
const MIN_REMINDER_LEAD_MS = MIN_REMINDER_LEAD_SECONDS * 1000;
const MAX_TIMER_MS = 0x7fff_ffff;
const DUE_REFRESH_BUFFER_MS = 1000;

/** Threads where WeChat delivers due message reminder cards (standalone native + official clustering). */
export const REMINDER_NOTIFICATION_THREADS: ReadonlySet<string> = new Set(["gh_245d55d57927", "notifymessage", "notification_messages"]);

const DEFINITE_REMINDER_REFUSAL_CODES: ReadonlySet<string> = new Set([
  "reminder_refused",
  "service_stopping",
  "auth_required",
  "session_superseded",
  "forbidden",
  "unauthorized",
  "invalid_reminder_time",
  "invalid_reminder_id",
  "reminder_message_unsupported",
  "message_not_found",
  "message_recalled",
]);

export type ReminderPresetId = "in_15m" | "in_1h" | "tonight_8pm" | "tomorrow_9am";

export type ReminderPreset = {
  id: ReminderPresetId;
  label: string;
  date: Date;
};

/** Whether a message can have a reminder set from the chat UI. */
export function canRemindMessage(message: NativeMessage): boolean {
  return isRemindableMessage(message);
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

/** Format a local Date into HTML `<input type="date">` (`YYYY-MM-DD`). */
export function formatDateInputValue(date: Date): string {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

/** Format a local Date into HTML `<input type="time">` (`HH:MM`). */
export function formatTimeInputValue(date: Date): string {
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

/** Parse `<input type="date">` and `<input type="time">` strings into a local Date, or `null` if invalid. */
export function parseLocalDateTime(dateStr: string, timeStr: string): Date | null {
  const dm = /^(\d{4})-(\d{2})-(\d{2})$/.exec(dateStr.trim());
  const tm = /^(\d{2}):(\d{2})(?::(\d{2}))?$/.exec(timeStr.trim());
  if (!dm || !tm) return null;
  const year = Number(dm[1]);
  const month = Number(dm[2]);
  const day = Number(dm[3]);
  const hour = Number(tm[1]);
  const minute = Number(tm[2]);
  const second = tm[3] ? Number(tm[3]) : 0;
  const date = new Date(year, month - 1, day, hour, minute, second, 0);
  if (
    Number.isNaN(date.getTime()) ||
    date.getFullYear() !== year ||
    date.getMonth() !== month - 1 ||
    date.getDate() !== day ||
    date.getHours() !== hour ||
    date.getMinutes() !== minute
  ) {
    return null;
  }
  return date;
}

/** Format a local Date as an RFC 3339 timestamp with UTC `Z` suffix (`YYYY-MM-DDTHH:MM:SSZ`). */
export function toRfc3339Utc(date: Date): string {
  return date.toISOString().replace(/\.\d{3}Z$/, "Z");
}

/** Quick preset times relative to `now`, matching the reminder dialog chips. */
export function buildReminderPresets(now = new Date()): ReminderPreset[] {
  const in15m = new Date(now.getTime() + 15 * 60 * 1000);
  in15m.setSeconds(0, 0);
  if (in15m.getTime() <= now.getTime() + MIN_REMINDER_LEAD_MS) {
    in15m.setMinutes(in15m.getMinutes() + 1);
  }

  const in1h = new Date(now.getTime() + 60 * 60 * 1000);
  in1h.setSeconds(0, 0);

  const tonight = new Date(now.getFullYear(), now.getMonth(), now.getDate(), 20, 0, 0, 0);
  const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1, 9, 0, 0, 0);

  const presets: ReminderPreset[] = [
    { id: "in_15m", label: t("messageReminders.preset15Min"), date: in15m },
    { id: "in_1h", label: t("messageReminders.preset1Hour"), date: in1h },
  ];
  if (tonight.getTime() > now.getTime() + MIN_REMINDER_LEAD_MS) {
    presets.push({ id: "tonight_8pm", label: t("messageReminders.presetTonight"), date: tonight });
  }
  presets.push({ id: "tomorrow_9am", label: t("messageReminders.presetTomorrow"), date: tomorrow });
  return presets;
}

/** Validate a chosen reminder time against `now` (must be strictly >5 min ahead and within 32-bit Unix seconds). */
export function validateReminderTime(date: Date | null, now = new Date()): string | null {
  if (!date || Number.isNaN(date.getTime())) return t("messageReminders.invalidTime");
  const unixSec = Math.floor(date.getTime() / 1000);
  const nowSec = Math.floor(now.getTime() / 1000);
  if (unixSec <= nowSec + MIN_REMINDER_LEAD_SECONDS) return t("messageReminders.tooSoon");
  if (unixSec > 0xffffffff) return t("messageReminders.invalidTime");
  return null;
}

/** Whether a create-reminder error leaves the outcome uncertain (never auto-retry; check the list first). */
export function isUncertainReminderError(error: unknown): boolean {
  if (error instanceof NativeApiError) {
    if (error.code === "reminder_uncertain") return true;
    if (DEFINITE_REMINDER_REFUSAL_CODES.has(error.code)) return false;
    return error.status >= 500 || error.status === 408;
  }
  if (error instanceof DOMException && error.name === "AbortError") return false;
  return true;
}

/** Reminders whose scheduled time is still in the future (or unparseable, kept defensively). */
export function activeUpcomingReminders(items: readonly MessageReminder[], nowMs = Date.now()): MessageReminder[] {
  return items.filter((item) => {
    const dueMs = Date.parse(item.remindAt);
    return Number.isNaN(dueMs) || dueMs > nowMs;
  });
}

/** Delay in milliseconds until the soonest upcoming reminder falls due, or `null` when none are ahead. */
export function nextReminderDueDelayMs(items: readonly MessageReminder[], nowMs = Date.now(), bufferMs = DUE_REFRESH_BUFFER_MS): number | null {
  let soonest: number | null = null;
  for (const item of items) {
    const dueMs = Date.parse(item.remindAt);
    if (Number.isNaN(dueMs) || dueMs <= nowMs) continue;
    if (soonest === null || dueMs < soonest) soonest = dueMs;
  }
  if (soonest === null) return null;
  return Math.min(Math.max(1, soonest - nowMs + bufferMs), MAX_TIMER_MS);
}

/** Format an upcoming reminder timestamp concisely (e.g. "Today, 8:00 PM · In 3h", "Tomorrow, 9:00 AM", "Dec 27, 6:00 PM"). */
export function formatReminderWhen(iso: string, now = new Date()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const locale = formatLocale();
  const timeText = date.toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfTarget = new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  const dayDiff = Math.round((startOfTarget - startOfToday) / (24 * 60 * 60 * 1000));

  let prefix: string;
  if (dayDiff === 0) {
    prefix = t("messageReminders.whenToday", { time: timeText });
  } else if (dayDiff === 1) {
    prefix = t("messageReminders.whenTomorrow", { time: timeText });
  } else {
    const dateText = date.toLocaleDateString(locale, {
      month: "short",
      day: "numeric",
      ...(date.getFullYear() !== now.getFullYear() ? { year: "numeric" } : {}),
    });
    prefix = t("messageReminders.whenDate", { date: dateText, time: timeText });
  }

  const deltaMin = Math.round((date.getTime() - now.getTime()) / 60000);
  if (dayDiff === 0 && deltaMin > 0 && deltaMin < 12 * 60) {
    if (deltaMin < 60) return t("messageReminders.whenRelativeMin", { when: prefix, minutes: deltaMin });
    const hours = Math.round(deltaMin / 60);
    return t("messageReminders.whenRelativeHours", { when: prefix, hours });
  }
  return prefix;
}

export type MessageRemindersState = {
  items: MessageReminder[];
  loading: boolean;
  loaded: boolean;
  error: string;
  permissionDenied: boolean;
  routeUnsupported: boolean;
  removingIds: string[];
  removeError: string;
};

export const EMPTY_REMINDERS_STATE: MessageRemindersState = Object.freeze({
  items: [],
  loading: false,
  loaded: false,
  error: "",
  permissionDenied: false,
  routeUnsupported: false,
  removingIds: [],
  removeError: "",
});

type RemindersClient = Pick<NativeWeChatClient, "messageReminders" | "addMessageReminder" | "removeMessageReminder">;

function isAbortError(error: unknown): boolean {
  return error instanceof DOMException && error.name === "AbortError";
}

function sortReminders(items: MessageReminder[]): MessageReminder[] {
  return [...items].sort((a, b) => a.remindAt.localeCompare(b.remindAt) || a.id.localeCompare(b.id));
}

/** Per-connection reactive store for upcoming message reminders across accounts. */
export class MessageRemindersStore {
  private readonly client: RemindersClient;
  private readonly now: () => number;
  private readonly dueBufferMs: number;
  private readonly states = new Map<string, MessageRemindersState>();
  private readonly refreshControllers = new Map<string, { controller: AbortController; seq: number }>();
  private readonly dueTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly generation = new Map<string, number>();
  private readonly listeners = new Set<() => void>();
  private seq = 0;
  private closed = false;

  constructor(client: RemindersClient, now: () => number = Date.now, dueBufferMs = DUE_REFRESH_BUFFER_MS) {
    this.client = client;
    this.now = now;
    this.dueBufferMs = dueBufferMs;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  state(accountId: string): MessageRemindersState {
    return this.states.get(accountId) ?? EMPTY_REMINDERS_STATE;
  }

  private gen(accountId: string): number {
    return this.generation.get(accountId) ?? 0;
  }

  private emit(): void {
    for (const listener of this.listeners) listener();
  }

  private clearDueTimer(accountId: string): void {
    const existing = this.dueTimers.get(accountId);
    if (existing !== undefined) {
      clearTimeout(existing);
      this.dueTimers.delete(accountId);
    }
  }

  /** Schedule a single one-shot timer for the soonest upcoming reminder; never polls. */
  private scheduleDueCheck(accountId: string, items: readonly MessageReminder[]): void {
    this.clearDueTimer(accountId);
    if (this.closed) return;
    const delay = nextReminderDueDelayMs(items, this.now(), this.dueBufferMs);
    if (delay === null) return;
    const gen = this.gen(accountId);
    const timer = setTimeout(() => {
      this.dueTimers.delete(accountId);
      if (this.closed || this.gen(accountId) !== gen) return;
      const current = this.state(accountId);
      const remaining = activeUpcomingReminders(current.items, this.now());
      if (remaining.length < current.items.length) {
        this.update(accountId, { items: remaining });
        this.scheduleDueCheck(accountId, remaining);
        void this.refresh(accountId);
      } else {
        // Reminder was >24.8 days out and hit the 32-bit timer clamp; arm the remainder.
        this.scheduleDueCheck(accountId, current.items);
      }
    }, delay);
    const maybeUnref = (timer as unknown as { unref?: () => void } | null)?.unref;
    if (typeof maybeUnref === "function") maybeUnref.call(timer);
    this.dueTimers.set(accountId, timer);
  }

  private update(accountId: string, patch: Partial<MessageRemindersState>): MessageRemindersState {
    const current = this.states.get(accountId) ?? EMPTY_REMINDERS_STATE;
    const next: MessageRemindersState = { ...current, ...patch };
    this.states.set(accountId, next);
    this.emit();
    return next;
  }

  async refresh(accountId: string): Promise<void> {
    if (this.closed || !accountId) return;
    this.refreshControllers.get(accountId)?.controller.abort();
    const controller = new AbortController();
    const seq = ++this.seq;
    const gen = this.gen(accountId);
    this.refreshControllers.set(accountId, { controller, seq });
    this.update(accountId, { loading: true, error: "", removeError: "", permissionDenied: false });
    try {
      const list = await this.client.messageReminders(accountId, controller.signal);
      if (this.closed || this.gen(accountId) !== gen || this.refreshControllers.get(accountId)?.seq !== seq) return;
      const sorted = sortReminders(list.items);
      this.update(accountId, {
        items: sorted,
        loading: false,
        loaded: true,
        error: "",
        permissionDenied: false,
        routeUnsupported: false,
      });
      this.scheduleDueCheck(accountId, sorted);
    } catch (error) {
      if (this.closed || this.gen(accountId) !== gen || this.refreshControllers.get(accountId)?.seq !== seq || isAbortError(error)) return;
      if (isUnsupportedHubRoute(error)) {
        this.clearDueTimer(accountId);
        this.update(accountId, {
          items: [],
          loading: false,
          loaded: false,
          error: "",
          permissionDenied: false,
          routeUnsupported: true,
        });
        return;
      }
      const denied = error instanceof NativeApiError && error.status === 403;
      this.update(accountId, {
        loading: false,
        error: denied ? t("messageReminders.permissionDeniedRead") : readableError(error),
        permissionDenied: denied,
        routeUnsupported: false,
      });
    } finally {
      if (this.refreshControllers.get(accountId)?.seq === seq) this.refreshControllers.delete(accountId);
    }
  }

  /** Create one reminder and optimistically insert it soonest-first into the account list. */
  async add(accountId: string, messageId: string, remindAt: string, signal?: AbortSignal): Promise<MessageReminder> {
    const gen = this.gen(accountId);
    const created = await this.client.addMessageReminder(accountId, { messageId, remindAt }, signal);
    if (!this.closed && this.gen(accountId) === gen) {
      const current = this.state(accountId);
      const nextItems = sortReminders([...current.items.filter((item) => item.id !== created.id), created]);
      this.update(accountId, { items: nextItems, loaded: true, error: "", removeError: "", routeUnsupported: false });
      this.scheduleDueCheck(accountId, nextItems);
    }
    return created;
  }

  /** Remove one reminder by ID; reports inline error without dropping the item on failure. */
  async remove(accountId: string, reminderId: string): Promise<boolean> {
    if (this.closed || !accountId) return false;
    const current = this.state(accountId);
    if (current.removingIds.includes(reminderId)) return false;
    const gen = this.gen(accountId);
    this.update(accountId, {
      removingIds: [...current.removingIds, reminderId],
      removeError: "",
    });
    try {
      await this.client.removeMessageReminder(accountId, reminderId);
      if (this.closed || this.gen(accountId) !== gen) return false;
      const after = this.state(accountId);
      const nextItems = after.items.filter((item) => item.id !== reminderId);
      this.update(accountId, {
        items: nextItems,
        removingIds: after.removingIds.filter((id) => id !== reminderId),
        removeError: "",
      });
      this.scheduleDueCheck(accountId, nextItems);
      return true;
    } catch (error) {
      if (this.closed || this.gen(accountId) !== gen) return false;
      const after = this.state(accountId);
      const msg = error instanceof NativeApiError && error.status === 403 ? t("messageReminders.permissionDeniedAdmin") : readableError(error);
      this.update(accountId, {
        removingIds: after.removingIds.filter((id) => id !== reminderId),
        removeError: msg,
      });
      return false;
    }
  }

  clearAccount(accountId: string): void {
    this.generation.set(accountId, this.gen(accountId) + 1);
    this.clearDueTimer(accountId);
    this.refreshControllers.get(accountId)?.controller.abort();
    this.refreshControllers.delete(accountId);
    if (this.states.delete(accountId)) this.emit();
  }

  close(): void {
    this.closed = true;
    for (const timer of this.dueTimers.values()) clearTimeout(timer);
    this.dueTimers.clear();
    for (const item of this.refreshControllers.values()) item.controller.abort();
    this.refreshControllers.clear();
    this.states.clear();
  }
}

/** Route fields used to confirm a reminder jump is still on its target chat view. */
export type ReminderJumpRoute = {
  name: string;
  account?: string;
  thread?: string;
};

/** Whether `route` is currently showing the target account's chat view for `threadId`. */
export function isOnReminderChatRoute(route: ReminderJumpRoute | null | undefined, accountId: string, threadId: string): boolean {
  if (!route) return false;
  return route.name === "chat" && route.account === accountId && route.thread === threadId;
}

/**
 * Owns one in-flight reminder jump so leaving the chat view, switching chat or account,
 * starting another jump, or unmounting cancels paging and suppresses completion callbacks.
 */
export class ReminderJumpController {
  private active: { controller: AbortController; accountId: string; threadId: string } | null = null;

  /** Cancel any in-flight jump immediately. */
  cancel(): void {
    const prev = this.active;
    if (!prev) return;
    this.active = null;
    prev.controller.abort();
  }

  /** Cancel the active jump whenever the user leaves its account, chat, or chat view. */
  syncContext(accountId: string | null, route: ReminderJumpRoute | null | undefined): void {
    const active = this.active;
    if (!active) return;
    if (!accountId || accountId !== active.accountId || !isOnReminderChatRoute(route, active.accountId, active.threadId)) {
      this.cancel();
    }
  }

  /** Start a bounded jump to `reminder`, cancelling any previous jump first. */
  start({
    accountId,
    reminder,
    select,
    reveal,
    getRoute,
    onFound,
    onNotFound,
    onLimitReached,
    maxPages = MAX_REVEAL_PAGES,
  }: {
    accountId: string;
    reminder: MessageReminder;
    select: (threadId: string) => void;
    reveal: (serverId: string, signal: AbortSignal, maxPages: number) => Promise<MessageRevealOutcome>;
    getRoute: () => ReminderJumpRoute | null | undefined;
    onFound: (threadId: string, messageId: string) => void;
    onNotFound?: (threadId: string) => void;
    onLimitReached?: (threadId: string) => void;
    maxPages?: number;
  }): Promise<void> {
    this.cancel();
    const controller = new AbortController();
    const entry = { controller, accountId, threadId: reminder.threadId };
    this.active = entry;
    select(reminder.threadId);
    return reveal(reminder.serverId, controller.signal, maxPages)
      .then((outcome) => {
        if (this.active !== entry || controller.signal.aborted) return;
        this.active = null;
        if (!isOnReminderChatRoute(getRoute(), accountId, reminder.threadId)) return;
        if (outcome.status === "found") {
          onFound(reminder.threadId, outcome.message.id);
        } else if (outcome.status === "not_found") {
          onNotFound?.(reminder.threadId);
        } else if (outcome.status === "limit_reached") {
          onLimitReached?.(reminder.threadId);
        }
      })
      .catch(() => {
        if (this.active === entry) this.active = null;
      });
  }
}
