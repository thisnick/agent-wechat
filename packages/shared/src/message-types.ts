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
  /** A shared note (49/24). */
  NOTE: 24,
  /** A Mini Program page share or profile card (49/33). */
  MINI_PROGRAM: 33,
  /** A Mini Program share of another form (49/36). */
  MINI_PROGRAM_ALTERNATE: 36,
  CHANNELS_CARD: 50,
  CHANNELS_VIDEO: 51,
  GROUP_NOTE: 53,
  QUOTE_REPLY: 57,
  /** A pat line (拍一拍), shown as a centred system line. */
  PAT: 62,
  /** A Channels live stream (49/63). */
  CHANNELS_LIVE: 63,
  /** The notice a sender's client posts while it uploads a file. */
  FILE_UPLOAD_NOTICE: 74,
  /** A group announcement. */
  GROUP_ANNOUNCEMENT: 87,
  /** The other file form. No sample of it has been seen on the desktop platforms. */
  FILE_VARIANT: 130,
  /** The other upload-notice form. No sample of it has been seen on the desktop platforms. */
  FILE_UPLOAD_NOTICE_VARIANT: 131,
  /** Text with Markdown formatting. */
  MARKDOWN_TEXT: 139,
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

const EXCLUDED_REMINDER_CHATS = new Set([
  "blogapp",
  "brandservicesessionholder",
  "brandsessionholder",
  "floatbottle",
  "fmessage",
  "masssendapp",
  "medianote",
  "newsapp",
  "notification_messages",
  "notifymessage",
  "@opencustomerservicemsg",
  "qmessage",
  "qqmail",
  "tmessage",
  "weibo",
]);

const REMINDABLE_MESSAGE_TYPES = new Set<number>([
  WECHAT_MESSAGE_TYPE.TEXT,
  WECHAT_MESSAGE_TYPE.IMAGE,
  WECHAT_MESSAGE_TYPE.VOICE,
  WECHAT_MESSAGE_TYPE.CONTACT_CARD,
  WECHAT_MESSAGE_TYPE.VIDEO,
  WECHAT_MESSAGE_TYPE.STICKER,
  WECHAT_MESSAGE_TYPE.LOCATION,
  WECHAT_MESSAGE_TYPE.WECOM_CONTACT_CARD,
]);

/** App subtypes the official Linux client offers a reminder for (matching `wechat-core/src/app_subtypes.rs`). */
const REMINDABLE_APP_SUBTYPES = new Set<number>([
  WECHAT_APP_SUBTYPE.TEXT,
  WECHAT_APP_SUBTYPE.MUSIC,
  WECHAT_APP_SUBTYPE.LINK,
  WECHAT_APP_SUBTYPE.FILE,
  WECHAT_APP_SUBTYPE.STICKER,
  WECHAT_APP_SUBTYPE.CHAT_HISTORY,
  WECHAT_APP_SUBTYPE.NOTE,
  WECHAT_APP_SUBTYPE.MINI_PROGRAM,
  WECHAT_APP_SUBTYPE.MINI_PROGRAM_ALTERNATE,
  WECHAT_APP_SUBTYPE.CHANNELS_CARD,
  WECHAT_APP_SUBTYPE.CHANNELS_VIDEO,
  WECHAT_APP_SUBTYPE.GROUP_NOTE,
  WECHAT_APP_SUBTYPE.QUOTE_REPLY,
  WECHAT_APP_SUBTYPE.CHANNELS_LIVE,
  WECHAT_APP_SUBTYPE.GROUP_ANNOUNCEMENT,
  WECHAT_APP_SUBTYPE.FILE_VARIANT,
  WECHAT_APP_SUBTYPE.MARKDOWN_TEXT,
]);

/** Unnamed app subtypes accepted by the official client's reminder check (`wechat-core/src/app_subtypes.rs`). */
const REMINDABLE_UNNAMED_APP_SUBTYPES = new Set<number>([68, 88, 92, 93, 101, 104, 105]);

/** Whether a chat's messages are eligible for WeChat message reminders. */
export function isReminderExcludedChat(threadId: string): boolean {
  return (
    EXCLUDED_REMINDER_CHATS.has(threadId) ||
    threadId.includes("@kefu.openim") ||
    threadId.includes("@weclaw") ||
    threadId.endsWith("@qy_u") ||
    threadId.endsWith("@qy_g") ||
    threadId.endsWith("@app")
  );
}

/**
 * Whether a stored message can have a WeChat reminder set on it, matching
 * `wechat-core/src/message_reminders.rs`.
 */
export function isRemindableMessage(message: Pick<NativeMessage, "type" | "appMessageType" | "direction" | "threadId" | "recall" | "serverId">): boolean {
  if (message.recall) return false;
  if (!message.serverId || !/^[1-9]\d{0,19}$/.test(message.serverId) || BigInt(message.serverId) > 18446744073709551615n) return false;
  if (isReminderExcludedChat(message.threadId)) return false;
  if (message.type === WECHAT_MESSAGE_TYPE.APP) {
    const subtype = message.appMessageType;
    if (subtype == null) return false;
    if (REMINDABLE_APP_SUBTYPES.has(subtype) || REMINDABLE_UNNAMED_APP_SUBTYPES.has(subtype)) return true;
    return subtype === WECHAT_APP_SUBTYPE.TRANSFER && message.direction === "incoming";
  }
  return REMINDABLE_MESSAGE_TYPES.has(message.type);
}

const PINNABLE_APP_SUBTYPES: ReadonlySet<number> = new Set([
  WECHAT_APP_SUBTYPE.TEXT,
  WECHAT_APP_SUBTYPE.MUSIC,
  WECHAT_APP_SUBTYPE.VIDEO_LINK,
  WECHAT_APP_SUBTYPE.LINK,
  WECHAT_APP_SUBTYPE.FILE,
  WECHAT_APP_SUBTYPE.STICKER,
  WECHAT_APP_SUBTYPE.CHAT_HISTORY,
  WECHAT_APP_SUBTYPE.NOTE,
  WECHAT_APP_SUBTYPE.MINI_PROGRAM,
  WECHAT_APP_SUBTYPE.MINI_PROGRAM_ALTERNATE,
  WECHAT_APP_SUBTYPE.CHANNELS_CARD,
  WECHAT_APP_SUBTYPE.CHANNELS_VIDEO,
  WECHAT_APP_SUBTYPE.GROUP_NOTE,
  WECHAT_APP_SUBTYPE.QUOTE_REPLY,
  WECHAT_APP_SUBTYPE.PAT,
  WECHAT_APP_SUBTYPE.CHANNELS_LIVE,
  WECHAT_APP_SUBTYPE.GROUP_ANNOUNCEMENT,
  WECHAT_APP_SUBTYPE.FILE_VARIANT,
]);

/**
 * Whether a stored message in an ordinary group (`@chatroom`) can be pinned at the top of the group.
 * Matches `group_pin_summary.rs`: excludes recalled messages, unsent messages without a server ID,
 * system notices, personal contact cards, transfers, red packets, split bills, and upload notices.
 */
export function isPinnableGroupMessage(
  message: Pick<NativeMessage, "threadId" | "type" | "appMessageType" | "body" | "recall" | "serverId" | "summary">,
): boolean {
  if (!message.threadId.endsWith("@chatroom")) return false;
  if (message.recall) return false;
  if (!message.serverId || !/^[1-9]\d*$/.test(message.serverId)) return false;
  if (isSystemMessageType(message.type)) return false;
  switch (message.type) {
    case WECHAT_MESSAGE_TYPE.TEXT:
      return typeof message.body === "string" && message.body.length > 0;
    case WECHAT_MESSAGE_TYPE.IMAGE:
    case WECHAT_MESSAGE_TYPE.VOICE:
    case WECHAT_MESSAGE_TYPE.VIDEO:
    case WECHAT_MESSAGE_TYPE.STICKER:
    case WECHAT_MESSAGE_TYPE.LOCATION:
    case WECHAT_MESSAGE_TYPE.WECOM_CONTACT_CARD:
      return true;
    case WECHAT_MESSAGE_TYPE.CONTACT_CARD:
      return message.summary?.kind === "contact_card" && (message.summary.cardKind === "official_account" || message.summary.cardKind === "photo_account");
    case WECHAT_MESSAGE_TYPE.VOIP_CALL:
      return message.summary?.kind === "call" && (message.summary.media === "voice" || message.summary.media === "video");
    case WECHAT_MESSAGE_TYPE.APP:
      return message.appMessageType != null && PINNABLE_APP_SUBTYPES.has(message.appMessageType);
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
  /** WeChat's safety check of the message was saved or updated. */
  SECURITY_CHECKED: "security_checked",
} as const satisfies Record<string, MessageChange>;
