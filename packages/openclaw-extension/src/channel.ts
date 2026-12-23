import { randomUUID } from "node:crypto";
import type { ChannelPlugin } from "openclaw/plugin-sdk/core";
import { DEFAULT_ACCOUNT_ID } from "openclaw/plugin-sdk/account-id";
import { createChannelMessageAdapterFromOutbound } from "openclaw/plugin-sdk/channel-outbound";
import type { ResolvedWeChatAccount } from "./types.ts";
import { defaultWeChatAccountId, hasNamedWeChatAccounts, listWeChatAccountIds, resolveWeChatAccount } from "./types.ts";
import { getWeChatRuntime } from "./runtime.ts";

import { collectWeChatStatusIssues } from "./status.ts";
import { isNativeTombstone, type NativeContact, type NativeGroup } from "@agent-wechat/shared";
import { normalizeWeChatCommandBody, normalizeWeChatId } from "./access-control.ts";
import { createWeChatMediaHandlers, wechatMediaActions } from "./outbound-options.ts";
import manifest from "../openclaw.plugin.json" with { type: "json" };
import { ensureNativeHost } from "./native-host.ts";
import { startNativeMonitor } from "./native-monitor-service.ts";
import { nativeLoginStart, nativeLoginWait } from "./native-login.ts";
import { createWeChatDurableFinal } from "./native-outbound-recovery.ts";
import { createWeChatMessagingAdapter } from "./native-target.ts";
import { clearWeChatHeartbeatTyping, sendWeChatHeartbeatTyping, sendWeChatHeartbeatTypingGuarded } from "./native-typing.ts";

const mediaHandlers = createWeChatMediaHandlers();
const wechatMessageAdapter = createChannelMessageAdapterFromOutbound({
  id: "agent-wechat",
  capabilities: {
    text: true,
    media: true,
    replyTo: true,
    messageSendingHooks: true,
  },
  outbound: mediaHandlers,
});
wechatMessageAdapter.durableFinal = createWeChatDurableFinal();

const meta: ChannelPlugin["meta"] = {
  id: "agent-wechat",
  label: "WeChat",
  selectionLabel: "WeChat (微信)",
  blurb: "WeChat messaging through the standalone native daemon.",
  docsPath: "wechat",
  order: 80,
};

export const wechatPlugin: ChannelPlugin<ResolvedWeChatAccount> = {
  id: "agent-wechat",
  meta,
  gatewayMethods: ["web.login.start", "web.login.wait"],

  capabilities: {
    chatTypes: ["direct", "group"],
    reactions: false,
    threads: false,
    media: true,
    reply: true,
    tts: { voice: { synthesisTarget: "voice-note", transcodesAudio: true } },
  },

  reload: { configPrefixes: ["channels.agent-wechat"] },
  actions: wechatMediaActions,

  configSchema: manifest.channelConfigs["agent-wechat"],

  // ---- Config adapter ----
  config: {
    listAccountIds: listWeChatAccountIds,
    defaultAccountId: defaultWeChatAccountId,
    resolveAllowFrom: ({ cfg, accountId }) => resolveWeChatAccount(cfg, accountId)?.allowFrom,
    resolveAccount: (cfg, accountId) => {
      const account = resolveWeChatAccount(cfg as unknown as Record<string, unknown>, accountId ?? undefined);
      if (!account) {
        return {
          accountId: accountId ?? defaultWeChatAccountId(cfg),
          backend: "native" as const,
          enabled: false,
          serverUrl: "",
          dmPolicy: "disabled",
          allowFrom: [],
          groupPolicy: "disabled",
          groupAllowFrom: [],
          groups: {},
          mediaMaxMb: 50,
        };
      }
      return account;
    },
    isEnabled: (account) => account.enabled && !!account.serverUrl,
    isConfigured: (account) => !!account.serverUrl,
    unconfiguredReason: () => "Configure channels.agent-wechat.native with a managed or external daemon",
  },

  // ---- Security adapter ----
  security: {
    resolveDmPolicy: ({ account }) => {
      const path = account.named ? `channels.agent-wechat.accounts.${account.accountId}` : "channels.agent-wechat";
      return {
        policy: account.dmPolicy ?? "disabled",
        allowFrom: account.allowFrom ?? [],
        allowFromPath: `${path}.allowFrom`,
        policyPath: `${path}.dmPolicy`,
        approveHint: `Add the wxid to ${path}.allowFrom`,
        normalizeEntry: (raw: string) => raw.replace(/^(agent-)?wechat:/i, "").trim(),
      };
    },
  },

  // ---- Groups adapter ----
  groups: {
    resolveRequireMention: ({ cfg, groupId, accountId }) => {
      const wechat = resolveWeChatAccount(cfg, accountId);
      if (!wechat) return true;
      if (!groupId) {
        return wechat.groups?.["*"]?.requireMention ?? true;
      }
      const exact = wechat.groups?.[groupId];
      if (exact?.requireMention != null) {
        return exact.requireMention;
      }
      const normalizedGroupId = normalizeWeChatId(groupId);
      if (normalizedGroupId && wechat.groups?.[normalizedGroupId]?.requireMention != null) {
        return wechat.groups[normalizedGroupId].requireMention;
      }
      return wechat.groups?.["*"]?.requireMention ?? true;
    },
  },

  // ---- Mention adapter ----
  mentions: {
    stripMentions: ({ text, ctx }) =>
      normalizeWeChatCommandBody(text, {
        isGroup: ctx.ChatType === "group",
        wasMentioned: ctx.WasMentioned === true,
      }),
  },

  // ---- Messaging adapter ----
  messaging: createWeChatMessagingAdapter(),

  // ---- Outbound adapter for OpenClaw hosts using the outbound hook ----
  outbound: {
    deliveryMode: "direct",
    ...mediaHandlers,
  },

  message: wechatMessageAdapter,

  gateway: {
    startAccount: async (ctx) => {
      ctx.log?.info?.(`[wechat:${ctx.accountId}] Starting native event consumer at ${ctx.account.serverUrl}`);
      return startNativeMonitor({
        account: ctx.account,
        abortSignal: ctx.abortSignal,
        runtime: ctx.runtime,
        setStatus: ctx.setStatus,
        log: ctx.log,
        cfg: ctx.cfg,
      });
    },
    loginWithQrStart: async ({ accountId, force, timeoutMs }) => {
      const account = resolveWeChatAccount(getWeChatRuntime().config.current() as Record<string, unknown>, accountId ?? undefined);
      if (!account?.native) return { message: "Configure channels.agent-wechat.native before logging in" };
      return nativeLoginStart(account, { force, timeoutMs });
    },
    logoutAccount: async ({ accountId }) => {
      const account = resolveWeChatAccount(getWeChatRuntime().config.current() as Record<string, unknown>, accountId ?? undefined);
      if (!account?.native) return { cleared: false };
      const { client } = await ensureNativeHost(account.native);
      await client.logout(account.native.accountId, randomUUID());
      return { cleared: false, loggedOut: true };
    },
    loginWithQrWait: async ({ accountId, timeoutMs }) => {
      const account = resolveWeChatAccount(getWeChatRuntime().config.current() as Record<string, unknown>, accountId ?? undefined);
      if (!account?.native) return { connected: false, message: "No native daemon configured" };
      return nativeLoginWait(account, timeoutMs);
    },
  },
  auth: {
    login: async ({ cfg, accountId, runtime }) => {
      const account = resolveWeChatAccount(cfg as Record<string, unknown>, accountId ?? undefined);
      if (!account?.native) throw new Error("Configure channels.agent-wechat.native before logging in");
      const result = await nativeLoginStart(account);
      runtime.log(result.message);
      if (result.qrDataUrl) runtime.log(result.qrDataUrl);
    },
  },
  status: {
    collectStatusIssues: collectWeChatStatusIssues,
    buildAccountSnapshot: ({ account, runtime }) => ({
      accountId: account?.accountId ?? "default",
      name: account?.name,
      backend: "native",
      handoffUnconfirmed: (runtime as any)?.handoffUnconfirmed,
      enabled: account?.enabled ?? false,
      configured: Boolean(account?.native),
      running: runtime?.running ?? false,
      connected: runtime?.connected ?? false,
      linked: runtime?.linked ?? false,
      lastError: runtime?.lastError,
    }),
  },
  directory: {
    self: async ({ cfg, accountId }) => {
      const account = resolveWeChatAccount(cfg, accountId);
      if (!account?.enabled || !account.native) return null;
      const { client } = await ensureNativeHost(account.native);
      const status = await client.account(account.native.accountId);
      return typeof status.ownUsername === "string" ? { kind: "user" as const, id: status.ownUsername } : null;
    },
    listPeers: async ({ cfg, accountId, query, limit }) => {
      const account = resolveWeChatAccount(cfg, accountId);
      if (!account?.enabled || !account.native) return [];
      const { client } = await ensureNativeHost(account.native);
      const page = await client.contacts(account.native.accountId, { query: query ?? undefined, limit: Math.min(limit ?? 50, 200) });
      return page.items
        .filter((item): item is NativeContact => !isNativeTombstone(item))
        .slice(0, limit ?? 50)
        .map((item) => ({ kind: "user" as const, id: item.id, name: item.displayName ?? item.id }));
    },
    listGroups: async ({ cfg, accountId, query, limit }) => {
      const account = resolveWeChatAccount(cfg, accountId);
      if (!account?.enabled || !account.native) return [];
      const { client } = await ensureNativeHost(account.native);
      const page = await client.groups(account.native.accountId, { query: query ?? undefined, limit: Math.min(limit ?? 50, 200) });
      return page.items
        .filter((item): item is NativeGroup => !isNativeTombstone(item))
        .slice(0, limit ?? 50)
        .map((item) => ({ kind: "group" as const, id: item.id, name: item.displayName ?? item.id }));
    },
  },
  heartbeat: {
    checkReady: async ({ cfg, accountId }) => {
      const account = resolveWeChatAccount(cfg, accountId);
      if (!account?.enabled || !account.native) return { ok: false, reason: "wechat-not-configured" };
      try {
        const { client } = await ensureNativeHost(account.native);
        const status = await client.account(account.native.accountId);
        const ready = status.authenticated === true && status.connection === "online";
        return { ok: ready, reason: ready ? "ok" : "wechat-not-logged-in" };
      } catch {
        return { ok: false, reason: "wechat-native-unreachable" };
      }
    },
    sendTyping: ({ cfg, to, accountId }) => sendWeChatHeartbeatTyping({ cfg, to, accountId }),
    clearTyping: ({ cfg, to, accountId }) => clearWeChatHeartbeatTyping({ cfg, to, accountId }),
    sendTypingGuarded: ({ cfg, to, accountId, signal, assertPlatformSendAuthorized }) =>
      sendWeChatHeartbeatTypingGuarded({ cfg, to, accountId, signal, assertPlatformSendAuthorized }),
  },
  setup: {
    applyAccountConfig: ({ cfg, accountId, input }: { cfg: any; accountId?: string; input: any }) => {
      if (hasNamedWeChatAccounts(cfg) || (accountId && accountId !== DEFAULT_ACCOUNT_ID))
        throw Error("Configure named WeChat accounts in channels.agent-wechat.accounts");
      const native = input.native ?? cfg.channels?.["agent-wechat"]?.native;
      if (!native)
        throw new Error(
          "Set channels.agent-wechat.native: mode, accountId, token reference and consumerStateDir; managed mode needs an installed wx and dataDir, external mode needs an endpoint",
        );
      return {
        ...cfg,
        channels: {
          ...cfg.channels,
          "agent-wechat": {
            ...cfg.channels?.["agent-wechat"],
            enabled: true,
            native,
          },
        },
      };
    },
  },
};
