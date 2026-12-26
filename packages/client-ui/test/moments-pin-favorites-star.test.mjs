import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { NativeApiError } from "@agent-wechat/shared";
import { act, createElement, useCallback, useRef } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { ensureFakeDom, mountHook } from "./fixtures/react-dom-harness.mjs";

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
const { useAlbumScrollAnchor, useMomentsList } = await import("../src/moments/use-moments-data.ts");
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
        if (mode === "uncertain") throw new NativeApiError(502, "favorite_change_uncertain");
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

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makePost(id, createdAt, pinned = false, text = `Post ${id}`) {
  return {
    id,
    author: "wxid_self",
    authorName: "Self",
    createdAt,
    kind: "text",
    text,
    media: [],
    likes: [],
    comments: [],
    location: null,
    share: null,
    pinned,
    deleted: false,
  };
}

function makeMomentsConnection(onMoments) {
  return {
    momentMedia: { evictPost: () => {} },
    session: {
      client: {
        moments: (account, query, signal) => onMoments(account, query, signal),
        moment: async () => makePost("0", 0),
      },
      onEvent: () => () => {},
      onEventGap: () => () => {},
    },
  };
}

async function waitFor(predicate, timeoutMs = 2000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await new Promise((done) => setTimeout(done, 10));
  }
  assert.ok(predicate(), "condition did not settle before timeout");
}

function MomentsListHarness({ connection, account, author }) {
  return useMomentsList(connection, account, author);
}

test("useMomentsList renders album page 1 immediately without waiting on slow or failing pinned reads", async (t) => {
  const p5 = makePost("500", 1_700_005_000, false);
  const p4 = makePost("400", 1_700_004_000, false);
  const p1 = makePost("100", 1_700_001_000, true);

  let pinnedGate = deferred();
  const connection = makeMomentsConnection(async (_account, query) => {
    if (query.pinned) return pinnedGate.promise;
    return { items: [p5, p4], next: "cursor-p4", notice: null };
  });

  const hook = await mountHook(MomentsListHarness, { connection, account: "a", author: "wxid_self" });
  t.after(() => hook.unmount());

  // Page 1 must render immediately even while ?pinned=true has not resolved.
  await waitFor(() => !hook.current().loading && hook.current().items.length === 2);
  assert.deepEqual(
    hook.current().unpinned.map((p) => p.id),
    ["500", "400"],
  );
  assert.deepEqual(hook.current().pinned, []);
  assert.equal(hook.current().error, "");

  // When ?pinned=true arrives later, the Pinned section appears cleanly.
  await hook.flush(async () => {
    pinnedGate.resolve({ items: [p1], next: null, notice: null });
    await Promise.resolve();
  });
  await waitFor(() => hook.current().pinned.length === 1);
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["100"],
  );
  assert.deepEqual(
    hook.current().unpinned.map((p) => p.id),
    ["500", "400"],
  );

  // A failing initial ?pinned=true must still let the album render normally without error.
  pinnedGate = deferred();
  const failConnection = makeMomentsConnection(async (_account, query) => {
    if (query.pinned) throw new NativeApiError(502, "upstream_timeout");
    return { items: [p5, p4], next: null, notice: null };
  });
  const hook2 = await mountHook(MomentsListHarness, { connection: failConnection, account: "a", author: "wxid_self" });
  t.after(() => hook2.unmount());
  await waitFor(() => !hook2.current().loading && hook2.current().items.length === 2);
  assert.equal(hook2.current().error, "");
  assert.deepEqual(
    hook2.current().unpinned.map((p) => p.id),
    ["500", "400"],
  );
});

test("useMomentsList refresh preserves old pinned posts on pinned failure, picks up new phone pins, and restores unpinned posts to their chronological place", async (t) => {
  const p6 = makePost("600", 1_700_006_000, false);
  const p5 = makePost("500", 1_700_005_000, false);
  const p4 = makePost("400", 1_700_004_000, false);
  const p3 = makePost("300", 1_700_003_000, false);
  const p2 = makePost("200", 1_700_002_000, false);
  const p1Pinned = makePost("100", 1_700_001_000, true);

  let page1Items = [p5, p4];
  let pinnedMode = "p1"; // "p1" | "fail" | "p2_and_p1" | "unpinned"
  const connection = makeMomentsConnection(async (_account, query) => {
    if (query.pinned) {
      if (pinnedMode === "fail") throw new NativeApiError(502, "upstream_timeout");
      if (pinnedMode === "p1") return { items: [p1Pinned], next: null, notice: null };
      if (pinnedMode === "p2_and_p1") return { items: [{ ...p2, pinned: true }, p1Pinned], next: null, notice: null };
      return { items: [], next: null, notice: null };
    }
    if (query.before === "cursor-p4") {
      return { items: [p3, p2, p1Pinned], next: "cursor-p1", notice: null };
    }
    return { items: page1Items, next: "cursor-p4", notice: null };
  });

  const hook = await mountHook(MomentsListHarness, { connection, account: "a", author: "wxid_self" });
  t.after(() => hook.unmount());
  await waitFor(() => !hook.current().loading && hook.current().pinned.length === 1);
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["100"],
  );
  assert.deepEqual(
    hook.current().unpinned.map((p) => p.id),
    ["500", "400"],
  );

  // 0. Before loading page 2 (100 exists ONLY in pinnedItems, older than page 1), a refresh whose ?pinned=true fails must keep 100 pinned.
  pinnedMode = "fail";
  await hook.flush(() => hook.current().refresh());
  await waitFor(() => !hook.current().refreshing);
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["100"],
    "page-1-only refresh with failed ?pinned=true must never drop an older pinned post",
  );
  assert.deepEqual(
    hook.current().unpinned.map((p) => p.id),
    ["500", "400"],
  );

  // Load page 2 so datedItems holds [500, 400, 300, 200, 100] with next="cursor-p1".
  await hook.flush(() => hook.current().loadMore());
  await waitFor(() => !hook.current().loadingMore && hook.current().items.length === 5);
  assert.equal(hook.current().next, "cursor-p1");

  // 1. Refresh with a new page-1 post while ?pinned=true fails: old pinned post 100 must NOT be dropped.
  page1Items = [p6, p5, p4];
  pinnedMode = "fail";
  await hook.flush(() => hook.current().refresh());
  await waitFor(() => !hook.current().refreshing && hook.current().items.some((p) => p.id === "600"));
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["100"],
    "old pinned post must survive refresh when ?pinned=true fails",
  );
  assert.deepEqual(
    hook.current().unpinned.map((p) => p.id),
    ["600", "500", "400", "300", "200"],
  );

  // 2. Refresh after a new pin (200) is added on the phone: both 200 and 100 appear in pinned, deduplicated from unpinned.
  pinnedMode = "p2_and_p1";
  await hook.flush(() => hook.current().refresh());
  await waitFor(() => hook.current().pinned.length === 2);
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["200", "100"],
  );
  assert.deepEqual(
    hook.current().unpinned.map((p) => p.id),
    ["600", "500", "400", "300"],
  );

  // 3. Refresh after both posts are unpinned on the phone: neither is dropped; both return to chronological order with next kept.
  pinnedMode = "unpinned";
  await hook.flush(() => hook.current().refresh());
  await waitFor(() => hook.current().pinned.length === 0);
  assert.deepEqual(
    hook.current().unpinned.map((p) => [p.id, p.pinned]),
    [
      ["600", false],
      ["500", false],
      ["400", false],
      ["300", false],
      ["200", false],
      ["100", false],
    ],
    "unpinned older posts must stay in chronological dated list and never disappear",
  );
  assert.equal(hook.current().next, "cursor-p1", "pagination cursor below loaded pages must stay intact");
});

test("useMomentsList local pin/unpin or delete aborts a running pinned read and restarts it so older pins still load", async (t) => {
  const p5 = makePost("500", 1_700_005_000, false);
  const p4 = makePost("400", 1_700_004_000, false);
  const p1OldPinned = makePost("100", 1_700_001_000, true);
  const pinnedCalls = [];

  const connection = makeMomentsConnection(async (_account, query, signal) => {
    if (query.pinned) {
      const gate = deferred();
      const call = { gate, aborted: false };
      signal?.addEventListener("abort", () => {
        call.aborted = true;
      });
      pinnedCalls.push(call);
      return gate.promise;
    }
    return { items: [p5, p4], next: "cursor-p4", notice: null };
  });

  const hook = await mountHook(MomentsListHarness, { connection, account: "a", author: "wxid_self" });
  t.after(() => hook.unmount());
  await waitFor(() => !hook.current().loading && hook.current().items.length === 2);
  assert.equal(pinnedCalls.length, 1);

  // 1. Pinning 400 while the initial ?pinned=true is still running aborts #1 and starts #2.
  await hook.flush(() => hook.current().updatePost({ ...p4, pinned: true }));
  assert.equal(pinnedCalls[0].aborted, true, "stale in-flight pinned fetch must be aborted on local pin change");
  assert.equal(pinnedCalls.length, 2, "must restart ?pinned=true after local pin settles");
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["400"],
  );

  // Late resolution of aborted #1 (missing 400) is ignored.
  await hook.flush(async () => {
    pinnedCalls[0].gate.resolve({ items: [p1OldPinned], next: null, notice: null });
    await Promise.resolve();
  });
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["400"],
  );

  // 2. Deleting 500 while #2 is still running aborts #2 and starts #3.
  await hook.flush(() => hook.current().removePost("500"));
  assert.equal(pinnedCalls[1].aborted, true, "delete during running pinned read aborts #2");
  assert.equal(pinnedCalls.length, 3, "delete during running pinned read restarts ?pinned=true as #3");

  // When #3 settles, BOTH the locally pinned 400 and the older pinned 100 are shown.
  await hook.flush(async () => {
    pinnedCalls[2].gate.resolve({ items: [{ ...p4, pinned: true }, p1OldPinned], next: null, notice: null });
    await Promise.resolve();
  });
  await waitFor(() => hook.current().pinned.length === 2);
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["400", "100"],
  );

  // 3. Once no pinned read is in flight, a local unpin does NOT trigger an unnecessary ?pinned=true request.
  await hook.flush(() => hook.current().updatePost({ ...p4, pinned: false }));
  assert.equal(pinnedCalls.length, 3, "no extra ?pinned=true when none was running");
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["100"],
  );
});

test("useMomentsList refresh trusts fresh page 1 pin status over older pinned list when ?pinned=true fails, while keeping older pins", async (t) => {
  const p5Pinned = makePost("500", 1_700_005_000, true);
  const p4Unpinned = makePost("400", 1_700_004_000, false);
  const p1OldPinned = makePost("100", 1_700_001_000, true);

  let page1Items = [p5Pinned, p4Unpinned];
  let failPinned = false;
  const connection = makeMomentsConnection(async (_account, query) => {
    if (query.pinned) {
      if (failPinned) throw new NativeApiError(502, "upstream_timeout");
      return { items: [p5Pinned, p1OldPinned], next: null, notice: null };
    }
    return { items: page1Items, next: "cursor-p4", notice: null };
  });

  const hook = await mountHook(MomentsListHarness, { connection, account: "a", author: "wxid_self" });
  t.after(() => hook.unmount());
  await waitFor(() => !hook.current().loading && hook.current().pinned.length === 2);
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["500", "100"],
  );

  // On the phone: page-1 post 500 is unpinned and page-1 post 400 is pinned; old post 100 stays pinned.
  // During refresh, ?pinned=true fails: fresh page 1 must win for 500 and 400 while 100 stays pinned.
  page1Items = [
    { ...p5Pinned, pinned: false },
    { ...p4Unpinned, pinned: true },
  ];
  failPinned = true;
  await hook.flush(() => hook.current().refresh());
  await waitFor(() => !hook.current().refreshing && hook.current().unpinned.some((p) => p.id === "500"));
  assert.deepEqual(
    hook.current().pinned.map((p) => p.id),
    ["400", "100"],
    "fresh page 1 drops unpinned 500, adds newly pinned 400, and keeps older pinned 100",
  );
  assert.deepEqual(
    hook.current().unpinned.map((p) => [p.id, p.pinned]),
    [["500", false]],
  );
});

function ScrollAnchorHarness({ scrollEl, anchorEl, pinnedKey, resetKey }) {
  const anchorRef = useRef(anchorEl);
  anchorRef.current = anchorEl;
  const getScrollContainer = useCallback(() => scrollEl, [scrollEl]);
  useAlbumScrollAnchor({ getScrollContainer, anchorRef, pinnedKey, resetKey });
  return null;
}

test("useAlbumScrollAnchor compensates scrollTop when Pinned section inserts above scrolled content without double-adjusting", async (t) => {
  const scrollListeners = [];
  let scrollTop = 0;
  let anchorContentTop = 180;
  const scrollEl = {
    get scrollTop() {
      return scrollTop;
    },
    set scrollTop(value) {
      scrollTop = value;
    },
    getBoundingClientRect: () => ({ top: 0 }),
    addEventListener: (_type, fn) => scrollListeners.push(fn),
    removeEventListener: (_type, fn) => {
      const idx = scrollListeners.indexOf(fn);
      if (idx >= 0) scrollListeners.splice(idx, 1);
    },
  };
  const anchorEl = {
    getBoundingClientRect: () => ({ top: anchorContentTop - scrollTop }),
  };

  const doc = ensureFakeDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
    container.parentNode?.removeChild(container);
  });

  // Initial render at scrollTop=0 with no pinned posts.
  await act(async () => root.render(createElement(ScrollAnchorHarness, { scrollEl, anchorEl, pinnedKey: "", resetKey: "a:self:grid" })));

  // User scrolls down to 420px to read dated posts.
  scrollTop = 420;
  for (const fn of scrollListeners) fn();

  // Pinned section (224px tall) inserts above anchorEl without native scroll anchoring.
  anchorContentTop = 404;
  await act(async () => root.render(createElement(ScrollAnchorHarness, { scrollEl, anchorEl, pinnedKey: "100", resetKey: "a:self:grid" })));
  assert.equal(scrollTop, 644, "scrollTop shifts by exact inserted pinned height so reader position does not jump");
  assert.equal(anchorEl.getBoundingClientRect().top, -240);

  // Another pinned change where native CSS overflow-anchor ALREADY compensated scrollTop: must not double-adjust.
  anchorContentTop = 524; // +120px
  scrollTop = 764; // browser already added +120px before layout effect
  await act(async () => root.render(createElement(ScrollAnchorHarness, { scrollEl, anchorEl, pinnedKey: "200,100", resetKey: "a:self:grid" })));
  assert.equal(scrollTop, 764, "must not double-adjust when browser overflow-anchor already compensated");

  // At scrollTop=0 (top of album), inserting a pinned section leaves scrollTop at 0 so the Pinned section is visible.
  scrollTop = 0;
  for (const fn of scrollListeners) fn();
  anchorContentTop = 180;
  await act(async () => root.render(createElement(ScrollAnchorHarness, { scrollEl, anchorEl, pinnedKey: "", resetKey: "a:self:grid" })));
  anchorContentTop = 404;
  await act(async () => root.render(createElement(ScrollAnchorHarness, { scrollEl, anchorEl, pinnedKey: "100", resetKey: "a:self:grid" })));
  assert.equal(scrollTop, 0, "at scrollTop=0, new Pinned section remains visible at top");
});
