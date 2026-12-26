import type { MessageTranscript, MessageTranslation, NativeMessage } from "@agent-wechat/shared";

/** Parse a message timestamp (epoch digits or ISO string) into a numeric sort key. */
export function timestamp(value: string | null): number {
  return value && /^\d+$/.test(value) ? Number(value) : Date.parse(value ?? "") || 0;
}

const NUMERIC_SERVER_ID = /^\d+$/;

function compareNumericServerIds(a: string, b: string): number {
  const left = a.replace(/^0+/, "") || "0";
  const right = b.replace(/^0+/, "") || "0";
  if (left.length !== right.length) return left.length - right.length;
  return left < right ? -1 : left > right ? 1 : 0;
}

/** Deterministic chronological comparator for messages in one conversation. */
export function compareMessages(a: NativeMessage, b: NativeMessage): number {
  const timeDiff = timestamp(a.createdAt) - timestamp(b.createdAt);
  if (timeDiff !== 0) return timeDiff;
  const aServer = a.serverId && NUMERIC_SERVER_ID.test(a.serverId) ? a.serverId : null;
  const bServer = b.serverId && NUMERIC_SERVER_ID.test(b.serverId) ? b.serverId : null;
  if (aServer && bServer) {
    const serverDiff = compareNumericServerIds(aServer, bServer);
    if (serverDiff !== 0) return serverDiff;
  } else if (aServer || bServer) {
    return aServer ? -1 : 1;
  }
  return a.id.localeCompare(b.id, undefined, { numeric: true });
}

/** Upsert `message` into `messages`, preserving chronological order and redacting recalled quotes. */
export function mergeMessage(messages: NativeMessage[], message: NativeMessage): NativeMessage[] {
  const recalled = new Set(
    messages
      .filter((item) => item.recall && item.accountId === message.accountId && item.threadId === message.threadId)
      .map((item) => item.serverId)
      .filter(Boolean),
  );
  if (message.recall) recalled.add(message.serverId ?? messages.find((item) => item.id === message.id)?.serverId ?? null);
  return [
    ...messages.filter((item) => item.id !== message.id && !(message.serverId && item.threadId === message.threadId && item.serverId === message.serverId)),
    message,
  ]
    .map((item) =>
      item.accountId === message.accountId && item.threadId === message.threadId && item.quote && recalled.has(item.quote.serverId)
        ? {
            ...item,
            quote: {
              serverId: item.quote.serverId,
              type: item.quote.type,
              state: "recalled",
            },
          }
        : item,
    )
    .sort(compareMessages);
}

/** Return a copy of `items` with matching messages patched, or `null` when none matched. */
export function patchMessageInList(
  items: NativeMessage[],
  account: string,
  messageId: string,
  patch: (message: NativeMessage) => NativeMessage,
): NativeMessage[] | null {
  let changed = false;
  const next = items.map((item) => {
    if (item.accountId !== account || item.id !== messageId) return item;
    changed = true;
    return patch(item);
  });
  return changed ? next : null;
}

/** Return a copy of `message` with a confirmed transcript saved on it. */
export function applyTranscriptPatch(message: NativeMessage, transcript: MessageTranscript): NativeMessage {
  return { ...message, transcript };
}

/** Return a copy of `message` with a confirmed translation saved on it, or removed when `undefined`. */
export function applyTranslationPatch(message: NativeMessage, translation: MessageTranslation | undefined): NativeMessage {
  if (translation) return { ...message, translation };
  const { translation: _removed, ...rest } = message;
  return rest;
}
