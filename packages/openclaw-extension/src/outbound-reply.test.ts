import { createHash } from "node:crypto";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { createChannelMessageAdapterFromOutbound } from "openclaw/plugin-sdk/channel-outbound";
import {
  NativeApiError,
  type MediaBatchResult,
  type MediaBatchSendRequest,
  type MediaJob,
  type MediaSendRequest,
  type NativeMessage,
  type NativeSendIntent,
  type QuoteSendReference,
} from "@agent-wechat/shared";
import { createWeChatMediaHandlers, wechatMediaActions } from "./outbound-options.ts";
import { sendWeChatMedia, sendWeChatMediaBatch } from "./outbound-media.ts";
import { NativeMediaJobInspectionError } from "./native-media-send.ts";
import { stopNativeHost } from "./native-host.ts";
import { nativeReplyMessageId, nativeReplyReference, parseWeChatReplyTo } from "./outbound-reply.ts";
import { nativeSourceMessageSid } from "./native-prepared-boundary.ts";
import { nativeOutboundKey } from "./native-send-key.ts";

const original = {
  id: "msg_source",
  accountId: "account",
  threadId: "g@chatroom",
  serverId: "18446744073709551615",
  senderId: "wxid_member",
  direction: "incoming",
  type: 1,
  body: "Original",
} as NativeMessage;

test("reply references use exact stored identities and decimal server IDs without number conversion", () => {
  assert.equal(parseWeChatReplyTo(null), undefined);
  for (const value of ["", ".", "..", 42, "bad\nID", "x".repeat(4097)]) assert.throws(() => parseWeChatReplyTo(value), /exact stored/);
  assert.deepEqual(nativeReplyReference(original, "account", "g@chatroom", "msg_source"), { messageId: "msg_source", serverId: "18446744073709551615" });
  const sourceId = nativeSourceMessageSid(original);
  assert.equal(nativeReplyMessageId(sourceId, "account"), original.id);
  assert.deepEqual(nativeReplyReference(original, "account", "g@chatroom", sourceId), { messageId: original.id, serverId: original.serverId });
  assert.throws(() => nativeReplyMessageId(sourceId, "other-account"), /invalid for this account/);
  assert.throws(() => nativeReplyMessageId("wechat-native:account:msg_source:invalid", "account"), /invalid for this account/);
  assert.throws(() => nativeReplyReference({ ...original, serverId: "42" }, "account", "g@chatroom", sourceId), /unavailable or outside/);
  for (const change of [
    { id: "other" },
    { accountId: "other" },
    { threadId: "other@chatroom" },
    { serverId: null },
    { serverId: "0" },
    { serverId: "18446744073709551616" },
  ]) {
    assert.throws(() => nativeReplyReference({ ...original, ...change }, "account", "g@chatroom", "msg_source"), /unavailable or outside/);
  }
});

test("tool, outbound and queued adapter paths retain replyTo and the same send key", async () => {
  const calls: any[][] = [];
  const handlers = createWeChatMediaHandlers((async (...args: any[]) => {
    calls.push(args);
    return { messageId: "sent", meta: { outcome: "sent" } };
  }) as typeof sendWeChatMedia);
  const adapter = createChannelMessageAdapterFromOutbound({ id: "agent-wechat", outbound: handlers });
  const payload = { text: "Agreed", replyToId: original.id };
  assert.equal(wechatMediaActions.prepareSendPayload!({ ctx: { params: {} } as any, to: "g@chatroom", payload }), payload);
  const ctx = { cfg: {}, to: "g@chatroom", text: payload.text, deliveryQueueId: "reply-queue", payload };
  await handlers.sendPayload(ctx);
  await adapter.send!.text!({ ...ctx, replyToId: original.id });
  await adapter.send!.payload!({ ...ctx, payload: JSON.parse(JSON.stringify(payload)) });
  assert.equal(calls.length, 3);
  for (const call of calls) {
    assert.deepEqual(call[6], { forceDocument: undefined, replyToId: original.id });
    assert.equal(call[5], nativeOutboundKey("reply-queue"));
  }
});

test("invalid and non-quotable attachment replies fail at every adapter boundary before dispatch", async () => {
  let sends = 0;
  const handlers = createWeChatMediaHandlers((async () => {
    sends++;
    assert.fail("must not send");
  }) as typeof sendWeChatMedia);
  for (const extra of [
    { text: " " },
    { replyToId: "" },
    { audioAsVoice: true },
    { forceDocument: true },
    { channelData: { "agent-wechat": { videoQuality: "normal" } } },
    { text: "", mediaUrl: "/fixture/file.pdf" },
    { text: " ", mediaUrls: ["/fixture/file.pdf"] },
    { text: "", mediaUrl: "/fixture/photo.jpg", forceDocument: true },
    { text: "", mediaUrl: "/fixture/audio.wav" },
    { text: "", mediaUrls: ["/fixture/photo.jpg", "/fixture/file.pdf"] },
  ]) {
    const payload = { text: "Reply", replyToId: original.id, ...extra };
    const ctx = { cfg: {}, to: "g@chatroom", text: payload.text, ...extra, payload };
    assert.throws(
      () => wechatMediaActions.prepareSendPayload!({ ctx: { params: extra } as any, to: ctx.to, payload }),
      /WeChat (quoted|file) replies|WeChat media options|exact stored/,
    );
    await assert.rejects(handlers.sendText(ctx), /WeChat (quoted|file) replies|WeChat media options|exact stored/);
    await assert.rejects(handlers.sendPayload(ctx), /WeChat (quoted|file) replies|WeChat media options|exact stored/);
    await assert.rejects(handlers.sendMedia(ctx), /WeChat (quoted|file) replies|WeChat media options|exact stored/);
  }
  const prepareSendPayload = wechatMediaActions.prepareSendPayload;
  assert.ok(prepareSendPayload);
  for (const voicePayload of [
    { text: "", mediaUrl: "/fixture/speech.opus", audioAsVoice: true, replyToId: original.id },
    { text: "", mediaUrls: ["/fixture/a.opus", "/fixture/b.opus"], audioAsVoice: true, replyToId: original.id },
  ]) {
    const args = { ctx: { params: {} }, to: "g@chatroom", payload: voicePayload } as Parameters<typeof prepareSendPayload>[0];
    assert.equal(prepareSendPayload(args), voicePayload);
  }
  assert.equal(sends, 0);
});

test("real SDK submits quote identities and refuses unsafe targets without a plain-text fallback", async (t) => {
  await stopNativeHost();
  t.after(stopNativeHost);
  const cfg = {
    channels: {
      "agent-wechat": {
        enabled: true,
        backend: "native",
        native: {
          mode: "external",
          accountId: "account",
          endpoint: "http://127.0.0.1:6174",
          token: "synthetic-reply-token-".repeat(3),
          consumerStateDir: "/unused/synthetic",
        },
      },
    },
  };
  const submissions: any[] = [];
  let source: any = original,
    sourceMissing = false,
    rejectQuote = false,
    loseResponse = false;
  let recoveries = 0,
    dispatches = 0;
  const send = {
    id: "send_reply",
    accountId: "account",
    destination: "g@chatroom",
    state: "accepted",
    localMessageId: "msg_reply",
    serverId: "9007199254740999",
  };
  t.mock.method(globalThis, "fetch", async (url: URL, init: RequestInit) => {
    const path = url.pathname;
    if (path === "/v1/status")
      return Response.json({
        version: {
          product: "agent-wechat",
          backend: "native",
          version: "1.0.0",
          apiVersion: 1,
          capabilities: ["serve", "events", "profile-read", "text-send", "native-login"],
        },
      });
    if (path.endsWith("/messages/msg_source")) return sourceMissing ? Response.json({ error: { code: "not_found" } }, { status: 404 }) : Response.json(source);
    if (path.endsWith("/messages/msg_reply"))
      return Response.json({ id: "msg_reply", accountId: "account", threadId: "g@chatroom", direction: "outgoing", serverId: send.serverId });
    if (path.endsWith("/sends/by-idempotency-key")) {
      recoveries++;
      assert.equal(url.searchParams.get("key"), "retained-reply-key");
      return Response.json(send);
    }
    if (path.endsWith("/sends") && init.method === "POST") {
      submissions.push({ body: JSON.parse(init.body as string), key: new Headers(init.headers).get("Idempotency-Key") });
      if (loseResponse) throw Error("synthetic lost response");
      return rejectQuote ? Response.json({ error: { code: "unsupported_quote_target" } }, { status: 400 }) : Response.json(send);
    }
    assert.fail(`Unexpected synthetic path: ${path}`);
  });
  const sendReply = (replyToId = original.id) =>
    sendWeChatMedia(cfg, "g@chatroom", "Agreed", undefined, false, "retained-reply-key", { replyToId }, async () => {
      dispatches++;
    });
  assert.equal((await sendReply()).messageId, "msg_reply");
  assert.deepEqual(submissions, [
    {
      key: "retained-reply-key",
      body: { kind: "text", threadId: "g@chatroom", text: "Agreed", quote: { messageId: original.id, serverId: original.serverId } },
    },
  ]);
  assert.equal((await sendReply(nativeSourceMessageSid(original))).messageId, "msg_reply");
  assert.deepEqual(submissions[1], submissions[0]);
  for (const change of [
    { accountId: "other" },
    { threadId: "other@chatroom" },
    { id: "other" },
    { serverId: null },
    { recall: { replacementText: "Recalled" } },
  ]) {
    source = { ...original, ...change };
    await assert.rejects(sendReply(), /WeChat reply target|recalled|Invalid native message identity/);
  }
  source = original;
  sourceMissing = true;
  await assert.rejects(sendReply(), (error) => error instanceof NativeApiError && error.code === "not_found");
  sourceMissing = false;
  assert.equal(submissions.length, 2);
  assert.equal(dispatches, 2);
  rejectQuote = true;
  await assert.rejects(sendReply(), (error) => error instanceof NativeApiError && error.code === "unsupported_quote_target");
  assert.equal(submissions.length, 3);
  assert.equal(recoveries, 0);
  rejectQuote = false;
  loseResponse = true;
  assert.equal((await sendReply()).messageId, "msg_reply");
  assert.equal(submissions.length, 4);
  assert.equal(recoveries, 1);
  assert.ok(submissions.every((item) => item.body.quote.messageId === original.id && item.key === "retained-reply-key"));
  for (const mentions of [{ userIds: ["wxid_member"] }, { all: true }]) {
    const delivered = await sendWeChatMedia(cfg, "g@chatroom", "Agreed", undefined, false, "retained-reply-key", { replyToId: original.id, mentions });
    assert.equal(delivered.messageId, "msg_reply");
    assert.deepEqual(submissions.at(-1), {
      key: "retained-reply-key",
      body: {
        kind: "text",
        threadId: "g@chatroom",
        text: "Agreed",
        quote: { messageId: original.id, serverId: original.serverId },
        mentions,
      },
    });
  }
  assert.equal(recoveries, 3, "combined sends recover the same key after a lost POST response");
});

type PostedSendRecord = {
  key: string | null;
  body: MediaSendRequest | MediaBatchSendRequest | { kind?: "text"; threadId: string; text: string; quote?: QuoteSendReference };
};

function mediaBody(entry: PostedSendRecord): MediaSendRequest {
  assert.ok("sourceId" in entry.body, "expected a media send request");
  return entry.body;
}

function makeMediaJob(overrides: Partial<MediaJob>): MediaJob {
  return {
    id: "job_media",
    accountId: "account",
    kind: "send",
    state: "accepted",
    phase: "completed",
    attempts: 1,
    cancelRequested: false,
    retryable: false,
    reason: null,
    assetId: null,
    sourceId: "src_1",
    threadId: "wxid_peer",
    serverMessageId: "9007199254741001",
    completedBytes: 16,
    totalBytes: 16,
    result: { messageIds: ["msg_media_1"] },
    createdAt: "2026-12-15T00:00:00Z",
    updatedAt: "2026-12-15T00:00:01Z",
    ...overrides,
  };
}

function makeBatchResult(items: MediaBatchResult["items"]): MediaBatchResult {
  return {
    messageIds: items.flatMap((item) => (item.messageId ? [item.messageId] : [])),
    mediaGroup: null,
    items,
  };
}

function makeNativeCfg() {
  return {
    channels: {
      "agent-wechat": {
        enabled: true,
        backend: "native",
        native: {
          mode: "external",
          accountId: "account",
          endpoint: "http://127.0.0.1:6174",
          token: "synthetic-media-reply-token-".repeat(2),
          consumerStateDir: "/unused/synthetic",
        },
      },
    },
  };
}

test("photo, video and photo/video batch replies put quote on media send and leave text unquoted", async (t) => {
  await stopNativeHost();
  t.after(stopNativeHost);
  const dir = await mkdtemp(join(tmpdir(), "wechat-media-reply-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const photo = join(dir, "photo.jpg");
  const photo2 = join(dir, "second.png");
  const video = join(dir, "clip.mp4");
  await writeFile(photo, Buffer.from("synthetic-jpeg-bytes"));
  await writeFile(photo2, Buffer.from("synthetic-png-bytes"));
  await writeFile(video, Buffer.from("synthetic-mp4-bytes"));

  const dmOriginal: NativeMessage = { ...original, threadId: "wxid_peer" };
  let sourceMessage: NativeMessage = dmOriginal;
  let uploadSeq = 0;
  let batchState: MediaJob["state"] = "accepted";
  let batchMissingReceipt = false;
  let cachedBatchJob: MediaJob | undefined;
  const submissions: PostedSendRecord[] = [];
  const typingCalls: Array<{ active: boolean; mode?: string }> = [];
  const storedMessages = new Map<string, NativeMessage>([
    [dmOriginal.id, dmOriginal],
    ["msg_media_1", { ...dmOriginal, id: "msg_media_1", direction: "outgoing", type: 3, serverId: "9007199254741001" }],
    ["msg_batch_1", { ...dmOriginal, id: "msg_batch_1", direction: "outgoing", type: 3, serverId: "9007199254741011" }],
    ["msg_batch_2", { ...dmOriginal, id: "msg_batch_2", direction: "outgoing", type: 43, serverId: "9007199254741012" }],
  ]);

  t.mock.method(globalThis, "fetch", async (input: URL | string, init?: RequestInit) => {
    const url = input instanceof URL ? input : new URL(input);
    const path = url.pathname;
    if (path === "/v1/status") {
      return Response.json({
        version: {
          product: "agent-wechat",
          backend: "native",
          version: "1.0.0",
          apiVersion: 1,
          capabilities: ["serve", "events", "profile-read", "text-send", "native-login"],
        },
      });
    }
    if (path.endsWith("/typing") && init?.method === "PUT") {
      const body = JSON.parse(String(init.body)) as { active: boolean; mode?: string };
      typingCalls.push({ active: body.active, mode: body.mode });
      return Response.json({ threadId: "wxid_peer", active: body.active, mode: body.mode ?? "typing", delivered: true, status: "sent" });
    }
    if (path.endsWith("/uploads") && init?.method === "POST") {
      uploadSeq++;
      return Response.json({ id: `src_${uploadSeq}`, byteLength: 20, sha256: "0".repeat(64) }, { status: 201 });
    }
    if (path.includes("/messages/")) {
      const id = decodeURIComponent(path.slice(path.lastIndexOf("/") + 1));
      if (id === dmOriginal.id) return Response.json(sourceMessage);
      const found = storedMessages.get(id);
      if (found) return Response.json(found);
      return Response.json({ error: { code: "not_found" } }, { status: 404 });
    }
    if (path.endsWith("/sends") && init?.method === "POST") {
      const key = new Headers(init.headers).get("Idempotency-Key");
      const body = JSON.parse(String(init.body)) as PostedSendRecord["body"];
      submissions.push({ key, body });
      if ("kind" in body && body.kind === "media_batch") {
        if (cachedBatchJob && key === nativeOutboundKey("batch-queue", 0, 0)) {
          return Response.json(cachedBatchJob, { status: 202 });
        }
        const batchResult = makeBatchResult(
          body.items.map((item, index) => ({
            index,
            kind: item.kind,
            sourceId: item.sourceId,
            jobId: `child_${index}`,
            state: batchState === "accepted" ? "accepted" : index === 0 ? "accepted" : "failed",
            serverMessageId: index === 0 ? "9007199254741011" : "9007199254741012",
            messageId: batchMissingReceipt && index === 1 ? null : `msg_batch_${index + 1}`,
            reason: batchState === "accepted" ? null : "send_failed",
            retryable: false,
          })),
        );
        const job = makeMediaJob({
          id: "job_batch_1",
          kind: "send_batch",
          state: batchState,
          sourceId: null,
          serverMessageId: null,
          result: batchResult,
        });
        if (batchState === "accepted" && !batchMissingReceipt) cachedBatchJob = job;
        return Response.json(job, { status: 202 });
      }
      if ("sourceId" in body) {
        return Response.json(makeMediaJob({ sourceId: body.sourceId }), { status: 202 });
      }
      const textIntent: NativeSendIntent = {
        id: "send_caption",
        accountId: "account",
        destination: body.threadId,
        state: "accepted",
        clientId: "cid_caption",
        localMessageId: "msg_caption",
        serverId: "9007199254741099",
        errorCode: null,
        createdAt: "2026-12-15T00:00:00Z",
      };
      return Response.json(textIntent, { status: 202 });
    }
    assert.fail(`Unexpected request ${init?.method ?? "GET"} ${path}`);
  });

  const cfg = makeNativeCfg();
  const expectedQuote: QuoteSendReference = { messageId: dmOriginal.id, serverId: dmOriginal.serverId ?? "" };

  // 1. Single photo reply without text.
  const photoOnly = await sendWeChatMedia(cfg, "wxid_peer", "", photo, false, "photo-reply-key", { replyToId: dmOriginal.id });
  assert.equal(photoOnly.messageId, "msg_media_1");
  assert.equal(submissions.length, 1);
  assert.deepEqual(submissions[0], {
    key: "photo-reply-key",
    body: {
      threadId: "wxid_peer",
      kind: "image",
      sourceId: "src_1",
      standardSourceId: null,
      thumbnailSourceId: null,
      playSeconds: null,
      durationMs: null,
      imageQuality: "original",
      quote: expectedQuote,
    },
  });
  assert.deepEqual(typingCalls, [
    { active: true, mode: "typing" },
    { active: false, mode: "typing" },
  ]);

  // 2. Single video reply with videoQuality and caption text -> quote on video, plain unquoted text.
  submissions.length = 0;
  const videoWithText = await sendWeChatMedia(cfg, "wxid_peer", "Check this clip", video, false, "video-reply-key", {
    replyToId: dmOriginal.id,
    videoQuality: "original",
  });
  assert.equal(videoWithText.messageId, "msg_media_1");
  assert.equal(submissions.length, 2);
  assert.equal((submissions[0].body as MediaSendRequest).kind, "video");
  assert.equal((submissions[0].body as MediaSendRequest).videoQuality, "original");
  assert.deepEqual((submissions[0].body as MediaSendRequest).quote, expectedQuote);
  assert.equal(submissions[1].key, createHash("sha256").update("video-reply-key\0caption").digest("hex"));
  assert.deepEqual(submissions[1].body, { threadId: "wxid_peer", text: "Check this clip" });

  // 3. Multi-item photo/video batch reply via outbound handler -> single media_batch with quote, unquoted text.
  submissions.length = 0;
  const handlers = createWeChatMediaHandlers();
  const batchDelivery = await handlers.sendPayload({
    cfg,
    to: "wxid_peer",
    text: "Both items",
    deliveryQueueId: "batch-queue",
    payload: { text: "Both items", mediaUrls: [photo, video], replyToId: dmOriginal.id },
  });
  assert.equal(batchDelivery.messageId, "msg_batch_1");
  assert.equal(batchDelivery.meta.receiptState, "verified");
  assert.equal(submissions.length, 2);
  const batchKey = nativeOutboundKey("batch-queue", 0, 0);
  assert.equal(submissions[0].key, batchKey);
  const batchBody = submissions[0].body as MediaBatchSendRequest;
  assert.equal(batchBody.kind, "media_batch");
  assert.deepEqual(batchBody.quote, expectedQuote);
  assert.deepEqual(
    batchBody.items.map((item) => ({ kind: item.kind, imageQuality: item.imageQuality, videoQuality: item.videoQuality })),
    [
      { kind: "image", imageQuality: "original", videoQuality: undefined },
      { kind: "video", imageQuality: undefined, videoQuality: "normal" },
    ],
  );
  assert.equal(submissions[1].key, createHash("sha256").update(`${batchKey}\0caption`).digest("hex"));
  assert.deepEqual(submissions[1].body, { threadId: "wxid_peer", text: "Both items" });

  // 4. Retrying the batch with the same queue ID reuses the exact key and verifies cached job receipts even with new upload IDs.
  submissions.length = 0;
  const retriedBatch = await handlers.sendPayload({
    cfg,
    to: "wxid_peer",
    text: "",
    deliveryQueueId: "batch-queue",
    payload: { text: "", mediaUrls: [photo, video], replyToId: dmOriginal.id },
  });
  assert.equal(retriedBatch.messageId, "msg_batch_1");
  assert.equal(retriedBatch.meta.receiptState, "verified");
  assert.equal(submissions.length, 1);
  assert.equal(submissions[0].key, batchKey);

  // 5. Partial batch throws inspection error without sending caption text; accepted batch with missing receipt
  //    still sends follow-up text while reporting the media delivery as uncertain.
  submissions.length = 0;
  cachedBatchJob = undefined;
  batchState = "partial";
  await assert.rejects(
    sendWeChatMediaBatch(cfg, "wxid_peer", "Never sent on partial", [photo, photo2], "partial-batch-key", { replyToId: dmOriginal.id }),
    (error: unknown) => error instanceof NativeMediaJobInspectionError && error.retryable === false && error.state === "partial",
  );
  assert.equal(submissions.length, 1, "partial batch must not send follow-up text");

  submissions.length = 0;
  batchState = "accepted";
  batchMissingReceipt = true;
  const uncertainBatch = await sendWeChatMediaBatch(cfg, "wxid_peer", "Caption after uncertain batch", [photo, photo2], "uncertain-batch-key", {
    replyToId: dmOriginal.id,
  });
  assert.equal(uncertainBatch.messageId, "");
  assert.equal(uncertainBatch.meta.outcome, "unknown");
  assert.equal(uncertainBatch.meta.receiptState, "needs_review");
  assert.equal(uncertainBatch.meta.retryable, false);
  assert.equal(submissions.length, 2, "accepted batch with unconfirmed receipt must still send follow-up text");
  assert.equal(submissions[1].key, createHash("sha256").update("uncertain-batch-key\0caption").digest("hex"));
  assert.deepEqual(submissions[1].body, { threadId: "wxid_peer", text: "Caption after uncertain batch" });
  batchMissingReceipt = false;

  // 6. Ordinary sends without replyTo keep base sequential delivery (no media_batch, text right after item 0).
  submissions.length = 0;
  const plainPersisted: string[] = [];
  await handlers.sendPayload({
    cfg,
    to: "wxid_peer",
    text: "Ordinary caption",
    deliveryQueueId: "plain-multi-queue",
    payload: { text: "Ordinary caption", mediaUrls: [photo, photo2] },
    onDeliveryResult: (delivery) => {
      plainPersisted.push(delivery.messageId);
    },
  });
  assert.deepEqual(plainPersisted, ["msg_media_1", "msg_media_1"]);
  assert.equal(submissions.length, 3);
  assert.equal((submissions[0].body as MediaSendRequest).kind, "image");
  assert.equal((submissions[0].body as MediaSendRequest).quote, undefined);
  assert.equal(submissions[0].key, nativeOutboundKey("plain-multi-queue", 0, 0));
  assert.deepEqual(submissions[1].body, { threadId: "wxid_peer", text: "Ordinary caption" });
  assert.equal(
    submissions[1].key,
    createHash("sha256")
      .update(`${nativeOutboundKey("plain-multi-queue", 0, 0)}\0caption`)
      .digest("hex"),
  );
  assert.equal((submissions[2].body as MediaSendRequest).kind, "image");
  assert.equal((submissions[2].body as MediaSendRequest).quote, undefined);
  assert.equal(submissions[2].key, nativeOutboundKey("plain-multi-queue", 0, 1));

  // 7. Recalled target refuses photo, video and batch replies before upload, typing, or dispatch.
  submissions.length = 0;
  typingCalls.length = 0;
  const uploadsBeforeRecall = uploadSeq;
  let dispatches = 0;
  sourceMessage = { ...dmOriginal, recall: { observedAt: "2026-12-15T00:01:00Z", replacementText: "Recalled" } };
  await assert.rejects(
    sendWeChatMedia(cfg, "wxid_peer", "Hi", photo, false, "recalled-photo", { replyToId: dmOriginal.id }, async () => {
      dispatches++;
    }),
    /recalled/,
  );
  await assert.rejects(
    sendWeChatMediaBatch(cfg, "wxid_peer", "", [photo, video], "recalled-batch", { replyToId: dmOriginal.id }, async () => {
      dispatches++;
    }),
    /recalled/,
  );
  assert.equal(submissions.length, 0);
  assert.equal(typingCalls.length, 0);
  assert.equal(uploadSeq, uploadsBeforeRecall);
  assert.equal(dispatches, 0);
});

test("voice replies quote directly and file replies quote accompanying text", async (t) => {
  await stopNativeHost();
  t.after(stopNativeHost);
  const dir = await mkdtemp(join(tmpdir(), "wechat-file-voice-reply-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const pdf = join(dir, "report.pdf");
  const photo = join(dir, "photo.jpg");
  const voice = join(dir, "note.opus");
  const voice2 = join(dir, "part2.opus");
  await writeFile(pdf, Buffer.from("%PDF-1.4 synthetic"));
  await writeFile(photo, Buffer.from("synthetic-jpeg"));
  await writeFile(voice, Buffer.from("OggS synthetic"));
  await writeFile(voice2, Buffer.from("OggS synthetic 2"));

  const dmOriginal: NativeMessage = { ...original, threadId: "wxid_peer" };
  let sourceMessage: NativeMessage = dmOriginal;
  let uploadSeq = 0;
  let partialVoice = false;
  let dropFirstFileReceipt = false;
  const submissions: PostedSendRecord[] = [];
  const typingCalls: Array<{ active: boolean; mode?: string }> = [];

  t.mock.method(globalThis, "fetch", async (input: URL | string, init?: RequestInit) => {
    const url = input instanceof URL ? input : new URL(input);
    const path = url.pathname;
    if (url.hostname === "example.invalid") {
      return new Response(Buffer.from("%PDF-1.4 remote"), {
        headers: { "content-type": "application/pdf", "content-length": String(Buffer.byteLength("%PDF-1.4 remote")) },
      });
    }
    if (path === "/v1/status") {
      return Response.json({
        version: {
          product: "agent-wechat",
          backend: "native",
          version: "1.0.0",
          apiVersion: 1,
          capabilities: ["serve", "events", "profile-read", "text-send", "native-login"],
        },
      });
    }
    if (path.endsWith("/typing") && init?.method === "PUT") {
      const body = JSON.parse(String(init.body)) as { active: boolean; mode?: string };
      typingCalls.push({ active: body.active, mode: body.mode });
      return Response.json({ threadId: "wxid_peer", active: body.active, mode: body.mode ?? "typing", delivered: true, status: "sent" });
    }
    if (path.endsWith("/uploads") && init?.method === "POST") {
      uploadSeq++;
      return Response.json({ id: `src_${uploadSeq}`, byteLength: 16, sha256: "0".repeat(64) }, { status: 201 });
    }
    if (path.endsWith(`/messages/${dmOriginal.id}`)) return Response.json(sourceMessage);
    if (path.endsWith("/messages/msg_media_1")) {
      return Response.json({ ...dmOriginal, id: "msg_media_1", direction: "outgoing", type: 49, serverId: "9007199254741001" });
    }
    if (path.endsWith("/sends") && init?.method === "POST") {
      const key = new Headers(init.headers).get("Idempotency-Key");
      const body = JSON.parse(String(init.body)) as PostedSendRecord["body"];
      submissions.push({ key, body });
      if ("sourceId" in body) {
        if (dropFirstFileReceipt && body.kind === "file") {
          dropFirstFileReceipt = false;
          return Response.json(makeMediaJob({ sourceId: body.sourceId, result: { profileProjection: "unknown" } }), { status: 202 });
        }
        return Response.json(
          makeMediaJob({
            sourceId: body.sourceId,
            result:
              body.kind === "voice"
                ? {
                    messageIds: ["msg_media_1"],
                    chunks: partialVoice
                      ? [{ state: "accepted", serverMessageId: "9007199254741001" }, { state: "needs_review" }]
                      : [{ state: "accepted", serverMessageId: "9007199254741001" }],
                  }
                : { messageIds: ["msg_media_1"] },
          }),
          { status: 202 },
        );
      }
      const textIntent: NativeSendIntent = {
        id: "send_quoted_caption",
        accountId: "account",
        destination: body.threadId,
        state: "accepted",
        clientId: "cid_quoted_caption",
        localMessageId: "msg_caption",
        serverId: "9007199254741099",
        errorCode: null,
        createdAt: "2026-12-15T00:00:00Z",
      };
      return Response.json(textIntent, { status: 202 });
    }
    assert.fail(`Unexpected request ${init?.method ?? "GET"} ${path}`);
  });

  const cfg = makeNativeCfg();
  const expectedQuote: QuoteSendReference = { messageId: dmOriginal.id, serverId: dmOriginal.serverId ?? "" };
  const handlers = createWeChatMediaHandlers();

  // 1. Voice without text: voice carries quote directly with recording indicator, no text sent.
  typingCalls.length = 0;
  await sendWeChatMedia(cfg, "wxid_peer", "", voice, true, "voice-only-key", { replyToId: dmOriginal.id });
  assert.equal(submissions.length, 1);
  assert.equal((submissions[0].body as MediaSendRequest).kind, "voice");
  assert.deepEqual((submissions[0].body as MediaSendRequest).quote, expectedQuote);
  assert.deepEqual(typingCalls, [
    { active: true, mode: "recording" },
    { active: false, mode: "recording" },
  ]);

  // 2. Voice + text: voice carries quote directly, follow-up text is unquoted.
  submissions.length = 0;
  await sendWeChatMedia(cfg, "wxid_peer", "Voice summary", voice, true, "voice-text-key", { replyToId: dmOriginal.id });
  assert.equal(submissions.length, 2);
  assert.equal((submissions[0].body as MediaSendRequest).kind, "voice");
  assert.deepEqual((submissions[0].body as MediaSendRequest).quote, expectedQuote);
  assert.deepEqual(submissions[1].body, { threadId: "wxid_peer", text: "Voice summary" });

  // 3. Multi-voice reply (with and without text): sent sequentially, only the first voice carries quote, text unquoted.
  submissions.length = 0;
  const voicePersisted: string[] = [];
  await handlers.sendPayload({
    cfg,
    to: "wxid_peer",
    text: "Voice notes",
    deliveryQueueId: "multi-voice-queue",
    payload: { text: "Voice notes", mediaUrls: [voice, voice2], audioAsVoice: true, replyToId: dmOriginal.id },
    onDeliveryResult: (delivery) => {
      voicePersisted.push(delivery.messageId);
    },
  });
  assert.deepEqual(voicePersisted, ["msg_media_1", "msg_media_1"]);
  assert.equal(submissions.length, 3);
  assert.equal(mediaBody(submissions[0]).kind, "voice");
  assert.deepEqual(mediaBody(submissions[0]).quote, expectedQuote);
  assert.equal(submissions[0].key, nativeOutboundKey("multi-voice-queue", 0, 0));
  assert.equal(mediaBody(submissions[1]).kind, "voice");
  assert.equal(mediaBody(submissions[1]).quote, undefined);
  assert.equal(submissions[1].key, nativeOutboundKey("multi-voice-queue", 0, 1));
  assert.deepEqual(submissions[2].body, { threadId: "wxid_peer", text: "Voice notes" });

  submissions.length = 0;
  await handlers.sendPayload({
    cfg,
    to: "wxid_peer",
    text: "",
    deliveryQueueId: "multi-voice-no-text",
    payload: { text: "", mediaUrls: [voice, voice2], audioAsVoice: true, replyToId: dmOriginal.id },
  });
  assert.equal(submissions.length, 2);
  assert.deepEqual(mediaBody(submissions[0]).quote, expectedQuote);
  assert.equal(mediaBody(submissions[1]).quote, undefined);

  // 4. File + text: file is unquoted, text carries quote.
  submissions.length = 0;
  await sendWeChatMedia(cfg, "wxid_peer", "Here is the report", pdf, false, "file-text-key", { replyToId: dmOriginal.id });
  assert.equal(submissions.length, 2);
  assert.equal((submissions[0].body as MediaSendRequest).kind, "file");
  assert.equal((submissions[0].body as MediaSendRequest).quote, undefined);
  assert.equal(submissions[0].key, "file-text-key");
  assert.equal(submissions[1].key, createHash("sha256").update("file-text-key\0caption").digest("hex"));
  assert.deepEqual(submissions[1].body, { kind: "text", threadId: "wxid_peer", text: "Here is the report", quote: expectedQuote });

  // 5. Photo with forceDocument + text: sent as file unquoted, text carries quote.
  submissions.length = 0;
  await sendWeChatMedia(cfg, "wxid_peer", "Full file copy", photo, false, "doc-text-key", { replyToId: dmOriginal.id, forceDocument: true });
  assert.equal((submissions[0].body as MediaSendRequest).kind, "file");
  assert.equal((submissions[0].body as MediaSendRequest).quote, undefined);
  assert.deepEqual(submissions[1].body, { kind: "text", threadId: "wxid_peer", text: "Full file copy", quote: expectedQuote });

  // 6. Remote PDF without text fails before upload/send; remote PDF with text quotes text.
  submissions.length = 0;
  const uploadsBeforeRemote = uploadSeq;
  await assert.rejects(
    sendWeChatMedia(cfg, "wxid_peer", "", "https://example.invalid/asset", false, "remote-pdf-no-text", { replyToId: dmOriginal.id }),
    /WeChat file replies require message text/,
  );
  assert.equal(uploadSeq, uploadsBeforeRemote);
  assert.equal(submissions.length, 0);

  await sendWeChatMedia(cfg, "wxid_peer", "Remote doc", "https://example.invalid/asset", false, "remote-pdf-text", { replyToId: dmOriginal.id });
  assert.equal((submissions[0].body as MediaSendRequest).kind, "file");
  assert.equal((submissions[0].body as MediaSendRequest).quote, undefined);
  assert.deepEqual(submissions[1].body, { kind: "text", threadId: "wxid_peer", text: "Remote doc", quote: expectedQuote });

  // 7. Accepted voice with unconfirmed chunks still sends follow-up text while reporting media delivery as uncertain.
  submissions.length = 0;
  partialVoice = true;
  const uncertainVoice = await sendWeChatMedia(cfg, "wxid_peer", "Caption after accepted voice", voice, true, "voice-partial-key", {
    replyToId: dmOriginal.id,
  });
  assert.equal(uncertainVoice.messageId, "");
  assert.equal(uncertainVoice.meta.outcome, "unknown");
  assert.equal(uncertainVoice.meta.receiptState, "needs_review");
  assert.equal(submissions.length, 2, "accepted voice with unconfirmed receipt must still send follow-up text");
  assert.deepEqual((submissions[0].body as MediaSendRequest).quote, expectedQuote);
  assert.deepEqual(submissions[1].body, { threadId: "wxid_peer", text: "Caption after accepted voice" });
  partialVoice = false;

  // 8. Multi-file, uncertain-first-file, mixed photo+file, and remote PDF payloads via handlers.sendPayload send all
  //    attachments unquoted, preserve per-item queue keys and onDeliveryResult persistence, and quote text at the end.
  const pdf2 = join(dir, "appendix.pdf");
  await writeFile(pdf2, Buffer.from("%PDF-1.4 appendix"));

  submissions.length = 0;
  const persisted: string[] = [];
  dropFirstFileReceipt = true;
  const uncertainMultiDoc = await handlers.sendPayload({
    cfg,
    to: "wxid_peer",
    text: "Both reports",
    deliveryQueueId: "multi-doc-queue",
    payload: { text: "Both reports", mediaUrls: [pdf, pdf2], replyToId: dmOriginal.id },
    onDeliveryResult: (delivery) => {
      persisted.push(delivery.messageId);
    },
  });
  assert.equal(uncertainMultiDoc.meta.outcome, "unknown");
  assert.equal(uncertainMultiDoc.meta.receiptState, "needs_review");
  assert.equal(uncertainMultiDoc.meta.retryable, false);
  assert.deepEqual(persisted, ["", "msg_media_1"]);
  assert.equal(submissions.length, 3, "unconfirmed first file receipt must not drop remaining files or quoted text");
  assert.equal(submissions[0].key, nativeOutboundKey("multi-doc-queue", 0, 0));
  assert.equal(submissions[1].key, nativeOutboundKey("multi-doc-queue", 0, 1));
  assert.equal(mediaBody(submissions[0]).quote, undefined);
  assert.equal(mediaBody(submissions[1]).quote, undefined);
  assert.deepEqual(submissions[2].body, { kind: "text", threadId: "wxid_peer", text: "Both reports", quote: expectedQuote });

  submissions.length = 0;
  await handlers.sendPayload({
    cfg,
    to: "wxid_peer",
    text: "Photo and report",
    deliveryQueueId: "mixed-queue",
    payload: { text: "Photo and report", mediaUrls: [photo, pdf], replyToId: dmOriginal.id },
  });
  assert.equal(submissions.length, 3);
  assert.equal(mediaBody(submissions[0]).kind, "image");
  assert.equal(mediaBody(submissions[0]).quote, undefined);
  assert.equal(mediaBody(submissions[1]).kind, "file");
  assert.equal(mediaBody(submissions[1]).quote, undefined);
  assert.deepEqual(submissions[2].body, { kind: "text", threadId: "wxid_peer", text: "Photo and report", quote: expectedQuote });

  submissions.length = 0;
  persisted.length = 0;
  await handlers.sendPayload({
    cfg,
    to: "wxid_peer",
    text: "Remote reports",
    deliveryQueueId: "remote-docs-queue",
    payload: { text: "Remote reports", mediaUrls: ["https://example.invalid/a", "https://example.invalid/b"], replyToId: dmOriginal.id },
    onDeliveryResult: (delivery) => {
      persisted.push(delivery.messageId);
    },
  });
  assert.deepEqual(persisted, ["msg_media_1", "msg_media_1"]);
  assert.equal(submissions.length, 3);
  assert.equal(submissions[0].key, nativeOutboundKey("remote-docs-queue", 0, 0));
  assert.equal(submissions[1].key, nativeOutboundKey("remote-docs-queue", 0, 1));
  assert.deepEqual(submissions[2].body, { kind: "text", threadId: "wxid_peer", text: "Remote reports", quote: expectedQuote });

  // 9. Recalled target refuses file+text and voice replies before uploading or sending.
  submissions.length = 0;
  const uploadsBeforeRecall = uploadSeq;
  sourceMessage = { ...dmOriginal, recall: { observedAt: "2026-12-15T00:01:00Z", replacementText: "Recalled" } };
  await assert.rejects(sendWeChatMedia(cfg, "wxid_peer", "Here is the report", pdf, false, "recalled-file-text", { replyToId: dmOriginal.id }), /recalled/);
  await assert.rejects(sendWeChatMedia(cfg, "wxid_peer", "", voice, true, "recalled-voice", { replyToId: dmOriginal.id }), /recalled/);
  assert.equal(uploadSeq, uploadsBeforeRecall);
  assert.equal(submissions.length, 0);
});
