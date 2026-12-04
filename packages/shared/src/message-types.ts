import type { NativeMessage } from "./native.generated.js";

/** Named WeChat message `type` codes shared across UI and SDK helpers. */
export const WECHAT_MESSAGE_TYPE = {
  TEXT: 1,
  IMAGE: 3,
  VOICE: 34,
  MAIL_NOTICE: 35,
  CONTACT_CARD: 42,
  VIDEO: 43,
  STICKER: 47,
  LOCATION: 48,
  APP: 49,
  VOIP_CALL: 50,
  SHORT_VIDEO: 62,
  WECOM_CONTACT_CARD: 66,
  CUSTOMER_SUPPORT_CARD: 67,
  SYSTEM_MIN: 10000,
  RECALLED_SYSTEM: 10002,
} as const;

/** Named WeChat type-49 (`APP`) `appMessageType` subtype codes. */
export const WECHAT_APP_SUBTYPE = {
  TEXT: 1,
  LINK: 5,
  FILE: 6,
  STICKER: 8,
  CHAT_HISTORY: 19,
  CHANNELS_VIDEO: 51,
  QUOTE_REPLY: 57,
} as const;

/** Whether a WeChat message type code represents a system notice (`>= 10000`). */
export function isSystemMessageType(type: number): boolean {
  return type >= WECHAT_MESSAGE_TYPE.SYSTEM_MIN;
}

/**
 * Whether a stored message can be selected for multi-message download.
 * Includes text, media, voice notes, contact cards (personal, OA, WeCom, support),
 * locations, links, quotes and stickers; excludes recalled and system rows.
 */
export function isDownloadableMessage(
  message: Pick<NativeMessage, "type" | "recall">,
): boolean {
  if (message.recall) return false;
  return !isSystemMessageType(message.type);
}
