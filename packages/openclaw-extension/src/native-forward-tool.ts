import type { ChannelAgentTool } from "openclaw/plugin-sdk/channel-contract";
import type { OpenClawPluginApi, OpenClawPluginToolContext } from "openclaw/plugin-sdk/core";
import { resolveStableChannelMessageIngress } from "openclaw/plugin-sdk/channel-ingress-runtime";
import {
  buildChannelKeyCandidates,
  resolveChannelEntryMatchWithFallback,
} from "openclaw/plugin-sdk/channel-targets";
import {
  NativeApiError,
  type MessageForwardMode,
  type MessageForwardRequest,
  type NativeOperation,
} from "@agent-wechat/shared";
import {
  normalizeWeChatId,
  resolveWeChatIngress,
  resolveWeChatPolicyContext,
} from "./access-control.ts";
import { ensureNativeHost } from "./native-host.ts";
import { getWeChatRuntime } from "./runtime.ts";
import { resolveWeChatAccount, type ResolvedWeChatAccount } from "./types.ts";
import { nativeConfigurationKey } from "./native-secrets.ts";

const isGroupChatId = (chatId: string): boolean =>
  chatId.endsWith("@chatroom") || chatId.endsWith("@im.chatroom");

function isExplicitlyAllowedGroup(account: ResolvedWeChatAccount, chatId: string): boolean {
  const groups = account.groups ?? {};
  const normalized = normalizeWeChatId(chatId);
  const keys = buildChannelKeyCandidates(chatId, normalized);
  const match = resolveChannelEntryMatchWithFallback<
    NonNullable<ResolvedWeChatAccount["groups"]>[string]
  >({
    entries: groups,
    keys,
    wildcardKey: "*",
    normalizeKey: normalizeWeChatId,
  });
  const entry = match.entry ?? match.wildcardEntry;
  return entry !== undefined && entry.enabled !== false;
}

const name = "wechat_forward";
const MAX_MESSAGE_IDS = 100;
const MAX_TITLE_BYTES = 1024;
const MAX_NOTE_BYTES = 64 * 1024;
const ALLOWED_FIELDS = new Set([
  "messageIds",
  "mode",
  "sourceThreadId",
  "destination",
  "title",
  "note",
  "idempotencyKey",
]);

function boundedText(value: unknown, label: string, maxBytes: number, allowMultiline = false): string {
  const controlRe = allowMultiline ? /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/ : /[\u0000-\u001f\u007f]/;
  if (
    typeof value !== "string" ||
    !value.trim() ||
    Buffer.byteLength(value) > maxBytes ||
    controlRe.test(value)
  ) {
    throw Error(`Invalid ${label}`);
  }
  return value;
}

function token(value: unknown, label: string, maxBytes: number): string {
  const raw = boundedText(value, label, maxBytes, false);
  if (/\s/.test(raw)) throw Error(`Invalid ${label}`);
  return raw;
}

function normalizeThread(value: unknown, label: string): string {
  const raw = boundedText(value, label, 256, false)
    .replace(/^(?:agent-)?wechat:(?:group:)?/i, "")
    .trim();
  return token(raw, label, 256);
}

function parseMessageIds(value: unknown): string[] {
  if (!Array.isArray(value) || value.length < 1 || value.length > MAX_MESSAGE_IDS) {
    throw Error(`messageIds must contain between 1 and ${MAX_MESSAGE_IDS} unique message IDs`);
  }
  const seen = new Set<string>();
  const ids: string[] = [];
  for (const entry of value) {
    const id = token(entry, "message ID", 8192);
    if (seen.has(id)) {
      throw Error("messageIds must not contain duplicate IDs");
    }
    seen.add(id);
    ids.push(id);
  }
  return ids;
}

/**
 * Unified message-forwarding tool (single or batch; defaults to `combine` mode).
 * Non-owners and shared group sessions are strictly confined to the current conversation and
 * verified sender allowlists. Cross-chat `sourceThreadId` or `destination` requires a private
 * direct OpenClaw owner session (`senderIsOwner === true`, live `assertInvocationCurrent`, and
 * `owner-private` memory audience when supplied) plus channel allowlist/policy verification on
 * both source and destination chats.
 */
export function createNativeForwardTools(
  context: OpenClawPluginToolContext,
  dependencies: { host?: typeof ensureNativeHost; core?: any; waitMs?: number } = {},
): ChannelAgentTool[] {
  const currentConfig = () => context.getRuntimeConfig?.() ?? context.runtimeConfig ?? context.config;
  if (!currentConfig()) return [];
  const selected = resolveWeChatAccount(currentConfig() as Record<string, unknown>);
  if (
    !selected?.enabled ||
    !selected.native ||
    context.messageChannel !== "agent-wechat" ||
    (context.agentAccountId && context.agentAccountId !== selected.accountId) ||
    (context.deliveryContext?.channel === "agent-wechat" &&
      context.deliveryContext.accountId &&
      context.deliveryContext.accountId !== selected.accountId)
  ) {
    return [];
  }
  let conversation: string;
  let requester: string;
  try {
    const native = context.nativeChannelId
      ? normalizeThread(context.nativeChannelId, "current conversation")
      : undefined;
    const delivery =
      context.deliveryContext?.channel === "agent-wechat" && context.deliveryContext.to
        ? normalizeThread(context.deliveryContext.to, "current conversation")
        : undefined;
    if (native && delivery && native !== delivery) return [];
    conversation = native ?? delivery!;
    if (!conversation) return [];
    requester = boundedText(context.requesterSenderId, "requester sender", 256);
  } catch {
    return [];
  }
  const accountId = selected.native.accountId;
  const configurationKey = nativeConfigurationKey(selected.native);

  return [
    {
      name,
      label: "Forward WeChat messages",
      description:
        "Forward one or more stored WeChat messages to a destination chat as a combined chat-history record (default mode \"combine\") or one by one (mode \"separate\"). Non-owners and group sessions may only forward messages from allowed senders within the current conversation; cross-chat sourceThreadId or destination requires a private direct OpenClaw owner session and channel policy admission on both chats. Supply a stable idempotencyKey and reuse it after timeouts; never retry an uncertain forward with a new key. Returns a durable operation ID and per-item status. Accepted means server acceptance; recipient rendering is not guaranteed.",
      parameters: {
        type: "object",
        additionalProperties: false,
        required: ["messageIds", "idempotencyKey"],
        properties: {
          messageIds: {
            type: "array",
            minItems: 1,
            maxItems: MAX_MESSAGE_IDS,
            items: {
              type: "string",
              minLength: 1,
              maxLength: 8192,
            },
            description:
              "Ordered list of 1 to 100 unique opaque local message IDs to forward (from wechat_history or message events).",
          },
          mode: {
            type: "string",
            enum: ["combine", "separate"],
            default: "combine",
            description:
              "Forwarding mode: \"combine\" (default) packages selected messages into one chat-history record (49/19); \"separate\" forwards each message individually in order.",
          },
          sourceThreadId: {
            type: "string",
            minLength: 1,
            maxLength: 256,
            description:
              "Source chat ID guard. Defaults to the current conversation. Specifying another chat requires owner authorization.",
          },
          destination: {
            type: "string",
            minLength: 1,
            maxLength: 256,
            description:
              "Target chat ID to forward into. Defaults to the current conversation. Specifying another chat requires owner authorization and channel allowlist admission.",
          },
          title: {
            type: "string",
            minLength: 1,
            maxLength: MAX_TITLE_BYTES,
            description:
              "Optional title override for the combined chat-history card. Only valid when mode is \"combine\".",
          },
          note: {
            type: "string",
            minLength: 1,
            maxLength: MAX_NOTE_BYTES,
            description:
              "Optional trailing text comment sent after the forwarded message(s) (WeChat \"Leave a message\").",
          },
          idempotencyKey: {
            type: "string",
            minLength: 1,
            maxLength: 200,
            description:
              "Stable unique key for this logical forward operation. Reuse the same key and identical request when inspecting or retrying after uncertainty.",
          },
        },
      } as ChannelAgentTool["parameters"],
      execute: async (_callId, input: unknown, signal?: AbortSignal) => {
        if (!input || typeof input !== "object" || Array.isArray(input)) {
          throw Error("Expected forward arguments");
        }
        const args = input as Record<string, unknown>;
        if (Object.keys(args).some((field) => !ALLOWED_FIELDS.has(field))) {
          throw Error("Unsupported forward argument");
        }
        const messageIds = parseMessageIds(args.messageIds);
        const mode: MessageForwardMode =
          args.mode === undefined
            ? "combine"
            : args.mode === "combine" || args.mode === "separate"
              ? args.mode
              : (() => {
                  throw Error("mode must be \"combine\" or \"separate\"");
                })();
        const key = boundedText(args.idempotencyKey, "idempotency key", 200);
        const sourceThreadId =
          args.sourceThreadId !== undefined
            ? normalizeThread(args.sourceThreadId, "sourceThreadId")
            : conversation;
        const destination =
          args.destination !== undefined
            ? normalizeThread(args.destination, "destination")
            : conversation;
        const title =
          args.title !== undefined ? boundedText(args.title, "title", MAX_TITLE_BYTES) : undefined;
        if (title !== undefined && mode !== "combine") {
          throw Error("title is only supported when mode is \"combine\"");
        }
        const note =
          args.note !== undefined ? boundedText(args.note, "note", MAX_NOTE_BYTES, true) : undefined;

        const crossChat = sourceThreadId !== conversation || destination !== conversation;

        const guard = () => {
          signal?.throwIfAborted();
          if (crossChat) {
            if (
              context.senderIsOwner !== true ||
              typeof context.assertInvocationCurrent !== "function"
            ) {
              throw Error("Cross-chat forwarding requires OpenClaw owner authorization");
            }
            if (
              isGroupChatId(conversation) ||
              normalizeWeChatId(conversation) !== normalizeWeChatId(requester)
            ) {
              throw Error(
                "Cross-chat forwarding requires a private direct OpenClaw owner session",
              );
            }
            if (
              context.memoryAudience !== undefined ||
              context.assertMemoryAudienceCurrent !== undefined
            ) {
              if (
                context.memoryAudience?.kind !== "owner-private" ||
                typeof context.assertMemoryAudienceCurrent !== "function"
              ) {
                throw Error(
                  "Cross-chat forwarding requires a private direct OpenClaw owner session",
                );
              }
              context.assertMemoryAudienceCurrent();
            }
            context.assertInvocationCurrent();
          } else {
            context.assertInvocationCurrent?.();
          }
          const cfg = currentConfig();
          const account = resolveWeChatAccount(cfg as Record<string, unknown>);
          if (
            !account?.enabled ||
            !account.native ||
            account.accountId !== selected.accountId ||
            account.native.accountId !== accountId ||
            nativeConfigurationKey(account.native) !== configurationKey
          ) {
            throw Error("WeChat account configuration changed; start a new turn");
          }
          return { cfg: cfg!, account, native: account.native };
        };

        const core = dependencies.core ?? getWeChatRuntime();
        const readAllowFrom = (acctId: string) =>
          core.channel.pairing
            .readAllowFromStore({
              channel: "agent-wechat",
              accountId: acctId,
              env: process.env,
            })
            .catch(() => []);

        const resolve =
          core.channel.inbound?.ingress?.resolveStable ?? resolveStableChannelMessageIngress;

        const senderAllowedInChat = async (
          chatId: string,
          senderId: string | undefined,
        ): Promise<boolean> => {
          const { cfg, account } = guard();
          const result = await resolveWeChatIngress({
            resolve,
            cfg,
            accountId: account.accountId,
            policy: resolveWeChatPolicyContext({ account, cfg, chatId }),
            isGroup: isGroupChatId(chatId),
            chatId,
            senderId,
            readStoreAllowFrom: () => readAllowFrom(account.accountId),
          });
          guard();
          return result.ingress.admission === "dispatch";
        };

        const authorizeCrossChatPeer = async (
          chatId: string,
          errorMessage: string,
        ): Promise<void> => {
          const { cfg, account } = guard();
          const targetIsGroup = isGroupChatId(chatId);
          const policy = resolveWeChatPolicyContext({ account, cfg, chatId });
          if (
            targetIsGroup &&
            policy.groupPolicy !== "open" &&
            !isExplicitlyAllowedGroup(account, chatId)
          ) {
            throw Error(errorMessage);
          }
          const access = await resolveWeChatIngress({
            resolve,
            cfg,
            accountId: account.accountId,
            policy,
            isGroup: targetIsGroup,
            chatId,
            senderId: targetIsGroup ? requester : chatId,
            readStoreAllowFrom: () => readAllowFrom(account.accountId),
          });
          guard();
          if (access.ingress.admission !== "dispatch") {
            throw Error(errorMessage);
          }
        };

        const authorize = async () => {
          // Always verify current conversation access.
          if (!(await senderAllowedInChat(conversation, requester))) {
            throw Error("WeChat conversation access is no longer allowed");
          }
          // When reading from a different source chat, enforce source chat policy & allowlist.
          if (sourceThreadId !== conversation) {
            await authorizeCrossChatPeer(
              sourceThreadId,
              "Source WeChat conversation is not permitted by channel policy",
            );
          }
          // When forwarding to a different destination, enforce destination policy & allowlist.
          if (destination !== conversation) {
            await authorizeCrossChatPeer(
              destination,
              "Target WeChat destination is not permitted by channel policy",
            );
          }
        };

        await authorize();
        const { native } = guard();
        const { client } = await (dependencies.host ?? ensureNativeHost)(native);
        await authorize();

        // In non-owner or shared group sessions, verify every referenced message (and any
        // embedded quoted sender) belongs to this conversation and an allowed sender before
        // submitting, matching `wechat_history` / `wechat_message` sender admission.
        if (context.senderIsOwner !== true || isGroupChatId(conversation)) {
          for (const id of messageIds) {
            const msg = await client.message(accountId, id);
            guard();
            if (
              msg.id !== id ||
              msg.accountId !== accountId ||
              msg.threadId !== sourceThreadId ||
              (msg.direction !== "outgoing" &&
                !(msg.senderId && (await senderAllowedInChat(sourceThreadId, msg.senderId))))
            ) {
              throw Error("Message is outside the permitted conversation or sender policy");
            }
            if (
              msg.quote &&
              msg.quote.direction !== "outgoing" &&
              !(
                msg.quote.senderId &&
                (await senderAllowedInChat(sourceThreadId, msg.quote.senderId))
              )
            ) {
              throw Error("Message is outside the permitted conversation or sender policy");
            }
          }
          await authorize();
        }

        const request: MessageForwardRequest = {
          destination,
          messageIds,
          sourceThreadId,
          mode,
          ...(title !== undefined ? { title } : {}),
          ...(note !== undefined ? { note } : {}),
        };

        let operation: NativeOperation;
        try {
          operation = await client.forwardMessages(accountId, request, key, signal);
        } catch (error) {
          if (
            !(error instanceof NativeApiError) ||
            error.status >= 500 ||
            error.code === "timeout"
          ) {
            const details = {
              accountId,
              destination,
              sourceThreadId,
              mode,
              messageIds,
              idempotencyKey: key,
              state: "submission_unknown",
              note: "Inspect the forward operation by this idempotency key. Do not retry with a new key.",
            };
            return {
              content: [{ type: "text" as const, text: JSON.stringify(details) }],
              details,
              isError: true,
            };
          }
          throw error;
        }

        const checkOperation = (candidate: NativeOperation, expectedId?: string) => {
          if (
            !candidate ||
            candidate.accountId !== accountId ||
            candidate.kind !== "message_forward" ||
            typeof candidate.id !== "string" ||
            !candidate.id ||
            (expectedId && candidate.id !== expectedId)
          ) {
            throw Error(
              "Forward operation receipt crosses an account or identity boundary; inspect the original idempotency key before retrying",
            );
          }
        };
        checkOperation(operation);
        const operationId = operation.id;
        const deadline = Date.now() + Math.max(0, Math.min(dependencies.waitMs ?? 5000, 15000));
        while (
          ["queued", "running", "submitting"].includes(operation.state) &&
          Date.now() < deadline
        ) {
          await new Promise((resolve) =>
            setTimeout(resolve, Math.min(250, Math.max(1, deadline - Date.now()))),
          );
          const remaining = Math.max(1, deadline - Date.now());
          try {
            guard();
            const next = await client.operation(
              accountId,
              operationId,
              signal
                ? AbortSignal.any([signal, AbortSignal.timeout(remaining)])
                : AbortSignal.timeout(remaining),
            );
            checkOperation(next, operationId);
            operation = next;
          } catch {
            // Preserve the durable operation ID without retrying submission.
            break;
          }
        }

        const resultObj =
          operation.result && typeof operation.result === "object" && !Array.isArray(operation.result)
            ? (operation.result as Record<string, unknown>)
            : {};
        const details = {
          operationId,
          idempotencyKey: key,
          accountId,
          destination,
          sourceThreadId,
          mode,
          messageIds,
          state: operation.state,
          partial: resultObj.partial === true,
          remoteOutcome:
            typeof resultObj.remoteOutcome === "string" ? resultObj.remoteOutcome : undefined,
          profileProjection:
            typeof resultObj.profileProjection === "string"
              ? resultObj.profileProjection
              : undefined,
          reason: typeof resultObj.code === "string" ? resultObj.code : undefined,
          items: Array.isArray(resultObj.items) ? resultObj.items : undefined,
          note:
            operation.state === "succeeded"
              ? "Server accepted; recipient rendering is not guaranteed."
              : "Inspect this operation ID or reuse the identical request/key. Do not forward again with a new key.",
        };
        return {
          content: [{ type: "text" as const, text: JSON.stringify(details) }],
          details,
          isError: ["failed", "needs_review", "cancelled", "expired"].includes(operation.state),
        };
      },
    },
  ];
}

export function registerNativeForwardTools(api: OpenClawPluginApi): void {
  api.registerTool(
    { contextVersion: 2, create: (context) => createNativeForwardTools(context) },
    { names: [name] },
  );
}
