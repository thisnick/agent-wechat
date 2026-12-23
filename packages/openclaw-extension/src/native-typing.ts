import { isTypingSupportedThread, type NativeWeChatClient, type TypingMode } from "@agent-wechat/shared";
import { normalizeWeChatId } from "./access-control.ts";
import { ensureNativeHost } from "./native-host.ts";
import { resolveWeChatAccount } from "./types.ts";

export type NativeTypingClient = Partial<Pick<NativeWeChatClient, "setThreadTyping">>;

/**
 * Resolve whether OpenClaw's `typingMode` disables typing for this config/agent.
 * Checks per-agent overrides (`agents.entries[agentId].typingMode` or
 * `agents.list[].typingMode`) before falling back to `agents.defaults.typingMode`.
 */
export function isOpenClawTypingDisabled(cfg: unknown, agentId?: string): boolean {
  const agents = (cfg as { agents?: unknown } | null | undefined)?.agents as
    | {
        defaults?: { typingMode?: unknown };
        entries?: Record<string, { typingMode?: unknown } | undefined>;
        list?: Array<{ id?: unknown; typingMode?: unknown } | undefined>;
      }
    | undefined;
  if (!agents || typeof agents !== "object") return false;
  if (agentId) {
    const entryMode = agents.entries?.[agentId]?.typingMode;
    if (typeof entryMode === "string") return entryMode === "never";
    if (Array.isArray(agents.list)) {
      const match = agents.list.find((item) => item && item.id === agentId);
      if (typeof match?.typingMode === "string") return match.typingMode === "never";
    }
  }
  return agents.defaults?.typingMode === "never";
}

/**
 * Send or clear a best-effort WeChat typing or voice-recording indicator for a
 * 1:1 personal peer. Unsupported threads and transport errors never throw so
 * typing never blocks or disrupts message delivery.
 */
export async function sendNativeTyping(
  client: NativeTypingClient,
  accountId: string,
  threadId: string,
  active: boolean,
  options?: { mode?: TypingMode; signal?: AbortSignal },
): Promise<boolean> {
  const target = normalizeWeChatId(threadId);
  if (!isTypingSupportedThread(target)) return false;
  if (typeof client.setThreadTyping !== "function") return false;
  try {
    const result = await client.setThreadTyping(accountId, target, active, options);
    return result?.delivered !== false;
  } catch {
    return false;
  }
}

export type NativeReplyTyping = {
  /** OpenClaw `dispatcherOptions.onReplyStart` callback (invoked on start and keepalive refresh). */
  onReplyStart: () => Promise<void>;
  /** OpenClaw `dispatcherOptions.onCleanup` callback (invoked on NO_REPLY or idle cleanup). */
  onCleanup: () => void;
  /** Wraps `beforeSend` for one attachment so typing/recording is emitted once before upload starts. */
  wrapAttachmentBeforeSend: (beforeSend: () => Promise<void>, audioAsVoice: boolean) => () => Promise<void>;
  /** Idempotently clears any active typing indicator at the end of a turn. */
  stop: () => Promise<void>;
};

/**
 * Per-turn typing lifecycle helper matching OpenClaw's WhatsApp channel behavior:
 * - starts and refreshes typing via `onReplyStart`
 * - switches to `recording` (or refreshes `typing`) right before attachment upload
 * - clears idempotently via `onCleanup` and in the turn's `finally` block
 */
export function createNativeReplyTyping(params: { client: NativeTypingClient; accountId: string; threadId: string; disabled?: boolean }): NativeReplyTyping {
  const { client, accountId, threadId, disabled = false } = params;
  let activeMode: TypingMode | null = null;
  let stopped = false;
  let inFlightStart: Promise<void> | null = null;
  let stopPromise: Promise<void> | null = null;

  const start = async (mode: TypingMode): Promise<void> => {
    if (disabled || stopped) return;
    const prev = inFlightStart;
    const current = (async () => {
      if (prev) {
        await prev;
        if (stopped) return;
      }
      const sent = await sendNativeTyping(client, accountId, threadId, true, { mode });
      if (sent) {
        activeMode = mode;
      }
    })();
    inFlightStart = current;
    await current;
  };

  const stop = async (): Promise<void> => {
    stopped = true;
    if (stopPromise) {
      await stopPromise;
      return;
    }
    stopPromise = (async () => {
      await inFlightStart;
      const mode = activeMode;
      if (!mode) return;
      activeMode = null;
      await sendNativeTyping(client, accountId, threadId, false, { mode });
    })();
    await stopPromise;
  };

  return {
    onReplyStart: () => start(activeMode ?? "typing"),
    onCleanup: () => {
      void stop();
    },
    wrapAttachmentBeforeSend: (beforeSend, audioAsVoice) => {
      let emitted = false;
      return async () => {
        await beforeSend();
        if (!emitted) {
          emitted = true;
          await start(audioAsVoice ? "recording" : "typing");
        }
      };
    },
    stop,
  };
}

type HeartbeatTypingDeps = {
  resolveHost?: typeof ensureNativeHost;
};

async function runHeartbeatTyping(
  params: {
    cfg: unknown;
    to: string;
    accountId?: string | null;
    active: boolean;
  },
  deps?: HeartbeatTypingDeps,
): Promise<void> {
  const target = normalizeWeChatId(params.to);
  if (!isTypingSupportedThread(target)) return;
  if (params.active && isOpenClawTypingDisabled(params.cfg)) return;
  const account = resolveWeChatAccount(params.cfg as Record<string, unknown>, params.accountId ?? undefined);
  if (!account?.enabled || !account.native) return;
  try {
    const { client } = await (deps?.resolveHost ?? ensureNativeHost)(account.native);
    await sendNativeTyping(client, account.native.accountId, target, params.active);
  } catch {
    // Heartbeat typing is best-effort.
  }
}

export function sendWeChatHeartbeatTyping(params: { cfg: unknown; to: string; accountId?: string | null }, deps?: HeartbeatTypingDeps): Promise<void> {
  return runHeartbeatTyping({ ...params, active: true }, deps);
}

export function clearWeChatHeartbeatTyping(params: { cfg: unknown; to: string; accountId?: string | null }, deps?: HeartbeatTypingDeps): Promise<void> {
  return runHeartbeatTyping({ ...params, active: false }, deps);
}

export async function sendWeChatHeartbeatTypingGuarded(
  params: {
    cfg: unknown;
    to: string;
    accountId?: string | null;
    signal: AbortSignal;
    assertPlatformSendAuthorized: () => void;
  },
  deps?: HeartbeatTypingDeps,
): Promise<void> {
  params.signal.throwIfAborted();
  params.assertPlatformSendAuthorized();
  const target = normalizeWeChatId(params.to);
  if (!isTypingSupportedThread(target)) return;
  if (isOpenClawTypingDisabled(params.cfg)) return;
  const account = resolveWeChatAccount(params.cfg as Record<string, unknown>, params.accountId ?? undefined);
  if (!account?.enabled || !account.native) return;
  const { client } = await (deps?.resolveHost ?? ensureNativeHost)(account.native);
  params.signal.throwIfAborted();
  params.assertPlatformSendAuthorized();
  await sendNativeTyping(client, account.native.accountId, target, true, { signal: params.signal });
  params.signal.throwIfAborted();
}
