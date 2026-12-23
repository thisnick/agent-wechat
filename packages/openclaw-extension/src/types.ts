import { createAccountListHelpers } from "openclaw/plugin-sdk/account-helpers";
import type { SecretInput } from "openclaw/plugin-sdk/secret-input";
import { DEFAULT_ACCOUNT_ID, normalizeOptionalAccountId } from "openclaw/plugin-sdk/account-id";
import { bindNativeSecretContext } from "./native-secrets.ts";
import { resolveWeChatCallsConfig, type ResolvedWeChatCallsConfig, type WeChatCallsConfig } from "./calls-config.ts";

export type WeChatDmPolicy = "allowlist" | "open" | "disabled";
export type WeChatGroupPolicy = "open" | "disabled" | "allowlist";

export type WeChatGroupConfig = {
  enabled?: boolean;
  requireMention?: boolean;
  groupPolicy?: WeChatGroupPolicy;
  allowFrom?: string[];
};

export type WeChatNativeConfig = {
  mode: "managed" | "external";
  accountId: string;
  endpoint?: string;
  executable?: string;
  serverConfig?: string;
  dataDir?: string;
  listen?: string;
  token: SecretInput;
  consumerStateDir: string;
  readPolicy?: "never" | "on_inbound" | "on_model_dispatch";
  gatewayFacade?: { enabled: boolean; prefix?: string };
};

export type WeChatConfig = {
  calls?: WeChatCallsConfig;
  backend?: "native";
  native?: Omit<WeChatNativeConfig, "accountId"> & { accountId?: string };
  enabled?: boolean;
  dmPolicy?: WeChatDmPolicy;
  allowFrom?: string[];
  groupPolicy?: WeChatGroupPolicy;
  groupAllowFrom?: string[];
  groups?: Record<string, WeChatGroupConfig>;
  /** Maximum inbound attachment size kept in OpenClaw-managed storage. */
  mediaMaxMb?: number;
  defaultAccount?: string;
  accounts?: Record<string, WeChatAccountConfig>;
};

type WeChatAccountConfig = Omit<WeChatConfig, "defaultAccount" | "accounts" | "backend" | "native"> & {
  name?: string;
  native: Pick<WeChatNativeConfig, "accountId" | "readPolicy">;
};

export type ResolvedWeChatAccount = {
  calls?: ResolvedWeChatCallsConfig;
  backend?: "native";
  native?: WeChatNativeConfig;
  accountId: string;
  named?: boolean;
  name?: string;
  enabled: boolean;
  serverUrl: string;
  dmPolicy: WeChatDmPolicy;
  allowFrom: string[];
  groupPolicy: WeChatGroupPolicy;
  groupAllowFrom: string[];
  groups: Record<string, WeChatGroupConfig>;
  mediaMaxMb: number;
};

function normalizeDmPolicy(policy: unknown): WeChatDmPolicy {
  return policy === "allowlist" || policy === "open" || policy === "disabled" ? policy : "disabled";
}

function normalizeGroupPolicy(policy: unknown): WeChatGroupPolicy {
  return policy === "open" || policy === "disabled" || policy === "allowlist" ? policy : "disabled";
}

// Defaults
export const DEFAULT_MEDIA_MAX_MB = 50;
export { DEFAULT_ACCOUNT_ID };

function channelConfig(cfg: Record<string, unknown> | undefined): WeChatConfig | undefined {
  return (cfg as { channels?: { "agent-wechat"?: WeChatConfig } })?.channels?.["agent-wechat"];
}

export function hasNamedWeChatAccounts(cfg: Record<string, unknown> | undefined): boolean {
  return channelConfig(cfg)?.accounts !== undefined;
}

function pluginConfig(cfg: Record<string, unknown>) {
  return (cfg as { plugins?: { entries?: { "agent-wechat"?: { config?: WeChatConfig } } } }).plugins?.entries?.["agent-wechat"]?.config;
}

const accountKey = /^(?!(?:constructor|prototype)$)[a-z0-9][a-z0-9_-]{0,63}$/;
const helpers = createAccountListHelpers("agent-wechat");

export function listWeChatAccountIds(cfg: Record<string, unknown>): string[] {
  const wechat = channelConfig(cfg);
  if (wechat?.accounts === undefined) {
    if (wechat?.defaultAccount !== undefined && wechat.defaultAccount !== DEFAULT_ACCOUNT_ID)
      throw Error("A flat WeChat configuration uses the default account");
    const native = wechat?.native ?? pluginConfig(cfg)?.native;
    if (native && (typeof native.accountId !== "string" || !native.accountId.trim())) {
      const path = wechat?.native ? "channels.agent-wechat" : "plugins.entries.agent-wechat.config";
      throw Error(`Set ${path}.native.accountId to the daemon account ID for single-account WeChat`);
    }
    return [DEFAULT_ACCOUNT_ID];
  }
  if (wechat.calls !== undefined || pluginConfig(cfg)?.calls !== undefined)
    throw Error("With named WeChat accounts, configure calls only under accounts.<id>.calls");
  if (wechat.defaultAccount !== undefined && !accountKey.test(wechat.defaultAccount)) throw Error("Invalid channels.agent-wechat.defaultAccount");

  if (!Object.keys(wechat.accounts).length || !wechat.native || wechat.native.accountId !== undefined)
    throw Error("Configure the shared native connection and set native.accountId only under each WeChat account");
  let calls = 0;
  const nativeIds = new Set<string>();
  for (const [id, { native, calls: accountCalls }] of Object.entries(wechat.accounts)) {
    if (!accountKey.test(id)) throw Error("Use lowercase OpenClaw account IDs in channels.agent-wechat.accounts");
    if (
      !native?.accountId?.trim() ||
      native.accountId.trim() !== native.accountId ||
      Object.keys(native).some((key) => !["accountId", "readPolicy"].includes(key))
    )
      throw Error("Each WeChat account needs native.accountId and may only override native.readPolicy");
    if (accountCalls && ++calls > 1) throw Error("Configure calls on only one WeChat account");
    if (nativeIds.has(native.accountId)) throw Error("Each WeChat account must use a distinct native.accountId");
    nativeIds.add(native.accountId);
  }
  const ids = helpers.listAccountIds(cfg);
  if (wechat.defaultAccount !== undefined && !ids.includes(wechat.defaultAccount))
    throw Error("channels.agent-wechat.defaultAccount must name a configured account");
  return ids;
}

export function defaultWeChatAccountId(cfg: Record<string, unknown>): string {
  listWeChatAccountIds(cfg);
  return helpers.resolveDefaultAccountId(cfg);
}

export function resolveWeChatAccount(cfg: Record<string, unknown>, accountId?: string | null): ResolvedWeChatAccount | null {
  const wechat = channelConfig(cfg);
  const plugin = pluginConfig(cfg);
  const requested = wechat?.backend ?? plugin?.backend;
  if ((requested && requested !== "native") || (wechat && ("serverUrl" in wechat || "token" in wechat))) {
    throw new Error(
      "The official-client container backend has been removed. Configure channels.agent-wechat.native with a managed or external native daemon and a token reference; preserve the stopped official profile for takeover.",
    );
  }
  const ids = listWeChatAccountIds(cfg);
  const id = accountId == null ? helpers.resolveDefaultAccountId(cfg) : normalizeOptionalAccountId(accountId);
  if (!id || !ids.includes(id)) return null;
  const named = wechat?.accounts?.[id];
  const shared = wechat?.native ?? plugin?.native;
  const nativeId = named?.native.accountId ?? shared?.accountId;
  if (!shared || !nativeId) return null;
  const path = wechat?.native ? "channels.agent-wechat" : "plugins.entries.agent-wechat.config";
  const native = bindNativeSecretContext({ ...shared, accountId: nativeId, readPolicy: named?.native.readPolicy ?? shared.readPolicy }, cfg, `${path}.native`);
  const calls = named ? named.calls : (wechat?.calls ?? plugin?.calls);
  const serverUrl = native.mode === "external" ? (native.endpoint ?? "") : `http://${native.listen ?? "127.0.0.1:6174"}`;
  if (!serverUrl) return null;

  const policy = { ...wechat, ...named };
  return {
    calls: resolveWeChatCallsConfig(calls),
    backend: "native",
    native,
    accountId: id,
    named: Boolean(named),
    name: named?.name,
    enabled: wechat?.enabled !== false && named?.enabled !== false,
    serverUrl,
    dmPolicy: normalizeDmPolicy(policy.dmPolicy),
    allowFrom: policy.allowFrom ?? [],
    groupPolicy: normalizeGroupPolicy(policy.groupPolicy),
    groupAllowFrom: policy.groupAllowFrom ?? [],
    groups: policy.groups ?? {},
    mediaMaxMb:
      policy.mediaMaxMb !== undefined && Number.isInteger(policy.mediaMaxMb) && policy.mediaMaxMb > 0 && policy.mediaMaxMb <= 1024
        ? policy.mediaMaxMb
        : DEFAULT_MEDIA_MAX_MB,
  };
}

export interface WeChatMonitorOptions {
  account: ResolvedWeChatAccount;
  abortSignal: AbortSignal;
  runtime: any;
  setStatus: (next: any) => void;
  log?: { info?: (...args: any[]) => void; warn?: (...args: any[]) => void; error?: (...args: any[]) => void };
  cfg: any;
}
