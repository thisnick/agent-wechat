import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError, WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { ArticleReader, articleProblem, isArticleLink, isArticleUrl } from "../src/article-reader.ts";

const link = (url, extra = {}) => ({
  type: WECHAT_MESSAGE_TYPE.APP,
  appMessageType: WECHAT_APP_SUBTYPE.LINK,
  link: { url, title: "A title" },
  ...extra,
});

test("only a saved link card on the article host offers reading", () => {
  assert.equal(isArticleLink(link("http://mp.weixin.qq.com/s?__biz=synthetic&mid=1&idx=1&sn=abc")), true);
  assert.equal(isArticleLink(link("https://mp.weixin.qq.com/s/synthetic")), true);
  for (const url of [
    "https://example.invalid/s/synthetic",
    "https://mp.weixin.qq.com.example.invalid/s/x",
    "https://example.invalid/?next=mp.weixin.qq.com",
    "https://mp.weixin.qq.com:8443/s/x",
    "https://user@mp.weixin.qq.com/s/x",
    "weixin://mp.weixin.qq.com/s/x",
    "mp.weixin.qq.com/s/x",
    "",
    null,
  ])
    assert.equal(isArticleLink(link(url)), false, String(url));
  const article = "https://mp.weixin.qq.com/s/synthetic";
  // Channels cards carry WeChat's upgrade notice as their address, never an article.
  assert.equal(isArticleLink(link(article, { appMessageType: WECHAT_APP_SUBTYPE.CHANNELS_VIDEO })), false);
  assert.equal(isArticleLink(link(article, { appMessageType: WECHAT_APP_SUBTYPE.CHANNELS_CARD })), false);
  assert.equal(isArticleLink(link(article, { recall: { replacementText: "recalled" } })), false);
  assert.equal(isArticleLink({ type: WECHAT_MESSAGE_TYPE.TEXT, appMessageType: null, link: { url: article } }), false);
  assert.equal(isArticleLink({ type: WECHAT_MESSAGE_TYPE.APP, appMessageType: WECHAT_APP_SUBTYPE.LINK, link: null }), false);
});

test("each answer from the daemon maps to its reason by code", () => {
  assert.equal(articleProblem(new NativeApiError(409, "article_link_required")), "not_article");
  assert.equal(articleProblem(new NativeApiError(502, "article_unavailable")), "unavailable");
  assert.equal(articleProblem(new NativeApiError(502, "article_unavailable", true, "http_status", 404)), "unavailable");
  assert.equal(articleProblem(new NativeApiError(502, "article_upstream_rejected")), "refused");
  assert.equal(articleProblem(new NativeApiError(502, "article_blocked")), "refused");
  assert.equal(articleProblem(new NativeApiError(409, "auth_required")), "signed_out");
  assert.equal(articleProblem(new NativeApiError(503, "session_superseded", true)), "offline");
  assert.equal(articleProblem(new NativeApiError(500, "operation_failed")), "failed");
  assert.equal(articleProblem(new NativeApiError(404, "message_not_found")), "failed");
  // The words of an error never decide: only its code does.
  assert.equal(articleProblem(new Error("article_unavailable")), "failed");
  assert.equal(articleProblem(new TypeError("fetch failed")), "failed");
});

/** A client whose reads are answered by hand, in any order. */
function client() {
  const calls = [];
  return {
    calls,
    /** @type {import("@agent-wechat/shared").NativeWeChatClient["messageArticle"]} */
    messageArticle(accountId, messageId, signal) {
      return new Promise((resolve, reject) => calls.push({ accountId, messageId, signal, resolve, reject }));
    },
  };
}

/** @type {(title: string) => import("@agent-wechat/shared").MessageArticle} */
const article = (title) => ({ url: "https://mp.weixin.qq.com/s/synthetic", title, markdown: `Body of ${title}` });
const settle = () => new Promise((resolve) => setImmediate(resolve));

test("a read goes from loading to the article and tells its listeners", async () => {
  const fake = client();
  const reader = new ArticleReader(fake);
  const seen = [];
  const stop = reader.subscribe(() => seen.push(reader.snapshot().status));
  assert.deepEqual(reader.snapshot(), { status: "closed" });
  reader.open({ accountId: "a", messageId: "m1" });
  assert.deepEqual(reader.snapshot(), { status: "loading", source: { accountId: "a", messageId: "m1" } });
  assert.deepEqual([fake.calls[0].accountId, fake.calls[0].messageId, fake.calls[0].signal.aborted], ["a", "m1", false]);
  fake.calls[0].resolve(article("One"));
  await settle();
  assert.equal(reader.snapshot().status, "ready");
  assert.equal(reader.snapshot().article.title, "One");
  assert.deepEqual(seen, ["loading", "ready"]);
  stop();
  reader.close();
  assert.deepEqual(seen, ["loading", "ready"]);
});

test("a newer read wins over an older one, whichever answers last", async () => {
  const fake = client();
  const reader = new ArticleReader(fake);
  reader.open({ accountId: "a", messageId: "old" });
  reader.open({ accountId: "a", messageId: "new" });
  assert.equal(fake.calls[0].signal.aborted, true);
  assert.equal(fake.calls[1].signal.aborted, false);
  fake.calls[1].resolve(article("New"));
  await settle();
  fake.calls[0].resolve(article("Old"));
  await settle();
  assert.equal(reader.snapshot().article.title, "New");
  assert.equal(reader.snapshot().source.messageId, "new");

  // The older read failing late changes nothing either.
  reader.open({ accountId: "a", messageId: "older" });
  reader.open({ accountId: "a", messageId: "newest" });
  fake.calls[2].reject(new NativeApiError(502, "article_unavailable"));
  await settle();
  assert.deepEqual(reader.snapshot(), { status: "loading", source: { accountId: "a", messageId: "newest" } });
});

test("closing stops the read in flight and ignores its answer", async () => {
  const fake = client();
  const reader = new ArticleReader(fake);
  reader.open({ accountId: "a", messageId: "m1" });
  reader.close();
  assert.equal(fake.calls[0].signal.aborted, true);
  assert.deepEqual(reader.snapshot(), { status: "closed" });
  fake.calls[0].resolve(article("Late"));
  await settle();
  assert.deepEqual(reader.snapshot(), { status: "closed" });
  reader.open({ accountId: "a", messageId: "m2" });
  reader.close();
  fake.calls[1].reject(new DOMException("aborted", "AbortError"));
  await settle();
  assert.deepEqual(reader.snapshot(), { status: "closed" });
});

test("a failed read shows its reason and can be read again", async () => {
  for (const [error, problem] of [
    [new NativeApiError(409, "article_link_required"), "not_article"],
    [new NativeApiError(502, "article_unavailable"), "unavailable"],
    [new NativeApiError(502, "article_upstream_rejected"), "refused"],
    [new NativeApiError(409, "auth_required"), "signed_out"],
    [new NativeApiError(503, "session_superseded", true), "offline"],
    [new TypeError("fetch failed"), "failed"],
  ]) {
    const fake = client();
    const reader = new ArticleReader(fake);
    const source = { accountId: "a", messageId: "m1" };
    reader.open(source);
    fake.calls[0].reject(error);
    await settle();
    assert.deepEqual(reader.snapshot(), { status: "failed", source, problem });
    reader.retry();
    assert.deepEqual(reader.snapshot(), { status: "loading", source });
    assert.equal(fake.calls.length, 2);
    fake.calls[1].resolve(article("Second try"));
    await settle();
    assert.equal(reader.snapshot().status, "ready");
    // Nothing to read again once the article is shown.
    reader.retry();
    assert.equal(fake.calls.length, 2);
  }
});

test("isArticleUrl and ArticleReader support favorite and moment article sources", async () => {
  assert.equal(isArticleUrl("https://mp.weixin.qq.com/s/fav-post"), true);
  assert.equal(isArticleUrl("http://mp.weixin.qq.com/s?__biz=a&mid=1&idx=1&sn=b"), true);
  assert.equal(isArticleUrl("https://example.invalid/post"), false);
  assert.equal(isArticleUrl(null), false);

  const calls = [];
  const fake = {
    messageArticle() {
      throw new Error("should not call messageArticle");
    },
    favoriteArticle(accountId, favoriteId, signal) {
      return new Promise((resolve, reject) => calls.push({ kind: "favorite", accountId, favoriteId, signal, resolve, reject }));
    },
    momentArticle(accountId, momentId, signal) {
      return new Promise((resolve, reject) => calls.push({ kind: "moment", accountId, momentId, signal, resolve, reject }));
    },
  };

  const reader = new ArticleReader(fake);
  reader.open({ kind: "favorite", accountId: "acc1", favoriteId: 42 });
  assert.equal(calls.length, 1);
  assert.deepEqual([calls[0].kind, calls[0].accountId, calls[0].favoriteId], ["favorite", "acc1", 42]);
  calls[0].resolve(article("From Favorite"));
  await settle();
  assert.equal(reader.snapshot().status, "ready");
  assert.equal(reader.snapshot().article.title, "From Favorite");

  reader.open({ kind: "moment", accountId: "acc1", momentId: "123456789" });
  assert.equal(calls.length, 2);
  assert.deepEqual([calls[1].kind, calls[1].accountId, calls[1].momentId], ["moment", "acc1", "123456789"]);
  calls[1].resolve(article("From Moment"));
  await settle();
  assert.equal(reader.snapshot().status, "ready");
  assert.equal(reader.snapshot().article.title, "From Moment");
});

test("ArticleReader retains structured media on media-only articles", async () => {
  const fake = client();
  const reader = new ArticleReader(fake);
  reader.open({ accountId: "a", messageId: "m-media" });
  fake.calls[0].resolve({
    url: "https://mp.weixin.qq.com/s/media-only",
    title: "Clip",
    markdown: "",
    media: [{ kind: "video", sourceKind: "player", url: "https://v.example.invalid/player?vid=demo", mediaId: "demo" }],
  });
  await settle();
  assert.equal(reader.snapshot().status, "ready");
  assert.equal(reader.snapshot().article.markdown, "");
  assert.equal(reader.snapshot().article.media?.length, 1);
});
