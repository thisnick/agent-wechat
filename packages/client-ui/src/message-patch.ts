import type { MessageTranscript, MessageTranslation, NativeMessage } from "@agent-wechat/shared";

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
