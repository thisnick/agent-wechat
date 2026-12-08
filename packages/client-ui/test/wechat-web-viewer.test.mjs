import assert from "node:assert/strict";
import test from "node:test";
import {
  closeWeChatWebViewer,
  getWeChatWebViewerSnapshot,
  openWeChatWebLink,
} from "../src/wechat-web-viewer.ts";

test("openWeChatWebLink rejects non-http(s) URLs", async () => {
  closeWeChatWebViewer();
  const opened = await openWeChatWebLink(null, "acct-1", "javascript:alert(1)");
  assert.equal(opened, false);
  assert.equal(getWeChatWebViewerSnapshot().open, false);
});

test("openWeChatWebLink resolves A8Key and launches native desktop webview", async () => {
  closeWeChatWebViewer();
  let nativePayload = null;
  const opened = await openWeChatWebLink(null, "acct-1", "https://mp.weixin.qq.com/s/test", "Article", {
    isDesktop: true,
    resolveA8Key: async (accountId, url) => {
      assert.equal(accountId, "acct-1");
      assert.equal(url, "https://mp.weixin.qq.com/s/test");
      return {
        resolvedUrl: "https://mp.weixin.qq.com/s/test?pass_ticket=ok",
        actionCode: 0,
        httpHeaders: [{ name: "x-wechat-uin", value: "123" }],
        userAgent: "MicroMessenger/Test UnifiedPCMac",
        cgiName: "mp-geta8key",
        accountUsername: "wxid_test",
        clientVersionHex: "F2741D1A",
        authenticated: true,
      };
    },
    openNativeWebview: async (payload) => {
      nativePayload = payload;
    },
  });
  assert.equal(opened, true);
  assert.deepEqual(nativePayload, {
    url: "https://mp.weixin.qq.com/s/test?pass_ticket=ok",
    title: "Article",
    userAgent: "MicroMessenger/Test UnifiedPCMac",
  });
});

test("openWeChatWebLink falls back cleanly in browser mode when A8Key resolution fails", async () => {
  closeWeChatWebViewer();
  const opened = await openWeChatWebLink(null, "acct-1", "https://example.com/post", "Post", {
    isDesktop: false,
    resolveA8Key: async () => {
      throw new Error("offline");
    },
  });
  assert.equal(opened, true);
  const state = getWeChatWebViewerSnapshot();
  assert.equal(state.open, true);
  assert.equal(state.loading, false);
  assert.equal(state.url, "https://example.com/post");
  assert.equal(state.authenticated, false);
  assert.equal(state.error, "offline");
  closeWeChatWebViewer();
});
