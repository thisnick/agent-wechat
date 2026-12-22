import test from "node:test";
import assert from "node:assert/strict";
import type { NativeMessage } from "@agent-wechat/shared";
import {
  hasMediaReplyPartial,
  isMediaReplyReference,
  lostMediaReplyAttribution,
  quotedContentServerId,
  renderEmbeddedQuote,
  renderMediaReplyAttribution,
  sameEmbeddedQuote,
  withMediaReplyAttribution,
} from "./native-quote.ts";

test("new quote display fields do not invalidate an older queued excerpt", () => {
  const stored = {
    serverId: "42",
    type: 49,
    appMessageType: 5,
    state: "embedded",
    senderId: "sender",
    embeddedText: "[Link] Title\nhttps://example.com/",
    embeddedImage: false,
  };
  const current = { ...stored, embeddedLink: { title: "Title", url: "https://example.com/", description: null, sourceName: null } };
  assert.equal(sameEmbeddedQuote(stored, current), true);
  for (const change of [
    { serverId: "43" },
    { type: 3 },
    { appMessageType: 4 },
    { senderId: "other" },
    { state: "recalled" },
    { embeddedText: "Changed excerpt" },
    { embeddedImage: true },
    { unknownField: true },
  ])
    assert.equal(sameEmbeddedQuote(stored, { ...current, ...change }), false);
  assert.equal(sameEmbeddedQuote(current, { ...current, embeddedLink: { ...current.embeddedLink, title: "Changed title" } }), false);
  assert.equal(sameEmbeddedQuote({ ...stored, embeddedSticker: true }, { ...stored, embeddedSticker: false }), false);
});

test("a quote saved as unsupported stays valid once the daemon can read it", () => {
  // 1.0.0-beta.13 saved quotes of some link cards as unsupported; later daemons
  // read the same source message and return its text and link card.
  const stored = {
    appMessageType: 4,
    direction: "incoming",
    embeddedImage: false,
    embeddedText: null,
    senderId: "sender",
    serverId: "42",
    state: "unsupported",
    type: 49,
  } as any;
  const current = {
    ...stored,
    state: "embedded",
    embeddedText: "[Link] Title\nhttps://example.com/",
    embeddedLink: { title: "Title", url: "https://example.com/", description: null, sourceName: null },
  };
  assert.equal(sameEmbeddedQuote(stored, current), true);
  for (const change of [{ serverId: "43" }, { type: 3 }, { appMessageType: 5 }, { senderId: "other" }, { direction: "outgoing" }])
    assert.equal(sameEmbeddedQuote(stored, { ...current, ...change }), false);
  for (const state of ["recalled", "unavailable"]) assert.equal(sameEmbeddedQuote(stored, { ...current, state }), false);
  assert.equal(sameEmbeddedQuote({ ...stored, state: "embedded", embeddedText: "Saved" }, current), false);
});

test("additive author labels preserve old queued quotes and remain checked for new inputs", () => {
  const stored = { serverId: "42", type: 1, state: "embedded", senderId: "200001@openim", embeddedText: "Original" };
  const current = { ...stored, senderName: "Example Member" };
  assert.equal(sameEmbeddedQuote(stored, current), true);
  assert.equal(sameEmbeddedQuote(current, { ...current, senderName: "Changed" }), false);
  assert.equal(sameEmbeddedQuote(stored, { ...current, senderId: "other@openim" }), false);
  assert.equal(sameEmbeddedQuote(stored, { ...current, embeddedText: "Changed" }), false);
});

test("quote rendering uses a supplied name while retaining the actual author ID", () => {
  const message = {
    body: "Reply",
    quote: { type: 1, state: "embedded", senderId: "200001@openim", senderName: "Example Member", embeddedText: "Original" },
  } as any;
  const rendered = renderEmbeddedQuote(message);
  assert.match(rendered.body, /from Example Member;/);
  assert.equal(rendered.quote.senderId, "200001@openim");
  const malformed = renderEmbeddedQuote({ ...message, quote: { ...message.quote, senderName: "Invalid\nName" } });
  assert.match(malformed.body, /from 200001@openim;/);
});

test("embeddedSummary is additive for queued quotes and renders passive labels", () => {
  const stored = {
    serverId: "42",
    type: 49,
    appMessageType: 2000,
    state: "embedded",
    senderId: "u",
    embeddedText: "[Transfer]\n¥0.01 · Pending",
    embeddedImage: false,
  } as any;
  const embeddedSummary = { kind: "transfer", status: "pending", amountText: "¥0.01", memo: "Lunch", isGroup: false } as const;
  const current = { ...stored, embeddedSummary };
  assert.equal(sameEmbeddedQuote(stored, current), true);
  assert.equal(sameEmbeddedQuote(current, { ...current, embeddedSummary: { ...embeddedSummary, status: "accepted" } }), false);
  const rendered = renderEmbeddedQuote({ body: "Thanks", quote: current } as any);
  assert.match(rendered.body, /\[Quoted transfer from u; embedded in reply\]/);
  assert.match(rendered.body, /WeChat Transfer \(pending\): ¥0\.01 — Lunch; read-only/);
});

function mediaReply(type: number, quote: NativeMessage["quote"]): NativeMessage {
  return { id: "reply", accountId: "a", threadId: "room@chatroom", senderId: "u1", direction: "incoming", type, quote } as NativeMessage;
}

test("only an attribution-only quote on a photo, voice note, video or sticker is a media reply reference", () => {
  const quote = { serverId: "42", type: 1, state: "missing", senderId: "u2", direction: "incoming" };
  for (const type of [3, 34, 43, 47]) {
    assert.equal(isMediaReplyReference(mediaReply(type, quote)), true);
    assert.equal(isMediaReplyReference(mediaReply(type, { serverId: "42", type: 1, state: "recalled" })), true);
  }
  for (const message of [
    mediaReply(1, quote),
    mediaReply(49, quote),
    mediaReply(3, undefined),
    mediaReply(3, { ...quote, state: "embedded" }),
    mediaReply(3, { ...quote, embeddedText: "excerpt" }),
    mediaReply(3, { ...quote, appMessageType: 5 }),
  ])
    assert.equal(isMediaReplyReference(message), false);
  assert.equal(lostMediaReplyAttribution(mediaReply(47, quote), mediaReply(47, undefined)), true);
  assert.equal(lostMediaReplyAttribution(mediaReply(47, quote), mediaReply(3, undefined)), false);
  assert.equal(lostMediaReplyAttribution(mediaReply(47, { serverId: "42", type: 1, state: "recalled" }), mediaReply(47, undefined)), true);
  assert.equal(lostMediaReplyAttribution(mediaReply(47, { ...quote, embeddedText: "hi" }), mediaReply(47, undefined)), false);
});

test("a media reply tells the model whose message it answers, only when that author is permitted", async () => {
  const quote = { serverId: "42", type: 3, state: "missing", senderId: "u2", direction: "incoming" };
  assert.equal(renderMediaReplyAttribution(mediaReply(47, quote), true), "[Reply to image from u2]");
  assert.equal(renderMediaReplyAttribution(mediaReply(3, { ...quote, type: 47, direction: "outgoing" }), true), "[Reply to sticker from this account]");
  assert.equal(renderMediaReplyAttribution(mediaReply(43, quote), false), "[Reply to a message; quoted sender not permitted]");
  assert.equal(renderMediaReplyAttribution(mediaReply(3, { serverId: "42", type: 1, state: "recalled" }), true), "[Reply to a recalled message]");
  assert.equal(renderMediaReplyAttribution(mediaReply(49, quote), true), undefined);

  const authors: unknown[] = [];
  const allowQuotedMessage = async (author: unknown) => {
    authors.push(author);
    return false;
  };
  const prepared = await withMediaReplyAttribution({ message: mediaReply(47, quote), allowQuotedMessage }, { body: "[Sticker]" });
  assert.equal(prepared.body, "[Reply to a message; quoted sender not permitted]\n[Sticker]");
  assert.deepEqual(authors, [{ senderId: "u2", direction: "incoming" }]);
  const recalled = { body: "[Message recalled]", reason: "message_recalled" };
  assert.equal(await withMediaReplyAttribution({ message: mediaReply(47, quote) }, recalled), recalled);
});

test("partial-text quotes render the verified excerpt clearly and preserve custody upgrade safety", async () => {
  const stored = {
    serverId: "42",
    type: 1,
    state: "embedded",
    senderId: "alice",
    senderName: "Alice",
    embeddedText: "Let's meet Tuesday at 3pm or Tuesday at 5pm if late",
    embeddedImage: false,
  };
  const partial = { text: "Tuesday at 5pm", truncatedBefore: true, truncatedAfter: true };
  const current = { ...stored, partial };
  assert.equal(sameEmbeddedQuote(stored, current), true);
  assert.equal(sameEmbeddedQuote(current, { ...current, partial: { ...partial, text: "Tuesday at 3pm" } }), false);

  const quoteMessage = (quote: NonNullable<NativeMessage["quote"]>): NativeMessage => ({
    id: "m-quote",
    accountId: "a",
    threadId: "t",
    serverId: "99",
    senderId: "bob",
    direction: "incoming",
    type: 49,
    appMessageType: 57,
    body: "5pm works!",
    createdAt: null,
    mentions: { state: "unknown", all: null, self: null, userIds: [], source: null },
    version: "v1",
    media: [],
    quote,
  });

  const rendered = renderEmbeddedQuote(quoteMessage(current));
  assert.equal(rendered.body, "5pm works!\n\n[Quoted excerpt from Alice; embedded in reply]\n…Tuesday at 5pm…\n[/Quoted excerpt]");
  assert.equal(rendered.image, false);

  // Recalled or unpermitted partial quotes never disclose the excerpt.
  const unpermitted = renderEmbeddedQuote(quoteMessage(current), false);
  assert.equal(unpermitted.body, "5pm works!\n\n[Quoted message not permitted]");
  const recalled = renderEmbeddedQuote(quoteMessage({ ...current, state: "recalled" }), true);
  assert.equal(recalled.body, "5pm works!\n\n[Quoted message recalled]");

  // Long >16 KiB original text with omitted embeddedText still renders a valid partial excerpt.
  const longPartial = renderEmbeddedQuote(quoteMessage({ ...current, embeddedText: undefined }));
  assert.equal(longPartial.body, "5pm works!\n\n[Quoted excerpt from Alice; embedded in reply]\n…Tuesday at 5pm…\n[/Quoted excerpt]");

  // Compact media replies carrying verified `<partialtext>` stay recognized as media replies for
  // rendering, but are treated as carrying quoted content for custody/recall checks.
  const mediaPartialQuote = { serverId: "42", type: 1, state: "missing", senderId: "alice", direction: "incoming", partial };
  const stickerReply = mediaReply(47, mediaPartialQuote);
  assert.equal(isMediaReplyReference(stickerReply), true);
  assert.equal(hasMediaReplyPartial(stickerReply), true);
  assert.equal(quotedContentServerId(stickerReply), "42");
  assert.equal(lostMediaReplyAttribution(stickerReply, mediaReply(47, undefined)), false);
  assert.equal(renderMediaReplyAttribution(stickerReply, true), "[Reply to excerpt from alice]\n…Tuesday at 5pm…\n[/Quoted excerpt]");
  assert.equal(renderMediaReplyAttribution(stickerReply, false), "[Reply to a message; quoted sender not permitted]");
});
