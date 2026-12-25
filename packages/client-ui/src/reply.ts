import { isClawBotChat, type NativeMessage, type QuotePartialSelection, type QuoteSendReference } from "@agent-wechat/shared";

const utf8Encoder = new TextEncoder();

export function validQuotePartialText(text: string): boolean {
  return !!text && utf8Encoder.encode(text).length <= 16384 && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\ufffe\uffff]/.test(text);
}

function validQuotePartialSelection(value: unknown): value is QuotePartialSelection {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const partial = value as Record<string, unknown>;
  if (!Object.keys(partial).every((key) => key === "text" || key === "occurrence")) return false;
  if (typeof partial.text !== "string" || !validQuotePartialText(partial.text)) {
    return false;
  }
  if (
    partial.occurrence !== undefined &&
    (typeof partial.occurrence !== "number" || !Number.isInteger(partial.occurrence) || partial.occurrence < 0 || partial.occurrence > 0xffffffff)
  ) {
    return false;
  }
  return true;
}

export function validQuoteReference(value: unknown): value is QuoteSendReference {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const quote = value as Record<string, unknown>;
  return (
    Object.keys(quote).every((key) => key === "messageId" || key === "serverId" || key === "partial") &&
    typeof quote.messageId === "string" &&
    !!quote.messageId &&
    quote.messageId.length <= 8192 &&
    typeof quote.serverId === "string" &&
    /^[1-9]\d{0,19}$/.test(quote.serverId) &&
    BigInt(quote.serverId) <= 18446744073709551615n &&
    (quote.partial === undefined || validQuotePartialSelection(quote.partial))
  );
}

export function canReply(message: NativeMessage): boolean {
  return (
    !message.recall &&
    !isClawBotChat(message.threadId) &&
    !!message.senderId &&
    ["incoming", "outgoing"].includes(message.direction ?? "") &&
    validQuoteReference({
      messageId: message.id,
      serverId: message.serverId,
    }) &&
    ((message.type === 1 && !!message.body?.trim()) ||
      (message.type === 42 && !!message.body?.trim()) ||
      [3, 34, 43, 47].includes(message.type) ||
      (message.type === 48 && !!message.location) ||
      (message.type === 49 && [1, 19, 87].includes(message.appMessageType ?? 0) && !!message.body?.trim()) ||
      (message.type === 49 && message.appMessageType === 51 && !!message.link) ||
      (message.type === 49 && [3, 4, 5, 6, 8, 57].includes(message.appMessageType ?? (message.quote ? 57 : 0))))
  );
}
