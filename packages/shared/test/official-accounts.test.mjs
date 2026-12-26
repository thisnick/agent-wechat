import assert from "node:assert/strict";
import { test } from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };

test("officialAccounts and officialAccountsFeed pass search filters and preserve scanComplete and item.index", async () => {
  const seen = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url) => {
      const parsed = new URL(url);
      seen.push(parsed);
      if (parsed.pathname.endsWith("/official-accounts")) {
        return Response.json({
          items: [
            {
              id: "gh_sspai",
              displayName: "少数派",
              nickname: "少数派",
              alias: "sspai",
              kind: "subscription",
              followed: true,
              verified: true,
              starred: false,
              muted: false,
              pinned: false,
              hasMenu: false,
              menuItemCount: 0,
              avatarAvailable: false,
            },
          ],
          total: 1,
        });
      }
      return Response.json({
        items: [
          {
            messageId: "msg_1",
            accountId: "gh_sspai",
            accountName: "少数派",
            accountKind: "subscription",
            createdAt: "2026-01-01T00:00:00Z",
            articles: [
              {
                index: 1,
                title: "手冲咖啡入门指南",
                digest: "pour-over coffee",
                url: "https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=2&sn=brew",
                articleReadable: true,
              },
            ],
          },
        ],
        nextCursor: "cursor-page-2",
        scanComplete: false,
      });
    },
  });

  const accounts = await client.officialAccounts("acct", { q: "shaoshupai", kind: "subscription", limit: 20 });
  assert.equal(accounts.total, 1);
  assert.equal(accounts.items[0].id, "gh_sspai");
  assert.equal(seen[0].pathname, "/v1/accounts/acct/official-accounts");
  assert.deepEqual(Object.fromEntries(seen[0].searchParams), { q: "shaoshupai", kind: "subscription", limit: "20" });

  const feed = await client.officialAccountsFeed("acct", {
    accountId: "gh_sspai",
    search: "sspai 咖啡",
    limit: 10,
    cursor: "cursor-page-1",
  });
  assert.equal(seen[1].pathname, "/v1/accounts/acct/official-accounts/feed");
  assert.deepEqual(Object.fromEntries(seen[1].searchParams), {
    accountId: "gh_sspai",
    search: "sspai 咖啡",
    limit: "10",
    cursor: "cursor-page-1",
  });
  assert.equal(feed.scanComplete, false);
  assert.equal(feed.nextCursor, "cursor-page-2");
  assert.equal(feed.items[0].articles.length, 1);
  assert.equal(feed.items[0].articles[0].index, 1);
});
