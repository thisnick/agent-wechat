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

  // 8. When decodedPreviewSrc is tracked, an undecoded preview stays in loading until decoded
  //    so intrinsic bubbles never collapse to 0px before the thumbnail finishes decoding.
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "",
      previewSrc: "blob:thumb-decoding",
      decodedSrc: "",
      decodedPreviewSrc: "",
      failedSrc: "",
      brokenPreviewSrc: "",
      loading: false,
    }),
    { kind: "loading" },
  );
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "",
      previewSrc: "blob:thumb-decoding",
      decodedSrc: "",
      decodedPreviewSrc: "blob:thumb-decoding",
      failedSrc: "",
      brokenPreviewSrc: "",
      loading: true,
    }),
    { kind: "preview", displayUrl: "blob:thumb-decoding", blurred: true, showSpinner: true, upgradeError: "" },
  );
  // 9. When previewSrc was the only image and fails to decode, surface an error instead of an empty 0x0 frame.
  assert.deepEqual(
    resolveProgressiveImageState({
      src: "",
      previewSrc: "blob:thumb-only-broken",
      decodedSrc: "",
      decodedPreviewSrc: "",
      failedSrc: "",
      brokenPreviewSrc: "blob:thumb-only-broken",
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
      streamUrl: "http://127.0.0.1:43210/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/v1/accounts/a/media/v1/content?connectionId=local",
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

  // 2. ProgressiveImage keeps loading skeleton until previewSrc decodes (zero 0px collapse),
  //    then shows blurred preview + spinner overlay, then swaps cleanly when full src decodes.
  const triggers = new Map();
  const originalImage = globalThis.Image;
  globalThis.Image = class FakeBrowserImage {
    constructor() {
      this._src = "";
      this.onload = null;
      this.onerror = null;
    }
    set src(value) {
      this._src = value;
      triggers.set(value, { load: () => this.onload?.(), error: () => this.onerror?.() });
    }
    get src() {
      return this._src;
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
    // Before previewSrc finishes decoding: stays on shimmer loading skeleton (no <img> yet).
    assert.equal(collectDomText(view.container).trim(), "");
    assert.equal(findByTag(view.container, "img").length, 0);
    assert.equal(findByClass(view.container, "media-frame-shimmer").length, 1);

    // Finish decoding previewSrc -> preview is displayed blurred with spinner overlay.
    await view.flush(async () => {
      triggers.get("blob:thumb-preview-1").load();
      await Promise.resolve();
    });
    const previewImg = findByTag(view.container, "img")[0];
    assert.equal(previewImg.getAttribute("src"), "blob:thumb-preview-1");
    assert.ok(previewImg.getAttribute("class").includes("is-preview-blur"));
    assert.equal(findByClass(view.container, "media-frame-spinner-overlay").length, 1);

    // Finish decoding full image -> swaps cleanly to full image without blur or spinner
    await view.flush(async () => {
      triggers.get("blob:full-decoded-1").load();
      await Promise.resolve();
    });
    const fullImg = findByTag(view.container, "img")[0];
    assert.equal(fullImg.getAttribute("src"), "blob:full-decoded-1");
    assert.ok(!fullImg.getAttribute("class").includes("is-preview-blur"));
    assert.equal(findByClass(view.container, "media-frame-spinner-overlay").length, 0);
    await view.unmount();

    // If previewSrc fails to decode while full src succeeds, it still swaps to full cleanly.
    const fallbackView = await renderTree(
      createElement(ProgressiveImage, {
        src: "blob:full-decoded-2",
        previewSrc: "blob:thumb-broken-2",
        loading: false,
        alt: "Harbor",
      }),
    );
    await fallbackView.flush(async () => {
      triggers.get("blob:thumb-broken-2").error();
      await Promise.resolve();
    });
    assert.equal(findByTag(fallbackView.container, "img").length, 0);
    assert.equal(findByClass(fallbackView.container, "media-frame-shimmer").length, 1);
    await fallbackView.flush(async () => {
      triggers.get("blob:full-decoded-2").load();
      await Promise.resolve();
    });
    assert.equal(findByTag(fallbackView.container, "img")[0].getAttribute("src"), "blob:full-decoded-2");
    await fallbackView.unmount();

    // If previewSrc is the only image and fails to decode, ProgressiveImage renders error UI (not empty 0x0).
    const brokenOnlyView = await renderTree(
      createElement(ProgressiveImage, {
        src: "",
        previewSrc: "blob:thumb-only-broken-render",
        loading: false,
        alt: "Broken",
      }),
    );
    await brokenOnlyView.flush(async () => {
      triggers.get("blob:thumb-only-broken-render").error();
      await Promise.resolve();
    });
    assert.equal(findByClass(brokenOnlyView.container, "media-frame-error").length, 1);
    assert.equal(findByTag(brokenOnlyView.container, "img").length, 0);
    await brokenOnlyView.unmount();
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

  // 1. Desktop resolves synchronously to the loopback HTTP proxy <video> with zero visible text
  const proxyBase = "http://127.0.0.1:49152/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
  const desktopConn = { desktopId: "local", desktopMediaStreamBaseUrl: proxyBase, session: { client: {} } };
  const view = await renderTree(
    createElement(StreamingVideo, {
      connection: desktopConn,
      accountId: "acc1",
      target: { kind: "moment", postId: "p1", index: 0, variant: "full" },
      poster: "blob:poster-1",
      isDesktop: true,
    }),
  );
  assert.equal(collectDomText(view.container).trim(), "");
  const videoEl = findByTag(view.container, "video")[0];
  assert.ok(videoEl);
  assert.equal(videoEl.getAttribute("src"), `${proxyBase}/v1/accounts/acc1/moments/p1/media/0/content?variant=full&connectionId=local`);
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
      people: { settled: () => true },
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
  handler({
    currentTarget: node,
    target: node,
    preventDefault() {},
    stopPropagation() {},
    ...event,
  });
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
  try {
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

    // Even after `onSeeked`, `onLoadedData`, and `onPlaying` complete, a follow-up error within the
    // recovery cooldown (e.g. decode error or Channels range past real EOF) must NOT loop infinitely:
    // surface the Retry button directly instead of minting another ticket.
    await view.flush(async () => {
      fireReactProp(recoveredVideo, "onSeeked");
      fireReactProp(recoveredVideo, "onLoadedData");
      fireReactProp(recoveredVideo, "onPlaying");
      fireReactProp(recoveredVideo, "onError");
    });
    assert.equal(ticketNum, 2);
    assert.equal(findByTag(view.container, "video").length, 0);
    assert.equal(findByClass(view.container, "media-frame-retry").length, 1);

    // Manual Retry clears the cooldown and mints tk_3; a subsequent error can auto-recover once to tk_4,
    // and another error right after `onSeeked` stops cleanly at Retry instead of looping.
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
    fourthVideo.duration = 120;
    fourthVideo.play = async () => {};
    await view.flush(async () => {
      fireReactProp(fourthVideo, "onLoadedMetadata");
      fireReactProp(fourthVideo, "onSeeked");
      fireReactProp(fourthVideo, "onError");
    });
    assert.equal(ticketNum, 4);
    assert.equal(findByTag(view.container, "video").length, 0);
    assert.equal(findByClass(view.container, "media-frame-retry").length, 1);
  } finally {
    await view.unmount();
  }
});

test("MediaLightbox renders videos without TransformWrapper or showModal and exits fullscreen before closing on Escape/CloseWatcher", async () => {
  const doc = ensureFakeDom();
  installDomExtras(doc);
  const { MediaLightbox } = await import("../src/media-lightbox.tsx");

  const docListeners = new Map();
  const winListeners = new Map();
  const prevDocAdd = doc.addEventListener;
  const prevDocRemove = doc.removeEventListener;
  const prevWinAdd = globalThis.window.addEventListener;
  const prevWinRemove = globalThis.window.removeEventListener;
  const prevCloseWatcher = globalThis.window.CloseWatcher;
  const prevExitFs = doc.exitFullscreen;

  const addTo = (map, type, fn) => {
    if (!map.has(type)) map.set(type, new Set());
    map.get(type).add(fn);
  };
  const removeFrom = (map, type, fn) => {
    map.get(type)?.delete(fn);
  };
  doc.addEventListener = (type, fn) => addTo(docListeners, type, fn);
  doc.removeEventListener = (type, fn) => removeFrom(docListeners, type, fn);
  globalThis.window.addEventListener = (type, fn) => addTo(winListeners, type, fn);
  globalThis.window.removeEventListener = (type, fn) => removeFrom(winListeners, type, fn);

  const watchers = [];
  globalThis.window.CloseWatcher = class FakeCloseWatcher {
    constructor() {
      this.handlers = new Set();
      this.destroyed = false;
      watchers.push(this);
    }
    addEventListener(type, fn) {
      if (type === "close") this.handlers.add(fn);
    }
    fireClose() {
      if (this.destroyed) return;
      for (const fn of [...this.handlers]) fn({});
    }
    destroy() {
      this.destroyed = true;
      this.handlers.clear();
    }
  };

  let closeCalls = 0;
  let exitFsCalls = 0;
  let showModalCalls = 0;
  const baseCreateElement = doc.createElement;
  doc.createElement = (tag) => {
    const node = baseCreateElement(tag);
    if (tag.toLowerCase() === "dialog") {
      node.showModal = () => {
        showModalCalls += 1;
      };
      node.focus = () => {};
    }
    return node;
  };
  doc.exitFullscreen = async () => {
    exitFsCalls += 1;
    doc.fullscreenElement = null;
    for (const fn of [...(docListeners.get("fullscreenchange") ?? [])]) fn({});
  };

  const view = await renderTree(
    createElement(MediaLightbox, {
      open: true,
      items: [{ id: "vid1", kind: "video" }],
      index: 0,
      getKey: (item) => item.id,
      isImage: () => false,
      getItemLabel: () => "Video 1",
      headerInfo: createElement("strong", null, "Test Video"),
      renderStage: () => createElement("video", { id: "stage-vid", controls: true }),
      renderThumbnail: () => null,
      canPrevious: false,
      canNext: false,
      onMove: () => {},
      onSelect: () => {},
      onClose: () => {
        closeCalls += 1;
      },
    }),
  );

  try {
    assert.equal(showModalCalls, 0, "MediaLightbox must not call showModal() so fullscreen video never hits modal inert top-layer conflicts");
    const dialogs = findByTag(doc.body, "dialog");
    assert.equal(dialogs.length, 1);
    assert.equal(findByClass(dialogs[0], "photo-video-stage").length, 1, "video uses plain untransformed .photo-video-stage");
    assert.equal(findByClass(dialogs[0], "photo-transform").length, 0, "video must not mount react-zoom-pan-pinch TransformComponent");
    assert.equal(findByClass(dialogs[0], "photo-viewer-body").filter((n) => String(n.getAttribute("class") ?? "").includes("is-video")).length, 1);

    // Simulate entering native video fullscreen: first Back/CloseWatcher signal exits fullscreen ONLY (does not close lightbox).
    const vid = findByTag(dialogs[0], "video")[0];
    doc.fullscreenElement = vid;
    for (const fn of [...(docListeners.get("fullscreenchange") ?? [])]) fn({});
    const activeWatcher = watchers.find((w) => !w.destroyed);
    assert.ok(activeWatcher, "CloseWatcher should be armed");
    await view.flush(async () => {
      activeWatcher.fireClose();
    });
    assert.equal(exitFsCalls, 1, "CloseWatcher exits native fullscreen first");
    assert.equal(closeCalls, 0, "lightbox stays open when exiting native fullscreen");

    // A fresh watcher is re-armed for the next Back/Escape once outside fullscreen.
    const nextWatcher = watchers.find((w) => !w.destroyed);
    assert.ok(nextWatcher && nextWatcher !== activeWatcher, "fresh CloseWatcher should re-arm after fullscreen exit");
  } finally {
    await view.unmount();
    doc.fullscreenElement = null;
    doc.createElement = baseCreateElement;
    doc.addEventListener = prevDocAdd;
    doc.removeEventListener = prevDocRemove;
    doc.exitFullscreen = prevExitFs;
    globalThis.window.addEventListener = prevWinAdd;
    globalThis.window.removeEventListener = prevWinRemove;
    globalThis.window.CloseWatcher = prevCloseWatcher;
  }
});

function DismissableLayerHarness({ useDismissableLayer, open, isInside, onDismiss }) {
  useDismissableLayer(open, { isInside, onDismiss });
  return null;
}

test("useDismissableLayer closes app menus on capture pointerdown outside, Escape, fullscreenchange, popstate, and CloseWatcher", async () => {
  const doc = ensureFakeDom();
  installDomExtras(doc);
  const { useDismissableLayer } = await import("../src/use-dismissable-layer.ts");

  const docListeners = new Map();
  const winListeners = new Map();
  const prevDocAdd = doc.addEventListener;
  const prevDocRemove = doc.removeEventListener;
  const prevWinAdd = globalThis.window.addEventListener;
  const prevWinRemove = globalThis.window.removeEventListener;
  const prevCloseWatcher = globalThis.window.CloseWatcher;

  doc.addEventListener = (type, fn, capture) => {
    const key = `${type}:${Boolean(capture)}`;
    if (!docListeners.has(key)) docListeners.set(key, new Set());
    docListeners.get(key).add(fn);
  };
  doc.removeEventListener = (type, fn, capture) => {
    docListeners.get(`${type}:${Boolean(capture)}`)?.delete(fn);
  };
  globalThis.window.addEventListener = (type, fn) => {
    if (!winListeners.has(type)) winListeners.set(type, new Set());
    winListeners.get(type).add(fn);
  };
  globalThis.window.removeEventListener = (type, fn) => {
    winListeners.get(type)?.delete(fn);
  };

  let latestWatcher = null;
  globalThis.window.CloseWatcher = class FakeLayerWatcher {
    constructor() {
      this.handlers = new Set();
      latestWatcher = this;
    }
    addEventListener(type, fn) {
      if (type === "close") this.handlers.add(fn);
    }
    fireClose() {
      for (const fn of [...this.handlers]) fn({});
    }
    destroy() {
      this.handlers.clear();
    }
  };

  const insideNode = doc.createElement("div");
  const outsideNode = doc.createElement("video");
  let dismissCount = 0;
  const harnessProps = {
    useDismissableLayer,
    open: true,
    isInside: (target) => target === insideNode,
    onDismiss: () => {
      dismissCount += 1;
    },
  };

  try {
    // 1. Capture-phase pointerdown outside dismisses (even on <video>); inside does not.
    let v = await renderTree(createElement(DismissableLayerHarness, harnessProps));
    for (const fn of [...(docListeners.get("pointerdown:true") ?? [])]) fn({ target: insideNode });
    assert.equal(dismissCount, 0);
    for (const fn of [...(docListeners.get("pointerdown:true") ?? [])]) fn({ target: outsideNode });
    assert.equal(dismissCount, 1);
    await v.unmount();

    // 2. fullscreenchange dismisses any open app menu.
    v = await renderTree(createElement(DismissableLayerHarness, harnessProps));
    for (const fn of [...(docListeners.get("fullscreenchange:false") ?? [])]) fn({});
    assert.equal(dismissCount, 2);
    await v.unmount();

    // 3. popstate (Android Back history navigation) dismisses.
    v = await renderTree(createElement(DismissableLayerHarness, harnessProps));
    for (const fn of [...(winListeners.get("popstate") ?? [])]) fn({});
    assert.equal(dismissCount, 3);
    await v.unmount();

    // 4. CloseWatcher (Android Back) dismisses cleanly.
    v = await renderTree(createElement(DismissableLayerHarness, harnessProps));
    assert.ok(latestWatcher);
    latestWatcher.fireClose();
    assert.equal(dismissCount, 4);
    await v.unmount();

    // 5. Capture-phase Escape stops propagation and dismisses.
    v = await renderTree(createElement(DismissableLayerHarness, harnessProps));
    let stopped = false;
    let prevented = false;
    for (const fn of [...(docListeners.get("keydown:true") ?? [])]) {
      fn({
        key: "Escape",
        stopPropagation() {
          stopped = true;
        },
        preventDefault() {
          prevented = true;
        },
      });
    }
    assert.equal(stopped, true);
    assert.equal(prevented, true);
    assert.equal(dismissCount, 5);
    await v.unmount();
  } finally {
    doc.addEventListener = prevDocAdd;
    doc.removeEventListener = prevDocRemove;
    globalThis.window.addEventListener = prevWinAdd;
    globalThis.window.removeEventListener = prevWinRemove;
    globalThis.window.CloseWatcher = prevCloseWatcher;
  }
});

test("MediaCard avoids error flash when unpeeked cached image asset becomes available and clears errors on Retry", async () => {
  clearDecodedImageCache();
  const { WECHAT_MESSAGE_TYPE } = await import("@agent-wechat/shared");
  const { MediaCard } = await import("../src/media.tsx");

  const asset = {
    id: "img-asset-1",
    accountId: "acc1",
    messageId: "msg-img-1",
    kind: "image",
    variant: "standard",
    actualVariant: "standard",
    state: "available",
    contentType: "image/jpeg",
    byteLength: 4096,
    sha256: "sha-img-1",
    filename: "photo.jpg",
    retryable: true,
    autoDownloadAllowed: true,
    jobId: null,
  };
  let snapshot = { loaded: false, assets: [], jobs: {}, error: "" };
  const listeners = new Set();
  const emit = (next) => {
    snapshot = next;
    for (const fn of listeners) fn();
  };
  const pendingAcquires = [];
  let cached;
  const sessionSnapshot = { opening: false };
  const model = {
    subscribe: (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    snapshot: () => snapshot,
    load: async () => {},
    ensure: () => {},
    working: () => false,
    retrieve: async () => {},
  };
  const connection = {
    session: { subscribe: () => () => {}, snapshot: () => sessionSnapshot },
    incomingMedia: {
      get: () => model,
      previews: {
        peek: () => cached,
        acquire: () => {
          let resolve;
          let reject;
          const ready = new Promise((res, rej) => {
            resolve = res;
            reject = rej;
          });
          pendingAcquires.push({ resolve, reject });
          return { ready, release() {} };
        },
      },
    },
    mediaOutbox: () => ({ subscribe: () => () => {}, sentPreview: () => undefined }),
  };
  const message = {
    id: "msg-img-1",
    accountId: "acc1",
    threadId: "sim_mei",
    type: WECHAT_MESSAGE_TYPE.IMAGE,
    appMessageType: null,
  };

  const view = await renderTree(createElement(MediaCard, { message, connection }));
  assert.equal(findByClass(view.container, "media-frame-error").length, 0);
  assert.equal(findByClass(view.container, "is-loading").length, 1);

  // Assets finish loading on the hub, but preview blob is still unpeeked and in-flight:
  // must remain in loading state with zero transient error flash.
  await view.flush(async () => {
    emit({ loaded: true, assets: [asset], jobs: {}, error: "" });
  });
  assert.equal(pendingAcquires.length, 1);
  assert.equal(findByClass(view.container, "media-frame-error").length, 0);
  assert.equal(findByClass(view.container, "is-loading").length, 1);

  // Acquire fails -> shows error with Retry button.
  await view.flush(async () => {
    pendingAcquires[0].reject(new Error("preview fetch failed"));
    await Promise.resolve();
  });
  assert.equal(findByClass(view.container, "media-frame-error").length, 1);
  const retryBtn = findByClass(view.container, "media-frame-retry")[0];
  assert.ok(retryBtn);

  // Clicking Retry immediately clears error back to loading while the second acquire is pending.
  await view.flush(async () => {
    clickNode(retryBtn);
  });
  assert.equal(pendingAcquires.length, 2);
  assert.equal(findByClass(view.container, "media-frame-error").length, 0);
  assert.equal(findByClass(view.container, "is-loading").length, 1);

  // Second acquire resolves -> renders the image.
  await view.flush(async () => {
    cached = { url: "blob:retried-photo-1" };
    pendingAcquires[1].resolve(cached);
    await Promise.resolve();
  });
  const img = findByTag(view.container, "img")[0];
  assert.ok(img);
  assert.equal(img.getAttribute("src"), "blob:retried-photo-1");
  await view.unmount();
});
