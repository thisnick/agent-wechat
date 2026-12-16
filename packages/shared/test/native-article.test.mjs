import assert from "node:assert/strict";
import { test } from "node:test";
import { NativeApiError, NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };

test("article_unavailable exposes validated reason and upstreamStatus without leaking unsafe values", async () => {
  const httpStatusClient = new NativeWeChatClient({
    ...options,
    fetch: async () => Response.json({ error: { code: "article_unavailable", reason: "http_status", upstreamStatus: 404 } }, { status: 502 }),
  });
  await assert.rejects(
    httpStatusClient.messageArticle("a", "m1"),
    (error) =>
      error instanceof NativeApiError &&
      error.status === 502 &&
      error.code === "article_unavailable" &&
      error.reason === "http_status" &&
      error.upstreamStatus === 404 &&
      error.message === "Native API request failed (502, article_unavailable, http_status, upstream 404)",
  );

  const timeoutClient = new NativeWeChatClient({
    ...options,
    fetch: async () => Response.json({ error: { code: "article_unavailable", reason: "timeout" } }, { status: 502 }),
  });
  await assert.rejects(
    timeoutClient.favoriteArticle("a", 7),
    (error) =>
      error instanceof NativeApiError &&
      error.status === 502 &&
      error.code === "article_unavailable" &&
      error.reason === "timeout" &&
      error.upstreamStatus === undefined &&
      error.message === "Native API request failed (502, article_unavailable, timeout)",
  );

  const unsafeClient = new NativeWeChatClient({
    ...options,
    fetch: async () =>
      Response.json(
        {
          error: {
            code: "article_unavailable",
            reason: "https://mp.weixin.qq.com/s?key=signed-secret",
            upstreamStatus: 999,
          },
        },
        { status: 502 },
      ),
  });
  await assert.rejects(
    unsafeClient.momentArticle("a", "1001"),
    (error) =>
      error instanceof NativeApiError &&
      error.status === 502 &&
      error.code === "article_unavailable" &&
      error.reason === undefined &&
      error.upstreamStatus === undefined &&
      !error.message.includes("secret") &&
      error.message === "Native API request failed (502, article_unavailable)",
  );

  const nonIntegerStatusClient = new NativeWeChatClient({
    ...options,
    fetch: async () => Response.json({ error: { code: "article_unavailable", reason: "http_status", upstreamStatus: 404.5 } }, { status: 502 }),
  });
  await assert.rejects(
    nonIntegerStatusClient.messageArticle("a", "m2"),
    (error) => error instanceof NativeApiError && error.code === "article_unavailable" && error.reason === "http_status" && error.upstreamStatus === undefined,
  );
});

test("messageArticle preserves structured media on media-only articles", async () => {
  const payload = {
    url: "https://mp.weixin.qq.com/s/demo",
    title: "Video post",
    markdown: "",
    media: [
      { kind: "image", sourceKind: "direct", url: "https://img.example.invalid/a?wx_fmt=gif", format: "gif" },
      { kind: "video", sourceKind: "player", url: "https://v.example.invalid/player?vid=demo", mediaId: "demo" },
      { kind: "audio", sourceKind: "reference", title: "Episode 1", durationSeconds: 65, mediaId: "voice_1" },
    ],
  };
  const client = new NativeWeChatClient({
    ...options,
    fetch: async () => Response.json(payload),
  });
  const article = await client.messageArticle("a", "m1");
  assert.deepEqual(article, payload);
});
