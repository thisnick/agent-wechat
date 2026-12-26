import { isClawBotChat, type NativeThread, type NativeThreadAvatarMember, type NativeMessage, type NativeThreadMessage } from "@agent-wechat/shared";
import { t } from "./i18n.ts";
import { messagePresentation, recallText } from "./message-presentation.ts";
import { formatSummaryPreview, isKnownSummaryKind } from "./message-summary-text.ts";
import { emojiText } from "./emoji-text.ts";

export function conversationName(
  id: string,
  displayName: string | null | undefined,
  members: NativeThreadAvatarMember[] | undefined,
  ownUsername?: string | null,
): string {
  if (isClawBotChat(id)) return displayName && displayName !== id ? displayName : t("threadPreview.clawBot");
  if (!id.endsWith("@chatroom")) return displayName || (id === "filehelper" ? t("threadPreview.fileTransfer") : id);
  const savedName = displayName?.trim();
  if (savedName && savedName !== id) return savedName;
  const names = (members ?? [])
    .filter((member) => member.id !== ownUsername)
    .map((member) => {
      const name = member.displayName.trim();
      return name === member.id ? "" : name;
    })
    .filter(Boolean)
    .slice(0, 3);
  const suffix = id.slice(0, -"@chatroom".length).slice(-4);
  return t("threadPreview.groupChatNames", { names: names.length ? names.join(", ") : `…${suffix}` });
}

/** The number on a chat's unread badge, which also counts a chat marked unread by hand. An older hub sends only `unreadCount`. */
export function threadBadgeCount(thread: Pick<NativeThread, "badgeCount" | "unreadCount">): number {
  return Math.max(0, thread.badgeCount ?? thread.unreadCount ?? 0);
}

export function orderThreads(threads: NativeThread[]): NativeThread[] {
  // The hub orders both pinned and ordinary chats. Never rank its saved page again.
  return [...threads];
}

export function messageSummary(message: NativeMessage, senderName: string | null): NativeThreadMessage {
  const kind = messagePresentation(message);
  // A pat line, like a system notice, shows its sentence with no sender name.
  const line = kind === "system" || kind === "pat";
  const text =
    kind === "recalled"
      ? recallText(message)
      : line
        ? message.body || t("threadPreview.systemMessage")
        : (kind === "summary" || kind === "group_note") && message.summary
          ? formatSummaryPreview(message.summary, message.direction)
          : kind === "forwarded"
            ? message.body?.trim() || t("threadPreview.forwardedMessages")
            : ["text", "reply"].includes(kind)
              ? message.body || t("threadPreview.message")
              : kind === "link" && message.type === 49 && message.appMessageType === 51
                ? [t("threadPreview.channelsVideo"), message.link?.description?.trim()].filter(Boolean).join(": ")
                : kind === "link"
                  ? message.link?.title || t("threadPreview.link")
                  : message.type === 48 && message.location
                    ? message.location.name || message.location.address || t("threadPreview.location")
                    : [42, 66, 67].includes(message.type)
                      ? t("threadPreview.sharedContact")
                      : message.type === 50
                        ? t("threadPreview.call")
                        : message.type === 49 && message.appMessageType === 8
                          ? t("threadPreview.sticker")
                          : (
                              {
                                3: t("threadPreview.image"),
                                34: t("threadPreview.voiceMessage"),
                                43: t("threadPreview.video"),
                                47: t("threadPreview.sticker"),
                                48: t("threadPreview.location"),
                                49: t("threadPreview.attachment"),
                                62: t("threadPreview.video"),
                              } as Record<number, string>
                            )[message.type] || t("threadPreview.unsupportedMessage");
  return {
    id: message.id,
    senderId: line ? null : message.senderId,
    senderName: line ? null : senderName,
    direction: line ? null : message.direction,
    type: kind === "recalled" ? 10000 : message.type,
    text: text.replace(/\s+/g, " ").slice(0, 240),
    ...(kind === "summary" && message.summary ? { summary: message.summary } : {}),
    createdAt: message.createdAt,
  };
}

// The hub sends these placeholder previews in English; show them in the UI language.
const PREVIEW_LABELS: Record<string, () => string> = {
  "Message recalled": () => t("threadPreview.labelMessageRecalled"),
  "System message": () => t("threadPreview.labelSystemMessage"),
  "Forwarded messages": () => t("threadPreview.labelForwardedMessages"),
  Message: () => t("threadPreview.labelMessage"),
  Link: () => t("threadPreview.labelLink"),
  "Shared link": () => t("threadPreview.labelSharedLink"),
  Location: () => t("threadPreview.labelLocation"),
  "Shared contact": () => t("threadPreview.labelSharedContact"),
  Sticker: () => t("threadPreview.labelSticker"),
  Photo: () => t("threadPreview.labelPhoto"),
  Image: () => t("threadPreview.labelImage"),
  "Voice message": () => t("threadPreview.labelVoiceMessage"),
  Video: () => t("threadPreview.labelVideo"),
  File: () => t("threadPreview.labelFile"),
  Attachment: () => t("threadPreview.labelAttachment"),
  Call: () => t("threadPreview.labelCall"),
  "Video call": () => t("threadPreview.labelVideoCall"),
  "Voice call": () => t("threadPreview.labelVoiceCall"),
  Note: () => t("threadPreview.labelNote"),
  "Mini Program": () => t("threadPreview.labelMiniProgram"),
  "Channels Live": () => t("threadPreview.labelChannelsLive"),
  Transfer: () => t("threadPreview.labelTransfer"),
  "Red Packet": () => t("threadPreview.labelRedPacket"),
  "Split Bill": () => t("threadPreview.labelSplitBill"),
  "Unsupported message": () => t("threadPreview.labelUnsupportedMessage"),
};

export function threadPreview(thread: NativeThread): string {
  const message = thread.lastMessage;
  if (message === null) return t("threadPreview.noMessagesYet");
  if (!message) return t("threadPreview.previewUnavailable");
  const hasSummary = isKnownSummaryKind(message.summary);
  const normalized = hasSummary
    ? formatSummaryPreview(message.summary!, message.direction).replace(/\s+/g, " ").trim().slice(0, 240)
    : message.text.replace(/\s+/g, " ").trim();
  const translated = !hasSummary && Object.hasOwn(PREVIEW_LABELS, normalized) ? PREVIEW_LABELS[normalized]() : normalized;
  const text = emojiText(translated);
  // A system notice or a pat (拍一拍) line is its sentence alone, with no sender name.
  if (message.type === 10000 || message.type === 10002 || message.summary?.kind === "pat") return text;
  if (message.direction === "outgoing") return t("threadPreview.ownMessage", { text });
  if (thread.kind === "group" || thread.id.endsWith("@chatroom"))
    return t("threadPreview.memberMessage", {
      name: message.senderName || t("threadPreview.member"),
      text,
    });
  return text;
}
