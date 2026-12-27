import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import {
  canManageGroupAdministration,
  canManageGroupPins,
  describeGroupAdminError,
  describeGroupPinError,
  groupMemberRole,
  groupNonOwnerAdministratorIds,
  hasAdminTokenScope,
  isGroupAdministrator,
  isGroupOwner,
  isOrdinaryGroupId,
} from "../src/group-admin-helpers.ts";
import { findPinnedMessage, mergePinnedMessage, pinBannerSignature, removePinnedMessage, sortGroupPins } from "../src/group-pins-state.ts";
import { isUnsupportedHubRoute } from "../src/readable-error.ts";

const groupBase = {
  id: "room_1@chatroom",
  roomId: "room_1@chatroom",
  displayName: "Design Guild",
  ownerId: "wxid_owner",
  administratorIds: ["wxid_admin"],
  joinApproval: true,
  canMentionAll: false,
  announcement: null,
  isInGroup: true,
  muted: false,
  memberCount: 4,
};

test("group permission helpers separate owner, admin, member, unknown, left, WeCom and scoped tokens", () => {
  assert.equal(isOrdinaryGroupId("room_1@chatroom"), true);
  assert.equal(isOrdinaryGroupId("room_1@im.chatroom"), false);
  assert.equal(isOrdinaryGroupId("wxid_mei"), false);
  assert.equal(isOrdinaryGroupId(null), false);

  const adminAuth = { tokenName: "owner", accounts: null, scopes: ["read", "admin"], canManageTokens: true, expiresAt: null };
  const readOnlyAuth = { tokenName: "reader", accounts: null, scopes: ["read"], canManageTokens: false, expiresAt: null };
  assert.equal(hasAdminTokenScope(undefined), true);
  assert.equal(hasAdminTokenScope(adminAuth), true);
  assert.equal(hasAdminTokenScope(readOnlyAuth), false);

  // Owner can manage both pins and administration.
  assert.equal(isGroupOwner(groupBase, "wxid_owner"), true);
  assert.equal(canManageGroupPins(groupBase, "wxid_owner", adminAuth), true);
  assert.equal(canManageGroupAdministration(groupBase, "wxid_owner", adminAuth), true);

  // Administrator can manage pins, NOT group administration (admins / join approval).
  assert.equal(isGroupAdministrator(groupBase, "wxid_admin"), true);
  assert.equal(canManageGroupPins(groupBase, "wxid_admin", adminAuth), true);
  assert.equal(canManageGroupAdministration(groupBase, "wxid_admin", adminAuth), false);

  // Ordinary member can manage neither.
  assert.equal(canManageGroupPins(groupBase, "wxid_member", adminAuth), false);
  assert.equal(canManageGroupAdministration(groupBase, "wxid_member", adminAuth), false);

  // Permission established via canMentionAll alone still permits pins, not owner-only administration.
  const mentionOnly = { ...groupBase, ownerId: null, administratorIds: null, canMentionAll: true };
  assert.equal(canManageGroupPins(mentionOnly, "wxid_admin", adminAuth), true);
  assert.equal(canManageGroupAdministration(mentionOnly, "wxid_admin", adminAuth), false);

  // Unconfirmed permission (nulls) denies both until refreshed.
  const unknownPerm = { ...groupBase, ownerId: null, administratorIds: null, canMentionAll: null };
  assert.equal(canManageGroupPins(unknownPerm, "wxid_owner", adminAuth), false);
  assert.equal(canManageGroupAdministration(unknownPerm, "wxid_owner", adminAuth), false);

  // Left group and WeCom group deny both.
  const left = { ...groupBase, isInGroup: false };
  assert.equal(canManageGroupPins(left, "wxid_owner", adminAuth), false);
  assert.equal(canManageGroupAdministration(left, "wxid_owner", adminAuth), false);

  const wecom = { ...groupBase, id: "room_1@im.chatroom", roomId: "room_1@im.chatroom" };
  assert.equal(canManageGroupPins(wecom, "wxid_owner", adminAuth), false);
  assert.equal(canManageGroupAdministration(wecom, "wxid_owner", adminAuth), false);

  // Read-only access key hides write controls even for owner.
  assert.equal(canManageGroupPins(groupBase, "wxid_owner", readOnlyAuth), false);
  assert.equal(canManageGroupAdministration(groupBase, "wxid_owner", readOnlyAuth), false);
});

test("groupMemberRole prioritizes Owner over Admin when both match", () => {
  assert.equal(groupMemberRole(groupBase, "wxid_owner"), "owner");
  assert.equal(groupMemberRole(groupBase, "wxid_admin"), "admin");
  assert.equal(groupMemberRole(groupBase, "wxid_member"), null);

  const ownerAlsoInAdmins = { ...groupBase, administratorIds: ["wxid_owner", "wxid_admin"] };
  assert.equal(groupMemberRole(ownerAlsoInAdmins, "wxid_owner"), "owner");
  assert.equal(groupMemberRole(ownerAlsoInAdmins, "wxid_admin"), "admin");

  assert.deepEqual(groupNonOwnerAdministratorIds(ownerAlsoInAdmins), ["wxid_admin"]);
  assert.deepEqual(groupNonOwnerAdministratorIds({ ...groupBase, administratorIds: ["wxid_owner", "wxid_admin", "wxid_admin"] }), ["wxid_admin"]);
  assert.equal(groupNonOwnerAdministratorIds({ ...groupBase, administratorIds: null }), null);
});

test("group pin state helpers sort newest-first, match by messageId or serverId, merge, and track banner signature", () => {
  const p1 = { id: 101, messageId: null, serverId: "1001", messageType: 1, summary: "Old", senderId: "wxid_a", pinnedById: "wxid_owner" };
  const p2 = { id: 102, messageId: "msg-2", serverId: "1002", messageType: 1, summary: "Middle", senderId: "wxid_b", pinnedById: "wxid_owner" };
  const p3 = { id: 103, messageId: "msg-3", serverId: "1003", messageType: 1, summary: "Latest", senderId: "wxid_c", pinnedById: "wxid_owner" };

  const sorted = sortGroupPins([p1, p3, p2]);
  assert.deepEqual(
    sorted.map((p) => p.id),
    [103, 102, 101],
  );

  assert.equal(findPinnedMessage(sorted, { id: "msg-2", serverId: "9999" })?.id, 102);
  assert.equal(findPinnedMessage(sorted, { id: "other", serverId: "1001" })?.id, 101);
  assert.equal(findPinnedMessage(sorted, { id: "missing", serverId: "9999" }), undefined);

  const p4 = { id: 104, messageId: "msg-4", serverId: "1004", messageType: 1, summary: "Newest", senderId: "wxid_a", pinnedById: "wxid_owner" };
  const replaced = mergePinnedMessage(sorted, p4, 101);
  assert.deepEqual(
    replaced.map((p) => p.id),
    [104, 103, 102],
  );

  // Deduplicating a pin already in the list by id/serverId.
  const deduped = mergePinnedMessage(replaced, { ...p3, summary: "Latest updated" });
  assert.deepEqual(
    deduped.map((p) => p.id),
    [104, 103, 102],
  );

  const removed = removePinnedMessage(replaced, 103);
  assert.deepEqual(
    removed.map((p) => p.id),
    [104, 102],
  );

  // Banner dismissal signature changes when a new newest pin arrives.
  const sig1 = pinBannerSignature("acc", "room@chatroom", sorted);
  const sig2 = pinBannerSignature("acc", "room@chatroom", replaced);
  assert.notEqual(sig1, sig2);
  assert.equal(pinBannerSignature("acc", "room@chatroom", []), "");
});

test("describeGroupPinError classifies limit-reached (with earliest pin), refusal, uncertain, and unsupported errors", () => {
  const earliest = { id: 101, messageId: null, serverId: "1001", messageType: 1, summary: "First pin", senderId: "wxid_a", pinnedById: "wxid_owner" };
  const limit = describeGroupPinError(new NativeApiError(409, "group_pin_limit_reached", false, undefined, undefined, undefined, earliest));
  assert.equal(limit.limitReached, true);
  assert.deepEqual(limit.earliestPin, earliest);
  assert.equal(limit.uncertain, false);

  const rejected = describeGroupPinError(new NativeApiError(502, "group_pin_rejected"));
  assert.equal(rejected.rejected, true);
  assert.equal(rejected.uncertain, false);
  assert.match(rejected.message, /refused|owner|administrators/i);

  const uncertain = describeGroupPinError(new NativeApiError(502, "group_pin_uncertain"));
  assert.equal(uncertain.uncertain, true);
  assert.equal(uncertain.rejected, false);
  assert.match(uncertain.message, /confirm|Refresh/i);

  const notFound = describeGroupPinError(new NativeApiError(404, "group_pin_not_found"));
  assert.equal(notFound.notFound, true);

  const unsupported = describeGroupPinError(new NativeApiError(400, "group_pin_unsupported_message"));
  assert.equal(unsupported.rejected, true);

  const recalled = describeGroupPinError(new NativeApiError(409, "message_recalled"));
  assert.equal(recalled.rejected, true);

  assert.equal(isUnsupportedHubRoute(new NativeApiError(404, "request_failed")), true);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(404, "group_not_found")), false);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(404, "official_account_not_found")), false);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(404, "account_not_found")), false);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(502, "group_pins_unavailable")), false);
  assert.equal(isUnsupportedHubRoute(new NativeApiError(500, "request_failed")), false);
  assert.equal(isUnsupportedHubRoute(new Error("offline")), false);
});

test("describeGroupAdminError distinguishes join approval refusal, admin refusal, uncertain, and missing member", () => {
  const joinRejected = describeGroupAdminError(new NativeApiError(502, "group_change_rejected"), "join_approval");
  assert.equal(joinRejected.rejected, true);
  assert.equal(joinRejected.uncertain, false);
  assert.match(joinRejected.message, /join approval/i);

  const adminRejected = describeGroupAdminError(new NativeApiError(502, "group_change_rejected"), "administrator");
  assert.equal(adminRejected.rejected, true);
  assert.match(adminRejected.message, /administrators/i);

  const uncertain = describeGroupAdminError(new NativeApiError(502, "group_change_uncertain"), "administrator");
  assert.equal(uncertain.uncertain, true);
  assert.equal(uncertain.rejected, false);
  assert.match(uncertain.message, /confirm|Refresh/i);

  const missing = describeGroupAdminError(new NativeApiError(404, "group_member_not_found"), "administrator");
  assert.equal(missing.rejected, true);
  assert.match(missing.message, /no longer in the group/i);
});
