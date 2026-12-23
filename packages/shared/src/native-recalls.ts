import type { NativeOperation, NativeRecallBatch, RecallTarget } from "./native.generated.js";
import { NativeGroupMethods } from "./native-groups.ts";
import { id } from "./native-transport.ts";

function checkServerId(serverId: unknown): void {
  if (typeof serverId !== "string" || !/^[1-9]\d{0,19}$/.test(serverId) || BigInt(serverId) > 18446744073709551615n)
    throw new Error("Invalid exact recall server ID");
}
function checkKey(idempotencyKey: unknown): void {
  if (typeof idempotencyKey !== "string" || !idempotencyKey || idempotencyKey.length > 200 || /[\r\n]/.test(idempotencyKey))
    throw new Error("Invalid recall idempotency key");
}
function isRecallOperation(operation: NativeOperation | undefined, accountId: string): boolean {
  return (
    !!operation &&
    operation.accountId === accountId &&
    operation.kind === "message_recall" &&
    typeof operation.id === "string" &&
    operation.id !== "" &&
    typeof operation.state === "string"
  );
}

/** Recalling messages this account sent. */
export class NativeRecallMethods extends NativeGroupMethods {
  /** Submit once with a stable key; inspect the returned operation after uncertainty. */
  async recallMessage(accountId: string, messageId: string, serverId: string, idempotencyKey: string, signal?: AbortSignal): Promise<NativeOperation> {
    checkServerId(serverId);
    checkKey(idempotencyKey);
    const operation = await this.request<NativeOperation>(`v1/accounts/${id(accountId)}/messages/${id(messageId)}/recall`, {
      method: "POST",
      headers: { "Idempotency-Key": idempotencyKey },
      body: JSON.stringify({ serverId }),
      signal,
    });
    if (!isRecallOperation(operation, accountId)) throw new Error("Native recall operation identity is invalid");
    return operation;
  }
  /**
   * Recall 1 to 100 messages of one chat together. Submit once with a stable key. The result has one operation per
   * message, in the order of `messages`; poll each one, because messages of the same batch can end differently.
   */
  async recallMessages(accountId: string, messages: RecallTarget[], idempotencyKey: string, signal?: AbortSignal): Promise<NativeRecallBatch> {
    if (!Array.isArray(messages) || !messages.length || messages.length > 100) throw new Error("Invalid recall message count");
    for (const message of messages) {
      id(message.messageId);
      checkServerId(message.serverId);
    }
    checkKey(idempotencyKey);
    const batch = await this.request<NativeRecallBatch>(`v1/accounts/${id(accountId)}/messages/recall`, {
      method: "POST",
      headers: { "Idempotency-Key": idempotencyKey },
      body: JSON.stringify({ messages: messages.map(({ messageId, serverId }) => ({ messageId, serverId })) }),
      signal,
    });
    if (batch?.items?.length !== messages.length || !batch.items.every((operation) => isRecallOperation(operation, accountId)))
      throw new Error("Native recall operation identity is invalid");
    return batch;
  }
}
