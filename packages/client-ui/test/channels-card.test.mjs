import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { channelsVideoSourceLine, channelsVideoTitle, formatChannelsDuration } from "../src/channels-card-helpers.ts";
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

function collectText(node) {
  if (!node) return "";
  if (node.nodeType === 3) return String(node.nodeValue ?? node._text ?? "");
  if (node.childNodes?.length) return node.childNodes.map((child) => collectText(child)).join("");
  return typeof node._text === "string" ? node._text : "";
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
  const baseCreateElement = doc.createElement;
  doc.createElement = (tag) => {
    const node = baseCreateElement(tag);
    if (tag.toLowerCase() === "dialog") {
      node.showModal = () => {};
      node.close = () => {};
    }
    return node;
  };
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
  return {
    doc,
    restore() {
      doc.createElement = baseCreateElement;
    },
  };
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

test("formatChannelsDuration formats positive durations as m:ss and hides invalid values", () => {
  assert.equal(formatChannelsDuration(undefined), undefined);
  assert.equal(formatChannelsDuration(null), undefined);
  assert.equal(formatChannelsDuration(0), undefined);
  assert.equal(formatChannelsDuration(-5), undefined);
  assert.equal(formatChannelsDuration(0.4), undefined);
  assert.equal(formatChannelsDuration(9), "0:09");
  assert.equal(formatChannelsDuration(96), "1:36");
  assert.equal(formatChannelsDuration(96.8), "1:36");
  assert.equal(formatChannelsDuration(3661), "61:01");
});

test("channelsVideoTitle prefers trimmed title, then publisher, then fallback", () => {
  assert.equal(channelsVideoTitle("  Coastal Fog  ", "Field Notes", "WeChat Channels"), "Coastal Fog");
  assert.equal(channelsVideoTitle("   ", "Field Notes", "WeChat Channels"), "Field Notes");
  assert.equal(channelsVideoTitle("", " ", "WeChat Channels"), "WeChat Channels");
  assert.equal(channelsVideoTitle(null, undefined, "WeChat Channels"), "WeChat Channels");
});

test("channelsVideoSourceLine puts duration in footer only when non-playable", () => {
  assert.equal(channelsVideoSourceLine("WeChat Channels", "Studio", "1:36", true), "WeChat Channels · Studio");
  assert.equal(channelsVideoSourceLine("WeChat Channels", "Studio", "1:36", false), "WeChat Channels · Studio · 1:36");
  assert.equal(channelsVideoSourceLine("WeChat Channels", null, "1:36", false), "WeChat Channels · 1:36");
  assert.equal(channelsVideoSourceLine("WeChat Channels", "  ", undefined, false), "WeChat Channels");
});

const STABLE_SESSION_SNAPSHOT = { opening: false };

function makeMessageSource({ coverState = "loaded", playable = true, onOpen } = {}) {
  let resolveCover;
  let retrieveCalls = 0;
  const listeners = new Set();
  const thumbAsset = {
    id: "ch-thumb-1",
    accountId: "acc1",
    messageId: "msg1",
    kind: "image",
    variant: "thumbnail",
    actualVariant: coverState === "failed" ? null : "thumbnail",
    state: coverState === "failed" ? "failed" : "available",
    autoDownloadAllowed: true,
    retryable: true,
    sha256: "a".repeat(64),
  };
  const videoAsset = {
    id: "ch-vid-1",
    accountId: "acc1",
    messageId: "msg1",
    kind: "video",
    variant: "normal",
    actualVariant: "normal",
    state: "available",
    contentType: "video/mp4",
    filename: "coastal-fog.mp4",
  };
  let snap = {
    loaded: coverState !== "loading",
    assets: playable ? [thumbAsset, videoAsset] : [thumbAsset],
    jobs: {},
    error: "",
  };
  const model = {
    subscribe: (fn) => {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    snapshot: () => snap,
    load: async () => {},
    ensure: () => {},
    working: () => false,
    retrieve: async () => {
      retrieveCalls += 1;
    },
  };
  const connection = {
    desktopId: "local",
    session: { subscribe: () => () => {}, snapshot: () => STABLE_SESSION_SNAPSHOT, client: {} },
    incomingMedia: {
      get: () => model,
      previews: {
        peek: () => (coverState === "loaded" ? { url: "blob:msg-cover" } : undefined),
        acquire: () => ({
          ready:
            coverState === "loading"
              ? new Promise((r) => {
                  resolveCover = r;
                })
              : coverState === "failed"
                ? Promise.reject(new Error("cover load failed"))
                : Promise.resolve({ url: "blob:msg-cover" }),
          release() {},
        }),
      },
    },
  };
  return {
    source: {
      kind: "message",
      connection,
      message: {
        id: "msg1",
        accountId: "acc1",
        type: 49,
        appMessageType: 51,
        link: { description: "Morning fog over the coast", sourceName: "Coastal Trails", durationSeconds: 96 },
      },
      onOpen,
    },
    getRetrieveCalls: () => retrieveCalls,
    resolveLoading: () => {
      snap = { ...snap, loaded: true };
      for (const fn of listeners) fn();
      resolveCover?.({ url: "blob:msg-cover" });
    },
  };
}

function makeMomentSource({ coverState = "loaded", playable = true, live = false, onOpen } = {}) {
  let acquireCalls = 0;
  let resolveCover;
  const connection = {
    desktopId: "local",
    session: { subscribe: () => () => {}, snapshot: () => STABLE_SESSION_SNAPSHOT, client: {} },
    momentMedia: {
      peek: () => (coverState === "loaded" ? { url: "blob:moment-cover" } : undefined),
      acquire: () => {
        acquireCalls += 1;
        return {
          ready:
            coverState === "loading"
              ? new Promise((r) => {
                  resolveCover = r;
                })
              : coverState === "failed" && acquireCalls === 1
                ? Promise.reject(new Error("moment cover failed"))
                : Promise.resolve({ url: "blob:moment-cover" }),
          release() {},
        };
      },
    },
  };
  return {
    source: {
      kind: "moment",
      connection,
      account: "acc1",
      post: {
        id: "9001",
        kind: live ? "channels_live" : "channels",
        media: live ? [] : [{ index: 0, kind: "video", durationSeconds: 96, full: playable }],
        share: {
          kind: live ? "channels_live" : "channels",
          title: live ? "Late-night studio session" : "Morning fog over the coast",
          source: live ? "Studio Acoustic" : "Coastal Trails",
          liveStatus: live ? "live" : null,
          url: null,
        },
      },
      onOpen,
    },
    getAcquireCalls: () => acquireCalls,
    resolveLoading: () => resolveCover?.({ url: "blob:moment-cover" }),
  };
}

function makeFavoriteSource({ coverState = "loaded", playable = true, live = false, onOpen } = {}) {
  let ticketCalls = 0;
  let resolveTicket;
  const connection = {
    endpoint: "https://hub.example:6174",
    session: {
      subscribe: () => () => {},
      snapshot: () => STABLE_SESSION_SNAPSHOT,
      client: {
        baseUrl: new URL("https://hub.example:6174/"),
        createMediaTicket: () => {
          ticketCalls += 1;
          if (coverState === "loading") {
            return new Promise((r) => {
              resolveTicket = r;
            });
          }
          if (coverState === "failed" && ticketCalls === 1) {
            return Promise.reject(new Error("fav cover failed"));
          }
          return Promise.resolve({
            ticket: `tk_${ticketCalls}`,
            url: `/v1/accounts/acc1/favorites/16/channels/content?variant=thumb&ticket=tk_${ticketCalls}`,
            expiresAt: "2026-12-10T18:00:00Z",
          });
        },
      },
    },
  };
  return {
    source: {
      kind: "favorite",
      connection,
      account: "acc1",
      favorite: {
        id: 16,
        type: "channels",
        title: "Coastal Trails's video",
        description: null,
        channels: live
          ? {
              kind: "live",
              objectId: "142",
              author: "Studio Acoustic",
              description: "Late-night studio session",
              durationSeconds: null,
              width: null,
              height: null,
              liveStatus: "ended",
              hasCover: false,
              playable: false,
            }
          : {
              kind: "video",
              objectId: "142",
              author: "Coastal Trails",
              description: "Morning fog over the coast",
              durationSeconds: 96,
              width: 720,
              height: 1280,
              liveStatus: null,
              hasCover: true,
              playable,
            },
      },
      onOpen,
    },
    getTicketCalls: () => ticketCalls,
    resolveLoading: () =>
      resolveTicket?.({
        ticket: "tk_loaded",
        url: "/v1/accounts/acc1/favorites/16/channels/content?variant=thumb&ticket=tk_loaded",
        expiresAt: "2026-12-10T18:00:00Z",
      }),
  };
}

test("ChannelsCard renders identical loading, loaded, cover-failed retry, unavailable, and live states across Chat, Moments, and Favorites", async () => {
  const dom = installVisibleDom();
  try {
    const { ChannelsCard } = await import("../src/channels-card.tsx");

    // 1. Loading state: all three show dark MediaFrame shimmer + spinner and hide play/duration badges.
    for (const [label, factory] of [
      ["message", () => makeMessageSource({ coverState: "loading", playable: true })],
      ["moment", () => makeMomentSource({ coverState: "loading", playable: true })],
      ["favorite", () => makeFavoriteSource({ coverState: "loading", playable: true })],
    ]) {
      const { source } = factory();
      const view = await renderTree(createElement(ChannelsCard, { source }));
      assert.equal(findByClass(view.container, "channels-video-card").length, 1, `${label}: channels-video-card`);
      assert.equal(findByClass(view.container, "media-frame-shimmer").length, 1, `${label}: shimmer`);
      assert.equal(findByClass(view.container, "media-frame-spinner").length, 1, `${label}: spinner`);
      assert.equal(findByClass(view.container, "shared-link-play").length, 0, `${label}: no play badge while loading`);
      assert.equal(findByClass(view.container, "shared-link-duration").length, 0, `${label}: no duration badge while loading`);
      await view.unmount();
    }

    // 2. Loaded playable state: all three render identical cover, play badge, 1:36 duration, source line, and open playback.
    for (const [label, factory] of [
      ["message", () => makeMessageSource({ coverState: "loaded", playable: true })],
      ["moment", () => makeMomentSource({ coverState: "loaded", playable: true })],
      ["favorite", () => makeFavoriteSource({ coverState: "loaded", playable: true })],
    ]) {
      let opened = 0;
      const { source } = factory();
      source.onOpen = () => {
        opened += 1;
      };
      const view = await renderTree(createElement(ChannelsCard, { source }));
      const cardBtn = findByTag(view.container, "button")[0];
      assert.ok(cardBtn, `${label}: clickable card button`);
      assert.equal(findByTag(view.container, "img").length, 1, `${label}: cover img`);
      assert.equal(findByClass(view.container, "shared-link-play").length, 1, `${label}: play badge`);
      assert.equal(collectText(findByClass(view.container, "shared-link-duration")[0]), "1:36", `${label}: duration`);
      assert.equal(collectText(findByClass(view.container, "shared-link-source")[0]), "WeChat Channels · Coastal Trails", `${label}: source line`);
      await view.flush(async () => clickNode(cardBtn));
      assert.equal(opened, 1, `${label}: clicking opens playback`);
      await view.unmount();
    }

    // 3. Cover-failed non-playable state: all three show failed icon + Retry button and clicking Retry triggers re-fetch.
    const msgFailed = makeMessageSource({ coverState: "failed", playable: false });
    const msgFailView = await renderTree(createElement(ChannelsCard, { source: msgFailed.source }));
    assert.equal(findByClass(msgFailView.container, "shared-link-art-failed").length, 1);
    await msgFailView.flush(async () => clickNode(findByClass(msgFailView.container, "shared-link-retry")[0]));
    assert.equal(msgFailed.getRetrieveCalls(), 1);
    await msgFailView.unmount();

    const momentFailed = makeMomentSource({ coverState: "failed", playable: false });
    const momentFailView = await renderTree(createElement(ChannelsCard, { source: momentFailed.source }));
    assert.equal(findByClass(momentFailView.container, "shared-link-art-failed").length, 1);
    await momentFailView.flush(async () => clickNode(findByClass(momentFailView.container, "shared-link-retry")[0]));
    assert.equal(momentFailed.getAcquireCalls(), 2);
    assert.equal(findByTag(momentFailView.container, "img").length, 1);
    await momentFailView.unmount();

    const favFailed = makeFavoriteSource({ coverState: "failed", playable: false });
    const favFailView = await renderTree(createElement(ChannelsCard, { source: favFailed.source }));
    assert.equal(findByClass(favFailView.container, "shared-link-art-failed").length, 1);
    await favFailView.flush(async () => clickNode(findByClass(favFailView.container, "shared-link-retry")[0]));
    assert.equal(favFailed.getTicketCalls(), 2);
    assert.equal(findByTag(favFailView.container, "img").length, 1);
    await favFailView.unmount();

    // 4. Unavailable state: all three render non-clickable `.is-unavailable` with duration in source line + "View in WeChat".
    for (const [label, factory] of [
      ["message", () => makeMessageSource({ coverState: "loaded", playable: false })],
      ["moment", () => makeMomentSource({ coverState: "loaded", playable: false })],
      ["favorite", () => makeFavoriteSource({ coverState: "loaded", playable: false })],
    ]) {
      const { source } = factory();
      const view = await renderTree(createElement(ChannelsCard, { source }));
      assert.equal(findByClass(view.container, "is-unavailable").length, 1, `${label}: unavailable class`);
      assert.equal(findByClass(view.container, "shared-link-play").length, 0, `${label}: no play badge`);
      assert.equal(collectText(findByClass(view.container, "shared-link-unavailable")[0]), "View in WeChat", `${label}: View in WeChat`);
      assert.match(collectText(findByClass(view.container, "shared-link-source")[0]), /WeChat Channels · Coastal Trails · 1:36/, `${label}: footer duration`);
      await view.unmount();
    }

    // 5. Live state: Moments (live) shows green dot, Favorites (ended) hides dot; both use ChannelsLiveCard.
    const momentLive = await renderTree(createElement(ChannelsCard, { source: makeMomentSource({ live: true }).source }));
    assert.equal(findByClass(momentLive.container, "summary-channels-live").length, 1);
    assert.equal(findByClass(momentLive.container, "summary-live-dot").length, 1);
    await momentLive.unmount();

    const favLive = await renderTree(createElement(ChannelsCard, { source: makeFavoriteSource({ live: true }).source }));
    assert.equal(findByClass(favLive.container, "summary-channels-live").length, 1);
    assert.equal(findByClass(favLive.container, "summary-live-dot").length, 0);
    await favLive.unmount();

    // 6. Built-in MediaLightbox + StreamingVideo + Download + Full screen when no external opener is provided.
    const favOpen = makeFavoriteSource({ coverState: "loaded", playable: true });
    const favView = await renderTree(createElement(ChannelsCard, { source: favOpen.source, showActionsBar: true }));
    await favView.flush(async () => clickNode(findByClass(favView.container, "channels-video-card")[0]));
    const dialog = findByTag(dom.doc.body, "dialog")[0];
    assert.ok(dialog, "MediaLightbox dialog should open");
    assert.equal(findByClass(dialog, "media-download-button").length, 1);
    await favView.unmount();
    // 7. Chat message asset-lookup failure (`media.error`) surfaces cover Retry and reloads model.
    let msgReloadCalls = 0;
    const errSnap = { loaded: true, assets: [], jobs: {}, error: "Temporary network error" };
    const msgLoadFailed = {
      kind: "message",
      connection: {
        desktopId: "local",
        session: { subscribe: () => () => {}, snapshot: () => STABLE_SESSION_SNAPSHOT, client: {} },
        incomingMedia: {
          get: () => ({
            subscribe: () => () => {},
            snapshot: () => errSnap,
            load(force) {
              if (force) msgReloadCalls += 1;
              return Promise.resolve();
            },
            ensure() {},
            retrieve() {},
            working: () => false,
          }),
          previews: { peek: () => undefined, acquire: () => ({ ready: Promise.resolve({ url: "" }), release() {} }) },
        },
      },
      message: {
        id: "msg-err",
        accountId: "acc1",
        type: 49,
        appMessageType: 51,
        link: { description: "Transient media error", sourceName: "Coastal Trails", durationSeconds: 42 },
      },
    };
    const msgErrView = await renderTree(createElement(ChannelsCard, { source: msgLoadFailed }));
    assert.equal(findByClass(msgErrView.container, "shared-link-art-failed").length, 1);
    assert.equal(findByClass(msgErrView.container, "shared-link-retry").length, 1);
    await msgErrView.flush(async () => clickNode(findByClass(msgErrView.container, "shared-link-retry")[0]));
    assert.equal(msgReloadCalls, 1);
    await msgErrView.unmount();
  } finally {
    dom.restore();
  }
});
