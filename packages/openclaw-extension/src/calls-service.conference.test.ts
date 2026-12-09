import test from "node:test";
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import type { OpenClawPluginApi, OpenClawPluginToolContext, PluginRuntime } from "openclaw/plugin-sdk/core";
import type { CallView, CallConferenceInvitation } from "@agent-wechat/shared";
import { resolveWeChatAccount } from "./types.ts";
import { NativeCallService } from "./calls-service.ts";
import { registerNativeCallTool } from "./calls-tool.ts";
import { format, offer, accepted, view, configuration, Media, Control, voiceFactory, until, cachedHost, fixture } from "./calls-service.test-helpers.ts";
const conferenceGroup = "synthetic-group@chatroom";
const conferenceInvitation: CallConferenceInvitation = {
  invitationId: "synthetic-invitation",
  revision: 1,
  groupId: conferenceGroup,
  callerId: "another-member",
};
class ConferenceControl extends Control {
  joins = 0;
  creates = 0;
  invited: string[][] = [];
  joinedRevision?: number;
  constructor() {
    super();
    this.conferenceCapabilities = true;
  }
  conferenceView(callId = "conference"): CallView {
    return {
      ...view(callId),
      kind: "conference",
      groupId: conferenceGroup,
      participants: [
        { participantId: "a", contactId: "contact-a", membership: "joined", microphoneEnabled: true },
        { participantId: "b", contactId: "contact-b", membership: "joined", microphoneEnabled: true },
      ],
    };
  }
  async joinConference(_requestId: string, invitationId: string, revision: number) {
    assert.equal(invitationId, conferenceInvitation.invitationId);
    this.joins++;
    this.joinedRevision = revision;
    this.eventsQueue.push({ type: "call.state", call: this.conferenceView() });
    return accepted("conference", "private-conference-lease");
  }
  async startConference(_requestId: string, groupId: string, invitees: string[]) {
    assert.equal(groupId, conferenceGroup);
    this.creates++;
    this.invited.push([...invitees]);
    this.eventsQueue.push({ type: "call.state", call: { ...this.conferenceView(), direction: "outgoing" } });
    return accepted("conference", "private-conference-lease");
  }
  async invite(requestId: string, callId: string, contacts: string[]) {
    this.invited.push([...contacts]);
    this.eventsQueue.push({
      type: "call.invitation_result",
      requestId,
      callId,
      results: contacts.map((contactId) => ({ contactId, status: "submitted", verificationRequired: false })),
    });
    return accepted();
  }
}
function conferenceConfiguration(autoJoin = false) {
  const cfg = configuration();
  Object.assign(cfg.channels["agent-wechat"].calls.voice, { conferences: { groups: { [conferenceGroup]: { autoJoin } } } });
  return cfg;
}
async function conferenceFixture(autoJoin = false) {
  const cfg = conferenceConfiguration(autoJoin);
  const client = new ConferenceControl();
  const voice = voiceFactory();
  const runtime = { config: { current: () => cfg } } as unknown as PluginRuntime;
  const service = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, runtime, {
    client,
    prepareVoice: async () => voice.prepared,
    host: cachedHost,
  });
  await service.start();
  return { cfg, client, voice, service };
}
test("conference auto-join is off without an exact configured group and never answers its inviter as a direct peer", async () => {
  const { service, client, voice } = await fixture();
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await delay(10);
  assert.equal(client.readied, 0);
  assert.equal(voice.state.opens, 0);
  assert.equal(client.answers, 0);
  await service.stop();
  const manual = await conferenceFixture();
  manual.client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await delay(10);
  assert.equal(manual.client.joins, 0);
  await manual.service.joinConference(conferenceGroup, { assertCurrent() {} });
  await until(() => manual.client.attaches === 1);
  assert.equal(manual.client.joins, 1);
  assert.equal(manual.client.answers, 0);
  assert.equal(manual.voice.state.contexts[0].senderId, conferenceGroup);
  assert.deepEqual(manual.voice.state.contexts[0].conference, {
    groupId: conferenceGroup,
    inviterId: conferenceInvitation.callerId,
    policyAtAdmission: "none",
  });
  await manual.service.stop();
});
test("an admitted conference mixes simultaneous tracks once, updates mute and source lifecycle, and leaves without dismissing the room", async (t) => {
  let now = 100;
  t.mock.method(performance, "now", () => now);
  const { service, client, voice } = await conferenceFixture(true);
  t.after(() => service.stop());
  client.media.receiveTracks = [7, 8].map((id, index) => ({
    media: "audio" as const,
    id,
    generation: 1,
    direction: "receive" as const,
    participantId: index ? "b" : "a",
    format,
  }));
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await until(() => client.attaches === 1);
  const pcm = (value: number) => {
    const bytes = Buffer.alloc(640);
    for (let i = 0; i < 320; i++) bytes.writeInt16LE(value, i * 2);
    return bytes;
  };
  client.media.input.push({ trackId: 7, generation: 1, sampleOffset: 0, sequence: 0, payload: pcm(1000) });
  client.media.input.push({ trackId: 8, generation: 1, sampleOffset: 0, sequence: 0, payload: pcm(2000) });
  // Consume both sources before advancing to the first presentation slot. A
  // loaded CI worker can otherwise skip this 20ms slot, as playback should.
  await delay(0);
  now += 40;
  await until(() => voice.state.incoming.some((bytes) => bytes.readInt16LE(0) === 3000));
  assert.equal(voice.state.incoming.filter((bytes) => bytes.readInt16LE(0) === 3000).length, 1);
  client.eventsQueue.push({
    type: "participant.updated",
    callId: "conference",
    revision: 3,
    participant: { participantId: "b", contactId: "contact-b", membership: "joined", microphoneEnabled: false },
  });
  await until(() => service.status().participants?.find((member) => member.participantId === "b")?.microphoneEnabled === false);
  assert.ok(client.media.sent.length > 0, "room uplink must run even while the voice model is silent");
  const started = voice.state.incoming.length;
  await service.end();
  assert.equal(client.ends, 1);
  assert.equal(client.media.closed, false);
  client.eventsQueue.push({ type: "call.state", call: { ...client.conferenceView(), revision: 4, state: "ended" } });
  client.eventsQueue.push({ type: "calls.availability", availability: { busy: false, ownedByThisClient: false } });
  await until(() => client.media.closed);
  await delay(40);
  assert.equal(voice.state.incoming.length, started);
  assert.equal(client.joins, 1, "the old invitation must not auto-join again after leave");
  await service.stop();
});
test("withdrawn conference invitations and revoked group policy during voice preparation submit no join", async () => {
  for (const revoke of [false, true]) {
    const { service, client, voice, cfg } = await conferenceFixture(true);
    let release!: () => void;
    voice.state.opening = new Promise((resolve) => {
      release = resolve;
    });
    client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
    await until(() => voice.state.opens === 1);
    if (revoke) (cfg.channels["agent-wechat"].calls.voice as any).conferences.groups = {};
    else client.eventsQueue.push({ type: "conference.invitations", invitations: [] });
    await delay(5);
    release();
    await until(() => voice.state.closes === 1);
    assert.equal(client.joins, 0);
    assert.equal(client.creates, 0);
    assert.equal(client.readied, 0);
    await service.stop();
  }
});
test("conference start and later invitations recheck destination allowlists and do not inherit a private dialing-session context", async () => {
  const { service, client, voice } = await conferenceFixture();
  let checks = 0;
  const access = {
    assertCurrent() {
      checks++;
    },
    parentSession: { key: "agent:voice-agent:private-owner-dm" },
  };
  await assert.rejects(service.startConference(conferenceGroup, ["unlisted"], access), /permitted/);
  assert.equal(client.creates, 0);
  await service.startConference(conferenceGroup, ["allowed-peer"], access);
  await until(() => client.attaches === 1);
  assert.equal(voice.state.contexts[0].parentSession, undefined);
  assert.ok(checks >= 4);
  assert.equal(client.creates, 1);
  await assert.rejects(service.invite(["unlisted"], access), /permitted/);
  await service.invite(["allowed-peer"], access);
  await until(() => !!service.status().invitationResults);
  assert.equal(service.status().invitationResults?.[0].status, "submitted");
  assert.deepEqual(client.invited, [["allowed-peer"], ["allowed-peer"]]);
  await service.stop();
});

test("wildcard conference groups admit a listed inviter, keep the real room identity and reject other inviters", async () => {
  const { service, client, voice, cfg } = await conferenceFixture();
  (cfg.channels["agent-wechat"].calls.voice as any).conferences.groups = { "*": { autoJoin: true, autoJoinAllowFrom: ["trusted-inviter"] } };
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await delay(20);
  assert.equal(client.joins, 0);
  assert.equal(voice.state.opens, 0);
  client.eventsQueue.push({ type: "conference.invitations", invitations: [{ ...conferenceInvitation, callerId: "trusted-inviter" }] });
  await until(() => client.attaches === 1);
  assert.equal(client.joins, 1);
  assert.equal(voice.state.contexts[0].senderId, conferenceGroup);
  assert.equal(voice.state.contexts[0].conference?.groupId, conferenceGroup);
  assert.equal(service.status().groupId, conferenceGroup);
  await service.stop();
});

test("exact conference rules override wildcard auto-join and a wildcard cannot be a room target", async () => {
  const { service, client, voice, cfg } = await conferenceFixture();
  (cfg.channels["agent-wechat"].calls.voice as any).conferences.groups = {
    "*": { autoJoin: true, autoJoinAllowFrom: ["*"] },
    [conferenceGroup]: { autoJoin: false },
  };
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await delay(20);
  assert.equal(client.joins, 0);
  assert.equal(voice.state.opens, 0);
  await assert.rejects(service.startConference("*", ["allowed-peer"], { assertCurrent() {} }), /not permitted/);
  assert.equal(client.creates, 0);
  delete (cfg.channels["agent-wechat"].calls.voice as any).conferences.groups[conferenceGroup];
  client.eventsQueue.push({ type: "conference.invitations", invitations: [{ ...conferenceInvitation, revision: 2 }] });
  await until(() => client.attaches === 1);
  assert.equal(client.joins, 1);
  await service.stop();
});

test("wildcard conference policy revocation during preparation submits no join", async () => {
  for (const replacement of [
    {},
    { "*": { autoJoin: true, autoJoinAllowFrom: [] } },
    { "*": { autoJoin: true, autoJoinAllowFrom: ["*"] }, [conferenceGroup]: { autoJoin: false } },
  ]) {
    const { service, client, voice, cfg } = await conferenceFixture();
    (cfg.channels["agent-wechat"].calls.voice as any).conferences.groups = { "*": { autoJoin: true, autoJoinAllowFrom: ["*"] } };
    let release!: () => void;
    voice.state.opening = new Promise((resolve) => {
      release = resolve;
    });
    client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
    await until(() => voice.state.opens === 1);
    (cfg.channels["agent-wechat"].calls.voice as any).conferences.groups = replacement;
    release();
    await until(() => voice.state.closes === 1);
    assert.equal(client.joins, 0);
    assert.equal(client.readied, 0);
    await service.stop();
  }
});

test("conference inviter allowlist rejects others, accepts the listed inviter, and fences revocation before submission", async () => {
  const first = await conferenceFixture(true);
  (first.cfg.channels["agent-wechat"].calls.voice as any).conferences.groups[conferenceGroup].autoJoinAllowFrom = ["trusted-inviter"];
  first.client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await delay(30);
  assert.equal(first.client.joins, 0);
  assert.equal(first.voice.state.opens, 0);
  first.client.eventsQueue.push({ type: "conference.invitations", invitations: [{ ...conferenceInvitation, callerId: "trusted-inviter" }] });
  await until(() => first.client.attaches === 1);
  assert.equal(first.client.joins, 1);
  await first.service.stop();
  for (const replacement of [[], ["different-inviter"]]) {
    const next = await conferenceFixture(true);
    const group = (next.cfg.channels["agent-wechat"].calls.voice as any).conferences.groups[conferenceGroup];
    group.autoJoinAllowFrom = [conferenceInvitation.callerId];
    let release!: () => void;
    next.voice.state.opening = new Promise((resolve) => {
      release = resolve;
    });
    next.client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
    await until(() => next.voice.state.opens === 1);
    group.autoJoinAllowFrom = replacement;
    release();
    await until(() => next.voice.state.closes === 1);
    assert.equal(next.client.joins, 0);
    assert.equal(next.client.readied, 0);
    await next.service.stop();
  }
});

test("conference context keeps its inviter, coalesces joins/leaves and stops updates on hangup", async (t) => {
  const { service, client, voice } = await conferenceFixture(true);
  t.after(() => service.stop());
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await until(() => voice.state.updates.length === 1);
  assert.deepEqual(voice.state.contexts[0].callContext?.conference, {
    groupId: conferenceGroup,
    name: "Public test room",
    inviter: { contactId: "another-member", name: "Room another-member" },
  });
  assert.deepEqual(
    voice.state.updates[0].snapshot.participants.map((p) => p.name),
    ["Room contact-a", "Room contact-b"],
  );
  const participant = (id: string, membership: "joined" | "left" | "invited" = "joined") => ({ participantId: id, contactId: `contact-${id}`, membership });
  client.eventsQueue.push({ type: "participant.updated", callId: "conference", revision: 3, participant: participant("c") });
  client.eventsQueue.push({ type: "participant.updated", callId: "conference", revision: 3, participant: participant("a", "left") });
  client.eventsQueue.push({ type: "participant.updated", callId: "conference", revision: 3, participant: participant("d", "invited") });
  // A canceled join inside the same window produces no greeting or farewell.
  client.eventsQueue.push({ type: "participant.updated", callId: "conference", revision: 3, participant: participant("e") });
  client.eventsQueue.push({ type: "participant.updated", callId: "conference", revision: 4, participant: participant("e", "left") });
  await until(() => voice.state.updates.length === 2);
  assert.deepEqual(voice.state.updates[1].change, {
    initial: false,
    joined: [{ contactId: "contact-c", name: "Room contact-c" }],
    left: [{ contactId: "contact-a", name: "Room contact-a" }],
  });
  client.eventsQueue.push({ type: "call.state", call: client.conferenceView() }); // stale snapshot
  client.eventsQueue.push({ type: "participant.updated", callId: "conference", revision: 5, participant: { ...participant("b"), microphoneEnabled: false } });
  await delay(280);
  assert.equal(voice.state.updates.length, 2);
  client.eventsQueue.push({ type: "participant.updated", callId: "conference", revision: 6, participant: participant("a") });
  await delay(20);
  await service.end();
  await delay(280);
  assert.equal(voice.state.updates.length, 2);
  assert.equal(client.clears, 0);
});

test("delayed conference names reschedule context and deferred provider submission retains the update", async (t) => {
  const cfg = conferenceConfiguration(true),
    client = new ConferenceControl(),
    voice = voiceFactory();
  const lines: string[] = [];
  let release!: () => void,
    admit = true;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  const host = (async () => ({
    client: {
      group: async () => ({ name: "Test room" }),
      groupMember: async (_account: string, _group: string, who: string) => {
        if (who.startsWith("contact-")) await pending;
        return { member: { username: who, displayName: `Name ${who}` } };
      },
    },
  })) as unknown as NonNullable<import("./calls-service.ts").CallServiceDependencies["host"]>;
  const open = voice.prepared.open;
  voice.prepared.open = async (...args) => {
    const session = await open(...args),
      send = session.updateCallContext;
    session.updateCallContext = (snapshot, change) => {
      if (!admit) return false;
      send(snapshot, change);
      return true;
    };
    return session;
  };
  const service = new NativeCallService(resolveWeChatAccount(cfg as any)!, cfg, { config: { current: () => cfg } } as unknown as PluginRuntime, {
    client,
    prepareVoice: async () => voice.prepared,
    host,
    info: (line) => lines.push(line),
  });
  await service.start();
  t.after(() => service.stop());
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await until(() => voice.state.updates.length === 1);
  assert.deepEqual(
    voice.state.updates[0].snapshot.participants.map((p) => p.name),
    ["contact-a", "contact-b"],
  );
  admit = false;
  release();
  await delay(300);
  assert.equal(voice.state.updates.length, 1);
  admit = true;
  await until(() => voice.state.updates.length === 2);
  assert.deepEqual(voice.state.updates[1].change, { initial: false, joined: [], left: [], metadataOnly: true });
  assert.deepEqual(
    voice.state.updates[1].snapshot.participants.map((p) => p.name),
    ["Name contact-a", "Name contact-b"],
  );
  assert.ok(lines.some((line) => /stage=lookup lookup=\d+ named=true ms=\d+/.test(line)));
  assert.equal(
    lines.some((line) => /contact-a|contact-b|Name |another-member|Test room/.test(line)),
    false,
    "default diagnostics never contain names or contact IDs",
  );
});

test("manual conference admission fences a changed inviter even at the same invitation revision", async (t) => {
  const { service, client, voice } = await conferenceFixture();
  t.after(() => service.stop());
  let release!: () => void;
  voice.state.opening = new Promise((resolve) => {
    release = resolve;
  });
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await delay(5);
  const joining = service.joinConference(conferenceGroup, { assertCurrent() {} });
  await until(() => voice.state.opens === 1);
  client.eventsQueue.push({ type: "conference.invitations", invitations: [{ ...conferenceInvitation, callerId: "changed-inviter" }] });
  await delay(5);
  release();
  await assert.rejects(joining, /not admitted/);
  assert.equal(client.joins, 0);
});

test("owner consultation controls its conference without a chat-requester grant and cannot affect a later call", async (t) => {
  const { cfg, service, client, voice } = await conferenceFixture(true);
  t.after(() => service.stop());
  voice.state.binding = { sessionKey: "agent:voice-agent:wechat-conference:synthetic:owner", owner: true };
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await until(() => client.attaches === 1);
  const context: OpenClawPluginToolContext<2> = {
    config: cfg as any,
    agentId: "voice-agent",
    agentAccountId: "default",
    requesterSenderId: conferenceGroup,
    senderIsOwner: true,
    sessionKey: voice.state.binding.sessionKey,
    assertInvocationCurrent() {},
  };
  let create!: (context: OpenClawPluginToolContext<2>) => Array<{ execute(id: string, args: unknown): Promise<unknown> }>;
  registerNativeCallTool(
    {
      registerTool(factory: any) {
        create = factory.create;
      },
    } as unknown as OpenClawPluginApi,
    () => service,
  );
  const [tool] = create(context);
  assert.equal(cfg.channels["agent-wechat"].calls.voice.outboundToolAllowFrom.includes(conferenceGroup), false);
  await tool.execute("status", { action: "status" });
  await assert.rejects(tool.execute("invite", { action: "invite", contactIds: ["unlisted"] }), /admitted|destination|permitted/);
  assert.equal(client.invited.length, 0, "destination allowlists remain in force");
  voice.state.binding.owner = false;
  await assert.rejects(tool.execute("revoked", { action: "hangup" }), /consultation/);
  assert.equal(client.ends, 0);
  voice.state.binding.owner = true;
  const [foreign] = create({ ...context, requesterSenderId: "foreign" });
  await assert.rejects(foreign.execute("foreign", { action: "hangup" }), /consultation/);
  const [nonOwner] = create({ ...context, senderIsOwner: false });
  await assert.rejects(nonOwner.execute("non-owner", { action: "hangup" }), /not permitted/);
  const [wrongAccount] = create({ ...context, agentAccountId: "another-account" });
  await assert.rejects(wrongAccount.execute("wrong-account", { action: "hangup" }), /consultation/);
  await tool.execute("end", { action: "hangup" });
  assert.equal(client.ends, 1);
  client.eventsQueue.push({ type: "call.state", call: { ...client.conferenceView(), revision: 9, state: "ended" } });
  await until(() => service.status().state === "available");
  client.media = new Media();
  await service.startConference(conferenceGroup, ["allowed-peer"], { assertCurrent() {} });
  await until(() => client.attaches === 2);
  await assert.rejects(tool.execute("stale", { action: "hangup" }), /consultation/);
  assert.equal(client.ends, 1, "an old invocation cannot hang up the next call even with the same session and synthetic call ID");
});

/** An auto-joined conference in a group trusted for owner tools, with two invitable members. */
async function ownerConference(t: { after(fn: () => unknown): void }, callControl = true) {
  const cfg = conferenceConfiguration(true) as ReturnType<typeof conferenceConfiguration> & { commands?: { ownerAllowFrom: string[] } };
  const voiceConfig = cfg.channels["agent-wechat"].calls.voice as unknown as { conferences: { groups: Record<string, { toolPolicy?: string }> } };
  Object.assign(voiceConfig, { toolPolicy: "owner", allowConsultSessionPersistence: true, outboundAllowTo: ["allowed-peer", "contact-a"] });
  voiceConfig.conferences.groups[conferenceGroup].toolPolicy = "owner";
  cfg.commands = { ownerAllowFrom: [`agent-wechat:${conferenceGroup}`] };
  const client = new ConferenceControl();
  const voice = voiceFactory();
  voice.prepared.callControl = callControl;
  const runtime = { config: { current: () => cfg } } as unknown as PluginRuntime;
  const account = resolveWeChatAccount(cfg as unknown as Record<string, unknown>);
  assert.ok(account);
  const service = new NativeCallService(account, cfg, runtime, { client, prepareVoice: async () => voice.prepared, host: cachedHost });
  await service.start();
  t.after(() => service.stop());
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await until(() => client.attaches === 1);
  return { client, voice };
}

test("an owner conference's voice model can invite allowlisted members through the service and hangs up after its goodbye", async (t) => {
  // A held clock keeps queued speech from playing until the test moves it on.
  let now = 100;
  t.mock.method(performance, "now", () => now);
  const { client, voice } = await ownerConference(t);
  assert.deepEqual(voice.state.contexts[0].invitees, [
    { contactId: "allowed-peer", name: "Room allowed-peer" },
    { contactId: "contact-a", name: "Room contact-a" },
  ]);
  const control = voice.state.callbacks?.control;
  assert.ok(control?.invite);
  await control.invite(["allowed-peer"], () => {});
  assert.deepEqual(client.invited, [["allowed-peer"]]);
  await assert.rejects(
    control.invite(["unlisted"], () => {}),
    /permitted/,
  );
  await assert.rejects(
    control.invite(["allowed-peer"], () => {
      throw Error("synthetic revocation");
    }),
    /revocation/,
  );
  assert.equal(client.invited.length, 1, "destination allowlists and the caller's authority are checked before each invitation");
  // One second of goodbye at 16 kHz.
  voice.state.callbacks?.audio(Buffer.alloc(32000), { itemId: "goodbye" });
  const started = now;
  const hangup = control.hangup("caller_asked", new AbortController().signal);
  await delay(100);
  assert.equal(client.ends, 0, "the hang-up waits while the clock is held");
  while (client.ends === 0 && now - started < 10_000) {
    now += 20;
    await delay(5);
  }
  await hangup;
  assert.equal(client.ends, 1);
  assert.ok(now - started >= 1700, "it waits for the whole goodbye, then the quiet period, before hanging up");
  await assert.rejects(control.hangup("other", new AbortController().signal), /No owned call/);
  assert.equal(client.ends, 1);
});

test("speech over the goodbye leaves the conference at once instead of waiting for the goodbye", { timeout: 10000 }, async (t) => {
  // The clock is held, so the queued goodbye never finishes playing on its own.
  t.mock.method(performance, "now", () => 100);
  const { client, voice } = await ownerConference(t);
  const control = voice.state.callbacks?.control;
  assert.ok(control);
  voice.state.callbacks?.audio(Buffer.alloc(32000), { itemId: "goodbye" });
  const cutShort = new AbortController();
  const hangup = control.hangup("conversation_finished", cutShort.signal);
  await delay(100);
  assert.equal(client.ends, 0, "the goodbye is still queued");
  cutShort.abort();
  await hangup;
  assert.equal(client.ends, 1, "a hang-up is final: the speech ends the wait, not the hang-up");
});

test("an owner conference looks up no invitees for a voice model without call-control tools", async (t) => {
  const { voice } = await ownerConference(t, false);
  assert.equal(voice.state.contexts[0].invitees, undefined);
});

test("a read-only conference offers its voice model nobody to invite", async (t) => {
  const { service, client, voice } = await conferenceFixture(true);
  t.after(() => service.stop());
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await until(() => client.attaches === 1);
  assert.equal(voice.state.contexts[0].invitees, undefined);
});

test("protocol v3 audio-only OpenClaw ignores video offers and stays healthy alongside conference video participants", async (t) => {
  let now = 100;
  t.mock.method(performance, "now", () => now);
  const { service, client, voice } = await conferenceFixture(true);
  t.after(() => service.stop());

  // Incoming pending and offered direct video calls are ignored cleanly without opening voice or advertising readiness.
  client.eventsQueue.push({ type: "call.pending", offer: { ...offer, callId: "video-pending", callType: "video", phase: "waiting_for_ready" } });
  client.eventsQueue.push({ type: "call.offered", offer: { ...offer, callId: "video-offer", callType: "video" } });
  await delay(15);
  assert.equal(client.readied, 0);
  assert.equal(client.answers, 0);
  assert.equal(voice.state.opens, 0);
  assert.equal(service.status().state, "available");

  // Joining a conference whose participants have cameras enabled still routes audio cleanly on v3.
  client.media.receiveTracks = [{ media: "audio" as const, id: 7, generation: 1, direction: "receive" as const, participantId: "a", format }];
  client.eventsQueue.push({ type: "conference.invitations", invitations: [conferenceInvitation] });
  await until(() => client.attaches === 1);
  client.eventsQueue.push({
    type: "participant.updated",
    callId: "conference",
    revision: 3,
    participant: { participantId: "a", contactId: "contact-a", membership: "joined", microphoneEnabled: true, cameraEnabled: true },
  });
  const pcm = Buffer.alloc(640);
  for (let i = 0; i < 320; i++) pcm.writeInt16LE(1400, i * 2);
  client.media.input.push({ trackId: 7, generation: 1, sampleOffset: 0, sequence: 0, payload: pcm });
  await delay(0);
  now += 40;
  await until(() => voice.state.incoming.some((bytes) => bytes.readInt16LE(0) === 1400));
  assert.equal(service.status().participants?.find((member) => member.participantId === "a")?.cameraEnabled, true);
});
