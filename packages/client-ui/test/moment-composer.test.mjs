import assert from "node:assert/strict";
import test from "node:test";
import { NATIVE_MAX_SOURCE_BYTES, NativeApiError, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import {
  addComposerPhotos,
  buildMomentPostRequest,
  canShareFavoriteToMoments,
  canShareMessageToMoments,
  createComposerDraft,
  isComposerDraftDirty,
  liveComposerValidationError,
  MAX_MOMENT_MENTIONS,
  MAX_MOMENT_PHOTO_BYTES,
  MAX_MOMENT_PHOTOS,
  parseAdvancedMomentPayload,
  prefillFromFavorite,
  prefillFromMessage,
  sanitizeUploadFilename,
  toggleMention,
  validateComposerDraft,
  validateVideoDuration,
} from "../src/moments/moment-composer-state.ts";
import { isMomentNotFoundError, momentCodeMessage, momentErrorMessage } from "../src/moments/moment-errors.ts";
import { MOMENT_POST_RECEIPT_ID, MomentPostController } from "../src/moments/moment-post-store.ts";

function memoryStorage() {
  const data = new Map();
  return {
    data,
    readState(account, id, kind) {
      return data.get(`${account}:${kind}:${id}`) ?? null;
    },
    writeState(account, id, value, kind) {
      const key = `${account}:${kind}:${id}`;
      if (value === null) data.delete(key);
      else data.set(key, structuredClone(value));
    },
  };
}

function eventBus() {
  const listeners = new Set();
  return {
    onEvent(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    emit(event, account) {
      for (const listener of listeners) listener(event, account);
    },
  };
}

function fakePhoto(index, size = 1024) {
  return {
    id: `p-${index}`,
    file: new Blob(["img"], { type: "image/jpeg" }),
    previewUrl: `blob:photo-${index}`,
    name: `photo-${index}.jpg`,
    size,
  };
}

test("payload builders construct valid MomentPostRequest payloads for all 5 standard kinds", () => {
  // 1. text (normalizes CRLF to LF)
  const textDraft = createComposerDraft({ kind: "text", text: "Hello\r\nMoments" });
  const textBuilt = buildMomentPostRequest(textDraft);
  assert.equal(textBuilt.ok, true);
  assert.deepEqual(textBuilt.request, {
    content: { kind: "text", text: "Hello\nMoments" },
  });

  // Empty text is rejected.
  const emptyText = validateComposerDraft(createComposerDraft({ kind: "text", text: "   " }));
  assert.equal(emptyText.ok, false);

  // 2. images (1-9 photos + optional caption + visible_to + mentions)
  const imagesDraft = {
    ...createComposerDraft({
      kind: "images",
      text: "Sunset walk",
      visibility: { kind: "visible_to", users: ["wxid_mei"], labelIds: [3] },
      mentions: ["wxid_mei", "wxid_daniel"],
    }),
    photos: [fakePhoto(1), fakePhoto(2)],
  };
  const imagesBuilt = buildMomentPostRequest(imagesDraft, { photoSources: ["src-1", "src-2"] });
  assert.equal(imagesBuilt.ok, true);
  assert.deepEqual(imagesBuilt.request, {
    content: { kind: "images", text: "Sunset walk", sources: ["src-1", "src-2"] },
    visibility: { kind: "visible_to", users: ["wxid_mei"], labelIds: [3] },
    mentions: ["wxid_mei", "wxid_daniel"],
  });

  // 3. video (1-30s validated, no cover field)
  const videoDraft = {
    ...createComposerDraft({ kind: "video", text: "Harbor clip" }),
    video: {
      file: new Blob(["mp4"], { type: "video/mp4" }),
      previewUrl: "blob:video-1",
      name: "harbor.mp4",
      size: 2048,
      durationSeconds: 14.5,
      checking: false,
      durationError: null,
    },
  };
  const videoBuilt = buildMomentPostRequest(videoDraft, { videoSource: "vid-1" });
  assert.equal(videoBuilt.ok, true);
  assert.deepEqual(videoBuilt.request, {
    content: { kind: "video", text: "Harbor clip", source: "vid-1" },
  });

  // 4. link with uploaded cover
  const linkDraft = {
    ...createComposerDraft({
      kind: "link",
      text: "Great map",
      title: "Marin Coastal Loop",
      url: "https://example.org/trails/marin",
      visibility: { kind: "hidden_from", users: [], labelIds: [9] },
    }),
    cover: {
      mode: "file",
      file: new Blob(["png"], { type: "image/png" }),
      previewUrl: "blob:cover-1",
      name: "cover.png",
      size: 512,
    },
  };
  const linkBuilt = buildMomentPostRequest(linkDraft, { coverSource: "cov-1" });
  assert.equal(linkBuilt.ok, true);
  assert.deepEqual(linkBuilt.request, {
    content: {
      kind: "link",
      text: "Great map",
      title: "Marin Coastal Loop",
      url: "https://example.org/trails/marin",
      cover: { source: "cov-1" },
    },
    visibility: { kind: "hidden_from", users: [], labelIds: [9] },
  });

  // 5. article with URL cover and Official Account name
  const articleDraft = createComposerDraft({
    kind: "article",
    text: "Weekend read",
    title: "Designing calm software",
    url: "https://mp.weixin.qq.com/s/calm-software",
    accountName: "Field Notes",
    coverUrl: "https://example.org/editorial.jpg",
  });
  const articleBuilt = buildMomentPostRequest(articleDraft);
  assert.equal(articleBuilt.ok, true);
  assert.deepEqual(articleBuilt.request, {
    content: {
      kind: "article",
      text: "Weekend read",
      title: "Designing calm software",
      url: "https://mp.weixin.qq.com/s/calm-software",
      accountName: "Field Notes",
      cover: { url: "https://example.org/editorial.jpg" },
    },
  });
});

test("photo cap enforces 1–9 limit, tracks rejected entries for cleanup, and rejects oversized files", () => {
  const existing = Array.from({ length: 7 }, (_, i) => fakePhoto(i + 1));
  const incoming = [fakePhoto(8), fakePhoto(9), fakePhoto(10), fakePhoto(11, NATIVE_MAX_SOURCE_BYTES + 1)];
  const result = addComposerPhotos(existing, incoming);
  assert.equal(result.next.length, MAX_MOMENT_PHOTOS);
  assert.equal(result.truncated, 1);
  assert.equal(result.oversized, 1);
  assert.deepEqual(
    result.rejected.map((item) => item.id),
    ["p-10", "p-11"],
  );
  assert.equal(validateComposerDraft(createComposerDraft({ kind: "images" })).ok, false);
});

test("video duration validation enforces > 1 and <= 30 seconds when read, and allows unreadable webview codecs through to FFprobe", () => {
  // Undecodable codecs (e.g. HEVC .mov in WebKitGTK) resolve null/NaN and must NOT block submission.
  for (const unknown of [null, undefined, Number.NaN, 0]) {
    const unchecked = validateVideoDuration(unknown);
    assert.deepEqual(unchecked, { ok: true, durationSeconds: null });
  }
  const undecodableDraft = {
    ...createComposerDraft({ kind: "video", text: "iPhone clip" }),
    video: {
      file: new Blob(["hevc"], { type: "video/quicktime" }),
      previewUrl: "blob:hevc-1",
      name: "IMG_1234.MOV",
      size: 4096,
      durationSeconds: null,
      checking: false,
      durationError: null,
    },
  };
  assert.deepEqual(validateComposerDraft(undecodableDraft), { ok: true, mode: "standard" });

  const tooShort = validateVideoDuration(1);
  assert.equal(tooShort.ok, false);
  assert.equal(tooShort.reason, "too_short");

  const validMin = validateVideoDuration(1.1);
  assert.equal(validMin.ok, true);

  const validMax = validateVideoDuration(30);
  assert.equal(validMax.ok, true);

  const tooLong = validateVideoDuration(30.1);
  assert.equal(tooLong.ok, false);
  assert.equal(tooLong.reason, "too_long");
  assert.equal(tooLong.message, "Videos must be 30 seconds or shorter.");
});

test("mentions cap at 10 friends and Only me visibility disables and omits mentions", () => {
  let mentions = [];
  for (let i = 1; i <= 10; i += 1) {
    const toggled = toggleMention(mentions, `wxid_${i}`);
    assert.equal(toggled.limitReached, false);
    mentions = toggled.next;
  }
  assert.equal(mentions.length, MAX_MOMENT_MENTIONS);

  const eleventh = toggleMention(mentions, "wxid_11");
  assert.equal(eleventh.limitReached, true);
  assert.equal(eleventh.next.length, MAX_MOMENT_MENTIONS);

  // Removing an existing mention succeeds.
  const removed = toggleMention(mentions, "wxid_3");
  assert.equal(removed.limitReached, false);
  assert.equal(removed.next.length, 9);

  // Switching to only_me omits mentions from the built MomentPostRequest even if mentions existed in state.
  const draft = {
    ...createComposerDraft({ kind: "text", text: "Private note", mentions: ["wxid_1", "wxid_2"] }),
    visibilityKind: "only_me",
  };
  const built = buildMomentPostRequest(draft);
  assert.equal(built.ok, true);
  assert.deepEqual(built.request, {
    content: { kind: "text", text: "Private note" },
    visibility: { kind: "only_me" },
  });

  // visible_to / hidden_from require at least one user or contact label.
  const emptyAudience = validateComposerDraft({
    ...createComposerDraft({ kind: "text", text: "Scoped post" }),
    visibilityKind: "visible_to",
  });
  assert.equal(emptyAudience.ok, false);
});

test("advanced JSON payload parser validates extra MomentContent kinds and rejects invalid payloads", () => {
  const liteApp = parseAdvancedMomentPayload(
    JSON.stringify({
      content: { kind: "lite_app", title: "City Guide", liteAppId: "wxalite123", url: "https://example.org/guide" },
    }),
  );
  assert.equal(liteApp.ok, true);
  assert.equal(liteApp.request.content.kind, "lite_app");

  const channelsVideo = parseAdvancedMomentPayload(
    JSON.stringify({
      content: { kind: "channels_video", objectId: "obj_1", objectNonceId: "nonce_1", nickname: "Studio" },
      mentions: ["wxid_mei"],
    }),
  );
  assert.equal(channelsVideo.ok, true);

  const channelsLive = parseAdvancedMomentPayload(
    JSON.stringify({
      content: { kind: "channels_live", liveId: "live_1", username: "studio@finder", objectId: "obj_2", nonceId: "nonce_2" },
    }),
  );
  assert.equal(channelsLive.ok, true);

  const note = parseAdvancedMomentPayload(
    JSON.stringify({
      content: { kind: "note", title: "Trip plan", favoriteId: 42, items: [{ dataType: 1, fields: { datadesc: "Hello" } }] },
    }),
  );
  assert.equal(note.ok, true);

  const photoArticle = parseAdvancedMomentPayload(
    JSON.stringify({
      content: {
        kind: "article",
        title: "Autumn gallery",
        url: "https://mp.weixin.qq.com/s/gallery",
        cover: { url: "https://example.org/a.jpg" },
        photoSet: { count: 4, cover: { url: "https://example.org/b.jpg" } },
      },
    }),
  );
  assert.equal(photoArticle.ok, true);

  // Rejects invalid JSON, unknown top-level keys (like location), only_me + mentions, and both cover.source + cover.url.
  assert.equal(parseAdvancedMomentPayload("{bad json").ok, false);
  assert.equal(parseAdvancedMomentPayload(JSON.stringify({ content: { kind: "text", text: "hi" }, location: { name: "SF" } })).ok, false);
  assert.equal(
    parseAdvancedMomentPayload(JSON.stringify({ content: { kind: "text", text: "hi" }, visibility: { kind: "only_me" }, mentions: ["wxid_mei"] })).ok,
    false,
  );
  assert.equal(
    parseAdvancedMomentPayload(
      JSON.stringify({
        content: { kind: "link", title: "Bad cover", url: "https://example.org", cover: { source: "s1", url: "https://example.org/c.jpg" } },
      }),
    ).ok,
    false,
  );
});

test("Share-to-Moments prefill extracts links and Official Account articles from messages and favorites safely", () => {
  const webLinkMsg = {
    type: WECHAT_MESSAGE_TYPE.APP,
    appMessageType: WECHAT_APP_SUBTYPE.LINK,
    recall: null,
    link: { title: "Trail conditions", description: "Updated today", url: "https://example.org/trails", sourceName: "Trail Site" },
  };
  assert.equal(canShareMessageToMoments(webLinkMsg), true);
  assert.deepEqual(prefillFromMessage(webLinkMsg), {
    kind: "link",
    title: "Trail conditions",
    url: "https://example.org/trails",
    fromShare: true,
  });

  const articleMsg = {
    type: WECHAT_MESSAGE_TYPE.APP,
    appMessageType: WECHAT_APP_SUBTYPE.LINK,
    recall: null,
    link: { title: "Five quiet trails", description: null, url: "https://mp.weixin.qq.com/s/autumn-trails", sourceName: "Harbour Hiking Club" },
  };
  assert.deepEqual(prefillFromMessage(articleMsg), {
    kind: "article",
    title: "Five quiet trails",
    url: "https://mp.weixin.qq.com/s/autumn-trails",
    accountName: "Harbour Hiking Club",
    fromShare: true,
  });

  // Recalled, Channels, music, plain text, or javascript: links are excluded.
  assert.equal(canShareMessageToMoments({ ...webLinkMsg, recall: { replacementText: "Recalled" } }), false);
  assert.equal(canShareMessageToMoments({ ...webLinkMsg, appMessageType: WECHAT_APP_SUBTYPE.CHANNELS_VIDEO }), false);
  assert.equal(canShareMessageToMoments({ ...webLinkMsg, link: { ...webLinkMsg.link, music: { subtype: 3, singer: "A", album: "B" } } }), false);
  assert.equal(canShareMessageToMoments({ ...webLinkMsg, type: WECHAT_MESSAGE_TYPE.TEXT }), false);
  assert.equal(canShareMessageToMoments({ ...webLinkMsg, link: { ...webLinkMsg.link, url: "javascript:alert(1)" } }), false);

  // Favorites prefill: web link vs OA article vs non-link/pending.
  const favLink = {
    type: "link",
    status: "complete",
    title: "Fallback title",
    link: { title: "Saved guide", url: "https://example.org/saved", description: null },
  };
  assert.equal(canShareFavoriteToMoments(favLink), true);
  assert.deepEqual(prefillFromFavorite(favLink), {
    kind: "link",
    title: "Saved guide",
    url: "https://example.org/saved",
    fromShare: true,
  });

  const favArticle = {
    type: "link",
    status: "complete",
    title: "Autumn essay",
    link: { title: null, url: "https://mp.weixin.qq.com/s/essay-1", description: null },
  };
  assert.deepEqual(prefillFromFavorite(favArticle), {
    kind: "article",
    title: "Autumn essay",
    url: "https://mp.weixin.qq.com/s/essay-1",
    fromShare: true,
  });

  assert.equal(canShareFavoriteToMoments({ ...favLink, status: "pending" }), false);
  assert.equal(canShareFavoriteToMoments({ ...favLink, type: "note" }), false);
  assert.equal(isComposerDraftDirty(createComposerDraft()), false);
  assert.equal(isComposerDraftDirty(createComposerDraft({ kind: "text", text: "Draft" })), true);
  assert.equal(sanitizeUploadFilename("dir/file\nname.jpg", "fallback.jpg"), "dir_file_name.jpg");
});

test("MomentPostController uploads only on submit, persists receipt, wakes on SSE, and clears on success", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  const uploaded = [];
  const posted = [];
  const published = [];
  let opCalls = 0;

  const client = {
    async upload(account, _bytes, name, contentType) {
      uploaded.push({ account, name, contentType });
      return { id: `src-${uploaded.length}` };
    },
    async releaseUpload() {},
    async postMoment(account, request, idempotencyKey) {
      posted.push({ account, request, idempotencyKey });
      return {
        id: "job-1",
        accountId: account,
        kind: "moment_post",
        state: "running",
        result: { phase: "uploading", uploaded: 0, media: 2, remoteOutcome: "not_attempted" },
        createdAt: "2026-12-09T00:00:00Z",
        updatedAt: "2026-12-09T00:00:00Z",
      };
    },
    async operation(account, id) {
      opCalls += 1;
      assert.equal(id, "job-1");
      return {
        id,
        accountId: account,
        kind: "moment_post",
        state: "succeeded",
        result: { phase: "done", momentId: "9001", uploaded: 2, media: 2, remoteOutcome: "accepted" },
      };
    },
  };

  const controller = new MomentPostController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    onPublished: (info) => published.push(info),
    pollIntervalMs: 60_000,
  });
  t.after(() => controller.close());

  const pending = controller.submit({
    kind: "with_uploads",
    contentKind: "images",
    files: [
      { file: new Blob(["a"]), name: "a.jpg", contentType: "image/jpeg", fallbackName: "photo-1.jpg" },
      { file: new Blob(["b"]), name: "b.jpg", contentType: "image/jpeg", fallbackName: "photo-2.jpg" },
    ],
    buildRequest: (sources) => ({ content: { kind: "images", text: "Two shots", sources: [...sources] } }),
  });

  await new Promise((resolve) => setTimeout(resolve, 0));

  assert.equal(uploaded.length, 2);
  assert.equal(posted.length, 1);
  assert.deepEqual(posted[0].request, { content: { kind: "images", text: "Two shots", sources: ["src-1", "src-2"] } });

  const stored = storage.readState("acct-1", MOMENT_POST_RECEIPT_ID, "receipts");
  assert.equal(stored.key, posted[0].idempotencyKey);
  assert.equal(stored.operationId, "job-1");

  // SSE operation.updated wakes polling immediately.
  bus.emit({ kind: "operation.updated", data: { id: "job-1" } }, "acct-1");
  const outcome = await pending;
  assert.deepEqual(outcome, { ok: true, keepDraft: false, momentId: "9001", profileError: undefined });
  assert.equal(opCalls, 1);
  assert.equal(published.length, 1);
  assert.equal(published[0].momentId, "9001");
  assert.equal(storage.readState("acct-1", MOMENT_POST_RECEIPT_ID, "receipts"), null);
});

test("needs_review persists across reload, blocks duplicate posts, and Check status polls operation() only", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  let postCalls = 0;
  let opCalls = 0;
  let nextState = "needs_review";
  let publishedCount = 0;

  const client = {
    async upload() {
      throw new Error("unexpected upload");
    },
    async releaseUpload() {},
    async postMoment(account) {
      postCalls += 1;
      return {
        id: "job-review",
        accountId: account,
        kind: "moment_post",
        state: "needs_review",
        result: { phase: "needs_review", uploaded: 0, media: 0, remoteOutcome: "unknown", code: "moment_post_uncertain" },
      };
    },
    async operation(account, id) {
      opCalls += 1;
      return {
        id,
        accountId: account,
        kind: "moment_post",
        state: nextState,
        result: {
          phase: nextState === "succeeded" ? "done" : "needs_review",
          momentId: nextState === "succeeded" ? "9002" : undefined,
          uploaded: 0,
          media: 0,
          remoteOutcome: nextState === "succeeded" ? "accepted" : "unknown",
        },
      };
    },
  };

  const first = new MomentPostController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    onPublished: () => {
      publishedCount += 1;
    },
  });

  const outcome = await first.submit({ kind: "direct", request: { content: { kind: "text", text: "Did this post?" } } });
  assert.deepEqual(outcome, { ok: false, keepDraft: false });
  assert.equal(first.snapshot().receipt?.state, "needs_review");
  first.close();

  // Reloading restores the needs_review banner and NEVER auto-resends.
  const reloaded = new MomentPostController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    onPublished: () => {
      publishedCount += 1;
    },
  });
  t.after(() => reloaded.close());
  assert.equal(postCalls, 1);
  assert.equal(reloaded.snapshot().receipt?.state, "needs_review");
  assert.equal(reloaded.hasBlockingRecovery(), true);

  // Starting a second post while needs_review is open is blocked.
  const blocked = await reloaded.submit({ kind: "direct", request: { content: { kind: "text", text: "Duplicate" } } });
  assert.deepEqual(blocked, { ok: false, keepDraft: false });
  assert.equal(postCalls, 1);

  // Explicit Check status polls operation() ONLY (never re-calling postMoment).
  nextState = "succeeded";
  const checked = await reloaded.checkStatus();
  assert.equal(checked.ok, true);
  assert.equal(postCalls, 1);
  assert.equal(opCalls, 1);
  assert.equal(publishedCount, 1);
  assert.equal(reloaded.snapshot().receipt, null);
});

test("definite 4xx admission failure releases staged uploads and preserves draft; lost reply reuses key only on explicit check", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  const released = [];

  const rejectClient = {
    async upload() {
      return { id: "temp-src-1" };
    },
    async releaseUpload(_account, sourceId) {
      released.push(sourceId);
    },
    async postMoment() {
      throw new NativeApiError(400, "moment_post_video_duration", false);
    },
    async operation() {
      throw new Error("unexpected poll");
    },
  };

  const controller = new MomentPostController({
    client: rejectClient,
    storage,
    onEvent: bus.onEvent,
    account: "acct-1",
    onPublished: () => {},
  });
  t.after(() => controller.close());

  const rejected = await controller.submit({
    kind: "with_uploads",
    contentKind: "video",
    files: [{ file: new Blob(["v"]), name: "clip.mp4", contentType: "video/mp4", fallbackName: "clip.mp4" }],
    buildRequest: ([source]) => ({ content: { kind: "video", source } }),
  });
  assert.deepEqual(rejected, { ok: false, keepDraft: true });
  assert.deepEqual(released, ["temp-src-1"]);
  assert.equal(controller.snapshot().error, "Videos must be longer than 1 second and 30 seconds or shorter.");
  assert.equal(controller.snapshot().receipt, null);

  // Network loss on admission keeps receipt as uncertain without auto-resend, and Check status reuses exact key.
  const keysSeen = [];
  let failOnce = true;
  const flakyClient = {
    async upload() {
      throw new Error("unused");
    },
    async releaseUpload() {},
    async postMoment(account, _request, key) {
      keysSeen.push(key);
      if (failOnce) {
        failOnce = false;
        throw new TypeError("Failed to fetch");
      }
      return {
        id: "job-reclaimed",
        accountId: account,
        kind: "moment_post",
        state: "succeeded",
        result: { phase: "done", momentId: "9003", uploaded: 0, media: 0, remoteOutcome: "accepted" },
      };
    },
    async operation() {
      throw new Error("unexpected poll");
    },
  };

  const first = new MomentPostController({
    client: flakyClient,
    storage,
    onEvent: bus.onEvent,
    account: "acct-2",
    onPublished: () => {},
  });
  const lost = await first.submit({ kind: "direct", request: { content: { kind: "text", text: "Lost reply" } } });
  assert.deepEqual(lost, { ok: false, keepDraft: false });
  assert.equal(first.snapshot().receipt?.state, "uncertain");
  first.close();

  const reloaded = new MomentPostController({
    client: flakyClient,
    storage,
    onEvent: bus.onEvent,
    account: "acct-2",
    onPublished: () => {},
  });
  t.after(() => reloaded.close());
  assert.equal(keysSeen.length, 1);

  const recovered = await reloaded.checkStatus();
  assert.equal(recovered.ok, true);
  assert.equal(keysSeen.length, 2);
  assert.equal(keysSeen[1], keysSeen[0]);
});

test("typed delete and post error codes map cleanly without branching on error message text", () => {
  const uncertainDelete = new NativeApiError(502, "moment_delete_uncertain", true);
  assert.match(momentErrorMessage(uncertainDelete), /deleted/i);

  const notOwn = new NativeApiError(403, "moment_not_own", false);
  assert.match(momentErrorMessage(notOwn), /only delete your own/i);

  const notFound = new NativeApiError(404, "moment_not_found", false);
  assert.equal(isMomentNotFoundError(notFound), true);

  assert.equal(momentCodeMessage("moment_post_video_duration"), "Videos must be longer than 1 second and 30 seconds or shorter.");
  assert.match(momentCodeMessage("invalid_moment_cover_url") ?? "", /cover image/i);
  assert.match(momentCodeMessage("moment_upload_rejected") ?? "", /rejected/i);
});

test("composer enforces 64 MiB photo/cover limit, live validation errors, and required photoSet.cover", () => {
  const oversizedPhoto = {
    id: "big",
    file: new Blob(["x"]),
    previewUrl: "blob:big",
    name: "big.jpg",
    size: MAX_MOMENT_PHOTO_BYTES + 1,
  };
  const added = addComposerPhotos([], [oversizedPhoto]);
  assert.equal(added.next.length, 0);
  assert.equal(added.oversized, 1);

  const badLink = createComposerDraft({ kind: "link", title: "Title", url: "example.com" });
  assert.match(liveComposerValidationError(badLink), /http/i);

  const badCover = createComposerDraft({ kind: "article", title: "Title", url: "https://mp.weixin.qq.com/s/1", coverUrl: "javascript:alert(1)" });
  assert.match(liveComposerValidationError(badCover), /cover/i);

  const missingPhotoSetCover = parseAdvancedMomentPayload(
    JSON.stringify({
      content: { kind: "article", title: "Photos", url: "https://mp.weixin.qq.com/s/1", photoSet: { count: 3 } },
    }),
  );
  assert.equal(missingPhotoSetCover.ok, false);
});

test("MomentPostController keeps needs_review on expired/410 receipts and survives StrictMode stop/start", async (t) => {
  const storage = memoryStorage();
  const bus = eventBus();
  let mode = "expired_state";

  const client = {
    async upload() {
      throw new Error("unused");
    },
    async releaseUpload() {},
    async postMoment(account) {
      if (mode === "expired_state") {
        return {
          id: "job-expired",
          accountId: account,
          kind: "moment_post",
          state: "expired",
          result: { phase: "needs_review", uploaded: 0, media: 0, remoteOutcome: "unknown", reviewExpired: true },
        };
      }
      return {
        id: "job-ok",
        accountId: account,
        kind: "moment_post",
        state: "succeeded",
        result: { phase: "done", momentId: "9010", uploaded: 0, media: 0, remoteOutcome: "accepted" },
      };
    },
    async operation() {
      throw new NativeApiError(410, "operation_expired", false);
    },
  };

  const controller = new MomentPostController({
    client,
    storage,
    onEvent: bus.onEvent,
    account: "acct-strict",
    autoStart: false,
    onPublished: () => {},
  });
  t.after(() => controller.close());

  // Simulate React StrictMode mount -> stop -> remount start before submitting.
  controller.start();
  controller.stop();
  controller.start();

  const expiredOutcome = await controller.submit({ kind: "direct", request: { content: { kind: "text", text: "Maybe published" } } });
  assert.deepEqual(expiredOutcome, { ok: false, keepDraft: false });
  assert.equal(controller.snapshot().receipt?.state, "needs_review");
  assert.match(controller.snapshot().receipt?.error ?? "", /no longer available/i);

  // Checking status on a retired operation (HTTP 410 operation_expired) preserves needs_review with expired guidance.
  const checked = await controller.checkStatus();
  assert.deepEqual(checked, { ok: false, keepDraft: false });
  assert.equal(controller.snapshot().receipt?.state, "needs_review");
  assert.match(controller.snapshot().receipt?.error ?? "", /no longer available/i);

  controller.dismiss();
  mode = "succeed";
  const okOutcome = await controller.submit({ kind: "direct", request: { content: { kind: "text", text: "After StrictMode remount" } } });
  assert.equal(okOutcome.ok, true);
});
