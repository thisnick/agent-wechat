import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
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

const { ConversationNavigation, useConversationNavigation } = await import("../src/conversation-navigation.tsx");
const { QuotedReply } = await import("../src/quoted-reply.tsx");
const { RouteMessage, routeMessageTarget } = await import("../src/route-message.tsx");
const { HubSession } = await import("../src/session.ts");

function page(items, nextCursor = null, sourceGeneration = "1") {
  return { items, nextCursor, asOfEventCursor: "10", coverage: {}, sourceGeneration };
}

function msg(id, serverId, threadId, createdAt, extra = {}) {
  return {
    id,
    accountId: "alex",
    threadId,
    peerId: threadId,
    senderId: threadId,
    direction: "incoming",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    appMessageType: null,
    serverId,
    body: `Message ${id}`,
    createdAt,
    ...extra,
  };
}

function findAll(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) findAll(child, predicate, out);
  return out;
}

function textContent(node) {
  if (!node) return "";
  if (node.nodeType === 3) return node.nodeValue ?? "";
  if (node.childNodes?.length) return node.childNodes.map(textContent).join("");
  return typeof node._text === "string" ? node._text : "";
}

function clickNode(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  assert.ok(key, "expected React props on clickable node");
  node[key].onClick?.({ preventDefault() {}, stopPropagation() {}, currentTarget: node, target: node });
}

function TargetProbe({ onTarget }) {
  const nav = useConversationNavigation();
  onTarget(nav?.target ?? null);
  return null;
}

test("QuotedReply distinguishes cancelled (Quote B overrides Quote A), failed (offline), and not_found", async (t) => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const quoteA = msg("m-qa", "901", "chat-a", "2026-12-25T11:00:00Z", {
    quote: { serverId: "101", type: WECHAT_MESSAGE_TYPE.TEXT, state: "present", content: "Target A" },
  });
  const quoteB = msg("m-qb", "902", "chat-a", "2026-12-25T11:01:00Z", {
    quote: { serverId: "102", type: WECHAT_MESSAGE_TYPE.TEXT, state: "present", content: "Target B" },
  });
  const quoteMissing = msg("m-qm", "903", "chat-a", "2026-12-25T11:02:00Z", {
    quote: { serverId: "999", type: WECHAT_MESSAGE_TYPE.TEXT, state: "present", content: "Gone" },
  });
  const targetB = msg("m-target-b", "102", "chat-a", "2026-12-25T08:00:00Z");

  let olderCall = 0;
  let sourceGen = 1;
  let firstOlderAborted = false;
  let failOlder = false;
  const hub = new HubSession({
    threads: async () =>
      page([{ id: "chat-a", accountId: "alex", peerId: "chat-a", kind: "direct", displayName: "A", unreadCount: 0, readStateVersion: "1", history: {} }]),
    thread: async (_a, id) => ({ id, accountId: "alex", peerId: id, kind: "direct", displayName: id, unreadCount: 0, readStateVersion: "1", history: {} }),
    markRead: async () => ({}),
    contacts: async () => page([]),
    capabilities: async () => ({ mediaKinds: [] }),
    accounts: async () => ({ items: [{ id: "alex", authenticated: true }] }),
    messages: async (_account, _thread, query = {}, signal) => {
      if (!query.cursor) return page([quoteA, quoteB, quoteMissing], "c-1", String(sourceGen));
      if (failOlder) throw new Error("Offline");
      olderCall += 1;
      if (olderCall === 1) {
        return new Promise((_resolve, reject) => {
          signal?.addEventListener("abort", () => {
            firstOlderAborted = true;
            reject(new DOMException("Aborted", "AbortError"));
          });
        });
      }
      return page([targetB], null);
    },
    async *watch(_a, _c, signal) {
      await new Promise((done) => signal.addEventListener("abort", done, { once: true }));
    },
  });
  t.after(() => hub.close());
  await hub.activate("alex");
  await hub.select("chat-a");

  let latestTarget = null;
  const connection = { session: hub };
  try {
    await act(async () => {
      root.render(
        createElement(
          ConversationNavigation,
          { session: hub, closeSearch: () => {} },
          createElement(TargetProbe, { onTarget: (val) => (latestTarget = val) }),
          createElement(QuotedReply, { message: quoteA, connection, name: (id) => id }),
          createElement(QuotedReply, { message: quoteB, connection, name: (id) => id }),
          createElement(QuotedReply, { message: quoteMissing, connection, name: (id) => id }),
        ),
      );
    });
    const quotes = findAll(container, (n) => n.tagName === "BLOCKQUOTE");
    assert.equal(quotes.length, 3);

    // 1) Click Quote A (starts slow older fetch), then click Quote B -> Quote A aborts cleanly with NO "not in history" error, Quote B succeeds!
    await act(async () => {
      clickNode(quotes[0]);
      await new Promise((r) => setImmediate(r));
    });
    await act(async () => {
      clickNode(quotes[1]);
      await new Promise((r) => setImmediate(r));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(firstOlderAborted, true, "Quote B must abort Quote A's in-flight HTTP request");
    assert.equal(latestTarget?.id, "m-target-b");
    assert.equal(findAll(quotes[0], (n) => n.tagName === "SMALL").length, 0, "cancelled Quote A must not display not-found");

    // 2) Missing quote reaches end of history -> shows "Message isn’t in this chat’s history."
    await act(async () => {
      clickNode(quotes[2]);
      await new Promise((r) => setImmediate(r));
    });
    assert.match(textContent(quotes[2]), /isn’t in this chat’s history/);

    // 3) Reload chat with fresh cursor and fail older fetch -> shows load failure, NOT "isn't in this chat's history".
    failOlder = false;
    sourceGen += 1;
    await act(async () => {
      await hub.select("chat-a", true);
    });
    assert.equal(hub.snapshot().nextMessages, "c-1");
    failOlder = true;
    await act(async () => {
      clickNode(quotes[0]);
      await new Promise((r) => setImmediate(r));
    });
    assert.match(textContent(quotes[0]), /Couldn’t load older messages/);
    assert.doesNotMatch(textContent(quotes[0]), /isn’t in this chat’s history/);
  } finally {
    await act(async () => root.unmount());
    container.parentNode?.removeChild(container);
  }
});

test("RouteMessage aborts on unmount, never reveals on wrong chat after switch, and calls missing only on 404/not_found", async (t) => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  let resolveAvailability = null;
  let messageCheckResult = "pending";
  let olderAborted = false;
  let failOlder = false;
  let holdOlder = false;
  let routeSourceGen = 1;
  const olderThreadsQueried = [];

  const hub = new HubSession({
    threads: async () =>
      page([
        { id: "chat-a", accountId: "alex", peerId: "chat-a", kind: "direct", displayName: "A", unreadCount: 0, readStateVersion: "1", history: {} },
        { id: "chat-b", accountId: "alex", peerId: "chat-b", kind: "direct", displayName: "B", unreadCount: 0, readStateVersion: "1", history: {} },
      ]),
    thread: async (_a, id) => ({ id, accountId: "alex", peerId: id, kind: "direct", displayName: id, unreadCount: 0, readStateVersion: "1", history: {} }),
    markRead: async () => ({}),
    contacts: async () => page([]),
    capabilities: async () => ({ mediaKinds: [] }),
    accounts: async () => ({ items: [{ id: "alex", authenticated: true }] }),
    message: async (account, id) => {
      if (messageCheckResult === "pending") {
        return new Promise((resolve) => {
          resolveAvailability = () => resolve(msg(id, "500", "chat-a", "2026-12-25T08:00:00Z", { accountId: account }));
        });
      }
      if (messageCheckResult === "404") throw new NativeApiError(404, "not_found", false);
      return msg(id, "500", "chat-a", "2026-12-25T08:00:00Z", { accountId: account });
    },
    messages: async (_account, thread, query = {}, signal) => {
      if (!query.cursor) return page([msg(`m-top-${thread}`, "1", thread, "2026-12-25T10:00:00Z")], "c-older", String(routeSourceGen));
      olderThreadsQueried.push(thread);
      if (failOlder) throw new Error("Offline");
      if (holdOlder) {
        return new Promise((_resolve, reject) => {
          signal?.addEventListener("abort", () => {
            olderAborted = true;
            reject(new DOMException("Aborted", "AbortError"));
          });
        });
      }
      return page([], null);
    },
    async *watch(_a, _c, signal) {
      await new Promise((done) => signal.addEventListener("abort", done, { once: true }));
    },
  });
  t.after(() => hub.close());
  await hub.activate("alex");
  await hub.select("chat-a");

  let missingCalls = 0;
  let latestTarget = null;
  const renderRoute = (thread, message, showRoute = true) =>
    createElement(
      ConversationNavigation,
      { key: `alex:${thread}`, session: hub, closeSearch: () => {} },
      createElement(TargetProbe, { onTarget: (val) => (latestTarget = val) }),
      showRoute
        ? createElement(RouteMessage, {
            session: hub,
            account: "alex",
            thread,
            message,
            missing: () => {
              missingCalls += 1;
            },
          })
        : null,
    );

  try {
    // 1) Switching chats while messageAvailable is pending must NOT start revealing on chat-b.
    await act(async () => {
      root.render(renderRoute("chat-a", "m-stale", true));
    });
    await hub.select("chat-b");
    await act(async () => {
      root.render(renderRoute("chat-b", null, false));
    });
    resolveAvailability();
    await new Promise((r) => setImmediate(r));
    assert.deepEqual(olderThreadsQueried, [], "must never page chat-b for stale chat-a message");
    assert.equal(missingCalls, 0);

    // 2) Unmounting RouteMessage in the same chat while reveal is paging aborts the HTTP request and does not call missing/setTarget.
    await hub.select("chat-a");
    messageCheckResult = "ok";
    holdOlder = true;
    await act(async () => {
      root.render(renderRoute("chat-a", "m-slow", true));
      await new Promise((r) => setImmediate(r));
    });
    await act(async () => {
      root.render(renderRoute("chat-a", "m-slow", false));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(olderAborted, true, "unmounting RouteMessage must abort the in-flight reveal HTTP request");
    assert.equal(missingCalls, 0);
    assert.equal(latestTarget, null);
    assert.equal(hub.snapshot().loading, false);

    // 3) Network failure during reveal does NOT call missing ("not in chat").
    holdOlder = false;
    failOlder = true;
    await act(async () => {
      root.render(renderRoute("chat-a", "m-fail", true));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(missingCalls, 0, "network failure must not falsely call missing()");

    // 4) Reaching end of history without finding the message DOES call missing().
    failOlder = false;
    await act(async () => {
      root.render(renderRoute("chat-a", "m-missing-end", true));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(missingCalls, 1);

    // 5) Clicking a desktop notification when already open on the same message route bumps attempt and re-reveals.
    messageCheckResult = "ok";
    const renderRouteWithAttempt = (message, attempt) =>
      createElement(
        ConversationNavigation,
        { key: "alex:chat-a", session: hub, closeSearch: () => {} },
        createElement(TargetProbe, { onTarget: (val) => (latestTarget = val) }),
        createElement(RouteMessage, {
          session: hub,
          account: "alex",
          thread: "chat-a",
          message,
          attempt,
          missing: () => {
            missingCalls += 1;
          },
        }),
      );
    await act(async () => {
      root.render(renderRouteWithAttempt("m-top-chat-a", 1));
      await new Promise((r) => setImmediate(r));
    });
    const firstTarget = latestTarget;
    assert.equal(firstTarget?.id, "m-top-chat-a");
    await act(async () => {
      root.render(renderRouteWithAttempt("m-top-chat-a", 2));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(latestTarget?.id, "m-top-chat-a");
    assert.notEqual(latestTarget, firstTarget, "incrementing attempt must emit a fresh navigation target to re-scroll");

    // 6) Deleted local message (404 from messageAvailable) calls missing() immediately.
    messageCheckResult = "404";
    await act(async () => {
      root.render(renderRouteWithAttempt("m-deleted", 3));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(missingCalls, 2);

    // 7) routeMessageTarget guards cross-account switches and pauses RouteMessage when Settings or New Chat opens over a message view.
    const msgRoute = { name: "message", server: "srv", account: "alex", thread: "chat-a", message: "m-slow" };
    assert.equal(routeMessageTarget(msgRoute, msgRoute, { account: "ben", selected: "chat-a" }), null);
    assert.deepEqual(routeMessageTarget({ name: "settings", server: "srv", account: "alex" }, msgRoute, { account: "alex", selected: "chat-a" }), {
      account: "alex",
      thread: "chat-a",
      message: "m-slow",
      hash: "#/srv/alex/chats/chat-a/message/m-slow",
      paused: true,
    });
    assert.deepEqual(routeMessageTarget({ name: "new-chat", server: "srv", account: "alex" }, msgRoute, { account: "alex", selected: "chat-a" }), {
      account: "alex",
      thread: "chat-a",
      message: "m-slow",
      hash: "#/srv/alex/chats/chat-a/message/m-slow",
      paused: true,
    });
    assert.deepEqual(routeMessageTarget(msgRoute, msgRoute, { account: "alex", selected: "chat-a" }), {
      account: "alex",
      thread: "chat-a",
      message: "m-slow",
      hash: "#/srv/alex/chats/chat-a/message/m-slow",
      paused: false,
    });

    // Opening Settings while RouteMessage is paging aborts the unfinished reveal and never fires missing().
    routeSourceGen += 1;
    await hub.select("chat-a", true);
    assert.equal(hub.snapshot().nextMessages, "c-older");
    const missingBeforeSettings = missingCalls;
    messageCheckResult = "ok";
    holdOlder = true;
    olderAborted = false;
    let closeSearchCalls = 0;
    const renderByRoute = (route, view, attempt = 0) => {
      const target = routeMessageTarget(route, view, { account: "alex", selected: "chat-a" });
      return createElement(
        ConversationNavigation,
        {
          key: "alex:chat-a",
          session: hub,
          closeSearch: () => {
            closeSearchCalls += 1;
          },
        },
        createElement(TargetProbe, { onTarget: (val) => (latestTarget = val) }),
        target
          ? createElement(RouteMessage, {
              session: hub,
              account: target.account,
              thread: target.thread,
              message: target.message,
              attempt,
              paused: target.paused,
              missing: () => {
                missingCalls += 1;
              },
            })
          : null,
      );
    };
    await act(async () => {
      root.render(renderByRoute(msgRoute, msgRoute));
      await new Promise((r) => setImmediate(r));
    });
    await act(async () => {
      root.render(renderByRoute({ name: "settings", server: "srv", account: "alex" }, msgRoute));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(olderAborted, true, "opening Settings must abort an in-flight RouteMessage reveal");
    assert.equal(missingCalls, missingBeforeSettings);

    // 8) Closing Settings or New Chat after a completed reveal must NOT re-scroll or clear in-chat search;
    //    only a new notification click (attempt bump) re-reveals the same message.
    holdOlder = false;
    const completedMsgRoute = { name: "message", server: "srv", account: "alex", thread: "chat-a", message: "m-top-chat-a" };
    closeSearchCalls = 0;
    await act(async () => {
      root.render(renderByRoute(completedMsgRoute, completedMsgRoute, 1));
      await new Promise((r) => setImmediate(r));
    });
    const completedTarget = latestTarget;
    assert.equal(completedTarget?.id, "m-top-chat-a");
    assert.equal(closeSearchCalls, 1);

    // Open and close Settings over the completed message view.
    await act(async () => {
      root.render(renderByRoute({ name: "settings", server: "srv", account: "alex" }, completedMsgRoute, 1));
      await new Promise((r) => setImmediate(r));
    });
    await act(async () => {
      root.render(renderByRoute(completedMsgRoute, completedMsgRoute, 1));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(latestTarget, completedTarget, "closing Settings must not emit a new scroll target after reveal completed");
    assert.equal(closeSearchCalls, 1, "closing Settings must not clear in-chat search after reveal completed");

    // Open and close New Chat over the completed message view.
    await act(async () => {
      root.render(renderByRoute({ name: "new-chat", server: "srv", account: "alex" }, completedMsgRoute, 1));
      await new Promise((r) => setImmediate(r));
    });
    await act(async () => {
      root.render(renderByRoute(completedMsgRoute, completedMsgRoute, 1));
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(latestTarget, completedTarget, "closing New Chat must not emit a new scroll target after reveal completed");
    assert.equal(closeSearchCalls, 1, "closing New Chat must not clear in-chat search after reveal completed");

    // Explicit repeat notification click (attempt bump) still re-reveals and re-scrolls.
    await act(async () => {
      root.render(renderByRoute(completedMsgRoute, completedMsgRoute, 2));
      await new Promise((r) => setImmediate(r));
    });
    assert.notEqual(latestTarget, completedTarget, "incrementing attempt must still re-reveal after Settings close");
    assert.equal(latestTarget?.id, "m-top-chat-a");
    assert.equal(closeSearchCalls, 2);
  } finally {
    await act(async () => root.unmount());
    container.parentNode?.removeChild(container);
  }
});

test("RouteMessage reveal survives HubSession.reconcile on a stale (>5 min) chat after window focus", async (t) => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  let clock = 1_700_000_000_000;
  let releaseOlder = null;
  let missingCalls = 0;
  let latestTarget = null;
  const hub = new HubSession(
    {
      threads: async () =>
        page([{ id: "chat-a", accountId: "alex", peerId: "chat-a", kind: "direct", displayName: "A", unreadCount: 0, readStateVersion: "1", history: {} }]),
      thread: async (_a, id) => ({ id, accountId: "alex", peerId: id, kind: "direct", displayName: id, unreadCount: 0, readStateVersion: "1", history: {} }),
      markRead: async () => ({}),
      contacts: async () => page([]),
      capabilities: async () => ({ mediaKinds: [] }),
      accounts: async () => ({ items: [{ id: "alex", authenticated: true }] }),
      message: async (account, id) => msg(id, "100", "chat-a", "2026-12-25T08:00:00Z", { accountId: account }),
      messages: async (_account, thread, query = {}, signal) => {
        if (!query.cursor) return page([msg("m-top", "200", thread, "2026-12-25T10:00:00Z")], "c-older");
        return new Promise((resolve, reject) => {
          signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
          releaseOlder = () => resolve(page([msg("m-reminded", "100", thread, "2026-12-25T08:00:00Z")], null));
        });
      },
      async *watch(_a, _c, signal, options) {
        options?.onActivity?.();
        await new Promise((done) => signal.addEventListener("abort", done, { once: true }));
      },
    },
    undefined,
    undefined,
    () => clock,
  );
  t.after(() => hub.close());
  await hub.activate("alex");
  await new Promise((r) => setImmediate(r));
  assert.equal(hub.snapshot().connected, true);

  clock += 6 * 60 * 1000;
  try {
    await act(async () => {
      root.render(
        createElement(
          ConversationNavigation,
          { key: "alex:chat-a", session: hub, closeSearch: () => {} },
          createElement(TargetProbe, { onTarget: (val) => (latestTarget = val) }),
          createElement(RouteMessage, {
            session: hub,
            account: "alex",
            thread: "chat-a",
            message: "m-reminded",
            attempt: 1,
            missing: () => {
              missingCalls += 1;
            },
          }),
        ),
      );
      await new Promise((r) => setImmediate(r));
      await new Promise((r) => setImmediate(r));
    });
    assert.ok(releaseOlder, "expected RouteMessage reveal to be paging older history");
    await hub.reconcile();
    await act(async () => {
      releaseOlder();
      await new Promise((r) => setImmediate(r));
    });
    assert.equal(latestTarget?.id, "m-reminded");
    assert.equal(missingCalls, 0);
  } finally {
    await act(async () => root.unmount());
    container.parentNode?.removeChild(container);
  }
});
