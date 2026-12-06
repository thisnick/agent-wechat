import test from "node:test";
import assert from "node:assert/strict";
import { formatNativeSummary, isKnownNativeSummary, summaryQuoteLabel } from "./native-summary.ts";

test("a Group Note reaches the model as its whole text", () => {
  const summary = {
    kind: "group_note" as const,
    noteId: "1796400000000_4321",
    title: "Weekend lunch",
    format: "name - dish",
    entries: [{ senderId: "wxid_a", text: "Daniel ramen" }, { text: "Mei dumplings" }],
  };
  const body = "Weekend lunch\nname - dish\n\n1. Daniel ramen\n2. Mei dumplings";
  assert.equal(isKnownNativeSummary(summary), true);
  assert.equal(formatNativeSummary(summary, body), `[Group Note]\n${body}`);
  // Without a body, the note reads as official clients lay it out.
  assert.equal(formatNativeSummary(summary), `[Group Note]\n${body}`);
  assert.equal(formatNativeSummary({ ...summary, extra: "Reply by Friday" }), `[Group Note]\n${body}\n\nReply by Friday`);
  assert.equal(summaryQuoteLabel(summary), "Group Note");
});

test("a Channels contact card names its kind and verification", () => {
  const summary = {
    kind: "contact_card" as const,
    cardKind: "channels" as const,
    nickname: "Studio Acoustic",
    username: "v2_example@finder",
    certInfo: "Music creator",
    verified: true,
    avatarAvailable: true,
  };
  assert.equal(
    formatNativeSummary(summary, "[Channels contact card]\nStudio Acoustic"),
    "[Contact card (Channels)] Studio Acoustic (Verified · Music creator · Username: v2_example@finder)",
  );
});
