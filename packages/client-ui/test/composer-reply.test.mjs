import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { isDefiniteAdmissionRefusal, isMediaQuoteRefusalCode, MEDIA_QUOTE_REFUSAL_CODES } from "../src/admission-errors.ts";
import {
  buildMediaQuote,
  canQuoteMediaCapability,
  canQuoteTextCapability,
  clearCachedReplyQuote,
  isQuotableMediaAttachmentKind,
  planComposerReply,
  removeReplyDraftIfMatches,
  shouldResetStickerSendKey,
  shouldRestoreUnsentMediaReply,
  stickerAttemptQuoteMismatch,
} from "../src/composer-reply.ts";
import { HubSession, readableError } from "../src/session.ts";

const capsBoth = { quotedTextSend: true, quotedMediaSend: true };
const capsOld = { quotedTextSend: true, quotedMediaSend: false };

test("composer reply capabilities detect text and media quote support independently", () => {
  assert.equal(canQuoteTextCapability({ quotedTextSend: true }), true);
  assert.equal(canQuoteTextCapability({}), false);
  assert.equal(canQuoteMediaCapability({ quotedMediaSend: true }), true);
  assert.equal(canQuoteMediaCapability({ quotedTextSend: true }), false);
});

test("composer reply routes photo, video, voice, and sticker replies without text when hub supports quotedMediaSend", () => {
  assert.equal(isQuotableMediaAttachmentKind("image"), true);
  assert.equal(isQuotableMediaAttachmentKind("video"), true);
  assert.equal(isQuotableMediaAttachmentKind("voice"), true);
  assert.equal(isQuotableMediaAttachmentKind("file"), false);
  // Single photo, video, or voice attachment carries the reply cleanly with no blocking warning.
  for (const kind of ["image", "video", "voice"]) {
    assert.deepEqual(
      planComposerReply({
        hasReply: true,
        hasText: false,
        files: [{ kind }],
        hasSticker: false,
        hasContactCard: false,
        ...capsBoth,
      }),
      { carrier: "media", blocked: false, helpText: null, stickerMismatch: null },
    );
  }

  // Multiple photos/videos carry the reply on the first item with a calm note.
  const multi = planComposerReply({
    hasReply: true,
    hasText: false,
    files: [{ kind: "image" }, { kind: "video" }],
    hasSticker: false,
    hasContactCard: false,
    ...capsBoth,
  });
  assert.equal(multi.carrier, "media");
  assert.equal(multi.blocked, false);
  assert.match(multi.helpText, /first item/i);

  // Staged sticker carries the reply without text.
  assert.deepEqual(
    planComposerReply({
      hasReply: true,
      hasText: false,
      files: [],
      hasSticker: true,
      hasContactCard: false,
      ...capsBoth,
    }),
    { carrier: "sticker", blocked: false, helpText: null, stickerMismatch: null },
  );

  // With text, text keeps carrying the quote and attachments/stickers go separately.
  assert.deepEqual(
    planComposerReply({
      hasReply: true,
      hasText: true,
      files: [{ kind: "image" }, { kind: "file" }],
      hasSticker: true,
      hasContactCard: false,
      ...capsBoth,
    }),
    { carrier: "text", blocked: false, helpText: null, stickerMismatch: null },
  );
});

test("composer reply blocks files, contact cards, and older hubs without text and shows matching help", () => {
  for (const files of [[{ kind: "file" }], [{ kind: "image" }, { kind: "file" }]]) {
    const plan = planComposerReply({
      hasReply: true,
      hasText: false,
      files,
      hasSticker: false,
      hasContactCard: false,
      ...capsBoth,
    });
    assert.equal(plan.carrier, "none");
    assert.equal(plan.blocked, true);
    assert.match(plan.helpText, /Files/i);
  }

  const card = planComposerReply({
    hasReply: true,
    hasText: false,
    files: [],
    hasSticker: false,
    hasContactCard: true,
    ...capsBoth,
  });
  assert.equal(card.carrier, "none");
  assert.equal(card.blocked, true);
  assert.match(card.helpText, /Contact cards/i);

  // Older hubs without quotedMediaSend preserve previous behavior for photos and stickers.
  const oldPhoto = planComposerReply({
    hasReply: true,
    hasText: false,
    files: [{ kind: "image" }],
    hasSticker: false,
    hasContactCard: false,
    ...capsOld,
  });
  assert.equal(oldPhoto.carrier, "none");
  assert.equal(oldPhoto.blocked, true);
  assert.match(oldPhoto.helpText, /Write text/i);

  const oldSticker = planComposerReply({
    hasReply: true,
    hasText: false,
    files: [],
    hasSticker: true,
    hasContactCard: false,
    ...capsOld,
  });
  assert.equal(oldSticker.carrier, "none");
  assert.equal(oldSticker.blocked, true);
  assert.match(oldSticker.helpText, /Stickers/i);

  // No reply leaves everything unblocked.
  assert.deepEqual(
    planComposerReply({
      hasReply: false,
      hasText: false,
      files: [{ kind: "file" }],
      hasSticker: false,
      hasContactCard: false,
      ...capsOld,
    }),
    { carrier: "none", blocked: false, helpText: null, stickerMismatch: null },
  );
});

test("buildMediaQuote and clearCachedReplyQuote preserve target attribution and clean persisted drafts", () => {
  const message = {
    id: "msg-42",
    accountId: "acc",
    threadId: "sim_mei",
    serverId: "9000000000000000042",
    senderId: "sim_mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    body: "Dinner at seven",
    createdAt: "1700000100",
  };
  const built = buildMediaQuote({ message }, (id) => (id === "sim_mei" ? "Mei Chen" : id));
  assert.deepEqual(built.quote, { messageId: "msg-42", serverId: "9000000000000000042" });
  assert.equal(built.preview.senderName, "Mei Chen");
  assert.equal(built.preview.text, "Dinner at seven");
  const builtPartial = buildMediaQuote({ message, partial: { text: "seven", truncatedBefore: true, truncatedAfter: false } }, (id) =>
    id === "sim_mei" ? "Mei Chen" : id,
  );
  assert.deepEqual(builtPartial.quote, {
    messageId: "msg-42",
    serverId: "9000000000000000042",
    partial: { text: "seven" },
  });
  assert.equal(builtPartial.preview.text, "…seven");
  assert.equal(
    buildMediaQuote({ message: { ...message, serverId: null } }, () => "Mei"),
    undefined,
  );

  const saved = new Map([["acc:sim_mei", { text: "", quote: built.quote }]]);
  const cache = {
    readState: (account, thread) => saved.get(`${account}:${thread}`) ?? null,
    writeState: (account, thread, value) => {
      if (value === null) saved.delete(`${account}:${thread}`);
      else saved.set(`${account}:${thread}`, value);
    },
  };
  clearCachedReplyQuote(cache, "acc", "sim_mei", "other-msg");
  assert.ok(saved.has("acc:sim_mei"), "different quote target is left intact");
  clearCachedReplyQuote(cache, "acc", "sim_mei", "msg-42");
  assert.equal(saved.has("acc:sim_mei"), false, "empty draft removes persisted entry");

  saved.set("acc:sim_mei", { text: "Keep this draft", quote: built.quote });
  clearCachedReplyQuote(cache, "acc", "sim_mei", "msg-42");
  assert.deepEqual(saved.get("acc:sim_mei"), { text: "Keep this draft" });
});

test("sticker retry blocks when composer reply disagrees with bound attempt and resets key only on definite 4xx", () => {
  const quoteA = { messageId: "msg-a", serverId: "1001" };
  const quoteB = { messageId: "msg-b", serverId: "1002" };
  const boundToA = { attemptedQuote: quoteA, attemptedQuoteLabel: "Mei Chen" };
  const boundUnquoted = { attemptedQuote: null };

  // Matching retry target is allowed cleanly.
  assert.equal(stickerAttemptQuoteMismatch({}, quoteA), null);
  assert.equal(stickerAttemptQuoteMismatch(boundToA, quoteA), null);
  assert.equal(stickerAttemptQuoteMismatch(boundUnquoted, undefined), null);
  assert.deepEqual(
    planComposerReply({
      hasReply: true,
      hasText: false,
      files: [],
      hasSticker: true,
      hasContactCard: false,
      replyQuote: quoteA,
      stickerAttempt: boundToA,
      ...capsBoth,
    }),
    { carrier: "sticker", blocked: false, helpText: null, stickerMismatch: null },
  );

  // Switching reply to B after an uncertain attempt bound to A blocks sending and explains why.
  const switched = planComposerReply({
    hasReply: true,
    hasText: false,
    files: [],
    hasSticker: true,
    hasContactCard: false,
    replyQuote: quoteB,
    stickerAttempt: boundToA,
    ...capsBoth,
  });
  assert.equal(switched.blocked, true);
  assert.equal(switched.carrier, "none");
  assert.match(switched.stickerMismatch, /already tried as a reply to Mei Chen/i);

  // Clearing the reply or typing text after a bound quoted attempt also blocks sending.
  const cleared = planComposerReply({
    hasReply: false,
    hasText: false,
    files: [],
    hasSticker: true,
    hasContactCard: false,
    replyQuote: undefined,
    stickerAttempt: boundToA,
    ...capsBoth,
  });
  assert.equal(cleared.blocked, true);
  assert.match(cleared.stickerMismatch, /already tried as a reply to Mei Chen/i);

  const withText = planComposerReply({
    hasReply: true,
    hasText: true,
    files: [],
    hasSticker: true,
    hasContactCard: false,
    replyQuote: quoteA,
    stickerAttempt: boundToA,
    ...capsBoth,
  });
  assert.equal(withText.blocked, true);
  assert.match(withText.stickerMismatch, /already tried as a reply to Mei Chen/i);

  // Starting unquoted (bound to null) and then selecting a reply without text blocks sending.
  const addedReply = planComposerReply({
    hasReply: true,
    hasText: false,
    files: [],
    hasSticker: true,
    hasContactCard: false,
    replyQuote: quoteB,
    stickerAttempt: boundUnquoted,
    ...capsBoth,
  });
  assert.equal(addedReply.blocked, true);
  assert.match(addedReply.stickerMismatch, /already tried without a reply/i);

  // Starting unquoted and typing text with a reply allows text to carry the quote while the sticker retries unquoted.
  const unquotedWithText = planComposerReply({
    hasReply: true,
    hasText: true,
    files: [],
    hasSticker: true,
    hasContactCard: false,
    replyQuote: quoteB,
    stickerAttempt: boundUnquoted,
    ...capsBoth,
  });
  assert.equal(unquotedWithText.blocked, false);
  assert.equal(unquotedWithText.carrier, "text");
  assert.equal(unquotedWithText.stickerMismatch, null);

  // Shared definite admission refusal helper and sticker key reset rules.
  assert.equal(isDefiniteAdmissionRefusal(new NativeApiError(409, "message_recalled", false)), true);
  assert.equal(isDefiniteAdmissionRefusal(new NativeApiError(408, "request_timeout", false)), false);
  assert.equal(isDefiniteAdmissionRefusal(new NativeApiError(429, "rate_limited", false)), false);
  assert.equal(isDefiniteAdmissionRefusal(new NativeApiError(409, "idempotency_conflict", false)), false);
  assert.equal(isDefiniteAdmissionRefusal(new NativeApiError(409, "idempotency_key_expired", false)), false);
  assert.equal(isDefiniteAdmissionRefusal(new NativeApiError(409, "operation_in_progress", false)), false);
  assert.equal(isDefiniteAdmissionRefusal(new NativeApiError(400, "bad_request", true)), false);
  assert.equal(isDefiniteAdmissionRefusal(new NativeApiError(500, "internal_error", false)), false);
  assert.equal(shouldResetStickerSendKey(new NativeApiError(409, "message_recalled", false), false), true);
  assert.equal(shouldResetStickerSendKey(new NativeApiError(409, "idempotency_conflict", false), false), false);
  assert.equal(shouldResetStickerSendKey(new NativeApiError(409, "message_recalled", false), true), false);
  assert.equal(shouldResetStickerSendKey(new NativeApiError(500, "internal_error", true), false), false);
  assert.equal(readableError(new NativeApiError(409, "message_recalled", false)), "That message was recalled.");

  // Media quote refusal codes include only quote-target errors from `quote_target` and `resolve_media_quote`.
  assert.deepEqual([...MEDIA_QUOTE_REFUSAL_CODES].sort(), [
    "invalid_quote_partial_text",
    "invalid_quote_reference",
    "message_recalled",
    "quote_content_unavailable",
    "quote_partial_text_ambiguous",
    "quote_partial_text_not_found",
    "quote_partial_text_unsupported",
    "quote_target_ambiguous",
    "quote_target_mismatch",
    "quote_target_unavailable",
    "unsupported_quote_type",
  ]);
  for (const code of MEDIA_QUOTE_REFUSAL_CODES) assert.equal(isMediaQuoteRefusalCode(code), true, code);
  for (const excluded of ["unsupported_quote_send_kind", "quote_sender_unavailable", "invalid_quote_request", "invalid_image", undefined]) {
    assert.equal(isMediaQuoteRefusalCode(excluded), false, String(excluded));
  }
});

test("shouldRestoreUnsentMediaReply and removeReplyDraftIfMatches guard reply restoration", () => {
  const base = {
    hadReply: true,
    quoteSubmitted: false,
    quoteRefused: false,
    mounted: true,
    sameTarget: true,
    sameSession: true,
    hasPendingQuote: false,
    hasCurrentReply: false,
  };
  assert.equal(shouldRestoreUnsentMediaReply(base), true);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, hadReply: false }), false);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, quoteSubmitted: true }), false);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, quoteRefused: true }), false);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, mounted: false }), false);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, sameTarget: false }), false);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, sameSession: false }), false);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, hasPendingQuote: true }), false);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, hasCurrentReply: true }), false);
  assert.equal(shouldRestoreUnsentMediaReply({ ...base, hasComposerDraft: true }), false);

  const msgA = { message: { id: "msg-a" } };
  const replies = { "acc:mei": msgA };
  assert.equal(removeReplyDraftIfMatches(replies, "acc:mei", "msg-b"), replies);
  assert.deepEqual(removeReplyDraftIfMatches(replies, "acc:mei", "msg-a"), {});
});

test("partial-text reply allows text, photo, video, and sticker carriers but blocks voice-only sends", () => {
  const voiceBlocked = planComposerReply({
    hasReply: true,
    hasPartialQuote: true,
    hasText: false,
    files: [{ kind: "voice" }],
    hasSticker: false,
    hasContactCard: false,
    quotedTextSend: true,
    quotedMediaSend: true,
  });
  assert.equal(voiceBlocked.carrier, "none");
  assert.equal(voiceBlocked.blocked, true);
  assert.ok(voiceBlocked.helpText);

  const photoAllowed = planComposerReply({
    hasReply: true,
    hasPartialQuote: true,
    hasText: false,
    files: [{ kind: "image" }],
    hasSticker: false,
    hasContactCard: false,
    quotedTextSend: true,
    quotedMediaSend: true,
  });
  assert.equal(photoAllowed.carrier, "media");
  assert.equal(photoAllowed.blocked, false);
});

test("recalling a quoted original invalidates app quote-reply media without wiping photo/video/voice/sticker replies", async (t) => {
  const original = {
    id: "orig-1",
    accountId: "a",
    threadId: "mei",
    serverId: "9000000000000000050",
    senderId: "mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    body: "Meet at 5",
    createdAt: "10",
  };
  const appQuoteReply = {
    id: "app-quote-1",
    accountId: "a",
    threadId: "mei",
    serverId: "9000000000000000051",
    senderId: "mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.APP,
    appMessageType: WECHAT_APP_SUBTYPE.QUOTE_REPLY,
    body: "Got it",
    quote: { serverId: original.serverId, type: WECHAT_MESSAGE_TYPE.IMAGE },
    createdAt: "11",
  };
  const photoReply = {
    id: "photo-reply-1",
    accountId: "a",
    threadId: "mei",
    serverId: "9000000000000000052",
    senderId: "mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.IMAGE,
    quote: { serverId: original.serverId, type: WECHAT_MESSAGE_TYPE.TEXT, state: "missing" },
    createdAt: "12",
  };
  const voiceReply = {
    id: "voice-reply-1",
    accountId: "a",
    threadId: "mei",
    serverId: "9000000000000000053",
    senderId: "mei",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.VOICE,
    quote: { serverId: original.serverId, type: WECHAT_MESSAGE_TYPE.TEXT, state: "missing" },
    createdAt: "13",
  };
  const page = (items) => ({ items, nextCursor: null, asOfEventCursor: "1", sourceGeneration: "1", coverage: {} });
  const thread = { id: "mei", accountId: "a", peerId: "mei", kind: "direct", displayName: "Mei", unreadCount: 0, readStateVersion: "1", history: {} };
  const hub = new HubSession({
    accounts: async () => ({ items: [{ id: "a", authenticated: true }] }),
    capabilities: async () => ({}),
    threads: async () => page([thread]),
    thread: async () => thread,
    contacts: async () => page([]),
    messages: async () => page([original, appQuoteReply, photoReply, voiceReply]),
    message: async (_account, id) => ({
      ...original,
      id,
      type: WECHAT_MESSAGE_TYPE.RECALLED_SYSTEM,
      recall: { observedAt: "20" },
    }),
    async *watch(_account, _after, signal) {
      await new Promise((done) => {
        if (signal.aborted) done();
        else signal.addEventListener("abort", done, { once: true });
      });
    },
  });
  t.after(() => hub.close());
  await hub.activate("a");
  await hub.select("mei");
  const invalidated = [];
  const stop = hub.onMediaInvalidated((_account, id) => invalidated.push(id));
  t.after(stop);

  await hub.consume({ kind: "message.recalled", data: { messageId: original.id, threadId: "mei" } }, "a");
  assert.ok(invalidated.includes(original.id), "recalled original is invalidated");
  assert.ok(invalidated.includes(appQuoteReply.id), "type-49 quote reply is invalidated");
  assert.equal(invalidated.includes(photoReply.id), false, "photo reply's own media is preserved");
  assert.equal(invalidated.includes(voiceReply.id), false, "voice reply's own media is preserved");
});
