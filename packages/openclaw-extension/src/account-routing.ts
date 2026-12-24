import type { OpenClawConfig, OpenClawPluginToolContext } from "openclaw/plugin-sdk/core";
import { hasNamedWeChatAccounts, resolveWeChatAccount } from "./types.ts";

/** Channel tools follow the trusted turn. OpenClaw handles explicit message destinations. */
export function resolveWeChatToolAccount(cfg: OpenClawConfig | undefined, context: OpenClawPluginToolContext) {
  if (!cfg) return null;
  if (!hasNamedWeChatAccounts(cfg)) return resolveWeChatAccount(cfg);
  if (!context.agentAccountId || (context.messageChannel && context.messageChannel !== "agent-wechat")) return null;
  return resolveWeChatAccount(cfg, context.agentAccountId);
}
