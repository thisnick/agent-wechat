import test from "node:test";
import assert from "node:assert/strict";
import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { emojiText, mapRenderedSelectionToSource } from "../src/emoji-text.ts";
import { embeddedQuotePreview } from "../src/quote-preview.ts";
import { validQuoteReference } from "../src/reply.ts";
import {
  buildPartialSelectionFromSource,
  buildQuoteSendReference,
  canPartialQuoteMessage,
  formatPartialQuoteText,
  resolveRestoredPartialSelection,
} from "../src/selection-quote.ts";

test("mapRenderedSelectionToSource maps emoji display offsets back to exact source tokens", () => {
  const source = "Meet Tuesday [Smile] at 5pm";
  const rendered = emojiText(source);
  assert.notEqual(rendered, source);

  // Select across the rendered emoji glyph.
  const start = rendered.indexOf("Tuesday");
  const end = rendered.length;
  const mapped = mapRenderedSelectionToSource(source, start, end);
  assert.deepEqual(mapped, {
    start: source.indexOf("Tuesday"),
    end: source.length,
    text: "Tuesday [Smile] at 5pm",
  });

  // Selecting only the displayed emoji glyph expands to the full `[Smile]` token.
  const glyphStart = rendered.indexOf("Tuesday ") + "Tuesday ".length;
  const glyphEnd = rendered.indexOf(" at 5pm");
  const tokenOnly = mapRenderedSelectionToSource(source, glyphStart, glyphEnd);
  assert.deepEqual(tokenOnly, {
    start: source.indexOf("[Smile]"),
    end: source.indexOf("[Smile]") + "[Smile]".length,
    text: "[Smile]",
  });
});

test("buildPartialSelectionFromSource disambiguates repeated substrings and downgrades full selection", () => {
  const source = "Tuesday at 3pm or Tuesday at 5pm";
  const second = source.lastIndexOf("Tuesday");
  const partial = buildPartialSelectionFromSource(source, second, second + "Tuesday".length);
  assert.deepEqual(partial, {
    text: "Tuesday",
    occurrence: 1,
    truncatedBefore: true,
    truncatedAfter: true,
  });

  // Unique substring omits occurrence.
  const uniqueStart = source.indexOf("5pm");
  assert.deepEqual(buildPartialSelectionFromSource(source, uniqueStart, source.length), {
    text: "5pm",
    truncatedBefore: true,
    truncatedAfter: false,
  });

  // Selecting the entire message downgrades to whole-message quote (`undefined`).
  assert.equal(buildPartialSelectionFromSource(source, 0, source.length), undefined);
  // Leading/trailing newlines are trimmed before checking full-message downgrade.
  assert.equal(buildPartialSelectionFromSource("\nhello\n", 0, 7), undefined);
  assert.equal(buildPartialSelectionFromSource("   ", 0, 3), null);
  // UTF-8 selections over 16 KiB (e.g. 6000 CJK chars = 18000 UTF-8 bytes) and C1 controls are rejected.
  const longCjk = `${"汉".repeat(6000)}end`;
  assert.equal(buildPartialSelectionFromSource(longCjk, 0, 6000), null);
  assert.equal(validQuoteReference({ messageId: "m1", serverId: "1001", partial: { text: "汉".repeat(6000) } }), false);
  assert.equal(validQuoteReference({ messageId: "m1", serverId: "1001", partial: { text: "bad\u0085ctrl" } }), false);
});

test("formatPartialQuoteText, embeddedQuotePreview, and quote validation handle partial excerpts", () => {
  assert.equal(formatPartialQuoteText({ text: "hello", truncatedBefore: true, truncatedAfter: true }), "…hello…");
  assert.equal(formatPartialQuoteText({ text: "hello", truncatedBefore: false, truncatedAfter: true }), "hello…");
  assert.equal(formatPartialQuoteText({ text: "hello", truncatedBefore: true, truncatedAfter: false }), "…hello");

  const textMsg = {
    id: "m1",
    accountId: "a",
    threadId: "t",
    serverId: "1001",
    senderId: "alice",
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    body: "Meet Tuesday at 3pm or Tuesday at 5pm",
    createdAt: "1700000000",
  };
  assert.equal(canPartialQuoteMessage(textMsg), true);
  assert.equal(canPartialQuoteMessage({ ...textMsg, type: WECHAT_MESSAGE_TYPE.IMAGE }), false);

  const restored = resolveRestoredPartialSelection(textMsg, { text: "Tuesday", occurrence: 1 });
  assert.deepEqual(restored, {
    text: "Tuesday",
    occurrence: 1,
    truncatedBefore: true,
    truncatedAfter: true,
  });
  const ref = buildQuoteSendReference({ message: textMsg, partial: restored });
  assert.deepEqual(ref, {
    messageId: "m1",
    serverId: "1001",
    partial: { text: "Tuesday", occurrence: 1 },
  });
  assert.equal(validQuoteReference(ref), true);
  assert.equal(validQuoteReference({ ...ref, partial: { text: "" } }), false);
  assert.equal(validQuoteReference({ ...ref, partial: { text: "ok", occurrence: -1 } }), false);

  // Receive preview prefers verified partial excerpt on both text replies and compact media replies.
  const textReplyPreview = embeddedQuotePreview({
    ...textMsg,
    id: "r1",
    type: WECHAT_MESSAGE_TYPE.APP,
    appMessageType: WECHAT_APP_SUBTYPE.QUOTE_REPLY,
    quote: {
      serverId: "1001",
      type: WECHAT_MESSAGE_TYPE.TEXT,
      state: "embedded",
      senderId: "alice",
      embeddedText: textMsg.body,
      partial: { text: "Tuesday at 5pm", truncatedBefore: true, truncatedAfter: false },
    },
  });
  assert.equal(textReplyPreview.text, "…Tuesday at 5pm");
  assert.equal(textReplyPreview.isPartial, true);

  const mediaReplyPreview = embeddedQuotePreview(
    {
      ...textMsg,
      id: "r2",
      type: WECHAT_MESSAGE_TYPE.STICKER,
      quote: {
        serverId: "1001",
        type: WECHAT_MESSAGE_TYPE.TEXT,
        state: "missing",
        senderId: "alice",
        partial: { text: "Tuesday at 5pm", truncatedBefore: true, truncatedAfter: false },
      },
    },
    textMsg,
  );
  assert.equal(mediaReplyPreview.text, "…Tuesday at 5pm");
  assert.equal(mediaReplyPreview.isPartial, true);
});
