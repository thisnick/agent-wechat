import type { OpenClawPluginToolContext, PluginRuntime } from "openclaw/plugin-sdk/core";
import { resolveWeChatToolAccount } from "./account-routing.ts";
import { nativeConfigurationKey } from "./native-secrets.ts";

type NativeConnectionConfig = NonNullable<NonNullable<ReturnType<typeof resolveWeChatToolAccount>>["native"]>;

type SessionEntryReadAsync = PluginRuntime["agent"]["session"]["getSessionEntryAsync"];
export type OwnerSessionReader = Pick<PluginRuntime["agent"]["session"], "resolveStorePath"> & {
  getSessionEntry?: (...args: Parameters<SessionEntryReadAsync>) => Awaited<ReturnType<SessionEntryReadAsync>>;
  getSessionEntryAsync?: SessionEntryReadAsync;
};
export type OwnerRouteResolver = Pick<PluginRuntime["channel"]["routing"], "resolveAgentRoute">;
export type StoredSession = Awaited<ReturnType<SessionEntryReadAsync>>;

const PER_PERSON_DM_SCOPES = new Set(["per-peer", "per-channel-peer", "per-account-channel-peer"]);

/**
 * The owner's own chat, judged from the stored session as OpenClaw judges an
 * owner-private memory audience (a root `direct` session of this incarnation),
 * plus: its external delivery route goes back to the requester (a WeChat route on
 * the plugin's account), and OpenClaw's router gives this requester exactly this
 * session under a per-person DM scope. Cron and `main` sessions route nowhere
 * external, and a session shared with others is not the requester's own.
 */
function isOwnerChatSession(
  entry: StoredSession,
  context: OpenClawPluginToolContext,
  owner: { cfg: unknown; accountId: string; routing?: OwnerRouteResolver },
): boolean {
  const sender = context.requesterSenderId;
  const route = entry?.delivery?.kind === "external" ? entry.delivery.context : undefined;
  if (
    !entry ||
    !sender ||
    entry.sessionId !== context.sessionId ||
    entry.chatType !== "direct" ||
    entry.spawnedBy !== undefined ||
    !route?.channel ||
    route.threadId !== undefined ||
    (route.channel === "agent-wechat" && (route.accountId ?? "default") !== owner.accountId) ||
    ![sender, `${route.channel}:${sender}`, ...(route.channel === "agent-wechat" ? [`wechat:${sender}`] : [])].includes(route.to ?? "")
  )
    return false;
  try {
    const resolved = owner.routing?.resolveAgentRoute({
      cfg: owner.cfg as never,
      channel: route.channel,
      accountId: route.accountId,
      peer: { kind: "direct", id: sender },
    });
    return !!resolved && resolved.agentId === context.agentId && resolved.sessionKey === context.sessionKey && PER_PERSON_DM_SCOPES.has(resolved.dmScope ?? "");
  } catch {
    return false;
  }
}

export type OwnerSessionGate = {
  accountId: string;
  guard: (signal?: AbortSignal) => NativeConnectionConfig;
  ownerSessionCurrent: (afterChange: boolean, afterChangeHint?: string) => Promise<void>;
  recheckAfterCall: (afterChange: boolean, afterChangeHint?: string, signal?: AbortSignal) => Promise<void>;
};

/**
 * Enforces live owner authority in the owner's private chat for account-wide
 * optional OpenClaw tools (contacts, personal text status, Official Accounts).
 * Returns `null` when the tool must remain hidden from this session.
 */
export function createOwnerSessionGate(
  context: OpenClawPluginToolContext,
  dependencies: {
    sessions?: OwnerSessionReader;
    routing?: OwnerRouteResolver;
    afterChangeHint?: string;
  } = {},
): OwnerSessionGate | null {
  const currentConfig = () => context.getRuntimeConfig?.() ?? context.runtimeConfig ?? context.config;
  const ownerAuthority = () => context.senderIsOwner === true && typeof context.assertInvocationCurrent === "function";
  // A memory audience that OpenClaw resolves decides privacy whenever it is supplied.
  const audienceOwner = () => context.memoryAudience?.kind === "owner-private" && typeof context.assertMemoryAudienceCurrent === "function";
  // OpenClaw's Claude CLI tool bridge passes the owner bit, session and requester
  // but no memory audience. Without one, check the stored session ourselves.
  const noAudience = () =>
    context.memoryAudience === undefined &&
    context.assertMemoryAudienceCurrent === undefined &&
    !!context.agentId &&
    !!context.sessionKey &&
    !!context.sessionId &&
    !!context.requesterSenderId;
  const selected = resolveWeChatToolAccount(currentConfig(), context);
  if (!selected?.enabled || !selected.native) return null;
  const sessionQuery = () => {
    const agentId = context.agentId ?? "";
    const sessionKey = context.sessionKey ?? "";
    const sessions = dependencies.sessions;
    if (!agentId || !sessionKey || !sessions) throw Error("Missing OpenClaw session context");
    const cfg = currentConfig() as { session?: { store?: string } } | undefined;
    return {
      agentId,
      storePath: sessions.resolveStorePath(cfg?.session?.store, { agentId }),
      sessionKey,
      readConsistency: "latest" as const,
    };
  };
  const ownerChat = (entry: StoredSession) =>
    isOwnerChatSession(entry, context, {
      cfg: currentConfig(),
      accountId: selected.accountId,
      routing: dependencies.routing,
    });
  // Whether the model sees the tools needs an answer now, so it uses the
  // synchronous read; without one the tools stay hidden. Each call decides with a
  // fresh asynchronous read before its effect and again before its result.
  const readOwnerChatNow = () => {
    try {
      return ownerChat(dependencies.sessions?.getSessionEntry?.(sessionQuery()));
    } catch {
      return false;
    }
  };
  const viaAudience = audienceOwner();
  if (!ownerAuthority() || !(viaAudience || (noAudience() && readOwnerChatNow()))) return null;
  if (
    (context.agentAccountId && context.agentAccountId !== selected.accountId) ||
    (context.deliveryContext?.channel === "agent-wechat" && context.deliveryContext.accountId && context.deliveryContext.accountId !== selected.accountId)
  )
    return null;

  const accountId = selected.native.accountId;
  const configuration = nativeConfigurationKey(selected.native);
  const afterHint = dependencies.afterChangeHint ?? "Check it with status and the same idempotency key.";
  const privateOwner = () => ownerAuthority() && (viaAudience ? audienceOwner() : noAudience());

  const ownerSessionCurrent = async (afterChange: boolean, afterChangeHint?: string) => {
    if (viaAudience) return;
    const hint = afterChangeHint ?? afterHint;
    const sessions = dependencies.sessions;
    let entry: StoredSession;
    try {
      entry = sessions?.getSessionEntryAsync ? await sessions.getSessionEntryAsync(sessionQuery()) : sessions?.getSessionEntry?.(sessionQuery());
    } catch {
      throw Error(
        afterChange
          ? `Could not reread the OpenClaw session before returning; a change may already have been made. ${hint}`
          : "Could not read the OpenClaw session to confirm the private owner chat",
      );
    }
    if (!ownerChat(entry))
      throw Error(
        afterChange
          ? `A private OpenClaw owner session is required to return this result; a change may already have been made. ${hint}`
          : "A private OpenClaw owner session is required",
      );
  };

  const guard = (signal?: AbortSignal): NativeConnectionConfig => {
    signal?.throwIfAborted();
    if (!privateOwner() || typeof context.assertInvocationCurrent !== "function") {
      throw Error("A private OpenClaw owner session is required");
    }
    context.assertInvocationCurrent();
    context.assertMemoryAudienceCurrent?.();
    const current = resolveWeChatToolAccount(currentConfig(), context);
    if (
      !current?.enabled ||
      !current.native ||
      current.accountId !== selected.accountId ||
      current.native.accountId !== accountId ||
      nativeConfigurationKey(current.native) !== configuration
    )
      throw Error("WeChat account configuration changed; start a new turn");
    return current.native;
  };

  const recheckAfterCall = async (afterChange: boolean, afterChangeHint?: string, signal?: AbortSignal) => {
    const hint = afterChangeHint ?? afterHint;
    const runGuard = () => {
      try {
        guard(signal);
      } catch (error) {
        if (afterChange && !signal?.aborted) {
          const base = error instanceof Error ? error.message : "Could not verify the OpenClaw owner session before returning";
          throw Error(`${base}; a change may already have been made. ${hint}`);
        }
        throw error;
      }
    };
    runGuard();
    await ownerSessionCurrent(afterChange, hint);
    runGuard();
  };

  return { accountId, guard, ownerSessionCurrent, recheckAfterCall };
}
