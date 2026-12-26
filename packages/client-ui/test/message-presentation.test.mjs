import test from "node:test";
import assert from "node:assert/strict";
import { messagePresentation, recallText, textMessageLink, textUnavailable } from "../src/message-presentation.ts";
import { formatSummaryPreview } from "../src/message-summary-text.ts";

test("application text shares display as text and only whole safe URLs become links", () => {
  const message = {
    type: 49,
    appMessageType: 1,
    body: "https://example.com/article?a=1&b=2",
  };
  assert.equal(messagePresentation(message), "text");
  assert.equal(textMessageLink(message).href, message.body);
  for (const body of ["Shared text", "https://example.com/ with a comment", "javascript:alert(1)", "https://user:password@example.com/"])
    assert.equal(textMessageLink({ ...message, body }), null);
  for (const body of [null, "", "   "]) assert.equal(messagePresentation({ ...message, body }), "unsupported");
  assert.equal(messagePresentation({ ...message, recall: {} }), "recalled");
  assert.equal(textMessageLink({ ...message, recall: {} }), null);
});

test("a text share whose text could not be read is told apart from an unknown kind", () => {
  const message = { type: 49, appMessageType: 1, body: null };
  assert.equal(textUnavailable(message), true);
  assert.equal(textUnavailable({ ...message, body: "Shared text" }), false);
  assert.equal(textUnavailable({ ...message, appMessageType: 2001 }), false);
});

test("Channels cards, upload notices, and announcements have bounded presentation", () => {
  const channel = {
    type: 49,
    appMessageType: 51,
    body: "[Link] Channels post",
    link: { title: "Channels post", url: "https://example.invalid/channels" },
  };
  assert.equal(messagePresentation(channel), "link");
  for (const appMessageType of [17, 74, 87]) {
    const message = { type: 49, appMessageType, body: "Notice text" };
    assert.equal(messagePresentation(message), "text");
    assert.equal(messagePresentation({ ...message, recall: {} }), "recalled");
    assert.equal(messagePresentation({ ...message, body: null }), "unsupported");
  }
  assert.equal(messagePresentation({ ...channel, recall: {} }), "recalled");
});

test("a file still uploading is a summary card until the file replaces it", () => {
  const notice = {
    type: 49,
    appMessageType: 74,
    body: "[File uploading] report.pdf",
    summary: { kind: "file_upload", filename: "report.pdf", size: 31457280 },
  };
  assert.equal(messagePresentation(notice), "summary");
  assert.equal(formatSummaryPreview(notice.summary), "[File] report.pdf");
  assert.equal(formatSummaryPreview({ kind: "file_upload" }), "[File]");
  assert.equal(messagePresentation({ ...notice, appMessageType: 6, body: null, summary: undefined }), "media");
});

test("static locations use a card without map downloads and recalls suppress coordinates", () => {
  const message = { type: 48, location: { latitude: 12.5, longitude: -45.25 }, body: "[Location]\nExample park\nLatitude: 12.5\nLongitude: -45.25" };
  assert.equal(messagePresentation(message), "location");
  assert.equal(textMessageLink(message), null);
  assert.equal(messagePresentation({ ...message, location: null }), "unsupported");
  assert.equal(messagePresentation({ ...message, body: null }), "unsupported");
  assert.equal(messagePresentation({ ...message, recall: {} }), "recalled");
});

test("plain system notices do not use chat bubbles or clickable message text", () => {
  const notice = { type: 10000, senderId: "transport-peer", direction: "incoming", body: "Location sharing has ended." };
  assert.equal(messagePresentation(notice), "system");
  assert.equal(textMessageLink({ ...notice, body: "https://example.invalid" }), null);
  assert.equal(messagePresentation({ ...notice, recall: {} }), "recalled");
});

test("quoted replies and forwarded history never enter the media download flow", () => {
  assert.equal(messagePresentation({ type: 49, appMessageType: 57, body: "A reply" }), "reply");
  assert.equal(
    messagePresentation({
      type: 49,
      quote: { serverId: "12", type: 1 },
      body: "Older hub reply",
    }),
    "reply",
  );
  assert.equal(
    messagePresentation({
      type: 49,
      appMessageType: 19,
      body: "Forwarded text",
    }),
    "forwarded",
  );
  assert.equal(
    messagePresentation({
      type: 49,
      appMessageType: 40,
      body: "[Chat History] Chat History\n[Chat History unavailable]",
    }),
    "forwarded",
  );
  assert.equal(
    messagePresentation({
      type: 49,
      appMessageType: 40,
      body: null,
    }),
    "unsupported",
  );
  assert.equal(
    messagePresentation({
      type: 49,
      appMessageType: 5,
      link: { title: "Shared page" },
    }),
    "link",
  );
  assert.equal(messagePresentation({ type: 49, appMessageType: 6 }), "media");
  assert.equal(messagePresentation({ type: 49, appMessageType: 8 }), "media");
});

test("supported media keep their renderer, unsupported cards do not request downloads", () => {
  for (const type of [3, 34, 43, 47, 62]) assert.equal(messagePresentation({ type }), "media");
  for (const type of [42, 48, 999]) assert.equal(messagePresentation({ type }), "unsupported");
  for (const appMessageType of [undefined, 33, 74, 2000]) assert.equal(messagePresentation({ type: 49, appMessageType }), "unsupported");
  assert.equal(messagePresentation({ type: 1 }), "text");
  for (const type of [10000, 10002]) assert.equal(messagePresentation({ type }), "system");
});

test("recall markers override every body and content renderer", () => {
  assert.equal(
    messagePresentation({
      type: 49,
      appMessageType: 57,
      body: "Hidden text",
      recall: { observedAt: "now" },
    }),
    "recalled",
  );
  assert.equal(
    messagePresentation({
      type: 42,
      body: "[Shared contact]\nAlice",
      summary: { kind: "contact_card", cardKind: "personal", nickname: "Alice" },
      recall: { observedAt: "now" },
    }),
    "recalled",
  );
});

test("typed message summaries render via summary presentation and never linkify", () => {
  const summaries = [
    { type: 42, body: "[Shared contact]\nhttps://example.com", summary: { kind: "contact_card", cardKind: "personal", nickname: "https://example.com" } },
    { type: 66, body: "[Shared contact]\nChen", summary: { kind: "contact_card", cardKind: "wecom", nickname: "Chen", organization: "Acme" } },
    { type: 50, body: "[Video call]\nDuration 01:02", summary: { kind: "call", media: "video", outcome: "connected", durationSeconds: 62 } },
    {
      type: 49,
      appMessageType: 2000,
      body: "[Transfer]\n¥0.01 · Pending",
      summary: { kind: "transfer", status: "pending", amountText: "¥0.01", isGroup: false },
    },
    {
      type: 49,
      appMessageType: 2001,
      body: "[Red Packet]\nBest wishes",
      summary: { kind: "red_packet", scene: "ordinary", status: "unknown", greeting: "Best wishes" },
    },
    { type: 49, appMessageType: 33, body: "[Mini Program]\nCoffee", summary: { kind: "mini_program", title: "Coffee", isProfileCard: false } },
    { type: 49, appMessageType: 24, body: "[Note]\nChecklist", summary: { kind: "note", title: "Checklist" } },
    { type: 49, appMessageType: 63, body: "[Channels Live]\nHost", summary: { kind: "channels_live", hostName: "Host" } },
  ];
  for (const msg of summaries) {
    assert.equal(messagePresentation(msg), "summary");
    assert.equal(textMessageLink(msg), null);
  }
  assert.equal(messagePresentation({ type: 11000, body: "" }), "unsupported");
  assert.equal(messagePresentation({ type: 49, appMessageType: 2003, body: null }), "unsupported");
});

test("recall wording preserves the server notice independently of the original author", () => {
  for (const direction of ["incoming", "outgoing", null]) {
    const message = {
      direction,
      senderId: direction === "outgoing" ? "self" : "bot",
      body: "Original text must stay hidden",
      recall: { replacementText: 'Nick Bot recalled a message <&> "notice"' },
    };
    assert.equal(recallText(message), 'Nick Bot recalled a message <&> "notice"');
    assert.equal(
      recallText({
        ...message,
        recall: { replacementText: "你撤回了一条消息" },
      }),
      "你撤回了一条消息",
    );
  }
});

test("missing notices never infer a recall initiator from sender or direction", () => {
  for (const direction of ["incoming", "outgoing", null])
    for (const replacementText of [undefined, null, ""])
      assert.equal(
        recallText({
          direction,
          senderId: "self",
          body: "Original text must stay hidden",
          recall: { replacementText },
        }),
        "Message recalled",
      );
});
