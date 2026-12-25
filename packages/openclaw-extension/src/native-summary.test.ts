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

test("Official Account multi-article pushes and template cards format cleanly with digests and URLs", () => {
  const push = {
    kind: "official_account_articles" as const,
    accountName: "Harbour Hiking Club",
    accountId: "gh_sim_harbour",
    items: [
      {
        index: 0,
        title: "Five quiet trails",
        digest: "Routes and travel times",
        url: "https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=1&sn=s1",
        articleReadable: true,
      },
      {
        index: 1,
        title: "Packing for ridge fog",
        digest: "Layers and headlamps",
        url: "https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=2&sn=s2",
        articleReadable: true,
      },
    ],
  };
  assert.equal(isKnownNativeSummary(push), true);
  assert.equal(summaryQuoteLabel(push), "Official Account articles");
  assert.equal(
    formatNativeSummary(push),
    [
      "[Official Account · Harbour Hiking Club]",
      "1. Five quiet trails",
      "Routes and travel times",
      "https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=1&sn=s1",
      "2. Packing for ridge fog",
      "Layers and headlamps",
      "https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=2&sn=s2",
    ].join("\n"),
  );

  const card = {
    kind: "template_notification" as const,
    accountName: "Harbour Transit",
    title: "Ferry timetable update",
    subtitle: "Weekend crossing",
    fields: [{ label: "Route", value: "Central to North Pier" }],
    url: "https://example.com/ferries/1",
  };
  assert.equal(isKnownNativeSummary(card), true);
  assert.equal(summaryQuoteLabel(card), "notification");
  assert.equal(
    formatNativeSummary(card),
    ["[Notification · Harbour Transit]", "Ferry timetable update", "Weekend crossing", "Route: Central to North Pier", "https://example.com/ferries/1"].join(
      "\n",
    ),
  );
});
