import type { NativeMessage, NativeRecallInfo } from "@agent-wechat/shared";
import { validateNativeRecallMetadata } from "@agent-wechat/shared";
export type NativeRecallObservation = {
  messageId?: string;
  threadId: string;
  serverId: string;
  observedAt: string;
  recalledAt?: string;
  replacementText?: string | null;
};
export function nativeRecallInfo(message: NativeMessage): NativeRecallInfo | undefined {
  if (message.recall) validateNativeRecallMetadata(message.recall);
  return message.recall;
}
export function nativeRecallIdentity(threadId: string, serverId: string): string {
  return JSON.stringify([threadId, serverId]);
}
export function validateNativeRecall(value: NativeRecallObservation): void {
  validateNativeRecallMetadata(value);
  if (
    !value ||
    typeof value.threadId !== "string" ||
    !value.threadId ||
    value.threadId.length > 4096 ||
    typeof value.serverId !== "string" ||
    !/^[1-9]\d{0,19}$/.test(value.serverId) ||
    BigInt(value.serverId) > 18446744073709551615n ||
    typeof value.observedAt !== "string" ||
    value.observedAt.length > 128 ||
    !Number.isFinite(Date.parse(value.observedAt)) ||
    (value.recalledAt !== undefined &&
      (typeof value.recalledAt !== "string" || value.recalledAt.length > 128 || !Number.isFinite(Date.parse(value.recalledAt)))) ||
    (value.messageId !== undefined && (typeof value.messageId !== "string" || !value.messageId || value.messageId.length > 4096))
  )
    throw Error("Invalid native recall observation; cursor retained");
}
