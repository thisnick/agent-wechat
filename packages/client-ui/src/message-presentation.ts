import { isPatMessage, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE, type NativeMessage } from "@agent-wechat/shared";
import { t } from "./i18n.ts";
import { isKnownSummaryKind } from "./message-summary-text.ts";
import { sharedLinkTarget } from "./shared-link-target.ts";

export function textMessageLink(message: NativeMessage) {
  const text = message.body?.trim();
  return messagePresentation(message) === "text" && text && !/\s/.test(text) ? sharedLinkTarget(text) : null;
}

/** A shared text whose text the hub could not read, most likely because the message is too long. */
export const textUnavailable = (message: NativeMessage) =>
  message.type === WECHAT_MESSAGE_TYPE.APP && message.appMessageType === WECHAT_APP_SUBTYPE.TEXT && !message.body?.trim();

export function recallText(message: NativeMessage) {
  // The original author controls placement, not the wording of who recalled it.
  const replacement = message.recall?.replacementText;
  if (replacement === "Message recalled") return t("messagePresentation.messageRecalled");
  return replacement || t("messagePresentation.messageRecalled");
}

// WeChat's application-message envelope also carries replies and shared cards.
// Files and shared stickers use the validated attachment download flow.
export function messagePresentation(message: NativeMessage) {
  if (message.recall) return "recalled";
  if ([10000, 10002].includes(message.type)) return "system";
  // A pat (拍一拍) is a centred line like a system notice, with its own Recall.
  if (isPatMessage(message)) return "pat";
  if (message.type === 1) return "text";
  if (message.type === 48 && message.location && message.body?.trim()) return "location";
  // A Group Note is a text bubble whose text is its body, with the entry count below.
  if (message.summary?.kind === "group_note") return "group_note";
  if (isKnownSummaryKind(message.summary)) return "summary";
  if (message.type === 49) {
    if ([1, 17, WECHAT_APP_SUBTYPE.GROUP_NOTE, 74, 87].includes(message.appMessageType ?? 0) && message.body?.trim()) return "text";
    if (message.appMessageType === 57 || message.quote) return "reply";
    if (message.appMessageType === 19 || (message.appMessageType === 40 && message.body?.trim())) return "forwarded";
    if (message.link) return "link";
    return [6, 8].includes(message.appMessageType ?? 0) ? "media" : "unsupported";
  }
  return [3, 34, 43, 47, 62].includes(message.type) ? "media" : "unsupported";
}
