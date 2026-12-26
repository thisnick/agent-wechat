import assert from "node:assert/strict";
import test from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";

test("favorites and moments SDK methods pass local search parameters and return search metadata", async () => {
  const seen = [];
  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:6174",
    token: "fixture-secret",
    fetch: async (url) => {
      const parsed = new URL(url);
      seen.push({ path: parsed.pathname, params: Object.fromEntries(parsed.searchParams) });
      if (parsed.pathname.endsWith("/favorites")) {
        return Response.json({
          items: [],
          nextCursor: null,
          usage: null,
          scanComplete: true,
          pendingDetailsCount: 2,
          synced: true,
        });
      }
      return Response.json({
        items: [],
        next: null,
        notice: null,
        scanComplete: false,
        savedCount: 15,
        partial: true,
      });
    },
  });

  const favs = await client.favorites("acct", {
    type: "link",
    tag: 7,
    search: "发票 2026",
    limit: 25,
    cursor: "cur-1",
  });
  assert.equal(favs.scanComplete, true);
  assert.equal(favs.pendingDetailsCount, 2);
  assert.equal(favs.synced, true);

  const moments = await client.moments("acct", {
    author: "wxid_a",
    search: "西湖 咖啡",
    before: "9000000000000000001",
    limit: 10,
  });
  assert.equal(moments.scanComplete, false);
  assert.equal(moments.savedCount, 15);
  assert.equal(moments.partial, true);

  assert.deepEqual(seen, [
    {
      path: "/v1/accounts/acct/favorites",
      params: { type: "link", tag: "7", search: "发票 2026", limit: "25", cursor: "cur-1" },
    },
    {
      path: "/v1/accounts/acct/moments",
      params: { author: "wxid_a", search: "西湖 咖啡", before: "9000000000000000001", limit: "10" },
    },
  ]);
});
