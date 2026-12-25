import { NativeApiError, type GroupPin, type NativeAuthContext, type NativeGroup } from "@agent-wechat/shared";
import { t } from "./i18n.ts";
import { readableError } from "./readable-error.ts";

/** Maximum number of pinned messages WeChat allows in one ordinary group. */
export const MAX_GROUP_PINS = 5;

/** Maximum number of administrators WeChat allows in one ordinary group. */
export const MAX_GROUP_ADMINISTRATORS = 3;

export type GroupMemberRole = "owner" | "admin" | null;

/** True for an ordinary WeChat group (`@chatroom`, not WeCom `@im.chatroom`). */
export function isOrdinaryGroupId(groupId: string | null | undefined): groupId is string {
  return typeof groupId === "string" && groupId.endsWith("@chatroom");
}

/** True when the active connection token permits `admin`-scoped mutations (or scope info is unavailable). */
export function hasAdminTokenScope(auth: NativeAuthContext | undefined): boolean {
  return !auth || auth.scopes.includes("admin");
}

/** True when `ownUsername` is confirmed as the owner of this joined ordinary group. */
export function isGroupOwner(group: NativeGroup | null | undefined, ownUsername: string | null | undefined): boolean {
  return Boolean(group && ownUsername && isOrdinaryGroupId(group.id) && group.isInGroup === true && group.ownerId === ownUsername);
}

/** True when `userId` is listed in `group.administratorIds`. */
export function isGroupAdministrator(group: NativeGroup | null | undefined, userId: string | null | undefined): boolean {
  return Boolean(group && userId && Array.isArray(group.administratorIds) && group.administratorIds.includes(userId));
}

/**
 * Deduplicated administrator IDs excluding the group owner when WeChat includes `ownerId`
 * in `administratorIds`. Returns `null` when the administrator list is unavailable.
 */
export function groupNonOwnerAdministratorIds(group: NativeGroup | null | undefined): string[] | null {
  if (!group || !Array.isArray(group.administratorIds)) return null;
  const seen = new Set<string>();
  const result: string[] = [];
  for (const id of group.administratorIds) {
    if (!id || id === group.ownerId || seen.has(id)) continue;
    seen.add(id);
    result.push(id);
  }
  return result;
}

/**
 * Role badge for one group member. When a member is both `ownerId` and listed in
 * `administratorIds`, `"owner"` takes precedence.
 */
export function groupMemberRole(group: NativeGroup | null | undefined, memberId: string): GroupMemberRole {
  if (!group || !memberId) return null;
  if (group.ownerId && group.ownerId === memberId) return "owner";
  if (isGroupAdministrator(group, memberId)) return "admin";
  return null;
}

/**
 * True when the current account is confirmed allowed to pin or unpin messages in this group
 * (owner, administrator, or `canMentionAll === true`) and the connection key has `admin` scope.
 */
export function canManageGroupPins(group: NativeGroup | null | undefined, ownUsername: string | null | undefined, auth?: NativeAuthContext): boolean {
  if (!group || !isOrdinaryGroupId(group.id) || group.isInGroup !== true || !hasAdminTokenScope(auth)) return false;
  return isGroupOwner(group, ownUsername) || isGroupAdministrator(group, ownUsername) || group.canMentionAll === true;
}

/**
 * True when the current account is confirmed allowed to manage group administrators and join approval
 * (confirmed group owner with an `admin`-scoped connection key).
 */
export function canManageGroupAdministration(group: NativeGroup | null | undefined, ownUsername: string | null | undefined, auth?: NativeAuthContext): boolean {
  return isGroupOwner(group, ownUsername) && hasAdminTokenScope(auth);
}

/**
 * True when `GET /groups/{group}/pins` returned an HTTP 404 without a daemon JSON error code
 * (`request_failed`), indicating an older hub (< 4.15.0) that does not implement the pins route.
 */
export function isGroupPinsRouteUnsupported(error: unknown): boolean {
  return error instanceof NativeApiError && error.status === 404 && error.code === "request_failed";
}

export type GroupPinErrorInfo = {
  message: string;
  uncertain: boolean;
  rejected: boolean;
  notFound: boolean;
  limitReached: boolean;
  earliestPin?: GroupPin;
};

/** Classify an error from group pin reads or mutations into user-facing copy and recovery metadata. */
export function describeGroupPinError(error: unknown): GroupPinErrorInfo {
  if (error instanceof NativeApiError) {
    if (error.code === "group_pin_limit_reached") {
      return {
        message: t("groupPins.limitReachedError"),
        uncertain: false,
        rejected: false,
        notFound: false,
        limitReached: true,
        earliestPin: error.pin,
      };
    }
    if (error.code === "group_pin_rejected") {
      return {
        message: t("groupPins.changeRejected"),
        uncertain: false,
        rejected: true,
        notFound: false,
        limitReached: false,
      };
    }
    if (error.code === "group_pin_uncertain") {
      return {
        message: t("groupPins.changeUncertain"),
        uncertain: true,
        rejected: false,
        notFound: false,
        limitReached: false,
      };
    }
    if (error.code === "group_pin_not_found") {
      return {
        message: t("groupPins.pinAlreadyRemoved"),
        uncertain: false,
        rejected: false,
        notFound: true,
        limitReached: false,
      };
    }
    if (error.code === "group_pin_unsupported_message") {
      return {
        message: t("groupPins.unsupportedMessage"),
        uncertain: false,
        rejected: true,
        notFound: false,
        limitReached: false,
      };
    }
    if (error.code === "message_recalled") {
      return {
        message: t("groupPins.recalledMessage"),
        uncertain: false,
        rejected: true,
        notFound: false,
        limitReached: false,
      };
    }
    if (error.code === "group_pins_unavailable") {
      return {
        message: t("groupPins.loadUnavailable"),
        uncertain: false,
        rejected: false,
        notFound: false,
        limitReached: false,
      };
    }
  }
  return {
    message: readableError(error),
    uncertain: false,
    rejected: false,
    notFound: false,
    limitReached: false,
  };
}

export type GroupAdminErrorInfo = {
  message: string;
  uncertain: boolean;
  rejected: boolean;
};

/** Classify an error from group administrator or join-approval mutations. */
export function describeGroupAdminError(error: unknown, kind: "join_approval" | "administrator"): GroupAdminErrorInfo {
  if (error instanceof NativeApiError) {
    if (error.code === "group_change_rejected") {
      return {
        message: kind === "join_approval" ? t("groupAdmin.joinApprovalRejected") : t("groupAdmin.adminChangeRejected"),
        uncertain: false,
        rejected: true,
      };
    }
    if (error.code === "group_change_uncertain") {
      return {
        message: t("groupAdmin.changeUncertain"),
        uncertain: true,
        rejected: false,
      };
    }
    if (error.code === "group_member_not_found") {
      return {
        message: t("groupAdmin.memberNotFound"),
        uncertain: false,
        rejected: true,
      };
    }
  }
  return {
    message: readableError(error),
    uncertain: false,
    rejected: false,
  };
}
