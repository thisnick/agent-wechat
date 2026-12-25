import type { GroupPin, NativeMessage } from "@agent-wechat/shared";

/** Find the existing group pin matching a stored message, by message ID or WeChat server ID. */
export function findPinnedMessage(pins: readonly GroupPin[], message: Pick<NativeMessage, "id" | "serverId">): GroupPin | undefined {
  return pins.find((pin) => (pin.messageId !== null && pin.messageId === message.id) || (Boolean(message.serverId) && pin.serverId === message.serverId));
}

/** Sort pins newest first (highest pin ID first), matching WeChat's list order. */
export function sortGroupPins(pins: readonly GroupPin[]): GroupPin[] {
  return [...pins].sort((a, b) => b.id - a.id);
}

/** Insert or update one pin in the list and optionally remove a replaced earliest pin. */
export function mergePinnedMessage(pins: readonly GroupPin[], added: GroupPin, replacedPinId?: number): GroupPin[] {
  const filtered = pins.filter((pin) => pin.id !== added.id && pin.serverId !== added.serverId && (replacedPinId === undefined || pin.id !== replacedPinId));
  return sortGroupPins([added, ...filtered]);
}

/** Remove one pin by its ID. */
export function removePinnedMessage(pins: readonly GroupPin[], pinId: number): GroupPin[] {
  return pins.filter((pin) => pin.id !== pinId);
}

/** Stable dismissal key for the top pinned-message strip; changes when the newest pin changes. */
export function pinBannerSignature(accountId: string | null, groupId: string | null, pins: readonly GroupPin[]): string {
  if (!accountId || !groupId || pins.length === 0) return "";
  return `${accountId}:${groupId}:${pins[0].id}`;
}
