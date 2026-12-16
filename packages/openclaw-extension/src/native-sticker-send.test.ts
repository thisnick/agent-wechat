import test from "node:test";
import assert from "node:assert/strict";
import { handleNativeStickerAction } from "./native-sticker-send.ts";
import { wechatMediaActions } from "./outbound-options.ts";

function fixture() {
  const cfg: any = {
    channels: {
      "agent-wechat": {
        enabled: true,
        native: { mode: "external", endpoint: "http://127.0.0.1:6174", accountId: "a", token: "fixture-secret", consumerStateDir: "/private/fixture" },
      },
    },
  };
  let sends = 0;
  const keys: string[] = [];
  const ctx: any = {
    action: "sticker",
    channel: "agent-wechat",
    cfg,
    senderIsOwner: true,
    params: { to: "wxid_peer", stickerId: ["a".repeat(32)], idempotencyKey: "host-key" },
    onPlatformSendDispatch: async () => {},
    assertDirectAdapterHandoff: () => {},
  };
  const client: any = {
    sendSticker: async (_account: string, request: any, key: string) => {
      sends++;
      keys.push(key);
      assert.deepEqual(request, { kind: "sticker", threadId: "wxid_peer", source: { kind: "saved", stickerId: "a".repeat(32) } });
      return { id: "job", accountId: "a", threadId: "wxid_peer", kind: "sticker_send", state: "queued", result: {} };
    },
  };
  return { ctx, client, keys, sends: () => sends, run: () => handleNativeStickerAction(ctx, { host: async () => ({ client }) as any }) };
}
test("only the owner discovers standard sticker sends; management remains separate", () => {
  const f = fixture();
  assert.deepEqual(wechatMediaActions.describeMessageTool({ cfg: f.ctx.cfg } as any)?.actions, ["send"]);
  assert.deepEqual(wechatMediaActions.describeMessageTool({ cfg: f.ctx.cfg, senderIsOwner: true } as any)?.actions, ["send", "sticker"]);
});
test("pending native jobs are not delivered-message facts and retries keep their bounded key", async () => {
  const f = fixture();
  f.ctx.params.idempotencyKey = "host:" + "x".repeat(1000);
  const result = await f.run();
  await f.run();
  assert.ok("status" in result.details && "job" in result.details);
  assert.equal(result.details.status, "pending");
  assert.equal(result.details.job.id, "job");
  assert.equal(Object.hasOwn(result.details, "messageId"), false);
  assert.equal(f.keys[0], f.keys[1]);
  assert.equal(f.keys[0].length, 64);
});
test("dry runs, delegated identities and lost authority never submit", async () => {
  const f = fixture();
  f.ctx.dryRun = true;
  await f.run();
  assert.equal(f.sends(), 0);
  f.ctx.dryRun = false;
  f.ctx.senderIsOwner = false;
  await assert.rejects(f.run(), /owner/);
  f.ctx.senderIsOwner = true;
  f.ctx.assertDirectAdapterHandoff = undefined;
  await assert.rejects(f.run(), /authority/);
  f.ctx.assertDirectAdapterHandoff = () => {
    throw Error("superseded");
  };
  await assert.rejects(f.run(), /superseded/);
  assert.equal(f.sends(), 0);
});
test("unverified completed jobs retain inspection status without exposing a fabricated receipt", async () => {
  const f = fixture();
  f.client.sendSticker = async () => ({
    id: "job",
    accountId: "a",
    threadId: "wxid_peer",
    kind: "sticker_send",
    state: "available",
    result: { messageId: "wrong", serverMessageId: "42" },
  });
  f.client.message = async () => ({ id: "wrong", accountId: "other", threadId: "wxid_peer", direction: "outgoing", serverId: "42" });
  const result = await f.run();
  assert.ok("status" in result.details && "job" in result.details);
  assert.equal(result.details.status, "needs_review");
  assert.equal(Object.hasOwn(result.details.job, "result"), false);
  assert.equal(Object.hasOwn(result.details, "delivery"), false);
});
test("chat turns send without the scheduled dispatch hook; scheduled turns still call it first", async () => {
  // OpenClaw's message tool passes assertDirectAdapterHandoff on every turn and
  // onPlatformSendDispatch only on scheduled turns.
  const chat = fixture();
  let handoffs = 0;
  chat.ctx.onPlatformSendDispatch = undefined;
  chat.ctx.assertDirectAdapterHandoff = () => {
    handoffs++;
  };
  const result = await chat.run();
  assert.equal(chat.sends(), 1);
  assert.ok(handoffs > 0);
  assert.ok("status" in result.details);
  assert.equal(result.details.status, "pending");
  const scheduled = fixture();
  const order: string[] = [];
  scheduled.ctx.onPlatformSendDispatch = async () => {
    order.push("dispatch");
  };
  scheduled.client.sendSticker = async () => {
    order.push("send");
    return { id: "job", accountId: "a", threadId: "wxid_peer", kind: "sticker_send", state: "queued", result: {} };
  };
  await scheduled.run();
  assert.equal(order[0], "dispatch");
  assert.ok(order.includes("send"));
  const stale = fixture();
  stale.ctx.onPlatformSendDispatch = async () => {
    throw Error("scheduled run superseded");
  };
  await assert.rejects(stale.run(), /superseded/);
  assert.equal(stale.sends(), 0);
});

test("sticker action sends quoted Saved stickers, keeps stable keys, refuses unsafe targets and refuses text or media", async () => {
  type StickerFakeClient = Pick<import("@agent-wechat/shared").NativeWeChatClient, "message" | "sendSticker">;
  const original: import("@agent-wechat/shared").NativeMessage = {
    id: "msg_source",
    accountId: "a",
    threadId: "wxid_peer",
    serverId: "18446744073709551615",
    senderId: "wxid_peer",
    direction: "incoming",
    type: 1,
    body: "Original",
    createdAt: "2026-12-15T00:00:00Z",
    media: [],
    mentions: { state: "known", userIds: [], all: false, self: false, source: null },
    version: "1",
  };
  let hubMessage: import("@agent-wechat/shared").NativeMessage = original;
  const submitted: Array<{ request: import("@agent-wechat/shared").StickerSendRequest; key: string }> = [];
  const client: StickerFakeClient = {
    message: async (accountId, messageId) => {
      assert.equal(accountId, "a");
      assert.equal(messageId, original.id);
      return hubMessage;
    },
    sendSticker: async (_accountId, request, key) => {
      submitted.push({ request, key });
      const job: import("@agent-wechat/shared").MediaJob = {
        id: "job_quoted_sticker",
        accountId: "a",
        kind: "sticker_send",
        state: "queued",
        phase: "queued",
        attempts: 0,
        cancelRequested: false,
        retryable: false,
        reason: null,
        assetId: null,
        sourceId: null,
        threadId: request.threadId,
        serverMessageId: null,
        completedBytes: 0,
        totalBytes: null,
        result: {},
        createdAt: "2026-12-15T00:00:00Z",
        updatedAt: "2026-12-15T00:00:00Z",
      };
      return job;
    },
  };
  const { nativeSourceMessageSid } = await import("./native-prepared-boundary.ts");
  const base = fixture();
  const runWith = (params: Record<string, unknown>, dryRun = false) =>
    handleNativeStickerAction(
      { ...base.ctx, dryRun, params: { to: "wxid_peer", stickerId: ["a".repeat(32)], idempotencyKey: "quoted-sticker-key", ...params } },
      { host: async () => ({ client }) as unknown as Awaited<ReturnType<typeof import("./native-host.ts").ensureNativeHost>> },
    );

  // 1. Plain stored message ID and qualified host source ID both attach quote and reuse the exact key on retry.
  const first = await runWith({ replyTo: original.id });
  const retry = await runWith({ replyTo: nativeSourceMessageSid(original) });
  assert.ok("status" in first.details && first.details.status === "pending");
  assert.ok("status" in retry.details && retry.details.status === "pending");
  assert.equal(submitted.length, 2);
  assert.deepEqual(submitted[0].request, {
    kind: "sticker",
    threadId: "wxid_peer",
    source: { kind: "saved", stickerId: "a".repeat(32) },
    quote: { messageId: original.id, serverId: original.serverId },
  });
  assert.deepEqual(submitted[1].request, submitted[0].request);
  assert.equal(submitted[1].key, submitted[0].key);

  // 2. Dry run surfaces replyToId without submitting.
  const dry = await runWith({ replyTo: original.id }, true);
  assert.deepEqual(dry.details, { dryRun: true, accountId: "a", to: "wxid_peer", stickerId: "a".repeat(32), replyToId: original.id });
  assert.equal(submitted.length, 2);

  // 3. Recalled and foreign-chat targets refuse before sendSticker.
  hubMessage = { ...original, recall: { observedAt: "2026-12-15T00:01:00Z", replacementText: "Recalled" } };
  await assert.rejects(runWith({ replyTo: original.id }), /recalled/);
  hubMessage = { ...original, threadId: "other_peer" };
  await assert.rejects(runWith({ replyTo: original.id }), /unavailable or outside/);
  hubMessage = original;

  // 4. Combining a sticker reply with text, media or invalid replyTo refuses before sendSticker.
  for (const bad of [
    { replyTo: original.id, message: "caption" },
    { replyTo: original.id, media: "/fixture/photo.jpg" },
    { replyTo: original.id, mediaUrl: "/fixture/photo.jpg" },
    { replyTo: original.id, mediaUrls: ["/fixture/photo.jpg"] },
    { replyTo: original.id, channelData: { "agent-wechat": { videoQuality: "normal" } } },
    { replyTo: "" },
    { replyTo: ".." },
    { replyTo: "bad\nID" },
  ]) {
    await assert.rejects(runWith(bad), /separately from text, media|exact stored/);
  }
  assert.equal(submitted.length, 2);

  // 5. Owner schema uses one shared replyTo entry for send+sticker without duplicating properties or leaking sticker to non-owners.
  const nonOwnerDiscovery = wechatMediaActions.describeMessageTool({ cfg: base.ctx.cfg } as Parameters<typeof wechatMediaActions.describeMessageTool>[0]);
  assert.ok(nonOwnerDiscovery?.schema && !Array.isArray(nonOwnerDiscovery.schema));
  const nonOwnerReplyDesc = String((nonOwnerDiscovery.schema.properties.replyTo as { description?: string }).description);
  assert.ok(!nonOwnerReplyDesc.includes("Text replies only"));
  assert.ok(!nonOwnerReplyDesc.includes("Saved sticker"));
  assert.ok(nonOwnerReplyDesc.includes("voice note"));
  assert.ok(nonOwnerReplyDesc.includes("For file attachments, include text to carry the quote."));

  const ownerDiscovery = wechatMediaActions.describeMessageTool({ cfg: base.ctx.cfg, senderIsOwner: true } as Parameters<
    typeof wechatMediaActions.describeMessageTool
  >[0]);
  assert.ok(ownerDiscovery && Array.isArray(ownerDiscovery.schema));
  const replyEntries = ownerDiscovery.schema.filter((entry) => "replyTo" in entry.properties);
  assert.equal(replyEntries.length, 1, "replyTo must appear once so OpenClaw schema merging cannot overwrite it");
  assert.deepEqual(replyEntries[0].actions, ["send", "sticker"]);
  const ownerReplyDesc = String((replyEntries[0].properties.replyTo as { description?: string }).description);
  assert.ok(ownerReplyDesc.includes("photo, video, voice note, photo/video batch and Saved sticker"));
});
