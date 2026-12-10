import { type GroupMutations, groupEnded, type GroupReceipt } from "./group-creation.ts";
import { subscribeLanguage, t } from "./i18n.ts";
import { threadFoldSupport, type ThreadFoldSupport } from "./minimized-groups.ts";
import { readableError, type HubSession } from "./session.ts";
import { confirmedPreference } from "./thread-pinning.ts";

export type FoldDisabledReason =
  | "wecom_group"
  | "unsupported_chat"
  | "capability_missing"
  | "permission_denied"
  | "disconnected"
  | "uncertain"
  | "pending"
  | "state_unavailable"
  | "mute_unavailable"
  | "mute_required";

export type FoldState = {
  folded: boolean | null;
  muted: boolean | null;
  pinned: boolean | null;
  muteRequired: boolean;
  supported: boolean;
  disabled: boolean;
  disabledReason: FoldDisabledReason | null;
  busy: boolean;
  saving: boolean;
  targetFolded?: boolean;
  uncertain: boolean;
  wecomUnpinRejected: boolean;
  error: string;
  announcement: string;
};

export function foldDisabledReasonText(reason: FoldDisabledReason, isGroup: boolean, savingLabel?: string): string {
  switch (reason) {
    case "wecom_group":
      return t("threadFold.wecomGroupCantMinimize");
    case "unsupported_chat":
      return t("threadFold.chatCantMinimize");
    case "capability_missing":
      return t("threadFold.unavailableOnConnection");
    case "permission_denied":
      return t("threadFold.accessKeyCantChange");
    case "disconnected":
      return t("threadFold.reconnectToChange");
    case "uncertain":
      return t("threadFold.checkLastChangeFirst");
    case "pending":
      return savingLabel || t("threadFold.waitForCurrentChange");
    case "state_unavailable":
      return t("threadFold.refreshToLoadState");
    case "mute_unavailable":
      return t("threadFold.refreshToCheckMute");
    case "mute_required":
      return isGroup ? t("threadFold.muteGroupFirstToMinimize") : t("threadFold.muteChatFirstToMinimize");
  }
}

function resolveFoldDisabledReason({
  support,
  permissionDenied,
  disconnected,
  uncertain,
  pending,
  foldedKnown,
  muteUnavailable,
  muteRequired,
}: {
  support: ThreadFoldSupport;
  permissionDenied: boolean;
  disconnected: boolean;
  uncertain: boolean;
  pending: boolean;
  foldedKnown: boolean;
  muteUnavailable: boolean;
  muteRequired: boolean;
}): FoldDisabledReason | null {
  if (support === "unsupported_chat") return "unsupported_chat";
  if (support === "wecom_group") return "wecom_group";
  if (support === "capability_missing") return "capability_missing";
  if (permissionDenied) return "permission_denied";
  if (disconnected) return "disconnected";
  if (uncertain) return "uncertain";
  if (pending) return "pending";
  if (!foldedKnown) return "state_unavailable";
  if (muteUnavailable) return "mute_unavailable";
  if (muteRequired) return "mute_required";
  return null;
}

function foldError(
  change: GroupReceipt | undefined,
  operationError: string,
  syncError: string,
  retryable: boolean,
  wecomUnpinRejected: boolean,
  uncertain: boolean,
  confirmed: boolean,
): string {
  if (syncError) return syncError;
  if (change?.notAdmitted) {
    if (change.admissionStatus === 403) return t("threadFold.accessKeyCantChange");
    if (change.admissionCode === "fold_requires_mute") return t("threadFold.muteBeforeMinimizing");
    if (change.admissionStatus === 409) return t("threadFold.unavailableRefreshCheck");
    return t("threadFold.couldntChangeRefresh");
  }
  if (wecomUnpinRejected) return t("threadFold.wecomUnpinRejected");
  if (retryable) return t("threadFold.changeUnconfirmed");
  if (change?.operation && ["rejected", "failed", "cancelled"].includes(change.operation.state)) return t("threadFold.changeNotApplied");
  if (operationError && change && !uncertain && !confirmed) return operationError;
  return "";
}

function foldAnnouncement(saving: boolean, targetFolded: boolean | undefined, uncertain: boolean, error: string, folded: boolean | null): string {
  if (saving) return targetFolded === false ? t("threadFold.removingFromMinimized") : t("threadFold.movingToMinimized");
  if (uncertain) return t("threadFold.changeNeedsCheck");
  if (error) return error;
  if (folded === null) return t("threadFold.stateUnavailable");
  return folded ? t("threadFold.chatMinimized") : t("threadFold.chatUnminimized");
}

/** One view of canonical fold state and the shared account/target mutation receipt. */
export class ThreadFolding {
  private value: FoldState;
  private listeners = new Set<() => void>();
  private stopped = false;
  private syncing = false;
  private syncError = "";
  private synced = "";
  private reconciling?: Promise<void>;
  private stop: (() => void)[];
  private session: HubSession;
  private mutations: GroupMutations;
  private account: string;
  private thread: string;

  constructor(session: HubSession, mutations: GroupMutations, account: string, thread: string) {
    this.session = session;
    this.mutations = mutations;
    this.account = account;
    this.thread = thread;
    const receipt = mutations.snapshot().receipt;
    if (receipt?.input.action === "fold" && confirmedPreference(receipt.operation, "folded")) this.synced = receipt.key;
    this.value = this.read();
    this.stop = [session.subscribe(this.update), mutations.subscribe(this.update), subscribeLanguage(this.update)];
    this.update();
  }

  snapshot = (): FoldState => this.value;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  private read(): FoldState {
    const session = this.session.snapshot();
    const operation = this.mutations.snapshot();
    const receipt = operation.receipt;
    const change = receipt?.input.action === "fold" ? receipt : undefined;
    const result = change?.operation?.result as Record<string, unknown> | undefined;
    const thread = session.threads.find((item) => item.id === this.thread);
    const folded = typeof thread?.folded === "boolean" ? thread.folded : null;
    const muted = typeof thread?.muted === "boolean" ? thread.muted : null;
    const pinned = typeof thread?.pinned === "boolean" ? thread.pinned : null;
    const support = threadFoldSupport(this.thread, thread, session.capabilities);
    const supported = support === "supported";
    const muteRequired = folded === false && muted === false;
    const muteUnavailable = folded === false && muted === null;
    const wecomUnpinRejected = change?.operation?.state === "failed" && result?.code === "wecom_unpin_rejected";
    const retryable = change?.operation?.state === "failed" && result?.retryable === true;
    const uncertain =
      !!change &&
      !change.notAdmitted &&
      !wecomUnpinRejected &&
      ((!change.operation && !operation.busy) ||
        change.operation?.state === "needs_review" ||
        (result?.remoteOutcome === "unknown" && ["succeeded", "failed", "rejected", "cancelled"].includes(change.operation?.state ?? "") && !retryable) ||
        (!!operation.error && !groupEnded(change.operation)));
    const pending = !!receipt && !receipt.notAdmitted && (!groupEnded(receipt.operation) || receipt.operation?.state === "needs_review");
    const confirmed = confirmedPreference(change?.operation, "folded");
    const partialSettled = wecomUnpinRejected && result?.profileProjection === "complete";
    const needsSync = (confirmed || partialSettled) && !!change && this.synced !== change.key;
    const busy = operation.busy || this.syncing || (pending && !uncertain) || (needsSync && !this.syncError);
    const saving = busy && (!!change || this.syncing);
    const targetFolded = saving && change?.input.action === "fold" ? change.input.folded : undefined;
    const error = foldError(change, operation.error, this.syncError, retryable, wecomUnpinRejected, uncertain, confirmed);
    const announcement = foldAnnouncement(saving, targetFolded, uncertain, error, folded);
    const disabledReason = resolveFoldDisabledReason({
      support,
      permissionDenied: change?.admissionStatus === 403,
      disconnected: this.stopped || session.account !== this.account || !session.connected,
      uncertain,
      pending: busy || pending || needsSync,
      foldedKnown: folded !== null,
      muteUnavailable,
      muteRequired,
    });
    return {
      folded,
      muted,
      pinned,
      muteRequired,
      supported,
      busy,
      saving,
      targetFolded,
      uncertain,
      wecomUnpinRejected,
      error,
      announcement,
      disabledReason,
      disabled: disabledReason !== null,
    };
  }

  private update = (): void => {
    if (this.stopped) return;
    const next = this.read();
    if ((Object.keys(next) as (keyof FoldState)[]).some((key) => next[key] !== this.value[key])) {
      this.value = next;
      for (const listener of this.listeners) listener();
    }
    const receipt = this.mutations.snapshot().receipt;
    const result = receipt?.operation?.result as Record<string, unknown> | undefined;
    const readyToSync =
      receipt?.input.action === "fold" &&
      (confirmedPreference(receipt.operation, "folded") ||
        (receipt.operation?.state === "failed" && result?.code === "wecom_unpin_rejected" && result?.profileProjection === "complete"));
    if (readyToSync && this.synced !== receipt.key && !this.reconciling && !this.syncError) void this.reconcile(receipt.key);
  };

  private reconcile(key?: string): Promise<void> {
    if (this.reconciling) return this.reconciling;
    this.syncing = true;
    this.syncError = "";
    const work = Promise.resolve().then(async () => {
      try {
        await this.session.refreshConversations(this.account, false, this.thread.endsWith("@chatroom") ? this.thread : undefined);
        if (key) this.synced = key;
      } catch (error) {
        this.syncError = t("threadFold.couldntRefreshFold", { error: readableError(error) });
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
    const folded = !this.value.folded;
    this.syncError = "";
    this.mutations.clear();
    await this.mutations.run({ action: "fold", groupId: this.thread, folded });
    if (this.reconciling) await this.reconciling;
  }

  async check(): Promise<void> {
    if (this.stopped) return;
    this.syncError = "";
    const receipt = this.mutations.snapshot().receipt;
    if (receipt?.input.action === "fold" && receipt.notAdmitted) this.mutations.clear();
    else if (receipt?.input.action === "fold") await this.mutations.check();
    const current = this.mutations.snapshot().receipt;
    const result = current?.operation?.result as Record<string, unknown> | undefined;
    const syncKey =
      current?.input.action === "fold" &&
      (confirmedPreference(current.operation, "folded") ||
        (current.operation?.state === "failed" && result?.code === "wecom_unpin_rejected" && result?.profileProjection === "complete"))
        ? current.key
        : undefined;
    await this.reconcile(syncKey);
  }

  close(): void {
    this.stopped = true;
    for (const stop of this.stop) stop();
    this.listeners.clear();
  }
}
