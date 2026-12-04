// The dispatch fixture shared by the native-monitor*.test.ts files.
import { mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import type { NativeMessage, NativeWeChatClient } from "@agent-wechat/shared";
import { NativeConsumerState } from "./native-consumer-state.ts";
import { resolveWeChatAccount, type WeChatNativeConfig } from "./types.ts";

export function fixture(t: any, options: { group?: boolean; mention?: boolean; origin?: string; readPolicy?: WeChatNativeConfig["readPolicy"] } = {}) {
  const directory = mkdtempSync(join(tmpdir(), "native-model-harness-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const cfg: any = {
    channels: {
      "agent-wechat": {
        backend: "native",
        dmPolicy: "open",
        allowFrom: ["*"],
        groupPolicy: "open",
        groupAllowFrom: ["*"],
        native: {
          mode: "external",
          endpoint: "http://127.0.0.1:6174",
          accountId: "a",
          token: "synthetic-native-token-".repeat(3),
          consumerStateDir: directory,
          readPolicy: options.readPolicy,
        },
      },
    },
  };
  const account = resolveWeChatAccount(cfg)!;
  const state = new NativeConsumerState(directory, "s", "a");
  const message: NativeMessage = {
    id: "m1",
    accountId: "a",
    threadId: options.group ? "r@chatroom" : "u",
    senderId: "u",
    serverId: "9007199254740999",
    type: 1,
    direction: "incoming",
    body: "fixture",
    createdAt: "2026-10-20T12:00:00Z",
    version: "1",
    media: [],
    mentions: { state: options.mention ? "known" : "unknown", userIds: [], self: options.mention ?? null, all: null, source: null },
  };
  // The daemon's saved messages, newest last. Queued work stores only identities.
  const store = new Map<string, NativeMessage>([[message.id, message]]);
  state.accept("1", message, options.origin ?? "live");
  const add = (cursor: string, next: NativeMessage, origin = "live") => {
    store.set(next.id, next);
    state.accept(cursor, next, origin);
    return next;
  };
  const runs: any[] = [];
  const core: any = {
    channel: {
      commands: { shouldHandleTextCommands: () => false, isControlCommandMessage: () => false, shouldComputeCommandAuthorized: () => false },
      pairing: { readAllowFromStore: async () => [] },
      inbound: {
        ingress: {
          resolveStable: async (params: any) => ({
            ingress: { admission: params.policy.activation?.requireMention && !params.mentionFacts?.wasMentioned ? "skip" : "dispatch", reasonCode: "fixture" },
            activationAccess: {},
            commandAccess: {},
          }),
        },
      },
      routing: { resolveAgentRoute: () => ({ agentId: "main", sessionKey: "test", accountId: "default" }) },
      session: { resolveStorePath: () => "/unused", recordInboundSession: async () => {} },
      reply: {
        resolveEnvelopeFormatOptions: () => ({}),
        formatAgentEnvelope: ({ body }: any) => body,
        finalizeInboundContext: (ctx: any) => ctx,
        dispatchReplyWithBufferedBlockDispatcher: async (params: any) => {
          runs.push(params);
          params.replyOptions.onPreparedAgentRunStart?.("run_1");
        },
      },
    },
  };
  const client = {
    sendText: async () => ({ id: "send_1", state: "accepted" }),
    message: async (_account: string, id: string) => store.get(id)!,
    messages: async (_account: string, threadId: string) => ({
      items: [...store.values()].filter((item) => item.threadId === threadId).reverse(),
      nextCursor: null,
      coverage: {},
      sourceGeneration: "g",
    }),
  } as unknown as NativeWeChatClient;
  return { cfg, account, state, message, core, client, runs, store, add, createPipeline: (() => ({ onModelSelected: () => {} })) as any };
}
