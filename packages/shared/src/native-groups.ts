import type {
  GroupAdministrators,
  GroupJoinApproval,
  GroupPin,
  GroupPinList,
  GroupPinRequest,
  NativeGroup,
  NativeGroupCreateRequest,
  NativeGroupMember,
  NativeGroupMemberLookup,
  NativeOperation,
  NativePage,
  TypingMode,
  TypingSendRequest,
  TypingUpdate,
} from "./native.generated.js";
import { NativeDaemonMethods } from "./native-daemon.ts";
import type { NativeListOptions } from "./native-transport.ts";
import { id, listQuery } from "./native-transport.ts";

/** Groups saved in the profile, live group lookups, and group and chat setting changes. */
export class NativeGroupMethods extends NativeDaemonMethods {
  groups(accountId: string, options?: string | NativeListOptions, signal?: AbortSignal): Promise<NativePage<NativeGroup>> {
    return this.request(`v1/accounts/${id(accountId)}/groups${listQuery(options)}`, { signal });
  }
  group(accountId: string, roomId: string, signal?: AbortSignal): Promise<NativeGroup> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}`, { signal });
  }
  groupMembers(accountId: string, roomId: string, options?: string | NativeListOptions, signal?: AbortSignal): Promise<NativePage<NativeGroupMember>> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/members${listQuery(options)}`, { signal });
  }
  groupMember(accountId: string, roomId: string, username: string, signal?: AbortSignal): Promise<NativeGroupMemberLookup> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/members/${id(username)}`, { signal });
  }
  private async groupMutation(
    accountId: string,
    path: string,
    method: string,
    body: unknown,
    key: string | undefined,
    action: string,
    target: string | null,
    signal?: AbortSignal,
  ): Promise<NativeOperation> {
    // Settings changes (own display name, the group's remark, saving it to
    // Contacts, mute, pin, fold, clearing the announcement) set a value, so
    // the daemon needs no key for them; every other group change does.
    const repeatable = ["my_name", "remark", "save_to_contacts", "mute", "pin", "fold", "clear_announcement"].includes(action);
    if (key === undefined ? !repeatable : typeof key !== "string" || !key || key.length > 200 || /[\u0000-\u001f\u007f]/.test(key))
      throw new Error("A stable group idempotency key is required");
    const operation = await this.request<NativeOperation>(`v1/accounts/${id(accountId)}/${path}`, {
      method,
      body: JSON.stringify(body),
      ...(key === undefined ? {} : { headers: { "Idempotency-Key": key } }),
      signal,
    });
    const result = operation?.result as Record<string, unknown> | undefined;
    // A WeCom chat's pin, mute or fold is a contact change, answered with a contact operation.
    const kinds = ["pin", "mute", "fold"].includes(action) ? ["group_mutation", "contact_mutation"] : ["group_mutation"];
    if (
      !operation ||
      operation.accountId !== accountId ||
      !kinds.includes(operation.kind) ||
      typeof operation.id !== "string" ||
      !operation.id ||
      !result ||
      result.action !== action ||
      result.targetId !== target
    )
      throw new Error("Native group operation identity is invalid");
    return operation;
  }
  /** A repeated key returns the same operation. Uncertain mutations must be inspected, never repeated with a new key. */
  createGroup(accountId: string, input: NativeGroupCreateRequest, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, "groups", "POST", input, key, "create", null, signal);
  }
  renameGroup(accountId: string, groupId: string, name: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}`, "PATCH", { name }, key, "rename", groupId, signal);
  }
  leaveGroup(accountId: string, groupId: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/leave`, "POST", {}, key, "leave", groupId, signal);
  }
  addGroupMembers(accountId: string, groupId: string, members: string[], key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/members`, "POST", { members }, key, "add_members", groupId, signal);
  }
  removeGroupMembers(accountId: string, groupId: string, members: string[], key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/members`, "DELETE", { members }, key, "remove_members", groupId, signal);
  }
  setMyGroupName(accountId: string, groupId: string, displayName: string, key?: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/my-name`, "PUT", { displayName }, key, "my_name", groupId, signal);
  }
  clearGroupAnnouncement(accountId: string, groupId: string, key?: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/announcement`, "DELETE", {}, key, "clear_announcement", groupId, signal);
  }
  /** Set your private remark for the group, which only this account sees. An empty string clears it. */
  setGroupRemark(accountId: string, groupId: string, remark: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}`, "PATCH", { remark }, undefined, "remark", groupId, signal);
  }
  /** Save the group to Contacts, or remove it from Contacts. You stay in the group either way. */
  setGroupSavedToContacts(accountId: string, groupId: string, saved: boolean, signal?: AbortSignal): Promise<NativeOperation> {
    if (typeof saved !== "boolean") throw new Error("Saved to Contacts must be a boolean");
    return this.groupMutation(accountId, `groups/${id(groupId)}`, "PATCH", { savedToContacts: saved }, undefined, "save_to_contacts", groupId, signal);
  }
  /**
   * Publish a text-only announcement in the group. WeChat lets only the owner and administrators publish.
   * Members see it, so keep the same key after an uncertain result and inspect the operation instead of sending again.
   */
  publishGroupAnnouncement(accountId: string, groupId: string, text: string, key: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `groups/${id(groupId)}/announcement`, "PUT", { text }, key, "set_announcement", groupId, signal);
  }
  /**
   * Fetch a joined group's invite QR code live from WeChat. It is valid for about 7 days and is not saved.
   * `url` is the code's text when WeChat sent it, and null otherwise.
   */
  async groupQrCode(accountId: string, groupId: string, signal?: AbortSignal): Promise<{ bytes: Uint8Array; contentType: string; url: string | null }> {
    const response = await this.response(`v1/accounts/${id(accountId)}/groups/${id(groupId)}/qr-code`, { signal });
    const contentType = response.headers.get("content-type") ?? "";
    if (!contentType.startsWith("image/")) {
      await response.body?.cancel();
      throw new Error("Group QR code response is not an image");
    }
    return { bytes: await this.readBounded(response, 4 * 1024 * 1024), contentType, url: response.headers.get("x-qr-code-url") };
  }
  /**
   * Make a member an administrator of the group, and return its administrators. WeChat normally lets only the owner do this.
   * Repeating it changes nothing, so after `group_change_uncertain`, send it again.
   */
  addGroupAdministrator(accountId: string, groupId: string, memberId: string, signal?: AbortSignal): Promise<GroupAdministrators> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(groupId)}/administrators/${id(memberId)}`, { method: "PUT", signal });
  }
  /** Take the administrator role away from a member, who stays in the group, and return the group's administrators. */
  removeGroupAdministrator(accountId: string, groupId: string, memberId: string, signal?: AbortSignal): Promise<GroupAdministrators> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(groupId)}/administrators/${id(memberId)}`, { method: "DELETE", signal });
  }
  /** Set whether new members of the group need approval, and return the setting WeChat then has. The group's `joinApproval` shows it. */
  setGroupJoinApproval(accountId: string, groupId: string, required: boolean, signal?: AbortSignal): Promise<GroupJoinApproval> {
    if (typeof required !== "boolean") throw new Error("Join approval must be a boolean");
    const body: GroupJoinApproval = { required };
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(groupId)}/join-approval`, { method: "PUT", body: JSON.stringify(body), signal });
  }
  /** List the messages pinned at the top of a joined group, read live from WeChat. */
  groupPins(accountId: string, groupId: string, signal?: AbortSignal): Promise<GroupPinList> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(groupId)}/pins`, { signal });
  }
  /**
   * Pin a saved message for every member of the group. A message that is already pinned is returned as it
   * is, so after an uncertain result, send it again. A group holds five pins: a sixth fails with
   * `group_pin_limit_reached`, whose error has the earliest `pin`, unless `replaceEarliest` is true.
   */
  pinGroupMessage(accountId: string, groupId: string, messageId: string, options: { replaceEarliest?: boolean; signal?: AbortSignal } = {}): Promise<GroupPin> {
    const { replaceEarliest, signal } = options;
    const body: GroupPinRequest = replaceEarliest === undefined ? { messageId } : { messageId, replaceEarliest };
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(groupId)}/pins`, { method: "POST", body: JSON.stringify(body), signal });
  }
  /** Remove a pin for every member of the group. `pinId` is the pin's `id` in the list. */
  unpinGroupMessage(accountId: string, groupId: string, pinId: number, signal?: AbortSignal): Promise<GroupPin> {
    if (!Number.isInteger(pinId)) throw new Error("Pin ID must be an integer");
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(groupId)}/pins/${pinId}`, { method: "DELETE", signal });
  }
  setThreadMuted(accountId: string, threadId: string, muted: boolean, key?: string, signal?: AbortSignal): Promise<NativeOperation> {
    return this.groupMutation(accountId, `threads/${id(threadId)}/notifications`, "PUT", { muted }, key, "mute", threadId, signal);
  }
  setThreadPinned(accountId: string, threadId: string, pinned: boolean, key?: string, signal?: AbortSignal): Promise<NativeOperation> {
    if (typeof pinned !== "boolean") throw new Error("Thread pinned state must be a boolean");
    return this.groupMutation(accountId, `threads/${id(threadId)}/pin`, "PUT", { pinned }, key, "pin", threadId, signal);
  }
  /** Fold a muted chat into "Minimized Groups" (a pinned one is also unpinned), or take it out. It sets a value, so after an uncertain result, send it again. */
  setThreadFolded(accountId: string, threadId: string, folded: boolean, signal?: AbortSignal): Promise<NativeOperation> {
    if (typeof folded !== "boolean") throw new Error("Thread folded state must be a boolean");
    return this.groupMutation(accountId, `threads/${id(threadId)}/fold`, "PUT", { folded }, undefined, "fold", threadId, signal);
  }
  /**
   * Send or clear a typing or voice-recording indicator for a 1:1 personal chat.
   * Best-effort; repeating it sets the same transient state and needs no idempotency key.
   */
  setThreadTyping(accountId: string, threadId: string, active: boolean, options?: { mode?: TypingMode; signal?: AbortSignal }): Promise<TypingUpdate> {
    if (typeof active !== "boolean") throw new Error("Thread typing state must be a boolean");
    const body: TypingSendRequest = options?.mode ? { active, mode: options.mode } : { active };
    return this.request<TypingUpdate>(`v1/accounts/${id(accountId)}/threads/${id(threadId)}/typing`, {
      method: "PUT",
      body: JSON.stringify(body),
      signal: options?.signal,
    });
  }
  refreshGroup(accountId: string, roomId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/refresh`, { method: "POST", body: "{}" });
  }
  refreshGroupMembers(accountId: string, roomId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/members/refresh`, { method: "POST", body: "{}" });
  }
  syncGroups(accountId: string): Promise<NativeOperation> {
    return this.request(`v1/accounts/${id(accountId)}/group-sync`, { method: "POST", body: "{}" });
  }
  /** Fetch one group's member list live from WeChat without saving it, optionally from a member-list version you already know. */
  lookupGroup(accountId: string, roomId: string, version?: number, signal?: AbortSignal): Promise<Record<string, unknown>> {
    if (version !== undefined && (!Number.isInteger(version) || version < 0 || version > 0xffffffff)) throw new Error("Invalid group member-list version");
    const query = version === undefined ? "" : `?version=${version}`;
    return this.request(`v1/accounts/${id(accountId)}/groups/${id(roomId)}/lookup${query}`, { signal });
  }
}
