import test from "node:test";
import assert from "node:assert/strict";
import {
  cardLine,
  historyDates,
  itemDuration,
  itemMediaProblem,
  itemPreviewAsset,
  itemSize,
  itemSummary,
  itemTime,
  senderInitials,
  spansDays,
} from "../src/chat-history.ts";

const asset = (variant, state = "pending", extra = {}) => ({
  id: variant,
  variant,
  state,
  retryable: state === "pending" || state === "failed",
  ...extra,
});

test("card lines name the sender and summarize each kind of item", () => {
  assert.equal(
    cardLine({ id: "0", kind: "text", senderName: "Mei", text: "Lunch at\n noon?" }),
    "Mei: Lunch at noon?",
  );
  assert.equal(cardLine({ id: "1", kind: "image", senderName: "Dan", title: "IMG_1.jpg" }), "Dan: [Image]");
  assert.equal(itemSummary({ id: "2", kind: "file", title: "plan.pdf" }), "[File] plan.pdf");
  assert.equal(
    itemSummary({ id: "3", kind: "chat_history", title: "Chat History of A and B" }),
    "[Chat History] Chat History of A and B",
  );
  assert.equal(itemSummary({ id: "4", kind: "link", text: "Trail map" }), "[Link] Trail map");
  assert.equal(itemSummary({ id: "5", kind: "contact_card" }), "[Contact card]");
  assert.equal(itemSummary({ id: "6", kind: "other" }), "[Message]");
  // No sender saved: the summary alone.
  assert.equal(cardLine({ id: "7", kind: "video" }), "[Video]");
});

test("times show the date only when the history spans days, and fall back to the sender's text", () => {
  const sameDay = [
    { id: "0", kind: "text", sentAt: "2023-11-14T10:00:00+00:00" },
    { id: "1", kind: "text", sentAt: "2023-11-14T11:30:00+00:00" },
  ];
  assert.equal(spansDays(sameDay), false);
  assert.equal(historyDates(sameDay), new Date("2023-11-14T10:00:00Z").toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" }));
  const twoDays = [...sameDay, { id: "2", kind: "text", sentAt: "2023-11-20T09:00:00+00:00" }];
  assert.equal(spansDays(twoDays), true);
  assert.match(historyDates(twoDays), / – /);
  assert.equal(historyDates([{ id: "0", kind: "text" }]), null);
  assert.equal(itemTime({ id: "0", kind: "text", sentAtText: "2023-11-14 10:00" }, false), "2023-11-14 10:00");
  assert.equal(itemTime({ id: "0", kind: "text" }, false), "");
});

test("durations and sizes are shown only when the sender gave them", () => {
  assert.equal(itemDuration({ id: "0", kind: "video", durationSeconds: 75 }), "1:15");
  assert.equal(itemDuration({ id: "0", kind: "video" }), null);
  assert.equal(itemSize({ id: "0", kind: "file", advertisedByteLength: 2048 }), "2.00 KB");
  assert.equal(itemSize({ id: "0", kind: "file", advertisedByteLength: 0 }), null);
  assert.equal(itemSize({ id: "0", kind: "file" }), null);
});

test("the list shows a thumbnail, falls back to an image's original, and never fetches a video for it", () => {
  const thumbnail = asset("thumbnail");
  const original = asset("original");
  assert.equal(itemPreviewAsset([original, thumbnail], "image"), thumbnail);
  assert.equal(itemPreviewAsset([original], "image"), original);
  const failed = asset("thumbnail", "failed", { retryable: false });
  assert.equal(itemPreviewAsset([original, failed], "image"), original);
  // Neither can be had: the thumbnail's state is what the row shows.
  const expired = asset("original", "expired", { retryable: false });
  assert.equal(itemPreviewAsset([expired, failed], "image"), failed);
  assert.equal(itemPreviewAsset([asset("normal"), failed], "video"), failed);
  assert.equal(itemPreviewAsset([asset("normal")], "video"), undefined);
});

test("media states are said plainly, and nothing is claimed before the list loads", () => {
  assert.equal(itemMediaProblem(undefined, false), null);
  assert.equal(itemMediaProblem(undefined, true), "Not available");
  assert.equal(itemMediaProblem(asset("original"), true), null);
  assert.equal(itemMediaProblem(asset("original", "available"), true), null);
  assert.equal(itemMediaProblem(asset("original", "expired"), true), "Expired");
  assert.equal(itemMediaProblem(asset("original", "failed"), true), "Couldn’t download");
  assert.equal(itemMediaProblem(asset("original", "unsupported"), true), "Not supported");
});

test("senders show up to two initials of their saved name", () => {
  assert.equal(senderInitials("Mei Chen"), "MC");
  assert.equal(senderInitials("lin_wei-x"), "LW");
  assert.equal(senderInitials("张三"), "张");
  assert.equal(senderInitials("  "), "?");
  assert.equal(senderInitials(undefined), "?");
});
