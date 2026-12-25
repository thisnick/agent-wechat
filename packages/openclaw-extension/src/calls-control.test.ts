import test from "node:test";
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import type { OpenClawPluginApi, PluginRuntime } from "openclaw/plugin-sdk/core";
import { END_CALL_TOOL, INVITE_TOOL, createCallControl, waitForSpeechPlayed, type CallHangupReason, type VoiceCallControl } from "./calls-control.ts";
import { resolveCallInvitees } from "./calls-context.ts";
import { prepareOpenClawCallVoice, type VoiceCallbacks } from "./calls-voice.ts";
import { resolveWeChatCallsConfig } from "./calls-config.ts";
import { installCallConsultAuthority } from "./calls-consult-authority.ts";

const groupId = "synthetic-group@chatroom";
const pcm = { encoding: "pcm16", sampleRateHz: 24000, channels: 1 };
const invitees = [
  { contactId: "contact-x", name: "Room X" },
  { contactId: "contact-y", name: "Room Y" },
];
type Result = { result: unknown; options?: { suppressResponse?: boolean } };
function recorder() {
  const results: Result[] = [];
  return { results, submit: (result: unknown, options?: { suppressResponse?: boolean }) => void results.push({ result, options }) };
}
function port() {
  const state = { hangups: [] as CallHangupReason[], invites: [] as string[][], hangupError: false, inviteError: false, holdGoodbye: false, cutShort: 0 };
  const value: Required<VoiceCallControl> = {
    async hangup(reason, cutShort) {
      state.hangups.push(reason);
      if (state.hangupError) throw Error("synthetic");
      // Stands in for a goodbye that plays until someone speaks over it.
      if (state.holdGoodbye) await new Promise((resolve) => cutShort.addEventListener("abort", resolve, { once: true }));
      if (cutShort.aborted) state.cutShort++;
    },
    async invite(contactIds, assertCurrent) {
      assertCurrent();
      state.invites.push(contactIds);
      if (state.inviteError) throw Error("synthetic");
    },
  };
  return { state, value };
}

test("a direct call offers only end_call, and the goodbye is never answered by a tool result", async () => {
  assert.deepEqual(createCallControl({ conference: false, canInvite: () => true, present: () => [], suppressible: () => true }).tools, []);
  const { state, value } = port();
  // An invite port and names do not make a direct call invite anyone.
  const control = createCallControl({ port: value, conference: false, invitees, canInvite: () => true, present: () => [], suppressible: () => false });
  assert.deepEqual(
    control.tools.map((tool) => tool.name),
    [END_CALL_TOOL],
  );
  assert.equal(control.handles(INVITE_TOOL), false);
  assert.match(control.instructions ?? "", /goodbye first/);
  assert.doesNotMatch(control.instructions ?? "", /invite/);
  const { results, submit } = recorder();
  await control.run("end", END_CALL_TOOL, { reason: "caller_asked" }, submit);
  await control.run("end", END_CALL_TOOL, { reason: "caller_asked" }, submit);
  await control.run("again", END_CALL_TOOL, { reason: "other" }, submit);
  assert.deepEqual(state.hangups, ["caller_asked"], "one hang-up per call");
  assert.deepEqual(results, [], "a provider that answers every result gets none, so nothing talks over the goodbye");
});

test("end_call suppresses its result where the provider allows it, maps unknown reasons and reports a failed hang-up", async () => {
  const { state, value } = port();
  const control = createCallControl({ port: value, conference: true, canInvite: () => true, present: () => [], suppressible: () => true });
  assert.match(control.tools[0].description, /others stay connected/);
  assert.match(control.instructions ?? "", /leaves only you/);
  state.hangupError = true;
  const { results, submit } = recorder();
  await control.run("first", END_CALL_TOOL, { reason: "free text from the model" }, submit);
  assert.deepEqual(state.hangups, ["other"]);
  assert.deepEqual(results, [
    { result: { status: "ending" }, options: { suppressResponse: true } },
    { result: { error: "The call could not be ended." }, options: undefined },
  ]);
  state.hangupError = false;
  await control.run("second", END_CALL_TOOL, { reason: "conversation_finished" }, submit);
  assert.deepEqual(state.hangups, ["other", "conversation_finished"], "a failed hang-up can be asked for again");
});

// A regression that stops passing the cut-short signal would otherwise wait forever.
test("speech over the goodbye hangs up at once: a hang-up is final", { timeout: 5000 }, async () => {
  const { state, value } = port();
  state.holdGoodbye = true;
  const control = createCallControl({ port: value, conference: false, canInvite: () => true, present: () => [], suppressible: () => false });
  const { results, submit } = recorder();
  control.interrupted(); // No hang-up is waiting yet.
  assert.equal(state.cutShort, 0);
  const first = control.run("first", END_CALL_TOOL, { reason: "conversation_finished" }, submit);
  await delay(0);
  control.interrupted();
  await first;
  assert.equal(state.cutShort, 1, "the speech ends the wait for the goodbye");
  assert.deepEqual(results, [], "nothing tells the model the call goes on");
  assert.match(control.instructions ?? "", /the call ends, even if someone speaks over your goodbye/);
  await control.run("second", END_CALL_TOOL, { reason: "caller_asked" }, submit);
  assert.deepEqual(state.hangups, ["conversation_finished"], "the call is already ending");
});

test("a failed acknowledgement does not leave the call unable to hang up", async () => {
  const { state, value } = port();
  const control = createCallControl({ port: value, conference: false, canInvite: () => true, present: () => [], suppressible: () => true });
  let failAcknowledgement = true;
  const errors: unknown[] = [];
  const submit = (result: unknown) => {
    if (failAcknowledgement && JSON.stringify(result).includes("ending")) throw Error("synthetic send failure");
    errors.push(result);
  };
  await control.run("first", END_CALL_TOOL, { reason: "caller_asked" }, submit);
  assert.deepEqual(errors, [{ error: "The call could not be ended." }]);
  failAcknowledgement = false;
  await control.run("second", END_CALL_TOOL, { reason: "caller_asked" }, submit);
  assert.deepEqual(state.hangups, ["caller_asked"]);
});

test("invite_to_call offers only the listed contacts, rechecks owner authority and skips people already joined", async () => {
  const { state, value } = port();
  let owner = true;
  let present: string[] = ["contact-y"];
  const control = createCallControl({ port: value, conference: true, invitees, canInvite: () => owner, present: () => present, suppressible: () => false });
  const tool = control.tools.find((item) => item.name === INVITE_TOOL);
  assert.ok(tool);
  const contactIds = tool.parameters.properties.contactIds as { items: { enum: string[] }; description: string };
  assert.deepEqual(contactIds.items.enum, ["contact-x", "contact-y"]);
  assert.match(contactIds.description, /Room X/);
  assert.match(control.instructions ?? "", /invite_to_call/);
  const { results, submit } = recorder();
  for (const [callId, args] of [
    ["unlisted", { contactIds: ["contact-z"] }],
    ["duplicate", { contactIds: ["contact-x", "contact-x"] }],
    ["empty", { contactIds: [] }],
    ["missing", {}],
  ] as const)
    await control.run(callId, INVITE_TOOL, args, submit);
  assert.equal(state.invites.length, 0);
  await control.run("joined", INVITE_TOOL, { contactIds: ["contact-y"] }, submit);
  await control.run("invite", INVITE_TOOL, { contactIds: ["contact-x", "contact-y"] }, submit);
  assert.deepEqual(state.invites, [["contact-x"]]);
  assert.deepEqual(results.slice(-2), [
    { result: { status: "already_joined" }, options: undefined },
    { result: { status: "invited", contactIds: ["contact-x"], alreadyJoined: ["contact-y"] }, options: undefined },
  ]);
  owner = false;
  present = [];
  await control.run("revoked", INVITE_TOOL, { contactIds: ["contact-x"] }, submit);
  assert.equal(state.invites.length, 1, "a call that lost owner authority invites nobody");
  assert.deepEqual(results.at(-1)?.result, { error: "Inviting is not permitted on this call." });
  owner = true;
  state.inviteError = true;
  await control.run("failed", INVITE_TOOL, { contactIds: ["contact-y"] }, submit);
  assert.match(JSON.stringify(results.at(-1)?.result), /not confirmed/);
  // Without invitees the tool is neither offered nor run.
  const plain = createCallControl({ port: value, conference: true, invitees: [], canInvite: () => true, present: () => [], suppressible: () => false });
  assert.equal(plain.handles(INVITE_TOOL), false);
  assert.equal(plain.tools.length, 1);
});

test("a hang-up waits until queued speech has played, and stops waiting when the call ends", async () => {
  let polls = 0;
  await waitForSpeechPlayed(() => (++polls <= 3 ? ["goodbye"] : []), new AbortController().signal);
  assert.ok(polls > 3, "it keeps polling while the goodbye is queued");
  const aborted = new AbortController();
  aborted.abort();
  let abortedPolls = 0;
  await waitForSpeechPlayed(() => {
    abortedPolls++;
    return ["goodbye"];
  }, aborted.signal);
  assert.equal(abortedPolls, 0);
});

test("invitees are the group's members among the listed contacts, without rooms or wildcards", async () => {
  const client = {
    groupMember: async (_account: string, _group: string, contactId: string) =>
      contactId.startsWith("outsider") ? { member: null } : { member: { username: contactId, roomDisplayName: `Room\u0000 ${contactId}` } },
  } as unknown as Parameters<typeof resolveCallInvitees>[0];
  const people = await resolveCallInvitees(client, "a", groupId, ["contact-x", "outsider", "*", "other@chatroom", "contact-x", "contact-y"], 50);
  assert.deepEqual(people, [
    { contactId: "contact-x", name: "Room contact-x" },
    { contactId: "contact-y", name: "Room contact-y" },
  ]);
  assert.equal((await resolveCallInvitees(client, "a", groupId, ["contact-x", "contact-y"], 1)).length, 1);
  // The limit counts members, so members listed after many non-members are still offered.
  // Lookups stop when the time limit aborts; the members found so far are kept.
  const stop = new AbortController();
  let lookups = 0;
  const slow = {
    groupMember: async (_account: string, _group: string, contactId: string) => {
      if (++lookups === 8) stop.abort();
      return { member: { username: contactId, displayName: contactId } };
    },
  } as unknown as Parameters<typeof resolveCallInvitees>[0];
  const many = Array.from({ length: 40 }, (_, index) => `member-${index}`);
  assert.equal((await resolveCallInvitees(slow, "a", groupId, many, 50, stop.signal)).length, 8);
  assert.equal(lookups, 8, "no lookups start after the limit");
  const outsiders = Array.from({ length: 60 }, (_, index) => `outsider-${index}`);
  const late = await resolveCallInvitees(client, "a", groupId, [...outsiders, "contact-late"], 50);
  assert.deepEqual(
    late.map((person) => person.contactId),
    ["contact-late"],
  );
});

test("a Google Live owner conference hangs up and invites through its own tools until owner authority is revoked", { timeout: 20000 }, async () => {
  const path: string = "openclaw/plugin-sdk/realtime-voice";
  const sdk = await import(path);
  const voice = {
    enabled: true,
    agentId: "main",
    toolPolicy: "owner" as const,
    allowConsultSessionPersistence: true,
    realtime: { provider: "google", providers: { google: { apiKey: "synthetic-google-key" } } },
    conferences: { groups: { [groupId]: { autoJoin: true, toolPolicy: "owner" as "owner" | "safe-read-only" } } },
  };
  const cfg = {
    commands: { ownerAllowFrom: [`agent-wechat:${groupId}`] },
    channels: {
      "agent-wechat": {
        enabled: true,
        native: { mode: "external", accountId: "a", endpoint: "http://127.0.0.1:6174", token: "synthetic-token-".repeat(4), consumerStateDir: "/synthetic" },
        calls: { voice },
      },
    },
  };
  const runtime = {
    config: { current: () => cfg },
    channel: { reply: { finalizeInboundContext: (ctx: unknown) => ctx, dispatchReplyWithBufferedBlockDispatcher: async () => {} } },
    agent: { session: { resolveStorePath: () => "/synthetic/store", getSessionEntryAsync: async () => undefined } },
  } as unknown as PluginRuntime;
  installCallConsultAuthority({ runtime, registerTrustedToolPolicy() {} } as unknown as OpenClawPluginApi);
  type Bridge = {
    tools: { name: string }[];
    instructions: string;
    onReady(): void;
    onToolCall(event: { name: string; callId: string; args: unknown }): Promise<void>;
    audioSink: { clearAudio(reason?: string): void };
  };
  let latest: Bridge | undefined;
  const bridge = () => {
    assert.ok(latest);
    return latest;
  };
  const results: unknown[] = [];
  const config = resolveWeChatCallsConfig({ voice })?.voice;
  assert.ok(config);
  const prepared = await prepareOpenClawCallVoice(config, cfg, runtime, {
    voiceSdk: {
      ...sdk,
      resolveConfiguredRealtimeVoiceProviderAsync: async () => ({
        provider: { id: "google", createBridge() {} },
        providerConfig: {},
        capabilities: { inputAudioFormats: [pcm], outputAudioFormats: [pcm], supportsBargeIn: true, handlesInputAudioBargeIn: true, supportsToolCalls: true },
      }),
      createRealtimeVoiceBridgeSession: (params: Bridge) => {
        latest = params;
        return {
          // Like OpenClaw's Google bridge: every tool result gets a spoken reply.
          bridge: { isConnected: () => true, outputAudioMode: "response", supportsToolResultSuppression: false },
          connect: async () => params.onReady(),
          sendAudio() {},
          setMediaTimestamp() {},
          handleBargeIn() {},
          close() {},
          sendUserMessage() {},
          submitToolResult: (_id: string, result: unknown) => {
            results.push(result);
          },
        };
      },
    },
    audioSdk: { createStreamingPcmResampler: () => ({ process: (chunk: Buffer) => chunk, flush: () => Buffer.alloc(0) }) },
  });
  const { state, value } = port();
  const callbacks: VoiceCallbacks = { audio() {}, clear() {}, failed: () => assert.fail("Unexpected provider failure"), control: value };
  const open = (control = callbacks) =>
    prepared.open(control, {
      senderId: groupId,
      conference: { groupId },
      channelAccountId: "default",
      nativeAccountId: "a",
      signal: new AbortController().signal,
      connectedPeer: () => groupId,
      invitees,
      callContext: { revision: 1, direction: "incoming", participants: [{ contactId: "contact-y", name: "Room Y" }] },
    });
  const names = () => bridge().tools.map((tool) => tool.name);
  let session = await open({ audio() {}, clear() {}, failed() {} });
  assert.deepEqual(names(), [sdk.REALTIME_VOICE_AGENT_CONSULT_TOOL_NAME], "without the service's control port no control tool is offered");
  await session.close();
  session = await open();
  assert.equal(session.binding?.().owner, true);
  assert.deepEqual(names(), [sdk.REALTIME_VOICE_AGENT_CONSULT_TOOL_NAME, END_CALL_TOOL, INVITE_TOOL]);
  assert.match(bridge().instructions, /call end_call/);
  assert.doesNotMatch(bridge().instructions, /including hanging up, use the OpenClaw agent consultation/);
  await bridge().onToolCall({ name: INVITE_TOOL, callId: "invite", args: { contactIds: ["contact-x", "contact-y"] } });
  assert.deepEqual(state.invites, [["contact-x"]], "people already joined are not rung again");
  assert.deepEqual(results.at(-1), { status: "invited", contactIds: ["contact-x"], alreadyJoined: ["contact-y"] });
  voice.conferences.groups[groupId].toolPolicy = "safe-read-only";
  await bridge().onToolCall({ name: INVITE_TOOL, callId: "revoked", args: { contactIds: ["contact-x"] } });
  assert.equal(state.invites.length, 1);
  assert.equal(session.binding?.().owner, false);
  // Hanging up only ends our side, so it stays available after the owner grant is gone.
  // Someone speaking over the goodbye (Google's interruption) ends the call at once.
  state.holdGoodbye = true;
  const before = results.length;
  const interrupted = bridge().onToolCall({ name: END_CALL_TOOL, callId: "interrupted", args: { reason: "conversation_finished" } });
  await delay(0);
  bridge().audioSink.clearAudio("barge-in");
  await interrupted;
  assert.equal(state.cutShort, 1);
  await bridge().onToolCall({ name: END_CALL_TOOL, callId: "again", args: { reason: "caller_asked" } });
  assert.deepEqual(state.hangups, ["conversation_finished"], "one hang-up per call");
  assert.equal(results.length, before, "no result is sent for the hang-up: Google would answer it over the goodbye");
  await session.close();
  // A read-only conference gets end_call but never invite_to_call, even with invitees.
  session = await open();
  assert.deepEqual(names(), [sdk.REALTIME_VOICE_AGENT_CONSULT_TOOL_NAME, END_CALL_TOOL]);
  await bridge().onToolCall({ name: INVITE_TOOL, callId: "not-offered", args: { contactIds: ["contact-x"] } });
  await delay(0);
  assert.equal(state.invites.length, 1);
  assert.deepEqual(results.at(-1), { error: "Tool is not permitted for this call" });
  await session.close();
});
