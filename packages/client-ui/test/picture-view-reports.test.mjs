// What photos in the chat, in the viewer and in a forwarded chat history tell the hub about
// who is looking at them.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { ensureFakeDom, mountHook } from "./fixtures/react-dom-harness.mjs";

registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith(".css")) return { format: "module", shortCircuit: true, source: "export {};" };
    if (!url.endsWith(".tsx")) return nextLoad(url, context);
    const source = ts.transpileModule(readFileSync(fileURLToPath(url), "utf8"), {
      compilerOptions: { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
    }).outputText;
    return { format: "module", shortCircuit: true, source };
  },
});

const observers = new Set();
globalThis.IntersectionObserver = class {
  constructor(callback) {
    this.callback = callback;
  }
  observe(target) {
    this.target = target;
    observers.add(this);
  }
  unobserve() {}
  disconnect() {
    observers.delete(this);
  }
};
const dom = ensureFakeDom();
dom.head = dom.createElement("head");
dom.getElementsByTagName = () => [dom.head];
Object.getPrototypeOf(dom.body).querySelector ??= () => null;
globalThis.addEventListener ??= () => {};
globalThis.removeEventListener ??= () => {};
const { createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { MediaInbox } = await import("../src/media-inbox.ts");
const { MediaCard } = await import("../src/media.tsx");
const { MediaCollageMessage } = await import("../src/media-collage.tsx");
const { ChatHistoryViewer } = await import("../src/chat-history-viewer.tsx");
const { NativeApiError, WECHAT_MESSAGE_TYPE } = await import("@agent-wechat/shared");

const photo = (id) => ({ id, accountId: "a", threadId: "t", type: WECHAT_MESSAGE_TYPE.IMAGE, direction: "incoming", createdAt: 0 });
/** Copies the hub has already queued by itself. */
const hubQueued = { retryable: false, jobId: "automatic" };

/** Renders `view(connection)`, whose pictures' downloads stay queued, and records each request. */
async function mount(t, view, { copy = {}, listed = Promise.resolve(), transfer = () => {} } = {}) {
  const asked = [];
  const copies = (messageId, variants) => ({
    items: variants.map((variant) => ({
      id: `${messageId} ${variant}`,
      accountId: "a",
      messageId,
      kind: "image",
      variant,
      state: "pending",
      retryable: true,
      autoDownloadAllowed: true,
      ...copy,
    })),
  });
  const request = async (_account, input, seen) => {
    asked.push([input.assetId, seen]);
    transfer();
    return { id: input.assetId, state: "queued" };
  };
  const list = async (id, variants) => {
    await listed;
    return copies(id, variants);
  };
  const inbox = new MediaInbox({
    mediaAssets: (_account, id) => list(id, ["thumbnail", "standard"]),
    mediaAssetsBatch: async (_account, ids) => ({
      items: await Promise.all(ids.map(async (id) => ({ messageId: id, assets: (await list(id, ["thumbnail", "standard"])).items, error: null }))),
    }),
    chatHistoryItemMedia: (_account, _message, item) => list(item, ["thumbnail", "original"]),
    transferMedia: request,
    transferChatHistoryItemMedia: (account, _item, input, seen) => request(account, input, seen),
    job: async (_account, id) => ({ id, state: "queued" }),
  });
  const session = { opening: false };
  const never = () => () => {};
  const connection = {
    session: { subscribe: never, snapshot: () => session },
    incomingMedia: inbox,
    mediaOutbox: () => ({ subscribe: never, sentPreview: () => undefined }),
    avatars: { subscribeKey: never, get: () => undefined, show: never, ensure() {} },
  };
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const host = await mountHook(() => null, {});
  t.after(async () => {
    await host.flush(async () => root.unmount());
    await host.unmount();
    inbox.close();
  });
  await host.flush(async () => root.render(view(connection)));
  const settle = () => host.flush(() => new Promise((done) => setTimeout(done, 40)));
  /** Moves the elements `which` accepts, or all, into or out of view. */
  const scroll = async (isIntersecting, which = () => true) => {
    await host.flush(async () => {
      for (const observer of [...observers].filter((one) => which(one.target))) observer.callback([{ isIntersecting, target: observer.target }], observer);
    });
    await settle();
  };
  return { asked, scroll, settle, act: host.flush, container };
}
const card = (message, props) => (connection) => createElement(MediaCard, { message, connection, ...props });
const both = (id, view) => [
  [`${id} thumbnail`, view],
  [`${id} standard`, view],
];

test("a photo in the chat is reported each time it comes on screen", async (t) => {
  const { asked, scroll } = await mount(t, card(photo("m")));
  await scroll(false);
  assert.deepEqual(asked, []);
  await scroll(true);
  assert.deepEqual(asked.splice(0), both("m", "screen"));
  await scroll(false);
  assert.deepEqual(asked, []);
  await scroll(true);
  assert.deepEqual(asked, both("m", "screen"));
});

test("a photo scrolled past before its copies were listed is reported when it comes back", async (t) => {
  let list;
  const { asked, scroll, settle } = await mount(t, card(photo("m")), { copy: hubQueued, listed: new Promise((resolve) => (list = resolve)) });
  await scroll(true);
  await scroll(false);
  list();
  await settle();
  assert.deepEqual(asked, []);
  await scroll(true);
  assert.deepEqual(asked, both("m", "screen"));
});

test("a photo refused by a full queue is asked for when it comes back on screen", async (t) => {
  let full = true;
  const { asked, scroll } = await mount(t, card(photo("m")), {
    transfer: () => {
      if (full) throw new NativeApiError(503, "media_queue_full", true);
    },
  });
  await scroll(true);
  assert.deepEqual(asked.splice(0), both("m", "screen"));
  await scroll(false);
  full = false;
  await scroll(true);
  assert.deepEqual(asked, both("m", "screen"));
});

test("a photo in the viewer is reported as open", async (t) => {
  const { asked, settle } = await mount(t, card(photo("m"), { viewer: true }));
  await settle();
  assert.deepEqual(asked, both("m", "open"));
});

test("a sticker's copies wait their turn as before", async (t) => {
  const { asked, scroll } = await mount(t, card({ ...photo("m"), type: WECHAT_MESSAGE_TYPE.STICKER }));
  for (const onScreen of [true, false, true]) await scroll(onScreen);
  assert.deepEqual(asked, [["m thumbnail", undefined]]);
});

test("each photo of a set is reported when it comes on screen itself", async (t) => {
  const messages = ["m1", "m2"].map(photo);
  const view = (connection) => createElement(MediaCollageMessage, { messages, groupId: "g", connection, name: () => "" });
  const { asked, scroll } = await mount(t, view, { copy: hubQueued });
  // The set and its first photo come into view, the second photo is still below.
  await scroll(true, (target) => target.getAttribute?.("data-message-id") !== "m2");
  assert.deepEqual(asked.splice(0), both("m1", "screen"));
  await scroll(true, (target) => target.getAttribute?.("data-message-id") === "m2");
  assert.deepEqual(asked, both("m2", "screen"));
});

test("a photo in a forwarded chat history is reported on screen, and as open once opened", async (t) => {
  const history = { title: "", truncated: false, items: [{ id: "4", kind: "image", sentAt: "2026-01-01T00:00:00Z", senderName: "A" }] };
  const view = (connection) => createElement(ChatHistoryViewer, { message: photo("m"), history, connection, close() {} });
  const { asked, scroll, settle, act, container } = await mount(t, view, { copy: hubQueued });
  await scroll(true);
  assert.deepEqual(asked.splice(0), [["4 thumbnail", "screen"]]);
  const find = (node) =>
    node.getAttribute?.("class") === "chat-history-thumb" || node.className === "chat-history-thumb" ? node : node.childNodes?.map(find).find(Boolean);
  const button = find(container) ?? find(document.body);
  const props = Object.keys(button).find((key) => key.startsWith("__reactProps$"));
  await act(async () => button[props].onClick());
  await settle();
  assert.deepEqual(
    new Set(asked.map(String)),
    new Set(["4 original,open", "4 thumbnail,open"]),
    "the full copy the hub had queued is reported, not asked for again",
  );
});
