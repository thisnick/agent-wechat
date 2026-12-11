import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { FavoriteMediaStore } from "../src/favorites/favorite-media-store.ts";
import { makeAsset, makeMediaClient } from "./fixtures/favorites-fixtures.mjs";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";

registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith(".css")) {
      return { format: "module", shortCircuit: true, source: "export {};" };
    }
    if (url.endsWith(".tsx")) {
      const sourceText = readFileSync(fileURLToPath(url), "utf8");
      const transpiled = ts.transpileModule(sourceText, {
        fileName: fileURLToPath(url),
        compilerOptions: {
          jsx: ts.JsxEmit.ReactJSX,
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
        },
      });
      return { format: "module", shortCircuit: true, source: transpiled.outputText };
    }
    return nextLoad(url, context);
  },
});

function walkNodes(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) walkNodes(child, predicate, out);
  return out;
}

function findByTag(root, tagName) {
  const upper = tagName.toUpperCase();
  return walkNodes(root, (node) => node.tagName === upper);
}

function clickNode(node) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const onClick = propsKey ? node[propsKey]?.onClick : undefined;
  assert.equal(typeof onClick, "function", "expected React onClick handler");
  onClick({ type: "click", target: node, currentTarget: node, preventDefault() {}, stopPropagation() {} });
}

function installVisibleDom() {
  const doc = ensureFakeDom();
  const FakeNodeProto = Object.getPrototypeOf(doc.body);
  if (typeof FakeNodeProto.querySelector !== "function") FakeNodeProto.querySelector = () => null;
  if (typeof FakeNodeProto.contains !== "function") FakeNodeProto.contains = () => false;
  if (!doc.head) {
    doc.head = doc.createElement("head");
    doc.documentElement.appendChild(doc.head);
  }
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  if (typeof doc.getElementsByTagName !== "function") {
    doc.getElementsByTagName = (tag) => (String(tag).toUpperCase() === "HEAD" ? [doc.head] : findByTag(doc.documentElement, tag));
  }
  if (typeof globalThis.ResizeObserver !== "function") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof globalThis.addEventListener !== "function") {
    globalThis.addEventListener = () => {};
    globalThis.removeEventListener = () => {};
  }
  globalThis.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  globalThis.IntersectionObserver = class {
    constructor(cb) {
      this.cb = cb;
    }
    observe(target) {
      this.cb([{ isIntersecting: true, target }]);
    }
    unobserve() {}
    disconnect() {}
  };
  return doc;
}

async function renderTree(element) {
  const doc = ensureFakeDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    async flush(fn = async () => {}) {
      await act(async () => {
        await fn();
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    },
  };
}

const STABLE_SESSION = { opening: false };

function makeChatVideoConnection(assetOverrides = {}) {
  let ensureCalls = 0;
  let retrieveCalls = 0;
  let ticketCalls = 0;
  const videoAsset = {
    id: "vid-pending-1",
    accountId: "acc1",
    messageId: "msg1",
    kind: "video",
    variant: "normal",
    actualVariant: null,
    state: "pending",
    contentType: null,
    byteLength: null,
    sha256: null,
    filename: "clip.mp4",
    retryable: true,
    autoDownloadAllowed: true,
    jobId: null,
    ...assetOverrides,
  };
  let snapshot = { loaded: true, assets: [videoAsset], jobs: {}, error: "" };
  const listeners = new Set();
  const model = {
    subscribe: (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    snapshot: () => snapshot,
    load: async () => {},
    ensure: () => {
      ensureCalls += 1;
    },
    working: () => false,
    retrieve: async () => {
      retrieveCalls += 1;
    },
  };
  const outbox = {
    subscribe: () => () => {},
    sentPreview: () => undefined,
  };
  const connection = {
    endpoint: "http://127.0.0.1:6174",
    session: {
      subscribe: () => () => {},
      snapshot: () => STABLE_SESSION,
      client: {
        baseUrl: new URL("http://127.0.0.1:6174/"),
        async createMediaTicket(accountId, input) {
          ticketCalls += 1;
          return {
            ticket: "tok-stream",
            url: `/v1/accounts/${accountId}/media/${input.assetId}/content?ticket=tok-stream`,
            expiresAt: "2099-01-01T00:00:00Z",
          };
        },
      },
    },
    incomingMedia: {
      get: () => model,
      previews: {
        peek: () => ({ url: "blob:thumb-jpeg" }),
        acquire: () => ({ ready: Promise.resolve({ url: "blob:thumb-jpeg" }), release() {} }),
      },
    },
    mediaOutbox: () => outbox,
  };
  return {
    connection,
    updateAsset(patch) {
      snapshot = { ...snapshot, assets: [{ ...snapshot.assets[0], ...patch }] };
      for (const fn of listeners) fn();
    },
    getEnsureCalls: () => ensureCalls,
    getRetrieveCalls: () => retrieveCalls,
    getTicketCalls: () => ticketCalls,
  };
}

test("MediaCard viewer streams uncached regular and Channels chat videos directly without starting a download job", async () => {
  installVisibleDom();
  const { MediaCard, AssetContent } = await import("../src/media.tsx");

  for (const message of [
    { id: "msg1", accountId: "acc1", threadId: "t1", type: 43, appMessageType: null, link: null },
    { id: "msg2", accountId: "acc1", threadId: "t1", type: 49, appMessageType: 51, link: { title: "Demo", description: "Demo" } },
  ]) {
    const harness = makeChatVideoConnection({ messageId: message.id, id: `asset-${message.id}`, autoDownloadAllowed: true });
    const tree = await renderTree(createElement(MediaCard, { message, connection: harness.connection, viewer: true }));
    await tree.flush(async () => {
      await new Promise((r) => setTimeout(r, 10));
    });
    const videos = findByTag(tree.container, "video");
    assert.equal(videos.length, 1, `expected StreamingVideo <video> for type=${message.type}`);
    assert.match(videos[0].getAttribute("src") ?? "", /\/v1\/accounts\/acc1\/media\/asset-msg[12]\/content\?ticket=tok-stream$/);
    assert.equal(harness.getEnsureCalls(), 0, "must not auto-start a full transfer job via model.ensure when streaming");
    assert.equal(harness.getRetrieveCalls(), 0, "must not start a full transfer job before streaming");
    assert.equal(harness.getTicketCalls(), 1);

    // Starting an explicit Download flips retryable=false and sets jobId: video must stay mounted.
    await tree.flush(() => {
      harness.updateAsset({ state: "pending", retryable: false, jobId: "job_dl_1" });
    });
    assert.equal(findByTag(tree.container, "video").length, 1, "active download job must not unmount StreamingVideo mid-playback");
    await tree.unmount();
  }

  // Forwarded chat-history video thumbnail renders as an image, never as <StreamingVideo>.
  const thumbHarness = makeChatVideoConnection();
  const thumbTree = await renderTree(
    createElement(AssetContent, {
      asset: {
        id: "hist-thumb-1",
        accountId: "acc1",
        messageId: "msg9",
        kind: "video",
        variant: "thumbnail",
        actualVariant: "thumbnail",
        state: "available",
        contentType: "image/jpeg",
        byteLength: 4096,
        sha256: "abc",
        filename: null,
        retryable: false,
      },
      connection: thumbHarness.connection,
    }),
  );
  assert.equal(findByTag(thumbTree.container, "video").length, 0, "video thumbnail must not mount <video>");
  assert.equal(findByTag(thumbTree.container, "img").length, 1, "video thumbnail must render as <img>");
  await thumbTree.unmount();

  // Expired chat video stays unavailable instead of mounting a broken player.
  const expiredHarness = makeChatVideoConnection({ state: "expired", retryable: false });
  const expiredTree = await renderTree(
    createElement(MediaCard, {
      message: { id: "msg3", accountId: "acc1", threadId: "t1", type: 43, appMessageType: null, link: null },
      connection: expiredHarness.connection,
      viewer: true,
    }),
  );
  assert.equal(findByTag(expiredTree.container, "video").length, 0);
  assert.equal(expiredHarness.getRetrieveCalls(), 0);
  await expiredTree.unmount();
});

test("FavoriteVideoCard streams uncached Favorites regular video on Play without triggering transferFavoriteItemMedia", async () => {
  installVisibleDom();
  const { FavoriteVideoCard } = await import("../src/favorites/favorite-media-views.tsx");

  const transferCalls = [];
  let ticketCalls = 0;
  const thumb = makeAsset({
    id: "fav-thumb-1",
    kind: "image",
    variant: "thumbnail",
    actualVariant: "thumbnail",
    state: "available",
    contentType: "image/jpeg",
    autoDownloadAllowed: true,
  });
  const pendingVideo = makeAsset({
    id: "fav-vid-1",
    kind: "video",
    variant: "original",
    actualVariant: null,
    state: "pending",
    contentType: null,
    retryable: true,
    autoDownloadAllowed: false,
    filename: "harbor.mp4",
  });
  const client = makeMediaClient({
    async favoriteItemMedia() {
      return { items: [thumb, pendingVideo] };
    },
    async transferFavoriteItemMedia(_account, _favId, _dataId, req) {
      transferCalls.push(req);
      throw new Error("should not call transferFavoriteItemMedia on Play");
    },
    async mediaContent() {
      return {
        bytes: new Uint8Array([0xff, 0xd8, 0xff, 0xd9]),
        contentType: "image/jpeg",
        etag: null,
        contentRange: null,
        sourceSha256: null,
        status: 200,
      };
    },
  });
  client.baseUrl = new URL("http://127.0.0.1:6174/");
  client.createMediaTicket = async (accountId, input) => {
    ticketCalls += 1;
    return {
      ticket: "tok-fav",
      url: `/v1/accounts/${accountId}/media/${input.assetId}/content?ticket=tok-fav`,
      expiresAt: "2099-01-01T00:00:00Z",
    };
  };

  const favoriteMedia = new FavoriteMediaStore(client, {
    urlOps: {
      createObjectURL: () => "blob:fav-thumb",
      revokeObjectURL: () => {},
    },
  });
  const connection = {
    endpoint: "http://127.0.0.1:6174",
    session: { client },
    favoriteMedia,
  };

  const tree = await renderTree(
    createElement(FavoriteVideoCard, {
      connection,
      account: "acc1",
      favoriteId: 42,
      item: { dataId: "d1", htmlId: null, type: "video", typeCode: 4, title: "Harbor Dusk", description: null, format: "mp4", size: 96059 },
    }),
  );
  await tree.flush(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });

  const playButton = findByTag(tree.container, "button").find((btn) => btn.getAttribute("aria-label") === "Play video");
  assert.ok(playButton, "expected Play video button");
  assert.equal(findByTag(tree.container, "video").length, 0);

  await tree.flush(async () => {
    clickNode(playButton);
    await new Promise((r) => setTimeout(r, 20));
  });

  const videos = findByTag(tree.container, "video");
  assert.equal(videos.length, 1, "expected StreamingVideo <video> after clicking Play");
  assert.match(videos[0].getAttribute("src") ?? "", /\/v1\/accounts\/acc1\/media\/fav-vid-1\/content\?ticket=tok-fav$/);
  assert.equal(transferCalls.length, 0, "Play must stream directly without starting a background transfer");
  assert.equal(ticketCalls, 1);

  await tree.unmount();
  favoriteMedia.close();
});
