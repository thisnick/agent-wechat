import { useEffect, useMemo, useRef } from "react";
import { isTypingSupportedThread, type NativeWeChatClient } from "@agent-wechat/shared";

export { isTypingSupportedThread };

/** Minimum interval between outbound typing refreshes while the user keeps editing. */
export const TYPING_REFRESH_INTERVAL_MS = 5_000;
/** Idle duration after the last edit before sending an explicit stop frame. */
export const TYPING_IDLE_STOP_MS = 6_000;

export type TypingClient = Pick<NativeWeChatClient, "setThreadTyping">;

export type TypingContext = {
  account: string | null;
  threadId: string | null;
  ownUsername?: string | null;
  enabled: boolean;
};

type TimerDeps = {
  now: () => number;
  setTimeout: typeof globalThis.setTimeout;
  clearTimeout: typeof globalThis.clearTimeout;
};

export class TypingIndicatorController {
  private readonly client: TypingClient;
  private readonly timers: TimerDeps;
  private context: TypingContext = { account: null, threadId: null, ownUsername: null, enabled: false };
  private activeTarget: { account: string; threadId: string } | null = null;
  private lastSentAt = 0;
  private idleTimer: ReturnType<typeof globalThis.setTimeout> | null = null;

  constructor(client: TypingClient, timers?: Partial<TimerDeps>) {
    this.client = client;
    this.timers = {
      now: timers?.now ?? (() => Date.now()),
      setTimeout: timers?.setTimeout ?? globalThis.setTimeout.bind(globalThis),
      clearTimeout: timers?.clearTimeout ?? globalThis.clearTimeout.bind(globalThis),
    };
  }

  updateContext(next: TypingContext): void {
    const prev = this.activeTarget;
    this.context = next;
    if (!prev) return;
    const stillValid =
      next.enabled && next.account === prev.account && next.threadId === prev.threadId && isTypingSupportedThread(next.threadId, next.ownUsername);
    if (!stillValid) {
      this.stop();
    }
  }

  onDraftInput(text: string): void {
    const { account, threadId, ownUsername, enabled } = this.context;
    if (!enabled || !account || !isTypingSupportedThread(threadId, ownUsername)) {
      if (this.activeTarget) this.stop();
      return;
    }
    if (!text.trim()) {
      this.stop();
      return;
    }
    this.armIdleTimer();
    const now = this.timers.now();
    const sameTarget = this.activeTarget?.account === account && this.activeTarget.threadId === threadId;
    if (!sameTarget || now - this.lastSentAt >= TYPING_REFRESH_INTERVAL_MS) {
      if (this.activeTarget && !sameTarget) {
        this.sendBestEffort(this.activeTarget.account, this.activeTarget.threadId, false);
      }
      this.activeTarget = { account, threadId };
      this.lastSentAt = now;
      this.sendBestEffort(account, threadId, true);
    }
  }

  onMessageSent(options?: { sentText?: boolean }): void {
    this.clearIdleTimer();
    const target = this.activeTarget;
    this.activeTarget = null;
    this.lastSentAt = 0;
    if (target && !options?.sentText) {
      this.sendBestEffort(target.account, target.threadId, false);
    }
  }

  stop(): void {
    this.clearIdleTimer();
    const target = this.activeTarget;
    this.activeTarget = null;
    this.lastSentAt = 0;
    if (target) {
      this.sendBestEffort(target.account, target.threadId, false);
    }
  }

  dispose(): void {
    this.stop();
  }

  private armIdleTimer(): void {
    this.clearIdleTimer();
    this.idleTimer = this.timers.setTimeout(() => {
      this.idleTimer = null;
      this.stop();
    }, TYPING_IDLE_STOP_MS);
  }

  private clearIdleTimer(): void {
    if (this.idleTimer !== null) {
      this.timers.clearTimeout(this.idleTimer);
      this.idleTimer = null;
    }
  }

  private sendBestEffort(account: string, threadId: string, active: boolean): void {
    if (typeof this.client.setThreadTyping !== "function") return;
    try {
      void Promise.resolve(this.client.setThreadTyping(account, threadId, active)).catch(() => {
        // Typing indicators are best-effort and must never surface an error or block messaging.
      });
    } catch {
      // Ignore synchronous mock/client failures.
    }
  }
}

export function useTypingIndicator(params: TypingContext & { client: TypingClient }) {
  const controller = useMemo(() => new TypingIndicatorController(params.client), [params.client]);
  const latest = useRef(controller);
  latest.current = controller;

  useEffect(() => {
    controller.updateContext({
      account: params.account,
      threadId: params.threadId,
      ownUsername: params.ownUsername,
      enabled: params.enabled,
    });
  }, [controller, params.account, params.threadId, params.ownUsername, params.enabled]);

  useEffect(() => {
    const onVisibility = () => {
      if (typeof document !== "undefined" && document.hidden) {
        controller.stop();
      }
    };
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onVisibility);
    }
    return () => {
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onVisibility);
      }
      controller.dispose();
    };
  }, [controller]);

  return useMemo(
    () => ({
      onDraftInput: (text: string) => latest.current.onDraftInput(text),
      onMessageSent: (options?: { sentText?: boolean }) => latest.current.onMessageSent(options),
      stop: () => latest.current.stop(),
    }),
    [],
  );
}
