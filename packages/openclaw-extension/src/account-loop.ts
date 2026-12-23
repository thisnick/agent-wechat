import type { NativeMessage, NativeWeChatClient } from "@agent-wechat/shared";
import type { OpenClawConfig } from "openclaw/plugin-sdk/core";
type LoopRuntime = typeof import("openclaw/plugin-sdk/pair-loop-guard-runtime");
const clients = new WeakMap<
  NativeWeChatClient,
  {
    names: Map<string, string>;
    guard: ReturnType<LoopRuntime["createPairLoopGuard"]>;
    settings: LoopRuntime["resolvePairLoopGuardSettings"];
  }
>();

/** Require loop protection before starting named monitors. Flat accounts never load this SDK module. */
export async function initializeWeChatPairGuard(client: NativeWeChatClient) {
  if (clients.has(client)) return;
  try {
    const runtime = await import("openclaw/plugin-sdk/pair-loop-guard-runtime");
    if (clients.has(client)) return;
    const guard = runtime.createPairLoopGuard();
    if (typeof guard.recordAndCheck !== "function" || typeof runtime.resolvePairLoopGuardSettings !== "function")
      throw Error("Incompatible pair loop guard API");
    clients.set(client, { names: new Map(), guard, settings: runtime.resolvePairLoopGuardSettings });
  } catch (cause) {
    throw Error("Named WeChat accounts require OpenClaw's pair-loop-guard-runtime. Update OpenClaw before starting these accounts.", { cause });
  }
}

/** Daemon account IDs are local aliases. Match senders by the signed-in username. */
export function trackWeChatIdentity(client: NativeWeChatClient, id: string, username?: unknown) {
  const state = clients.get(client);
  if (!state) throw Error("WeChat pair guard was not initialized");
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
    settings: state.settings({ defaultEnabled: true, defaultsConfig: cfg.channels?.defaults?.botLoopProtection }),
  }).suppressed;
}
