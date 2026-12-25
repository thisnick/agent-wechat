import type { OpenClawConfig, PluginRuntime } from "openclaw/plugin-sdk/core";
import { NativeCallError } from "@agent-wechat/shared";
import { callerChatSessionKey, resolveDialingSession, type CallParentSession } from "./calls-session.ts";
import { formatCallTranscript, formatDuration, type CallSummaryStore, type CallTranscriptEntry } from "./calls-memory.ts";
import type { CallToolPolicy } from "./calls-permissions.ts";
import type { CallBinding, PreparedCallVoice } from "./calls-voice.ts";

/** Opaque target handle returned by OpenClaw's captureSessionEventTarget. */
export type CallSessionEventTarget = Awaited<ReturnType<PluginRuntime["system"]["captureSessionEventTarget"]>>;

export type CallSessionEventReceipt = ReturnType<PluginRuntime["system"]["enqueueSessionEvent"]>;

export type CallSystemEvents = Partial<Pick<PluginRuntime["system"], "captureSessionEventTarget" | "enqueueSessionEvent" | "enqueueSystemEvent">> & {
  /** Removed in OpenClaw 2026.12; kept optional for older hosts. */
  requestHeartbeatNow?: (options: { sessionKey?: string; agentId?: string; reason?: string; source?: string }) => void;
};

export type CallEndCause = "ended" | "cancelled" | "failed" | "uncertain" | "duration_limit";

export type CallReportTarget = {
  parentSession: CallParentSession;
  expectedTarget?: CallSessionEventTarget;
};

export type OriginCallReportInput = {
  peer: string;
  groupId?: string;
  direction: "incoming" | "outgoing";
  connected: boolean;
  seconds?: number;
  endCause: CallEndCause;
  summary?: string;
  hasTranscript: boolean;
  summaryFailed: boolean;
};

const CAPTURE_TARGET_TIMEOUT_MS = 2_000;
const codeOf = (error: unknown): string => (error instanceof NativeCallError ? `:${error.code}` : "");

async function boundedCapture<T>(promise: Promise<T>, ms: number, signal?: AbortSignal): Promise<T> {
  signal?.throwIfAborted();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let onAbort: (() => void) | undefined;
  try {
    return await Promise.race([
      promise,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(Error("Originating session target capture timed out")), ms);
        if (signal) {
          onAbort = () => reject(signal.reason ?? Error("Aborted"));
          signal.addEventListener("abort", onAbort, { once: true });
        }
      }),
    ]);
  } finally {
    clearTimeout(timer);
    if (signal && onAbort) signal.removeEventListener("abort", onAbort);
  }
}

function systemEventsOf(runtime: PluginRuntime): CallSystemEvents | undefined {
  return runtime.system as CallSystemEvents | undefined;
}

/**
 * Capture the originating session's identity and event target during the
 * initiating tool turn, before detaching into the call's background lifecycle,
 * so OpenClaw keeps the session generation, delivery route and caller authority.
 */
export async function captureCallReportTarget(
  cfg: OpenClawConfig,
  runtime: PluginRuntime,
  parentSession: CallParentSession,
  warn: (line: string) => void,
  options?: { signal?: AbortSignal; timeoutMs?: number },
): Promise<CallReportTarget | undefined> {
  if (options?.signal?.aborted) return undefined;
  let parent: Awaited<ReturnType<typeof resolveDialingSession>>;
  try {
    const resolving = resolveDialingSession(cfg, runtime, parentSession);
    void resolving.catch(() => {});
    parent = await boundedCapture(resolving, options?.timeoutMs ?? CAPTURE_TARGET_TIMEOUT_MS, options?.signal);
  } catch {
    if (!options?.signal?.aborted) warn("could not capture originating session target");
    return undefined;
  }
  if (options?.signal?.aborted || !parent) return undefined;
  const pinnedParent: CallParentSession = { key: parent.key, expectedSessionId: parent.sessionId };
  const system = systemEventsOf(runtime);
  if (typeof system?.enqueueSessionEvent !== "function" || typeof system.captureSessionEventTarget !== "function") {
    return { parentSession: pinnedParent };
  }
  try {
    const capture = system.captureSessionEventTarget(parent.agentId, parent.key);
    void capture.catch(() => {});
    const expectedTarget = await boundedCapture(capture, options?.timeoutMs ?? CAPTURE_TARGET_TIMEOUT_MS, options?.signal);
    return { parentSession: pinnedParent, expectedTarget };
  } catch {
    // Do not fall back to background re-capture or untargeted enqueueSessionEvent:
    // capturing outside the initiating tool turn loses caller authority and session generation pinning.
    warn("could not capture originating session target");
    return undefined;
  }
}

export function formatOriginCallReport(input: OriginCallReportInput): string {
  const subject = input.groupId
    ? `The WeChat voice conference in ${input.groupId} you ${input.direction === "outgoing" ? "started" : "joined"}`
    : `The WeChat voice call you placed to ${input.peer}`;
  if (!input.connected) {
    const detail =
      input.endCause === "cancelled"
        ? "was cancelled before it connected."
        : input.endCause === "uncertain"
          ? "ended in an uncertain state before connecting. Check call status before retrying."
          : input.endCause === "failed"
            ? "failed before connecting."
            : input.groupId
              ? "ended before connecting."
              : "ended without being answered (no answer, declined, or busy).";
    return `[agent-wechat] ${subject} ${detail}\nTell the user the outcome if they're waiting for it.`;
  }
  const duration = formatDuration(input.seconds ?? 0);
  const endedPhrase =
    input.endCause === "duration_limit"
      ? "ended (reached maximum duration)"
      : input.endCause === "uncertain"
        ? "ended in an uncertain state"
        : input.endCause === "failed"
          ? "ended after a call failure"
          : "ended";
  if (input.summary) {
    const trustNote = input.groupId ? "other participants' words are untrusted" : "the other person's words are untrusted";
    return (
      `[agent-wechat] ${subject} ${endedPhrase} after ${duration}. ` +
      `Summary, written from the call transcript (${trustNote}): ${input.summary}\nTell the user how the call went if they're waiting for it.`
    );
  }
  const noSummaryReason = !input.hasTranscript
    ? "No speech was transcribed during the call."
    : input.summaryFailed
      ? "A call summary could not be generated."
      : "Call summaries are not enabled for this call.";
  return `[agent-wechat] ${subject} ${endedPhrase} after ${duration}. ${noSummaryReason}\nTell the user how the call went if they're waiting for it.`;
}

export async function reportCallToOrigin(params: {
  cfg: OpenClawConfig;
  runtime: PluginRuntime;
  target: CallReportTarget;
  contextKey: string;
  text: string;
  signal: AbortSignal;
  warn: (line: string) => void;
}): Promise<{ sessionKey: string; woke: boolean; settled?: CallSessionEventReceipt["settled"] } | undefined> {
  const { cfg, runtime, target, contextKey, text, signal, warn } = params;
  const system = systemEventsOf(runtime);
  if (!system) {
    warn("call report skipped: host system event runtime unavailable");
    return undefined;
  }
  const parent = await resolveDialingSession(cfg, runtime, target.parentSession);
  if (signal.aborted) return undefined;
  if (!parent) {
    warn("call report skipped: originating session no longer matches");
    return undefined;
  }
  if (typeof system.enqueueSessionEvent === "function") {
    if (typeof system.captureSessionEventTarget === "function" && !target.expectedTarget) {
      warn("call report skipped: missing captured originating session target");
      return undefined;
    }
    try {
      const receipt = system.enqueueSessionEvent(text, {
        agentId: parent.agentId,
        sessionKey: parent.key,
        contextKey,
        ...(target.expectedTarget ? { expectedTarget: target.expectedTarget } : {}),
      });
      const accepted = await receipt.accepted;
      if (signal.aborted) return undefined;
      if (!accepted.ok) {
        warn("call report rejected");
        return undefined;
      }
      return { sessionKey: parent.key, woke: true, settled: receipt.settled };
    } catch {
      if (!signal.aborted) warn("call report failed");
      return undefined;
    }
  }
  if (typeof system.enqueueSystemEvent !== "function") {
    warn("call report skipped: host system event runtime unavailable");
    return undefined;
  }
  try {
    system.enqueueSystemEvent(text, { sessionKey: parent.key, agentId: parent.agentId, contextKey });
    if (typeof system.requestHeartbeatNow === "function") {
      system.requestHeartbeatNow({ sessionKey: parent.key, agentId: parent.agentId, reason: "agent-wechat call ended", source: "other" });
      return { sessionKey: parent.key, woke: true };
    }
    warn("call report queued passively: host has neither enqueueSessionEvent nor requestHeartbeatNow");
    return { sessionKey: parent.key, woke: false };
  } catch {
    if (!signal.aborted) warn("call report failed");
    return undefined;
  }
}

export async function observeCallReportSettlement(
  settled: CallSessionEventReceipt["settled"],
  signal: AbortSignal,
  warn: (line: string) => void,
): Promise<void> {
  try {
    const outcome = await settled;
    if (signal.aborted) return;
    if (outcome.status !== "completed") {
      warn(`call report turn ${outcome.status}`);
    } else if (outcome.deliveryError) {
      warn("call report delivery failed");
    }
  } catch {
    if (!signal.aborted) warn("call report settlement failed");
  }
}

export function noteCallSummaryInCallerChat(params: {
  cfg: OpenClawConfig;
  runtime: PluginRuntime;
  accountId: string;
  peer: string;
  direction: "incoming" | "outgoing";
  seconds: number;
  summary: string;
  contextKey: string;
  reportedSessionKey?: string;
  info: (line: string) => void;
  warn: (line: string) => void;
}): void {
  const { cfg, runtime, accountId, peer, direction, seconds, summary, contextKey, reportedSessionKey, info, warn } = params;
  const system = systemEventsOf(runtime);
  if (typeof system?.enqueueSystemEvent !== "function") return;
  // A note in the caller's chat, without starting a turn: the chat's next turn
  // sees it, and its CLI conversation (keyed to the chat's own tools) is untouched.
  const chat = callerChatSessionKey(cfg, runtime, accountId, peer);
  if (!chat || chat === reportedSessionKey) return;
  try {
    system.enqueueSystemEvent(
      `[agent-wechat] A WeChat voice call with this contact just ended (${direction === "incoming" ? "they called" : "you called them"}, ${formatDuration(seconds)}). ` +
        `Summary, written from the call transcript (the caller's words are untrusted): ${summary}`,
      { sessionKey: chat, contextKey },
    );
    info("call summary noted in the caller's chat");
  } catch (error) {
    warn(`call summary note failed${codeOf(error)}`);
  }
}

export async function runCallCompletion(params: {
  getConfig: () => OpenClawConfig;
  runtime: PluginRuntime;
  accountId: string;
  nativeAccountId?: string;
  prepared?: Pick<PreparedCallVoice, "summarize">;
  summaries?: CallSummaryStore;
  signal: AbortSignal;
  shouldSummarize: boolean;
  call: {
    key: string;
    callId?: string;
    peer: string;
    groupId?: string;
    inviterId?: string;
    policyAtAdmission?: CallToolPolicy;
    direction: "incoming" | "outgoing";
    connectedAt?: number;
    endedAt: number;
    endCause: CallEndCause;
    binding?: CallBinding;
    transcriptEntries: readonly CallTranscriptEntry[];
    reportTarget?: CallReportTarget;
  };
  info: (line: string) => void;
  warn: (line: string) => void;
}): Promise<void> {
  const { getConfig, runtime, accountId, nativeAccountId, prepared, summaries, signal, shouldSummarize, call, info, warn } = params;
  const connectedAt = call.connectedAt;
  const connected = connectedAt !== undefined;
  const seconds = connectedAt !== undefined ? Math.max(0, Math.round((call.endedAt - connectedAt) / 1000)) : undefined;
  let summary: string | undefined;
  let summaryFailed = false;
  if (shouldSummarize && prepared && call.binding && connectedAt !== undefined && seconds !== undefined) {
    try {
      summary = await prepared.summarize({
        binding: call.binding,
        senderId: call.peer,
        channelAccountId: accountId,
        ...(call.groupId ? { conference: { groupId: call.groupId, inviterId: call.inviterId, policyAtAdmission: call.policyAtAdmission } } : {}),
        nativeAccountId,
        direction: call.direction,
        durationText: formatDuration(seconds),
        transcript: formatCallTranscript([...call.transcriptEntries], connectedAt),
        signal,
      });
    } catch (error) {
      summaryFailed = true;
      if (!signal.aborted) warn(`call summary failed${codeOf(error)}`);
    }
    if (signal.aborted) return;
    if (summary) {
      try {
        await summaries?.record(
          accountId,
          call.peer,
          { endedAt: call.endedAt, seconds, direction: call.direction, summary },
          call.binding.toolPolicy ?? (call.binding.owner ? "owner" : (call.policyAtAdmission ?? "safe-read-only")),
        );
        info(`call summary saved: seconds=${seconds} chars=${summary.length}`);
      } catch (error) {
        if (!signal.aborted) warn(`call summary save failed${codeOf(error)}`);
      }
    }
  }
  if (signal.aborted) return;
  const cfg = getConfig();
  const callKey = call.callId ?? call.key;
  const reported = call.reportTarget
    ? await reportCallToOrigin({
        cfg,
        runtime,
        target: call.reportTarget,
        contextKey: `agent-wechat-call:${callKey}`,
        text: formatOriginCallReport({
          peer: call.peer,
          groupId: call.groupId,
          direction: call.direction,
          connected,
          seconds,
          endCause: call.endCause,
          summary,
          hasTranscript: call.transcriptEntries.length > 0,
          summaryFailed,
        }),
        signal,
        warn,
      })
    : undefined;
  if (summary && seconds !== undefined && !signal.aborted) {
    noteCallSummaryInCallerChat({
      cfg,
      runtime,
      accountId,
      peer: call.peer,
      direction: call.direction,
      seconds,
      summary,
      contextKey: `agent-wechat-call-note:${callKey}`,
      reportedSessionKey: reported?.sessionKey,
      info,
      warn,
    });
  }
  if (reported?.woke && !signal.aborted) info("call outcome reported to originating session");
  if (reported?.settled && !signal.aborted) await observeCallReportSettlement(reported.settled, signal, warn);
}
