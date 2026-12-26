// Which received messages can start a model turn, before sender and group policy.
import { isClawBotChat, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE, type NativeMessage } from "@agent-wechat/shared";

/** Whether the message mentions this account, from exact metadata only. */
export function nativeWasMentioned(message: NativeMessage): boolean {
  // Unknown/malformed direct metadata and displayed @names never satisfy a gate.
  return message.mentions?.state === "known" && (message.mentions.self === true || message.mentions.all === true);
}
/**
 * Application-message subtypes that never start a turn: upload notices precede
 * the file itself, payment records are only shown, never answered, and a pat
 * (拍一拍) stays visible in history but is never a turn.
 */
export const NON_TRIGGER_APP_SUBTYPES: ReadonlySet<number> = new Set([
  WECHAT_APP_SUBTYPE.FILE_UPLOAD_NOTICE,
  WECHAT_APP_SUBTYPE.FILE_UPLOAD_NOTICE_VARIANT,
  WECHAT_APP_SUBTYPE.TRANSFER,
  WECHAT_APP_SUBTYPE.RED_PACKET,
  WECHAT_APP_SUBTYPE.RELATIVE_CARD,
  WECHAT_APP_SUBTYPE.TRANSFER_VARIANT,
  WECHAT_APP_SUBTYPE.PAT,
]);
/** A message of a kind that can start a turn. A ClawBot answers every message, so answering one would never end. */
export function nativeTriggerEligible(message: NativeMessage): boolean {
  return (
    message.direction === "incoming" &&
    !!message.senderId &&
    !isClawBotChat(message.threadId) &&
    [1, 3, 34, 42, 43, 47, 48, 49, 66, 67].includes(message.type) &&
    !(message.type === WECHAT_MESSAGE_TYPE.APP && NON_TRIGGER_APP_SUBTYPES.has(message.appMessageType ?? 0)) &&
    !(message.summary && ["transfer", "red_packet", "split_bill", "file_upload"].includes(message.summary.kind)) &&
    !(message.type === 1 && !message.body) &&
    !([42, 66, 67].includes(message.type) && message.summary?.kind !== "contact_card") &&
    !(message.type === 48 && (!message.location || !message.body))
  );
}
