import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import {
  clearDecodedImageCache,
  forgetDecodedImage,
  IMAGE_DECODE_FAILED_SENTINEL,
  isImageDecoded,
  markImageDecoded,
  positiveAspectRatio,
  preloadImage,
  resolveProgressiveImageState,
  resolveStreamingVideoState,
  safeCssBackdropUrl,
} from "../src/media-frame-state.ts";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";

// Enable importing `.tsx` components (and ignoring `.css` side-effect imports) inside this Node test file.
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
  for (const child of node.childNodes ?? []) {
    walkNodes(child, predicate, out);
  }
  return out;
}

/** Collect visible text recursively across FakeNode trees (ignoring React's initial `container.textContent = ""`). */
function collectDomText(node) {
  if (!node) return "";
  if (node.nodeType === 3) return String(node.nodeValue ?? node._text ?? "");
  if (node.childNodes?.length) {
    return node.childNodes.map((child) => collectDomText(child)).join("");
  }
  return typeof node._text === "string" ? node._text : "";
}

/** Invoke React's `onClick` handler attached to a FakeNode (React stores props on `__reactProps$...`). */
function clickNode(node) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const onClick = propsKey ? node[propsKey]?.onClick : undefined;
  assert.equal(typeof onClick, "function", "expected React onClick handler on node");
  onClick({
    type: "click",
    target: node,
    currentTarget: node,
    preventDefault() {},
    stopPropagation() {},
  });
}

function findByClass(root, className) {
  return walkNodes(root, (node) => {
    const cls = node.getAttribute?.("class") ?? node.className ?? "";
    return cls.split(/\s+/).includes(className);
  });
}

function findByTag(root, tagName) {
  const upper = tagName.toUpperCase();
  return walkNodes(root, (node) => node.tagName === upper);
}

function installDomExtras(doc) {
  const FakeNodeProto = Object.getPrototypeOf(doc.body);
  if (typeof FakeNodeProto.querySelector !== "function") {
    FakeNodeProto.querySelector = () => null;
  }
  if (typeof FakeNodeProto.contains !== "function") {
    FakeNodeProto.contains = () => false;
  }
  if (!doc.head) {
    doc.head = doc.createElement("head");
    doc.documentElement.appendChild(doc.head);
  }
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  if (typeof doc.getElementsByTagName !== "function") {
    doc.getElementsByTagName = (tag) => {
      const upper = String(tag).toUpperCase();
      if (upper === "HEAD") return [doc.head];
      return findByTag(doc.documentElement, upper);
    };
  }
  if (typeof globalThis.matchMedia !== "function") {
    globalThis.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  }
  if (typeof globalThis.IntersectionObserver !== "function") {
    globalThis.IntersectionObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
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
}

async function renderTree(element) {
  const doc = ensureFakeDom();
  installDomExtras(doc);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    async rerender(nextElement) {
      await act(async () => {
        root.render(nextElement);
      });
    },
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

test("positiveAspectRatio validates positive finite dimensions", () => {
  assert.equal(positiveAspectRatio(1600, 900), 1600 / 900);
  assert.equal(positiveAspectRatio(0, 900), undefined);
  assert.equal(positiveAspectRatio(1600, -1), undefined);
  assert.equal(positiveAspectRatio(null, 900), undefined);
  assert.equal(positiveAspectRatio(Number.NaN, 900), undefined);
});

test("preloadImage decodes images before resolving, caches decoded URLs, and handles errors", async () => {
  clearDecodedImageCache();

  let decodeCalls = 0;
  const ok = await preloadImage("blob:good-1", () => {
    const fake = {
      src: "",
      onload: null,
      onerror: null,
      decode: async () => {
        decodeCalls += 1;
      },
    };
    queueMicrotask(() => fake.onload?.());
    return fake;
  });
  assert.equal(ok, true);
  assert.equal(decodeCalls, 1);
  assert.equal(isImageDecoded("blob:good-1"), true);

  // Already-decoded URL returns synchronously without creating another Image.
  const cachedOk = await preloadImage("blob:good-1", () => {
    throw new Error("should not create Image for already decoded URL");
  });
  assert.equal(cachedOk, true);

  forgetDecodedImage("blob:good-1");
  assert.equal(isImageDecoded("blob:good-1"), false);

  const failed = await preloadImage("blob:bad-1", () => {
    const fake = { src: "", onload: null, onerror: null };
    queueMicrotask(() => fake.onerror?.());
    return fake;
  });
  assert.equal(failed, false);
  assert.equal(isImageDecoded("blob:bad-1"), false);
});

test("resolveProgressiveImageState transitions cleanly through shimmer, blurred preview, crisp swap, and upgrade-failure fallback", () => {
  clearDecodedImageCache();

  // 1. Initial load with no preview -> shimmer + spinner (no text)
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "",
      previewSrc: "",
      decodedSrc: "",
      failedSrc: "",
      brokenPreviewSrc: "",
      loading: true,
    }),
    { kind: "loading" },
  );

  // 2. Preview ready while full image is still fetching -> blurred preview + spinner overlay
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "",
      previewSrc: "blob:thumb-1",
      decodedSrc: "",
      failedSrc: "",
      brokenPreviewSrc: "",
      loading: true,
    }),
    { kind: "preview", displayUrl: "blob:thumb-1", blurred: true, showSpinner: true, upgradeError: "" },
  );

  // 3. Preview ready with blurPreview=false keeps preview crisp while upgrading
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "blob:full-1",
      previewSrc: "blob:thumb-1",
      decodedSrc: "",
      failedSrc: "",
      brokenPreviewSrc: "",
      loading: false,
      blurPreview: false,
    }),
    { kind: "preview", displayUrl: "blob:thumb-1", blurred: false, showSpinner: true, upgradeError: "" },
  );

  // 4. Preview ready and NOT loading/upgrading (e.g. >5 MiB favorite photo waiting for tap) -> crisp, no spinner
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "",
      previewSrc: "blob:thumb-1",
      decodedSrc: "",
      failedSrc: "",
      brokenPreviewSrc: "",
      loading: false,
      upgrading: false,
    }),
    { kind: "preview", displayUrl: "blob:thumb-1", blurred: false, showSpinner: false, upgradeError: "" },
  );

  // 5. Full image finishes decoding -> swaps cleanly to full, zero blur, zero spinner
  markImageDecoded("blob:full-1");
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "blob:full-1",
      previewSrc: "blob:thumb-1",
      decodedSrc: "blob:full-1",
      failedSrc: "",
      brokenPreviewSrc: "",
      loading: false,
    }),
    { kind: "ready", displayUrl: "blob:full-1", blurred: false, showSpinner: false, upgradeError: "" },
  );

  // 6. Full-res upgrade fails while preview is visible -> keeps crisp preview + upgradeError badge!
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "",
      previewSrc: "blob:thumb-1",
      decodedSrc: "",
      failedSrc: "",
      brokenPreviewSrc: "",
      loading: false,
      error: "Couldn’t download media. Try again.",
    }),
    { kind: "preview", displayUrl: "blob:thumb-1", blurred: false, showSpinner: false, upgradeError: "Couldn’t download media. Try again." },
  );

  // 7. No preview and load failed -> error state
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "blob:corrupt",
      previewSrc: "",
      decodedSrc: "",
      failedSrc: "blob:corrupt",
      brokenPreviewSrc: "",
      loading: false,
    }),
    { kind: "error", message: IMAGE_DECODE_FAILED_SENTINEL },
  );
});

test("resolveStreamingVideoState models ticket resolution, buffering overlay, unavailable video, and retryable errors", () => {
  assert.deepEqual(
    resolveStreamingVideoState({
      streamUrl: "",
      streamLoading: true,
      streamError: "",
      streamRetryable: true,
      buffering: false,
      playbackError: false,
    }),
    { kind: "resolving" },
  );

  assert.deepEqual(
    resolveStreamingVideoState({
      streamUrl: "https://hub.example/v1/accounts/a/media/v1/content?ticket=t1",
      streamLoading: false,
      streamError: "",
      streamRetryable: true,
      buffering: true,
      playbackError: false,
    }),
    { kind: "video", url: "https://hub.example/v1/accounts/a/media/v1/content?ticket=t1", showSpinner: true },
  );

  assert.deepEqual(
    resolveStreamingVideoState({
      streamUrl: "",
      streamLoading: false,
      streamError: "",
      streamRetryable: false,
      unavailableError: "This media is currently unavailable.",
      buffering: false,
      playbackError: false,
    }),
    { kind: "error", message: "This media is currently unavailable.", retryable: false, isPlaybackError: false },
  );

  assert.deepEqual(
    resolveStreamingVideoState({
      streamUrl: "wxmedia://localhost/v1/accounts/a/media/v1/content?connectionId=local",
      streamLoading: false,
      streamError: "",
      streamRetryable: true,
      buffering: false,
      playbackError: true,
    }),
    { kind: "error", message: "", retryable: true, isPlaybackError: true },
  );
});

test("MediaFrame and ProgressiveImage render zero visible text while loading, progressive preview + spinner, swap on decode, and Retry on error", async () => {
  clearDecodedImageCache();
  const { MediaFrame, ProgressiveImage } = await import("../src/media-frame.tsx");

  // 1. MediaFrame loading renders shimmer + spinner and ZERO visible text
  const loadingView = await renderTree(createElement(MediaFrame, { loading: true, aspectRatio: 16 / 9, ariaLabel: "Loading image" }));
  assert.equal(collectDomText(loadingView.container).trim(), "");
  assert.equal(findByClass(loadingView.container, "media-frame-shimmer").length, 1);
  assert.equal(findByClass(loadingView.container, "media-frame-spinner").length, 1);
  const frameEl = findByClass(loadingView.container, "media-frame")[0];
  assert.equal(frameEl.getAttribute("role"), "status");
  assert.equal(frameEl.getAttribute("aria-label"), "Loading image");
  await loadingView.unmount();

  // 2. ProgressiveImage shows preview immediately with blur + spinner overlay (zero visible text), then swaps after decode()
  let triggerLoad;
  const originalImage = globalThis.Image;
  globalThis.Image = class FakeBrowserImage {
    constructor() {
      this.src = "";
      this.onload = null;
      this.onerror = null;
      triggerLoad = () => this.onload?.();
    }
    decode() {
      return Promise.resolve();
    }
  };
  try {
    const view = await renderTree(
      createElement(ProgressiveImage, {
        src: "blob:full-decoded-1",
        previewSrc: "blob:thumb-preview-1",
        loading: false,
        alt: "Sunset",
      }),
    );
    // Before full image decodes: preview is displayed blurred with spinner overlay and ZERO visible text
    assert.equal(collectDomText(view.container).trim(), "");
    const previewImg = findByTag(view.container, "img")[0];
    assert.equal(previewImg.getAttribute("src"), "blob:thumb-preview-1");
    assert.ok(previewImg.getAttribute("class").includes("is-preview-blur"));
    assert.equal(findByClass(view.container, "media-frame-spinner-overlay").length, 1);

    // Finish decoding full image -> swaps cleanly to full image without blur or spinner
    await view.flush(async () => {
      triggerLoad();
      await Promise.resolve();
    });
    const fullImg = findByTag(view.container, "img")[0];
    assert.equal(fullImg.getAttribute("src"), "blob:full-decoded-1");
    assert.ok(!fullImg.getAttribute("class").includes("is-preview-blur"));
    assert.equal(findByClass(view.container, "media-frame-spinner-overlay").length, 0);
    await view.unmount();
  } finally {
    globalThis.Image = originalImage;
  }

  // 3. ProgressiveImage failed state shows concise text and working Retry button
  let retried = 0;
  const errView = await renderTree(
    createElement(ProgressiveImage, {
      src: "",
      previewSrc: "",
      loading: false,
      error: "Couldn’t download media. Try again.",
      retryable: true,
      onRetry: () => {
        retried += 1;
      },
      alt: "",
    }),
  );
  assert.match(collectDomText(errView.container), /Couldn’t download media\. Try again\./);
  const retryBtn = findByClass(errView.container, "media-frame-retry")[0];
  assert.ok(retryBtn, "Retry button should render on retryable error");
  assert.equal(collectDomText(retryBtn).trim(), "Retry");
  await errView.flush(async () => {
    clickNode(retryBtn);
  });
  assert.equal(retried, 1);
  await errView.unmount();

  // 4. Full-res upgrade failure while preview is visible keeps preview visible + compact retry badge
  const upgradeErrView = await renderTree(
    createElement(ProgressiveImage, {
      src: "",
      previewSrc: "blob:thumb-kept",
      loading: false,
      error: "Network error",
      retryable: true,
      onRetry: () => {},
      alt: "Photo",
    }),
  );
  assert.equal(findByTag(upgradeErrView.container, "img")[0].getAttribute("src"), "blob:thumb-kept");
  assert.equal(findByClass(upgradeErrView.container, "media-frame-upgrade-error").length, 1);
  assert.equal(findByClass(upgradeErrView.container, "media-frame-upgrade-retry").length, 1);
  await upgradeErrView.unmount();
});

test("StreamingVideo renders minimal spinner while resolving, Range video element when ready, and Retry on error", async () => {
  const { StreamingVideo } = await import("../src/streaming-video.tsx");

  // 1. Desktop resolves synchronously to wxmedia:// <video> with zero visible text
  const desktopConn = { desktopId: "local", session: { client: {} } };
  const view = await renderTree(
    createElement(StreamingVideo, {
      connection: desktopConn,
      accountId: "acc1",
      target: { kind: "moment", postId: "p1", index: 0, variant: "full" },
      poster: "blob:poster-1",
      isDesktop: true,
      isWindows: false,
    }),
  );
  assert.equal(collectDomText(view.container).trim(), "");
  const videoEl = findByTag(view.container, "video")[0];
  assert.ok(videoEl);
  assert.equal(videoEl.getAttribute("src"), "wxmedia://localhost/v1/accounts/acc1/moments/p1/media/0/content?variant=full&connectionId=local");
  assert.equal(videoEl.getAttribute("poster"), "blob:poster-1");
  await view.unmount();

  // 2. Pending web ticket shows resolving spinner with ZERO visible text, then renders <video src={ticketUrl}>
  let resolveTicket;
  const webConn = {
    endpoint: "https://hub.example:6174",
    session: {
      client: {
        baseUrl: new URL("https://hub.example:6174/"),
        createMediaTicket: () =>
          new Promise((resolve) => {
            resolveTicket = resolve;
          }),
      },
    },
  };
  const webView = await renderTree(
    createElement(StreamingVideo, {
      connection: webConn,
      accountId: "acc1",
      target: { kind: "asset", assetId: "vid_1", representation: "original" },
      isDesktop: false,
    }),
  );
  assert.equal(collectDomText(webView.container).trim(), "");
  assert.equal(findByClass(webView.container, "media-frame-spinner").length >= 1, true);
  await webView.flush(async () => {
    resolveTicket({
      ticket: "tk_9",
      url: "/v1/accounts/acc1/media/vid_1/content?ticket=tk_9",
      expiresAt: "2026-12-10T16:00:00Z",
    });
  });
  const streamedVideo = findByTag(webView.container, "video")[0];
  assert.equal(streamedVideo.getAttribute("src"), "https://hub.example:6174/v1/accounts/acc1/media/vid_1/content?ticket=tk_9");
  await webView.unmount();

  // 3. Unavailable video renders honest error with no Retry button
  const unavailView = await renderTree(
    createElement(StreamingVideo, {
      connection: desktopConn,
      accountId: "acc1",
      target: { kind: "moment", postId: "p1", index: 0, variant: "full" },
      unavailableError: "This media is currently unavailable.",
      isDesktop: true,
    }),
  );
  assert.match(collectDomText(unavailView.container), /This media is currently unavailable\./);
  assert.equal(findByClass(unavailView.container, "media-frame-retry").length, 0);
  await unavailView.unmount();
});

test("ChannelsVideoCard renders shimmer/spinner while loading instead of bare Link2 icon", async () => {
  const { ChannelsVideoCard } = await import("../src/channels-card.tsx");
  const loadingCard = await renderTree(
    createElement(ChannelsVideoCard, {
      title: "Coastal Fog",
      sourceName: "Coastal Trails",
      durationSeconds: 96,
      loading: true,
      playable: true,
      onPlay: () => {},
    }),
  );
  assert.equal(findByClass(loadingCard.container, "media-frame-shimmer").length, 1);
  assert.equal(findByClass(loadingCard.container, "media-frame-spinner").length, 1);
  // Play button overlay stays hidden while loading so it never collides with the centered spinner.
  assert.equal(findByClass(loadingCard.container, "shared-link-play").length, 0);
  await loadingCard.unmount();
});

test("MomentLightbox renders the shared MediaDownloadButton in headerTools for photos, videos, and Channels videos", async () => {
  const doc = ensureFakeDom();
  installDomExtras(doc);
  const { MomentLightbox } = await import("../src/moments/moment-media.tsx");
  const baseCreateElement = doc.createElement;
  doc.createElement = (tag) => {
    const node = baseCreateElement(tag);
    if (tag.toLowerCase() === "dialog") {
      node.showModal = () => {};
      node.close = () => {};
    }
    return node;
  };
  const stubConnection = {
    desktopId: "local",
    momentMedia: {
      peek: () => undefined,
      acquire: () => ({ ready: new Promise(() => {}), release() {} }),
    },
    session: { client: {} },
  };
  const post = {
    id: "m_channels_1",
    author: "sim_daniel",
    authorName: "Daniel",
    createdAt: 1700000000,
    kind: "channels",
    text: "Morning fog",
    location: null,
    media: [{ index: 0, kind: "video", width: 1080, height: 1920, durationSeconds: 96, full: true }],
    likes: [],
    likedByMe: false,
    comments: [],
    share: { kind: "channels", title: "Fog", source: "Coastal Trails", url: null },
  };

  try {
    const view = await renderTree(
      createElement(MomentLightbox, {
        connection: stubConnection,
        account: "acc1",
        post,
        authorName: "Daniel",
        index: 0,
        onSelect: () => {},
        onClose: () => {},
      }),
    );
    const downloadBtns = findByClass(doc.body, "media-download-button");
    assert.equal(downloadBtns.length, 1);
    assert.equal(collectDomText(downloadBtns[0]).trim(), "Download");
    await view.unmount();
  } finally {
    doc.createElement = baseCreateElement;
  }
});

test("MomentPostCard renders overflow menu button in detail mode for media posts and offers Download photo/video/all", async () => {
  const doc = ensureFakeDom();
  installDomExtras(doc);
  const { MomentPostCard } = await import("../src/moments/moment-post-card.tsx");

  const sessionSnap = { opening: false };
  const stubConnection = {
    cache: {
      readState: () => null,
      writeState() {},
    },
    avatars: {
      peek: () => undefined,
      subscribe: () => () => {},
      subscribeKey: () => () => {},
      request() {},
      get: () => undefined,
    },
    momentMedia: {
      peek: () => undefined,
      acquire: () => ({ ready: new Promise(() => {}), release() {} }),
    },
    session: {
      client: {},
      subscribe: () => () => {},
      snapshot: () => sessionSnap,
      onEvent: () => () => {},
      onEventGap: () => () => {},
      onSignedOut: () => () => {},
    },
  };

  const basePost = {
    id: "m_multi_1",
    author: "sim_mei",
    authorName: "Mei",
    createdAt: 1700000000,
    kind: "images",
    text: "Redwoods",
    location: null,
    media: [
      { index: 0, kind: "image", width: 960, height: 640, durationSeconds: null, full: true },
      { index: 1, kind: "image", width: 960, height: 640, durationSeconds: null, full: true },
    ],
    likes: [],
    likedByMe: false,
    comments: [],
    share: null,
  };

  // Friend's multi-photo post in detail mode shows `...` and "Download all".
  const multiView = await renderTree(
    createElement(MomentPostCard, {
      connection: stubConnection,
      accountId: "acc1",
      post: basePost,
      contacts: [],
      account: { id: "acc1", ownUsername: "wxid_me" },
      mode: "detail",
      onOpenAlbum: () => {},
      onOpenDetail: () => {},
      onPostUpdated: () => {},
      onReloadPost: () => {},
    }),
  );
  const multiMoreBtn = findByClass(multiView.container, "moments-more-btn")[0];
  assert.ok(multiMoreBtn);
  await multiView.flush(async () => clickNode(multiMoreBtn));
  const multiMenu = findByClass(multiView.container, "moments-card-menu")[0];
  assert.ok(multiMenu);
  assert.match(collectDomText(multiMenu), /Download all/);
  await multiView.unmount();

  // Single photo post offers "Download photo".
  const singleView = await renderTree(
    createElement(MomentPostCard, {
      connection: stubConnection,
      accountId: "acc1",
      post: { ...basePost, id: "m_single_1", media: [basePost.media[0]] },
      contacts: [],
      account: { id: "acc1", ownUsername: "wxid_me" },
      mode: "detail",
      onOpenAlbum: () => {},
      onOpenDetail: () => {},
      onPostUpdated: () => {},
      onReloadPost: () => {},
    }),
  );
  await singleView.flush(async () => clickNode(findByClass(singleView.container, "moments-more-btn")[0]));
  assert.match(collectDomText(findByClass(singleView.container, "moments-card-menu")[0]), /Download photo/);
  await singleView.unmount();

  // Friend's text-only post in detail mode has no overflow menu button.
  const textView = await renderTree(
    createElement(MomentPostCard, {
      connection: stubConnection,
      accountId: "acc1",
      post: { ...basePost, id: "m_text_1", kind: "text", media: [] },
      contacts: [],
      account: { id: "acc1", ownUsername: "wxid_me" },
      mode: "detail",
      onOpenAlbum: () => {},
      onOpenDetail: () => {},
      onPostUpdated: () => {},
      onReloadPost: () => {},
    }),
  );
  assert.equal(findByClass(textView.container, "moments-more-btn").length, 0);
  await textView.unmount();

  // Friend's Channels video post in detail mode offers "Download video".
  const channelsView = await renderTree(
    createElement(MomentPostCard, {
      connection: stubConnection,
      accountId: "acc1",
      post: {
        ...basePost,
        id: "m_ch_1",
        kind: "channels",
        media: [{ index: 0, kind: "video", width: 1080, height: 1920, durationSeconds: 96, full: true }],
        share: { kind: "channels", title: "Fog", source: "Coastal Trails", url: null },
      },
      contacts: [],
      account: { id: "acc1", ownUsername: "wxid_me" },
      mode: "detail",
      onOpenAlbum: () => {},
      onOpenDetail: () => {},
      onPostUpdated: () => {},
      onReloadPost: () => {},
    }),
  );
  await channelsView.flush(async () => clickNode(findByClass(channelsView.container, "moments-more-btn")[0]));
  assert.match(collectDomText(findByClass(channelsView.container, "moments-card-menu")[0]), /Download video/);
  await channelsView.unmount();
});

test("safeCssBackdropUrl accepts safe image URLs and rejects CSS-injection strings", () => {
  assert.equal(safeCssBackdropUrl("blob:https://example.ts.net/abc-123"), "blob:https://example.ts.net/abc-123");
  assert.equal(safeCssBackdropUrl("/v1/accounts/a/media/m1/content"), "/v1/accounts/a/media/m1/content");
  assert.equal(safeCssBackdropUrl("https://cdn.example.com/p.jpg"), "https://cdn.example.com/p.jpg");
  assert.equal(safeCssBackdropUrl('blob:x") ; background: red'), "");
  assert.equal(safeCssBackdropUrl("javascript:alert(1)"), "");
  assert.equal(safeCssBackdropUrl(""), "");
});

test("requestVideoFullscreen uses standard requestFullscreen or WebKit fallback", async () => {
  const { requestVideoFullscreen } = await import("../src/streaming-video.tsx");
  let standardCalled = 0;
  requestVideoFullscreen({
    requestFullscreen: async () => {
      standardCalled += 1;
    },
  });
  assert.equal(standardCalled, 1);

  let webkitCalled = 0;
  requestVideoFullscreen({
    webkitEnterFullscreen: () => {
      webkitCalled += 1;
    },
  });
  assert.equal(webkitCalled, 1);
  requestVideoFullscreen(null);
});

function fireReactProp(node, propName, event = {}) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const handler = propsKey ? node[propsKey]?.[propName] : undefined;
  assert.equal(typeof handler, "function", `expected React ${propName} handler on node`);
  handler({ currentTarget: node, target: node, ...event });
}

test("StreamingVideo auto-recovers once on ticketed playback error restoring currentTime and play state, without looping", async () => {
  const { StreamingVideo } = await import("../src/streaming-video.tsx");
  let ticketNum = 0;
  const conn = {
    endpoint: "https://hub.example:6174",
    session: {
      client: {
        baseUrl: new URL("https://hub.example:6174/"),
        async createMediaTicket() {
          ticketNum += 1;
          return {
            ticket: `tk_${ticketNum}`,
            url: `/v1/accounts/acc1/media/vid_1/content?ticket=tk_${ticketNum}`,
            expiresAt: new Date(Date.now() + 30 * 60_000).toISOString(),
          };
        },
      },
    },
  };

  const view = await renderTree(
    createElement(StreamingVideo, {
      connection: conn,
      accountId: "acc1",
      target: { kind: "asset", assetId: "vid_1", representation: "original" },
      isDesktop: false,
    }),
  );
  const firstVideo = findByTag(view.container, "video")[0];
  assert.equal(firstVideo.getAttribute("src"), "https://hub.example:6174/v1/accounts/acc1/media/vid_1/content?ticket=tk_1");

  // Simulate playing at 42.5s at 1.25x speed, then hitting an expired-ticket 401 playback error.
  firstVideo.currentTime = 42.5;
  firstVideo.playbackRate = 1.25;
  await view.flush(async () => {
    fireReactProp(firstVideo, "onPlay");
    fireReactProp(firstVideo, "onTimeUpdate");
    fireReactProp(firstVideo, "onRateChange");
    fireReactProp(firstVideo, "onError");
  });

  // StreamingVideo automatically minted tk_2 instead of showing the error screen.
  assert.equal(ticketNum, 2);
  const recoveredVideo = findByTag(view.container, "video")[0];
  assert.ok(recoveredVideo, "recovered video element should mount with fresh ticket");
  assert.equal(recoveredVideo.getAttribute("src"), "https://hub.example:6174/v1/accounts/acc1/media/vid_1/content?ticket=tk_2");

  let playCalls = 0;
  recoveredVideo.duration = 120;
  recoveredVideo.currentTime = 0;
  recoveredVideo.playbackRate = 1;
  recoveredVideo.play = async () => {
    playCalls += 1;
  };
  await view.flush(async () => {
    fireReactProp(recoveredVideo, "onLoadedMetadata");
  });
  assert.equal(recoveredVideo.currentTime, 42.5);
  assert.equal(recoveredVideo.playbackRate, 1.25);
  assert.equal(playCalls, 1);

  // If the restored seek itself fails before `onSeeked` completes (e.g. mid-stream 502 / corrupt segment),
  // do NOT auto-recover infinitely: surface the Retry button directly.
  await view.flush(async () => {
    fireReactProp(recoveredVideo, "onError");
  });
  assert.equal(ticketNum, 2);
  assert.equal(findByTag(view.container, "video").length, 0);
  assert.equal(findByClass(view.container, "media-frame-retry").length, 1);

  // Manual Retry clears the counter and mints tk_3; once `onSeeked` succeeds, a future expiry can auto-recover again.
  const retryBtn = findByClass(view.container, "media-frame-retry")[0];
  await view.flush(async () => {
    fireReactProp(retryBtn, "onClick");
  });
  assert.equal(ticketNum, 3);
  const thirdVideo = findByTag(view.container, "video")[0];
  thirdVideo.duration = 120;
  thirdVideo.play = async () => {};
  await view.flush(async () => {
    fireReactProp(thirdVideo, "onLoadedMetadata");
    fireReactProp(thirdVideo, "onSeeked");
  });
  await view.flush(async () => {
    fireReactProp(thirdVideo, "onError");
  });
  assert.equal(ticketNum, 4);
  const fourthVideo = findByTag(view.container, "video")[0];
  await view.flush(async () => {
    fireReactProp(fourthVideo, "onError");
  });
  assert.equal(ticketNum, 4);
  assert.equal(findByTag(view.container, "video").length, 0);
  assert.equal(findByClass(view.container, "media-frame-retry").length, 1);
  await view.unmount();
});
