import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, writeFile, truncate, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import {
  NATIVE_MAX_SOURCE_BYTES,
  NATIVE_MAX_VIDEO_SOURCE_BYTES,
  NativeWeChatClient,
  type MediaJob,
  type MediaSendRequest,
  type QuoteSendReference,
} from "@agent-wechat/shared";
import {
  deliverNativeMediaPayload,
  NativeMediaJobInspectionError,
  waitNativeMediaJob,
  waitNativeMediaSendReceipts,
  type NativeMediaSendOptions,
  type OutboundMediaAccess,
} from "./native-media-send.ts";
import type { ResolvedWeChatAccount } from "./types.ts";
import { account, bytes, hash } from "./native-media.test-helpers.ts";

function sendAttachment(
  client: NativeWeChatClient,
  targetAccount: ResolvedWeChatAccount,
  threadId: string,
  mediaUrl: string,
  audioAsVoice = false,
  key = "test-key",
  beforeSend?: () => Promise<void>,
  options: NativeMediaSendOptions & { quote?: QuoteSendReference } = {},
  mediaAccess?: OutboundMediaAccess,
) {
  const { quote, ...mediaOptions } = options;
  return deliverNativeMediaPayload({
    client,
    account: targetAccount,
    threadId,
    text: "",
    mediaUrls: [mediaUrl],
    audioAsVoice,
    options: mediaOptions,
    quote,
    mediaKey: () => key,
    textKey: () => `${key}-text`,
    beforeAttachmentSend: beforeSend,
    mediaAccess,
  });
}
function sendJob(overrides: Partial<MediaJob> = {}): MediaJob {
  return {
    id: "job",
    accountId: "a",
    kind: "send",
    state: "accepted",
    phase: "completed",
    attempts: 1,
    cancelRequested: false,
    retryable: false,
    reason: null,
    assetId: null,
    sourceId: "upload",
    threadId: "filehelper",
    serverMessageId: "18446744073709551614",
    completedBytes: bytes.length,
    totalBytes: bytes.length,
    result: {},
    createdAt: "2026-10-21T12:00:00Z",
    updatedAt: "2026-10-21T12:00:01Z",
    ...overrides,
  };
}
test("native outbound ordinary audio stays file and explicit voice stays voice", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-audio-fixture-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav");
  await writeFile(path, bytes);
  const kinds: string[] = [];
  let submissions = 0;
  const client = {
    upload: async () => ({ id: "upload" }),
    sendMedia: async (_account: string, input: any, key: string) => {
      submissions++;
      kinds.push(input.kind);
      assert.equal(key, "stable-key");
      return sendJob({ result: { messageIds: ["msg"], chunks: [{ state: "accepted", serverMessageId: "18446744073709551614" }] } });
    },
  } as unknown as NativeWeChatClient;
  await sendAttachment(client, account, "filehelper", path, false, "stable-key");
  await sendAttachment(client, account, "filehelper", path, true, "stable-key");
  assert.deepEqual(kinds, ["file", "voice"]);
  assert.equal(submissions, 2);
});
test("OpenClaw image sends request original quality and image documents remain files", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-image-quality-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "image.png");
  await writeFile(path, bytes);
  const selected: any[] = [];
  const client = {
    upload: async () => ({ id: "image-source" }),
    sendMedia: async (_account: string, input: any) => {
      selected.push(input);
      return sendJob({ result: { messageIds: ["stored"] } });
    },
    message: async () => ({ id: "stored", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  await sendAttachment(client, account, "filehelper", path, false, "image-original");
  await sendAttachment(client, account, "filehelper", path, false, "image-document", undefined, { forceDocument: true });
  assert.deepEqual(
    selected.map((request) => [request.kind, request.imageQuality, request.videoQuality]),
    [
      ["image", "original", undefined],
      ["file", undefined, undefined],
    ],
  );
  assert.equal(selected[0].sourceId, "image-source");
});
test("video quality reaches the native request, account and video limits apply before staging, and document mode preserves file selection", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-video-options-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "source.mp4");
  await writeFile(path, new Uint8Array(1));
  await truncate(path, 50 * 1024 * 1024);
  const selected: any[] = [];
  let uploads = 0;
  const client = {
    upload: async (_a: string, source: Blob) => {
      uploads++;
      assert.ok(source instanceof Blob);
      assert.equal(source.size, 50 * 1024 * 1024);
      return { id: "source" };
    },
    sendMedia: async (_a: string, input: any) => {
      selected.push(input);
      return sendJob({ result: { messageIds: ["stored"] } });
    },
    message: async () => ({ id: "stored", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  for (const videoQuality of [undefined, "normal", "original"] as const)
    await sendAttachment(client, account, "filehelper", path, false, `video-${videoQuality}`, undefined, { videoQuality });
  assert.deepEqual(
    selected.map((request) => [request.kind, request.videoQuality]),
    [
      ["video", "normal"],
      ["video", "normal"],
      ["video", "original"],
    ],
  );
  await sendAttachment(client, account, "filehelper", path, false, "document", undefined, { forceDocument: true });
  assert.equal(selected[3].kind, "file");
  assert.equal(selected[3].videoQuality, undefined);
  await truncate(path, 50 * 1024 * 1024 + 1);
  await assert.rejects(sendAttachment(client, account, "filehelper", path, false, "above-account-limit"), /bounded regular file/);
  assert.equal(NATIVE_MAX_VIDEO_SOURCE_BYTES, 512 * 1024 * 1024);
  await truncate(path, NATIVE_MAX_VIDEO_SOURCE_BYTES + 1);
  await assert.rejects(sendAttachment(client, { ...account, mediaMaxMb: 1024 }, "filehelper", path, false, "too-large"), /bounded regular file/);
  assert.equal(uploads, 4);
});
test("document/quality conflicts and quality on a non-video fail before staging", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-invalid-video-options-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "image.png");
  await writeFile(path, bytes);
  let uploads = 0;
  const client = {
    upload: async () => {
      uploads++;
      assert.fail("Invalid options must not stage a source");
    },
  } as unknown as NativeWeChatClient;
  await assert.rejects(
    sendAttachment(client, account, "filehelper", path, false, "invalid", undefined, { videoQuality: "original" }),
    /requires a video attachment/,
  );
  await assert.rejects(
    sendAttachment(client, account, "filehelper", path, false, "invalid", undefined, { videoQuality: "original", forceDocument: true }),
    /cannot also request/,
  );
  await assert.rejects(sendAttachment(client, account, "filehelper", path, true, "invalid", undefined, { forceDocument: true }), /cannot also request/);
  assert.equal(uploads, 0);
});
test("the exact 512 MiB file limit is staged without reading it into memory and other kinds keep their limits", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-file-size-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  let uploads = 0,
    sends = 0;
  const largeAccount = { ...account, mediaMaxMb: 512 };
  const client = {
    upload: async (_a: string, content: Blob) => {
      uploads++;
      assert.ok(content instanceof Blob);
      assert.equal(content.size, 512 * 1024 * 1024);
      return { id: "upload" };
    },
    sendMedia: async (_a: string, input: any, key: string) => {
      sends++;
      assert.equal(input.kind, "file");
      assert.equal(key, "large-stable");
      return sendJob({ result: { messageIds: ["stored-file"] } });
    },
    message: async () => ({ id: "stored-file", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  const file = join(directory, "synthetic.bin");
  await writeFile(file, new Uint8Array(1));
  await truncate(file, 512 * 1024 * 1024);
  assert.equal(NATIVE_MAX_SOURCE_BYTES, 512 * 1024 * 1024);
  const result = await sendAttachment(client, largeAccount, "filehelper", file, false, "large-stable");
  assert.equal(result.messageId, "stored-file");
  assert.equal(uploads, 1);
  assert.equal(sends, 1);
  await assert.rejects(sendAttachment(client, { ...account, mediaMaxMb: 25 }, "filehelper", file), /bounded regular file/);
  await truncate(file, 512 * 1024 * 1024 + 1);
  await assert.rejects(sendAttachment(client, { ...largeAccount, mediaMaxMb: 1024 }, "filehelper", file), /bounded regular file/);
  for (const [extension, voice] of [
    ["jpg", false],
    ["mp4", false],
    ["wav", true],
  ] as const) {
    const path = join(directory, `synthetic.${extension}`);
    await writeFile(path, new Uint8Array(1));
    await truncate(path, extension === "mp4" ? NATIVE_MAX_VIDEO_SOURCE_BYTES + 1 : 25 * 1024 * 1024 - 16);
    await assert.rejects(sendAttachment(client, { ...largeAccount, mediaMaxMb: 1024 }, "filehelper", path, voice), /bounded regular file/);
  }
  assert.equal(uploads, 1);
  assert.equal(sends, 1);
});
test("remote image metadata selects the ordinary bound before staging bytes", async (t) => {
  let cancelled = 0,
    uploads = 0;
  t.mock.method(
    globalThis,
    "fetch",
    async () =>
      new Response(
        new ReadableStream({
          cancel() {
            cancelled++;
          },
        }),
        {
          headers: { "content-type": "image/jpeg", "content-length": String(25 * 1024 * 1024 - 16) },
        },
      ),
  );
  const client = {
    upload: async () => {
      uploads++;
      throw Error("must not stage");
    },
  } as unknown as NativeWeChatClient;
  await assert.rejects(sendAttachment(client, account, "filehelper", "https://example.invalid/file.bin"), /configured size/);
  assert.equal(cancelled, 1);
  assert.equal(uploads, 0);
});
test("remote ordinary files spool exact bytes for one upload and release the private source", async (t) => {
  t.mock.method(
    globalThis,
    "fetch",
    async () => new Response(bytes, { headers: { "content-type": "application/pdf", "content-length": String(bytes.length) } }),
  );
  let uploaded: Blob | undefined,
    uploads = 0,
    sends = 0;
  const client = {
    upload: async (_account: string, blob: Blob) => {
      uploads++;
      uploaded = blob;
      assert.deepEqual(new Uint8Array(await blob.arrayBuffer()), bytes);
      return { id: "upload" };
    },
    sendMedia: async () => {
      sends++;
      return sendJob({ result: { messageIds: ["stored-file"] } });
    },
    message: async () => ({ id: "stored-file", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  assert.equal((await sendAttachment(client, account, "filehelper", "https://example.invalid/file.pdf", false, "remote-key")).messageId, "stored-file");
  assert.equal(uploads, 1);
  assert.equal(sends, 1);
  await assert.rejects(uploaded!.arrayBuffer());
});
function voiceClient(staged: string[], kinds: string[]): NativeWeChatClient {
  return {
    upload: async (_a: string, _blob: Blob, filename: string, mime: string) => {
      staged.push(`${filename} ${mime}`);
      return { id: "upload" };
    },
    sendMedia: async (_a: string, input: { kind: string }) => {
      kinds.push(input.kind);
      return sendJob({ result: { messageIds: ["msg_voice"], chunks: [{ state: "accepted", serverMessageId: "18446744073709551614" }] } });
    },
    message: async () => ({ id: "msg_voice", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
}
test("voice sends accept Opus, CAF and AMR files and reject other names before dispatch", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-voice-names-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const staged: string[] = [],
    kinds: string[] = [];
  for (const name of ["speech.opus", "note.OGA", "memo.caf", "note.amr"]) {
    const path = join(directory, name);
    await writeFile(path, bytes);
    assert.equal((await sendAttachment(voiceClient(staged, kinds), account, "filehelper", path, true, `voice-${name}`)).messageId, "msg_voice");
  }
  assert.deepEqual(staged, ["speech.opus audio/ogg", "note.OGA audio/ogg", "memo.caf audio/x-caf", "note.amr audio/amr"]);
  assert.deepEqual(kinds, ["voice", "voice", "voice", "voice"]);
  const opus = join(directory, "speech.opus"),
    unknown = join(directory, "speech.bin");
  await writeFile(unknown, bytes);
  let dispatched = 0;
  assert.equal((await sendAttachment(voiceClient(staged, kinds), account, "filehelper", opus, false, "ordinary-opus")).messageId, "msg_voice");
  assert.equal(kinds.at(-1), "file", "Opus without voice stays an ordinary file");
  await assert.rejects(
    sendAttachment(voiceClient(staged, kinds), account, "filehelper", unknown, true, "voice-unknown", async () => {
      dispatched++;
    }),
    /explicit audio attachment/,
  );
  assert.equal(dispatched, 0, "An unsupported local voice source fails before the dispatch mark");
  assert.equal(staged.length, 5);
});
test("remote voice uses the file name when the server labels audio generically", async (t) => {
  let declared = "application/octet-stream";
  t.mock.method(globalThis, "fetch", async () => new Response(bytes, { headers: { "content-type": declared, "content-length": String(bytes.length) } }));
  const staged: string[] = [],
    kinds: string[] = [];
  await sendAttachment(voiceClient(staged, kinds), account, "filehelper", "https://example.invalid/tts/speech.opus", true, "remote-opus");
  declared = "audio/opus";
  await sendAttachment(voiceClient(staged, kinds), account, "filehelper", "https://example.invalid/voice", true, "remote-declared");
  declared = "application/octet-stream";
  await assert.rejects(
    sendAttachment(voiceClient(staged, kinds), account, "filehelper", "https://example.invalid/speech.bin", true, "remote-unknown"),
    /explicit audio attachment/,
  );
  assert.deepEqual(staged, ["speech.opus audio/ogg", "voice audio/opus"]);
  assert.deepEqual(kinds, ["voice", "voice"]);
});
test("original image and large file polling allow long transfers without resubmission", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-large-file-wait-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "synthetic.bin");
  await writeFile(path, new Uint8Array(1));
  await truncate(path, 26 * 1024 * 1024);
  const photo = join(directory, "photo.jpg");
  await writeFile(photo, bytes);
  let clock = 0;
  t.mock.method(Date, "now", () => clock);
  for (const source of [path, photo])
    for (const completes of [true, false]) {
      clock = 0;
      let uploads = 0,
        sends = 0,
        polls = 0;
      const initial = sendJob({ state: "running", phase: "uploading" });
      const client = {
        upload: async () => {
          uploads++;
          return { id: "upload" };
        },
        sendMedia: async (_a: string, input: any, key: string) => {
          sends++;
          assert.equal(key, "same-large-key");
          assert.equal(input.imageQuality, source === photo ? "original" : undefined);
          return initial;
        },
        job: async (a: string, id: string) => {
          polls++;
          clock += completes ? 12 * 60000 : 20 * 60000;
          assert.equal(a, "a");
          assert.equal(id, initial.id);
          return completes && clock >= 30 * 60000 ? sendJob({ result: { messageIds: ["stored-file"] } }) : initial;
        },
        message: async () => ({ id: "stored-file", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
        retryJob: async () => assert.fail("Polling cannot retry a send"),
      } as unknown as NativeWeChatClient;
      if (completes) assert.equal((await sendAttachment(client, account, "filehelper", source, false, "same-large-key")).messageId, "stored-file");
      else
        await assert.rejects(
          sendAttachment(client, account, "filehelper", source, false, "same-large-key"),
          /job job requires inspection.*do not automatically resend/,
        );
      assert.equal(uploads, 1);
      assert.equal(sends, 1);
      assert.equal(polls, 3);
    }
});
test("a failed status poll retains the submitted media job without another POST or private error content", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-send-poll-error-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "synthetic.pdf");
  await writeFile(path, bytes);
  for (const failure of [new DOMException("synthetic-private-response", "TimeoutError"), new Error("synthetic-private-response")]) {
    let uploads = 0,
      sends = 0,
      polls = 0;
    const client = new NativeWeChatClient({
      baseUrl: "http://127.0.0.1:6174",
      token: "synthetic-api-token",
      fetch: async (input, init) => {
        const url = new URL(String(input));
        if (url.pathname === "/v1/accounts/a/uploads" && init?.method === "POST") {
          uploads++;
          return Response.json({ id: "upload" }, { status: 201 });
        }
        if (url.pathname === "/v1/accounts/a/sends" && init?.method === "POST") {
          sends++;
          assert.equal(new Headers(init.headers).get("Idempotency-Key"), "stable-poll-key");
          return Response.json(sendJob({ id: "known-submitted-job", state: "running", phase: "readback", serverMessageId: null }), { status: 202 });
        }
        if (url.pathname === "/v1/accounts/a/media-jobs/known-submitted-job" && !init?.method) {
          polls++;
          throw failure;
        }
        assert.fail(`Unexpected request ${init?.method ?? "GET"} ${url.pathname}`);
      },
    });
    await assert.rejects(sendAttachment(client, account, "filehelper", path, false, "stable-poll-key"), (error: unknown) => {
      assert.ok(error instanceof NativeMediaJobInspectionError);
      assert.equal(error.jobId, "known-submitted-job");
      assert.equal(error.accountId, "a");
      assert.equal(error.threadId, "filehelper");
      assert.equal(error.idempotencyKey, "stable-poll-key");
      assert.equal(error.state, "running");
      assert.equal(error.reason, "status_unavailable");
      assert.equal(error.retryable, false);
      assert.match(error.message, /known-submitted-job.*do not automatically resend/);
      assert.equal(error.cause, undefined);
      for (const sensitive of ["synthetic-private-response", "synthetic-api-token"]) {
        assert.ok(!String(error).includes(sensitive));
        assert.ok(!JSON.stringify(error).includes(sensitive));
      }
      return true;
    });
    assert.equal(uploads, 1);
    assert.equal(sends, 1);
    assert.equal(polls, 1);
  }
});
test("caller cancellation still leaves media polling with the original abort reason", async () => {
  const controller = new AbortController(),
    reason = new Error("caller stopped waiting");
  controller.abort(reason);
  const client = { job: async () => assert.fail("Cancelled callers must not poll or resubmit") } as unknown as NativeWeChatClient;
  await assert.rejects(waitNativeMediaJob(client, "a", sendJob({ state: "running" }), 300000, controller.signal), (error) => error === reason);
});
test("outbound media returns verified stored receipts and a recall during upload prevents submission", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-send-receipt-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav");
  await writeFile(path, bytes);
  let sent = 0,
    invalidated = false;
  const client = {
    upload: async () => {
      invalidated = true;
      return { id: "upload" };
    },
    sendMedia: async () => {
      sent++;
      return sendJob({ result: { messageIds: ["msg_voice"] } });
    },
    message: async () => ({ id: "msg_voice", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  await assert.rejects(
    sendAttachment(client, account, "filehelper", path, false, "stable", async () => {
      if (invalidated) throw Error("input recalled during upload");
    }),
    /input recalled/,
  );
  assert.equal(sent, 0);
  const result = await sendAttachment(client, account, "filehelper", path, false, "another-target");
  assert.equal(sent, 1);
  assert.equal(result.messageId, "msg_voice");
  assert.equal(result.meta.receiptState, "verified");
  assert.equal(result.meta.serverId, "18446744073709551614");
  assert.equal(result.meta.jobId, "job");
});
test("accepted media and split voice wait for complete stored receipts using only the same job reads", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-delayed-send-receipt-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav");
  await writeFile(path, bytes);
  for (const voice of [false, true]) {
    let uploads = 0,
      sends = 0,
      polls = 0,
      reads = 0;
    const chunks = voice
      ? [
          { state: "accepted", serverMessageId: "9007199254740999" },
          { state: "accepted", serverMessageId: "18446744073709551614" },
        ]
      : undefined;
    const initial = sendJob({
      result: { nativeReceipt: { status: "server_accepted" }, uploadReadbackVerified: true, verifiedSha256: hash, ...(chunks ? { chunks } : {}) },
    });
    const client = {
      upload: async () => {
        uploads++;
        return { id: "upload" };
      },
      sendMedia: async () => {
        sends++;
        return initial;
      },
      job: async (a: string, id: string, signal: AbortSignal) => {
        assert.equal(a, "a");
        assert.equal(id, initial.id);
        assert.equal(signal.aborted, false);
        polls++;
        return {
          ...initial,
          result: {
            ...(initial.result as object),
            messageIds: polls === 1 ? (voice ? ["msg_1"] : undefined) : voice ? ["msg_1", "msg_2"] : ["msg_1"],
            profileProjection: polls === 1 ? "pending" : "complete",
          },
        };
      },
      message: async (a: string, id: string) => {
        reads++;
        assert.equal(polls, 2);
        assert.equal(a, "a");
        return {
          id,
          accountId: a,
          threadId: "filehelper",
          direction: "outgoing",
          serverId: voice && id === "msg_1" ? "9007199254740999" : "18446744073709551614",
        };
      },
      retryJob: async () => assert.fail("Receipt waiting cannot retry a send"),
      transferMedia: async () => assert.fail("Receipt waiting cannot transfer media"),
    } as unknown as NativeWeChatClient;
    const result = await sendAttachment(client, account, "filehelper", path, voice, "stable-delayed-receipt");
    assert.equal(result.messageId, "msg_1");
    assert.equal(result.meta.receiptState, "verified");
    assert.equal(result.meta.jobId, initial.id);
    assert.equal((result.meta.messageIds as unknown[]).length, voice ? 2 : 1);
    assert.equal(uploads, 1);
    assert.equal(sends, 1);
    assert.equal(polls, 2);
    assert.equal(reads, voice ? 2 : 1);
  }
});
test("original image receipts can finish after acceptance without another upload or send", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-image-receipt-wait-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "photo.jpg");
  await writeFile(path, bytes);
  let clock = 0,
    uploads = 0,
    sends = 0,
    polls = 0;
  t.mock.method(Date, "now", () => clock);
  const initial = sendJob({ result: { nativeReceipt: { status: "server_accepted" }, uploadReadbackVerified: true } });
  const client = {
    upload: async () => {
      uploads++;
      return { id: "upload" };
    },
    sendMedia: async (_account: string, input: any) => {
      sends++;
      assert.equal(input.imageQuality, "original");
      return initial;
    },
    job: async (accountId: string, id: string) => {
      polls++;
      clock += 15000;
      assert.equal(accountId, "a");
      assert.equal(id, initial.id);
      return { ...initial, result: { messageIds: polls === 2 ? ["stored-image"] : undefined, profileProjection: polls === 2 ? "complete" : "pending" } };
    },
    message: async () => ({ id: "stored-image", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
    retryJob: async () => assert.fail("Receipt waiting must not retry"),
    transferMedia: async () => assert.fail("Receipt waiting must not transfer"),
  } as unknown as NativeWeChatClient;
  const result = await sendAttachment(client, account, "filehelper", path, false, "stable-original-image");
  assert.equal(result.meta.receiptState, "verified");
  assert.equal(result.messageId, "stored-image");
  assert.equal(uploads, 1);
  assert.equal(sends, 1);
  assert.equal(polls, 2);
});
test("missing or foreign receipt job reads remain explicit uncertainty without another send", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-missing-send-receipt-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav");
  await writeFile(path, bytes);
  for (const mismatch of ["unavailable", "id", "accountId", "threadId", "kind", "sourceId", "serverMessageId"]) {
    let sends = 0,
      polls = 0;
    const initial = sendJob(),
      client = {
        upload: async () => ({ id: "upload" }),
        sendMedia: async () => {
          sends++;
          return initial;
        },
        job: async () => {
          polls++;
          if (mismatch === "unavailable") throw Error("Job read unavailable");
          return { ...initial, [mismatch]: "another-target", result: { messageIds: ["foreign_message"], profileProjection: "complete" } };
        },
        message: async () => assert.fail("Unbound job receipts cannot be verified as this send"),
      } as unknown as NativeWeChatClient;
    const result = await sendAttachment(client, account, "filehelper", path, false, "stable-missing-receipt");
    assert.equal(result.messageId, "");
    assert.equal(result.meta.receiptState, "needs_review");
    assert.equal(result.meta.retryable, false);
    assert.equal(result.meta.jobId, initial.id);
    assert.deepEqual(result.meta.messageIds, []);
    assert.match(String(result.meta.note), /do not resend/);
    assert.equal(sends, 1);
    assert.equal(polls, 1);
  }
  const initial = sendJob();
  let polls = 0;
  assert.equal(
    await waitNativeMediaSendReceipts(
      {
        job: async () => {
          polls++;
          return initial;
        },
      } as unknown as NativeWeChatClient,
      "a",
      "filehelper",
      initial,
      false,
      0,
    ),
    initial,
  );
  assert.equal(polls, 0, "A bounded receipt wait must preserve the incomplete job at its deadline");
});
test("failed partial and uncertain media jobs stop without polling or resubmission", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-terminal-send-receipt-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav");
  await writeFile(path, bytes);
  for (const state of ["failed", "partial", "needs_review"]) {
    let sends = 0,
      polls = 0;
    const client = {
      upload: async () => ({ id: "upload" }),
      sendMedia: async () => {
        sends++;
        return sendJob({ state, result: { messageIds: ["partial"] } });
      },
      job: async () => {
        polls++;
        assert.fail("A terminal send cannot be polled for more receipts");
      },
    } as unknown as NativeWeChatClient;
    await assert.rejects(sendAttachment(client, account, "filehelper", path, true, "stable-terminal-receipt"), /requires inspection/);
    assert.equal(sends, 1);
    assert.equal(polls, 0);
  }
  let polls = 0;
  const client = {
    upload: async () => ({ id: "upload" }),
    sendMedia: async () =>
      sendJob({ result: { messageIds: ["partial"], chunks: [{ state: "accepted", serverMessageId: "9007199254740999" }, { state: "needs_review" }] } }),
    job: async () => {
      polls++;
      assert.fail("Partial chunks cannot become another send attempt");
    },
    message: async () => assert.fail("Partial voice cannot be a full verified delivery"),
  } as unknown as NativeWeChatClient;
  const result = await sendAttachment(client, account, "filehelper", path, true, "stable-partial-chunks");
  assert.equal(result.meta.receiptState, "needs_review");
  assert.equal(result.messageId, "");
  assert.equal(polls, 0);
});
test("outbound host reader wins over a different gateway file and its failure never falls back", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-remote-source-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav");
  await writeFile(path, Buffer.from("gateway bytes"));
  let uploads = 0;
  const client = {
    upload: async (_id: string, blob: Blob) => {
      uploads++;
      assert.equal(Buffer.from(await blob.arrayBuffer()).toString(), "execution bytes");
      return { id: "upload" };
    },
    sendMedia: async () => sendJob({ result: { messageIds: ["msg"], chunks: [{ state: "accepted", serverMessageId: "18446744073709551614" }] } }),
  } as unknown as NativeWeChatClient;
  await sendAttachment(
    client,
    account,
    "filehelper",
    path,
    false,
    "remote-key",
    undefined,
    {},
    {
      readFile: async (received) => {
        assert.equal(received, path);
        return Buffer.from("execution bytes");
      },
    },
  );
  assert.equal(uploads, 1);
  await assert.rejects(
    sendAttachment(
      client,
      account,
      "filehelper",
      path,
      false,
      "remote-failure",
      undefined,
      {},
      {
        readFile: async () => {
          throw Error("node unavailable");
        },
      },
    ),
    /node unavailable/,
  );
  assert.equal(uploads, 1);
});

test("deliverNativeMediaPayload attaches quote for image, video and voice and refuses quote for file before staging", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "native-quote-media-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const photo = join(directory, "photo.png");
  const clip = join(directory, "clip.mp4");
  const doc = join(directory, "doc.pdf");
  const audio = join(directory, "note.opus");
  for (const path of [photo, clip, doc, audio]) await writeFile(path, bytes);

  const quote = { messageId: "msg_source", serverId: "18446744073709551615" };
  const sent: MediaSendRequest[] = [];
  let uploads = 0;
  const client = {
    upload: async () => {
      uploads++;
      return { id: `upload_${uploads}` };
    },
    sendMedia: async (_account: string, input: MediaSendRequest) => {
      sent.push(input);
      return sendJob({
        sourceId: input.sourceId,
        result:
          input.kind === "voice"
            ? { messageIds: ["stored"], chunks: [{ state: "accepted", serverMessageId: "18446744073709551614" }] }
            : { messageIds: ["stored"] },
      });
    },
    message: async () => ({ id: "stored", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;

  await sendAttachment(client, account, "filehelper", photo, false, "quote-img", undefined, { quote });
  await sendAttachment(client, account, "filehelper", clip, false, "quote-vid", undefined, { videoQuality: "original", quote });
  await sendAttachment(client, account, "filehelper", audio, true, "quote-voice", undefined, { quote });
  assert.deepEqual(
    sent.map((entry) => ({ kind: entry.kind, quote: entry.quote, imageQuality: entry.imageQuality, videoQuality: entry.videoQuality })),
    [
      { kind: "image", quote, imageQuality: "original", videoQuality: undefined },
      { kind: "video", quote, imageQuality: undefined, videoQuality: "original" },
      { kind: "voice", quote, imageQuality: undefined, videoQuality: undefined },
    ],
  );
  assert.equal(uploads, 3);

  let dispatched = 0;
  for (const [path, voice, opts] of [
    [doc, false, { quote }],
    [photo, false, { forceDocument: true, quote }],
    [audio, false, { quote }],
  ] as const) {
    await assert.rejects(
      sendAttachment(
        client,
        account,
        "filehelper",
        path,
        voice,
        "quote-refused",
        async () => {
          dispatched++;
        },
        opts,
      ),
      /WeChat file replies require message text/,
    );
  }
  assert.equal(uploads, 3);
  assert.equal(dispatched, 0);
});
