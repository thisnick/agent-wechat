import { NativeApiError, type NativeContact, type NativeGroupCreateRequest, type NativeOperation, type NativeWeChatClient } from "@agent-wechat/shared";
import { pause, readableError } from "./session.ts";

const NON_ORDINARY_GROUP_CATEGORIES = new Set(["business", "system", "group", "openim", "openim_customer_service"]);

/** Saved contacts that can start a direct conversation from the New chat picker. */
export function isSavedDirectContact(contact: Pick<NativeContact, "id" | "relation" | "classification">, ownUsername?: string | null): boolean {
  return (
    contact.relation === "friend" &&
    contact.id !== ownUsername &&
    contact.id !== "filehelper" &&
    !contact.id.endsWith("@chatroom") &&
    contact.classification?.category !== "group"
  );
}

/** Saved contacts eligible to create or be added to an ordinary group. */
export function isSavedGroupContact(
  contact: Pick<NativeContact, "id" | "relation" | "classification" | "privacyUnavailable">,
  ownUsername?: string | null,
): boolean {
  if (!isSavedDirectContact(contact, ownUsername)) return false;
  if (contact.id.includes("@")) return false;
  if (contact.privacyUnavailable === "ordinary_contact_required") return false;
  if (contact.classification?.category && NON_ORDINARY_GROUP_CATEGORIES.has(contact.classification.category)) {
    return false;
  }
  return true;
}

/** Saved contacts eligible to be added to an existing group (excluding current members). */
export function addableGroupContacts<T extends Pick<NativeContact, "id" | "relation" | "classification" | "privacyUnavailable">>(
  contacts: readonly T[],
  members: readonly { id: string }[],
  ownUsername?: string | null,
): T[] {
  const existing = new Set(members.map((member) => member.id));
  return contacts.filter((contact) => !existing.has(contact.id) && isSavedGroupContact(contact, ownUsername));
}

/** Match a contact or group member against a picker search query. */
export function matchesContactQuery(
  item: {
    id: string;
    username?: string | null;
    displayName?: string | null;
    roomDisplayName?: string | null;
    nickname?: string | null;
    remark?: string | null;
    alias?: string | null;
  },
  query: string,
): boolean {
  const term = query.trim().toLowerCase();
  if (!term) return true;
  return [item.roomDisplayName, item.displayName, item.remark, item.nickname, item.alias, item.username, item.id].some(
    (part) => typeof part === "string" && part.toLowerCase().includes(term),
  );
}
export type GroupAction =
  | { action: "create"; members: string[]; name?: string }
  | { action: "rename"; groupId: string; name: string }
  | { action: "leave" | "clear_announcement"; groupId: string }
  | { action: "set_announcement"; groupId: string; text: string }
  | {
      action: "add_members" | "remove_members";
      groupId: string;
      members: string[];
    }
  | { action: "my_name"; groupId: string; displayName: string }
  | { action: "mute"; groupId: string; muted: boolean }
  | { action: "pin"; groupId: string; pinned: boolean }
  | { action: "fold"; groupId: string; folded: boolean };

/**
 * Whether a `GroupAction` is a thread preference (`pin`, `mute`, or `fold`) owned by its own
 * switch rather than the group settings result dialog.
 */
export function isThreadPreferenceAction(action: GroupAction["action"] | undefined): boolean {
  return action === "pin" || action === "mute" || action === "fold";
}

/**
 * Decide how opening a group settings action interacts with any existing receipt in `GroupMutations`:
 * - a pending / `needs_review` thread preference (`pin`, `mute`, `fold`) blocks the action;
 * - a settled thread preference receipt is cleared so the requested action opens directly;
 * - an existing non-preference group receipt opens the result dialog (except reopening the same
 *   `set_announcement` dialog when already showing an announcement receipt).
 */
export function resolveGroupSettingsLaunch(
  receipt: GroupReceipt | null | undefined,
  action: GroupAction["action"],
): "open" | "clear_and_open" | "show_result" | "blocked" {
  if (!receipt) return "open";
  if (isThreadPreferenceAction(receipt.input.action)) {
    if (!groupEnded(receipt.operation) || receipt.operation?.state === "needs_review") return "blocked";
    return "clear_and_open";
  }
  if (action === "set_announcement" && receipt.input.action === "set_announcement") return "open";
  return "show_result";
}
export type GroupReceipt = {
  key: string;
  input: GroupAction;
  operation?: NativeOperation;
  notAdmitted?: boolean;
  admissionStatus?: number;
  admissionCode?: string;
};
export function validGroupReceipt(value: unknown, target: string): value is GroupReceipt {
  if (!value || typeof value !== "object") return false;
  const receipt = value as GroupReceipt;
  const input = receipt.input;
  if (typeof receipt.key !== "string" || !receipt.key || receipt.key.length > 200 || /[\r\n]/.test(receipt.key) || !input || typeof input !== "object")
    return false;
  if (
    !["create", "rename", "leave", "add_members", "remove_members", "my_name", "set_announcement", "clear_announcement", "mute", "pin", "fold"].includes(
      input.action,
    )
  )
    return false;
  if (input.action === "create" ? target !== "create" : input.groupId !== target) return false;
  if (["create", "add_members", "remove_members"].includes(input.action) && !("members" in input)) return false;
  if (
    "members" in input &&
    (!Array.isArray(input.members) || input.members.length > 40 || input.members.some((member) => typeof member !== "string" || !member || member.length > 256))
  )
    return false;
  if (
    (input.action === "create" && input.name !== undefined && typeof input.name !== "string") ||
    (input.action === "rename" && typeof input.name !== "string") ||
    (input.action === "my_name" && typeof input.displayName !== "string") ||
    (input.action === "set_announcement" && typeof input.text !== "string") ||
    (input.action === "mute" && typeof input.muted !== "boolean") ||
    (input.action === "pin" && typeof input.pinned !== "boolean") ||
    (input.action === "fold" && typeof input.folded !== "boolean")
  )
    return false;
  return true;
}
type Storage = {
  read(): GroupReceipt | null;
  write(value: GroupReceipt | null): void;
};
type Snapshot = { receipt: GroupReceipt | null; busy: boolean; error: string };
const isUnchangedContactMutation = (result: Record<string, unknown> | undefined): boolean =>
  result?.remoteOutcome === "not_applicable" && result.changed === false;

export const groupEnded = (operation?: NativeOperation): boolean => {
  const result = operation?.result as Record<string, unknown> | undefined;
  if (operation?.kind === "contact_mutation") {
    const waitingProjection = result?.profileProjection === "pending" || result?.profileProjection === "awaiting_contact_sync";
    if (waitingProjection && (operation.state === "succeeded" || (operation.state === "failed" && result?.code === "wecom_unpin_rejected"))) {
      return false;
    }
  } else {
    if (
      result?.action === "mute" &&
      operation?.state === "succeeded" &&
      (result.profileProjection === "pending" || result.profileProjection === "awaiting_contact_sync")
    )
      return false;
    if (
      (result?.action === "pin" || result?.action === "fold") &&
      operation?.state === "succeeded" &&
      result.profileProjection !== "superseded" &&
      ((result.remoteOutcome !== "accepted" && !isUnchangedContactMutation(result)) || result.profileProjection !== "complete")
    )
      return false;
  }
  return !!operation && ["succeeded", "failed", "needs_review", "cancelled", "rejected"].includes(operation.state);
};
/** These admission errors prove the change was never submitted to WeChat, so
 * its receipt can be cleared. A lost response, conflict or server error stays
 * recoverable with the same key. */
const admissionCodes = [
  "ordinary_contact_required",
  "ordinary_group_required",
  "group_contact_unavailable",
  "group_state_incomplete",
  "contact_snapshot_unavailable",
];
const pinAdmissionCodes = [...admissionCodes, "ordinary_thread_required", "thread_session_unavailable", "thread_pinning_unavailable"];
const foldAdmissionCodes = [...admissionCodes, "fold_requires_mute", "thread_folding_unavailable", "contact_not_found"];
const refusedBeforeAdmission = (error: unknown, action: GroupAction["action"]): boolean =>
  error instanceof NativeApiError &&
  ([400, 401, 403, 404, 422].includes(error.status) ||
    (error.status === 409 && (action === "pin" ? pinAdmissionCodes : action === "fold" ? foldAdmissionCodes : admissionCodes).includes(error.code)));
export const groupTarget = (input: GroupAction): string | null => (input.action === "create" ? null : input.groupId);
/** Each account/target retains its admission key. Reopening only reads the
 * status of a known operation; resending a change whose reply was lost waits
 * for the user to choose Check. */
export class GroupMutations {
  private value: Snapshot;
  private listeners = new Set<() => void>();
  private controller = new AbortController();
  private watching = false;
  private statusVersion = 0;
  private checkingVersion = 0;
  private client: NativeWeChatClient;
  private account: string;
  private storage: Storage;
  constructor(client: NativeWeChatClient, account: string, storage: Storage) {
    this.client = client;
    this.account = account;
    this.storage = storage;
    const receipt = storage.read();
    if (receipt?.operation && !this.matches(receipt.operation, receipt)) delete receipt.operation;
    this.value = { receipt, busy: false, error: "" };
    const settledPreference = isThreadPreferenceAction(receipt?.input.action) && receipt?.operation?.state === "succeeded" && groupEnded(receipt?.operation);
    // Never resend on load: a change the user made long ago could undo a later
    // choice made elsewhere. Only an operation the daemon already knows is read.
    if (this.value.receipt?.operation && !this.value.receipt.notAdmitted && !settledPreference) queueMicrotask(() => void this.check());
  }
  snapshot = (): Snapshot => this.value;
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private publish(patch: Partial<Snapshot>): void {
    if (this.controller.signal.aborted) return;
    this.value = { ...this.value, ...patch };
    this.storage.write(this.value.receipt);
    for (const listener of this.listeners) listener();
  }
  private matches(operation: NativeOperation, receipt: GroupReceipt): boolean {
    const result = operation?.result as Record<string, unknown> | null;
    const action = receipt.input.action;
    const isThreadSetting = action === "pin" || action === "mute" || action === "fold";
    const allowedKind = operation?.kind === "group_mutation" || (isThreadSetting && operation?.kind === "contact_mutation");
    if (
      !operation ||
      operation.accountId !== this.account ||
      !allowedKind ||
      typeof operation.id !== "string" ||
      !operation.id ||
      !result ||
      result.action !== action ||
      result.targetId !== groupTarget(receipt.input)
    )
      return false;
    if (operation.kind === "contact_mutation") {
      if (action === "pin")
        return (result.pinned === undefined || result.pinned === receipt.input.pinned) && (result.on === undefined || result.on === receipt.input.pinned);
      if (action === "mute") return result.on === undefined || result.on === receipt.input.muted;
      if (action === "fold") return result.on === undefined || result.on === receipt.input.folded;
      return false;
    }
    if (action === "pin") return result.pinned === receipt.input.pinned;
    if (action === "fold") return result.folded === receipt.input.folded;
    return true;
  }
  private accept(operation: NativeOperation, key: string): void {
    const receipt = this.value.receipt;
    if (receipt?.key !== key || this.controller.signal.aborted) return;
    if (!this.matches(operation, receipt)) throw new Error("Invalid group operation receipt");
    this.publish({ receipt: { ...receipt, operation }, error: "" });
  }
  async create(input: NativeGroupCreateRequest): Promise<void> {
    await this.run({ action: "create", ...input });
  }
  async run(input: GroupAction): Promise<void> {
    if (this.value.receipt || this.controller.signal.aborted) return;
    const request = structuredClone(input);
    if ("members" in request) request.members.sort();
    const key = crypto.randomUUID();
    this.publish({ receipt: { key, input: request }, busy: true, error: "" });
    try {
      const operation = await this.send(request, key);
      this.accept(operation, key);
      void this.watch();
    } catch (error) {
      const notAdmitted = refusedBeforeAdmission(error, request.action);
      this.publish({
        receipt: {
          ...this.value.receipt!,
          notAdmitted,
          ...(error instanceof NativeApiError ? { admissionStatus: error.status, admissionCode: error.code } : {}),
        },
        error: readableError(error),
      });
    } finally {
      this.publish({ busy: false });
    }
  }
  /** Submit one group action. Sending it again with the same key returns the
   * original operation for a change others can see; a settings change is
   * harmless to repeat. */
  private async send(request: GroupAction, key: string): Promise<NativeOperation> {
    const client = this.client,
      account = this.account,
      signal = this.controller.signal;
    switch (request.action) {
      case "create":
        return await client.createGroup(
          account,
          {
            members: request.members,
            ...(request.name?.trim() ? { name: request.name.trim() } : {}),
          },
          key,
          signal,
        );
      case "rename":
        return await client.renameGroup(account, request.groupId, request.name.trim(), key, signal);
      case "leave":
        return await client.leaveGroup(account, request.groupId, key, signal);
      case "add_members":
        return await client.addGroupMembers(account, request.groupId, request.members, key, signal);
      case "remove_members":
        return await client.removeGroupMembers(account, request.groupId, request.members, key, signal);
      case "my_name":
        return await client.setMyGroupName(account, request.groupId, request.displayName, key, signal);
      case "set_announcement":
        return await client.publishGroupAnnouncement(account, request.groupId, request.text, key, signal);
      case "clear_announcement":
        return await client.clearGroupAnnouncement(account, request.groupId, key, signal);
      case "mute":
        return await client.setThreadMuted(account, request.groupId, request.muted, key, signal);
      case "pin":
        return await client.setThreadPinned(account, request.groupId, request.pinned, key, signal);
      case "fold":
        return await client.setThreadFolded(account, request.groupId, request.folded, signal);
    }
  }
  async check(): Promise<void> {
    const receipt = this.value.receipt;
    if (!receipt || receipt.notAdmitted || this.controller.signal.aborted) return;
    this.publish({ busy: true, error: "" });
    const version = ++this.statusVersion;
    this.checkingVersion = version;
    try {
      const operation = receipt.operation
        ? await this.client.operation(this.account, receipt.operation.id, this.controller.signal)
        : await this.send(receipt.input, receipt.key);
      if (version !== this.statusVersion) return;
      this.accept(operation, receipt.key);
      void this.watch();
    } catch (error) {
      if (version !== this.statusVersion) return;
      // A refused resend proves the change was never admitted, so the receipt
      // can be cleared like one refused on the first try.
      const refused = !receipt.operation && refusedBeforeAdmission(error, receipt.input.action);
      this.publish({
        ...(refused
          ? {
              receipt: {
                ...receipt,
                notAdmitted: true,
                ...(error instanceof NativeApiError ? { admissionStatus: error.status, admissionCode: error.code } : {}),
              },
            }
          : {}),
        error: readableError(error),
      });
    } finally {
      if (this.checkingVersion === version) {
        this.checkingVersion = 0;
        this.publish({ busy: false });
      }
    }
  }
  private async watch(): Promise<void> {
    if (this.watching) return;
    this.watching = true;
    try {
      while (!this.controller.signal.aborted) {
        const receipt = this.value.receipt,
          operation = receipt?.operation;
        if (!operation || groupEnded(operation)) return;
        await pause(800, this.controller.signal);
        if (this.controller.signal.aborted) return;
        if (this.checkingVersion) continue;
        const version = ++this.statusVersion;
        const current = await this.client.operation(this.account, operation.id, this.controller.signal);
        if (version === this.statusVersion) this.accept(current, receipt!.key);
      }
    } catch (error) {
      this.publish({ error: readableError(error) });
    } finally {
      this.watching = false;
    }
  }
  async cancel(): Promise<void> {
    const receipt = this.value.receipt;
    if (!receipt?.operation || groupEnded(receipt.operation) || this.controller.signal.aborted) return;
    this.publish({ busy: true });
    try {
      this.accept(await this.client.cancelOperation(this.account, receipt.operation.id), receipt.key);
    } catch (error) {
      this.publish({ error: readableError(error) });
      await this.check();
    } finally {
      this.publish({ busy: false });
    }
  }
  clear(): void {
    const receipt = this.value.receipt;
    if (receipt?.notAdmitted || (groupEnded(receipt?.operation) && receipt?.operation?.state !== "needs_review"))
      this.publish({ receipt: null, error: "", busy: false });
  }
  close(): void {
    this.controller.abort();
    this.listeners.clear();
  }
}
