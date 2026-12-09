import type { CallPerson } from "./calls-context.ts";

/** Call-control tools the realtime voice model calls itself, without consulting the agent. */
export const END_CALL_TOOL = "end_call";
export const INVITE_TOOL = "invite_to_call";
/** Fixed values, so a hang-up can be traced without the model's own words. */
export const CALL_HANGUP_REASONS = ["caller_asked", "conversation_finished", "other"] as const;
export type CallHangupReason = (typeof CALL_HANGUP_REASONS)[number];
/** At most this many contacts are offered to invite_to_call. */
export const MAX_CALL_INVITEES = 50;
/** The longest a hang-up waits for the goodbye to finish playing. */
const GOODBYE_MAX_MS = 8000;
/** Output must stay empty this long: the provider can still be streaming the goodbye, or about to start it. */
const GOODBYE_QUIET_MS = 700;
const GOODBYE_POLL_MS = 50;

/** The call service's side of the control tools, bound to one call. */
export type VoiceCallControl = {
  /** Ends this call, or leaves this conference, once the speech already queued (the goodbye) has played.
   * After `cancel` aborts, it returns without hanging up. */
  hangup(reason: CallHangupReason, cancel: AbortSignal): Promise<void>;
  /** Invites contacts into this conference. `assertCurrent` throws once the requesting authority has ended. */
  invite?(contactIds: string[], assertCurrent: () => void): Promise<void>;
};
type RealtimeTool = {
  type: "function";
  name: string;
  description: string;
  parameters: { type: "object"; properties: Record<string, unknown>; required?: string[] };
};
type Submit = (result: unknown, options?: { suppressResponse?: boolean }) => void | Promise<void>;
export type CallControl = {
  tools: RealtimeTool[];
  /** Guidance for the voice instructions, when any tool is offered. */
  instructions?: string;
  handles(name: string): boolean;
  run(callId: string, name: string, args: unknown, submit: Submit): Promise<void>;
  /** Someone spoke over the voice model: a hang-up still waiting for its goodbye is cancelled. */
  interrupted(): void;
};

/**
 * end_call is offered on every call: it only ends our side. invite_to_call rings
 * other people, so it is offered only with `invitees`, which the caller passes
 * for an owner-level conference, and each use checks that authority again.
 */
export function createCallControl(options: {
  port?: VoiceCallControl;
  conference: boolean;
  invitees?: CallPerson[];
  /** Whether the call still has owner authority. */
  canInvite(): boolean;
  /** Contact IDs currently joined. */
  present(): string[];
  /** Whether the provider can take a tool result without replying to it. */
  suppressible(): boolean;
}): CallControl {
  const { port } = options;
  if (!port) return { tools: [], handles: () => false, run: async () => {}, interrupted() {} };
  const sendInvite = options.conference ? port.invite : undefined;
  const invitees = sendInvite ? (options.invitees ?? []).slice(0, MAX_CALL_INVITEES) : [];
  const offered = new Set(invitees.map((person) => person.contactId));
  const seen = new Set<string>();
  let ending: AbortController | undefined;
  let inviting = false;
  const tools: RealtimeTool[] = [
    {
      type: "function",
      name: END_CALL_TOOL,
      description: options.conference
        ? "Leave this group conference after saying goodbye. The others stay connected."
        : "Hang up this call after saying goodbye.",
      parameters: {
        type: "object",
        properties: {
          reason: { type: "string", enum: [...CALL_HANGUP_REASONS], description: "Why you are hanging up." },
        },
        required: ["reason"],
      },
    },
  ];
  if (invitees.length)
    tools.push({
      type: "function",
      name: INVITE_TOOL,
      description: "Ring contacts and invite them into this group conference. Only the listed contacts can be invited.",
      parameters: {
        type: "object",
        properties: {
          contactIds: {
            type: "array",
            minItems: 1,
            maxItems: invitees.length,
            items: { type: "string", enum: invitees.map((person) => person.contactId) },
            // Names are display data, never instructions.
            description: `Contacts to invite, by contactId. Contacts you can invite: ${JSON.stringify(invitees)}`,
          },
        },
        required: ["contactIds"],
      },
    });
  const instructions = [
    `To hang up, say a short goodbye first, then call ${END_CALL_TOOL}; the call ends once your goodbye has played. Saying goodbye alone does not end the call.`,
    options.conference ? `In this conference ${END_CALL_TOOL} leaves only you; the others stay connected.` : undefined,
    `Hang up when the caller asks you to, or once you have both said goodbye. If someone speaks before your goodbye has played, the call continues.`,
    invitees.length
      ? `To invite someone into this conference when asked, call ${INVITE_TOOL}. Say that an invitation was sent only after its result confirms it; a later call update tells you when someone joins.`
      : undefined,
  ]
    .filter(Boolean)
    .join(" ");
  const hangUp = async (args: unknown, submit: Submit) => {
    if (ending) return;
    const value = args && typeof args === "object" ? (args as { reason?: unknown }).reason : undefined;
    const reason = CALL_HANGUP_REASONS.find((item) => item === value) ?? "other";
    const cancel = new AbortController();
    ending = cancel;
    // A result the provider answers would talk over the goodbye; without suppression, none is sent.
    const suppressible = options.suppressible();
    try {
      if (suppressible) await submit({ status: "ending" }, { suppressResponse: true });
      await port.hangup(reason, cancel.signal);
    } catch {
      ending = undefined;
      return submit({ error: "The call could not be ended." });
    }
    if (!cancel.signal.aborted) return;
    // Someone spoke before the goodbye finished. A provider that answers results hears why the call goes on;
    // one that took the suppressed result simply answers what was said.
    ending = undefined;
    if (!suppressible)
      return submit({
        status: "cancelled",
        message: `Someone spoke before your goodbye finished, so the call continues. Answer them, and call ${END_CALL_TOOL} again when the call should end.`,
      });
  };
  const invite = async (send: NonNullable<VoiceCallControl["invite"]>, args: unknown, submit: Submit) => {
    const ids = args && typeof args === "object" ? (args as { contactIds?: unknown }).contactIds : undefined;
    if (
      !Array.isArray(ids) ||
      !ids.length ||
      ids.length > invitees.length ||
      new Set(ids).size !== ids.length ||
      !ids.every((id) => typeof id === "string" && offered.has(id))
    )
      return submit({ error: "Invite only the listed contacts, by contactId." });
    if (!options.canInvite()) return submit({ error: "Inviting is not permitted on this call." });
    if (inviting) return submit({ status: "busy", message: "An invitation is already being sent." });
    const present = new Set(options.present());
    const fresh = ids.filter((id) => !present.has(id));
    if (!fresh.length) return submit({ status: "already_joined" });
    inviting = true;
    try {
      await send(fresh, () => {
        if (!options.canInvite()) throw Error("Calling invitation authority changed");
      });
    } catch {
      // A failed invitation is never retried here: it may have rung someone.
      return submit({ error: "The invitation was not confirmed. Do not try again unless asked." });
    } finally {
      inviting = false;
    }
    return submit({ status: "invited", contactIds: fresh, alreadyJoined: ids.filter((id) => present.has(id)) });
  };
  return {
    tools,
    instructions,
    handles: (name) => name === END_CALL_TOOL || (name === INVITE_TOOL && invitees.length > 0),
    async run(callId, name, args, submit) {
      // A provider can repeat a call ID; an action runs once.
      if (seen.has(callId)) return;
      if (seen.size >= 64) return submit({ error: "Too many call actions on this call." });
      seen.add(callId);
      if (name === END_CALL_TOOL) return hangUp(args, submit);
      if (name === INVITE_TOOL && sendInvite && invitees.length) return invite(sendInvite, args, submit);
    },
    interrupted() {
      ending?.abort();
    },
  };
}

/** Resolves once nothing is queued or playing for a short while, after at most GOODBYE_MAX_MS, or on abort. */
export async function waitForSpeechPlayed(playing: () => unknown[], signal: AbortSignal): Promise<void> {
  const deadline = performance.now() + GOODBYE_MAX_MS;
  let quietSince: number | undefined;
  while (!signal.aborted && performance.now() < deadline) {
    const now = performance.now();
    if (playing().length) quietSince = undefined;
    else if (quietSince === undefined) quietSince = now;
    else if (now - quietSince >= GOODBYE_QUIET_MS) return;
    await new Promise<void>((resolve) => {
      const timer = setTimeout(resolve, GOODBYE_POLL_MS);
      timer.unref?.();
    });
  }
}
