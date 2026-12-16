import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { AttachmentDrafts, mediaSetEligibility, sendAttachmentBatch } from "../src/attachment-drafts.ts";
import { MediaOutbox } from "../src/media-outbox.ts";

const supported = ["image", "video", "file"];
const file = (name, type = "") => new File([`synthetic ${name}`], name, { type });

test("picking and pasting append unsent files only to their account and conversation", () => {
  const drafts = new AttachmentDrafts();
  assert.equal(drafts.claim("a", "mei"), null, "text-only sends do not lock an attachment draft");
  const photo = file("photo.png"),
    movie = file("clip.mov"),
    note = file("note.txt");
  drafts.add("a", "mei", [photo], supported);
  drafts.add("a", "mei", [movie, note], supported);
  drafts.add("a", "dan", [file("other.pdf")], supported);
  drafts.add("b", "mei", [file("private.jpg")], supported);
  assert.deepEqual(
    drafts.get("a", "mei").files.map((item) => item.file),
    [photo, movie, note],
  );
  assert.deepEqual(
    drafts.get("a", "mei").files.map((item) => item.kind),
    supported,
  );
  assert.equal(drafts.get("a", "dan").files.length, 1);
  assert.equal(drafts.get("b", "mei").files.length, 1);
  const removed = drafts.get("a", "mei").files[1].id;
  drafts.remove("a", "mei", removed);
  assert.deepEqual(
    drafts.get("a", "mei").files.map((item) => item.file),
    [photo, note],
  );
  assert.equal(drafts.get("b", "mei").files.length, 1);
});

test("cumulative limits and invalid additions preserve the existing draft", () => {
  const drafts = new AttachmentDrafts();
  drafts.add(
    "a",
    "mei",
    Array.from({ length: 9 }, (_, index) => file(`${index}.txt`)),
    supported,
  );
  const saved = drafts.get("a", "mei");
  assert.throws(() => drafts.add("a", "mei", [file("10.txt"), file("11.txt")], supported), /up to 10/);
  assert.throws(() => drafts.add("a", "mei", [file("okay.txt"), new File([], "empty.txt")], supported), /nonempty/);
  assert.equal(drafts.get("a", "mei"), saved);
  drafts.add("a", "mei", [file("10.txt")], supported);
  assert.equal(drafts.get("a", "mei").files.length, 10);
});

test("one send claims the draft, a rejected text admission preserves it, and sign-out cannot resurrect files", () => {
  const drafts = new AttachmentDrafts();
  drafts.add("a", "mei", [file("clip.mov")], supported);
  drafts.quality("a", "mei", "original");
  const first = drafts.claim("a", "mei");
  assert.equal(drafts.claim("a", "mei"), null, "repeated Send cannot claim the same files");
  assert.throws(() => drafts.add("a", "mei", [file("later.txt")], supported), /Wait/);
  drafts.remove("a", "mei", first.files[0].id);
  assert.equal(drafts.get("a", "mei").files.length, 1);
  assert.equal(drafts.finish(first, false), true);
  assert.equal(drafts.get("a", "mei").quality, "original");
  const second = drafts.claim("a", "mei");
  drafts.clear("a");
  assert.equal(drafts.finish(second, false), false);
  assert.equal(drafts.get("a", "mei").files.length, 0);
});

test("Send creates individual outbox operations with distinct keys and captured destination/quality", async (t) => {
  const drafts = new AttachmentDrafts();
  const files = [file("photo.png"), file("clip.mov"), file("note.txt")];
  const uploads = [],
    submissions = [];
  const outbox = new MediaOutbox(
    {
      upload: async (account, bytes, name) => {
        uploads.push({ account, name, bytes });
        return { id: `source-${uploads.length}` };
      },
      sendMedia: async (account, request, key) => {
        submissions.push({ account, request, key });
        return {
          id: `job-${submissions.length}`,
          accountId: account,
          kind: "send",
          state: "accepted",
          phase: "completed",
          result: {},
        };
      },
    },
    "a",
    { read: () => [], write() {} },
  );
  t.after(() => outbox.close());
  drafts.add("a", "mei", files, supported);
  drafts.quality("a", "mei", "original");
  assert.equal(uploads.length, 0, "staging must not upload or send anything");
  const batch = drafts.claim("a", "mei");
  assert.equal(drafts.finish(batch, true), true);
  drafts.add("b", "dan", [file("new-draft.txt")], supported);
  await sendAttachmentBatch(outbox, batch);
  assert.deepEqual(
    uploads.map((item) => item.name),
    files.map((item) => item.name),
  );
  assert.deepEqual(
    submissions.map((item) => [item.account, item.request.threadId, item.request.kind]),
    [
      ["a", "mei", "image"],
      ["a", "mei", "video"],
      ["a", "mei", "file"],
    ],
  );
  assert.equal(new Set(submissions.map((item) => item.key)).size, 3);
  assert.deepEqual(
    submissions.map((item) => [item.request.imageQuality, item.request.videoQuality]),
    [
      ["original", undefined],
      [undefined, "original"],
      [undefined, undefined],
    ],
    "one Original choice covers the batch's images and videos, never files",
  );
  assert.equal(drafts.get("a", "mei").files.length, 0);
  assert.equal(drafts.get("b", "dan").files.length, 1);
});

test("Send as a set requires 3+ photos/videos, disables when other files are staged, and resets after send", async (t) => {
  const drafts = new AttachmentDrafts();
  drafts.add("a", "mei", [file("one.jpg", "image/jpeg"), file("two.mp4", "video/mp4")], supported);
  assert.deepEqual(mediaSetEligibility(drafts.get("a", "mei").files), {
    mediaCount: 2,
    hasOtherFiles: false,
    visible: false,
    enabled: false,
  });
  drafts.asSet("a", "mei", true);
  assert.equal(drafts.get("a", "mei").asSet, false, "cannot enable asSet with fewer than 3 media items");

  drafts.add("a", "mei", [file("three.png", "image/png")], supported);
  assert.deepEqual(mediaSetEligibility(drafts.get("a", "mei").files), {
    mediaCount: 3,
    hasOtherFiles: false,
    visible: true,
    enabled: true,
  });
  assert.equal(drafts.get("a", "mei").asSet, false, "defaults to unchecked");
  drafts.asSet("a", "mei", true);
  assert.equal(drafts.get("a", "mei").asSet, true);

  // Adding a non-photo/video file disables and clears asSet.
  drafts.add("a", "mei", [file("notes.pdf", "application/pdf")], supported);
  assert.deepEqual(mediaSetEligibility(drafts.get("a", "mei").files), {
    mediaCount: 3,
    hasOtherFiles: true,
    visible: true,
    enabled: false,
  });
  assert.equal(drafts.get("a", "mei").asSet, false);

  // Removing the PDF makes it eligible again.
  const pdfId = drafts.get("a", "mei").files.find((item) => item.kind === "file").id;
  drafts.remove("a", "mei", pdfId);
  drafts.asSet("a", "mei", true);
  drafts.quality("a", "mei", "original");
  assert.equal(drafts.get("a", "mei").asSet, true);

  // Failed text admission preserves asSet.
  const rejected = drafts.claim("a", "mei");
  assert.equal(drafts.finish(rejected, false), true);
  assert.equal(drafts.get("a", "mei").asSet, true);

  // Sending with asSet checked submits one media_batch and resets the draft to unchecked.
  const uploads = [];
  const batchRequests = [];
  let singleSends = 0;
  const outbox = new MediaOutbox(
    {
      upload: async (account, _bytes, name) => {
        uploads.push({ account, name });
        return { id: `src-${uploads.length}` };
      },
      sendMedia: async () => {
        singleSends += 1;
        throw new Error("should not call single sendMedia");
      },
      sendMediaBatch: async (account, request, key) => {
        batchRequests.push({ account, request, key });
        return {
          id: "batch-job-1",
          accountId: account,
          kind: "send_batch",
          state: "accepted",
          phase: "completed",
          retryable: false,
          result: { messageIds: ["m1", "m2", "m3"], mediaGroup: { id: "g1", count: 3 }, items: [] },
        };
      },
    },
    "a",
    { read: () => [], write() {} },
  );
  t.after(() => outbox.close());

  const batch = drafts.claim("a", "mei");
  assert.equal(drafts.finish(batch, true), true);
  assert.equal(drafts.get("a", "mei").asSet, false, "resets to unchecked after sending");
  await sendAttachmentBatch(outbox, batch);

  assert.equal(singleSends, 0);
  assert.equal(batchRequests.length, 1);
  assert.equal(batchRequests[0].account, "a");
  assert.deepEqual(batchRequests[0].request, {
    threadId: "mei",
    asSet: true,
    items: [
      { kind: "image", sourceId: "src-1", imageQuality: "original" },
      { kind: "video", sourceId: "src-2", videoQuality: "original" },
      { kind: "image", sourceId: "src-3", imageQuality: "original" },
    ],
  });
});

test("sendAttachmentBatch attaches quote only to the first media item or to a media_batch set", async (t) => {
  const drafts = new AttachmentDrafts();
  const quote = { messageId: "msg-1", serverId: "9000000000000000101" };
  const preview = {
    id: "msg-1",
    senderId: "sim_mei",
    senderName: "Mei Chen",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    text: "Hi",
    createdAt: "1700000100",
  };
  const reply = { quote, preview };
  const singleRequests = [];
  const batchRequests = [];
  let uploads = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: `src-${++uploads}` }),
      sendMedia: async (_account, request) => {
        singleRequests.push(request);
        return { id: `job-${singleRequests.length}`, accountId: "a", kind: "send", state: "accepted", phase: "completed", result: {} };
      },
      sendMediaBatch: async (_account, request) => {
        batchRequests.push(request);
        return {
          id: "batch-job-q",
          accountId: "a",
          kind: "send_batch",
          state: "accepted",
          phase: "completed",
          result: { messageIds: ["m1", "m2", "m3"], mediaGroup: { id: "g1", count: 3 }, items: [] },
        };
      },
    },
    "a",
    { read: () => [], write() {} },
  );
  t.after(() => outbox.close());

  // Two photos without asSet: only the first photo carries `quote` and `quotePreview`.
  drafts.add("a", "mei", [file("one.png", "image/png"), file("two.mp4", "video/mp4")], supported);
  const separate = drafts.claim("a", "mei");
  drafts.finish(separate, true);
  await sendAttachmentBatch(outbox, separate, reply);
  assert.equal(singleRequests.length, 2);
  assert.deepEqual(singleRequests[0].quote, quote);
  assert.equal("quote" in singleRequests[1], false);
  assert.deepEqual(outbox.snapshot()[0].quote, quote);
  assert.deepEqual(outbox.snapshot()[0].quotePreview, preview);
  assert.equal(outbox.snapshot()[1].quote, undefined);

  // Three items with asSet: media_batch carries `quote` and pending collage carries `quotePreview`.
  drafts.add("a", "mei", [file("a.png", "image/png"), file("b.mp4", "video/mp4"), file("c.jpg", "image/jpeg")], supported);
  drafts.asSet("a", "mei", true);
  const grouped = drafts.claim("a", "mei");
  drafts.finish(grouped, true);
  await sendAttachmentBatch(outbox, grouped, reply);
  assert.equal(batchRequests.length, 1);
  assert.deepEqual(batchRequests[0].quote, quote);
  assert.deepEqual(outbox.snapshot()[2].quote, quote);
  assert.deepEqual(outbox.snapshot()[2].quotePreview, preview);

  // Voice attachment carries `quote` the same way photo and video do; plain files stay unquoted.
  await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: false,
      files: [
        { file: file("note.txt", "text/plain"), kind: "file" },
        { file: file("reply.wav", "audio/wav"), kind: "voice" },
      ],
    },
    reply,
  );
  assert.equal(singleRequests.length, 4);
  assert.equal("quote" in singleRequests[2], false);
  assert.equal(singleRequests[3].kind, "voice");
  assert.deepEqual(singleRequests[3].quote, quote);
});

test("sendAttachmentBatch handles pre-submission failures, quote refusals, and non-quote refusals on item-by-item and set paths", async (t) => {
  const quote = { messageId: "msg-2", serverId: "9000000000000000202" };
  const preview = {
    id: "msg-2",
    senderId: "sim_mei",
    senderName: "Mei Chen",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    text: "Original",
    createdAt: "1700000100",
  };
  const reply = { quote, preview };

  let uploads = 0;
  let sendMediaErrorBySource = new Map();
  let batchError = null;
  const sentRequests = [];
  const sentBatchRequests = [];
  const sourceNames = new Map();
  const outbox = new MediaOutbox(
    {
      upload: async (_account, _bytes, name) => {
        uploads += 1;
        if (name.startsWith("upload-fail")) throw new Error("upload interrupted");
        const id = `src-${uploads}`;
        sourceNames.set(id, name);
        return { id };
      },
      sendMedia: async (_account, request) => {
        sentRequests.push({ ...request, name: sourceNames.get(request.sourceId) });
        const err = sendMediaErrorBySource.get(sourceNames.get(request.sourceId));
        if (err) throw err;
        return { id: `job-${sentRequests.length}`, accountId: "a", kind: "send", state: "accepted", phase: "completed", result: {} };
      },
      sendMediaBatch: async (_account, request) => {
        sentBatchRequests.push(request);
        if (batchError) throw batchError;
        return {
          id: `job-batch-${sentBatchRequests.length}`,
          accountId: "a",
          kind: "send_batch",
          state: "accepted",
          phase: "completed",
          result: { messageIds: ["m1", "m2", "m3"], mediaGroup: { id: "g-ok", count: 3 }, items: [] },
        };
      },
    },
    "a",
    { read: () => [], write() {} },
  );
  t.after(() => outbox.close());

  // 1. Item-by-item: photo 1 fails upload before submission -> photo 2 carries the quote; photo 3 goes unquoted.
  const uploadFallback = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: false,
      files: [
        { file: file("upload-fail-1.png", "image/png"), kind: "image" },
        { file: file("ok-2.png", "image/png"), kind: "image" },
        { file: file("ok-3.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(uploadFallback, { quoteSubmitted: true, quoteRefused: false });
  assert.equal(sentRequests.length, 2);
  assert.deepEqual(sentRequests[0].quote, quote, "second photo receives the quote after first upload failed");
  assert.equal("quote" in sentRequests[1], false, "third photo does not repeat the quote");

  // 2. Item-by-item: all items fail before submission -> eligible to restore reply.
  const allUploadsFailed = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: false,
      files: [
        { file: file("upload-fail-a.png", "image/png"), kind: "image" },
        { file: file("upload-fail-b.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(allUploadsFailed, { quoteSubmitted: false, quoteRefused: false });

  // 3. Item-by-item: carrier refused with a quote 4xx -> drop quote, still send remaining items unquoted, report quoteRefused.
  sentRequests.length = 0;
  sendMediaErrorBySource = new Map([["recalled-1.png", new NativeApiError(409, "message_recalled", false)]]);
  const quoteRefusedItems = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: false,
      files: [
        { file: file("recalled-1.png", "image/png"), kind: "image" },
        { file: file("still-send-2.png", "image/png"), kind: "image" },
        { file: file("still-send-3.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(quoteRefusedItems, { quoteSubmitted: false, quoteRefused: true });
  assert.equal(sentRequests.length, 3, "remaining items still submit after a quote refusal");
  assert.deepEqual(sentRequests[0].quote, quote);
  assert.equal("quote" in sentRequests[1], false, "second photo drops the refused quote");
  assert.equal("quote" in sentRequests[2], false, "third photo drops the refused quote");

  // 4. Item-by-item: carrier refused with a non-quote 4xx (item problem) -> quote moves on to next quotable item.
  sentRequests.length = 0;
  sendMediaErrorBySource = new Map([["bad-item-1.png", new NativeApiError(400, "invalid_image", false)]]);
  const nonQuoteRefused = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: false,
      files: [
        { file: file("bad-item-1.png", "image/png"), kind: "image" },
        { file: file("carrier-2.png", "image/png"), kind: "image" },
        { file: file("unquoted-3.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(nonQuoteRefused, { quoteSubmitted: true, quoteRefused: false });
  assert.equal(sentRequests.length, 3);
  assert.deepEqual(sentRequests[0].quote, quote);
  assert.deepEqual(sentRequests[1].quote, quote, "non-quote refusal passes quote to next quotable item");
  assert.equal("quote" in sentRequests[2], false);

  // `unsupported_quote_send_kind` is also item-specific, so quote moves on rather than dropping.
  sentRequests.length = 0;
  sendMediaErrorBySource = new Map([["kind-reject.png", new NativeApiError(400, "unsupported_quote_send_kind", false)]]);
  const kindRefused = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: false,
      files: [
        { file: file("kind-reject.png", "image/png"), kind: "image" },
        { file: file("next-ok.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(kindRefused, { quoteSubmitted: true, quoteRefused: false });
  assert.deepEqual(sentRequests[1].quote, quote);

  // 5. Set (`asSet: true`): upload fails before submission -> eligible to restore reply.
  sendMediaErrorBySource = new Map();
  batchError = null;
  const setUploadFail = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: true,
      files: [
        { file: file("ok-a.png", "image/png"), kind: "image" },
        { file: file("upload-fail-b.png", "image/png"), kind: "image" },
        { file: file("ok-c.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(setUploadFail, { quoteSubmitted: false, quoteRefused: false });

  // 6. Set (`asSet: true`): quote 4xx refusal -> quoteRefused: true (no reply restore).
  batchError = new NativeApiError(404, "quote_target_unavailable", false);
  const setQuoteRefused = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: true,
      files: [
        { file: file("ok-a.png", "image/png"), kind: "image" },
        { file: file("ok-b.png", "image/png"), kind: "image" },
        { file: file("ok-c.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(setQuoteRefused, { quoteSubmitted: false, quoteRefused: true });

  // 7. Set (`asSet: true`): non-quote 4xx refusal -> quoteRefused: false (reply may restore).
  batchError = new NativeApiError(400, "invalid_media_batch", false);
  const setNonQuoteRefused = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: true,
      files: [
        { file: file("ok-a.png", "image/png"), kind: "image" },
        { file: file("ok-b.png", "image/png"), kind: "image" },
        { file: file("ok-c.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(setNonQuoteRefused, { quoteSubmitted: false, quoteRefused: false });

  // 8. Set (`asSet: true`): succeeds -> quoteSubmitted: true.
  batchError = null;
  const setOk = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: true,
      files: [
        { file: file("ok-a.png", "image/png"), kind: "image" },
        { file: file("ok-b.png", "image/png"), kind: "image" },
        { file: file("ok-c.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(setOk, { quoteSubmitted: true, quoteRefused: false });

  // 9. Uncertain submission errors (network / 503) count as submitted so item 2 never duplicates the quote.
  sentRequests.length = 0;
  sendMediaErrorBySource = new Map([["uncertain-1.png", new NativeApiError(503, "service_unavailable", true)]]);
  const uncertainItems = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: false,
      files: [
        { file: file("uncertain-1.png", "image/png"), kind: "image" },
        { file: file("follow-2.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(uncertainItems, { quoteSubmitted: true, quoteRefused: false });
  assert.equal(sentRequests.length, 2);
  assert.deepEqual(sentRequests[0].quote, quote);
  assert.equal("quote" in sentRequests[1], false, "uncertain carrier consumes quote so item 2 does not duplicate it");

  sendMediaErrorBySource = new Map();
  batchError = new Error("lost response");
  const uncertainSet = await sendAttachmentBatch(
    outbox,
    {
      thread: "mei",
      quality: "normal",
      asSet: true,
      files: [
        { file: file("ok-a.png", "image/png"), kind: "image" },
        { file: file("ok-b.png", "image/png"), kind: "image" },
        { file: file("ok-c.png", "image/png"), kind: "image" },
      ],
    },
    reply,
  );
  assert.deepEqual(uncertainSet, { quoteSubmitted: true, quoteRefused: false });
});
