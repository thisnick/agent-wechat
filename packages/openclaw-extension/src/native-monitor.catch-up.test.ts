import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { NativeApiError, type NativeMessage, type NativeWeChatClient } from "@agent-wechat/shared";
import { NativeConsumerState } from "./native-consumer-state.ts";
import { acceptNativeEvent, NATIVE_CATCH_UP_LIMIT, nativeMayAnswer, resumeFromCatchUpWindow, synchronizeNativeEvents } from "./native-monitor.ts";
import { resolveWeChatAccount } from "./types.ts";
import { fixture } from "./native-monitor.test-helpers.ts";
const commitEvent = (cursor: string, messageId: string, createdAt: number, data: Record<string, unknown> = {}) => ({
  cursor,
  kind: "message.committed",
  createdAt: new Date(createdAt).toISOString(),
  data: { messageId, threadId: "u", origin: "live", direction: "incoming", ...data },
});
/** A daemon event log that keeps only events from `first` on. */
function journal(events: Array<ReturnType<typeof commitEvent>>, first = 1n) {
  return {
    events: async (_account: string, after: string, limit: number) => {
      if (BigInt(after) < first - 1n) throw new NativeApiError(410, "event_cursor_expired");
      const items = events.filter((event) => BigInt(event.cursor) > BigInt(after)).slice(0, limit);
      return { items, nextCursor: items.at(-1)?.cursor ?? after };
    },
    threads: async () => ({ items: [], nextCursor: null, coverage: {}, sourceGeneration: "g", asOfEventCursor: events.at(-1)?.cursor ?? "0" }),
    ack: async () => {},
  };
}
test("intake queues only live incoming messages that arrived in the last 24 hours and reads no others", async (t) => {
  const value = fixture(t);
  const now = Date.parse("2026-11-18T12:00:00Z"),
    reads: string[] = [];
  const sent = (hours: number) => ({ createdAt: new Date(now - hours * 3600 * 1000).toISOString() });
  for (const [id, extra] of [
    ["own", { direction: "outgoing" }],
    ["imported", {}],
    ["old", {}],
    ["recent", sent(23)],
    ["legacy", { direction: "outgoing" }],
    ["delayed", sent(30)],
  ] as const)
    value.store.set(id, { ...value.message, id, serverId: String(value.store.size + 10), ...extra } as NativeMessage);
  value.client.message = async (_account, id) => {
    reads.push(id);
    return value.store.get(id)!;
  };
  for (const event of [
    commitEvent("2", "own", now, { direction: "outgoing" }),
    commitEvent("3", "imported", now, { origin: "catchup" }),
    commitEvent("4", "old", now - 25 * 3600 * 1000),
    commitEvent("5", "recent", now - 23 * 3600 * 1000),
    { ...commitEvent("6", "legacy", now), data: { messageId: "legacy", threadId: "u", origin: "live" } },
    { cursor: "7", kind: "thread.updated", createdAt: new Date(now).toISOString(), data: { threadId: "u" } },
    // Reached the daemon just now, but was sent more than 24 hours ago.
    commitEvent("8", "delayed", now),
  ])
    await acceptNativeEvent(value.client, "a", value.state, event as any, { now });
  assert.deepEqual(reads, ["recent", "legacy", "delayed"]);
  assert.deepEqual(
    value.state.items().map((item) => item.id),
    ["m1", "recent"],
  );
  assert.equal(value.state.cursor, "8");
  assert.equal(value.state.skipped.old, 2);
});
test("catching up answers at most the newest 100 missed messages and does not queue chatter it cannot answer", async (t) => {
  const value = fixture(t);
  value.state.finish("m1");
  const now = Date.now();
  const events: Array<ReturnType<typeof commitEvent>> = [];
  const createdAt = new Date(now - 60000).toISOString();
  for (let i = 0; i < 130; i++) {
    value.store.set(`dm${i}`, { ...value.message, id: `dm${i}`, serverId: String(1000 + i), createdAt });
    events.push(commitEvent(String(2 + i), `dm${i}`, now - 60000));
  }
  for (let i = 0; i < 20; i++) {
    value.store.set(`chat${i}`, { ...value.message, id: `chat${i}`, threadId: "r@chatroom", serverId: String(5000 + i), createdAt });
    events.push(commitEvent(String(200 + i), `chat${i}`, now - 60000, { threadId: "r@chatroom" }));
  }
  const acknowledged: string[] = [];
  Object.assign(value.client, journal(events), {
    ack: async (_account: string, _consumer: string, cursor: string) => {
      acknowledged.push(cursor);
    },
  });
  await synchronizeNativeEvents(value.client, "a", value.state, { now, answerable: (message) => !message.threadId.endsWith("@chatroom") });
  const queued = value.state.items().map((item) => item.id);
  assert.equal(queued.length, NATIVE_CATCH_UP_LIMIT);
  assert.equal(queued[0], "dm30");
  assert.equal(queued.at(-1), "dm129");
  assert.equal(value.state.skipped.limit, 30);
  assert.equal(value.state.cursor, "219");
  assert.deepEqual(acknowledged, ["219"]);
  assert.equal(new NativeConsumerState(dirname(value.state.file), "s", "a").items().length, NATIVE_CATCH_UP_LIMIT);
});
function journalFixture(t: any, oldCount: number, recentCount: number, first = 1n) {
  const directory = mkdtempSync(join(tmpdir(), "native-journal-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const now = Date.parse("2026-11-18T12:00:00Z"),
    store = new Map<string, NativeMessage>(),
    events: Array<ReturnType<typeof commitEvent>> = [];
  for (let i = 0; i < oldCount + recentCount; i++) {
    const cursor = String(Number(first) + i),
      id = `e${cursor}`;
    store.set(id, {
      id,
      accountId: "a",
      threadId: "u",
      senderId: "u",
      serverId: cursor,
      type: 1,
      direction: "incoming",
      body: id,
      createdAt: null,
      version: "1",
      media: [],
      mentions: { state: "unknown", userIds: [], self: null, all: null, source: null },
    });
    events.push(commitEvent(cursor, id, i < oldCount ? now - 48 * 3600 * 1000 + i * 60000 : now - 3600 * 1000 + i * 60000));
  }
  const client = { ...journal(events, first), message: async (_account: string, id: string) => store.get(id)! } as unknown as NativeWeChatClient;
  return { state: new NativeConsumerState(directory, "s", "a"), client, now };
}
test("a new consumer starts at the first event of the last 24 hours instead of replaying the daemon's history", async (t) => {
  const { state, client, now } = journalFixture(t, 30, 10);
  const resumed: string[][] = [];
  await synchronizeNativeEvents(client, "a", state, { now, onResume: (from, to) => resumed.push([from, to]) });
  assert.deepEqual(resumed, [["0", "30"]]);
  assert.equal(state.cursor, "40");
  assert.deepEqual(
    state.items().map((item) => item.id),
    Array.from({ length: 10 }, (_, i) => `e${31 + i}`),
  );
});
test("an expired cursor resumes from the last 24 hours, or from the oldest kept event when that is later", async (t) => {
  const trimmed = journalFixture(t, 30, 10, 21n);
  trimmed.state.advance("5");
  trimmed.state.commit();
  const resumed: string[][] = [];
  await synchronizeNativeEvents(trimmed.client, "a", trimmed.state, { now: trimmed.now, onResume: (from, to) => resumed.push([from, to]) });
  assert.deepEqual(resumed, [["5", "50"]]);
  assert.equal(trimmed.state.items().length, 10);
  const recent = journalFixture(t, 0, 40, 21n);
  recent.state.advance("5");
  recent.state.commit();
  await synchronizeNativeEvents(recent.client, "a", recent.state, { now: recent.now });
  assert.equal(recent.state.items().length, 40);
  assert.equal(recent.state.items()[0].id, "e21");
});
test("resuming never moves before the stored cursor and leaves a cursor already inside the window alone", async (t) => {
  const value = journalFixture(t, 30, 10);
  value.state.advance("12");
  value.state.commit();
  assert.equal(await resumeFromCatchUpWindow(value.client, "a", value.state, { now: value.now }), "30");
  assert.equal(await resumeFromCatchUpWindow(value.client, "a", value.state, { now: value.now }), undefined);
  value.state.advance("35");
  assert.equal(await resumeFromCatchUpWindow(value.client, "a", value.state, { now: value.now }), undefined);
  assert.equal(value.state.cursor, "35");
});
test("catch-up counts only what dispatch would answer: sender policy, group settings, mentions and commands", async (t) => {
  const value = fixture(t, { group: true });
  const params = { account: value.account, cfg: value.cfg, core: value.core };
  value.core.channel.commands.shouldHandleTextCommands = () => true;
  value.core.channel.commands.isControlCommandMessage = (body: string) => body.trim() === "/status";
  // A resolver with OpenClaw's inputs: sender allowlists, blocked routes, the mention gate and command facts.
  value.core.channel.inbound.ingress.resolveStable = async (input: any) => {
    const list = input.conversation.kind === "direct" ? input.allowFrom : input.groupAllowFrom;
    const allowed = list.includes("*") || list.includes(input.subject.stableId);
    const gated = input.policy.activation?.requireMention && !input.mentionFacts?.wasMentioned && !input.command?.hasControlCommand;
    return {
      ingress: { admission: !allowed || input.route?.some((route: any) => !route.allowed) ? "drop" : gated ? "skip" : "dispatch", reasonCode: "fixture" },
      commandAccess: {},
      activationAccess: {},
    };
  };
  const mentioned = { state: "known" as const, userIds: [], self: true, all: null, source: "msgsource.atuserlist" };
  assert.equal(await nativeMayAnswer(value.message, params), false);
  assert.equal(await nativeMayAnswer({ ...value.message, threadId: "u" }, params), true);
  assert.equal(await nativeMayAnswer({ ...value.message, mentions: mentioned }, params), true);
  assert.equal(await nativeMayAnswer({ ...value.message, body: "/status" }, params), true);
  assert.equal(await nativeMayAnswer({ ...value.message, threadId: "u", direction: "outgoing" }, params), false);
  assert.equal(await nativeMayAnswer({ ...value.message, threadId: "u", type: 49, appMessageType: 74 }, params), false);
  const cfg = structuredClone(value.cfg);
  const section = cfg.channels["agent-wechat"];
  section.groups = { "r@chatroom": { requireMention: false } };
  assert.equal(await nativeMayAnswer(value.message, { ...params, cfg, account: resolveWeChatAccount(cfg)! }), true);
  section.groups = { "r@chatroom": { enabled: false, requireMention: false } };
  assert.equal(await nativeMayAnswer(value.message, { ...params, cfg, account: resolveWeChatAccount(cfg)! }), false);
  // With an allowlist, other senders' direct messages do not take the catch-up slots.
  Object.assign(section, { groups: {}, dmPolicy: "allowlist", allowFrom: ["wxid_boss"] });
  const allowlisted = { ...params, cfg, account: resolveWeChatAccount(cfg)! };
  assert.equal(await nativeMayAnswer({ ...value.message, threadId: "wxid_boss", senderId: "wxid_boss" }, allowlisted), true);
  assert.equal(await nativeMayAnswer({ ...value.message, threadId: "wxid_other", senderId: "wxid_other" }, allowlisted), false);
});
test("the catch-up limit holds at every acknowledgement and counts work already queued at startup", async (t) => {
  const value = fixture(t);
  const now = Date.now(),
    createdAt = new Date(now - 60000).toISOString();
  for (let i = 0; i < 59; i++) value.add(String(2 + i), { ...value.message, id: `stored${i}`, serverId: String(100 + i), createdAt });
  const events: Array<ReturnType<typeof commitEvent>> = [];
  for (let i = 0; i < 250; i++) {
    value.store.set(`new${i}`, { ...value.message, id: `new${i}`, serverId: String(1000 + i), createdAt });
    events.push(commitEvent(String(100 + i), `new${i}`, now - 60000));
  }
  const persisted: number[] = [];
  Object.assign(value.client, journal(events), {
    ack: async () => {
      // A crash here must not leave more than the limit queued.
      persisted.push(new NativeConsumerState(dirname(value.state.file), "s", "a").items().length);
      if (persisted.length === 1) throw Error("simulated stop after the first page");
    },
  });
  await assert.rejects(synchronizeNativeEvents(value.client, "a", value.state, { now, includeQueued: true }), /simulated stop/);
  assert.deepEqual(persisted, [NATIVE_CATCH_UP_LIMIT]);
  const reopened = new NativeConsumerState(dirname(value.state.file), "s", "a");
  assert.deepEqual(
    reopened.items().map((item) => item.id),
    Array.from({ length: 100 }, (_, i) => `new${100 + i}`),
  );
  await synchronizeNativeEvents(value.client, "a", reopened, { now });
  assert.equal(reopened.items().length, 150);
  assert.equal(reopened.items().at(-1)?.id, "new249");
});
test("at startup, queued work counts toward the limit only if the current policy would answer it", async (t) => {
  const value = fixture(t);
  value.state.finish("m1");
  const createdAt = new Date().toISOString();
  // As an earlier release left it: unmentioned group messages queued before the direct messages.
  for (let i = 0; i < 60; i++) value.add(String(2 + i), { ...value.message, id: `chatter${i}`, threadId: "r@chatroom", serverId: String(100 + i), createdAt });
  for (let i = 0; i < 120; i++) value.add(String(100 + i), { ...value.message, id: `dm${i}`, serverId: String(1000 + i), createdAt });
  value.add("300", { ...value.message, id: "gone", serverId: "9999", createdAt });
  value.store.delete("gone");
  const read = value.client.message;
  value.client.message = async (account, id) => {
    if (id === "gone") throw new NativeApiError(404, "message_not_found");
    return read(account, id);
  };
  Object.assign(value.client, journal([]));
  await synchronizeNativeEvents(value.client, "a", value.state, { includeQueued: true, answerable: (message) => !message.threadId.endsWith("@chatroom") });
  assert.deepEqual(
    value.state.items().map((item) => item.id),
    Array.from({ length: 100 }, (_, i) => `dm${20 + i}`),
  );
  assert.equal(value.state.skipped.limit, 20);
});
test("a late-delivered mention sent before the group boundary keeps that boundary as the stopping point", (t) => {
  const value = fixture(t, { group: true });
  value.state.beginDispatch("m1", { messageIds: ["m1"], assets: [] } as any, { boundary: { createdAt: "2026-10-20T12:00:00Z" } });
  const late = value.add("2", { ...value.message, id: "late", serverId: "2", createdAt: "2026-10-20T11:00:00Z" });
  value.state.beginDispatch(late.id, { messageIds: [late.id], assets: [] } as any, { boundary: { createdAt: late.createdAt } });
  assert.deepEqual(value.state.groupBoundary("r@chatroom"), { cursor: "2", messageId: "m1", createdAt: "2026-10-20T12:00:00Z" });
});
