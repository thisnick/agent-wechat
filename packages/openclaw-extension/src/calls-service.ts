import { randomUUID } from "node:crypto";
import { join } from "node:path";
import type { OpenClawConfig, OpenClawPluginToolContext, PluginRuntime } from "openclaw/plugin-sdk/core";
import {
  NativeCallError,
  type CallAudioFormat,
  type CallEvent,
  type CallOffer,
  type CallPendingOffer,
  type CallView,
  type CallConferenceInvitation,
  type NativeCallMediaClient,
  type NativeCallsClient,
  type NativeCallPcmObserver,
  type NativeCallWebSocketFactory,
} from "@agent-wechat/shared";
import { ensureNativeHost } from "./native-host.ts";
import { resolveWeChatAccount, type ResolvedWeChatAccount } from "./types.ts";
import { resolveConferenceGroupConfig, type ResolvedWeChatVoiceCallsConfig } from "./calls-config.ts";
import { prepareOpenClawCallVoice, type CallBackgroundRunner, type CallBinding, type CallVoiceSession, type PreparedCallVoice } from "./calls-voice.ts";
import { CallPcmOutput, type CallAudioClearReason } from "./calls-audio.ts";
import { CallPcmMixer } from "./calls-mixer.ts";
import {
  conferenceCallPolicy,
  directCallPolicy,
  restrictCallPolicy,
  isExactCallOwner,
  type CallToolPolicy,
  type CallPolicyReason,
} from "./calls-permissions.ts";
import { CallContextTracker, resolveCallIdentity, resolveCallInvitees, resolveCallParticipant, type CallPerson } from "./calls-context.ts";
import { MAX_CALL_INVITEES, waitForSpeechPlayed } from "./calls-control.ts";
import { nativeConfigurationKey } from "./native-secrets.ts";
import { CallAudioTrace } from "./calls-audio-trace.ts";
import { CallTimingTracker } from "./calls-timing.ts";
import type { CallParentSession } from "./calls-session.ts";
import { CallSummaryStore, CallTranscript, loadCallStartContext } from "./calls-memory.ts";
import { captureCallReportTarget, runCallCompletion, type CallEndCause, type CallReportTarget } from "./calls-report.ts";

export type CallMediaPort = Pick<NativeCallMediaClient, "frames" | "tracks" | "sendPcm" | "stopAudio" | "close">;
export type CallControlPort = Pick<NativeCallsClient, "connect" | "events" | "ready" | "dial" | "answer" | "end" | "clearAudio" | "close"> &
  Partial<Pick<NativeCallsClient, "startConference" | "joinConference" | "invite">> & {
    attachMedia(callId: string, observePcm?: NativeCallPcmObserver): Promise<CallMediaPort>;
  };
export type CallServiceDependencies = {
  client?: CallControlPort;
  prepareVoice?: typeof prepareOpenClawCallVoice;
  host?: typeof ensureNativeHost;
  socketFactory?: NativeCallWebSocketFactory;
  logAudioTrace?: (line: string) => void;
  /** Opens a fresh control client, e.g. to resume after calling stopped (tests). */
  createClient?: () => CallControlPort;
  /** Always-on warnings, independent of audio tracing. */
  warn?: (line: string) => void;
  info?: (line: string) => void;
  runInBackgroundContext?: CallBackgroundRunner;
  /** The plugin state directory, where call summaries are kept. */
  stateDir?: string;
  summaries?: CallSummaryStore;
};
type Owned = {
  key: string;
  peer: string;
  groupId?: string;
  direction: "incoming" | "outgoing";
  transcript: CallTranscript;
  connectedAt?: number;
  endedAt?: number;
  endCause?: CallEndCause;
  binding?: CallBinding;
  summarized?: boolean;
  context: CallContextTracker;
  inviterId?: string;
  policyAtAdmission?: CallToolPolicy;
  policyReason?: CallPolicyReason;
  contextTimer?: ReturnType<typeof setTimeout>;
  contextReady?: boolean;
  nameRequests: Set<string>;
  inputTimer?: ReturnType<typeof setInterval>;
  invitationResults?: Extract<CallEvent, { type: "call.invitation_result" }>;
  callId?: string;
  parentSession?: CallParentSession;
  reportTarget?: CallReportTarget;
  call?: CallView;
  claimed: boolean;
  submitted: boolean;
  abort: AbortController;
  retired: boolean;
  attaching: boolean;
  endStarted: boolean;
  ready: boolean;
  incomingReadinessAttempted: boolean;
  claiming: boolean;
  candidateRevision?: number;
  offered?: CallOffer;
  voice?: CallVoiceSession;
  media?: CallMediaPort;
  output?: CallPcmOutput;
  trace?: CallAudioTrace;
  timing: CallTimingTracker;
  timer?: ReturnType<typeof setTimeout>;
  endTimer?: ReturnType<typeof setTimeout>;
  voiceClosing?: Promise<void>;
};
const TERMINAL_WAIT_MS = 30_000;
const RECENT_CONTEXT_WAIT_MS = 2_000;
/** Within RECENT_CONTEXT_WAIT_MS, so the invitees found by then still reach the voice model. */
const INVITEE_LOOKUP_MS = 1_500;
const MEDIA_CLOSE_GRACE_MS = 150;
const MAX_RECOVERY_ATTEMPTS = 30;
type CallAccess = { signal?: AbortSignal; assertCurrent: () => void; parentSession?: CallParentSession };
/** A fixed error code for logs; other error text can contain private details. */
const codeOf = (error: unknown): string => (error instanceof NativeCallError ? `:${error.code}` : "");
const waitUnref = (ms: number): Promise<void> =>
  new Promise((resolve) => {
    const timer = setTimeout(resolve, ms);
    timer.unref?.();
  });
const bounded = async <T>(promise: Promise<T>, ms: number): Promise<T> => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      promise,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(Error("Calling operation timed out")), ms);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
};
export async function nativeCallSocketFactory(): Promise<NativeCallWebSocketFactory> {
  const wsPath: string = "ws";
  const module = await import(wsPath);
  const WebSocket = module.default;
  if (typeof WebSocket !== "function") throw Error("Calling WebSocket transport unavailable");
  return (url, options) => new WebSocket(url, { ...options, followRedirects: false, perMessageDeflate: false });
}

/** An ordinary daemon client. Connecting grants neither a call claim nor chat
 * authority, and a failed/uncertain command is never retried as a new call. */
export class NativeCallService {
  private client?: CallControlPort;
  private prepared?: PreparedCallVoice;
  private format?: CallAudioFormat;
  private capabilities: Extract<CallEvent, { type: "hello" }>["capabilities"] = {};
  private invitations: CallConferenceInvitation[] = [];
  private active?: Owned;
  private stopped = false;
  private busy = false;
  private unconfirmedCallId?: string;
  private seen = new Set<string>();
  private loop?: Promise<void>;
  private state = "disabled";
  private readonly config?: ResolvedWeChatVoiceCallsConfig;
  private readonly logAudioTrace?: (line: string) => void;
  private callingStopped = false;
  private recovery?: ReturnType<typeof setTimeout>;
  private recoveryAttempts = 0;
  readonly account: ResolvedWeChatAccount;
  private cfg: unknown;
  private runtime: PluginRuntime;
  private dependencies: CallServiceDependencies;
  private readonly summaries?: CallSummaryStore;
  /** Aborts work that outlives a call, such as its summary, when the service stops. */
  private readonly lifetime = new AbortController();
  constructor(account: ResolvedWeChatAccount, cfg: unknown, runtime: PluginRuntime, dependencies: CallServiceDependencies = {}) {
    this.account = account;
    this.cfg = cfg;
    this.runtime = runtime;
    this.dependencies = dependencies;
    this.config = account.calls?.voice;
    this.summaries =
      dependencies.summaries ?? (dependencies.stateDir ? new CallSummaryStore(join(dependencies.stateDir, "agent-wechat", "call-summaries.json")) : undefined);
    if (process.env.WX_CALL_AUDIO_TRACE === "1") this.logAudioTrace = dependencies.logAudioTrace ?? ((line) => console.info(line));
    if (!this.config && account.calls?.video.enabled) this.state = "unavailable";
  }
  status(): {
    mode?: "bidi" | "agent";
    agentId?: string;
    inviterId?: string;
    toolPolicy?: CallToolPolicy;
    toolPolicyReason?: CallPolicyReason;
    state: string;
    owned: boolean;
    callId?: string;
    groupId?: string;
    participants?: CallView["participants"];
    conferenceInvitations?: CallConferenceInvitation[];
    invitationResults?: Extract<CallEvent, { type: "call.invitation_result" }>["results"];
  } {
    const active = this.active;
    const binding = active?.voice?.binding?.() ?? active?.binding;
    return {
      state: this.state,
      owned: active?.claimed === true,
      ...(this.config ? { mode: this.config.mode, agentId: this.config.agentId } : {}),
      ...(active?.claimed && active.callId ? { callId: active.callId } : {}),
      ...(Object.keys(this.config?.conferences.groups ?? {}).length
        ? { conferenceInvitations: this.invitations.filter((item) => !!this.groupPolicy(item.groupId)).map((item) => ({ ...item })) }
        : {}),
      ...(active?.groupId
        ? {
            groupId: active.groupId,
            inviterId: active.inviterId,
            toolPolicy: binding?.toolPolicy ?? active.policyAtAdmission,
            toolPolicyReason: binding?.policyReason ?? active.policyReason,
            participants: structuredClone(active.call?.participants ?? []),
            ...(active.invitationResults ? { invitationResults: structuredClone(active.invitationResults.results) } : {}),
          }
        : {}),
    };
  }
  /** Bind the host's trusted tool context to this exact active call. Ordinary
   * chat invocations keep their separate outbound requester policy. */
  bindOwnerConsultationTool(context: OpenClawPluginToolContext): (() => void) | undefined {
    if (!context.sessionKey || !/:wechat-(?:call|conference):/.test(context.sessionKey)) return;
    const active = this.active;
    return () => {
      const binding = active?.voice?.binding?.();
      if (
        !active ||
        !this.current(active) ||
        !active.claimed ||
        active.endStarted ||
        active.call?.state !== "connected" ||
        context.agentId !== this.config?.agentId ||
        context.requesterSenderId !== active.peer ||
        (context.agentAccountId !== undefined && context.agentAccountId !== this.account.accountId) ||
        binding?.owner !== true ||
        binding.sessionKey !== context.sessionKey
      )
        throw Error("Calling owner consultation is no longer current");
    };
  }
  async start(): Promise<void> {
    if (!this.config || !this.account.enabled || this.stopped || this.state !== "disabled") return;
    this.state = "starting";
    try {
      const prepared = await bounded(
        (this.dependencies.prepareVoice ?? prepareOpenClawCallVoice)(this.config, this.cfg, this.runtime, { signal: this.lifetime.signal }),
        10000,
      );
      if (this.stopped) return;
      this.prepared = prepared;
      this.client = await this.openClient();
      if (this.stopped) {
        this.client.close();
        return;
      }
      const hello = await this.client.connect();
      if (this.stopped) {
        this.client.close();
        return;
      }
      if ((!hello.capabilities.directAudio && !hello.capabilities.conferenceAudio) || hello.audioFormat.channels !== 1 || hello.audioFormat.frameMs !== 20)
        throw Error("Native voice unavailable");
      this.capabilities = hello.capabilities;
      this.format = hello.audioFormat;
      this.busy = hello.availability.busy;
      // Observing pending metadata grants no ACK permission. Only an allowed,
      // provider-ready exact offer registers incoming readiness below.
      this.state = this.busy ? "busy" : "available";
      this.loop = this.consume();
      this.info(`calling ready: state=${this.state}`);
      try {
        this.logAudioTrace?.(`[wechat-call-audio] plugin service-ready state=${this.state}`);
      } catch {
        /* Diagnostics cannot disable calling. */
      }
    } catch {
      this.state = this.stopped ? "stopped" : "unavailable";
      if (this.stopped) this.client?.close();
      else this.stopCalling("start-failed");
    }
  }
  private warn(line: string): void {
    try {
      this.dependencies.warn?.(`[wechat-call] ${line}`);
    } catch {
      /* Diagnostics cannot affect calling. */
    }
  }
  private info(line: string): void {
    try {
      this.dependencies.info?.(`[wechat-call] ${line}`);
    } catch {
      /* Diagnostics cannot affect calling. */
    }
  }
  private async openClient(): Promise<CallControlPort> {
    if (this.dependencies.createClient) return this.dependencies.createClient();
    if (this.dependencies.client) return this.dependencies.client;
    const native = this.account.native;
    if (!native) throw Error("Native calling configuration unavailable");
    const host = await (this.dependencies.host ?? ensureNativeHost)(native);
    return host.client.calls(native.accountId, this.dependencies.socketFactory ?? (await nativeCallSocketFactory()));
  }
  /** Closing the control socket ends event delivery; calling resumes on a new
   * connection once the daemon reports that no call is in progress. */
  private stopCalling(reason: string): void {
    this.callingStopped = true;
    this.warn(`calling stopped: state=${this.state} reason=${reason}; it resumes once the daemon reports no call in progress`);
    this.client?.close();
    this.scheduleRecovery();
  }
  private scheduleRecovery(): void {
    // A single injected client cannot reconnect (tests without createClient).
    // Only a prepared service can resume; a failed start is not a lost call.
    if (this.stopped || this.recovery || !this.prepared || (this.dependencies.client && !this.dependencies.createClient)) return;
    if (this.recoveryAttempts >= MAX_RECOVERY_ATTEMPTS) {
      this.warn(`calling still stopped after ${MAX_RECOVERY_ATTEMPTS} reconnect attempts; reload the agent-wechat channel or restart the gateway`);
      return;
    }
    const delay = Math.min(60_000, 5_000 * 2 ** this.recoveryAttempts);
    this.recovery = setTimeout(() => {
      this.recovery = undefined;
      void this.recover();
    }, delay);
    this.recovery.unref?.();
  }
  /** Resume only when the daemon, the source of truth, has no call in progress:
   * an uncertain outcome is settled there, never by redialing or guessing. */
  private async recover(): Promise<void> {
    if (this.stopped) return;
    if (this.active) {
      this.scheduleRecovery();
      return;
    }
    this.recoveryAttempts++;
    let client: CallControlPort | undefined;
    try {
      client = await this.openClient();
      const hello = await client.connect();
      if (this.stopped || this.active) {
        client.close();
        if (!this.stopped) this.scheduleRecovery();
        return;
      }
      if (
        (!hello.capabilities.directAudio && !hello.capabilities.conferenceAudio) ||
        hello.audioFormat.channels !== 1 ||
        hello.audioFormat.frameMs !== 20 ||
        hello.availability.busy ||
        hello.currentCall
      ) {
        client.close();
        this.scheduleRecovery();
        return;
      }
      this.client = client;
      this.format = hello.audioFormat;
      this.busy = false;
      this.capabilities = hello.capabilities;
      this.callingStopped = false;
      this.recoveryAttempts = 0;
      this.state = "available";
      this.loop = this.consume();
      this.warn("calling resumed: the daemon reports no call in progress");
    } catch {
      client?.close();
      this.scheduleRecovery();
    }
  }
  private current(owned: Owned): boolean {
    return !this.stopped && this.active === owned && !owned.retired && !owned.abort.signal.aborted;
  }
  private async consume(): Promise<void> {
    try {
      for await (const event of this.client!.events()) {
        if (this.stopped) break;
        if (event.type === "hello") {
          if (event.currentOffer) this.offer(event.currentOffer);
          else if (event.currentPendingOffer) this.pending(event.currentPendingOffer);
          this.invitations = event.conferenceInvitations;
          this.autoJoinConference();
        } else if (event.type === "call.pending") {
          const active = this.active;
          if (event.offer) this.pending(event.offer);
          // The daemon sends availability and any promoted offer before the
          // pending snapshot. An idle daemon with neither offer withdrew it.
          else if (!this.busy && active?.callId && !active.offered && !active.submitted) {
            this.state = "available";
            await this.retire(active);
          }
        } else if (event.type === "call.offered") this.offer(event.offer);
        else if (event.type === "call.state") {
          if (event.call.state === "ended" && this.unconfirmedCallId === event.call.callId && !this.active) {
            this.unconfirmedCallId = undefined;
            this.state = this.busy ? "busy" : "available";
          }
          const active = this.active;
          if (!active || (active.callId && active.callId !== event.call.callId)) continue;
          if (!active.callId && !event.call.ownedByThisClient) continue;
          if (
            event.call.kind !== (active.groupId ? "conference" : "direct") ||
            event.call.callType !== "voice" ||
            (active.groupId !== undefined && event.call.groupId !== active.groupId)
          ) {
            active.endCause ??= "failed";
            this.state = "needs_review";
            await this.retire(active);
            this.stopCalling("unsupported-call");
            continue;
          }
          if (!event.call.ownedByThisClient) {
            // An offered call may be won by another connection during preflight.
            if (active.callId === event.call.callId && event.call.state !== "offered") {
              if (event.call.state !== "ended") active.endCause = "uncertain";
              else active.endCause ??= "ended";
              await this.retire(active);
              this.state = event.call.state === "ended" ? "available" : "busy";
            }
            continue;
          }
          if (active.call && event.call.revision < active.call.revision) continue;
          active.callId = event.call.callId;
          active.call = event.call;
          active.context.applySnapshot(event.call);
          this.scheduleCallContext(active);
          if (active.groupId)
            this.info(
              `context trace=${active.key.slice(0, 8)} stage=observed source=snapshot revision=${event.call.revision} participants=${active.context.snapshot().participants.length}`,
            );
          if (event.call.state === "connected") {
            active.connectedAt ??= Date.now();
            active.timing.mark("call-connected");
          }
          if (["ending", "ended", "uncertain"].includes(event.call.state)) {
            active.output?.close();
            active.media?.stopAudio();
            this.stopVoice(active);
            if (event.call.state === "ending") {
              active.endStarted = true;
              this.armTerminalWait(active);
            } else {
              if (event.call.state === "uncertain") active.endCause = "uncertain";
              else active.endCause ??= "ended";
              this.state = event.call.state === "uncertain" ? "needs_review" : "available";
              this.unconfirmedCallId = event.call.state === "uncertain" ? event.call.callId : undefined;
              await this.retire(active);
            }
          } else if (event.call.state === "connected" && active.claimed) void this.attach(active);
        } else if (event.type === "conference.invitations") {
          this.invitations = event.invitations;
          this.autoJoinConference();
        } else if (event.type === "participant.updated") {
          const call = this.active?.call;
          if (call?.callId === event.callId && event.revision >= call.revision) {
            call.revision = event.revision;
            call.participants = [...(call.participants ?? []).filter((member) => member.participantId !== event.participant.participantId), event.participant];
            this.active!.context.applyParticipant(event.revision, event.participant);
            this.scheduleCallContext(this.active!);
            this.info(
              `context trace=${this.active!.key.slice(0, 8)} stage=observed source=participant revision=${event.revision} membership=${event.participant.membership} participants=${this.active!.context.snapshot().participants.length}`,
            );
          }
        } else if (event.type === "call.invitation_result") {
          if (this.active?.callId === event.callId) this.active.invitationResults = event;
        } else if (event.type === "calls.availability") {
          this.busy = event.availability.busy;
          if (this.active?.claimed && !event.availability.ownedByThisClient) {
            if (event.availability.busy) this.active.endCause = "uncertain";
            else this.active.endCause ??= "ended";
            await this.retire(this.active);
          }
          if (event.availability.busy && !this.active && this.state !== "needs_review") this.state = "busy";
          if (!event.availability.busy) {
            if (this.active?.claimed) {
              this.active.endCause ??= "ended";
              await this.retire(this.active);
            }
            if (this.state !== "needs_review") this.state = "available";
            this.autoJoinConference();
          }
        } else if (event.type === "call.error" && ["outcome_unknown", "forbidden", "closed"].includes(event.code)) {
          this.state = "needs_review";
          if (this.active) {
            if (event.code === "outcome_unknown") this.active.endCause = "uncertain";
            else this.active.endCause ??= "failed";
            await this.retire(this.active);
          }
          this.stopCalling(`call-error-${event.code}`);
          break;
        }
      }
      if (!this.stopped && !this.callingStopped) {
        // The daemon closed the control connection; no further offers arrive.
        this.state = "unavailable";
        if (this.active) {
          this.active.endCause = this.active.claimed ? "uncertain" : (this.active.endCause ?? "failed");
          await this.retire(this.active);
        }
        this.stopCalling("events-ended");
      }
    } catch (error) {
      if (!this.stopped) {
        this.state = "needs_review";
        if (this.active) {
          this.active.endCause = this.active.claimed ? "uncertain" : (this.active.endCause ?? "failed");
          await this.retire(this.active);
        }
        this.stopCalling(`events-failed${codeOf(error)}`);
      }
    }
  }
  private offer(offer: CallOffer): void {
    if (!this.allowedIncoming(offer)) return;
    const existing = this.active;
    if (existing?.callId === offer.callId && existing.peer === offer.callerId && !existing.claimed) {
      existing.offered = offer;
      existing.candidateRevision = offer.revision;
      if (existing.ready && existing.voice) void this.claim(existing, offer);
      return;
    }
    if (this.state === "needs_review" && !this.seen.has(offer.callId)) {
      this.seen.add(offer.callId);
      this.warn("incoming call ignored: calling stopped after an uncertain outcome (state=needs_review)");
    }
    if (existing || this.seen.has(offer.callId) || this.state === "needs_review") return;
    const active = this.incoming(offer);
    active.offered = offer;
    void this.prepareIncoming(active);
  }
  private allowedIncoming(offer: Pick<CallOffer, "kind" | "callType" | "callerId">): boolean {
    return (
      !!this.config &&
      this.config.inboundPolicy === "allowlist" &&
      (this.config.inboundAllowFrom.includes("*") || this.config.inboundAllowFrom.includes(offer.callerId)) &&
      offer.kind === "direct" &&
      offer.callType === "voice"
    );
  }
  private pending(offer: CallPendingOffer): void {
    if (!this.allowedIncoming(offer)) return;
    if (this.active?.callId === offer.callId && this.active.peer === offer.callerId && !this.active.submitted) {
      this.active.candidateRevision = offer.revision;
      return;
    }
    if (this.state === "needs_review" && !this.seen.has(offer.callId)) {
      this.seen.add(offer.callId);
      this.warn("incoming call ignored: calling stopped after an uncertain outcome (state=needs_review)");
    }
    if (this.active || this.seen.has(offer.callId) || this.state === "needs_review") return;
    void this.prepareIncoming(this.incoming(offer));
  }
  private incoming(offer: Pick<CallOffer, "callId" | "callerId" | "revision">): Owned {
    if (this.seen.size >= 128) this.seen.delete(this.seen.values().next().value!);
    this.seen.add(offer.callId);
    const active = this.reserve(offer.callerId, "incoming", offer.callId);
    const parent = this.config!.consultation.inboundSessionKey;
    if (parent) active.parentSession = { key: parent };
    active.candidateRevision = offer.revision;
    active.timer = setTimeout(() => {
      if (this.current(active) && !active.claimed) void this.fail(active, "unanswered-timeout");
    }, 20000);
    active.timer.unref?.();
    return active;
  }
  private async prepareIncoming(active: Owned): Promise<void> {
    const started = performance.now();
    let stage: "voice" | "ready" = "voice";
    try {
      await this.openVoice(active);
      if (!this.current(active)) return;
      stage = "ready";
      active.incomingReadinessAttempted = true;
      await this.client!.ready(randomUUID(), true, this.format!, { kind: "offer", callId: active.callId!, expectedRevision: active.candidateRevision! });
      if (!this.current(active)) return;
      active.ready = true;
      if (active.offered) void this.claim(active, active.offered, started);
    } catch (error) {
      await this.claimFailed(active, error, stage, started);
    }
  }
  private reserve(peer: string, direction: Owned["direction"], callId?: string, groupId?: string, inviterId?: string): Owned {
    const context = new CallContextTracker({
      direction,
      ...(groupId
        ? { conference: { groupId, name: groupId, ...(inviterId ? { inviter: { contactId: inviterId, name: inviterId } } : {}) } }
        : { remote: { contactId: peer, name: peer } }),
    });
    const key = randomUUID();
    const active: Owned = {
      key,
      peer,
      groupId,
      inviterId,
      context,
      nameRequests: new Set(),
      direction,
      transcript: new CallTranscript(),
      timing: new CallTimingTracker(key, groupId ? "conference" : "direct", direction, (line) => this.info(line)),
      callId,
      claimed: false,
      submitted: false,
      ready: false,
      incomingReadinessAttempted: false,
      claiming: false,
      abort: new AbortController(),
      retired: false,
      attaching: false,
      endStarted: false,
    };
    if (!groupId) active.policyAtAdmission = this.directPolicy(peer);
    this.setContextOwners(active);
    this.active = active;
    this.state = "preparing";
    return active;
  }
  private directPolicy(peer: string): CallToolPolicy {
    try {
      const cfg = (this.runtime.config?.current?.() ?? this.cfg) as OpenClawConfig;
      const account = resolveWeChatAccount(cfg as unknown as Record<string, unknown>, this.account.accountId),
        voice = account?.calls?.voice;
      if (
        !account?.enabled ||
        !voice ||
        voice.agentId !== this.config?.agentId ||
        !account.native ||
        !this.account.native ||
        nativeConfigurationKey(account.native) !== nativeConfigurationKey(this.account.native)
      )
        return "none";
      return directCallPolicy(voice, peer, cfg.commands?.ownerAllowFrom);
    } catch {
      return "none";
    }
  }
  private callContext(peer: string, policy?: CallToolPolicy): Promise<{ recentContext?: string; consultContext?: string }> {
    const native = this.account.native;
    return loadCallStartContext(this.config!, peer, {
      summaries: () => this.summaries?.recent(this.account.accountId, peer, policy) ?? Promise.resolve([]),
      messages: native
        ? (limit) => (this.dependencies.host ?? ensureNativeHost)(native).then((host) => host.client.messages(native.accountId, peer, { limit }))
        : undefined,
    });
  }
  /** Group members on the outbound allowlist, offered to an owner-level conference's voice model to invite. */
  private async conferenceInvitees(active: Owned): Promise<CallPerson[] | undefined> {
    const { groupId } = active;
    const native = this.account.native;
    const policy = groupId ? this.groupPolicy(groupId) : undefined;
    if (
      !groupId ||
      !native ||
      !policy ||
      !this.prepared?.callControl ||
      active.policyAtAdmission !== "owner" ||
      policy.voice.outboundPolicy !== "allowlist" ||
      !this.capabilities.conferenceInvite
    )
      return;
    const host = await (this.dependencies.host ?? ensureNativeHost)(native);
    // The members found before the time limit are offered; the lookups stop there.
    const limit = AbortSignal.any([active.abort.signal, AbortSignal.timeout(INVITEE_LOOKUP_MS)]);
    return resolveCallInvitees(host.client, native.accountId, groupId, policy.voice.outboundAllowTo, MAX_CALL_INVITEES, limit);
  }
  private async openVoice(active: Owned): Promise<void> {
    const runInBackgroundContext = this.dependencies.runInBackgroundContext;
    const metadata = async () => {
      const native = this.account.native;
      if (!native) return;
      const host = await (this.dependencies.host ?? ensureNativeHost)(native);
      const self = Promise.resolve()
        .then(() => host.client.account(native.accountId))
        .then((account) => {
          if (
            this.current(active) &&
            account.id === native.accountId &&
            typeof account.ownUsername === "string" &&
            account.ownUsername.trim() &&
            !/[\s\u0000-\u001f\u007f]/.test(account.ownUsername)
          ) {
            active.context.setSelf(account.ownUsername);
            this.scheduleCallContext(active);
          }
        })
        .catch(() => {});
      const identity = await resolveCallIdentity(
        host.client,
        native.accountId,
        active.peer,
        active.groupId,
        active.inviterId,
        AbortSignal.any([active.abort.signal, AbortSignal.timeout(RECENT_CONTEXT_WAIT_MS)]),
      );
      if (this.current(active)) {
        active.context.setIdentity(identity.name, identity.inviterName);
        this.scheduleCallContext(active);
      }
      await self;
    };
    let [{ recentContext, consultContext }, , invitees] = await Promise.all([
      bounded(this.callContext(active.peer, active.policyAtAdmission), RECENT_CONTEXT_WAIT_MS).catch(
        (): { recentContext?: string; consultContext?: string } => ({}),
      ),
      bounded(metadata(), RECENT_CONTEXT_WAIT_MS).catch(() => {}),
      bounded(this.conferenceInvitees(active), RECENT_CONTEXT_WAIT_MS).catch(() => undefined),
    ]);
    if (!this.current(active)) throw Error("Calling preflight superseded");
    active.timing.mark("context-preflight-done");
    {
      const current = active.groupId ? this.groupPolicy(active.groupId) : undefined;
      const fresh = active.groupId
        ? current
          ? conferenceCallPolicy(current.voice, current.group, { groupId: active.groupId, inviterId: active.inviterId }, current.ownerAllowFrom).toolPolicy
          : "none"
        : this.directPolicy(active.peer);
      const reduced = restrictCallPolicy(active.policyAtAdmission ?? "none", fresh);
      if (reduced !== active.policyAtAdmission) {
        recentContext = undefined;
        consultContext = undefined;
        invitees = undefined;
        active.policyReason = "permission_reduced";
      }
      active.policyAtAdmission = reduced;
    }
    const open = () =>
      this.prepared!.open(
        {
          audio: (audio, metadata) => {
            if (this.current(active)) active.output?.enqueue(audio, metadata);
          },
          clear: (reason) => {
            const safeReason = ["barge-in", "output-budget", "continuity-reset", "consultation", "authority"].includes(reason ?? "")
              ? (reason as CallAudioClearReason)
              : "provider";
            if (this.current(active)) void active.output?.clear(safeReason);
          },
          playbackState: () => (this.current(active) ? (active.output?.playbackState() ?? []) : []),
          failed: (reason) => {
            if (this.current(active)) void this.fail(active, reason ?? "provider");
          },
          // Closing can publish the last transcript; it counts until the summary starts.
          transcript: (role, text, final, snapshot) => {
            if (role === "user" && !active.timing.hasCallerTranscript() && text.trim()) active.timing.onCallerTranscript(final);
            if (!active.summarized) active.transcript.add(role, text, final, snapshot);
          },
          control: {
            // The goodbye plays out before the hang-up, as when the owner asks the agent to hang up.
            hangup: async (reason, cutShort) => {
              if (!this.current(active) || !active.claimed || active.endStarted) throw Error("No owned call can be ended");
              this.info(`control trace=${active.key.slice(0, 8)} action=hangup stage=voice-requested reason=${reason}`);
              await waitForSpeechPlayed(() => active.output?.playbackState() ?? [], AbortSignal.any([active.abort.signal, cutShort]));
              if (!this.current(active) || active.endStarted) return;
              if (cutShort.aborted) this.info(`control trace=${active.key.slice(0, 8)} action=hangup stage=goodbye-cut-short`);
              await this.end();
            },
            invite: async (contactIds, assertCurrent) => {
              await this.invite(contactIds, {
                assertCurrent: () => {
                  if (!this.current(active)) throw Error("Calling invitation superseded");
                  assertCurrent();
                },
              });
            },
          },
        },
        {
          senderId: active.peer,
          policyAtAdmission: active.policyAtAdmission,
          signal: active.abort.signal,
          callContext: active.context.snapshot(),
          parentSession: active.groupId
            ? this.groupPolicy(active.groupId)?.group.sessionKey
              ? { key: this.groupPolicy(active.groupId)!.group.sessionKey! }
              : undefined
            : active.parentSession,
          ...(active.groupId ? { conference: { groupId: active.groupId, inviterId: active.inviterId, policyAtAdmission: active.policyAtAdmission } } : {}),
          recentContext,
          consultContext,
          invitees,
          channelAccountId: this.account.accountId,
          nativeAccountId: this.account.native?.accountId,
          logAudioTrace: this.logAudioTrace,
          runInBackgroundContext,
          warnProviderDiagnostic: () => this.warn("voice provider reported a diagnostic; waiting for recovery or terminal closure"),
          logCallContext: (line) => this.info(`context trace=${active.key.slice(0, 8)} ${line}`),
          connectedPeer: () =>
            this.current(active) &&
            (!active.groupId || this.groupPolicy(active.groupId)) &&
            active.claimed &&
            active.call?.state === "connected" &&
            active.call.callId === active.callId &&
            active.output &&
            !active.endStarted
              ? active.peer
              : undefined,
        },
      );
    active.timing.mark("voice-requested");
    const opening = runInBackgroundContext ? runInBackgroundContext(open) : open();
    // If timeout wins, a late provider must still be closed rather than adopted.
    void opening.then(
      (voice) => {
        if (!this.current(active)) void Promise.resolve(voice.close()).catch(() => {});
      },
      () => {},
    );
    active.voice = await bounded(opening, 10000);
    if (!this.current(active)) throw Error("Calling preflight superseded");
    active.timing.mark("voice-ready");
  }
  private async claim(active: Owned, offer: CallOffer, started = performance.now()): Promise<void> {
    if (!this.current(active) || active.claiming || active.claimed || !active.ready || !active.voice) return;
    active.claiming = true;
    try {
      active.submitted = true;
      active.timing.mark("answer-sent");
      const result = await this.client!.answer(randomUUID(), offer.callId, offer.revision);
      if (!this.current(active)) return;
      if (result.callId !== offer.callId || !result.ownerToken) throw Error("Calling claim not admitted");
      active.claimed = true;
      this.armDuration(active);
      this.state = "busy";
      if (active.call?.state === "connected") void this.attach(active);
    } catch (error) {
      await this.claimFailed(active, error, "answer", started);
    }
  }
  private async claimFailed(active: Owned, error: unknown, stage: "voice" | "ready" | "answer", started: number): Promise<void> {
    if (this.current(active)) {
      const knownLoss =
        error instanceof NativeCallError && ["already_claimed", "offer_expired", "stale", "busy", "unsupported"].includes(error.code) && !error.outcomeUnknown;
      this.state = knownLoss ? (this.busy ? "busy" : "available") : active.submitted || active.incomingReadinessAttempted ? "needs_review" : "unavailable";
      // An unanswered call otherwise leaves no trace. Only fixed values reach
      // logs: provider errors can contain private details.
      try {
        this.warn(
          `incoming call not answered: stage=${stage} ms=${Math.round(performance.now() - started)}` +
            ` code=${error instanceof NativeCallError ? error.code : "none"} state=${this.state}`,
        );
      } catch {
        /* Diagnostics cannot affect calling. */
      }
      await this.retire(active);
      if (!knownLoss) this.stopCalling("preflight-failed");
    }
  }
  private groupPolicy(groupId: string) {
    try {
      if (groupId === "*" || !groupId.endsWith("@chatroom")) return;
      const cfg = this.runtime.config?.current?.() ?? this.cfg;
      const account = resolveWeChatAccount(cfg as Record<string, unknown>, this.account.accountId);
      const voice = account?.calls?.voice;
      if (
        !account?.enabled ||
        !voice ||
        voice.agentId !== this.config?.agentId ||
        !account.native ||
        !this.account.native ||
        nativeConfigurationKey(account.native) !== nativeConfigurationKey(this.account.native)
      )
        return;
      const group = resolveConferenceGroupConfig(voice, groupId);
      return group ? { voice, group, ownerAllowFrom: (cfg as OpenClawConfig).commands?.ownerAllowFrom } : undefined;
    } catch {
      return;
    }
  }
  private allowedAutoJoin(invitation: CallConferenceInvitation): boolean {
    const group = this.groupPolicy(invitation.groupId)?.group;
    return (
      !!group?.autoJoin &&
      (group.autoJoinAllowFrom === undefined || group.autoJoinAllowFrom.includes("*") || group.autoJoinAllowFrom.includes(invitation.callerId))
    );
  }
  private autoJoinConference(): void {
    if (
      this.stopped ||
      this.state !== "available" ||
      this.active ||
      this.busy ||
      !this.capabilities.conferenceJoin ||
      !this.capabilities.conferenceAudio ||
      !this.client?.joinConference
    )
      return;
    const invitation = this.invitations.find((item) => this.allowedAutoJoin(item) && !this.seen.has(`conference:${item.invitationId}:${item.revision}`));
    if (!invitation) return;
    if (this.seen.size >= 128) this.seen.delete(this.seen.values().next().value!);
    this.seen.add(`conference:${invitation.invitationId}:${invitation.revision}`);
    void this.conference(
      invitation.groupId,
      {
        assertCurrent: () => {
          const current = this.invitations.find((item) => item.invitationId === invitation.invitationId && item.revision === invitation.revision);
          if (!current || current.callerId !== invitation.callerId || !this.allowedAutoJoin(current)) throw Error("Conference auto-join permission changed");
        },
      },
      invitation,
    ).catch(() => this.warn("conference invitation was not joined; no automatic resubmission"));
  }
  async startConference(groupId: string, invitees: string[], access: CallAccess): Promise<{ callId: string }> {
    return this.conference(groupId, access, undefined, invitees);
  }
  async joinConference(groupId: string, access: CallAccess): Promise<{ callId: string }> {
    const matches = this.invitations.filter((item) => item.groupId === groupId);
    if (matches.length !== 1) throw Error("No unambiguous current conference invitation; join never creates a room");
    return this.conference(groupId, access, matches[0]);
  }
  private allowedInvitees(groupId: string, contacts: string[]): void {
    const policy = this.groupPolicy(groupId);
    if (
      !policy ||
      policy.voice.outboundPolicy !== "allowlist" ||
      !contacts.length ||
      contacts.length > 100 ||
      new Set(contacts).size !== contacts.length ||
      contacts.some((id) => !policy.voice.outboundAllowTo.includes(id) || id.endsWith("@chatroom"))
    )
      throw Error("Conference invitees not permitted");
  }
  private async conference(groupId: string, access: CallAccess, invitation?: CallConferenceInvitation, invitees?: string[]): Promise<{ callId: string }> {
    const assertAllowed = () => {
      access.signal?.throwIfAborted();
      access.assertCurrent();
      if (
        !this.groupPolicy(groupId) ||
        !this.capabilities.conferenceAudio ||
        (invitation ? !this.capabilities.conferenceJoin || !this.client?.joinConference : !this.capabilities.conferenceCreate || !this.client?.startConference)
      )
        throw Error("Conference operation unavailable or not permitted");
      if (
        invitation &&
        !this.invitations.some(
          (item) =>
            item.invitationId === invitation.invitationId &&
            item.revision === invitation.revision &&
            item.groupId === groupId &&
            item.callerId === invitation.callerId,
        )
      )
        throw Error("Conference invitation changed; no join submitted");
      if (!invitation) this.allowedInvitees(groupId, invitees ?? []);
    };
    assertAllowed();
    if (this.stopped || this.state !== "available" || this.active || this.busy || !this.prepared || !this.client)
      throw Error("Calling service is not available");
    const policy = this.groupPolicy(groupId)!;
    const permission = conferenceCallPolicy(policy.voice, policy.group, { groupId, inviterId: invitation?.callerId }, policy.ownerAllowFrom);
    const active = this.reserve(groupId, invitation ? "incoming" : "outgoing", undefined, groupId, invitation?.callerId);
    active.policyAtAdmission = permission.toolPolicy;
    active.policyReason = permission.reason;
    active.parentSession = access.parentSession;
    const aborted = () => {
      if (this.current(active) && !active.claimed) void this.fail(active, "conference-cancelled");
    };
    access.signal?.addEventListener("abort", aborted, { once: true });
    try {
      if (access.parentSession) {
        active.reportTarget = await captureCallReportTarget(this.currentConfig(), this.runtime, access.parentSession, (line) => this.warn(line), {
          signal: access.signal,
        });
        assertAllowed();
        if (!this.current(active)) throw Error("Calling preflight superseded");
      }
      await this.openVoice(active);
      assertAllowed();
      if (!this.current(active)) throw Error("Calling preflight superseded");
      await this.client.ready(randomUUID(), true, this.format!, { kind: "outgoing" });
      assertAllowed();
      if (!this.current(active)) throw Error("Calling preflight superseded");
      active.submitted = true;
      active.timing.mark(invitation ? "join-sent" : "start-sent");
      const result = invitation
        ? await this.client.joinConference!(randomUUID(), invitation.invitationId, invitation.revision)
        : await this.client.startConference!(randomUUID(), groupId, [...invitees!]);
      if (!this.current(active) || !result.callId || !result.ownerToken) throw Error("Conference outcome not admitted");
      active.callId = result.callId;
      active.claimed = true;
      this.state = "busy";
      this.armDuration(active);
      if (active.call?.state === "connected") void this.attach(active);
      return { callId: result.callId };
    } catch (error) {
      const unknown = active.submitted && (!(error instanceof NativeCallError) || error.outcomeUnknown);
      if (this.current(active)) {
        this.state = unknown ? "needs_review" : "available";
        await this.retire(active);
        if (unknown) this.stopCalling("conference-outcome-unknown");
      }
      throw Error(unknown ? "Conference outcome needs review; no automatic retry" : "Conference was not admitted");
    } finally {
      access.signal?.removeEventListener("abort", aborted);
    }
  }
  async invite(contacts: string[], access: CallAccess): Promise<{ requestId: string; status: "accepted" }> {
    access.signal?.throwIfAborted();
    access.assertCurrent();
    const active = this.active;
    if (
      !active?.claimed ||
      !active.groupId ||
      !active.callId ||
      active.call?.state !== "connected" ||
      !this.client?.invite ||
      !this.capabilities.conferenceInvite
    )
      throw Error("No owned conference can invite contacts");
    this.allowedInvitees(active.groupId, contacts);
    const requestId = randomUUID();
    access.signal?.throwIfAborted();
    access.assertCurrent();
    this.allowedInvitees(active.groupId, contacts);
    await this.client.invite(requestId, active.callId, [...contacts]);
    return { requestId, status: "accepted" };
  }
  async dial(peer: string, access: CallAccess): Promise<{ callId: string }> {
    access.signal?.throwIfAborted();
    access.assertCurrent();
    if (!this.config || this.config.outboundPolicy !== "allowlist" || !this.config.outboundAllowTo.includes(peer) || peer.endsWith("@chatroom"))
      throw Error("Calling destination not permitted");
    if (!this.capabilities.directAudio) throw Error("Direct voice unavailable");
    if (this.stopped || this.state !== "available" || this.active || this.busy || !this.prepared || !this.client)
      throw Error("Calling service is not available");
    const active = this.reserve(peer, "outgoing");
    active.parentSession = access.parentSession;
    const aborted = () => {
      if (this.current(active) && !active.claimed) void this.fail(active, "dial-cancelled");
    };
    access.signal?.addEventListener("abort", aborted, { once: true });
    try {
      if (access.parentSession) {
        active.reportTarget = await captureCallReportTarget(this.currentConfig(), this.runtime, access.parentSession, (line) => this.warn(line), {
          signal: access.signal,
        });
        access.signal?.throwIfAborted();
        access.assertCurrent();
        if (!this.current(active)) throw Error("Calling preflight superseded");
      }
      await this.openVoice(active);
      access.signal?.throwIfAborted();
      access.assertCurrent();
      if (!this.current(active)) throw Error("Calling preflight superseded");
      await this.client.ready(randomUUID(), true, this.format!, { kind: "outgoing" });
      access.signal?.throwIfAborted();
      access.assertCurrent();
      if (!this.current(active)) throw Error("Calling preflight superseded");
      active.submitted = true;
      active.timing.mark("dial-sent");
      const result = await this.client.dial(randomUUID(), peer);
      if (!this.current(active) || !result.callId || !result.ownerToken) throw Error("Calling dial outcome not admitted");
      active.callId = result.callId;
      active.claimed = true;
      this.state = "busy";
      this.armDuration(active);
      if (active.call?.state === "connected") void this.attach(active);
      return { callId: result.callId };
    } catch (error) {
      const unknown = active.submitted && (!(error instanceof NativeCallError) || error.outcomeUnknown);
      if (this.current(active)) {
        this.state = unknown ? "needs_review" : active.submitted ? "available" : "unavailable";
        await this.retire(active);
        if (unknown || !active.submitted) this.stopCalling("dial-failed");
      }
      throw Error(unknown ? "Call outcome needs review; no automatic redial" : "Call was not admitted");
    } finally {
      access.signal?.removeEventListener("abort", aborted);
    }
  }
  private armDuration(active: Owned): void {
    clearTimeout(active.timer);
    active.timer = setTimeout(() => {
      if (!this.current(active)) return;
      active.endCause ??= "duration_limit";
      this.warn(`ending call: it reached the ${this.config!.maxDurationSeconds}-second limit (maxDurationSeconds)`);
      void this.end().catch(() => {});
    }, this.config!.maxDurationSeconds * 1000);
    active.timer.unref?.();
  }
  private async attach(active: Owned): Promise<void> {
    if (!this.current(active) || !active.claimed || active.attaching || active.media || !active.callId || active.endStarted) return;
    active.attaching = true;
    try {
      const trace = this.logAudioTrace
        ? new CallAudioTrace(this.logAudioTrace, {
            daemonHz: this.format!.sampleRate,
            realtimeHz: this.prepared!.sampleRate,
          })
        : undefined;
      active.trace = trace;
      const media = await this.client!.attachMedia(active.callId, trace?.observePcm);
      if (this.stopped || this.active !== active || active.retired) {
        media.close();
        return;
      }
      active.media = media;
      if (active.endStarted) {
        media.stopAudio();
        this.armTerminalWait(active);
        return;
      }
      if (!this.current(active)) {
        media.close();
        return;
      }
      const tracks = media.tracks();
      if (
        (!active.groupId && tracks.receiveTracks.length !== 1) ||
        JSON.stringify(tracks.sendTrack.format) !== JSON.stringify(this.format) ||
        tracks.receiveTracks.some((track) => JSON.stringify(track.format) !== JSON.stringify(this.format))
      )
        throw Error("Calling PCM changed");
      active.output = new CallPcmOutput(
        media,
        this.format!,
        this.prepared!,
        () => this.client!.clearAudio(randomUUID(), active.callId!),
        (error) => {
          void (async () => {
            if (error instanceof NativeCallError && ["media_not_ready", "media_closed"].includes(error.code) && this.current(active) && !active.endStarted) {
              await waitUnref(MEDIA_CLOSE_GRACE_MS);
            }
            if (this.current(active) && !active.endStarted) await this.fail(active, "output");
          })();
        },
        trace,
        {
          continuous: this.prepared!.continuous,
          onResponseOverflow: () => {
            if (this.current(active) && !active.endStarted) active.voice?.interruptOutput();
          },
          diagnostic: (line) => this.info(`audio trace=${active.key.slice(0, 8)} ${line}`),
          onReplyAudioSent: (samples, bytes, frameBytes) => active.timing.onReplyAudioSent(samples, bytes, frameBytes),
        },
      );
      active.timing.mark("media-attached");
      active.output.start();
      active.contextReady = true;
      this.scheduleCallContext(active);
      const resampler = this.prepared!.resampler(this.format!.sampleRate, this.prepared!.sampleRate);
      const mixer = active.groupId ? new CallPcmMixer(this.format!) : undefined;
      const forward = (pcm: Buffer, timestampMs: number, consumedAt: number) => {
        const audio = resampler.process(pcm);
        const forwardAt = trace ? performance.now() : 0;
        trace?.measure("inputResampleMs", forwardAt - consumedAt);
        if (audio.length > this.prepared!.sampleRate * 2 || !Number.isFinite(timestampMs) || timestampMs > Number.MAX_SAFE_INTEGER)
          throw Error("Calling input budget exceeded");
        if (!this.current(active) || active.endStarted) return;
        active.voice!.setMediaTimestamp(timestampMs);
        if (!this.current(active) || active.endStarted) return;
        active.voice!.sendAudio(audio);
        active.timing.onAudioForwarded(audio.length);
        trace?.add("realtimeInputChunks");
        trace?.add("realtimeInputSamples", audio.length / 2);
        trace?.gap("realtimeInputGapMs", forwardAt);
        trace?.measure("realtimeForwardMs", performance.now() - forwardAt);
      };
      if (mixer) {
        mixer.synchronize(tracks, active.call?.participants);
        active.inputTimer = setInterval(() => {
          if (!this.current(active) || active.endStarted) return;
          try {
            if (!this.groupPolicy(active.groupId!)) throw Error("Conference permission revoked");
            mixer.synchronize(media.tracks(), active.call?.participants);
            const rendered = mixer.render(performance.now());
            if (rendered) forward(rendered.pcm, (rendered.sampleOffset * 1000) / this.format!.sampleRate, trace ? performance.now() : 0);
          } catch {
            void this.fail(active, "conference-input");
          }
        }, 20);
        active.inputTimer.unref();
      }
      void (async () => {
        let receivedMs = 0;
        try {
          for await (const frame of media.frames()) {
            if (!this.current(active) || active.endStarted) break;
            active.timing.onCallerAudio(frame.payload);
            const consumedAt = trace ? performance.now() : 0;
            const samples = frame.payload.byteLength / (this.format!.channels * 2);
            trace?.add("inputConsumedChunks");
            trace?.add("inputConsumedSamples", samples);
            trace?.gap("inputConsumeGapMs", consumedAt);
            if (frame.receivedAtMs !== undefined) trace?.measure("sdkRxWaitMs", consumedAt - frame.receivedAtMs);
            if (mixer) {
              mixer.synchronize(media.tracks(), active.call?.participants);
              mixer.push(frame, performance.now());
              continue;
            }
            const timestampMs = frame.sampleOffset === undefined ? receivedMs : (frame.sampleOffset * 1000) / this.format!.sampleRate;
            receivedMs = timestampMs + (samples * 1000) / this.format!.sampleRate;
            forward(Buffer.from(frame.payload), timestampMs, consumedAt);
          }
        } catch (error) {
          // Daemon terminal transitions close the media socket alongside broadcasting
          // terminal call.state on control; yield briefly so an already in-flight
          // control close retires the call before escalating to an active failure.
          if (error instanceof NativeCallError && error.code === "media_closed" && this.current(active) && !active.endStarted) {
            active.output?.close();
            await waitUnref(MEDIA_CLOSE_GRACE_MS);
          }
          if (this.current(active) && !active.endStarted) await this.fail(active, `media-input${codeOf(error)}`);
        }
      })();
    } catch {
      if (this.current(active)) await this.fail(active, "media-attach");
    } finally {
      active.attaching = false;
    }
  }
  private setContextOwners(active: Owned): void {
    try {
      const cfg = (this.runtime.config?.current?.() ?? this.cfg) as OpenClawConfig;
      const entries = cfg.commands?.ownerAllowFrom;
      active.context.setConfiguredOwners(
        Array.isArray(entries)
          ? entries.flatMap((entry) => {
              if (typeof entry !== "string" || !entry.startsWith("agent-wechat:")) return [];
              const contactId = entry.slice("agent-wechat:".length);
              return isExactCallOwner(contactId, entries) ? [contactId] : [];
            })
          : [],
      );
    } catch {
      active.context.setConfiguredOwners([]);
    }
  }
  /** Directory lookups and coalesced model messages never block control/media.
   * The first connected snapshot is the baseline, not a set of late joins. */
  private scheduleCallContext(active: Owned): void {
    if (!this.current(active) || active.endStarted || active.call?.state !== "connected") return;
    this.setContextOwners(active);
    const native = this.account.native;
    if (active.groupId && native)
      for (const person of active.context.snapshot().participants) {
        if (active.nameRequests.has(person.contactId)) continue;
        active.nameRequests.add(person.contactId);
        const lookup = active.nameRequests.size,
          started = performance.now();
        void bounded(
          (this.dependencies.host ?? ensureNativeHost)(native).then((host) =>
            resolveCallParticipant(
              host.client,
              native.accountId,
              active.groupId!,
              person.contactId,
              AbortSignal.any([active.abort.signal, AbortSignal.timeout(RECENT_CONTEXT_WAIT_MS)]),
            ),
          ),
          RECENT_CONTEXT_WAIT_MS,
        )
          .then((person) => {
            if (!this.current(active)) return;
            active.context.name(person.contactId, person.name);
            this.info(
              `context trace=${active.key.slice(0, 8)} stage=lookup lookup=${lookup} named=${person.name !== person.contactId} ms=${Math.round(performance.now() - started)}`,
            );
            this.scheduleCallContext(active);
          })
          .catch(() => {
            if (this.current(active))
              this.info(
                `context trace=${active.key.slice(0, 8)} stage=lookup lookup=${lookup} status=unavailable ms=${Math.round(performance.now() - started)}`,
              );
          });
      }
    if (!active.contextReady || active.contextTimer) return;
    active.contextTimer = setTimeout(() => {
      active.contextTimer = undefined;
      if (!this.current(active) || active.endStarted || !active.output || !active.voice || active.call?.state !== "connected") return;
      const update = active.context.peekChange();
      if (update)
        try {
          if (active.voice.updateCallContext(update.snapshot, update.change) === false) this.scheduleCallContext(active);
          else active.context.markSent(update.snapshot);
        } catch {
          this.warn("call context update unavailable; audio continues");
          this.scheduleCallContext(active);
        }
    }, 250);
    active.contextTimer.unref?.();
  }
  async end(): Promise<void> {
    const active = this.active;
    if (!active?.claimed || !active.callId || !active.call || !this.client || active.endStarted) throw Error("No owned call can be ended");
    if (!["dialing", "ringing", "connecting", "connected"].includes(active.call.state)) throw Error("Call cannot be ended in this state");
    this.info(`control trace=${active.key.slice(0, 8)} action=hangup stage=requested kind=${active.groupId ? "conference" : "direct"}`);
    active.endCause ??= active.connectedAt === undefined ? "cancelled" : "ended";
    active.endStarted = true;
    active.output?.close();
    active.media?.stopAudio();
    this.stopVoice(active);
    this.armTerminalWait(active);
    // Closing media revokes the daemon owner. Acceptance and Ending can precede
    // the upstream terminal reply, so retain its connection until terminal state.
    try {
      await this.client.end(
        ["dialing", "ringing"].includes(active.call.state) ? "call.cancel" : "call.hangup",
        randomUUID(),
        active.callId,
        active.call.revision,
      );
      this.info(`control trace=${active.key.slice(0, 8)} action=hangup stage=submitted`);
      // Acceptance is not a terminal result. Keep the owner until server state arrives.
    } catch (error) {
      if (this.stopped || this.active !== active || active.retired) return;
      if (error instanceof NativeCallError && !error.outcomeUnknown && ["stale", "not_owner"].includes(error.code)) {
        await waitUnref(MEDIA_CLOSE_GRACE_MS);
        if (this.stopped || this.active !== active || active.retired) return;
      }
      this.state = "needs_review";
      active.endCause = "uncertain";
      this.stopCalling(`end-outcome-unknown${codeOf(error)}`);
      await this.retire(active);
      throw Error("Call end outcome needs review");
    }
  }
  private async fail(active: Owned, cause: string): Promise<void> {
    if (active.endStarted && !this.stopped && this.active === active && !active.retired) {
      active.output?.close();
      active.media?.stopAudio();
      this.stopVoice(active);
      this.armTerminalWait(active);
      return;
    }
    if (!this.current(active)) return;
    active.endCause ??= "failed";
    this.warn(`ending call after a failure: cause=${cause} answered=${active.claimed}`);
    active.output?.close();
    if (active.claimed && active.call && !active.endStarted) {
      const ending = this.end();
      try {
        await bounded(ending, 2000);
        return;
      } catch (error) {
        // A WeChat hangup can take several seconds. While it is in flight, its
        // result, the terminal call state or the terminal wait settles the
        // call; closing control now would stop calling for no reason.
        if (error instanceof Error && error.message === "Calling operation timed out" && active.endStarted) {
          void ending.catch(() => {});
          return;
        }
        if (!this.current(active)) return;
      }
    }
    this.state = active.submitted || active.incomingReadinessAttempted ? "needs_review" : "unavailable";
    await this.retire(active);
    this.stopCalling(`failed-${cause}`);
  }
  private stopVoice(active: Owned): void {
    clearTimeout(active.contextTimer);
    active.contextTimer = undefined;
    active.contextReady = false;
    clearInterval(active.inputTimer);
    active.inputTimer = undefined;
    active.trace?.close();
    active.abort.abort();
    const voice = active.voice;
    if (!voice) return;
    active.binding = voice.binding?.() ?? active.binding;
    active.voice = undefined;
    active.voiceClosing = bounded(
      Promise.resolve().then(() => voice.close()),
      1000,
    ).then(
      () => {},
      () => {},
    );
  }
  private armTerminalWait(active: Owned): void {
    clearTimeout(active.timer);
    if (active.endTimer) return;
    active.endTimer = setTimeout(() => {
      if (this.stopped || this.active !== active || active.retired) return;
      active.endCause = "uncertain";
      this.state = "needs_review";
      this.stopCalling("no-terminal-state");
      void this.retire(active);
    }, TERMINAL_WAIT_MS);
    active.endTimer.unref?.();
  }
  private async retire(active: Owned): Promise<void> {
    if (active.retired) return;
    active.retired = true;
    active.endedAt ??= Date.now();
    active.timing.end(active.endCause ?? (this.state === "needs_review" ? "uncertain" : active.claimed ? "ended" : "not-answered"));
    clearTimeout(active.timer);
    clearTimeout(active.endTimer);
    active.output?.close();
    active.media?.close();
    this.stopVoice(active);
    if (this.active === active) this.active = undefined;
    await active.voiceClosing;
    this.completeCallLater(active);
  }
  private currentConfig(): OpenClawConfig {
    try {
      return (this.runtime.config?.current?.() as OpenClawConfig | undefined) ?? (this.cfg as OpenClawConfig);
    } catch {
      return this.cfg as OpenClawConfig;
    }
  }
  /** After an admitted call ends, in the background: summarize an answered call
   * when enabled, save the summary for future calls, and report the outcome to
   * the session that started it via wechat_call. */
  private completeCallLater(active: Owned): void {
    if (this.stopped || active.summarized || !active.claimed) return;
    const shouldSummarize =
      active.binding?.summaryAllowed !== false &&
      active.connectedAt !== undefined &&
      !!active.binding &&
      active.transcript.entries.length > 0 &&
      !!this.prepared;
    const shouldReport = !!active.reportTarget;
    if (!shouldSummarize && !shouldReport) return;
    active.summarized = true;
    const run = () =>
      runCallCompletion({
        getConfig: () => this.currentConfig(),
        runtime: this.runtime,
        accountId: this.account.accountId,
        nativeAccountId: this.account.native?.accountId,
        prepared: this.prepared,
        summaries: this.summaries,
        signal: this.lifetime.signal,
        shouldSummarize,
        call: {
          key: active.key,
          callId: active.callId,
          peer: active.peer,
          groupId: active.groupId,
          inviterId: active.inviterId,
          policyAtAdmission: active.policyAtAdmission,
          direction: active.direction,
          connectedAt: active.connectedAt,
          endedAt: active.endedAt ?? Date.now(),
          endCause: active.endCause ?? "ended",
          binding: active.binding,
          transcriptEntries: active.transcript.entries,
          reportTarget: active.reportTarget,
        },
        info: (line) => this.info(line),
        warn: (line) => this.warn(line),
      });
    const runner = this.dependencies.runInBackgroundContext;
    void Promise.resolve()
      .then(() => (runner ? runner(run) : run()))
      .catch((error) => {
        if (!this.lifetime.signal.aborted) this.warn(`call completion failed${codeOf(error)}`);
      });
  }
  async stop(): Promise<void> {
    if (this.stopped) return;
    this.stopped = true;
    this.lifetime.abort();
    clearTimeout(this.recovery);
    this.recovery = undefined;
    if (this.active?.claimed && !this.active.endStarted) {
      try {
        await bounded(this.end(), 2000);
      } catch {}
    }
    this.client?.close();
    if (this.active) await this.retire(this.active);
    this.state = "stopped";
    if (this.loop) {
      try {
        await bounded(this.loop, 1000);
      } catch {}
    }
  }
}
