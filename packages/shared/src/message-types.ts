import type { MessageChange, NativeMessage } from "./native.generated.js";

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
  /** A music card. */
  MUSIC: 3,
  /** A video link card. */
  VIDEO_LINK: 4,
  LINK: 5,
  FILE: 6,
  STICKER: 8,
  CHAT_HISTORY: 19,
  CHANNELS_CARD: 50,
  CHANNELS_VIDEO: 51,
  GROUP_NOTE: 53,
  QUOTE_REPLY: 57,
  /** A pat line (拍一拍), shown as a centred system line. */
  PAT: 62,
  /** The notice a sender's client posts while it uploads a file. */
  FILE_UPLOAD_NOTICE: 74,
  /** A group announcement. */
  GROUP_ANNOUNCEMENT: 87,
  /** The other file form. No sample of it has been seen on the desktop platforms. */
  FILE_VARIANT: 130,
  /** The other upload-notice form. No sample of it has been seen on the desktop platforms. */
  FILE_UPLOAD_NOTICE_VARIANT: 131,
  TRANSFER: 2000,
  /** A red packet or a group split bill. */
  RED_PACKET: 2001,
  /** A Relative Card (亲属卡) record, which the desktop client doesn't open. */
  RELATIVE_CARD: 2002,
  /** Another transfer record form, which the desktop client doesn't open. */
  TRANSFER_VARIANT: 2011,
} as const;

/** Whether a stored message is a pat line (type 49, subtype 62). */
export function isPatMessage(message: Pick<NativeMessage, "type" | "appMessageType">): boolean {
  return message.type === WECHAT_MESSAGE_TYPE.APP && message.appMessageType === WECHAT_APP_SUBTYPE.PAT;
}

/** Whether a WeChat message type code represents a system notice (`>= 10000`). */
export function isSystemMessageType(type: number): boolean {
  return type >= WECHAT_MESSAGE_TYPE.SYSTEM_MIN;
}

/**
 * Whether a stored message can be selected for multi-message download.
 * Includes text, media, voice notes, contact cards (personal, OA, WeCom, support),
 * locations, links, quotes and stickers; excludes recalled and system rows.
 */
export function isDownloadableMessage(message: Pick<NativeMessage, "type" | "recall">): boolean {
  if (message.recall) return false;
  return !isSystemMessageType(message.type);
}

/**
 * Whether a stored chat message can be saved to Favorites via `POST /favorites`.
 * Matches the backend's 5 supported kinds (non-empty text, link, location, image, video)
 * for non-recalled messages that WeChat has assigned a positive server ID.
 */
export function isFavoritableMessage(message: Pick<NativeMessage, "type" | "appMessageType" | "body" | "recall" | "serverId">): boolean {
  if (message.recall) return false;
  if (!message.serverId || !/^[1-9]\d*$/.test(message.serverId)) return false;
  switch (message.type) {
    case WECHAT_MESSAGE_TYPE.TEXT:
      return typeof message.body === "string" && message.body.length > 0;
    case WECHAT_MESSAGE_TYPE.APP:
      return message.appMessageType === WECHAT_APP_SUBTYPE.LINK;
    case WECHAT_MESSAGE_TYPE.LOCATION:
    case WECHAT_MESSAGE_TYPE.IMAGE:
    case WECHAT_MESSAGE_TYPE.VIDEO:
      return true;
    default:
      return false;
  }
}

/** Why a saved message changed, sent as `change` in the data of a `message.updated` event. */
export const NATIVE_MESSAGE_CHANGE = {
  /** An upload notice became the file it announced; the message ID stays the same. */
  FILE_UPLOAD_COMPLETED: "file_upload_completed",
  /** An upload notice was deleted because its file was already saved or recalled; the message no longer exists. */
  FILE_UPLOAD_REMOVED: "file_upload_removed",
  /** A transfer or red packet changed status, such as accepted, refused or expired. */
  PAYMENT_STATUS_CHANGED: "payment_status_changed",
  /** A voice note that was still being recorded finished. */
  VOICE_NOTE_FINISHED: "voice_note_finished",
  /** A forwarded chat history's full content was fetched and saved. */
  CHAT_HISTORY_EXPANDED: "chat_history_expanded",
  /** WeChat sent the result of its safety check of the message, in the message's `security`. */
  SECURITY_CHECKED: "security_checked",
} as const satisfies Record<string, MessageChange>;
