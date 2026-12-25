import { isRemindableMessage, NativeApiError, type MessageReminder, type NativeMessage, type NativeWeChatClient } from "@agent-wechat/shared";
import { formatLocale, t } from "./i18n.ts";
import { readableError } from "./readable-error.ts";

/** WeChat requires reminders to be strictly more than five minutes ahead. */
export const MIN_REMINDER_LEAD_SECONDS = 300;
const MIN_REMINDER_LEAD_MS = MIN_REMINDER_LEAD_SECONDS * 1000;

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
    return error.code === "reminder_uncertain" || error.status >= 500;
  }
  if (error instanceof DOMException && error.name === "AbortError") return false;
  return true;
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
  removingIds: string[];
  removeError: string;
};

export const EMPTY_REMINDERS_STATE: MessageRemindersState = Object.freeze({
  items: [],
  loading: false,
  loaded: false,
  error: "",
  permissionDenied: false,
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
  private readonly states = new Map<string, MessageRemindersState>();
  private readonly refreshControllers = new Map<string, { controller: AbortController; seq: number }>();
  private readonly generation = new Map<string, number>();
  private readonly listeners = new Set<() => void>();
  private seq = 0;
  private closed = false;

  constructor(client: RemindersClient) {
    this.client = client;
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
      this.update(accountId, {
        items: sortReminders(list.items),
        loading: false,
        loaded: true,
        error: "",
        permissionDenied: false,
      });
    } catch (error) {
      if (this.closed || this.gen(accountId) !== gen || this.refreshControllers.get(accountId)?.seq !== seq || isAbortError(error)) return;
      const denied = error instanceof NativeApiError && error.status === 403;
      this.update(accountId, {
        loading: false,
        error: denied ? t("messageReminders.permissionDeniedRead") : readableError(error),
        permissionDenied: denied,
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
      this.update(accountId, { items: nextItems, loaded: true, error: "", removeError: "" });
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
      this.update(accountId, {
        items: after.items.filter((item) => item.id !== reminderId),
        removingIds: after.removingIds.filter((id) => id !== reminderId),
        removeError: "",
      });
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
    this.refreshControllers.get(accountId)?.controller.abort();
    this.refreshControllers.delete(accountId);
    if (this.states.delete(accountId)) this.emit();
  }

  close(): void {
    this.closed = true;
    for (const item of this.refreshControllers.values()) item.controller.abort();
    this.refreshControllers.clear();
    this.states.clear();
  }
}

/**
 * Locate a message by `serverId` inside an open thread by checking loaded history and paging
 * older messages up to `maxPages`. Returns its local `id` if found, or `null` otherwise.
 */
export async function findMessageIdByServerId(
  session: {
    snapshot: () => { account: string | null; selected: string | null; loading: boolean; messages: NativeMessage[]; nextMessages?: string | null };
    older: () => Promise<void>;
  },
  accountId: string,
  threadId: string,
  serverId: string,
  signal: AbortSignal,
  maxPages = 8,
): Promise<string | null> {
  const sleep = (ms: number) =>
    new Promise<void>((resolve) => {
      if (signal.aborted) {
        resolve();
        return;
      }
      const timer = setTimeout(resolve, ms);
      signal.addEventListener(
        "abort",
        () => {
          clearTimeout(timer);
          resolve();
        },
        { once: true },
      );
    });

  let waitedForLoad = 0;
  for (let page = 0; page <= maxPages; page += 1) {
    if (signal.aborted) return null;
    const snap = session.snapshot();
    if (snap.account !== accountId || snap.selected !== threadId) {
      if (waitedForLoad < 20) {
        waitedForLoad += 1;
        await sleep(50);
        page -= 1;
        continue;
      }
      return null;
    }
    const found = snap.messages.find((m) => m.serverId === serverId);
    if (found) return found.id;
    if (snap.loading) {
      if (waitedForLoad >= 40) return null;
      waitedForLoad += 1;
      await sleep(50);
      page -= 1;
      continue;
    }
    const cursor = snap.nextMessages;
    if (!cursor || page >= maxPages) return null;
    await session.older();
    const after = session.snapshot();
    if (after.account !== accountId || after.selected !== threadId) return null;
    if (after.nextMessages === cursor) {
      const retryFound = after.messages.find((m) => m.serverId === serverId);
      return retryFound ? retryFound.id : null;
    }
  }
  return null;
}
