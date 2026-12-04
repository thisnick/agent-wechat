import assert from "node:assert/strict";
import test from "node:test";
import { NativeWeChatClient } from "../src/native-client.ts";
import {
  isDownloadableMessage,
  WECHAT_MESSAGE_TYPE,
} from "../src/message-types.ts";

test("isDownloadableMessage admits voice and contact cards and rejects recalled/system rows", () => {
  assert.equal(isDownloadableMessage({ type: WECHAT_MESSAGE_TYPE.TEXT, recall: null }), true);
  assert.equal(isDownloadableMessage({ type: WECHAT_MESSAGE_TYPE.VOICE, recall: null }), true);
  assert.equal(
    isDownloadableMessage({ type: WECHAT_MESSAGE_TYPE.WECOM_CONTACT_CARD, recall: null }),
    true,
  );
  assert.equal(
    isDownloadableMessage({ type: WECHAT_MESSAGE_TYPE.TEXT, recall: { replacementText: "Recalled" } }),
    false,
  );
  assert.equal(
    isDownloadableMessage({ type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, recall: null }),
    false,
  );
});

test("NativeWeChatClient download endpoints preview, create, poll, stream and delete", async () => {
  const calls = [];
  const payload = new TextEncoder().encode("PK\x03\x04synthetic-zip");
  const fakeFetch = async (url, init = {}) => {
    const parsed = new URL(String(url));
    const method = init.method ?? "GET";
    calls.push({ method, path: parsed.pathname, body: init.body });
    if (method === "POST" && parsed.pathname.endsWith("/downloads/preview")) {
      return new Response(
        JSON.stringify({
          suggestedFilename: "wechat-chat-2026-01-01.zip",
          packaging: "zip",
          quality: "original",
          includesTextFile: true,
          summary: {
            totalItems: 2,
            includedItems: 2,
            skippedItems: 0,
            failedItems: 0,
            fallbackItems: 0,
            cachedBytes: 20,
            fetchBytes: 0,
            unknownSizeCount: 0,
            fetchCount: 0,
          },
          originalUpgrade: { upgradableCount: 0, additionalBytes: 0, unknownSizeCount: 0 },
          items: [],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    if (method === "POST" && parsed.pathname.endsWith("/downloads")) {
      return new Response(
        JSON.stringify({
          id: "dl_1",
          accountId: "one",
          state: "ready",
          packaging: "zip",
          quality: "original",
          suggestedFilename: "wechat-chat-2026-01-01.zip",
          contentBytes: payload.byteLength,
          contentType: "application/zip",
          completedBytes: payload.byteLength,
          totalBytes: payload.byteLength,
          summary: {
            totalItems: 2,
            includedItems: 2,
            skippedItems: 0,
            failedItems: 0,
            fallbackItems: 0,
            cachedBytes: payload.byteLength,
            fetchBytes: 0,
            unknownSizeCount: 0,
            fetchCount: 0,
          },
          items: [],
          reason: null,
          createdAt: "2026-01-01T00:00:00Z",
          updatedAt: "2026-01-01T00:00:00Z",
          expiresAt: "2026-01-01T00:30:00Z",
        }),
        { status: 202, headers: { "content-type": "application/json" } },
      );
    }
    if (method === "GET" && parsed.pathname.endsWith("/downloads/dl_1")) {
      return new Response(JSON.stringify({ id: "dl_1", state: "ready" }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    if (method === "GET" && parsed.pathname.endsWith("/downloads/dl_1/content")) {
      return new Response(payload, {
        status: 200,
        headers: {
          "content-type": "application/zip",
          "content-length": String(payload.byteLength),
          "content-disposition": 'attachment; filename="wechat-chat-2026-01-01.zip"',
        },
      });
    }
    if (method === "DELETE" && parsed.pathname.endsWith("/downloads/dl_1")) {
      return new Response(JSON.stringify({ id: "dl_1", state: "cancelled" }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response("not found", { status: 404 });
  };

  const client = new NativeWeChatClient({
    baseUrl: "http://127.0.0.1:8787",
    token: "test-token",
    fetch: fakeFetch,
  });

  const preview = await client.previewMessageDownload("one", {
    messageIds: ["m1", "m2"],
    quality: "original",
  });
  assert.equal(preview.packaging, "zip");

  const created = await client.createMessageDownload("one", {
    messageIds: ["m1", "m2"],
  });
  assert.equal(created.id, "dl_1");

  const polled = await client.messageDownload("one", "dl_1");
  assert.equal(polled.state, "ready");

  const content = await client.messageDownloadContentStream("one", "dl_1");
  assert.equal(content.contentType, "application/zip");
  assert.equal(content.contentLength, payload.byteLength);
  const chunks = [];
  for await (const chunk of content.stream) {
    chunks.push(chunk);
  }
  const combined = Buffer.concat(chunks);
  assert.deepEqual(new Uint8Array(combined), payload);

  const deleted = await client.cancelMessageDownload("one", "dl_1");
  assert.equal(deleted.state, "cancelled");
  assert.equal(calls.length, 5);
});
