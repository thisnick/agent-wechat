import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { NativeApiError } from "@agent-wechat/shared";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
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

const { MomentCardMenu } = await import("../src/moments/moment-card-menu.tsx");
const { FavoriteDetail } = await import("../src/favorites/favorite-detail.tsx");
const { FavoriteSidebarRow } = await import("../src/favorites/favorite-sidebar-row.tsx");

function findAll(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) findAll(child, predicate, out);
  return out;
}

function textOf(node) {
  return String(node?.textContent ?? "");
}

function isDisabled(node) {
  return Boolean(node?.disabled || node?.getAttribute?.("disabled") !== null);
}

function triggerClick(node) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const props = propsKey ? node[propsKey] : null;
  if (props?.disabled) return;
  props?.onClick?.({ preventDefault() {}, stopPropagation() {}, currentTarget: node, target: node });
}

function classOf(node) {
  return String(node?.getAttribute?.("class") ?? node?.className ?? "");
}

function setupDom(t) {
  const doc = ensureFakeDom();
  doc.createElementNS ??= (_ns, tag) => doc.createElement(tag);
  doc.addEventListener ??= () => {};
  doc.removeEventListener ??= () => {};
  globalThis.window ??= {};
  globalThis.window.addEventListener ??= () => {};
  globalThis.window.removeEventListener ??= () => {};
  globalThis.IntersectionObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
    container.parentNode?.removeChild(container);
  });
  return { doc, container, root };
}

test("MomentCardMenu shows Pin/Unpin only on own posts and disables on 403 permission denial", async (t) => {
  const { container, root } = setupDom(t);

  const noop = () => {};
  const baseProps = {
    mode: "feed",
    isOwnPost: true,
    pinned: false,
    pinPending: false,
    pinPermissionDenied: false,
    downloadAction: null,
    downloadingMedia: false,
    open: true,
    onToggleOpen: noop,
    onClose: noop,
    onViewDetail: noop,
    onTogglePin: noop,
    onDownloadMedia: noop,
    onDelete: noop,
  };

  await act(async () => root.render(createElement(MomentCardMenu, baseProps)));
  const itemsOwnUnpinned = findAll(container, (n) => n.getAttribute?.("role") === "menuitem").map((n) => textOf(n).trim());
  assert.ok(itemsOwnUnpinned.includes("Pin to album"), `got ${itemsOwnUnpinned}`);

  await act(async () => root.render(createElement(MomentCardMenu, { ...baseProps, pinned: true, pinPermissionDenied: true })));
  const pinBtn = findAll(container, (n) => n.getAttribute?.("role") === "menuitem").find((n) => textOf(n).includes("Unpin from album"));
  assert.ok(pinBtn);
  assert.equal(isDisabled(pinBtn), true);

  await act(async () => root.render(createElement(MomentCardMenu, { ...baseProps, isOwnPost: false, pinned: true })));
  const itemsFriend = findAll(container, (n) => n.getAttribute?.("role") === "menuitem").map((n) => textOf(n).trim());
  assert.equal(
    itemsFriend.some((label) => /pin/i.test(label)),
    false,
    `friend post must omit pin controls: ${itemsFriend}`,
  );
});

test("FavoriteSidebarRow shows star icon only when starred === true, never for false or null", async (t) => {
  const { container, root } = setupDom(t);

  const makeItem = (starred) => ({
    id: 1,
    type: "note",
    typeCode: 18,
    title: "Packing list",
    description: "Tent",
    starred,
    tags: [],
    source: { from: null, chat: null, sourceId: null },
    createdAt: 1_700_000_000,
    updatedAt: 1_700_000_000,
    status: "complete",
  });
  const baseProps = {
    connection: { favoriteMedia: { subscribeInvalidation: () => () => {} } },
    here: { server: "s", account: "a" },
    detail: undefined,
    selected: false,
    ensureDetail: () => {},
    onSelect: () => {},
  };

  for (const [starred, expectedCount] of [
    [true, 1],
    [false, 0],
    [null, 0],
  ]) {
    await act(async () => root.render(createElement(FavoriteSidebarRow, { ...baseProps, item: makeItem(starred) })));
    const stars = findAll(container, (n) => classOf(n).includes("fav-row-star"));
    assert.equal(stars.length, expectedCount, `starred=${starred}`);
  }
});

test("FavoriteDetail handles starred: null honestly, toggles star separately, and surfaces 403 / uncertain errors", async (t) => {
  const { container, root } = setupDom(t);

  const calls = [];
  let mode = "ok";
  const makeDetail = (starred) => ({
    id: 42,
    type: "text",
    typeCode: 1,
    title: null,
    description: "Important note",
    starred,
    tags: [],
    source: { from: null, chat: null, sourceId: null },
    createdAt: 1_700_000_000,
    updatedAt: 1_700_000_000,
    status: "complete",
    link: null,
    location: null,
    dataItems: [],
    chatHistory: null,
  });

  const renderDetail = async (starred) => {
    const detail = makeDetail(starred);
    const favorites = {
      items: [detail],
      tags: [],
      detailsById: { 42: detail },
      activeDetail: detail,
      detailLoading: false,
      detailError: null,
      securityCheckRequired: false,
      notice: null,
      clearNotice: () => {},
      retry: () => {},
      setFavoriteStarred: async (id, next) => {
        calls.push([id, next]);
        if (mode === "uncertain") throw new NativeApiError(504, "favorite_change_uncertain");
        if (mode === "forbidden") throw new NativeApiError(403, "forbidden");
        return { id, starred: next, tags: [], profileError: null };
      },
      updateItemTags: async () => ({ id: 42, tags: [], profileError: null }),
      deleteFavorite: async () => ({ id: 42, outcome: "applied", serviceCode: null, profileError: null }),
    };
    await act(async () =>
      root.render(
        createElement(FavoriteDetail, {
          connection: {},
          here: { server: "s", account: "a" },
          favoriteId: 42,
          favorites,
        }),
      ),
    );
  };

  // Unknown star state renders neutral Star (aria-pressed=false) + info note trigger.
  await renderDetail(null);
  const starBtn = findAll(container, (n) => classOf(n).includes("fav-star-btn"))[0];
  assert.ok(starBtn);
  assert.equal(starBtn.getAttribute("aria-pressed"), "false");
  assert.equal(textOf(starBtn).trim(), "Star");
  assert.equal(findAll(container, (n) => classOf(n).includes("fav-star-unknown-note")).length, 1);

  // Clicking Star sends { starred: true } (not tags).
  await act(async () => {
    triggerClick(starBtn);
    await Promise.resolve();
  });
  assert.deepEqual(calls, [[42, true]]);

  // Uncertain error surfaces alert without retrying.
  mode = "uncertain";
  await renderDetail(true);
  const starredBtn = findAll(container, (n) => classOf(n).includes("fav-star-btn"))[0];
  assert.equal(starredBtn.getAttribute("aria-pressed"), "true");
  assert.equal(textOf(starredBtn).trim(), "Starred");
  assert.equal(findAll(container, (n) => classOf(n).includes("fav-star-unknown-note")).length, 0);

  await act(async () => {
    triggerClick(starredBtn);
    await Promise.resolve();
  });
  assert.deepEqual(calls, [
    [42, true],
    [42, false],
  ]);
  const errBanner = findAll(container, (n) => classOf(n).includes("fav-star-error"))[0];
  assert.ok(errBanner, "shows inline error banner on favorite_change_uncertain");

  // 403 permission refused disables the button cleanly.
  mode = "forbidden";
  await act(async () => {
    triggerClick(starredBtn);
    await Promise.resolve();
  });
  const afterForbidden = findAll(container, (n) => classOf(n).includes("fav-star-btn"))[0];
  assert.equal(isDisabled(afterForbidden), true);
});
