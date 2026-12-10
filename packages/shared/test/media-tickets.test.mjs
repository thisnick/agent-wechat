import assert from "node:assert/strict";
import { test } from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";

test("createMediaTicket posts typed asset and moment requests with auth", async () => {
  const seen = [];
  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:4123/",
    token: "secret-token",
    fetch: async (url, init = {}) => {
      seen.push({
        url: String(url),
        method: init.method ?? "GET",
        headers: new Headers(init.headers),
        body: init.body ? JSON.parse(String(init.body)) : null,
      });
      return new Response(
        JSON.stringify({
          ticket: "a".repeat(64),
          url: `/v1/accounts/one/moments/12345/media/0/content?ticket=${"a".repeat(64)}`,
          expiresAt: "2026-12-10T08:00:00Z",
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    },
  });

  const ticket = await client.createMediaTicket("one", { kind: "moment", postId: "12345", index: 0, variant: "full" });
  assert.equal(ticket.ticket, "a".repeat(64));
  assert.equal(seen.length, 1);
  assert.equal(seen[0].method, "POST");
  assert.equal(seen[0].url, "http://127.0.0.1:4123/v1/accounts/one/media-tickets");
  assert.equal(seen[0].headers.get("authorization"), "Bearer secret-token");
  assert.deepEqual(seen[0].body, { kind: "moment", postId: "12345", index: 0, variant: "full" });
});

test("mediaTicketUrl resolves relative URLs under direct and multi-hub proxy base URLs", () => {
  const hex = "b".repeat(64);
  const direct = new NativeWeChatClient({ baseUrl: "http://127.0.0.1:4123", token: "t" });
  assert.equal(
    direct.mediaTicketUrl(`/v1/accounts/one/media/asset_1/content?ticket=${hex}`),
    `http://127.0.0.1:4123/v1/accounts/one/media/asset_1/content?ticket=${hex}`,
  );
  assert.equal(
    direct.mediaTicketUrl(`/v1/accounts/one/media/asset_1/content?representation=preview&ticket=${hex}`, {
      download: true,
      filename: "clip.mp4",
    }),
    `http://127.0.0.1:4123/v1/accounts/one/media/asset_1/content?representation=preview&ticket=${hex}&download=1&filename=clip.mp4`,
  );

  const proxied = new NativeWeChatClient({ baseUrl: "http://127.0.0.1:5173/__hubs/hub-1/", token: "t" });
  assert.equal(
    proxied.mediaTicketUrl(`/v1/accounts/one/moments/99/media/0/content?ticket=${hex}`, { download: true }),
    `http://127.0.0.1:5173/__hubs/hub-1/v1/accounts/one/moments/99/media/0/content?ticket=${hex}&download=1`,
  );

  for (const bad of [
    "https://evil.invalid/v1/accounts/one/media/a/content?ticket=1",
    "//evil.invalid/v1/accounts/one/media/a/content?ticket=1",
    "/v1/accounts/../../etc/passwd",
    "/v1/status",
    `/v1/accounts/one/media/a/content?ticket=${hex}\r\nX-Injected: 1`,
  ]) {
    assert.throws(() => proxied.mediaTicketUrl(bad), /Invalid media ticket URL|escaped/);
  }
});

test("momentMediaContent forwards Range header and accepts 206 Partial Content", async () => {
  let seenRange = null;
  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:4123/",
    token: "t",
    fetch: async (_url, init = {}) => {
      seenRange = new Headers(init.headers).get("range");
      return new Response(new Uint8Array([1, 2, 3, 4]), {
        status: 206,
        headers: {
          "content-type": "video/mp4",
          "content-range": "bytes 0-3/100",
        },
      });
    },
  });

  const out = await client.momentMediaContent("one", "12345", 0, { range: "bytes=0-3" });
  assert.equal(seenRange, "bytes=0-3");
  assert.equal(out.contentType, "video/mp4");
  assert.deepEqual([...out.bytes], [1, 2, 3, 4]);
});
