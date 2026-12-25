import assert from "node:assert/strict";
import test from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";

const options = { baseUrl: "http://127.0.0.1:6174", token: "fixture-secret" };

test("personal profile SDK routes send no idempotency key and decode UTF-8 QR code footers", async () => {
  const calls = [];
  const sampleProfile = {
    accountId: "a",
    username: "wxid_self",
    alias: "alex_id",
    nickname: "Alex",
    gender: "male",
    region: { country: "US", province: "California", city: "San Francisco" },
    signature: "Hello",
    patSuffix: "hat",
    patSuffixVersion: 1,
    avatarAvailable: true,
    avatarRevision: "rev1",
    cover: { available: false, objectId: null, offset: 0, revision: null },
    syncedAt: "2026-12-15T00:00:00Z",
  };
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      const parsed = new URL(url);
      calls.push({
        method: init?.method ?? "GET",
        path: parsed.pathname + parsed.search,
        key: new Headers(init?.headers).get("Idempotency-Key"),
        contentType: new Headers(init?.headers).get("Content-Type"),
      });
      if (parsed.pathname.endsWith("/qr-code") || parsed.pathname.endsWith("/qr-code/reset")) {
        return new Response(new Uint8Array([0x89, 0x50, 0x4e, 0x47]), {
          headers: {
            "content-type": "image/png",
            "x-qr-code-url": "https://u.wechat.com/synthetic",
            "x-qr-code-footer": "%E6%89%AB%E4%B8%80%E6%89%AB 100%25",
          },
        });
      }
      if (parsed.pathname.endsWith("/avatar") && (init?.method ?? "GET") === "GET") {
        return new Response(new Uint8Array([0xff, 0xd8, 0xff]), {
          headers: { "content-type": "image/jpeg", etag: '"av1"' },
        });
      }
      if (parsed.pathname.endsWith("/cover") && (init?.method ?? "GET") === "GET") {
        return new Response(new Uint8Array([0xff, 0xd8, 0xff]), {
          headers: { "content-type": "image/jpeg", etag: '"cv1"' },
        });
      }
      return Response.json(sampleProfile);
    },
  });

  await client.ownProfile("a", { refresh: true });
  await client.updateOwnProfile("a", { nickname: "Alex 2" });
  await client.ownAvatar("a");
  await client.updateOwnAvatar("a", new Uint8Array([0x89, 0x50, 0x4e, 0x47]), "image/png");
  await client.ownCover("a");
  await client.updateOwnCover("a", new Uint8Array([0xff, 0xd8, 0xff]), { contentType: "image/jpeg", offset: 0.25 });
  const qr = await client.ownQrCode("a", { style: "colorful" });
  const resetQr = await client.resetOwnQrCode("a");

  assert.equal(qr.url, "https://u.wechat.com/synthetic");
  assert.equal(qr.footer, "扫一扫 100%");
  assert.equal(resetQr.footer, "扫一扫 100%");
  assert.deepEqual(
    calls.map((c) => `${c.method} ${c.path}`),
    [
      "GET /v1/accounts/a/profile?refresh=true",
      "PATCH /v1/accounts/a/profile",
      "GET /v1/accounts/a/profile/avatar",
      "PUT /v1/accounts/a/profile/avatar",
      "GET /v1/accounts/a/profile/cover",
      "PUT /v1/accounts/a/profile/cover?offset=0.25",
      "GET /v1/accounts/a/profile/qr-code?style=colorful",
      "POST /v1/accounts/a/profile/qr-code/reset",
    ],
  );
  assert.ok(calls.every((c) => c.key === null));
  assert.equal(calls[1].contentType, "application/json");
  assert.equal(calls[3].contentType, "image/png");
  assert.equal(calls[5].contentType, "image/jpeg");
});

test("personal text-status SDK routes send Idempotency-Key only on PUT", async () => {
  const calls = [];
  const client = new NativeWeChatClient({
    ...options,
    fetch: async (url, init) => {
      const parsed = new URL(url);
      calls.push({
        method: init?.method ?? "GET",
        path: parsed.pathname + parsed.search,
        key: new Headers(init?.headers).get("Idempotency-Key"),
        body: init?.body ? JSON.parse(String(init.body)) : null,
      });
      return Response.json({});
    },
  });

  await client.textStatusIcons("a");
  await client.ownTextStatus("a");
  await client.setOwnTextStatus(
    "a",
    { iconId: "1011", text: "Coffee break", visibility: { kind: "visible_to", users: ["wxid_peer1"], labelIds: [] } },
    "status-key-1",
  );
  await client.clearOwnTextStatus("a");

  assert.deepEqual(
    calls.map((c) => `${c.method} ${c.path}`),
    [
      "GET /v1/accounts/a/profile/status/icons",
      "GET /v1/accounts/a/profile/status",
      "PUT /v1/accounts/a/profile/status",
      "DELETE /v1/accounts/a/profile/status",
    ],
  );
  assert.deepEqual(
    calls.map((c) => c.key),
    [null, null, "status-key-1", null],
  );
  assert.deepEqual(calls[2].body, {
    iconId: "1011",
    text: "Coffee break",
    visibility: { kind: "visible_to", users: ["wxid_peer1"], labelIds: [] },
  });
});
