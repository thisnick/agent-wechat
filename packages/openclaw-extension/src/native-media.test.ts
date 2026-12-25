import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, writeFile, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { NativeApiError, type NativeWeChatClient, type NativeMessage, type MediaJob } from "@agent-wechat/shared";
import { prepareNativeAttachment } from "./native-media.ts";
import { account, message, bytes, asset } from "./native-media.test-helpers.ts";
test("native original media preserves exact bytes, managed path and explicit quality", async () => {
  let saved = 0;
  const client = {
    mediaAssets: async () => ({ items: [asset()] }),
    mediaContent: async () => ({ bytes, contentType: "image/gif" }),
  } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({
    client,
    account,
    message,
    core: {
      channel: {
        media: {
          saveMediaBuffer: async (buffer: Buffer, mime: string, _subdir: string, max: number, name: string) => {
            saved++;
            assert.deepEqual(new Uint8Array(buffer), bytes);
            assert.equal(mime, "image/gif");
            assert.equal(name, "animated.gif");
            assert.equal(max, 50 * 1024 * 1024);
            return { path: "/managed/animated.gif" };
          },
        },
      },
    },
  });
  assert.equal(saved, 1);
  assert.equal(result.mediaPath, "/managed/animated.gif");
  assert.equal(result.attachment?.quality, "full");
  assert.equal(result.pending, false);
});
test("PDF attachments preserve exact source bytes as file references without image preparation", async (t) => {
  const { readFile } = await import("node:fs/promises");
  // An account-independent blank PDF with a complete cross-reference table.
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Contents 4 0 R >>",
    "<< /Length 0 >>\nstream\n\nendstream",
  ];
  let pdf = "%PDF-1.4\n";
  const offsets = objects.map((object, index) => {
    const offset = Buffer.byteLength(pdf);
    pdf += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const xref = Buffer.byteLength(pdf);
  pdf += `xref\n0 5\n0000000000 65535 f \n${offsets.map((offset) => `${String(offset).padStart(10, "0")} 00000 n \n`).join("")}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  const original = Buffer.from(pdf),
    originalHash = createHash("sha256").update(original).digest("hex");
  const directory = await mkdtemp(join(tmpdir(), "native-pdf-reference-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const metadata = asset({
    kind: "file",
    filename: "synthetic.pdf",
    contentType: "application/octet-stream",
    byteLength: original.length,
    sha256: originalHash,
    animationFrames: null,
    expiresAt: 1,
  });
  const calls: string[] = [];
  const client = {
    mediaAssets: async () => ({ items: [metadata] }),
    mediaContent: async () => assert.fail("Files stream into managed storage"),
    mediaContentStream: async (_account: string, _id: string, options: any) => {
      calls.push("original");
      assert.equal(options.representation, undefined);
      return {
        contentType: "application/octet-stream",
        stream: (async function* () {
          yield original.subarray(0, 7);
          yield original.subarray(7);
        })(),
        cancel: async () => {},
      };
    },
    transferMedia: async () => {
      throw Error("Cached PDF must not request a transfer");
    },
  } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({
    client,
    account,
    message: { ...message, type: 49, appMessageType: 6 },
    cfg: {
      get agents() {
        throw Error("PDF must not enter image preparation");
      },
    },
    core: { channel: { media: { saveMediaBuffer: async () => assert.fail("Files are not buffered") } } },
    saveMediaStream: (async (
      stream: AsyncIterable<Uint8Array>,
      mime: string,
      subdir: string,
      _max: number,
      filename: string,
      _hint: undefined,
      options: any,
    ) => {
      const chunks: Buffer[] = [];
      for await (const chunk of stream) chunks.push(Buffer.from(chunk));
      const buffer = Buffer.concat(chunks);
      calls.push("save");
      assert.deepEqual(buffer, original);
      assert.equal(mime, "application/octet-stream");
      assert.equal(subdir, "inbound");
      options?.assertCommitAllowed?.();
      const path = join(directory, filename);
      await writeFile(path, buffer);
      return { id: filename, path, size: buffer.length };
    }) as any,
  });
  assert.deepEqual(calls, ["original", "save"]);
  assert.equal(result.pending, false);
  assert.equal(result.attachment?.status, "ready");
  assert.equal(result.attachment.kind, "file");
  assert.deepEqual(await readFile(result.attachment.path!), original);
  assert.equal(result.mediaPath, undefined);
  assert.equal(result.mediaMime, "application/octet-stream");
  assert.match(result.body, /^\[File: [^\]\n]+\]$/);
  assert.ok(!result.body.includes(result.attachment.path!));
  assert.equal(result.suppliedAssets?.length, 1);
  const supplied = result.suppliedAssets![0];
  assert.equal(supplied.role, "file_reference");
  assert.equal(supplied.kind, "file");
  assert.equal(supplied.runtimeMedia, false);
  assert.equal(supplied.path, result.attachment.path);
  assert.equal(supplied.sourcePath, supplied.path);
  assert.equal(supplied.sha256, originalHash);
  assert.equal(supplied.sourceSha256, originalHash);
  assert.equal(supplied.byteLength, original.length);
  assert.equal(
    createHash("sha256")
      .update(await readFile(supplied.path))
      .digest("hex"),
    originalHash,
  );
});
test("received videos stream into managed storage as runtime media, and a changed stream is never kept", async () => {
  const video = Buffer.concat([Buffer.from([0, 0, 0, 16, 102, 116, 121, 112, 105, 115, 111, 109, 0, 0, 2, 0]), Buffer.alloc(200_000, 7)]);
  const sha256 = createHash("sha256").update(video).digest("hex");
  const metadata = asset({
    kind: "video",
    variant: "normal",
    actualVariant: "normal",
    contentType: "video/mp4",
    filename: "clip.mp4",
    byteLength: video.length,
    sha256,
  });
  for (const changed of [false, true]) {
    const delivered = Buffer.from(video);
    if (changed) delivered[delivered.length - 1] ^= 1;
    let committed = 0,
      cancelled = 0;
    const client = {
      mediaAssets: async () => ({ items: [metadata] }),
      mediaContent: async () => assert.fail("Videos must not be read into memory"),
      mediaContentStream: async () => ({
        contentType: "video/mp4",
        cancel: async () => {
          cancelled++;
        },
        stream: (async function* () {
          for (let offset = 0; offset < delivered.length; offset += 65536) yield delivered.subarray(offset, offset + 65536);
        })(),
      }),
    } as unknown as NativeWeChatClient;
    const saveMediaStream: any = async (
      stream: AsyncIterable<Uint8Array>,
      mime: string,
      _subdir: string,
      _max: number,
      filename: string,
      _hint: undefined,
      options: any,
    ) => {
      let size = 0;
      for await (const chunk of stream) size += chunk.byteLength;
      // Like OpenClaw's store, a file is committed only after the whole stream was read.
      options?.assertCommitAllowed?.();
      committed++;
      assert.equal(mime, "video/mp4");
      return { id: filename, path: `/managed/${filename}`, size };
    };
    const work = prepareNativeAttachment({ client, account, message: { ...message, type: 43 }, core: {}, saveMediaStream });
    if (changed) {
      await assert.rejects(work, /integrity/);
      assert.equal(committed, 0);
      assert.equal(cancelled, 1);
      continue;
    }
    const result = await work;
    assert.equal(committed, 1);
    assert.equal(cancelled, 1);
    assert.equal(result.attachment?.kind, "video");
    assert.equal(result.attachment?.status, "ready");
    assert.equal(result.mediaPath, "/managed/clip.mp4");
    assert.equal(result.mediaMime, "video/mp4");
    const supplied = result.suppliedAssets![0];
    assert.equal(supplied.kind, "video");
    assert.equal(supplied.runtimeMedia, true);
    assert.equal(supplied.role, "file_reference");
    assert.equal(supplied.sha256, sha256);
    assert.equal(supplied.byteLength, video.length);
    assert.equal(supplied.path, "/managed/clip.mp4");
  }
});
test("a 512 MiB file streams into managed storage and non-file retrieval keeps its existing bound", async () => {
  const chunk = new Uint8Array(64 * 1024),
    total = 512 * 1024 * 1024,
    digest = createHash("sha256");
  for (let offset = 0; offset < total; offset += chunk.byteLength) digest.update(chunk);
  const sha256 = digest.digest("hex"),
    largeAccount = { ...account, mediaMaxMb: 512 };
  let streams = 0,
    cancelled = 0,
    published = 0;
  const metadata = asset({ kind: "file", byteLength: total, sha256, filename: "large.pdf", contentType: "application/pdf" });
  const client = {
    mediaAssets: async () => ({ items: [metadata] }),
    mediaContent: async () => assert.fail("Large files must not request an in-memory response"),
    mediaContentStream: async (_account: string, _asset: string, options: { maxBytes: number }) => {
      streams++;
      assert.equal(options.maxBytes, total);
      return {
        contentType: "application/pdf",
        stream: (async function* () {
          for (let offset = 0; offset < total; offset += chunk.byteLength) yield chunk;
        })(),
        cancel: async () => {
          cancelled++;
        },
      };
    },
  } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({
    client,
    account: largeAccount,
    message: { ...message, type: 49, appMessageType: 6 },
    core: {},
    saveMediaStream: async (stream, _mime, _subdir, max, filename, _hint, options) => {
      assert.equal(max, total);
      assert.equal(filename, "large.pdf");
      let received = 0;
      for await (const value of stream) received += (value as Uint8Array).byteLength;
      options?.assertCommitAllowed?.();
      published++;
      return { id: "managed", path: "/managed/large.pdf", size: received };
    },
  });
  assert.equal(published, 1);
  assert.equal(streams, 1);
  assert.equal(cancelled, 1);
  assert.equal(result.attachment?.path, "/managed/large.pdf");
  assert.equal(result.suppliedAssets?.[0].byteLength, total);
  assert.equal(result.suppliedAssets?.[0].sha256, sha256);
  assert.equal(result.suppliedAssets?.[0].role, "file_reference");
  assert.equal(result.mediaPath, undefined);
  const image = await prepareNativeAttachment({ client, account: largeAccount, message, core: {} });
  assert.equal(image.attachment?.status, "too_large");
  assert.equal(streams, 1);
});
test("expired native media never requests a transfer or invents a local path", async () => {
  const client = {
    mediaAssets: async () => ({ items: [asset({ state: "expired" })] }),
    transferMedia: async () => {
      throw Error("must not fetch");
    },
  } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({ client, account, message, core: {} });
  assert.equal(result.attachment?.status, "expired");
  assert.equal(result.mediaPath, undefined);
  assert.match(result.body, /expired/);
});
test("native media remains pending and unread while durable transfer is queued", async () => {
  const client = {
    mediaAssets: async () => ({ items: [asset({ state: "pending" })] }),
    transferMedia: async () => ({ id: "job", state: "queued" }),
  } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({ client, account, message, core: {}, waitMs: 0 });
  assert.equal(result.pending, true);
  assert.equal(result.mediaPath, undefined);
});
test("a pending video's raw message XML never reaches the attachment body", async () => {
  const video = { ...message, type: 43, body: '<msg><videomsg cdnvideourl="private" /></msg>' } as NativeMessage;
  const pending = asset({ kind: "video", state: "pending", contentType: "video/mp4", filename: "clip.mp4" });
  const client = {
    mediaAssets: async () => ({ items: [pending] }),
    transferMedia: async () => ({ id: "job", state: "queued" }),
  } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({ client, account, message: video, core: {}, waitMs: 0 });
  assert.equal(result.pending, true);
  assert.equal(result.body, "[video pending]");
  assert.doesNotMatch(result.body, /videomsg|cdnvideourl|private/);
});
test("native attachment hash failure occurs before OpenClaw managed storage", async () => {
  const client = {
    mediaAssets: async () => ({ items: [asset()] }),
    mediaContent: async () => ({ bytes: new Uint8Array([0]), contentType: "image/gif" }),
  } as unknown as NativeWeChatClient;
  await assert.rejects(prepareNativeAttachment({ client, account, message, core: {} }), /integrity/);
});
test("recalled media and a recalled download refresh remain terminal without another transfer", async () => {
  for (const queued of [false, true]) {
    let catalogs = 0,
      polls = 0,
      transfers = 0;
    const client = {
      mediaAssets: async () => ({ items: [asset({ state: queued && catalogs++ === 0 ? "pending" : "recalled", jobId: "old-job" })] }),
      job: async () => {
        polls++;
        return { id: "old-job", accountId: "a", assetId: "asset", kind: "download", state: "queued" };
      },
      transferMedia: async () => {
        transfers++;
        throw Error("must not transfer");
      },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message, core: {} });
    assert.equal(result.reason, "message_recalled");
    assert.equal(result.pending, false);
    assert.equal(result.retryable, false);
    assert.equal(result.attachment, undefined);
    assert.equal(result.mediaPath, undefined);
    assert.equal(transfers, 0);
    assert.equal(polls, queued ? 1 : 0);
  }
});
test("temporary incoming status GET failures retain the existing download job without another transfer", async () => {
  for (const failure of [
    new TypeError("synthetic fetch failure"),
    new DOMException("synthetic timeout", "TimeoutError"),
    new NativeApiError(503, "unavailable", true),
  ]) {
    let polls = 0,
      transfers = 0;
    const client = {
      mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => {
        polls++;
        throw failure;
      },
      transferMedia: async () => {
        transfers++;
        assert.fail("A known download cannot be resubmitted");
      },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message, core: {} });
    assert.equal(result.pending, true);
    assert.equal(result.retryable, true);
    assert.equal(result.jobId, "existing-download");
    assert.equal(result.attachment, undefined);
    assert.equal(polls, 1);
    assert.equal(transfers, 0);
    assert.ok(!JSON.stringify(result).includes("synthetic"));
  }
});
test("only a media tool renews a failed download the hub can renew; inbound delivery and old hubs report the failure", async () => {
  const failedJob = {
    id: "failed-download",
    accountId: "a",
    kind: "download",
    state: "failed",
    phase: "downloading",
    attempts: 1,
    cancelRequested: false,
    retryable: false,
    reason: "sticker_source_dns_not_public",
    assetId: "asset",
    sourceId: null,
    threadId: null,
    serverMessageId: null,
    completedBytes: 0,
    totalBytes: null,
    result: null,
    createdAt: "2026-11-29T12:00:00Z",
    updatedAt: "2026-11-29T12:00:01Z",
  } as MediaJob;
  const cases = [
    { name: "media tool, renewable", renewable: true, renewFailed: true, download: undefined, renews: true },
    { name: "inbound delivery, renewable", renewable: true, renewFailed: undefined, download: undefined, renews: false },
    { name: "media tool without download, renewable", renewable: true, renewFailed: true, download: false, renews: false, reportsRetryable: true },
    { name: "media tool, old hub", renewable: false, renewFailed: true, download: undefined, renews: false },
  ];
  for (const { name, renewable, renewFailed, download, renews, reportsRetryable = false } of cases) {
    let transfers = 0,
      downloaded = false;
    const failed = asset({
      kind: "sticker",
      state: "failed",
      actualVariant: null,
      byteLength: null,
      sha256: null,
      contentType: null,
      reason: "sticker_source_dns_not_public",
      retryable: renewable,
      jobId: failedJob.id,
    });
    const client = {
      mediaAssets: async () => ({ items: [downloaded ? asset({ kind: "sticker", jobId: "fresh-download" }) : failed] }),
      job: async (_account: string, id: string) => (id === failedJob.id ? failedJob : { ...failedJob, id, state: "available", reason: null }),
      transferMedia: async (_account: string, request: any) => {
        transfers++;
        assert.equal(request.messageId, "m");
        downloaded = true;
        return { ...failedJob, id: "fresh-download", state: "available", reason: null };
      },
      mediaContent: async () => ({ bytes, contentType: "image/gif" }),
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({
      client,
      account,
      message: { ...message, type: 47 },
      renewFailed,
      download,
      core: { channel: { media: { saveMediaBuffer: async () => ({ path: "/managed/sticker.gif" }) } } },
    });
    if (renews) {
      assert.equal(transfers, 1, name);
      assert.equal(result.pending, false, name);
      assert.equal(result.mediaPath, "/managed/sticker.gif", name);
    } else {
      assert.equal(transfers, 0, name);
      assert.equal(result.pending, false, name);
      assert.equal(result.retryable, reportsRetryable, name);
      assert.equal(result.reason, "sticker_source_dns_not_public", name);
      assert.equal(result.jobId, failedJob.id, name);
    }
  }
});
test("incoming status recovery preserves permanent errors, identity checks and caller scope invalidation", async () => {
  const permanent = new NativeApiError(403, "auth_required", false),
    unexpected = Error("unexpected status decoder failure");
  for (const failure of [permanent, unexpected]) {
    const client = {
      mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => {
        throw failure;
      },
    } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message, core: {} }), (error) => error === failure);
  }
  for (const code of ["media_source_changed", "media_identity_unavailable"]) {
    const client = {
      mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => {
        throw new NativeApiError(409, code, true);
      },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message, core: {} });
    assert.equal(result.pending, false);
    assert.equal(result.retryable, false);
    assert.equal(result.reason, code);
  }
  for (const mismatch of [{ id: "other-job" }, { accountId: "other" }, { kind: "send" }, { assetId: "other-asset" }]) {
    const client = {
      mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => ({ id: "existing-download", accountId: "a", assetId: "asset", kind: "download", state: "running", ...mismatch }),
    } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message, core: {} }), /identity does not match/);
  }
  for (const invalidation of ["abort", "policy"]) {
    const controller = new AbortController(),
      reason = Error("Caller scope ended");
    let invalidated = false;
    const client = {
      mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => {
        invalidated = true;
        if (invalidation === "abort") controller.abort(reason);
        throw new TypeError("synthetic fetch failure");
      },
    } as unknown as NativeWeChatClient;
    await assert.rejects(
      prepareNativeAttachment({
        client,
        account,
        message,
        core: {},
        signal: controller.signal,
        assertCurrent: () => {
          if (invalidated && invalidation === "policy") throw reason;
        },
      }),
      (error) => error === reason,
    );
  }
});
test("unbound or replaced media identities are terminal before saving and never refresh after transfer rejection", async () => {
  for (const code of ["media_identity_unavailable", "media_source_changed"])
    for (const stage of ["catalog", "content", "transfer"]) {
      let catalogs = 0,
        downloads = 0,
        reads = 0;
      const client = {
        mediaAssets: async () => {
          catalogs++;
          if (stage === "catalog") throw new NativeApiError(409, code, false);
          return { items: [asset({ state: stage === "transfer" ? "pending" : "available" })] };
        },
        mediaContent: async () => {
          reads++;
          throw new NativeApiError(409, code, false);
        },
        transferMedia: async () => {
          downloads++;
          throw new NativeApiError(409, code, false);
        },
      } as unknown as NativeWeChatClient;
      const result = await prepareNativeAttachment({
        client,
        account,
        message,
        core: { channel: { media: { saveMediaBuffer: async () => assert.fail("Unverified media must not be saved") } } },
      });
      assert.equal(result.attachment?.status, "unavailable");
      assert.equal(result.attachment?.path, undefined);
      assert.equal(result.pending, false);
      assert.equal(result.retryable, false);
      assert.equal(result.reason, code);
      assert.equal(result.mediaPath, undefined);
      assert.equal(catalogs, 1);
      assert.equal(downloads, stage === "transfer" ? 1 : 0);
      assert.equal(reads, stage === "content" ? 1 : 0);
    }
});

test("large model image has a separately bound preview while original bytes remain intact", async (t) => {
  const { readFile } = await import("node:fs/promises");
  const large = await readFile(new URL("../test/fixtures/native-model-large.png", import.meta.url));
  const originalHash = createHash("sha256").update(large).digest("hex");
  const directory = await mkdtemp(join(tmpdir(), "native-model-preview-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const cached = asset({ filename: "large.png", contentType: "image/png", byteLength: large.length, sha256: originalHash });
  const client = {
    mediaAssets: async () => ({ items: [cached] }),
    mediaContent: async () => ({ bytes: large, contentType: "image/png" }),
  } as unknown as NativeWeChatClient;
  const saved: Buffer[] = [];
  const result = await prepareNativeAttachment({
    client,
    account,
    message,
    cfg: {},
    core: {
      channel: {
        media: {
          saveMediaBuffer: async (buffer: Buffer, _mime: string, _subdir: string, _max: number, filename: string) => {
            const path = join(directory, filename);
            saved.push(buffer);
            await writeFile(path, buffer);
            return { path };
          },
        },
      },
    },
  });
  assert.equal(saved.length, 2);
  assert.deepEqual(saved[0], large);
  assert.equal(result.attachment?.quality, "full");
  const supplied = result.suppliedAssets![0];
  assert.equal(supplied.sourceSha256, originalHash);
  assert.notEqual(supplied.sha256, originalHash);
  assert.equal(supplied.mime, "image/jpeg");
  assert.equal(supplied.role, "model_image");
  assert.notEqual(supplied.path, supplied.sourcePath);
  assert.equal(
    createHash("sha256")
      .update(await readFile(supplied.path))
      .digest("hex"),
    supplied.sha256,
  );
  assert.equal(result.mediaPath, supplied.path);
  assert.match(result.body, /prepared still preview; original attached separately/);
  assert.ok(!result.body.includes(supplied.sourcePath!));
  assert.ok(!result.body.includes(supplied.path));
});

test("WXGF images and stickers keep original bytes while supplying a source-bound still preview", async (t) => {
  const { readFile } = await import("node:fs/promises");
  const original = Buffer.from("wxgf synthetic source bytes");
  const originalHash = createHash("sha256").update(original).digest("hex");
  const preview = await readFile(new URL("../test/fixtures/native-model.png", import.meta.url));
  const previewHash = createHash("sha256").update(preview).digest("hex");
  const directory = await mkdtemp(join(tmpdir(), "native-wxgf-preview-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  for (const type of [3, 47]) {
    const metadata = asset({
      kind: type === 47 ? "sticker" : "image",
      filename: "original.wxgf",
      contentType: "image/x-wxgf",
      byteLength: original.length,
      sha256: originalHash,
      animationFrames: null,
      preview: {
        sourceSha256: originalHash,
        sha256: previewHash,
        byteLength: preview.length,
        contentType: "image/png",
        filename: "preview.png",
        contentUrl: "/unused",
      },
    });
    const representations: unknown[] = [];
    const client = {
      mediaAssets: async () => ({ items: [metadata] }),
      mediaContent: async (_a: string, _id: string, options: any) => {
        representations.push(options.representation ?? "original");
        return options.representation === "preview"
          ? { bytes: preview, contentType: "image/png", sourceSha256: originalHash }
          : { bytes: original, contentType: "image/x-wxgf" };
      },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({
      client,
      account,
      message: { ...message, type },
      cfg: {},
      core: {
        channel: {
          media: {
            saveMediaBuffer: async (buffer: Buffer, _mime: string, _dir: string, _max: number, name: string) => {
              const path = join(directory, `${type}-${name}`);
              await writeFile(path, buffer);
              return { path };
            },
          },
        },
      },
    });
    assert.deepEqual(representations, ["original", "preview"]);
    assert.deepEqual(await readFile(result.attachment!.path!), original);
    const supplied = result.suppliedAssets![0];
    assert.equal(supplied.sourceSha256, originalHash);
    assert.equal(supplied.sha256, previewHash);
    assert.equal(supplied.sourceMime, "image/x-wxgf");
    assert.equal(supplied.mime, "image/png");
    assert.notEqual(supplied.path, supplied.sourcePath);
    assert.equal(result.mediaPath, supplied.path);
    assert.match(result.body, /WXGF still preview/);
  }
});

test("WXGF preview metadata and bytes cannot cross the original source boundary", async () => {
  const original = Buffer.from("wxgf synthetic source bytes"),
    originalHash = createHash("sha256").update(original).digest("hex");
  const preview = new Uint8Array([1, 2, 3]),
    previewHash = createHash("sha256").update(preview).digest("hex");
  for (const bad of ["metadata-source", "metadata-size", "content-source", "content-hash", "content-mime"]) {
    let previewReads = 0;
    const metadata = asset({
      contentType: "image/x-wxgf",
      byteLength: original.length,
      sha256: originalHash,
      preview: {
        sourceSha256: bad === "metadata-source" ? "f".repeat(64) : originalHash,
        sha256: previewHash,
        byteLength: bad === "metadata-size" ? 17 * 1024 * 1024 : preview.length,
        contentType: "image/png",
        filename: "preview.png",
        contentUrl: "/unused",
      },
    });
    const client = {
      mediaAssets: async () => ({ items: [metadata] }),
      mediaContent: async (_a: string, _id: string, options: any) => {
        if (options.representation !== "preview") return { bytes: original, contentType: "image/x-wxgf" };
        previewReads++;
        return {
          bytes: bad === "content-hash" ? new Uint8Array([0, 0, 0]) : preview,
          contentType: bad === "content-mime" ? "text/plain" : "image/png",
          sourceSha256: bad === "content-source" ? "f".repeat(64) : originalHash,
        };
      },
    } as unknown as NativeWeChatClient;
    await assert.rejects(
      prepareNativeAttachment({
        client,
        account,
        message,
        cfg: {},
        core: { channel: { media: { saveMediaBuffer: async () => ({ path: "/managed/original.wxgf" }) } } },
      }),
      /WXGF preview/,
    );
    assert.equal(previewReads, bad.startsWith("metadata-") ? 0 : 1);
  }
});

test("foreign account or message asset metadata never reaches content retrieval", async () => {
  for (const metadata of [asset({ accountId: "other" }), asset({ messageId: "other" })]) {
    let reads = 0;
    const client = {
      mediaAssets: async () => ({ items: [metadata] }),
      mediaContent: async () => {
        reads++;
        throw Error("must not read");
      },
    } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message, core: {} }), /identity/);
    assert.equal(reads, 0);
  }
});

test("Official Account article pushes with links preserve URLs and cover preview in OpenClaw input", async () => {
  const thumb = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const thumbHash = createHash("sha256").update(thumb).digest("hex");
  const metadata = asset({
    kind: "image",
    variant: "thumbnail",
    actualVariant: "thumbnail",
    contentType: "image/png",
    filename: "cover.png",
    byteLength: thumb.length,
    sha256: thumbHash,
  });
  const client = {
    mediaAssets: async () => ({ items: [metadata] }),
    mediaContent: async () => ({ bytes: new Uint8Array(thumb), contentType: "image/png" }),
  } as unknown as NativeWeChatClient;
  const oaMessage: NativeMessage = {
    ...message,
    type: 49,
    appMessageType: 5,
    link: {
      title: "Five quiet trails",
      description: "Routes and travel times",
      url: "https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=1&sn=s1",
      sourceName: "Harbour Hiking Club",
    },
    summary: {
      kind: "official_account_articles",
      accountName: "Harbour Hiking Club",
      accountId: "gh_sim_harbour",
      items: [
        {
          index: 0,
          title: "Five quiet trails",
          digest: "Routes and travel times",
          url: "https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=1&sn=s1",
          articleReadable: true,
        },
        {
          index: 1,
          title: "Packing for ridge fog",
          digest: "Layers and headlamps",
          url: "https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=2&sn=s2",
          articleReadable: true,
        },
      ],
    },
  };
  const result = await prepareNativeAttachment({
    client,
    account,
    message: oaMessage,
    core: {
      channel: {
        media: {
          saveMediaBuffer: async () => ({ path: "/managed/cover.png" }),
        },
      },
    },
  });
  assert.equal(result.pending, false);
  assert.equal(result.mediaPath, "/managed/cover.png");
  assert.ok(result.body.includes("https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=1&sn=s1"));
  assert.ok(result.body.includes("https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=2&sn=s2"));
  assert.ok(result.body.includes("Routes and travel times"));
  assert.ok(result.body.includes("[Link preview]"));
});
