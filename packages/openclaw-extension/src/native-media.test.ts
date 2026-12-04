import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, writeFile, truncate, rm } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { NATIVE_MAX_SOURCE_BYTES, NATIVE_MAX_VIDEO_SOURCE_BYTES, NativeApiError, NativeWeChatClient, type NativeMessage, type MediaAsset, type MediaJob } from "@agent-wechat/shared";
import { NativeMediaJobInspectionError, prepareNativeAttachment, sendNativeAttachment, waitNativeMediaJob, waitNativeMediaSendReceipts } from "./native-media.ts";
import { resolveWeChatAccount } from "./types.ts";
const account=resolveWeChatAccount({channels:{"agent-wechat":{backend:"native",native:{mode:"external",accountId:"a",endpoint:"http://127.0.0.1:6174",token: "synthetic-native-token-".repeat(3),consumerStateDir:"/unused"}}}})!;
const message={id:"m",accountId:"a",threadId:"u",type:3} as NativeMessage;
const bytes=new Uint8Array([71,73,70,56,57,97,1,2,3]);
const hash=createHash("sha256").update(bytes).digest("hex");
function asset(overrides:Partial<MediaAsset>={}):MediaAsset{return {id:"asset",accountId:"a",messageId:"m",kind:"image",variant:"original",actualVariant:"original",state:"available",contentType:"image/gif",byteLength:bytes.length,sha256:hash,filename:"animated.gif",expiresAt:null,reason:null,retryable:false,jobId:null,contentUrl:null,animationFrames:4,officialWriteback:"pending",...overrides};}
function sendJob(overrides: Partial<MediaJob> = {}): MediaJob { return { id: "job", accountId: "a", kind: "send", state: "accepted", phase: "completed", attempts: 1,
  cancelRequested: false, retryable: false, reason: null, assetId: null, sourceId: "upload", threadId: "filehelper", serverMessageId: "18446744073709551614",
  completedBytes: bytes.length, totalBytes: bytes.length, result: {}, createdAt: "2026-10-21T12:00:00Z", updatedAt: "2026-10-21T12:00:01Z", ...overrides }; }
test("native original media preserves exact bytes, managed path and explicit quality",async()=>{
  let saved=0;const client={mediaAssets:async()=>({items:[asset()]}),mediaContent:async()=>({bytes,contentType:"image/gif"})}as unknown as NativeWeChatClient;
  const result=await prepareNativeAttachment({client,account,message,core:{channel:{media:{saveMediaBuffer:async(buffer:Buffer,mime:string,_subdir:string,max:number,name:string)=>{saved++;assert.deepEqual(new Uint8Array(buffer),bytes);assert.equal(mime,"image/gif");assert.equal(name,"animated.gif");assert.equal(max,50*1024*1024);return{path:"/managed/animated.gif"};}}}}});
  assert.equal(saved,1);assert.equal(result.mediaPath,"/managed/animated.gif");assert.equal(result.attachment?.quality,"full");assert.equal(result.pending,false);
});
test("PDF attachments preserve exact source bytes as file references without image preparation", async t => {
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
  pdf += `xref\n0 5\n0000000000 65535 f \n${offsets.map(offset => `${String(offset).padStart(10, "0")} 00000 n \n`).join("")}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  const original = Buffer.from(pdf), originalHash = createHash("sha256").update(original).digest("hex");
  const directory = await mkdtemp(join(tmpdir(), "native-pdf-reference-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const metadata = asset({ kind: "file", filename: "synthetic.pdf", contentType: "application/octet-stream", byteLength: original.length,
    sha256: originalHash, animationFrames: null, expiresAt: 1 });
  const calls: string[] = [];
  const client = { mediaAssets: async () => ({ items: [metadata] }), mediaContent: async () => assert.fail("Files stream into managed storage"),
    mediaContentStream: async (_account: string, _id: string, options: any) => {
      calls.push("original"); assert.equal(options.representation, undefined);
      return { contentType: "application/octet-stream", stream: (async function* () { yield original.subarray(0, 7); yield original.subarray(7); })(), cancel: async () => {} };
    }, transferMedia: async () => { throw Error("Cached PDF must not request a transfer"); } } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({ client, account, message: { ...message, type: 49, appMessageType: 6 },
    cfg: { get agents() { throw Error("PDF must not enter image preparation"); } },
    core: { channel: { media: { saveMediaBuffer: async () => assert.fail("Files are not buffered") } } },
    saveMediaStream: (async (stream: AsyncIterable<Uint8Array>, mime: string, subdir: string, _max: number, filename: string, _hint: undefined, options: any) => {
      const chunks: Buffer[] = []; for await (const chunk of stream) chunks.push(Buffer.from(chunk)); const buffer = Buffer.concat(chunks);
      calls.push("save"); assert.deepEqual(buffer, original); assert.equal(mime, "application/octet-stream"); assert.equal(subdir, "inbound");
      options?.assertCommitAllowed?.(); const path = join(directory, filename); await writeFile(path, buffer); return { id: filename, path, size: buffer.length };
    }) as any });
  assert.deepEqual(calls, ["original", "save"]);
  assert.equal(result.pending, false); assert.equal(result.attachment?.status, "ready"); assert.equal(result.attachment.kind, "file");
  assert.deepEqual(await readFile(result.attachment.path!), original);
  assert.equal(result.mediaPath, undefined); assert.equal(result.mediaMime, "application/octet-stream");
  assert.match(result.body, /^\[File: [^\]\n]+\]$/); assert.ok(!result.body.includes(result.attachment.path!));
  assert.equal(result.suppliedAssets?.length, 1);
  const supplied = result.suppliedAssets![0];
  assert.equal(supplied.role, "file_reference"); assert.equal(supplied.kind, "file"); assert.equal(supplied.runtimeMedia, false);
  assert.equal(supplied.path, result.attachment.path); assert.equal(supplied.sourcePath, supplied.path);
  assert.equal(supplied.sha256, originalHash); assert.equal(supplied.sourceSha256, originalHash); assert.equal(supplied.byteLength, original.length);
  assert.equal(createHash("sha256").update(await readFile(supplied.path)).digest("hex"), originalHash);
});
test("received videos stream into managed storage as runtime media, and a changed stream is never kept", async () => {
  const video = Buffer.concat([Buffer.from([0, 0, 0, 16, 102, 116, 121, 112, 105, 115, 111, 109, 0, 0, 2, 0]), Buffer.alloc(200_000, 7)]);
  const sha256 = createHash("sha256").update(video).digest("hex");
  const metadata = asset({ kind: "video", variant: "normal", actualVariant: "normal", contentType: "video/mp4", filename: "clip.mp4", byteLength: video.length, sha256 });
  for (const changed of [false, true]) {
    const delivered = Buffer.from(video); if (changed) delivered[delivered.length - 1] ^= 1;
    let committed = 0, cancelled = 0;
    const client = { mediaAssets: async () => ({ items: [metadata] }), mediaContent: async () => assert.fail("Videos must not be read into memory"),
      mediaContentStream: async () => ({ contentType: "video/mp4", cancel: async () => { cancelled++; },
        stream: (async function* () { for (let offset = 0; offset < delivered.length; offset += 65536) yield delivered.subarray(offset, offset + 65536); })() }) } as unknown as NativeWeChatClient;
    const saveMediaStream: any = async (stream: AsyncIterable<Uint8Array>, mime: string, _subdir: string, _max: number, filename: string, _hint: undefined, options: any) => {
      let size = 0; for await (const chunk of stream) size += chunk.byteLength;
      // Like OpenClaw's store, a file is committed only after the whole stream was read.
      options?.assertCommitAllowed?.(); committed++; assert.equal(mime, "video/mp4"); return { id: filename, path: `/managed/${filename}`, size };
    };
    const work = prepareNativeAttachment({ client, account, message: { ...message, type: 43 }, core: {}, saveMediaStream });
    if (changed) { await assert.rejects(work, /integrity/); assert.equal(committed, 0); assert.equal(cancelled, 1); continue; }
    const result = await work;
    assert.equal(committed, 1); assert.equal(cancelled, 1);
    assert.equal(result.attachment?.kind, "video"); assert.equal(result.attachment?.status, "ready"); assert.equal(result.mediaPath, "/managed/clip.mp4");
    assert.equal(result.mediaMime, "video/mp4");
    const supplied = result.suppliedAssets![0];
    assert.equal(supplied.kind, "video"); assert.equal(supplied.runtimeMedia, true); assert.equal(supplied.role, "file_reference");
    assert.equal(supplied.sha256, sha256); assert.equal(supplied.byteLength, video.length); assert.equal(supplied.path, "/managed/clip.mp4");
  }
});
test("a 512 MiB file streams into managed storage and non-file retrieval keeps its existing bound", async () => {
  const chunk = new Uint8Array(64 * 1024), total = 512 * 1024 * 1024, digest = createHash("sha256");
  for (let offset = 0; offset < total; offset += chunk.byteLength) digest.update(chunk);
  const sha256 = digest.digest("hex"), largeAccount = { ...account, mediaMaxMb: 512 };
  let streams = 0, cancelled = 0, published = 0;
  const metadata = asset({ kind: "file", byteLength: total, sha256, filename: "large.pdf", contentType: "application/pdf" });
  const client = { mediaAssets: async () => ({ items: [metadata] }), mediaContent: async () => assert.fail("Large files must not request an in-memory response"),
    mediaContentStream: async (_account: string, _asset: string, options: { maxBytes: number }) => {
      streams++; assert.equal(options.maxBytes, total);
      return { contentType: "application/pdf", stream: (async function* () { for (let offset = 0; offset < total; offset += chunk.byteLength) yield chunk; })(), cancel: async () => { cancelled++; } };
    } } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({ client, account: largeAccount, message: { ...message, type: 49, appMessageType: 6 }, core: {},
    saveMediaStream: async (stream, _mime, _subdir, max, filename, _hint, options) => {
      assert.equal(max, total); assert.equal(filename, "large.pdf"); let received = 0;
      for await (const value of stream) received += (value as Uint8Array).byteLength;
      options?.assertCommitAllowed?.(); published++; return { id: "managed", path: "/managed/large.pdf", size: received };
    } });
  assert.equal(published, 1); assert.equal(streams, 1); assert.equal(cancelled, 1); assert.equal(result.attachment?.path, "/managed/large.pdf");
  assert.equal(result.suppliedAssets?.[0].byteLength, total); assert.equal(result.suppliedAssets?.[0].sha256, sha256);
  assert.equal(result.suppliedAssets?.[0].role, "file_reference"); assert.equal(result.mediaPath, undefined);
  const image = await prepareNativeAttachment({ client, account: largeAccount, message, core: {} });
  assert.equal(image.attachment?.status, "too_large"); assert.equal(streams, 1);
});
test("expired native media never requests a transfer or invents a local path",async()=>{
  const client={mediaAssets:async()=>({items:[asset({state:"expired"})]}),transferMedia:async()=>{throw Error("must not fetch");}}as unknown as NativeWeChatClient;
  const result=await prepareNativeAttachment({client,account,message,core:{}});assert.equal(result.attachment?.status,"expired");assert.equal(result.mediaPath,undefined);assert.match(result.body,/expired/);
});
test("native media remains pending and unread while durable transfer is queued",async()=>{
  const client={mediaAssets:async()=>({items:[asset({state:"pending"})]}),transferMedia:async()=>({id:"job",state:"queued"})}as unknown as NativeWeChatClient;
  const result=await prepareNativeAttachment({client,account,message,core:{},waitMs:0});assert.equal(result.pending,true);assert.equal(result.mediaPath,undefined);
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
test("native attachment hash failure occurs before OpenClaw managed storage",async()=>{
  const client={mediaAssets:async()=>({items:[asset()]}),mediaContent:async()=>({bytes:new Uint8Array([0]),contentType:"image/gif"})}as unknown as NativeWeChatClient;
  await assert.rejects(prepareNativeAttachment({client,account,message,core:{}}),/integrity/);
});
test("native outbound ordinary audio stays file and explicit voice stays voice",async t=>{
  const directory=await mkdtemp(join(tmpdir(),"native-audio-fixture-"));t.after(()=>rm(directory,{recursive:true,force:true}));const path=join(directory,"fixture.wav");await writeFile(path,bytes);
  const kinds:string[]=[];let submissions=0;const client={upload:async()=>({id:"upload"}),sendMedia:async(_account:string,input:any,key:string)=>{submissions++;kinds.push(input.kind);assert.equal(key,"stable-key");return sendJob({result:{messageIds:["msg"],chunks:[{state:"accepted",serverMessageId:"18446744073709551614"}]}});}}as unknown as NativeWeChatClient;
  await sendNativeAttachment(client,account,"filehelper",path,false,"stable-key");await sendNativeAttachment(client,account,"filehelper",path,true,"stable-key");assert.deepEqual(kinds,["file","voice"]);assert.equal(submissions,2);
});
test("OpenClaw image sends request original quality and image documents remain files", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-image-quality-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "image.png"); await writeFile(path, bytes);
  const selected: any[] = [];
  const client = { upload: async () => ({ id: "image-source" }),
    sendMedia: async (_account: string, input: any) => { selected.push(input); return sendJob({ result: { messageIds: ["stored"] } }); },
    message: async () => ({ id: "stored", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  await sendNativeAttachment(client, account, "filehelper", path, false, "image-original");
  await sendNativeAttachment(client, account, "filehelper", path, false, "image-document", undefined, { forceDocument: true });
  assert.deepEqual(selected.map(request => [request.kind, request.imageQuality, request.videoQuality]), [["image", "original", undefined], ["file", undefined, undefined]]);
  assert.equal(selected[0].sourceId, "image-source");
});
test("video quality reaches the native request, account and video limits apply before staging, and document mode preserves file selection", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-video-options-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "source.mp4"); await writeFile(path, new Uint8Array(1)); await truncate(path, 50 * 1024 * 1024);
  const selected: any[] = []; let uploads = 0;
  const client = { upload: async (_a: string, source: Blob) => { uploads++; assert.ok(source instanceof Blob); assert.equal(source.size, 50 * 1024 * 1024); return { id: "source" }; },
    sendMedia: async (_a: string, input: any) => { selected.push(input); return sendJob({ result: { messageIds: ["stored"] } }); },
    message: async () => ({ id: "stored", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  for (const videoQuality of [undefined, "normal", "original"] as const) await sendNativeAttachment(client, account, "filehelper", path, false, `video-${videoQuality}`, undefined, { videoQuality });
  assert.deepEqual(selected.map(request => [request.kind, request.videoQuality]), [["video", "normal"], ["video", "normal"], ["video", "original"]]);
  await sendNativeAttachment(client, account, "filehelper", path, false, "document", undefined, { forceDocument: true });
  assert.equal(selected[3].kind, "file"); assert.equal(selected[3].videoQuality, undefined);
  await truncate(path, 50 * 1024 * 1024 + 1);
  await assert.rejects(sendNativeAttachment(client, account, "filehelper", path, false, "above-account-limit"), /bounded regular file/);
  assert.equal(NATIVE_MAX_VIDEO_SOURCE_BYTES, 512 * 1024 * 1024);
  await truncate(path, NATIVE_MAX_VIDEO_SOURCE_BYTES + 1);
  await assert.rejects(sendNativeAttachment(client, { ...account, mediaMaxMb: 1024 }, "filehelper", path, false, "too-large"), /bounded regular file/);
  assert.equal(uploads, 4);
});
test("document/quality conflicts and quality on a non-video fail before staging", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-invalid-video-options-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "image.png"); await writeFile(path, bytes); let uploads = 0;
  const client = { upload: async () => { uploads++; assert.fail("Invalid options must not stage a source"); } } as unknown as NativeWeChatClient;
  await assert.rejects(sendNativeAttachment(client, account, "filehelper", path, false, "invalid", undefined, { videoQuality: "original" }), /requires a video attachment/);
  await assert.rejects(sendNativeAttachment(client, account, "filehelper", path, false, "invalid", undefined, { videoQuality: "original", forceDocument: true }), /cannot also request/);
  await assert.rejects(sendNativeAttachment(client, account, "filehelper", path, true, "invalid", undefined, { forceDocument: true }), /cannot also request/);
  assert.equal(uploads, 0);
});
test("the exact 512 MiB file limit is staged without reading it into memory and other kinds keep their limits", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-file-size-")); t.after(() => rm(directory, { recursive: true, force: true }));
  let uploads = 0, sends = 0;
  const largeAccount = { ...account, mediaMaxMb: 512 };
  const client = { upload: async (_a: string, content: Blob) => { uploads++; assert.ok(content instanceof Blob); assert.equal(content.size, 512 * 1024 * 1024); return { id: "upload" }; },
    sendMedia: async (_a: string, input: any, key: string) => { sends++; assert.equal(input.kind, "file"); assert.equal(key, "large-stable"); return sendJob({ result: { messageIds: ["stored-file"] } }); },
    message: async () => ({ id: "stored-file", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  const file = join(directory, "synthetic.bin"); await writeFile(file, new Uint8Array(1)); await truncate(file, 512 * 1024 * 1024);
  assert.equal(NATIVE_MAX_SOURCE_BYTES, 512 * 1024 * 1024);
  const result = await sendNativeAttachment(client, largeAccount, "filehelper", file, false, "large-stable");
  assert.equal(result.messageId, "stored-file"); assert.equal(uploads, 1); assert.equal(sends, 1);
  await assert.rejects(sendNativeAttachment(client, { ...account, mediaMaxMb: 25 }, "filehelper", file), /bounded regular file/);
  await truncate(file, 512 * 1024 * 1024 + 1);
  await assert.rejects(sendNativeAttachment(client, { ...largeAccount, mediaMaxMb: 1024 }, "filehelper", file), /bounded regular file/);
  for (const [extension, voice] of [["jpg", false], ["mp4", false], ["wav", true]] as const) {
    const path = join(directory, `synthetic.${extension}`); await writeFile(path, new Uint8Array(1)); await truncate(path, extension === "mp4" ? NATIVE_MAX_VIDEO_SOURCE_BYTES + 1 : 25 * 1024 * 1024 - 16);
    await assert.rejects(sendNativeAttachment(client, { ...largeAccount, mediaMaxMb: 1024 }, "filehelper", path, voice), /bounded regular file/);
  }
  assert.equal(uploads, 1); assert.equal(sends, 1);
});
test("remote image metadata selects the ordinary bound before staging bytes", async t => {
  let cancelled = 0, uploads = 0;
  t.mock.method(globalThis, "fetch", async () => new Response(new ReadableStream({ cancel() { cancelled++; } }), {
    headers: { "content-type": "image/jpeg", "content-length": String(25 * 1024 * 1024 - 16) },
  }));
  const client = { upload: async () => { uploads++; throw Error("must not stage"); } } as unknown as NativeWeChatClient;
  await assert.rejects(sendNativeAttachment(client, account, "filehelper", "https://example.invalid/file.bin"), /configured size/);
  assert.equal(cancelled, 1); assert.equal(uploads, 0);
});
test("remote ordinary files spool exact bytes for one upload and release the private source", async t => {
  t.mock.method(globalThis, "fetch", async () => new Response(bytes, { headers: { "content-type": "application/pdf", "content-length": String(bytes.length) } }));
  let uploaded: Blob | undefined, uploads = 0, sends = 0;
  const client = { upload: async (_account: string, blob: Blob) => { uploads++; uploaded = blob; assert.deepEqual(new Uint8Array(await blob.arrayBuffer()), bytes); return { id: "upload" }; },
    sendMedia: async () => { sends++; return sendJob({ result: { messageIds: ["stored-file"] } }); },
    message: async () => ({ id: "stored-file", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }) } as unknown as NativeWeChatClient;
  assert.equal((await sendNativeAttachment(client, account, "filehelper", "https://example.invalid/file.pdf", false, "remote-key")).messageId, "stored-file");
  assert.equal(uploads, 1); assert.equal(sends, 1); await assert.rejects(uploaded!.arrayBuffer());
});
function voiceClient(staged: string[], kinds: string[]): NativeWeChatClient {
  return { upload: async (_a: string, _blob: Blob, filename: string, mime: string) => { staged.push(`${filename} ${mime}`); return { id: "upload" }; },
    sendMedia: async (_a: string, input: { kind: string }) => { kinds.push(input.kind); return sendJob({ result: { messageIds: ["msg_voice"], chunks: [{ state: "accepted", serverMessageId: "18446744073709551614" }] } }); },
    message: async () => ({ id: "msg_voice", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }) } as unknown as NativeWeChatClient;
}
test("voice sends accept Opus, CAF and AMR files and reject other names before dispatch", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-voice-names-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const staged: string[] = [], kinds: string[] = [];
  for (const name of ["speech.opus", "note.OGA", "memo.caf", "note.amr"]) {
    const path = join(directory, name); await writeFile(path, bytes);
    assert.equal((await sendNativeAttachment(voiceClient(staged, kinds), account, "filehelper", path, true, `voice-${name}`)).messageId, "msg_voice");
  }
  assert.deepEqual(staged, ["speech.opus audio/ogg", "note.OGA audio/ogg", "memo.caf audio/x-caf", "note.amr audio/amr"]);
  assert.deepEqual(kinds, ["voice", "voice", "voice", "voice"]);
  const opus = join(directory, "speech.opus"), unknown = join(directory, "speech.bin"); await writeFile(unknown, bytes); let dispatched = 0;
  assert.equal((await sendNativeAttachment(voiceClient(staged, kinds), account, "filehelper", opus, false, "ordinary-opus")).messageId, "msg_voice");
  assert.equal(kinds.at(-1), "file", "Opus without voice stays an ordinary file");
  await assert.rejects(sendNativeAttachment(voiceClient(staged, kinds), account, "filehelper", unknown, true, "voice-unknown", async () => { dispatched++; }), /explicit audio attachment/);
  assert.equal(dispatched, 0, "An unsupported local voice source fails before the dispatch mark"); assert.equal(staged.length, 5);
});
test("remote voice uses the file name when the server labels audio generically", async t => {
  let declared = "application/octet-stream";
  t.mock.method(globalThis, "fetch", async () => new Response(bytes, { headers: { "content-type": declared, "content-length": String(bytes.length) } }));
  const staged: string[] = [], kinds: string[] = [];
  await sendNativeAttachment(voiceClient(staged, kinds), account, "filehelper", "https://example.invalid/tts/speech.opus", true, "remote-opus");
  declared = "audio/opus"; await sendNativeAttachment(voiceClient(staged, kinds), account, "filehelper", "https://example.invalid/voice", true, "remote-declared");
  declared = "application/octet-stream";
  await assert.rejects(sendNativeAttachment(voiceClient(staged, kinds), account, "filehelper", "https://example.invalid/speech.bin", true, "remote-unknown"), /explicit audio attachment/);
  assert.deepEqual(staged, ["speech.opus audio/ogg", "voice audio/opus"]); assert.deepEqual(kinds, ["voice", "voice"]);
});
test("original image and large file polling allow long transfers without resubmission", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-large-file-wait-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "synthetic.bin"); await writeFile(path, new Uint8Array(1)); await truncate(path, 26 * 1024 * 1024);
  const photo = join(directory, "photo.jpg"); await writeFile(photo, bytes);
  let clock = 0; t.mock.method(Date, "now", () => clock);
  for (const source of [path, photo]) for (const completes of [true, false]) {
    clock = 0; let uploads = 0, sends = 0, polls = 0;
    const initial = sendJob({ state: "running", phase: "uploading" });
    const client = { upload: async () => { uploads++; return { id: "upload" }; },
      sendMedia: async (_a: string, input: any, key: string) => { sends++; assert.equal(key, "same-large-key"); assert.equal(input.imageQuality, source === photo ? "original" : undefined); return initial; },
      job: async (a: string, id: string) => { polls++; clock += completes ? 12 * 60000 : 20 * 60000; assert.equal(a, "a"); assert.equal(id, initial.id);
        return completes && clock >= 30 * 60000 ? sendJob({ result: { messageIds: ["stored-file"] } }) : initial; },
      message: async () => ({ id: "stored-file", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
      retryJob: async () => assert.fail("Polling cannot retry a send"),
    } as unknown as NativeWeChatClient;
    if (completes) assert.equal((await sendNativeAttachment(client, account, "filehelper", source, false, "same-large-key")).messageId, "stored-file");
    else await assert.rejects(sendNativeAttachment(client, account, "filehelper", source, false, "same-large-key"), /job job requires inspection.*do not automatically resend/);
    assert.equal(uploads, 1); assert.equal(sends, 1); assert.equal(polls, 3);
  }
});
test("a failed status poll retains the submitted media job without another POST or private error content", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-send-poll-error-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "synthetic.pdf"); await writeFile(path, bytes);
  for (const failure of [new DOMException("synthetic-private-response", "TimeoutError"), new Error("synthetic-private-response")]) {
    let uploads = 0, sends = 0, polls = 0;
    const client = new NativeWeChatClient({ baseUrl: "http://127.0.0.1:6174", token: "synthetic-api-token", fetch: async (input, init) => {
      const url = new URL(String(input));
      if (url.pathname === "/v1/accounts/a/uploads" && init?.method === "POST") {
        uploads++; return Response.json({ id: "upload" }, { status: 201 });
      }
      if (url.pathname === "/v1/accounts/a/sends" && init?.method === "POST") {
        sends++; assert.equal(new Headers(init.headers).get("Idempotency-Key"), "stable-poll-key");
        return Response.json(sendJob({ id: "known-submitted-job", state: "running", phase: "readback", serverMessageId: null }), { status: 202 });
      }
      if (url.pathname === "/v1/accounts/a/jobs/known-submitted-job" && !init?.method) { polls++; throw failure; }
      assert.fail(`Unexpected request ${init?.method ?? "GET"} ${url.pathname}`);
    } });
    await assert.rejects(sendNativeAttachment(client, account, "filehelper", path, false, "stable-poll-key"), (error: unknown) => {
      assert.ok(error instanceof NativeMediaJobInspectionError);
      assert.equal(error.jobId, "known-submitted-job"); assert.equal(error.accountId, "a"); assert.equal(error.threadId, "filehelper");
      assert.equal(error.idempotencyKey, "stable-poll-key"); assert.equal(error.state, "running"); assert.equal(error.reason, "status_unavailable");
      assert.equal(error.retryable, false); assert.match(error.message, /known-submitted-job.*do not automatically resend/);
      assert.equal(error.cause, undefined);
      for (const sensitive of ["synthetic-private-response", "synthetic-api-token"]) {
        assert.ok(!String(error).includes(sensitive)); assert.ok(!JSON.stringify(error).includes(sensitive));
      }
      return true;
    });
    assert.equal(uploads, 1); assert.equal(sends, 1); assert.equal(polls, 1);
  }
});
test("caller cancellation still leaves media polling with the original abort reason", async () => {
  const controller = new AbortController(), reason = new Error("caller stopped waiting"); controller.abort(reason);
  const client = { job: async () => assert.fail("Cancelled callers must not poll or resubmit") } as unknown as NativeWeChatClient;
  await assert.rejects(waitNativeMediaJob(client, "a", sendJob({ state: "running" }), 300000, controller.signal), error => error === reason);
});
test("outbound media returns verified stored receipts and a recall during upload prevents submission", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-send-receipt-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav"); await writeFile(path, bytes);
  let sent = 0, invalidated = false;
  const client = { upload: async () => { invalidated = true; return { id: "upload" }; },
    sendMedia: async () => { sent++; return sendJob({ result: { messageIds: ["msg_voice"] } }); },
    message: async () => ({ id: "msg_voice", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
  } as unknown as NativeWeChatClient;
  await assert.rejects(sendNativeAttachment(client, account, "filehelper", path, false, "stable", async () => {
    if (invalidated) throw Error("input recalled during upload");
  }), /input recalled/);
  assert.equal(sent, 0);
  const result = await sendNativeAttachment(client, account, "filehelper", path, false, "another-target");
  assert.equal(sent, 1); assert.equal(result.messageId, "msg_voice"); assert.equal(result.meta.receiptState, "verified");
  assert.equal(result.meta.serverId, "18446744073709551614"); assert.equal(result.meta.jobId, "job");
});
test("accepted media and split voice wait for complete stored receipts using only the same job reads", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-delayed-send-receipt-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav"); await writeFile(path, bytes);
  for (const voice of [false, true]) {
    let uploads = 0, sends = 0, polls = 0, reads = 0;
    const chunks = voice ? [{ state: "accepted", serverMessageId: "9007199254740999" }, { state: "accepted", serverMessageId: "18446744073709551614" }] : undefined;
    const initial = sendJob({ result: { nativeReceipt: { status: "server_accepted" }, uploadReadbackVerified: true, verifiedSha256: hash, ...(chunks ? { chunks } : {}) } });
    const client = { upload: async () => { uploads++; return { id: "upload" }; }, sendMedia: async () => { sends++; return initial; },
      job: async (a: string, id: string, signal: AbortSignal) => {
        assert.equal(a, "a"); assert.equal(id, initial.id); assert.equal(signal.aborted, false); polls++;
        return { ...initial, result: { ...initial.result as object, messageIds: polls === 1 ? voice ? ["msg_1"] : undefined : voice ? ["msg_1", "msg_2"] : ["msg_1"], profileProjection: polls === 1 ? "pending" : "complete" } };
      }, message: async (a: string, id: string) => { reads++; assert.equal(polls, 2); assert.equal(a, "a");
        return { id, accountId: a, threadId: "filehelper", direction: "outgoing", serverId: voice && id === "msg_1" ? "9007199254740999" : "18446744073709551614" }; },
      retryJob: async () => assert.fail("Receipt waiting cannot retry a send"), transferMedia: async () => assert.fail("Receipt waiting cannot transfer media"),
    } as unknown as NativeWeChatClient;
    const result = await sendNativeAttachment(client, account, "filehelper", path, voice, "stable-delayed-receipt");
    assert.equal(result.messageId, "msg_1"); assert.equal(result.meta.receiptState, "verified"); assert.equal(result.meta.jobId, initial.id);
    assert.equal((result.meta.messageIds as unknown[]).length, voice ? 2 : 1);
    assert.equal(uploads, 1); assert.equal(sends, 1); assert.equal(polls, 2); assert.equal(reads, voice ? 2 : 1);
  }
});
test("original image receipts can finish after acceptance without another upload or send", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-image-receipt-wait-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "photo.jpg"); await writeFile(path, bytes);
  let clock = 0, uploads = 0, sends = 0, polls = 0;
  t.mock.method(Date, "now", () => clock);
  const initial = sendJob({ result: { nativeReceipt: { status: "server_accepted" }, uploadReadbackVerified: true } });
  const client = { upload: async () => { uploads++; return { id: "upload" }; },
    sendMedia: async (_account: string, input: any) => { sends++; assert.equal(input.imageQuality, "original"); return initial; },
    job: async (accountId: string, id: string) => { polls++; clock += 15000; assert.equal(accountId, "a"); assert.equal(id, initial.id);
      return { ...initial, result: { messageIds: polls === 2 ? ["stored-image"] : undefined, profileProjection: polls === 2 ? "complete" : "pending" } }; },
    message: async () => ({ id: "stored-image", accountId: "a", threadId: "filehelper", direction: "outgoing", serverId: "18446744073709551614" }),
    retryJob: async () => assert.fail("Receipt waiting must not retry"), transferMedia: async () => assert.fail("Receipt waiting must not transfer"),
  } as unknown as NativeWeChatClient;
  const result = await sendNativeAttachment(client, account, "filehelper", path, false, "stable-original-image");
  assert.equal(result.meta.receiptState, "verified"); assert.equal(result.messageId, "stored-image");
  assert.equal(uploads, 1); assert.equal(sends, 1); assert.equal(polls, 2);
});
test("missing or foreign receipt job reads remain explicit uncertainty without another send", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-missing-send-receipt-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav"); await writeFile(path, bytes);
  for (const mismatch of ["unavailable", "id", "accountId", "threadId", "kind", "sourceId", "serverMessageId"]) {
    let sends = 0, polls = 0;
    const initial = sendJob(), client = { upload: async () => ({ id: "upload" }), sendMedia: async () => { sends++; return initial; },
      job: async () => { polls++; if (mismatch === "unavailable") throw Error("Job read unavailable");
        return { ...initial, [mismatch]: "another-target", result: { messageIds: ["foreign_message"], profileProjection: "complete" } }; },
      message: async () => assert.fail("Unbound job receipts cannot be verified as this send"),
    } as unknown as NativeWeChatClient;
    const result = await sendNativeAttachment(client, account, "filehelper", path, false, "stable-missing-receipt");
    assert.equal(result.messageId, ""); assert.equal(result.meta.receiptState, "needs_review"); assert.equal(result.meta.retryable, false);
    assert.equal(result.meta.jobId, initial.id); assert.deepEqual(result.meta.messageIds, []); assert.match(String(result.meta.note), /do not resend/);
    assert.equal(sends, 1); assert.equal(polls, 1);
  }
  const initial = sendJob(); let polls = 0;
  assert.equal(await waitNativeMediaSendReceipts({ job: async () => { polls++; return initial; } } as unknown as NativeWeChatClient, "a", "filehelper", initial, false, 0), initial);
  assert.equal(polls, 0, "A bounded receipt wait must preserve the incomplete job at its deadline");
});
test("failed partial and uncertain media jobs stop without polling or resubmission", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-terminal-send-receipt-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const path = join(directory, "fixture.wav"); await writeFile(path, bytes);
  for (const state of ["failed", "partial", "needs_review"]) {
    let sends = 0, polls = 0;
    const client = { upload: async () => ({ id: "upload" }), sendMedia: async () => { sends++; return sendJob({ state, result: { messageIds: ["partial"] } }); },
      job: async () => { polls++; assert.fail("A terminal send cannot be polled for more receipts"); },
    } as unknown as NativeWeChatClient;
    await assert.rejects(sendNativeAttachment(client, account, "filehelper", path, true, "stable-terminal-receipt"), /requires inspection/);
    assert.equal(sends, 1); assert.equal(polls, 0);
  }
  let polls = 0;
  const client = { upload: async () => ({ id: "upload" }), sendMedia: async () => sendJob({ result: { messageIds: ["partial"],
    chunks: [{ state: "accepted", serverMessageId: "9007199254740999" }, { state: "needs_review" }] } }),
    job: async () => { polls++; assert.fail("Partial chunks cannot become another send attempt"); }, message: async () => assert.fail("Partial voice cannot be a full verified delivery"),
  } as unknown as NativeWeChatClient;
  const result = await sendNativeAttachment(client, account, "filehelper", path, true, "stable-partial-chunks");
  assert.equal(result.meta.receiptState, "needs_review"); assert.equal(result.messageId, ""); assert.equal(polls, 0);
});
test("recalled media and a recalled download refresh remain terminal without another transfer", async () => {
  for (const queued of [false, true]) {
    let catalogs = 0, polls = 0, transfers = 0;
    const client = { mediaAssets: async () => ({ items: [asset({ state: queued && catalogs++ === 0 ? "pending" : "recalled", jobId: "old-job" })] }),
      job: async () => { polls++; return { id: "old-job", accountId: "a", assetId: "asset", kind: "download", state: "queued" }; },
      transferMedia: async () => { transfers++; throw Error("must not transfer"); },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message, core: {} });
    assert.equal(result.reason, "message_recalled"); assert.equal(result.pending, false); assert.equal(result.retryable, false);
    assert.equal(result.attachment, undefined); assert.equal(result.mediaPath, undefined); assert.equal(transfers, 0); assert.equal(polls, queued ? 1 : 0);
  }
});
test("temporary incoming status GET failures retain the existing download job without another transfer", async () => {
  for (const failure of [new TypeError("synthetic fetch failure"), new DOMException("synthetic timeout", "TimeoutError"), new NativeApiError(503, "unavailable", true)]) {
    let polls = 0, transfers = 0;
    const client = { mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => { polls++; throw failure; }, transferMedia: async () => { transfers++; assert.fail("A known download cannot be resubmitted"); },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message, core: {} });
    assert.equal(result.pending, true); assert.equal(result.retryable, true); assert.equal(result.jobId, "existing-download");
    assert.equal(result.attachment, undefined); assert.equal(polls, 1); assert.equal(transfers, 0);
    assert.ok(!JSON.stringify(result).includes("synthetic"));
  }
});
test("only a media tool renews a failed download the hub can renew; inbound delivery and old hubs report the failure", async () => {
  const failedJob = { id: "failed-download", accountId: "a", kind: "download", state: "failed", phase: "downloading", attempts: 1, cancelRequested: false,
    retryable: false, reason: "sticker_source_dns_not_public", assetId: "asset", sourceId: null, threadId: null, serverMessageId: null,
    completedBytes: 0, totalBytes: null, result: null, createdAt: "2026-11-29T12:00:00Z", updatedAt: "2026-11-29T12:00:01Z" } as MediaJob;
  const cases = [
    { name: "media tool, renewable", renewable: true, renewFailed: true, download: undefined, renews: true },
    { name: "inbound delivery, renewable", renewable: true, renewFailed: undefined, download: undefined, renews: false },
    { name: "media tool without download, renewable", renewable: true, renewFailed: true, download: false, renews: false, reportsRetryable: true },
    { name: "media tool, old hub", renewable: false, renewFailed: true, download: undefined, renews: false },
  ];
  for (const { name, renewable, renewFailed, download, renews, reportsRetryable = false } of cases) {
    let transfers = 0, downloaded = false;
    const failed = asset({ kind: "sticker", state: "failed", actualVariant: null, byteLength: null, sha256: null, contentType: null,
      reason: "sticker_source_dns_not_public", retryable: renewable, jobId: failedJob.id });
    const client = { mediaAssets: async () => ({ items: [downloaded ? asset({ kind: "sticker", jobId: "fresh-download" }) : failed] }),
      job: async (_account: string, id: string) => id === failedJob.id ? failedJob : { ...failedJob, id, state: "available", reason: null },
      transferMedia: async (_account: string, request: any) => {
        transfers++; assert.equal(request.messageId, "m"); downloaded = true;
        return { ...failedJob, id: "fresh-download", state: "available", reason: null };
      },
      mediaContent: async () => ({ bytes, contentType: "image/gif" }) } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message: { ...message, type: 47 }, renewFailed, download,
      core: { channel: { media: { saveMediaBuffer: async () => ({ path: "/managed/sticker.gif" }) } } } });
    if (renews) {
      assert.equal(transfers, 1, name); assert.equal(result.pending, false, name); assert.equal(result.mediaPath, "/managed/sticker.gif", name);
    } else {
      assert.equal(transfers, 0, name); assert.equal(result.pending, false, name); assert.equal(result.retryable, reportsRetryable, name);
      assert.equal(result.reason, "sticker_source_dns_not_public", name); assert.equal(result.jobId, failedJob.id, name);
    }
  }
});
test("incoming status recovery preserves permanent errors, identity checks and caller scope invalidation", async () => {
  const permanent = new NativeApiError(403, "auth_required", false), unexpected = Error("unexpected status decoder failure");
  for (const failure of [permanent, unexpected]) {
    const client = { mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }), job: async () => { throw failure; } } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message, core: {} }), error => error === failure);
  }
  for (const code of ["media_source_changed", "media_identity_unavailable"]) {
    const client = { mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => { throw new NativeApiError(409, code, true); },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message, core: {} });
    assert.equal(result.pending, false); assert.equal(result.retryable, false); assert.equal(result.reason, code);
  }
  for (const mismatch of [{ id: "other-job" }, { accountId: "other" }, { kind: "send" }, { assetId: "other-asset" }]) {
    const client = { mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => ({ id: "existing-download", accountId: "a", assetId: "asset", kind: "download", state: "running", ...mismatch }),
    } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message, core: {} }), /identity does not match/);
  }
  for (const invalidation of ["abort", "policy"]) {
    const controller = new AbortController(), reason = Error("Caller scope ended"); let invalidated = false;
    const client = { mediaAssets: async () => ({ items: [asset({ state: "pending", jobId: "existing-download" })] }),
      job: async () => { invalidated = true; if (invalidation === "abort") controller.abort(reason); throw new TypeError("synthetic fetch failure"); },
    } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message, core: {}, signal: controller.signal,
      assertCurrent: () => { if (invalidated && invalidation === "policy") throw reason; } }), error => error === reason);
  }
});
test("unbound or replaced media identities are terminal before saving and never refresh after transfer rejection", async () => {
  for (const code of ["media_identity_unavailable", "media_source_changed"]) for (const stage of ["catalog", "content", "transfer"]) {
    let catalogs = 0, downloads = 0, reads = 0;
    const client = {
      mediaAssets: async () => { catalogs++; if (stage === "catalog") throw new NativeApiError(409, code, false); return { items: [asset({ state: stage === "transfer" ? "pending" : "available" })] }; },
      mediaContent: async () => { reads++; throw new NativeApiError(409, code, false); },
      transferMedia: async () => { downloads++; throw new NativeApiError(409, code, false); },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message, core: { channel: { media: { saveMediaBuffer: async () => assert.fail("Unverified media must not be saved") } } } });
    assert.equal(result.attachment?.status, "unavailable"); assert.equal(result.attachment?.path, undefined);
    assert.equal(result.pending, false); assert.equal(result.retryable, false); assert.equal(result.reason, code); assert.equal(result.mediaPath, undefined);
    assert.equal(catalogs, 1); assert.equal(downloads, stage === "transfer" ? 1 : 0); assert.equal(reads, stage === "content" ? 1 : 0);
  }
});

test("large model image has a separately bound preview while original bytes remain intact", async t => {
  const { readFile } = await import("node:fs/promises");
  const large = await readFile(new URL("../test/fixtures/native-model-large.png", import.meta.url));
  const originalHash = createHash("sha256").update(large).digest("hex");
  const directory = await mkdtemp(join(tmpdir(), "native-model-preview-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const cached = asset({ filename: "large.png", contentType: "image/png", byteLength: large.length, sha256: originalHash });
  const client = { mediaAssets: async () => ({ items: [cached] }), mediaContent: async () => ({ bytes: large, contentType: "image/png" }) } as unknown as NativeWeChatClient;
  const saved: Buffer[] = [];
  const result = await prepareNativeAttachment({ client, account, message, cfg: {}, core: { channel: { media: { saveMediaBuffer: async (buffer: Buffer, _mime: string, _subdir: string, _max: number, filename: string) => {
    const path = join(directory, filename); saved.push(buffer); await writeFile(path, buffer); return { path };
  } } } } });
  assert.equal(saved.length, 2); assert.deepEqual(saved[0], large); assert.equal(result.attachment?.quality, "full");
  const supplied = result.suppliedAssets![0]; assert.equal(supplied.sourceSha256, originalHash); assert.notEqual(supplied.sha256, originalHash);
  assert.equal(supplied.mime, "image/jpeg"); assert.equal(supplied.role, "model_image"); assert.notEqual(supplied.path, supplied.sourcePath);
  assert.equal(createHash("sha256").update(await readFile(supplied.path)).digest("hex"), supplied.sha256);
  assert.equal(result.mediaPath, supplied.path); assert.match(result.body, /prepared still preview; original attached separately/);
  assert.ok(!result.body.includes(supplied.sourcePath!)); assert.ok(!result.body.includes(supplied.path));
});

test("WXGF images and stickers keep original bytes while supplying a source-bound still preview", async t => {
  const { readFile } = await import("node:fs/promises");
  const original = Buffer.from("wxgf synthetic source bytes");
  const originalHash = createHash("sha256").update(original).digest("hex");
  const preview = await readFile(new URL("../test/fixtures/native-model.png", import.meta.url));
  const previewHash = createHash("sha256").update(preview).digest("hex");
  const directory = await mkdtemp(join(tmpdir(), "native-wxgf-preview-")); t.after(() => rm(directory, { recursive: true, force: true }));
  for (const type of [3, 47]) {
    const metadata = asset({ kind: type === 47 ? "sticker" : "image", filename: "original.wxgf", contentType: "image/x-wxgf", byteLength: original.length, sha256: originalHash,
      animationFrames: null, preview: { sourceSha256: originalHash, sha256: previewHash, byteLength: preview.length, contentType: "image/png", filename: "preview.png", contentUrl: "/unused" } });
    const representations: unknown[] = [];
    const client = { mediaAssets: async () => ({ items: [metadata] }), mediaContent: async (_a: string, _id: string, options: any) => {
      representations.push(options.representation ?? "original");
      return options.representation === "preview" ? { bytes: preview, contentType: "image/png", sourceSha256: originalHash } : { bytes: original, contentType: "image/x-wxgf" };
    } } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message: { ...message, type }, cfg: {}, core: { channel: { media: { saveMediaBuffer: async (buffer: Buffer, _mime: string, _dir: string, _max: number, name: string) => {
      const path = join(directory, `${type}-${name}`); await writeFile(path, buffer); return { path };
    } } } } });
    assert.deepEqual(representations, ["original", "preview"]);
    assert.deepEqual(await readFile(result.attachment!.path!), original);
    const supplied = result.suppliedAssets![0]; assert.equal(supplied.sourceSha256, originalHash); assert.equal(supplied.sha256, previewHash);
    assert.equal(supplied.sourceMime, "image/x-wxgf"); assert.equal(supplied.mime, "image/png");
    assert.notEqual(supplied.path, supplied.sourcePath); assert.equal(result.mediaPath, supplied.path); assert.match(result.body, /WXGF still preview/);
  }
});

test("WXGF preview metadata and bytes cannot cross the original source boundary", async () => {
  const original = Buffer.from("wxgf synthetic source bytes"), originalHash = createHash("sha256").update(original).digest("hex");
  const preview = new Uint8Array([1,2,3]), previewHash = createHash("sha256").update(preview).digest("hex");
  for (const bad of ["metadata-source", "metadata-size", "content-source", "content-hash", "content-mime"]) {
    let previewReads=0;
    const metadata = asset({contentType:"image/x-wxgf",byteLength:original.length,sha256:originalHash,preview:{sourceSha256:bad==="metadata-source"?"f".repeat(64):originalHash,
      sha256:previewHash,byteLength:bad==="metadata-size"?17*1024*1024:preview.length,contentType:"image/png",filename:"preview.png",contentUrl:"/unused"}});
    const client = { mediaAssets:async()=>({items:[metadata]}),mediaContent:async(_a:string,_id:string,options:any)=>{
      if(options.representation!=="preview") return {bytes:original,contentType:"image/x-wxgf"};
      previewReads++; return {bytes:bad==="content-hash"?new Uint8Array([0,0,0]):preview,contentType:bad==="content-mime"?"text/plain":"image/png",sourceSha256:bad==="content-source"?"f".repeat(64):originalHash};
    }} as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({client,account,message,cfg:{},core:{channel:{media:{saveMediaBuffer:async()=>({path:"/managed/original.wxgf"})}}}}),/WXGF preview/);
    assert.equal(previewReads,bad.startsWith("metadata-")?0:1);
  }
});


test("foreign account or message asset metadata never reaches content retrieval", async () => {
  for (const metadata of [asset({ accountId: "other" }), asset({ messageId: "other" })]) {
    let reads = 0;
    const client = { mediaAssets: async () => ({ items: [metadata] }), mediaContent: async () => { reads++; throw Error("must not read"); } } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message, core: {} }), /identity/); assert.equal(reads, 0);
  }
});

const quoteMessage = { ...message, type: 49, appMessageType: 57, body: "Please explain this",
  quote: { serverId: "18446744073709551615", type: 3, state: "embedded", senderId: "source-author", embeddedImage: true } } as NativeMessage;
const quoteCore = { channel: { media: { saveMediaBuffer: async () => ({ path: "/managed/quoted.gif" }) } } };
test("application text shares and their quotes need no media lookup and obey recall", async () => {
  const text = "https://example.invalid/shared?a=1&b=2";
  const client = {} as NativeWeChatClient;
  const input = { ...message, type: 49, appMessageType: 1, body: text };
  const prepared = await prepareNativeAttachment({ client, account, message: input, core: {} });
  assert.equal(prepared.body, text); assert.equal(prepared.attachment, undefined); assert.equal(prepared.pending, false);
  const parent = { ...quoteMessage, quote: { serverId: "42", type: 49, appMessageType: 1, state: "embedded", embeddedImage: false, embeddedText: text } };
  const quoted = await prepareNativeAttachment({ client, account, message: parent, core: {} });
  assert.match(quoted.body, /Quoted text/); assert.ok(quoted.body.includes(text));
  const recalled = await prepareNativeAttachment({ client, account, message: { ...input, recall: { observedAt: "2026-10-27T00:00:00Z" } }, core: {} });
  assert.equal(recalled.body, "[Message recalled]"); assert.ok(!recalled.body.includes(text));
  const suppressed = await prepareNativeAttachment({ client, account, message: { ...parent, quote: { ...parent.quote, state: "recalled" } }, core: {} });
  assert.match(suppressed.body, /Quoted message recalled/); assert.ok(!suppressed.body.includes(text));
});
test("upload notices and plain announcements need no attachment transfer", async () => {
  for (const appMessageType of [74, 87]) {
    const body = appMessageType === 74 ? "[File upload notice]\nreport.pdf" : "[Group announcement]\nAnnouncement";
    const input = { ...message, type: 49, appMessageType, body };
    const result = await prepareNativeAttachment({ client: {} as NativeWeChatClient, account, message: input, core: {} });
    assert.equal(result.body, body); assert.equal(result.attachment, undefined); assert.equal(result.pending, false);
    const quoted = await prepareNativeAttachment({ client: {} as NativeWeChatClient, account,
      message: { ...quoteMessage, quote: { serverId: "42", type: 49, appMessageType, state: "embedded", embeddedText: body } }, core: {} });
    assert.ok(quoted.body.includes(body));
  }
});

test("static pins and location-sharing notices never request media or join tracking", async () => {
  const body = "[Location]\nExample park\nLatitude: 12.5\nLongitude: -45.25\nCoordinate system: unknown";
  const location = { latitude: 12.5, longitude: -45.25, name: "Example park", address: null, scale: null, mapType: "supplied", poiId: null, coordinateSystem: "unknown" as const };
  const client = new Proxy({} as NativeWeChatClient, { get: () => assert.fail("Location context must not access media or tracking") });
  const result = await prepareNativeAttachment({ client, account, message: { ...message, type: 48, body, location }, core: {} });
  assert.equal(result.body, body); assert.equal(result.attachment, undefined); assert.equal(result.pending, false);
  const notice = "[Location sharing notice]\nSharing location";
  assert.equal((await prepareNativeAttachment({ client, account, message: { ...message, type: 49, appMessageType: 17, body: notice }, core: {} })).body, notice);
  const recalled = await prepareNativeAttachment({ client, account, message: { ...message, type: 48, body, location,
    recall: { observedAt: "2026-10-28T00:00:00Z" } }, core: {} });
  assert.equal(recalled.body, "[Message recalled]"); assert.ok(!recalled.body.includes("12.5"));
});
function embeddedClient(extra: Partial<MediaAsset> = {}) {
  const calls: string[] = [];
  const client = {
    message: async () => assert.fail("Quote rendering must not fetch another message"),
    mediaAssets: async (_account: string, id: string) => { calls.push(`assets:${id}`); return { items: [asset({ messageId: id, ...extra })] }; },
    mediaContent: async () => { calls.push("bytes"); return { bytes, contentType: "image/gif" }; },
    transferMedia: async (_account: string, input: any) => { calls.push(`transfer:${input.messageId}`); return { id: "job", state: "queued" }; },
  } as unknown as NativeWeChatClient;
  return { client, calls };
}
test("embedded text and links reach the model with no quote or original lookup", async () => {
  for (const type of [1, 49]) {
    const f = embeddedClient(); const text = "https://example.com/article?a=1&b=2";
    const input = { ...quoteMessage, quote: { ...quoteMessage.quote!, type, appMessageType: type === 49 ? 5 : undefined, embeddedImage: false, embeddedText: text } };
    const result = await prepareNativeAttachment({ client: f.client, account, message: input, core: {} });
    assert.ok(result.body.includes(text)); assert.match(result.body, /Please explain this/); assert.match(result.body, /embedded in reply/);
    assert.equal(result.quote?.state, "embedded"); assert.deepEqual(f.calls, []);
    const blocked = await prepareNativeAttachment({ client: f.client, account, message: input, core: {}, allowQuotedMessage: async () => false });
    assert.match(blocked.body, /not permitted/); assert.ok(!blocked.body.includes(text)); assert.deepEqual(f.calls, []);
  }
});
test("embedded quoted images retrieve verified bytes under the parent ID", async () => {
  const f = embeddedClient();
  const result = await prepareNativeAttachment({ client: f.client, account, message: quoteMessage, core: quoteCore });
  assert.equal(result.mediaPath, "/managed/quoted.gif"); assert.equal(result.suppliedAssets![0].sha256, hash);
  assert.equal(result.suppliedAssets![0].sourceMessageId, undefined); assert.deepEqual(f.calls, ["assets:m", "bytes"]);
  const { buildNativeContext } = await import("./native-history.ts");
  const { nativeDispatchManifest } = await import("./native-prepared-boundary.ts");
  const context = buildNativeContext([], quoteMessage, result);
  const manifest = nativeDispatchManifest({ message: quoteMessage, inputBody: context.inputBody, assets: context.assets, sessionKey: "s", agentId: "agent", channelAccountId: "default" });
  assert.equal(manifest.assets[0].messageId, "m"); assert.equal(manifest.assets[0].sourceMessageId, undefined);
});
test("quoted voice, video and files preserve the comment with an unavailable attachment status", async () => {
  for (const type of [34, 43, 49]) {
    const f = embeddedClient();
    const result = await prepareNativeAttachment({ client: f.client, account, message: { ...quoteMessage,
      quote: { ...quoteMessage.quote!, type, appMessageType: type === 49 ? 6 : undefined, state: "unsupported", embeddedImage: false,
        embeddedText: type === 49 ? "report.pdf" : undefined } }, core: {} });
    assert.match(result.body, /Please explain this/); assert.match(result.body, /attachment unavailable/);
    if (type === 49) assert.match(result.body, /report.pdf/);
    assert.equal(result.pending, false); assert.equal(result.quote?.state, "unsupported"); assert.deepEqual(f.calls, []);
  }
});
test("missing, legacy, malformed and recalled embedded quotes never fetch an original", async () => {
  for (const state of [undefined, "missing", "invalid", "resolved", "recalled"]) {
    const f = embeddedClient();
    const result = await prepareNativeAttachment({ client: f.client, account, message: { ...quoteMessage,
      quote: { ...quoteMessage.quote!, state, embeddedImage: false, embeddedText: "must not escape" } }, core: {} });
    assert.match(result.body, /Please explain this/); assert.ok(!result.body.includes("must not escape")); assert.equal(result.pending, false);
    assert.deepEqual(f.calls, []);
  }
  const f = embeddedClient();
  const absent = await prepareNativeAttachment({ client: f.client, account, message: { ...quoteMessage, quote: undefined }, core: {} });
  assert.match(absent.body, /unavailable/); assert.deepEqual(f.calls, []);
});
test("blocked quoted images never reach attachment retrieval", async () => {
  const f = embeddedClient();
  const result = await prepareNativeAttachment({ client: f.client, account, message: quoteMessage, core: {}, allowQuotedMessage: async () => false });
  assert.match(result.body, /not permitted/); assert.deepEqual(f.calls, []);
});
test("pending and expired embedded images preserve the current comment", async () => {
  for (const state of ["pending", "expired"]) {
    const f = embeddedClient({ state });
    const result = await prepareNativeAttachment({ client: f.client, account, message: quoteMessage, core: {}, waitMs: 0 });
    assert.equal(result.pending, false); assert.match(result.body, /Please explain this/); assert.match(result.body, new RegExp(state));
    assert.equal(result.attachment?.status, state); assert.equal(result.mediaPath, undefined);
    assert.equal(f.calls.filter(call => call.startsWith("transfer")).length, state === "expired" ? 0 : 1);
  }
});
test("cached quote-owned image bytes remain usable after CDN expiry", async () => {
  const f = embeddedClient({ expiresAt: 1 });
  for (let attempt = 0; attempt < 2; attempt++) {
    const result = await prepareNativeAttachment({ client: f.client, account, message: quoteMessage, core: quoteCore });
    assert.equal(result.attachment?.status, "ready"); assert.equal(result.suppliedAssets![0].sourceMessageId, undefined);
  }
  assert.deepEqual(f.calls, ["assets:m", "bytes", "assets:m", "bytes"]);
});
test("forwarded bundles render stored text and unsupported cards never enter the file pipeline", async () => {
  for (const type of [19, 40, 3, 4, 33, 2000]) {
    const result = await prepareNativeAttachment({ client: {} as NativeWeChatClient, account,
      message: { ...quoteMessage, appMessageType: type, body: "[Chat History] Alice: forwarded text" }, core: {} });
    assert.equal(result.pending, false); assert.equal(result.attachment, undefined);
    if (type === 19 || type === 40) assert.match(result.body, /Alice: forwarded text/); else assert.match(result.body, /Unsupported/);
  }
  const empty40 = await prepareNativeAttachment({ client: {} as NativeWeChatClient, account,
    message: { ...quoteMessage, appMessageType: 40, body: null }, core: {} });
  assert.equal(empty40.pending, false); assert.equal(empty40.attachment, undefined);
  assert.match(empty40.body, /Unsupported WeChat app message subtype 40/);
});

const linkMessage = { ...message, type: 49, appMessageType: 5, body: "[Link] Shared title\nShared description\nhttps://example.invalid/article",
  link: { title: "Shared title", description: "Shared description", url: "https://example.invalid/article", sourceName: "Publisher" } } as NativeMessage;
test("shared link previews supply verified thumbnails under the stored parent ID", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-link-preview-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const png = await readFile(new URL("../test/fixtures/native-model.png", import.meta.url));
  const sha256 = createHash("sha256").update(png).digest("hex");
  for (const subtype of [3, 4, 5, 51]) for (const cached of [false, true]) {
    const calls: string[] = []; let ready = cached;
    const metadata = () => asset({ variant: "thumbnail", actualVariant: ready ? "thumbnail" : null, state: ready ? "available" : "pending",
      contentType: "image/png", filename: "preview.png", byteLength: png.length, sha256, expiresAt: cached ? 1 : null, officialWriteback: "unsupported" });
    const client = { mediaAssets: async (a: string, id: string) => { assert.equal(a, "a"); assert.equal(id, "m"); calls.push("assets"); return { items: [metadata()] }; },
      transferMedia: async (a: string, request: any) => { assert.equal(a, "a"); assert.deepEqual(request, { messageId: "m", assetId: null, quality: "thumbnail" }); calls.push("transfer"); ready = true; return { id: "job", state: "available" }; },
      mediaContent: async () => { calls.push("bytes"); return { bytes: png, contentType: "image/png" }; },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message: { ...linkMessage, appMessageType: subtype }, cfg: {}, core: { channel: { media: {
      saveMediaBuffer: async (buffer: Buffer) => { const path = join(directory, `${subtype}-${cached}.png`); await writeFile(path, buffer); return { path }; },
    } } } });
    assert.equal(result.pending, false); assert.equal(result.attachment?.status, "ready"); assert.equal(result.attachment.kind, "image");
    assert.equal(result.variant, "thumbnail"); assert.match(result.body, /Shared title\nShared description\nhttps:\/\/example.invalid\/article/);
    assert.equal(result.suppliedAssets![0].role, "model_image"); assert.equal(result.suppliedAssets![0].sha256, sha256);
    assert.deepEqual(await readFile(result.mediaPath!), png); assert.equal(calls.includes("transfer"), !cached);
    const { buildNativeContext } = await import("./native-history.ts");
    const { nativeDispatchManifest } = await import("./native-prepared-boundary.ts");
    const context = buildNativeContext([], linkMessage, result);
    const manifest = nativeDispatchManifest({ message: linkMessage, inputBody: context.inputBody, assets: context.assets, sessionKey: "s", agentId: "agent", channelAccountId: "default" });
    assert.equal(manifest.assets[0].messageId, "m"); assert.equal(manifest.assets[0].sourceMessageId, undefined);
    const changed = nativeDispatchManifest({ message: { ...linkMessage, link: { ...linkMessage.link!, title: "Changed" } }, inputBody: context.inputBody, sessionKey: "s", agentId: "agent", channelAccountId: "default" });
    assert.notEqual(manifest.newInputs[0].contentSha256, changed.newInputs[0].contentSha256);
  }
});
const channelsMessage = { ...message, type: 49, appMessageType: 51, body: "[Channels video] Publisher: Synthetic post (1:36)",
  link: { title: null, description: "Synthetic post", url: null, sourceName: "Publisher", durationSeconds: 96 } } as NativeMessage;
test("Channels cards give agents the post text and cover; only the media tools fetch the video", async t => {
  const directory = await mkdtemp(join(tmpdir(), "native-channels-")); t.after(() => rm(directory, { recursive: true, force: true }));
  const png = await readFile(new URL("../test/fixtures/native-model.png", import.meta.url));
  const video = new Uint8Array([0, 0, 0, 16, 102, 116, 121, 112, 105, 115, 111, 109, 0, 0, 2, 0]);
  const digest = (value: Uint8Array) => createHash("sha256").update(value).digest("hex");
  const saveMediaBuffer = async (buffer: Buffer) => { const path = join(directory, `${digest(buffer)}.bin`); await writeFile(path, buffer); return { path }; };
  const saveMediaStream: any = async (stream: AsyncIterable<Uint8Array>) => { const chunks: Buffer[] = []; for await (const chunk of stream) chunks.push(Buffer.from(chunk));
    return { id: "video", size: Buffer.concat(chunks).length, ...await saveMediaBuffer(Buffer.concat(chunks)) }; };
  const cover = (ready: boolean) => asset({ id: "cover", kind: "image", variant: "thumbnail", actualVariant: ready ? "thumbnail" : null, state: ready ? "available" : "pending",
    contentType: "image/png", filename: "link-preview", byteLength: png.length, sha256: digest(png), officialWriteback: "unsupported" });
  const clip = (ready: boolean) => asset({ id: "clip", kind: "video", variant: "normal", actualVariant: ready ? "normal" : null, state: ready ? "available" : "pending",
    contentType: ready ? "video/mp4" : null, filename: "channels-video.mp4", byteLength: ready ? video.length : null, sha256: ready ? digest(video) : null,
    animationFrames: null, officialWriteback: "unsupported" });

  // Inbound delivery: text from the daemon, the cover as a preview, no video transfer.
  let coverReady = false; const inbound: string[] = [];
  const inboundClient = { mediaAssets: async () => ({ items: [cover(coverReady), clip(false)] }),
    transferMedia: async (_: string, request: any) => { inbound.push(request.quality); coverReady = true; return { id: "job", state: "available" }; },
    mediaContent: async (_: string, id: string) => { assert.equal(id, "cover"); return { bytes: png, contentType: "image/png" }; },
  } as unknown as NativeWeChatClient;
  const preview = await prepareNativeAttachment({ client: inboundClient, account, message: channelsMessage, cfg: {}, core: { channel: { media: { saveMediaBuffer } } } });
  assert.deepEqual(inbound, ["thumbnail"]);
  assert.equal(preview.attachment?.kind, "image"); assert.equal(preview.variant, "thumbnail");
  assert.match(preview.body, /^\[Channels video\] Publisher: Synthetic post \(1:36\)\n\[Video not downloaded: call wechat_media/);
  assert.doesNotMatch(preview.body, /\[Link\]|support\.weixin|update/);

  // Media tools: the same card retrieves the post's video.
  let videoReady = false; const tool: any[] = [];
  const toolClient = { mediaAssets: async () => ({ items: [cover(true), clip(videoReady)] }),
    transferMedia: async (_: string, request: any) => { tool.push(request); videoReady = true; return { id: "job", state: "available" }; },
    mediaContent: async (_: string, id: string) => { assert.equal(id, "cover", "Videos stream into managed storage"); return { bytes: png, contentType: "image/png" }; },
    mediaContentStream: async (_: string, id: string) => { assert.equal(id, "clip");
      return { contentType: "video/mp4", stream: (async function* () { yield video; })(), cancel: async () => {} }; },
  } as unknown as NativeWeChatClient;
  const fetched = await prepareNativeAttachment({ client: toolClient, account, message: channelsMessage, cfg: {}, channelsVideo: true,
    core: { channel: { media: { saveMediaBuffer } } }, saveMediaStream });
  assert.deepEqual(tool, [{ messageId: "m", assetId: null, quality: "normal" }]);
  assert.equal(fetched.attachment?.kind, "video"); assert.equal(fetched.attachment?.status, "ready");
  assert.deepEqual(new Uint8Array(await readFile(fetched.attachment!.path!)), video);
  assert.match(fetched.body, /^\[Channels video\] Publisher: Synthetic post \(1:36\)\n/);

  // Asking the tools for a thumbnail still returns the cover.
  const thumbnail = await prepareNativeAttachment({ client: toolClient, account, message: channelsMessage, cfg: {}, channelsVideo: true, quality: "thumbnail",
    core: { channel: { media: { saveMediaBuffer } } }, saveMediaStream });
  assert.equal(thumbnail.attachment?.kind, "image"); assert.equal(thumbnail.variant, "thumbnail");
  assert.equal(tool.length, 1);
});
test("optional absent, pending, expired and failed link previews preserve card text", async () => {
  for (const state of ["absent", "pending", "expired", "unsupported", "failed", "api-error"]) {
    let transfers = 0;
    const client = { mediaAssets: async () => {
      if (state === "api-error") throw new NativeApiError(503, "transport_unavailable", true);
      return { items: state === "absent" ? [] : [asset({ variant: "thumbnail", actualVariant: null, state: state === "failed" ? "pending" : state })] };
    }, transferMedia: async () => { transfers++; return { id: "job", state: state === "failed" ? "failed" : "queued", retryable: false, reason: "media_integrity_failed" }; },
    } as unknown as NativeWeChatClient;
    const result = await prepareNativeAttachment({ client, account, message: linkMessage, core: {}, waitMs: 0, download: state !== "absent" });
    assert.equal(result.pending, false); assert.equal(result.mediaPath, undefined); assert.equal(result.suppliedAssets, undefined);
    assert.match(result.body, /Shared title\nShared description\nhttps:\/\/example.invalid\/article/);
    assert.equal(result.attachment?.status, state === "pending" ? "pending" : ["expired", "unsupported"].includes(state) ? state : "unavailable");
    assert.equal(transfers, ["pending", "failed"].includes(state) ? 1 : 0);
  }
  const unsupported = await prepareNativeAttachment({ client: {} as NativeWeChatClient, account, message: linkMessage, core: {}, quality: "original" });
  assert.equal(unsupported.attachment?.status, "unsupported"); assert.match(unsupported.body, /Shared title/);
});
test("link previews cannot hide identity, integrity, cancellation or access failures", async () => {
  for (const change of [{ accountId: "foreign" }, { messageId: "foreign" }, { sha256: "0".repeat(64) }]) {
    const client = { mediaAssets: async () => ({ items: [asset({ variant: "thumbnail", actualVariant: "thumbnail", ...change })] }),
      mediaContent: async () => ({ bytes, contentType: "image/gif" }),
    } as unknown as NativeWeChatClient;
    await assert.rejects(prepareNativeAttachment({ client, account, message: linkMessage, core: {} }), /identity|integrity/);
  }
  let guards = 0, transfers = 0;
  const client = { mediaAssets: async () => ({ items: [] }), transferMedia: async () => { transfers++; throw Error("must not transfer"); } } as unknown as NativeWeChatClient;
  await assert.rejects(prepareNativeAttachment({ client, account, message: linkMessage, core: {}, beforeMediaAccess: async () => { if (++guards > 1) throw Error("access revoked"); } }), /access revoked/);
  assert.equal(transfers, 0);
  const controller = new AbortController(); controller.abort();
  await assert.rejects(prepareNativeAttachment({ client, account, message: linkMessage, core: {}, signal: controller.signal }));
});
test("recalled or replaced link sources never restore their original metadata through preview fallback", async () => {
  for (const code of ["message_recalled", "media_identity_unavailable", "media_source_changed"]) {
    const client = { mediaAssets: async () => { throw new NativeApiError(410, code); } } as unknown as NativeWeChatClient;
    if (code === "message_recalled") {
      await assert.rejects(prepareNativeAttachment({ client, account, message: linkMessage, core: {} }), /message_recalled/);
    } else {
      const result = await prepareNativeAttachment({ client, account, message: linkMessage, core: {} });
      assert.equal(result.reason, code); assert.ok(!result.body.includes("Shared title")); assert.ok(!result.body.includes("example.invalid/article"));
    }
  }
  const client = { mediaAssets: async () => ({ items: [asset({ state: "recalled", variant: "thumbnail", actualVariant: null })] }) } as unknown as NativeWeChatClient;
  const result = await prepareNativeAttachment({ client, account, message: linkMessage, core: {} });
  assert.equal(result.body, "[Message recalled]"); assert.equal(result.reason, "message_recalled");
});
test("outbound host reader wins over a different gateway file and its failure never falls back",async t=>{
  const directory=await mkdtemp(join(tmpdir(),"native-remote-source-"));t.after(()=>rm(directory,{recursive:true,force:true}));
  const path=join(directory,"fixture.wav");await writeFile(path,Buffer.from("gateway bytes"));let uploads=0;
  const client={upload:async(_id:string,blob:Blob)=>{uploads++;assert.equal(Buffer.from(await blob.arrayBuffer()).toString(),"execution bytes");return{id:"upload"};},
    sendMedia:async()=>sendJob({result:{messageIds:["msg"],chunks:[{state:"accepted",serverMessageId:"18446744073709551614"}]}})}as unknown as NativeWeChatClient;
  await sendNativeAttachment(client,account,"filehelper",path,false,"remote-key",undefined,{}, {readFile:async received=>{assert.equal(received,path);return Buffer.from("execution bytes");}});
  assert.equal(uploads,1);
  await assert.rejects(sendNativeAttachment(client,account,"filehelper",path,false,"remote-failure",undefined,{}, {readFile:async()=>{throw Error("node unavailable");}}),/node unavailable/);
  assert.equal(uploads,1);
});
