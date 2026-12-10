import test from "node:test";
import assert from "node:assert/strict";
import { NATIVE_MAX_SOURCE_BYTES, NativeApiError } from "@agent-wechat/shared";
import {
  FavoriteMediaStore,
  classifyFavoriteMediaError,
  isFavoriteAutoDownloadEligible,
  resolveFavoriteAssetView,
} from "../src/favorites/favorite-media-store.ts";
import { parseFavoriteNoteHtml, safeNoteHref } from "../src/favorites/favorite-note-html.ts";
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

function makeAsset(overrides = {}) {
  return {
    id: "asset_1",
    accountId: "acc1",
    messageId: null,
    favoriteId: 1001,
    itemId: "d1",
    kind: "image",
    variant: "original",
    actualVariant: null,
    state: "pending",
    contentType: null,
    byteLength: null,
    advertisedByteLength: 1024,
    autoDownloadAllowed: true,
    sha256: null,
    filename: "photo.jpg",
    expiresAt: null,
    reason: null,
    retryable: true,
    jobId: null,
    contentUrl: null,
    animationFrames: null,
    officialWriteback: "pending",
    ...overrides,
  };
}

function makeNote(overrides = {}) {
  return {
    id: 2001,
    type: "note",
    typeCode: 18,
    title: null,
    description: null,
    tags: [],
    source: { from: "wxid_self", chat: null, sourceId: "src_1" },
    createdAt: 1700000000,
    updatedAt: 1700000000,
    status: "complete",
    link: null,
    location: null,
    dataItems: [
      { dataId: "body_1", htmlId: "WeNoteHtmlFile", type: "file", typeCode: 8, title: "body.htm", description: null, format: ".htm", size: 120 },
      { dataId: "text_1", htmlId: "-1", type: "text", typeCode: 1, title: null, description: "Hello note", format: null, size: null },
    ],
    chatHistory: null,
    ...overrides,
  };
}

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
  const client = {
    async favoriteItemMedia() {
      return { items: [thumb, largePhoto, videoOrig, fileOrig] };
    },
    async transferFavoriteItemMedia(_account, _favId, _dataId, req) {
      transfers.push(req);
      return {
        id: `job_${req.assetId}`,
        accountId: "acc1",
        kind: "download",
        state: "available",
        phase: "completed",
        attempts: 1,
        cancelRequested: false,
        retryable: false,
        reason: null,
        assetId: req.assetId,
        sourceId: null,
        threadId: null,
        serverMessageId: null,
        completedBytes: 8192,
        totalBytes: 8192,
        result: null,
        createdAt: "2026-12-09T00:00:00Z",
        updatedAt: "2026-12-09T00:00:00Z",
      };
    },
    async job() {
      throw new Error("should not poll already available job");
    },
    async cancelJob() {
      throw new Error("unused");
    },
    async retryJob() {
      throw new Error("unused");
    },
    async mediaContent() {
      throw new Error("unused");
    },
  };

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

  const client = {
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
      return {
        id: "job_body",
        accountId: "acc1",
        kind: "download",
        state: "running",
        phase: "downloading",
        attempts: 1,
        cancelRequested: false,
        retryable: false,
        reason: null,
        assetId: req.assetId,
        sourceId: null,
        threadId: null,
        serverMessageId: null,
        completedBytes: 10,
        totalBytes: 27,
        result: null,
        createdAt: "2026-12-09T00:00:00Z",
        updatedAt: "2026-12-09T00:00:00Z",
      };
    },
    async job() {
      jobPolls += 1;
      ready = true;
      return {
        id: "job_body",
        accountId: "acc1",
        kind: "download",
        state: "available",
        phase: "completed",
        attempts: 1,
        cancelRequested: false,
        retryable: false,
        reason: null,
        assetId: "body_asset",
        sourceId: null,
        threadId: null,
        serverMessageId: null,
        completedBytes: 27,
        totalBytes: 27,
        result: null,
        createdAt: "2026-12-09T00:00:00Z",
        updatedAt: "2026-12-09T00:00:00Z",
      };
    },
    async cancelJob() {
      throw new Error("unused");
    },
    async retryJob() {
      throw new Error("unused");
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
  };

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
