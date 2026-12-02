import type { ChannelAgentTool } from "openclaw/plugin-sdk/channel-contract";
import type { OpenClawPluginApi, OpenClawPluginToolContext } from "openclaw/plugin-sdk/core";
import { resolveStableChannelMessageIngress } from "openclaw/plugin-sdk/channel-ingress-runtime";
import { NativeApiError, type ContactCardSendRequest } from "@agent-wechat/shared";
import { resolveWeChatIngress, resolveWeChatPolicyContext } from "./access-control.ts";
import { ensureNativeHost } from "./native-host.ts";
import { getWeChatRuntime } from "./runtime.ts";
import { resolveWeChatAccount } from "./types.ts";
import { nativeConfigurationKey } from "./native-secrets.ts";
import { nativeOutboundDelivery } from "./native-send.ts";

const name = "wechat_send_contact_card";

function text(value: unknown, label: string, max: number): string {
  if (
    typeof value !== "string" ||
    !value.trim() ||
    Buffer.byteLength(value) > max ||
    /[\u0000-\u001f\u007f]/.test(value)
  ) {
    throw Error(`Invalid ${label}`);
  }
  return value;
}

function token(value: unknown, label: string, max: number): string {
  const raw = text(value, label, max);
  if (/\s/.test(raw)) throw Error(`Invalid ${label}`);
  return raw;
}

function thread(value: unknown): string {
  return text(
    text(value, "current conversation", 256)
      .replace(/^(?:agent-)?wechat:(?:group:)?/i, "")
      .trim(),
    "current conversation",
    256,
  );
}

function contactTarget(value: unknown): string {
  const raw = token(value, "contact ID", 256);
  if (
    raw.endsWith("@chatroom") ||
    raw.endsWith("@im.chatroom") ||
    raw.endsWith("@openim") ||
    raw.endsWith("@kefu.openim") ||
    raw.endsWith("@stranger")
  ) {
    throw Error("Invalid contact ID");
  }
  return raw;
}

/**
 * Dedicated tool for sending native WeChat contact cards to the current conversation.
 * `"self"` is allowed in any permitted direct or group chat; sharing another contact's
 * card (`wxid_*` or `gh_*`) requires OpenClaw owner authorization (`senderIsOwner === true`).
 */
export function createNativeContactCardTools(
  context: OpenClawPluginToolContext,
  dependencies: { host?: typeof ensureNativeHost; core?: any } = {},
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
    const native = context.nativeChannelId ? thread(context.nativeChannelId) : undefined;
    const delivery =
      context.deliveryContext?.channel === "agent-wechat" && context.deliveryContext.to
        ? thread(context.deliveryContext.to)
        : undefined;
    if (native && delivery && native !== delivery) return [];
    conversation = native ?? delivery!;
    if (!conversation) return [];
    requester = text(context.requesterSenderId, "requester sender", 256);
  } catch {
    return [];
  }
  const configurationKey = nativeConfigurationKey(selected.native);
  const fields = ["contactId", "idempotencyKey"];
  return [
    {
      name,
      label: "Send WeChat contact card",
      description:
        "Send a native WeChat contact card to the current WeChat conversation. Use contactId \"self\" to share this account's own contact card in any permitted direct or group chat, or pass a WeChat contact / Official Account ID (wxid_* or gh_*) when authorized as the account owner. Use one idempotencyKey per intended send and reuse it after timeouts; never retry an uncertain send with a new key. Returns a durable send ID and state. Accepted means server acceptance; recipient rendering requires verification.",
      parameters: {
        type: "object",
        additionalProperties: false,
        required: ["contactId", "idempotencyKey"],
        properties: {
          contactId: {
            type: "string",
            minLength: 1,
            maxLength: 256,
            description:
              "Contact ID to share: \"self\" for this account's own contact card, or a WeChat contact / Official Account ID (owner-only).",
          },
          idempotencyKey: {
            type: "string",
            minLength: 1,
            maxLength: 200,
            description:
              "Stable unique key for this logical contact-card send. Reuse the same key and identical fields when inspecting or retrying this request.",
          },
        },
      } as ChannelAgentTool["parameters"],
      execute: async (_callId, input: unknown, signal?: AbortSignal) => {
        if (!input || typeof input !== "object" || Array.isArray(input)) {
          throw Error("Expected contact card arguments");
        }
        const args = input as Record<string, unknown>;
        if (Object.keys(args).some((key) => !fields.includes(key))) {
          throw Error("Contact card sending is restricted to the current conversation");
        }
        const key = text(args.idempotencyKey, "idempotency key", 200);
        const contactId = contactTarget(args.contactId);
        const requiresOwner = contactId !== "self";
        const guard = () => {
          signal?.throwIfAborted();
          if (requiresOwner) {
            if (
              context.senderIsOwner !== true ||
              typeof context.assertInvocationCurrent !== "function"
            ) {
              throw Error("Sharing another contact's card requires OpenClaw owner authorization");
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
            account.native.accountId !== selected.native!.accountId ||
            nativeConfigurationKey(account.native) !== configurationKey
          ) {
            throw Error("WeChat account configuration changed; start a new turn");
          }
          return { cfg: cfg!, account, native: account.native };
        };
        const core = dependencies.core ?? getWeChatRuntime();
        const authorize = async () => {
          const { cfg, account } = guard();
          const result = await resolveWeChatIngress({
            resolve:
              core.channel.inbound?.ingress?.resolveStable ?? resolveStableChannelMessageIngress,
            cfg,
            accountId: account.accountId,
            policy: resolveWeChatPolicyContext({ account, cfg, chatId: conversation }),
            isGroup: conversation.endsWith("@chatroom"),
            chatId: conversation,
            senderId: requester,
            readStoreAllowFrom: async () =>
              core.channel.pairing
                .readAllowFromStore({
                  channel: "agent-wechat",
                  accountId: account.accountId,
                  env: process.env,
                })
                .catch(() => []),
          });
          guard();
          if (result.ingress.admission !== "dispatch") {
            throw Error("WeChat conversation access is no longer allowed");
          }
        };
        await authorize();
        const { native } = guard();
        const { client } = await (dependencies.host ?? ensureNativeHost)(native);
        await authorize();
        const request: ContactCardSendRequest = {
          kind: "contact_card",
          threadId: conversation,
          contactId,
        };
        let intent;
        try {
          intent = await client.sendContactCard(native.accountId, request, key, signal);
        } catch (error) {
          if (
            !(error instanceof NativeApiError) ||
            error.status >= 500 ||
            error.code === "timeout"
          ) {
            const details = {
              threadId: conversation,
              contactId,
              idempotencyKey: key,
              state: "submission_unknown",
              note: "Inspect the send by this idempotency key. Do not resend with a new key.",
            };
            return {
              content: [{ type: "text", text: JSON.stringify(details) }],
              details,
              isError: true,
            };
          }
          throw error;
        }
        if (
          intent.accountId !== native.accountId ||
          intent.destination !== conversation ||
          !intent.id
        ) {
          throw Error(
            "Contact card receipt crosses an account or conversation boundary; inspect the original idempotency key before another send",
          );
        }
        const delivery =
          intent.state === "accepted" && intent.localMessageId && intent.serverId
            ? await nativeOutboundDelivery(
                client,
                native.accountId,
                conversation,
                [intent.localMessageId],
                { sendId: intent.id, state: intent.state, serverIds: [intent.serverId] },
              )
            : undefined;
        const details = {
          id: intent.id,
          threadId: conversation,
          contactId,
          idempotencyKey: key,
          state: intent.state,
          serverId: intent.serverId,
          messageId: delivery?.messageId || undefined,
          receiptState: delivery?.meta.receiptState,
          reason: intent.errorCode,
          note: ["accepted", "sent", "server_accepted"].includes(intent.state)
            ? "Server accepted; recipient rendering is not confirmed."
            : "Inspect this send ID or reuse the identical request/key. Do not send again with a new key.",
        };
        return {
          content: [{ type: "text", text: JSON.stringify(details) }],
          details,
          isError: ["failed", "needs_review", "cancelled"].includes(intent.state),
        };
      },
    },
  ];
}

export function registerNativeContactCardTools(api: OpenClawPluginApi): void {
  api.registerTool(
    { contextVersion: 2, create: (context) => createNativeContactCardTools(context) },
    { names: [name] },
  );
}
