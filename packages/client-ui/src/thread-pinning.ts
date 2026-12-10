import type { NativeOperation } from "@agent-wechat/shared";
import { GroupMutations, groupEnded } from "./group-creation.ts";
import { subscribeLanguage, t } from "./i18n.ts";
import { readableError, type HubSession } from "./session.ts";

type Field = "pinned" | "muted";
export type PreferenceState<K extends Field> = Record<K, boolean | null> & {
  supported: boolean;
  disabled: boolean;
  busy: boolean;
  saving: boolean;
  preview?: boolean;
  uncertain: boolean;
  error: string;
  announcement: string;
};

export function confirmedPreference(operation: NativeOperation | undefined, field: Field | "folded"): boolean {
  const result = operation?.result as Record<string, unknown> | undefined;
  if (operation?.state !== "succeeded") return false;
  if (operation.kind === "contact_mutation") {
    return (
      (result?.remoteOutcome === "accepted" || (result?.remoteOutcome === "not_applicable" && result.changed === false)) &&
      (result?.profileProjection === "complete" || result?.profileProjection === "superseded")
    );
  }
  const remoteSettled = result?.remoteOutcome === "accepted" || (result?.remoteOutcome === "not_applicable" && result.changed === false);
  return remoteSettled && (result?.profileProjection === "complete" || (field === "muted" && result?.profileProjection === "partial"));
}

/** One view of canonical state and the shared account/target mutation receipt. */
export class ThreadPreference<K extends Field> {
  private value: PreferenceState<K>;
  private field: K;
  private action: "pin" | "mute";
  private listeners = new Set<() => void>();
  private stopped = false;
  private syncing = false;
  private submitting = false;
  private syncError = "";
  private synced = "";
  private reconciling?: Promise<void>;
  private stop: (() => void)[];
  private session: HubSession;
  private mutations: GroupMutations;
  private account: string;
  private thread: string;
  constructor(session: HubSession, mutations: GroupMutations, account: string, thread: string, field: K) {
    this.field = field;
    this.action = field === "pinned" ? "pin" : "mute";
    this.session = session;
    this.mutations = mutations;
    this.account = account;
    this.thread = thread;
    // Activation already obtains a fresh ordered inventory before enabling
    // controls. Completed receipts must not add one status request per row.
    const receipt = mutations.snapshot().receipt;
    if (receipt?.input.action === this.action && confirmedPreference(receipt.operation, this.field)) this.synced = receipt.key;
    this.value = this.read();
    this.stop = [session.subscribe(this.update), mutations.subscribe(this.update), subscribeLanguage(this.update)];
    this.update();
  }
  snapshot = (): PreferenceState<K> => this.value;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private read(): PreferenceState<K> {
    const session = this.session.snapshot();
    const operation = this.mutations.snapshot();
    const receipt = operation.receipt;
    const change = receipt?.input.action === this.action ? receipt : undefined;
    const result = change?.operation?.result as Record<string, unknown> | undefined;
    const thread = session.threads.find((item) => item.id === this.thread);
    const enabled = typeof thread?.[this.field] === "boolean" ? thread[this.field]! : null;
    const targets = this.field === "pinned" ? session.capabilities.threadPinningTargets : session.capabilities.threadNotificationTargets;
    const supported = this.thread !== "filehelper" && Array.isArray(targets) && targets.includes(this.thread.endsWith("@chatroom") ? "group" : "direct");
    // A lost reply on a pin or mute is safe to repeat: the user just sets it again.
    const retryable = change?.operation?.state === "failed" && result?.retryable === true;
    const uncertain =
      !!change &&
      !change.notAdmitted &&
      ((!change.operation && !operation.busy) ||
        change.operation?.state === "needs_review" ||
        (result?.remoteOutcome === "unknown" && ["succeeded", "failed", "rejected", "cancelled"].includes(change.operation?.state ?? "") && !retryable) ||
        (!!operation.error && !groupEnded(change.operation)));
    const pending = !!receipt && !receipt.notAdmitted && (!groupEnded(receipt.operation) || receipt.operation?.state === "needs_review");
    const confirmed = confirmedPreference(change?.operation, this.field);
    const needsSync = confirmed && this.synced !== change!.key;
    const busy = operation.busy || this.syncing || (pending && !uncertain) || (needsSync && !this.syncError);
    const saving = busy && (!!change || this.syncing);
    const isPin = this.field === "pinned";
    const noun = isPin ? "pin" : "notification";
    let error = this.syncError;
    if (change?.notAdmitted) {
      error =
        change.admissionStatus === 403
          ? isPin
            ? t("threadPinning.accessKeyCanTChange")
            : t("threadPinning.accessKeyCanTChange2")
          : change.admissionStatus === 409
            ? isPin
              ? t("threadPinning.pinningUnavailableRefreshChatCheck")
              : t("threadPinning.notificationsUnavailableRefreshChatCheck")
            : isPin
              ? t("threadPinning.couldnTPinChatRefresh")
              : t("threadPinning.couldnTChangeNotificationsRefresh");
    } else if (retryable) error = isPin ? t("threadPinning.pinChangeUnconfirmed") : t("threadPinning.notificationChangeUnconfirmed");
    else if (change?.operation && ["rejected", "failed", "cancelled"].includes(change.operation.state))
      error = isPin ? t("threadPinning.pinChangeNotApplied") : t("threadPinning.notificationChangeNotApplied");
    else if (operation.error && change && !uncertain && !confirmed) error = operation.error;
    const announcement = saving
      ? isPin
        ? t("threadPinning.savingPin")
        : t("threadPinning.savingNotification")
      : uncertain
        ? isPin
          ? t("threadPinning.pinChangeNeedsCheck")
          : t("threadPinning.notificationChangeNeedsCheck")
        : error ||
          (enabled === null
            ? isPin
              ? t("threadPinning.pinStateUnavailable")
              : t("threadPinning.notificationStateUnavailable")
            : enabled
              ? isPin
                ? t("threadPinning.chatPinned")
                : t("threadPinning.notificationsMuted")
              : isPin
                ? t("threadPinning.chatUnpinned")
                : t("threadPinning.notificationsUnmuted"));
    return {
      [this.field]: enabled,
      preview:
        isPin && change?.input.action === "pin" && saving && (this.submitting || !!change.operation) && !uncertain && !error && !change.notAdmitted
          ? change.input.pinned
          : undefined,
      supported,
      busy,
      saving,
      uncertain,
      error,
      announcement,
      disabled:
        this.stopped ||
        session.account !== this.account ||
        !session.connected ||
        !supported ||
        enabled === null ||
        busy ||
        pending ||
        uncertain ||
        needsSync ||
        change?.admissionStatus === 403,
    } as PreferenceState<K>;
  }
  private update = (): void => {
    if (this.stopped) return;
    const next = this.read();
    if ((Object.keys(next) as (keyof PreferenceState<K>)[]).some((key) => next[key] !== this.value[key])) {
      this.value = next;
      for (const listener of this.listeners) listener();
    }
    const receipt = this.mutations.snapshot().receipt;
    if (
      receipt?.input.action === this.action &&
      confirmedPreference(receipt.operation, this.field) &&
      this.synced !== receipt.key &&
      !this.reconciling &&
      !this.syncError
    )
      void this.reconcile(receipt.key);
  };
  private reconcile(key?: string): Promise<void> {
    if (this.reconciling) return this.reconciling;
    this.syncing = true;
    this.syncError = "";
    // Assign the flight before publishing: both controls can subscribe at once.
    const work = Promise.resolve().then(async () => {
      try {
        await this.session.refreshConversations(this.account, false, this.field === "muted" && this.thread.endsWith("@chatroom") ? this.thread : undefined);
        if (key) this.synced = key;
      } catch (error) {
        this.syncError = t(this.field === "pinned" ? "threadPinning.couldntRefreshPins" : "threadPinning.couldntRefreshNotifications", {
          error: readableError(error),
        });
      } finally {
        this.syncing = false;
        this.reconciling = undefined;
        this.update();
      }
    });
    this.reconciling = work;
    this.update();
    return work;
  }
  async toggle(): Promise<void> {
    if (this.value.disabled) return;
    const enabled = !this.value[this.field];
    this.syncError = "";
    this.mutations.clear();
    this.submitting = true;
    try {
      await this.mutations.run(
        this.field === "pinned" ? { action: "pin", groupId: this.thread, pinned: enabled } : { action: "mute", groupId: this.thread, muted: enabled },
      );
    } finally {
      this.submitting = false;
      this.update();
    }
    if (this.reconciling) await this.reconciling;
  }
  async check(): Promise<void> {
    if (this.stopped) return;
    this.syncError = "";
    const receipt = this.mutations.snapshot().receipt;
    if (receipt?.input.action === this.action && receipt.notAdmitted) this.mutations.clear();
    else if (receipt?.input.action === this.action) await this.mutations.check();
    await this.reconcile(
      receipt?.input.action === this.action && confirmedPreference(this.mutations.snapshot().receipt?.operation, this.field) ? receipt.key : undefined,
    );
  }
  close(): void {
    this.stopped = true;
    for (const stop of this.stop) stop();
    this.listeners.clear();
  }
}

type PreferenceArgs = [session: HubSession, mutations: GroupMutations, account: string, thread: string];
export class ThreadPinning extends ThreadPreference<"pinned"> {
  constructor(...args: PreferenceArgs) {
    super(...args, "pinned");
  }
}
export class ThreadMuting extends ThreadPreference<"muted"> {
  constructor(...args: PreferenceArgs) {
    super(...args, "muted");
  }
}
