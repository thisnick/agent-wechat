import { isClawBotChat, type CallTrack } from "@agent-wechat/shared";
import type { CallCapabilities, CallView } from "./call-controller.ts";
import type { CallAudioLevels } from "./media-backend.ts";

export const EMPTY_CAPABILITIES: CallCapabilities = {
  directAudio: false,
  directVideo: false,
  conferenceCreate: false,
  conferenceJoin: false,
  conferenceInvite: false,
  conferenceVideo: false,
};

export function normalizeCapabilities(raw: Record<string, boolean> | undefined): CallCapabilities {
  return {
    directAudio: raw?.directAudio === true,
    directVideo: raw?.directVideo === true,
    conferenceCreate: raw?.conferenceCreate === true,
    conferenceJoin: raw?.conferenceJoin === true,
    conferenceInvite: raw?.conferenceInvite === true,
    conferenceVideo: raw?.conferenceVideo === true,
  };
}

export function hasAnyCallCapability(caps: CallCapabilities): boolean {
  return caps.directAudio || caps.directVideo || caps.conferenceCreate || caps.conferenceJoin || caps.conferenceInvite || caps.conferenceVideo;
}

export function offerKey(offer: { callId: string; revision: number } | null | undefined): string | null {
  return offer ? `${offer.callId}:${offer.revision}` : null;
}

export function isTerminalCallState(state: CallView["state"] | undefined): boolean {
  return state === "ended" || state === "uncertain";
}

/** Outgoing calls remain in admission Phase::Dialing across dialing/ringing/connecting (including conferences) and accept only `call.cancel`. */
export function isCancellableCall(call: Pick<CallView, "direction" | "state">): boolean {
  return call.direction === "outgoing" && (call.state === "dialing" || call.state === "ringing" || call.state === "connecting");
}

export function formatCallDuration(seconds: number): string {
  const safe = Math.max(0, Math.floor(seconds));
  const hrs = Math.floor(safe / 3600);
  const mins = Math.floor((safe % 3600) / 60);
  const secs = safe % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return hrs > 0 ? `${pad(hrs)}:${pad(mins)}:${pad(secs)}` : `${pad(mins)}:${pad(secs)}`;
}

export function canCallThread(
  threadId: string | null,
  ownUsername: string | null | undefined,
  capabilities: CallCapabilities,
): { voice: boolean; video: boolean; isGroup: boolean } {
  if (!threadId || isClawBotChat(threadId) || threadId === "filehelper" || (ownUsername && threadId === ownUsername)) {
    return { voice: false, video: false, isGroup: false };
  }
  const isGroup = threadId.endsWith("@chatroom");
  if (isGroup) {
    return {
      voice: capabilities.conferenceCreate,
      video: capabilities.conferenceCreate && capabilities.conferenceVideo,
      isGroup: true,
    };
  }
  return {
    voice: capabilities.directAudio,
    video: capabilities.directVideo,
    isGroup: false,
  };
}

export function isSelfParticipant(participant: { contactId?: string | null }, ownUsername: string | null | undefined): boolean {
  return Boolean(ownUsername && participant.contactId === ownUsername);
}

const LEVEL_CHANGE_EPSILON = 0.01;

export function levelsMeaningfullyChanged(prev: CallAudioLevels, next: CallAudioLevels): boolean {
  if (Math.abs(prev.micLevel - next.micLevel) >= LEVEL_CHANGE_EPSILON || Math.abs(prev.speakerLevel - next.speakerLevel) >= LEVEL_CHANGE_EPSILON) {
    return true;
  }
  const prevKeys = Object.keys(prev.trackLevels);
  const nextKeys = Object.keys(next.trackLevels);
  if (prevKeys.length !== nextKeys.length) {
    return true;
  }
  for (const key of nextKeys) {
    const id = Number(key);
    if (!(key in prev.trackLevels)) return true;
    if (Math.abs((prev.trackLevels[id] ?? 0) - (next.trackLevels[id] ?? 0)) >= LEVEL_CHANGE_EPSILON) {
      return true;
    }
  }
  return false;
}

export function mergeTrackList(existing: CallTrack[], incoming: CallTrack[]): CallTrack[] {
  const byId = new Map<number, CallTrack>();
  for (const track of existing) byId.set(track.id, track);
  for (const track of incoming) {
    const prior = byId.get(track.id);
    if (!prior || track.generation >= prior.generation) {
      byId.set(track.id, track);
    }
  }
  return [...byId.values()];
}
