import type { NativeMessage, NativeWeChatClient } from "@agent-wechat/shared";
import type { OpenClawConfig } from "openclaw/plugin-sdk/core";
import { createPairLoopGuard, resolvePairLoopGuardSettings } from "openclaw/plugin-sdk/pair-loop-guard-runtime";

const clients = new WeakMap<NativeWeChatClient, { names: Map<string, string>; guard: ReturnType<typeof createPairLoopGuard> }>();

/** Daemon account IDs are local aliases. Match senders by the signed-in username. */
export function trackWeChatIdentity(client: NativeWeChatClient, id: string, username?: unknown) {
  const state = clients.get(client) ?? { names: new Map<string, string>(), guard: createPairLoopGuard() };
  clients.set(client, state);
  if (typeof username === "string" && username) state.names.set(id, username);
  else state.names.delete(id);
}

/** Both directions of a DM need the same conversation key. Group rooms have their own budget. */
export function suppressWeChatPair(
  client: NativeWeChatClient,
  cfg: OpenClawConfig,
  message: Pick<NativeMessage, "accountId" | "senderId" | "threadId" | "id">,
  isGroup: boolean,
) {
  const state = clients.get(client);
  const receiverId = state?.names.get(message.accountId);
  const senderId = message.senderId;
  if (!state || !receiverId || !senderId || !Array.from(state.names.values()).includes(senderId)) return false;
  return state.guard.recordAndCheck({
    scopeId: "agent-wechat",
    conversationId: isGroup ? message.threadId : "direct",
    senderId,
    receiverId,
    eventId: JSON.stringify([message.accountId, message.id]),
    settings: resolvePairLoopGuardSettings({ defaultEnabled: true, defaultsConfig: cfg.channels?.defaults?.botLoopProtection }),
  }).suppressed;
}
