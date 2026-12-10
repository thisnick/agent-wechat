import type { CallParticipant, CallParticipantStatusKind } from "@agent-wechat/shared";
import type { CallView } from "./call-controller.ts";
import type { CallSoundController, CallSoundCue } from "./ringtone.ts";

const TERMINAL_NON_JOINED_STATUSES: ReadonlySet<CallParticipantStatusKind> = new Set(["left", "cancelled", "busy", "rejected", "no_response"]);

const WAITING_STATUSES: ReadonlySet<CallParticipantStatusKind> = new Set(["invited", "acknowledged"]);

export function isParticipantJoined(participant: Pick<CallParticipant, "membership" | "status">): boolean {
  return participant.membership === "joined" || participant.status?.kind === "joined";
}

export function isParticipantTerminalNonJoined(participant: Pick<CallParticipant, "membership" | "status">): boolean {
  if (isParticipantJoined(participant)) return false;
  if (participant.membership === "left") return true;
  return participant.status ? TERMINAL_NON_JOINED_STATUSES.has(participant.status.kind) : false;
}

export function isParticipantWaiting(participant: Pick<CallParticipant, "membership" | "status">): boolean {
  if (isParticipantJoined(participant) || isParticipantTerminalNonJoined(participant)) return false;
  if (participant.status) {
    return WAITING_STATUSES.has(participant.status.kind);
  }
  return participant.membership === "invited";
}

function isSelfContact(participant: Pick<CallParticipant, "contactId">, ownUsername: string | null | undefined): boolean {
  return Boolean(ownUsername && participant.contactId === ownUsername);
}

/**
 * Inspects a conference roster to determine whether any remote party has joined,
 * whether every remote invitee has reached a terminal non-joined state, or whether
 * at least one remote invitee is confirmed to be actively waiting/ringing.
 */
export function inspectConferenceRoster(
  participants: ReadonlyArray<CallParticipant> | undefined,
  ownUsername: string | null | undefined,
): {
  hasRemoteJoined: boolean;
  allRemotesTerminal: boolean;
  hasWaitingRemote: boolean;
} {
  if (!participants || participants.length === 0) {
    return { hasRemoteJoined: false, allRemotesTerminal: false, hasWaitingRemote: false };
  }
  if (ownUsername) {
    const remotes = participants.filter((p) => !isSelfContact(p, ownUsername));
    if (remotes.length === 0) {
      return { hasRemoteJoined: false, allRemotesTerminal: false, hasWaitingRemote: false };
    }
    return {
      hasRemoteJoined: remotes.some(isParticipantJoined),
      allRemotesTerminal: remotes.every(isParticipantTerminalNonJoined),
      hasWaitingRemote: remotes.some(isParticipantWaiting),
    };
  }
  // Fallback when ownUsername is not yet populated: creator counts as 1 joined member.
  const joinedCount = participants.filter(isParticipantJoined).length;
  const nonJoined = participants.filter((p) => !isParticipantJoined(p));
  return {
    hasRemoteJoined: joinedCount >= 2,
    allRemotesTerminal: nonJoined.length > 0 && nonJoined.every(isParticipantTerminalNonJoined),
    hasWaitingRemote: nonJoined.some(isParticipantWaiting),
  };
}

export type CallSoundPolicyInput = {
  started: boolean;
  disposed: boolean;
  outgoingDialPending: "direct" | "conference" | null;
  cancellingCallId: string | null;
  joinedConferenceCallIds: ReadonlySet<string>;
  conferenceConnectedCallIds: ReadonlySet<string>;
  startedConferenceCallIds: ReadonlySet<string>;
  currentOfferKey: string | null;
  dismissedOfferKey: string | null;
  hostSuppressesIncoming: boolean;
  currentCall: CallView | null;
  ownUsername: string | null | undefined;
  ringtoneMuted: boolean;
  speakerMuted: boolean;
};

export type ResolvedCallSound = {
  cue: CallSoundCue;
  muted: boolean;
};

function shouldPlayOutgoingDialing(input: CallSoundPolicyInput): boolean {
  if (input.outgoingDialPending !== null && !input.currentCall) {
    return true;
  }
  const call = input.currentCall;
  if (!call?.ownedByThisClient || call.direction !== "outgoing") {
    return false;
  }
  if (input.cancellingCallId === call.callId) {
    return false;
  }
  const preConnected = call.state === "dialing" || call.state === "ringing" || call.state === "connecting";
  if (!preConnected) {
    return false;
  }
  if (call.kind === "direct") {
    return true;
  }
  // Conference call: never play for joined conferences or once any remote has connected.
  if (input.joinedConferenceCallIds.has(call.callId) || input.conferenceConnectedCallIds.has(call.callId)) {
    return false;
  }
  const roster = inspectConferenceRoster(call.participants, input.ownUsername);
  if (roster.hasRemoteJoined || roster.allRemotesTerminal) {
    return false;
  }
  if (input.startedConferenceCallIds.has(call.callId) || input.outgoingDialPending === "conference") {
    return true;
  }
  // Reconnected into an existing conference without local startConference() context:
  // only play when the roster confirms at least one remote invitee is actively waiting.
  return roster.hasWaitingRemote;
}

/**
 * Pure single-cue resolver guaranteeing incoming ringtone and outgoing dialing tone
 * are always mutually exclusive and respect their separate mute controls.
 */
export function resolveCallSoundCue(input: CallSoundPolicyInput): ResolvedCallSound {
  if (!input.started || input.disposed) {
    return { cue: "none", muted: false };
  }
  const shouldPlayIncoming =
    Boolean(input.currentOfferKey) &&
    !input.hostSuppressesIncoming &&
    input.currentOfferKey !== input.dismissedOfferKey &&
    !input.currentCall?.ownedByThisClient &&
    input.outgoingDialPending === null;
  if (shouldPlayIncoming) {
    return { cue: "incoming", muted: input.ringtoneMuted };
  }
  if (shouldPlayOutgoingDialing(input)) {
    return { cue: "dialing", muted: input.speakerMuted };
  }
  return { cue: "none", muted: false };
}

/** Applies a resolved cue to either a full `CallSoundPlayer` or a legacy incoming-only test spy. */
export function applySoundCue(player: CallSoundController, cue: CallSoundCue, muted: boolean): void {
  if (typeof player.setCue === "function") {
    player.setCue(cue, muted);
    return;
  }
  if (cue === "incoming") {
    player.setMuted(muted);
    player.start();
  } else {
    player.stop();
  }
}

/**
 * Tracks session-scoped call-sound flags (in-flight dial/join RPCs, immediate cancel
 * silence, and conference originator vs joiner history) outside `CallController`.
 */
export class CallSoundSessionTracker {
  outgoingDialPending: "direct" | "conference" | null = null;
  pendingCallId: string | null = null;
  joiningConference = false;
  cancellingCallId: string | null = null;
  readonly joinedConferenceCallIds = new Set<string>();
  readonly conferenceConnectedCallIds = new Set<string>();
  readonly startedConferenceCallIds = new Set<string>();

  hasPendingDial(): boolean {
    return this.outgoingDialPending !== null;
  }

  shouldIgnoreStaleTerminal(callId: string): boolean {
    return this.outgoingDialPending !== null && (this.pendingCallId === null || this.pendingCallId !== callId);
  }

  beginDial(kind: "direct" | "conference"): void {
    this.outgoingDialPending = kind;
    this.pendingCallId = null;
    this.joiningConference = false;
    this.cancellingCallId = null;
  }

  onDialDirectResolved(callId: string): void {
    if (this.outgoingDialPending === "direct") {
      this.pendingCallId = callId;
    }
  }

  onStartConferenceResolved(callId: string): void {
    this.startedConferenceCallIds.add(callId);
    if (this.outgoingDialPending === "conference") {
      this.pendingCallId = callId;
    }
  }

  beginJoinConference(): void {
    this.outgoingDialPending = null;
    this.pendingCallId = null;
    this.joiningConference = true;
    this.cancellingCallId = null;
  }

  onJoinConferenceResolved(callId: string): void {
    this.joinedConferenceCallIds.add(callId);
    this.joiningConference = false;
  }

  onCancelRequested(callId: string): void {
    this.outgoingDialPending = null;
    this.pendingCallId = null;
    this.cancellingCallId = callId;
  }

  onActionFailure(): void {
    this.outgoingDialPending = null;
    this.pendingCallId = null;
    this.joiningConference = false;
  }

  onCallState(call: CallView, ownUsername: string | null | undefined, terminal: boolean): void {
    if (!call.ownedByThisClient) {
      if (terminal) this.pruneCall(call.callId);
      return;
    }
    if (terminal && this.shouldIgnoreStaleTerminal(call.callId)) {
      this.pruneCall(call.callId);
      return;
    }
    if (this.outgoingDialPending === "conference" && call.kind === "conference") {
      this.startedConferenceCallIds.add(call.callId);
    }
    if (this.joiningConference && call.kind === "conference") {
      this.joinedConferenceCallIds.add(call.callId);
      this.joiningConference = false;
    }
    this.outgoingDialPending = null;
    this.pendingCallId = null;
    if (terminal) {
      this.pruneCall(call.callId);
      return;
    }
    if (this.cancellingCallId && this.cancellingCallId !== call.callId) {
      this.cancellingCallId = null;
    }
    this.observeConferenceProgress(call, ownUsername);
  }

  onHello(call: CallView | null, ownUsername: string | null | undefined): void {
    const keepId = call?.callId ?? null;
    this.pruneExcept(keepId);
    if (!call) {
      this.outgoingDialPending = null;
      this.pendingCallId = null;
      this.joiningConference = false;
      this.cancellingCallId = null;
      return;
    }
    this.outgoingDialPending = null;
    this.pendingCallId = null;
    this.observeConferenceProgress(call, ownUsername);
  }

  onParticipantsUpdated(call: CallView, ownUsername: string | null | undefined): void {
    this.observeConferenceProgress(call, ownUsername);
  }

  onAvailabilityCleared(actionPending: boolean): void {
    if (!actionPending) {
      this.outgoingDialPending = null;
      this.pendingCallId = null;
      this.joiningConference = false;
      this.joinedConferenceCallIds.clear();
      this.conferenceConnectedCallIds.clear();
      this.startedConferenceCallIds.clear();
    }
    this.cancellingCallId = null;
  }

  onDisconnected(): void {
    this.outgoingDialPending = null;
    this.pendingCallId = null;
    this.joiningConference = false;
    this.cancellingCallId = null;
  }

  resetAll(): void {
    this.outgoingDialPending = null;
    this.pendingCallId = null;
    this.joiningConference = false;
    this.cancellingCallId = null;
    this.joinedConferenceCallIds.clear();
    this.conferenceConnectedCallIds.clear();
    this.startedConferenceCallIds.clear();
  }

  private observeConferenceProgress(call: CallView, ownUsername: string | null | undefined): void {
    if (call.kind !== "conference") return;
    if (call.state === "connected" || inspectConferenceRoster(call.participants, ownUsername).hasRemoteJoined) {
      this.conferenceConnectedCallIds.add(call.callId);
    }
  }

  private pruneCall(callId: string): void {
    if (this.cancellingCallId === callId) this.cancellingCallId = null;
    this.joinedConferenceCallIds.delete(callId);
    this.conferenceConnectedCallIds.delete(callId);
    this.startedConferenceCallIds.delete(callId);
  }

  private pruneExcept(keepCallId: string | null): void {
    for (const set of [this.joinedConferenceCallIds, this.conferenceConnectedCallIds, this.startedConferenceCallIds]) {
      for (const id of set) {
        if (id !== keepCallId) set.delete(id);
      }
    }
  }
}
