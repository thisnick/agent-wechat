import assert from "node:assert/strict";
import test from "node:test";
import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ArticleReader } from "../src/article-reader.ts";
import { messagePresentation, textMessageLink } from "../src/message-presentation.ts";
import { formatSummaryPreview, isKnownSummaryKind } from "../src/message-summary-text.ts";

const settle = () => new Promise((resolve) => setImmediate(resolve));

test("official_account_articles and template_notification summaries use summary presentation", () => {
  const push = {
    type: WECHAT_MESSAGE_TYPE.APP,
    appMessageType: WECHAT_APP_SUBTYPE.LINK,
    body: "[Official Account] Five quiet trails",
    link: { title: "Five quiet trails", url: "http://mp.weixin.qq.com/s/simulator-article" },
    summary: {
      kind: "official_account_articles",
      accountName: "Harbour Hiking Club",
      accountId: "gh_sim_harbour",
      items: [
        {
          index: 0,
          title: "Five quiet trails",
          digest: "Routes and tips",
          url: "http://mp.weixin.qq.com/s/simulator-article",
          articleReadable: true,
        },
        {
          index: 1,
          title: "Packing for ridge fog",
          url: "http://mp.weixin.qq.com/s/simulator-article-2",
          articleReadable: true,
        },
      ],
    },
  };
  assert.equal(isKnownSummaryKind(push.summary), true);
  assert.equal(messagePresentation(push), "summary");
  assert.equal(textMessageLink(push), null);
  assert.equal(formatSummaryPreview(push.summary), "[Harbour Hiking Club] Five quiet trails (+1)");
  // Truncated thread previews preserve the total article count without cloning extra items or URLs.
  assert.equal(
    formatSummaryPreview({
      kind: "official_account_articles",
      accountName: "Harbour Hiking Club",
      totalCount: 3,
      items: [{ index: 0, title: "Five quiet trails", articleReadable: true }],
    }),
    "[Harbour Hiking Club] Five quiet trails (+2)",
  );

  const template = {
    type: WECHAT_MESSAGE_TYPE.APP,
    appMessageType: WECHAT_APP_SUBTYPE.LINK,
    body: "[Notification] Ferry timetable update",
    summary: {
      kind: "template_notification",
      title: "Ferry timetable update",
      subtitle: "Evening departures adjusted",
      accountName: "Harbour Transit",
      fields: [
        { label: "Route", value: "Central to North Pier" },
        { label: "Status", value: "On schedule" },
      ],
      url: "https://transit.simulator.invalid/notices/42",
    },
  };
  assert.equal(isKnownSummaryKind(template.summary), true);
  assert.equal(messagePresentation(template), "summary");
  assert.equal(textMessageLink(template), null);
  assert.equal(formatSummaryPreview(template.summary), "[Harbour Transit] Ferry timetable update");
});

test("ArticleReader passes itemIndex to messageArticle when reading a secondary push item", async () => {
  const calls = [];
  const fake = {
    messageArticle(accountId, messageId, options) {
      return new Promise((resolve, reject) => calls.push({ accountId, messageId, options, resolve, reject }));
    },
  };
  const reader = new ArticleReader(fake);
  reader.open({ kind: "message", accountId: "acct", messageId: "msg-multi", itemIndex: 1 });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].accountId, "acct");
  assert.equal(calls[0].messageId, "msg-multi");
  assert.equal(calls[0].options.item, 1);
  assert.equal(calls[0].options.signal.aborted, false);
  calls[0].resolve({
    url: "http://mp.weixin.qq.com/s/simulator-article-2",
    title: "Packing for ridge fog",
    markdown: "Checklist body",
  });
  await settle();
  assert.equal(reader.snapshot().status, "ready");
  assert.equal(reader.snapshot().article.title, "Packing for ridge fog");
});
