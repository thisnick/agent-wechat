import test from "node:test";
import assert from "node:assert/strict";
import { NATIVE_MAX_SOURCE_BYTES, NativeApiError } from "@agent-wechat/shared";
import {
  FavoriteMediaStore,
  classifyFavoriteMediaCode,
  classifyFavoriteMediaError,
  isFavoriteAutoDownloadEligible,
  isFavoritePhotoLoading,
  resolveFavoriteAssetView,
} from "../src/favorites/favorite-media-store.ts";
import { useFavoriteAssetBlob, useFavoriteItemMedia, useFavoriteNoteHtml } from "../src/favorites/use-favorite-media.ts";
import { useFavorites } from "../src/favorites/use-favorites.ts";
import { makeAsset, makeJob, makeMediaClient, makeNote } from "./fixtures/favorites-fixtures.mjs";
import { mountHook } from "./fixtures/react-dom-harness.mjs";
import { parseFavoriteNoteHtml, resolvedSafeNoteTag, safeNoteHref } from "../src/favorites/favorite-note-html.ts";
import {
  NOTE_MEDIA_LIMIT,
  findNoteHtmlBodyItem,
  findSidebarThumbnailItem,
  isEditableNote,
  isNoteHtmlDataItem,
  isNoteMarkdownDataItem,
  noteVisibleAttachments,
} from "../src/favorites/favorites-helpers.ts";
import {
  buildFavoriteNoteBlocks,
  buildFavoriteNoteInput,
  canSubmitRichNoteEdit,
  classifyNoteAttachmentFile,
  classifyNoteEditError,
  doesReloadedRichNoteMatchDraft,
  hasUnsavedRichNoteChanges,
  noteDraftFingerprint,
  selectNoteFilesToAdd,
  uploadNoteDraftAttachments,
  validateRichNoteDraft,
} from "../src/favorites/favorite-note-helpers.ts";

function collectText(nodes) {
  let out = "";
  for (const node of nodes) {
    if (node.kind === "text") out += node.text;
    else if (node.kind === "element") out += collectText(node.children);
  }
  return out;
}

function collectNodes(nodes, predicate, acc = []) {
  for (const node of nodes) {
    if (predicate(node)) acc.push(node);
    if (node.kind === "element") collectNodes(node.children, predicate, acc);
  }
  return acc;
}

test("parseFavoriteNoteHtml strips XSS vectors while preserving safe formatting and http/https links", () => {
  const malicious = [
    '<script>alert("xss")</script>',
    "<style>body{display:none}</style>",
    '<iframe src="https://evil.invalid">nope</iframe>',
    '<svg onload="alert(1)"><script>bad()</script></svg>',
    '<p onclick="alert(1)" style="color:red">Hello <strong>world</strong> &amp; <em>friends</em></p>',
    '<a href="javascript:alert(1)">bad js link</a>',
    '<a href="&#106;avascript:alert(1)">encoded js link</a>',
    '<a href="data:text/html,<script>alert(1)</script>">data link</a>',
    '<a href="https://example.invalid/guide?a=1&amp;b=2">safe link</a>',
    '<img src="https://tracker.invalid/pixel.png" onerror="alert(1)" />',
    "<!-- hidden comment --><ul><li>Item 1</li><li>Item 2</li></ul><hr/>",
  ].join("");

  const parsed = parseFavoriteNoteHtml(malicious, []);
  const text = collectText(parsed.nodes);
  assert.doesNotMatch(text, /alert|display:none|nope|bad\(\)|hidden comment/);
  assert.match(text, /Hello world & friends/);
  assert.match(text, /bad js link/);
  assert.match(text, /safe link/);
  assert.match(text, /Item 1Item 2/);

  const links = collectNodes(parsed.nodes, (node) => node.kind === "element" && node.tag === "a");
  assert.equal(links.length, 1);
  assert.equal(links[0].href, "https://example.invalid/guide?a=1&b=2");

  const hrs = collectNodes(parsed.nodes, (node) => node.kind === "hr");
  assert.equal(hrs.length, 1);

  assert.equal(safeNoteHref("javascript:alert(1)"), null);
  assert.equal(safeNoteHref("java\tscript:alert(1)"), null);
  assert.equal(safeNoteHref("&#x6a;avascript:alert(1)"), null);
  assert.equal(safeNoteHref("data:image/png;base64,AAA"), null);
  assert.equal(safeNoteHref("http://example.invalid/page"), "http://example.invalid/page");
});

test("parseFavoriteNoteHtml maps inline WeNote_N placeholders and collects unreferenced trailing attachments", () => {
  // Expected shape emitted by official WeChat notes and wechat-protocol's favorite_note_parts_html.
  const html = [
    "<div>Morning hike</div>",
    '<div><object data-type="2" id="WeNote_1" name="WeNote_1" class="item item-"></object></div>',
    '<div><wx-object id="WeNote_2">ignored fallback</wx-object></div>',
    '<div><object id="WeNote_999">unknown object</object></div>',
    "<br/>",
  ].join("");

  const dataItems = [
    { dataId: "body", htmlId: "WeNoteHtmlFile", type: "file", typeCode: 8, title: "body.htm", description: null, format: ".htm", size: 200 },
    { dataId: "txt", htmlId: "-1", type: "text", typeCode: 1, title: null, description: "Morning hike", format: null, size: null },
    { dataId: "img_1", htmlId: "WeNote_1", type: "image", typeCode: 2, title: "trail.jpg", description: null, format: "jpg", size: 4096 },
    { dataId: "vid_2", htmlId: "WeNote_2", type: "video", typeCode: 4, title: "clip.mp4", description: null, format: "mp4", size: 102400 },
    { dataId: "pdf_3", htmlId: "WeNote_3", type: "file", typeCode: 8, title: "map.pdf", description: null, format: "pdf", size: 20480 },
  ];

  const parsed = parseFavoriteNoteHtml(html, dataItems);
  const inline = collectNodes(parsed.nodes, (node) => node.kind === "attachment");
  assert.deepEqual(inline, [
    { kind: "attachment", htmlId: "WeNote_1", dataId: "img_1" },
    { kind: "attachment", htmlId: "WeNote_2", dataId: "vid_2" },
  ]);
  assert.equal(parsed.referencedHtmlIds.has("WeNote_1"), true);
  assert.equal(parsed.referencedHtmlIds.has("WeNote_2"), true);
  assert.equal(parsed.referencedHtmlIds.has("WeNote_3"), false);
  assert.deepEqual(
    parsed.trailingAttachments.map((item) => item.dataId),
    ["pdf_3"],
  );
  assert.doesNotMatch(collectText(parsed.nodes), /ignored fallback|unknown object/);
});

test("auto-download gating strictly honors autoDownloadAllowed === true and never auto-downloads large photos, videos, or files", async () => {
  const thumb = makeAsset({ id: "a_thumb", variant: "thumbnail", autoDownloadAllowed: true, advertisedByteLength: 8192 });
  const smallPhoto = makeAsset({ id: "a_small", variant: "original", autoDownloadAllowed: true, advertisedByteLength: 2 * 1024 * 1024 });
  const largePhoto = makeAsset({ id: "a_large", variant: "original", autoDownloadAllowed: false, advertisedByteLength: 9 * 1024 * 1024 });
  const videoOrig = makeAsset({ id: "a_vid", kind: "video", variant: "original", autoDownloadAllowed: false, advertisedByteLength: 4 * 1024 * 1024 });
  const fileOrig = makeAsset({ id: "a_file", kind: "file", variant: "original", autoDownloadAllowed: false, advertisedByteLength: 1000 });
  const unsetFlag = makeAsset({ id: "a_unset", variant: "thumbnail", autoDownloadAllowed: undefined });

  assert.equal(isFavoriteAutoDownloadEligible(thumb), true);
  assert.equal(isFavoriteAutoDownloadEligible(smallPhoto), true);
  assert.equal(isFavoriteAutoDownloadEligible(largePhoto), false);
  assert.equal(isFavoriteAutoDownloadEligible(videoOrig), false);
  assert.equal(isFavoriteAutoDownloadEligible(fileOrig), false);
  assert.equal(isFavoriteAutoDownloadEligible(unsetFlag), false);

  const transfers = [];
  const client = makeMediaClient({
    async favoriteItemMedia() {
      return { items: [thumb, largePhoto, videoOrig, fileOrig] };
    },
    async transferFavoriteItemMedia(_account, _favId, _dataId, req) {
      transfers.push(req);
      return makeJob({ id: `job_${req.assetId}`, assetId: req.assetId, completedBytes: 8192, totalBytes: 8192 });
    },
    async job() {
      throw new Error("should not poll already available job");
    },
  });

  const store = new FavoriteMediaStore(client, { pollIntervalMs: 5 });
  const entry = store.entry("acc1", 1001, "d1");
  await entry.load();
  entry.autoDownloadEligible();
  // Calling twice must remain deduplicated.
  entry.autoDownloadEligible();
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(transfers, [{ assetId: "a_thumb", quality: "thumbnail" }]);
  store.close();
});

test("FavoriteMediaStore deduplicates transfers, loads WeNoteHtmlFile bodies, classifies errors, and revokes blob URLs on eviction/clear", async () => {
  let listCount = 0;
  let transferCount = 0;
  let jobPolls = 0;
  let ready = false;
  const htmlBytes = new TextEncoder().encode("<div><p>Note body</p></div>");
  const blobBytes = new Uint8Array([1, 2, 3, 4]);

  const client = makeMediaClient({
    async favoriteItemMedia(_acc, _fav, dataId) {
      listCount += 1;
      if (dataId === "missing_item") throw new NativeApiError(404, "favorite_item_not_found");
      return {
        items: [
          makeAsset({
            id: "body_asset",
            kind: "file",
            variant: "original",
            itemId: dataId,
            autoDownloadAllowed: false,
            state: ready ? "available" : "pending",
            actualVariant: ready ? "original" : null,
            contentType: ready ? "text/html" : null,
            byteLength: ready ? htmlBytes.byteLength : null,
            sha256: ready ? "abc123" : null,
          }),
        ],
      };
    },
    async transferFavoriteItemMedia(_acc, _fav, _dataId, req) {
      transferCount += 1;
      return makeJob({ id: "job_body", state: "running", phase: "downloading", assetId: req.assetId, completedBytes: 10, totalBytes: 27 });
    },
    async job() {
      jobPolls += 1;
      ready = true;
      return makeJob({ id: "job_body", assetId: "body_asset", completedBytes: 27, totalBytes: 27 });
    },
    async mediaContent(_acc, assetId) {
      return {
        bytes: assetId === "body_asset" ? htmlBytes : blobBytes,
        contentType: assetId === "body_asset" ? "text/html" : "image/jpeg",
        etag: null,
        contentRange: null,
        sourceSha256: null,
        status: 200,
      };
    },
  });

  let nextUrl = 0;
  const revoked = [];
  const store = new FavoriteMediaStore(client, {
    pollIntervalMs: 5,
    maxBlobEntries: 1,
    urlOps: {
      createObjectURL: () => `blob:test-${++nextUrl}`,
      revokeObjectURL: (url) => revoked.push(url),
    },
  });

  const entry = store.entry("acc1", 1001, "body_data");
  await Promise.all([entry.load(), entry.load()]);
  assert.equal(listCount, 1);

  entry.ensureNoteBody();
  entry.ensureNoteBody();
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.equal(transferCount, 1);
  assert.equal(jobPolls, 1);
  assert.equal(entry.snapshot().assets[0].state, "available");

  const text = await store.readTextContent(entry.snapshot().assets[0]);
  assert.equal(text, "<div><p>Note body</p></div>");

  // 404 item classification
  const missingEntry = store.entry("acc1", 1001, "missing_item");
  await missingEntry.load();
  assert.equal(missingEntry.snapshot().error?.kind, "not_found");
  assert.equal(missingEntry.snapshot().error?.retryable, false);

  // Error/state classification checks
  assert.equal(classifyFavoriteMediaError(new NativeApiError(410, "media_expired")).kind, "expired");
  assert.equal(classifyFavoriteMediaError(new NativeApiError(410, "media_expired")).retryable, false);
  assert.equal(classifyFavoriteMediaError(new NativeApiError(409, "media_key_missing")).kind, "unsupported");
  assert.equal(classifyFavoriteMediaError(new NativeApiError(409, "media_key_missing")).retryable, false);

  const unsupportedView = resolveFavoriteAssetView(makeAsset({ state: "unsupported", reason: "media_key_missing", retryable: false }), {
    assets: [],
    jobs: {},
    starting: [],
    assetErrors: {},
    loaded: true,
    loading: false,
    error: null,
  });
  assert.equal(unsupportedView.kind, "unsupported");
  assert.equal(unsupportedView.retryable, false);
  assert.match(unsupportedView.error.message, /decryption key/i);

  const retryableFailView = resolveFavoriteAssetView(makeAsset({ state: "failed", reason: "transport_unavailable", retryable: true }), {
    assets: [],
    jobs: {},
    starting: [],
    assetErrors: {},
    loaded: true,
    loading: false,
    error: null,
  });
  assert.equal(retryableFailView.kind, "failed");
  assert.equal(retryableFailView.retryable, true);

  // Ref-counted LRU blob URL eviction + revocation on release and clear
  const cachedA = makeAsset({ id: "img_a", state: "available", actualVariant: "original", contentType: "image/jpeg", byteLength: 4, sha256: "sa" });
  const cachedB = makeAsset({ id: "img_b", state: "available", actualVariant: "original", contentType: "image/jpeg", byteLength: 4, sha256: "sb" });
  const leaseA = store.acquireBlob(cachedA);
  const valA = await leaseA.ready;
  assert.equal(valA.url, "blob:test-1");
  leaseA.release();

  const leaseB = store.acquireBlob(cachedB);
  const valB = await leaseB.ready;
  assert.equal(valB.url, "blob:test-2");
  // Evicted idle blob A once maxBlobEntries (1) was exceeded.
  assert.deepEqual(revoked, ["blob:test-1"]);

  store.clear("acc1");
  assert.deepEqual(revoked, ["blob:test-1", "blob:test-2"]);
  assert.equal(store.blobCount(), 0);
  store.close();
});

test("isEditableNote matches #1202 FavoriteStoredNote::is_editable eligibility rules", () => {
  const imageItem = { dataId: "img_1", htmlId: "WeNote_1", type: "image", typeCode: 2, title: "a.jpg", description: null, format: "jpg", size: 1024 };
  const videoItem = { dataId: "vid_1", htmlId: "WeNote_2", type: "video", typeCode: 4, title: "v.mp4", description: null, format: "mp4", size: 4096 };
  const fileItem = { dataId: "file_1", htmlId: "WeNote_3", type: "file", typeCode: 8, title: "doc.pdf", description: null, format: "pdf", size: 2048 };
  const htmlAttachment = {
    dataId: "html_att",
    htmlId: "WeNote_4",
    type: "file",
    typeCode: 8,
    title: "export.html",
    description: null,
    format: "html",
    size: 512,
  };
  const voiceItem = { dataId: "aud_1", htmlId: "WeNote_5", type: "voice", typeCode: 3, title: "clip.silk", description: null, format: "silk", size: 512 };
  const mdBody = { dataId: "md_body", htmlId: "WeNoteHtmlFile", type: "file", typeCode: 8, title: "note.md", description: null, format: ".md", size: 100 };

  assert.equal(isEditableNote(makeNote()), true);
  // Rich note with image, video, file (and even a user-attached .html file with htmlId WeNote_4) is editable.
  const richNote = makeNote({
    dataItems: [...makeNote().dataItems, imageItem, videoItem, fileItem, htmlAttachment],
  });
  assert.equal(isEditableNote(richNote), true);
  assert.equal(isNoteHtmlDataItem(htmlAttachment), false);
  assert.equal(findNoteHtmlBodyItem(richNote)?.dataId, "body_1");
  assert.equal(findSidebarThumbnailItem(richNote, richNote)?.dataId, "img_1");
  assert.equal(noteVisibleAttachments(richNote).length, 4);

  // Voice notes, .md notes, titled notes, incomplete notes, missing dataId, and duplicate dataId remain read-only.
  assert.equal(isEditableNote(makeNote({ dataItems: [...makeNote().dataItems, voiceItem] })), false);
  assert.equal(isNoteMarkdownDataItem(mdBody), true);
  assert.equal(isEditableNote(makeNote({ dataItems: [mdBody, makeNote().dataItems[1]] })), false);
  assert.equal(isEditableNote(makeNote({ title: "Conflicting edit(2026-12-9)" })), false);
  assert.equal(isEditableNote(makeNote({ description: "Extra" })), false);
  assert.equal(isEditableNote(makeNote({ status: "pending", dataItems: [] })), false);
  assert.equal(isEditableNote(makeNote({ dataItems: [...makeNote().dataItems, { ...imageItem, dataId: null }] })), false);
  assert.equal(isEditableNote(makeNote({ dataItems: [...makeNote().dataItems, imageItem, imageItem] })), false);
  assert.equal(isEditableNote(makeNote({ type: "image", typeCode: 2 })), false);
});

test("rich note block builder, file limits, dirty tracking, uploads, and #1202 errors behave predictably", async () => {
  assert.equal(classifyNoteAttachmentFile({ name: "pic.JPG", type: "" }), "image");
  assert.equal(classifyNoteAttachmentFile({ name: "clip.mov", type: "video/quicktime" }), "video");
  assert.equal(classifyNoteAttachmentFile({ name: "spec.pdf", type: "application/pdf" }), "file");
  assert.equal(classifyNoteAttachmentFile({ name: "archive.bin", type: "application/octet-stream" }), "file");

  // File validation: empty, >200 MiB, and 30-item cap
  const picked = selectNoteFilesToAdd(NOTE_MEDIA_LIMIT - 1, [
    { name: "empty.txt", size: 0, type: "text/plain" },
    { name: "huge.bin", size: NATIVE_MAX_SOURCE_BYTES + 1, type: "application/octet-stream" },
    { name: "ok.jpg", size: 1024, type: "image/jpeg" },
    { name: "overflow.pdf", size: 1024, type: "application/pdf" },
  ]);
  assert.equal(picked.accepted.length, 1);
  assert.equal(picked.accepted[0].mediaKind, "image");
  assert.ok(picked.error.length > 0);
  assert.equal(validateRichNoteDraft("", 0), "empty");
  assert.equal(validateRichNoteDraft("", 1), null);
  assert.equal(validateRichNoteDraft("ok", NOTE_MEDIA_LIMIT + 1), "too_many_attachments");

  // FavoriteNoteBlock[] & FavoriteNoteInput builder
  assert.deepEqual(buildFavoriteNoteInput("Plain text", [], false), { text: "Plain text" });
  // Removing all existing attachments must still send { blocks } so the backend deletes them.
  assert.deepEqual(buildFavoriteNoteInput("Only text left", [], true), { blocks: [{ kind: "text", text: "Only text left" }] });
  assert.deepEqual(
    buildFavoriteNoteBlocks("Caption\r\nLine 2", [
      { kind: "existing", dataId: "old_1" },
      { kind: "image", sourceId: "src_img" },
      { kind: "video", sourceId: "src_vid" },
      { kind: "file", sourceId: "src_file" },
    ]),
    [
      { kind: "text", text: "Caption\nLine 2" },
      { kind: "existing", dataId: "old_1" },
      { kind: "image", sourceId: "src_img" },
      { kind: "video", sourceId: "src_vid" },
      { kind: "file", sourceId: "src_file" },
    ],
  );
  // Attachment-only note omits empty text block.
  assert.deepEqual(buildFavoriteNoteBlocks("   \n ", [{ kind: "image", sourceId: "src_img" }]), [{ kind: "image", sourceId: "src_img" }]);

  // Dirty detection covers attachment edits even when text is unchanged.
  const initAtts = [{ kind: "existing", key: "existing:old_1" }];
  const fpInitial = noteDraftFingerprint("Same text", initAtts);
  const fpRemoved = noteDraftFingerprint("Same text", []);
  const fpAdded = noteDraftFingerprint("Same text", [...initAtts, { kind: "new", key: "new:1" }]);
  assert.equal(hasUnsavedRichNoteChanges(fpInitial, fpInitial, null), false);
  assert.equal(hasUnsavedRichNoteChanges(fpInitial, fpRemoved, null), true);
  assert.equal(hasUnsavedRichNoteChanges(fpInitial, fpAdded, null), true);
  assert.equal(canSubmitRichNoteEdit(fpInitial, fpAdded, null, "Same text", 2, false), true);
  assert.equal(canSubmitRichNoteEdit(fpInitial, fpAdded, fpAdded, "Same text", 2, false), false);

  // Upload helper preserves existing dataIds, uploads new files, and releases staged uploads on failure.
  const released = [];
  let seq = 0;
  const uploadClient = {
    async upload(_acc, _bytes, name) {
      seq += 1;
      if (name === "fail.pdf") throw new NativeApiError(500, "operation_failed");
      return { id: `up_${seq}`, name, mediaType: "application/octet-stream", byteLength: 10, sha256: "00" };
    },
    async releaseUpload(_acc, id) {
      released.push(id);
      return { id, released: true };
    },
  };
  const progressEvents = [];
  const okDraft = [
    { kind: "existing", key: "existing:old_1", dataId: "old_1", item: makeNote().dataItems[0] },
    { kind: "new", key: "new:1", mediaKind: "image", file: new Blob(["x"]), name: "a.jpg", size: 1, contentType: "image/jpeg", previewUrl: null },
  ];
  const uploaded = await uploadNoteDraftAttachments(uploadClient, "acc1", okDraft, (done, total) => progressEvents.push([done, total]));
  assert.deepEqual(uploaded.resolved, [
    { kind: "existing", dataId: "old_1" },
    { kind: "image", sourceId: "up_1" },
  ]);
  assert.deepEqual(progressEvents, [[1, 1]]);

  const failingDraft = [
    { kind: "new", key: "new:2", mediaKind: "image", file: new Blob(["x"]), name: "good.jpg", size: 1, contentType: "image/jpeg", previewUrl: null },
    { kind: "new", key: "new:3", mediaKind: "file", file: new Blob(["y"]), name: "fail.pdf", size: 1, contentType: "application/pdf", previewUrl: null },
  ];
  await assert.rejects(() => uploadNoteDraftAttachments(uploadClient, "acc1", failingDraft));
  assert.deepEqual(released, ["up_2"]);

  // Reloaded match check after unconfirmed edit
  const reloadedAfterRemoval = makeNote({
    dataItems: [...makeNote().dataItems],
  });
  assert.equal(doesReloadedRichNoteMatchDraft("Hello note", ["img_1"], "Hello note", [], reloadedAfterRemoval), true);

  // #1202 error classification
  assert.equal(classifyNoteEditError(new NativeApiError(400, "favorite_note_media_limit")).kind, "error");
  assert.match(classifyNoteEditError(new NativeApiError(400, "favorite_note_media_limit")).message, /30/);
  assert.match(classifyNoteEditError(new NativeApiError(413, "favorite_media_too_large")).message, /200 MB/i);
  assert.match(classifyNoteEditError(new NativeApiError(404, "favorite_note_item_not_found")).message, /no longer stored/i);
});

test("cancelled downloads stay retryable pending views instead of permanent expired errors", () => {
  const cancelledCode = classifyFavoriteMediaCode("media_cancelled", "failed", true);
  assert.equal(cancelledCode.kind, "failed");
  assert.equal(cancelledCode.retryable, true);

  const cancelledErr = classifyFavoriteMediaError(new NativeApiError(410, "media_cancelled", true));
  assert.equal(cancelledErr.kind, "failed");
  assert.equal(cancelledErr.retryable, true);
  const cancelledErrDefault = classifyFavoriteMediaError(new NativeApiError(410, "media_cancelled"));
  assert.equal(cancelledErrDefault.kind, "failed");
  assert.equal(cancelledErrDefault.retryable, true);

  const expiredErr = classifyFavoriteMediaError(new NativeApiError(410, "media_expired"));
  assert.equal(expiredErr.kind, "expired");
  assert.equal(expiredErr.retryable, false);

  const photoTooLarge = classifyFavoriteMediaCode("image_size_limit", "unsupported", false);
  assert.equal(photoTooLarge.kind, "unsupported");
  assert.equal(photoTooLarge.retryable, false);
  assert.match(photoTooLarge.message, /25 MB/i);

  const baseState = { assets: [], jobs: {}, starting: [], assetErrors: {}, loaded: true, loading: false, error: null };
  const oversizedPhotoView = resolveFavoriteAssetView(makeAsset({ state: "unsupported", reason: "image_size_limit", retryable: false }), baseState);
  assert.equal(oversizedPhotoView.kind, "unsupported");
  assert.equal(oversizedPhotoView.retryable, false);
  assert.match(oversizedPhotoView.error?.message ?? "", /25 MB/i);
  const cancelledAssetView = resolveFavoriteAssetView(makeAsset({ state: "cancelled", reason: "media_cancelled", retryable: true }), baseState);
  assert.equal(cancelledAssetView.kind, "pending");
  assert.equal(cancelledAssetView.retryable, true);
  assert.equal(cancelledAssetView.error, null);

  const cancelledJob = makeJob({
    id: "job_c",
    state: "cancelled",
    phase: "cancelled",
    cancelRequested: true,
    retryable: true,
    reason: "media_cancelled",
    completedBytes: 0,
  });
  const cancelledJobView = resolveFavoriteAssetView(makeAsset({ state: "pending" }), { ...baseState, jobs: { asset_1: cancelledJob } });
  assert.equal(cancelledJobView.kind, "pending");
  assert.equal(cancelledJobView.retryable, true);
  assert.equal(cancelledJobView.error, null);

  const failedAfterCancel = resolveFavoriteAssetView(makeAsset({ state: "cancelled", reason: "media_cancelled" }), {
    ...baseState,
    jobs: { asset_1: makeJob({ state: "failed", phase: "failed", retryable: true, reason: "transport_unavailable" }) },
  });
  assert.equal(failedAfterCancel.kind, "failed");
  assert.equal(failedAfterCancel.retryable, true);
});

test("parseFavoriteNoteHtml prevents stripped-subtree escapes, handles unquoted self-closing placeholders, raw tags, and nested anchors", () => {
  const dataItems = [{ dataId: "img_1", htmlId: "WeNote_1", type: "image", typeCode: 2, title: "a.jpg", description: null, format: "jpg", size: 1024 }];

  // Outer close tag inside a stripped subtree must not escape skip mode.
  const escaped = parseFavoriteNoteHtml("<div><svg></div><p>ESCAPED</p></svg><p>SAFE</p>", []);
  assert.doesNotMatch(collectText(escaped.nodes), /ESCAPED/);
  assert.match(collectText(escaped.nodes), /SAFE/);

  // Nested same-name stripped tags keep skipping until the outermost stripped tag closes.
  const nestedSkip = parseFavoriteNoteHtml("<div><svg><svg>INNER</svg>OUTER</svg><p>AFTER</p></div>", []);
  assert.doesNotMatch(collectText(nestedSkip.nodes), /INNER|OUTER/);
  assert.match(collectText(nestedSkip.nodes), /AFTER/);

  // Stripped subtree opening at depth >= 32 still skips its entire subtree.
  const deepHtml = `${"<div>".repeat(40)}<svg><p>DEEP_EVIL</p></svg><p>DEEP_SAFE</p>${"</div>".repeat(40)}`;
  const deepParsed = parseFavoriteNoteHtml(deepHtml, []);
  assert.doesNotMatch(collectText(deepParsed.nodes), /DEEP_EVIL/);
  assert.match(collectText(deepParsed.nodes), /DEEP_SAFE/);

  // Unquoted self-closing <object id=WeNote_1/> resolves attachment and preserves following text.
  const unquoted = parseFavoriteNoteHtml("<div>Before<object id=WeNote_1/>After <a href=https://example.invalid/a/b>link</a></div>", dataItems);
  const inline = collectNodes(unquoted.nodes, (node) => node.kind === "attachment");
  assert.deepEqual(inline, [{ kind: "attachment", htmlId: "WeNote_1", dataId: "img_1" }]);
  assert.match(collectText(unquoted.nodes), /BeforeAfter link/);
  const unquotedLinks = collectNodes(unquoted.nodes, (node) => node.kind === "element" && node.tag === "a");
  assert.equal(unquotedLinks[0]?.href, "https://example.invalid/a/b");

  // Many raw <script> tags parse in linear time without O(N^2) lowercasing, even after Unicode İ.
  const manyScripts = `<div>İ${"<script>bad()</script>".repeat(1500)}<p>END</p></div>`;
  const scriptsParsed = parseFavoriteNoteHtml(manyScripts, []);
  assert.doesNotMatch(collectText(scriptsParsed.nodes), /bad\(\)/);
  assert.match(collectText(scriptsParsed.nodes), /END/);

  // Nested <a> tags are unwrapped, and <a>/<p> containing an attachment downgrade to <span>/<div>.
  const nestedAnchors = parseFavoriteNoteHtml(
    '<a href="https://outer.invalid">Outer <a href="https://inner.invalid">Inner</a> Tail</a><a href="https://next.invalid">Next</a><p><a href="https://att.invalid"><object id="WeNote_1"/></a></p>',
    dataItems,
  );
  const anchors = collectNodes(nestedAnchors.nodes, (node) => node.kind === "element" && node.tag === "a");
  assert.equal(anchors.length, 3);
  assert.equal(anchors[0].href, "https://outer.invalid/");
  assert.equal(collectText(anchors[0].children), "Outer Inner Tail");
  assert.equal(anchors[1].href, "https://next.invalid/");
  assert.equal(collectNodes(anchors[0].children, (node) => node.kind === "element" && node.tag === "a").length, 0);
  assert.equal(resolvedSafeNoteTag(anchors[0]), "a");
  assert.equal(resolvedSafeNoteTag(anchors[2]), "span");
  const paragraphs = collectNodes(nestedAnchors.nodes, (node) => node.kind === "element" && node.tag === "p");
  assert.equal(resolvedSafeNoteTag(paragraphs[0]), "div");
});

test("isFavoritePhotoLoading keeps >5 MiB photos in loading state while thumbnail downloads", () => {
  const thumb = makeAsset({ id: "t1", variant: "thumbnail", state: "pending", autoDownloadAllowed: true, advertisedByteLength: 4096 });
  const large = makeAsset({ id: "o1", variant: "original", state: "pending", autoDownloadAllowed: false, advertisedByteLength: 9 * 1024 * 1024 });
  const loadedState = { assets: [thumb, large], jobs: {}, starting: ["t1"], assetErrors: {}, loaded: true, loading: false, error: null };
  const thumbDownloading = resolveFavoriteAssetView(thumb, loadedState);
  const largePending = resolveFavoriteAssetView(large, loadedState);
  assert.equal(thumbDownloading.kind, "downloading");
  assert.equal(largePending.kind, "pending");
  assert.equal(isFavoritePhotoLoading(thumb, thumbDownloading, largePending, loadedState, false), true);

  // Even before autoDownloadEligible starts the transfer, eligible pending thumbnail keeps card loading.
  const preStartState = { ...loadedState, starting: [] };
  assert.equal(isFavoritePhotoLoading(thumb, resolveFavoriteAssetView(thumb, preStartState), largePending, preStartState, false), true);

  // Once thumbnail fails, fall back so the user can tap "Load full photo".
  const failedThumb = { ...thumb, state: "failed", reason: "transport_unavailable" };
  const failedState = { ...preStartState, assets: [failedThumb, large] };
  assert.equal(isFavoritePhotoLoading(failedThumb, resolveFavoriteAssetView(failedThumb, failedState), largePending, failedState, false), false);
});

test("useFavoriteAssetBlob, useFavoriteNoteHtml, and useFavoriteItemMedia support content retries and store invalidations", async () => {
  let blobReads = 0;
  let noteReads = 0;
  let listCalls = 0;
  let nextUrl = 0;
  const revoked = [];
  const cachedPhoto = makeAsset({
    id: "photo_cached",
    favoriteId: 1001,
    itemId: "d1",
    state: "available",
    actualVariant: "original",
    contentType: "image/jpeg",
    byteLength: 4,
    sha256: "s1",
  });
  const otherPhoto = makeAsset({
    id: "photo_other",
    favoriteId: 1002,
    itemId: "d2",
    state: "available",
    actualVariant: "original",
    contentType: "image/jpeg",
    byteLength: 4,
    sha256: "s2",
  });
  const cachedNote = makeAsset({
    id: "note_cached",
    favoriteId: 1001,
    itemId: "body_1",
    kind: "file",
    variant: "original",
    state: "available",
    actualVariant: "original",
    contentType: "text/html",
    byteLength: 12,
    sha256: "sn1",
  });

  const client = makeMediaClient({
    async favoriteItemMedia(_acc, _fav, dataId) {
      listCalls += 1;
      return { items: [dataId === "body_1" ? cachedNote : cachedPhoto] };
    },
    async mediaContent(_acc, assetId) {
      if (assetId === "photo_cached") {
        blobReads += 1;
        if (blobReads === 1) throw new NativeApiError(500, "operation_failed", true);
        return { bytes: new Uint8Array([1, 2, 3, 4]), contentType: "image/jpeg", etag: null, contentRange: null, sourceSha256: null, status: 200 };
      }
      if (assetId === "photo_other") {
        return { bytes: new Uint8Array([5, 6, 7, 8]), contentType: "image/jpeg", etag: null, contentRange: null, sourceSha256: null, status: 200 };
      }
      noteReads += 1;
      if (noteReads === 1) throw new NativeApiError(500, "operation_failed", true);
      return { bytes: new TextEncoder().encode("<p>Retry</p>"), contentType: "text/html", etag: null, contentRange: null, sourceSha256: null, status: 200 };
    },
  });

  const store = new FavoriteMediaStore(client, {
    urlOps: { createObjectURL: () => `blob:hook-${++nextUrl}`, revokeObjectURL: (url) => revoked.push(url) },
  });

  const blobHook = await mountHook(({ asset }) => useFavoriteAssetBlob(store, asset, true), { asset: cachedPhoto });
  const otherHook = await mountHook(({ asset }) => useFavoriteAssetBlob(store, asset, true), { asset: otherPhoto });
  const itemHook = await mountHook(() => useFavoriteItemMedia(store, "acc1", 1001, "d1", { enabled: true }), {});
  const noteHook = await mountHook(() => useFavoriteNoteHtml(store, "acc1", 1001, "body_1"), {});

  // First cached /content read failed; retry() must re-fetch and succeed.
  assert.equal(blobHook.current().url, "");
  assert.equal(blobHook.current().error?.retryable, true);
  assert.equal(noteHook.current().html, null);
  assert.equal(noteHook.current().error?.retryable, true);
  const otherUrl = otherHook.current().url;
  assert.ok(otherUrl.startsWith("blob:hook-"));

  await blobHook.flush(async () => {
    blobHook.current().retry();
  });
  await noteHook.flush(async () => {
    noteHook.current().retry();
  });
  const firstPhotoUrl = blobHook.current().url;
  assert.ok(firstPhotoUrl.startsWith("blob:hook-"));
  assert.equal(blobHook.current().error, null);
  assert.equal(noteHook.current().html, "<p>Retry</p>");

  // Invalidating favorite 1001 revokes its blob, re-acquires a fresh URL, reloads item media, and leaves 1002 intact.
  const listsBeforeInvalidate = listCalls;
  await blobHook.flush(async () => {
    store.invalidateFavorite("acc1", 1001);
  });
  assert.ok(revoked.includes(firstPhotoUrl));
  assert.notEqual(blobHook.current().url, firstPhotoUrl);
  assert.ok(blobHook.current().url.startsWith("blob:hook-"));
  assert.equal(otherHook.current().url, otherUrl);
  assert.ok(!revoked.includes(otherUrl));
  assert.ok(listCalls > listsBeforeInvalidate);
  assert.equal(itemHook.current().state.loaded, true);

  // Clearing the account revokes and re-acquires all mounted account blobs.
  const secondPhotoUrl = blobHook.current().url;
  await blobHook.flush(async () => {
    store.clear("acc1");
  });
  assert.ok(revoked.includes(secondPhotoUrl));
  assert.ok(revoked.includes(otherUrl));
  assert.notEqual(blobHook.current().url, secondPhotoUrl);

  await noteHook.unmount();
  await itemHook.unmount();
  await otherHook.unmount();
  await blobHook.unmount();
  store.close();
});

test("useFavorites.ensureDetail ignores stale finally() cleanup after an account switch", async () => {
  const resolvers = new Map();
  const calls = [];
  const client = {
    async favorites() {
      return { items: [], nextCursor: null, usage: null };
    },
    async favoriteTags() {
      return { tags: [] };
    },
    favorite(account, id) {
      calls.push(`${account}:${id}`);
      return new Promise((resolve) => {
        resolvers.set(`${account}:${id}#${calls.length}`, resolve);
      });
    },
  };
  const connection = {
    serverId: "srv1",
    favoriteMedia: new FavoriteMediaStore(client),
    session: {
      client,
      onEvent: () => () => {},
      onEventGap: () => () => {},
      onSignedOut: () => () => {},
    },
  };

  const hook = await mountHook(({ account }) => useFavorites({ connection, account, active: true, selectedId: null }), { account: "acc1" });
  await hook.flush(async () => {
    hook.current().ensureDetail(1001);
  });
  assert.deepEqual(calls, ["acc1:1001"]);

  // Switch accounts while acc1:1001 is still in flight, then start acc2:1001.
  await hook.rerender({ account: "acc2" });
  await hook.flush(async () => {
    hook.current().ensureDetail(1001);
  });
  assert.deepEqual(calls, ["acc1:1001", "acc2:1001"]);

  // Resolve stale acc1:1001; its finally() must not erase acc2's inflight entry.
  await hook.flush(async () => {
    resolvers.get("acc1:1001#1")(makeNote({ id: 1001 }));
  });
  await hook.flush(async () => {
    hook.current().ensureDetail(1001);
  });
  assert.deepEqual(calls, ["acc1:1001", "acc2:1001"]);

  await hook.flush(async () => {
    resolvers.get("acc2:1001#2")(makeNote({ id: 1001 }));
  });
  assert.equal(hook.current().detailsById[1001]?.id, 1001);

  await hook.unmount();
  connection.favoriteMedia.close();
});
