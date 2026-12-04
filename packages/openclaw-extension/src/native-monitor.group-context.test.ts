import test from "node:test";
import assert from "node:assert/strict";
import { dirname } from "node:path";
import type { NativeMessage } from "@agent-wechat/shared";
import { NativeConsumerState } from "./native-consumer-state.ts";
import { acceptNativeEvent, dispatchNativeMessage, readNativeGroupHistory } from "./native-monitor.ts";
import { fixture } from "./native-monitor.test-helpers.ts";
test("unmentioned group attachments become context for the next mention, read from the profile after a restart", async (t) => {
  const value = fixture(t, { group: true });
  value.core.mediaUnderstanding = { transcribeAudioFile: async () => ({ text: "Historical voice transcript" }) };
  const prepared: string[] = [];
  const prepareAttachment: any = async ({ message }: any) => {
    prepared.push(message.id);
    if (message.type === 1) return { body: message.body, pending: false };
    const kind = message.type === 3 ? "image" : message.type === 34 ? "audio" : message.type === 43 ? "video" : "file";
    const path = `/managed/${message.id}.original`,
      preview = kind === "image" ? `/managed/${message.id}.preview.jpg` : path;
    const mime = kind === "file" ? "application/pdf" : kind === "video" ? "video/mp4" : "audio/mpeg";
    return {
      body: `<media:${kind}>`,
      pending: false,
      attachment: { kind, status: "ready", filename: message.id, path, mime: kind === "image" ? "image/jpeg" : "application/octet-stream" },
      mediaPath: ["image", "video"].includes(kind) ? preview : undefined,
      mediaMime: "image/jpeg",
      suppliedAssets: [
        {
          id: message.id,
          sha256: "0".repeat(64),
          byteLength: 10,
          mime: kind === "image" ? "image/jpeg" : mime,
          path: preview,
          sourcePath: path,
          sourceSha256: "1".repeat(64),
          sourceByteLength: 20,
          sourceMime: kind === "image" ? "image/png" : mime,
          role: kind === "image" ? "model_image" : "file_reference",
          kind,
          runtimeMedia: ["image", "video"].includes(kind),
          contextRole: "trigger",
        },
      ],
    };
  };
  for (const [index, type] of [3, 3, 49, 43, 34].entries()) {
    const message = index === 0 ? value.message : { ...value.message, id: `history-${index}`, serverId: String(index + 1) };
    message.type = type;
    message.body = "<private transport XML>";
    if (index) value.add(String(index + 1), message);
    assert.equal(await dispatchNativeMessage({ ...value, message, prepareAttachment }), "ignored");
  }
  assert.deepEqual(prepared, []);
  assert.equal(value.runs.length, 0);
  assert.equal(value.state.items().length, 0);
  const state = new NativeConsumerState(dirname(value.state.file), "s", "a");
  const trigger = {
    ...value.message,
    id: "trigger",
    serverId: "9",
    type: 1,
    body: "What did we share?",
    mentions: { ...value.message.mentions, state: "known" as const, self: true },
  };
  value.store.set(trigger.id, trigger);
  state.accept("6", trigger, "live");
  let custody: any;
  const run = value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher;
  value.core.channel.reply.dispatchReplyWithBufferedBlockDispatcher = async (params: any) => {
    await run(params);
    custody = structuredClone(state.get("trigger"));
  };
  assert.equal(await dispatchNativeMessage({ ...value, state, message: trigger, prepareAttachment }), "completed");
  const ctx = value.runs[0].ctx;
  assert.equal(ctx.WasMentioned, true);
  assert.equal(ctx.Attachments.length, 5);
  assert.equal(ctx.InboundHistory.length, 5);
  // Every attachment is a media fact (staged for sandboxed agents); none is a path in the text.
  assert.ok(!ctx.BodyForAgent.includes("/managed/"));
  assert.equal(ctx.MediaPath, undefined);
  assert.match(ctx.BodyForAgent, /Historical voice transcript/);
  assert.ok(!ctx.BodyForAgent.includes("private transport XML"));
  assert.deepEqual(
    ctx.media.map((fact: any) => [fact.messageId, fact.path, fact.kind, fact.hydrationSuppressed ?? false, fact.transcribed]),
    [
      ["m1", "/managed/m1.original", "image", true, false],
      // The selected image is the one native image input; its original follows as a file.
      ["history-1", "/managed/history-1.preview.jpg", "image", false, false],
      ["history-1", "/managed/history-1.original", "image", true, false],
      ["history-2", "/managed/history-2.original", "document", false, false],
      ["history-3", "/managed/history-3.original", "video", false, false],
      ["history-4", "/managed/history-4.original", "audio", false, true],
    ],
  );
  const manifest = custody.dispatchManifest as NonNullable<ReturnType<NativeConsumerState["get"]>>["dispatchManifest"] & {};
  assert.deepEqual(
    manifest.newInputs.map((input) => input.id),
    ["trigger"],
  );
  assert.equal(manifest.historyInputs?.length, 5);
  assert.equal(manifest.assets.filter((asset) => asset.runtimeMedia).length, 1);
  assert.equal(manifest.assets.filter((asset) => asset.role === "model_image").length, 1);
  assert.equal(manifest.assets.find((asset) => asset.runtimeMedia)?.contextRole, "history");
  assert.equal(value.store.get("m1")?.mentions?.self, null);
  assert.equal(state.readPending(trigger.threadId), true);
  // The next mention starts after this one.
  assert.equal(state.groupBoundary(trigger.threadId)?.messageId, "trigger");
});
test("historical sender revocation excludes media before retrieval and commands neither get nor use up context", async (t) => {
  const value = fixture(t, { group: true });
  value.message.type = 3;
  assert.equal(await dispatchNativeMessage(value), "ignored");
  assert.equal(value.state.get("m1"), undefined);
  const command = value.add("2", {
    ...value.message,
    id: "command",
    serverId: "2",
    type: 1,
    body: "/status",
    mentions: { ...value.message.mentions, state: "known" as const, self: true },
  });
  value.core.channel.commands.shouldHandleTextCommands = () => true;
  value.core.channel.commands.isControlCommandMessage = (body: string) => body.trim() === "/status";
  assert.equal(
    await dispatchNativeMessage({ ...value, message: command, prepareAttachment: async ({ message }) => ({ body: message.body ?? "", pending: false }) }),
    "completed",
  );
  assert.equal(value.runs[0].ctx.InboundHistory, undefined);
  assert.equal(value.state.groupBoundary(command.threadId), undefined);
  value.core.channel.inbound.ingress.resolveStable = async (params: any) => ({
    ingress: { admission: params.subject.stableId === "revoked" ? "drop" : "dispatch" },
    commandAccess: {},
    activationAccess: {},
  });
  value.message.senderId = "revoked";
  const trigger = value.add("3", { ...command, id: "trigger", serverId: "3", senderId: "allowed", body: "mention" });
  const prepared: string[] = [];
  assert.equal(
    await dispatchNativeMessage({
      ...value,
      message: trigger,
      prepareAttachment: async ({ message }) => {
        prepared.push(message.id);
        return { body: "current", pending: false };
      },
    }),
    "completed",
  );
  assert.deepEqual(prepared, ["trigger"]);
  assert.equal(value.runs[1].ctx.InboundHistory, undefined);
});
test("a pending historical attachment stays explicit without blocking the current mention", async (t) => {
  const value = fixture(t, { group: true });
  value.message.type = 3;
  await dispatchNativeMessage(value);
  const trigger = value.add("2", {
    ...value.message,
    id: "trigger",
    serverId: "2",
    type: 1,
    body: "mention",
    mentions: { ...value.message.mentions, state: "known" as const, self: true },
  });
  assert.equal(
    await dispatchNativeMessage({
      ...value,
      message: trigger,
      prepareAttachment: async ({ message }) => ({ body: message.type === 3 ? "[image pending]" : "current", pending: message.type === 3 }),
    }),
    "completed",
  );
  assert.match(value.runs[0].ctx.BodyForAgent, /image pending/);
  assert.deepEqual(value.runs[0].ctx.Attachments, []);
  assert.equal(value.runs[0].ctx.media, undefined);
});
test("group context stops at the previous turn and leaves out outgoing, queued, command and recalled messages", async (t) => {
  const value = fixture(t, { group: true, mention: true });
  value.core.channel.commands.shouldHandleTextCommands = () => true;
  value.core.channel.commands.isControlCommandMessage = (body: string) => body.trim() === "/status";
  assert.equal(await dispatchNativeMessage(value), "completed");
  assert.equal(value.state.groupBoundary("r@chatroom")?.messageId, "m1");
  const text = (id: string, serverId: string, extra: Partial<NativeMessage> = {}) =>
    ({
      ...value.message,
      id,
      serverId,
      body: `body ${id}`,
      mentions: { state: "known" as const, userIds: [], self: false, all: false, source: null },
      ...extra,
    }) as NativeMessage;
  value.store.set("kept", text("kept", "10"));
  value.store.set("own", text("own", "11", { direction: "outgoing", senderId: "self" }));
  value.store.set("command", text("command", "12", { body: "/status" }));
  value.store.set("recalled", text("recalled", "13"));
  value.store.set(
    "quoting",
    text("quoting", "14", { type: 49, appMessageType: 57, quote: { serverId: "13", type: 1, state: "embedded", embeddedText: "recalled words" } as any }),
  );
  value.add("2", text("waiting", "15"));
  await acceptNativeEvent(value.client, "a", value.state, {
    cursor: "3",
    kind: "message.recalled",
    createdAt: new Date().toISOString(),
    data: { threadId: "r@chatroom", serverId: "13", observedAt: new Date().toISOString(), origin: "live" },
  });
  const trigger = value.add("4", text("trigger", "16", { mentions: { state: "known", userIds: [], self: true, all: false, source: null } }));
  const history = await readNativeGroupHistory({
    client: value.client,
    state: value.state,
    message: trigger,
    limit: 50,
    isCommand: (message) => message.body === "/status",
  });
  assert.deepEqual(
    history.map((message) => message.id),
    ["kept", "quoting"],
  );
  assert.equal(history[1].quote, undefined);
  assert.equal(history[1].body, "body quoting");
  assert.deepEqual(
    (await readNativeGroupHistory({ client: value.client, state: value.state, message: trigger, limit: 1, isCommand: () => false })).map(
      (message) => message.id,
    ),
    ["quoting"],
  );
  // A mention older than the boundary already had its context offered to a later turn.
  value.state.beginDispatch("trigger", { messageIds: ["trigger"], assets: [] } as any, { boundary: { createdAt: trigger.createdAt } });
  assert.deepEqual(
    await readNativeGroupHistory({ client: value.client, state: value.state, message: value.store.get("waiting")!, limit: 50, isCommand: () => false }),
    [],
  );
});
test("group context without a boundary is bounded by the history limit and by the boundary time", async (t) => {
  const value = fixture(t, { group: true });
  value.state.finish("m1");
  const at = (id: string, second: number) =>
    ({ ...value.message, id, serverId: String(100 + second), createdAt: `2026-10-20T12:00:${String(second).padStart(2, "0")}Z` }) as NativeMessage;
  for (const second of [1, 2, 3]) value.store.set(`h${second}`, at(`h${second}`, second));
  const trigger = value.add("2", at("trigger", 9));
  assert.deepEqual(
    (await readNativeGroupHistory({ client: value.client, state: value.state, message: trigger, limit: 50, isCommand: () => false })).map((m) => m.id),
    ["m1", "h1", "h2", "h3"],
  );
  assert.deepEqual(
    (await readNativeGroupHistory({ client: value.client, state: value.state, message: trigger, limit: 2, isCommand: () => false })).map((m) => m.id),
    ["h2", "h3"],
  );
  // A boundary whose message is gone from the profile still stops at its time.
  value.state.accept("3", at("gone", 2), "live");
  value.state.beginDispatch("gone", { messageIds: ["gone"], assets: [] } as any, { boundary: { createdAt: "2026-10-20T12:00:02Z" } });
  const later = value.add("4", at("later", 10));
  assert.deepEqual(
    (await readNativeGroupHistory({ client: value.client, state: value.state, message: later, limit: 50, isCommand: () => false })).map((m) => m.id),
    ["h2", "h3"],
  );
});
