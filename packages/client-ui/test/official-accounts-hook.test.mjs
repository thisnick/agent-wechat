import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { OfficialAccountActionError, shouldResetFollowAttemptKey } from "../src/official-accounts/official-account-error.ts";
import { useOfficialAccounts } from "../src/official-accounts/use-official-accounts.ts";

class FakeNode {
  constructor(nodeType, nodeName) {
    this.nodeType = nodeType;
    this.nodeName = nodeName;
    this.tagName = nodeName;
    this.childNodes = [];
    this.parentNode = null;
    this.ownerDocument = null;
    this.style = {};
    this._attrs = new Map();
    this._text = undefined;
  }
  get firstChild() {
    return this.childNodes[0] ?? null;
  }
  get lastChild() {
    return this.childNodes[this.childNodes.length - 1] ?? null;
  }
  get nextSibling() {
    const i = this.parentNode?.childNodes.indexOf(this) ?? -1;
    return i >= 0 ? (this.parentNode.childNodes[i + 1] ?? null) : null;
  }
  appendChild(child) {
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    child.ownerDocument = this.ownerDocument ?? this;
    this.childNodes.push(child);
    return child;
  }
  insertBefore(child, before) {
    if (!before) return this.appendChild(child);
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    child.ownerDocument = this.ownerDocument ?? this;
    const idx = this.childNodes.indexOf(before);
    this.childNodes.splice(idx >= 0 ? idx : this.childNodes.length, 0, child);
    return child;
  }
  removeChild(child) {
    const idx = this.childNodes.indexOf(child);
    if (idx >= 0) this.childNodes.splice(idx, 1);
    child.parentNode = null;
    return child;
  }
  setAttribute(name, value) {
    this._attrs.set(name, String(value));
  }
  removeAttribute(name) {
    this._attrs.delete(name);
  }
  getAttribute(name) {
    return this._attrs.get(name) ?? null;
  }
  addEventListener() {}
  removeEventListener() {}
  set textContent(value) {
    this.childNodes = [];
    this._text = String(value);
  }
  get textContent() {
    return this._text ?? this.childNodes.map((child) => child.textContent).join("");
  }
}

class FakeIFrameElement extends FakeNode {}

function installDom() {
  const doc = new FakeNode(9, "#document");
  doc.defaultView = globalThis;
  doc.documentElement = new FakeNode(1, "HTML");
  doc.body = new FakeNode(1, "BODY");
  doc.documentElement.ownerDocument = doc;
  doc.body.ownerDocument = doc;
  doc.createElement = (tag) => {
    const node = new FakeNode(1, tag.toUpperCase());
    node.ownerDocument = doc;
    return node;
  };
  doc.createTextNode = (text) => {
    const node = new FakeNode(3, "#text");
    node.nodeValue = String(text);
    node._text = String(text);
    node.ownerDocument = doc;
    return node;
  };
  doc.createComment = (text) => {
    const node = new FakeNode(8, "#comment");
    node.nodeValue = String(text);
    node.ownerDocument = doc;
    return node;
  };
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  globalThis.window = globalThis;
  globalThis.document = doc;
  globalThis.Node = FakeNode;
  globalThis.Element = FakeNode;
  globalThis.HTMLElement = FakeNode;
  globalThis.HTMLIFrameElement = FakeIFrameElement;
  return doc;
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeAccount(id, displayName) {
  return {
    id,
    displayName,
    kind: "subscription",
    followed: true,
    verified: true,
    starred: false,
    pinned: false,
    muted: false,
    hasMenu: false,
    menuItemCount: 0,
  };
}

function makeFeedItem(messageId, accountId, title) {
  return {
    messageId,
    accountId,
    accountName: accountId,
    accountKind: "subscription",
    createdAt: "2026-12-25T00:00:00Z",
    articles: [{ index: 0, title, articleReadable: true }],
  };
}

function createFakeConnection(client) {
  const eventListeners = new Set();
  const gapListeners = new Set();
  const signOutListeners = new Set();
  return {
    serverId: "srv-1",
    session: {
      client,
      onEvent(fn) {
        eventListeners.add(fn);
        return () => eventListeners.delete(fn);
      },
      onEventGap(fn) {
        gapListeners.add(fn);
        return () => gapListeners.delete(fn);
      },
      onSignedOut(fn) {
        signOutListeners.add(fn);
        return () => signOutListeners.delete(fn);
      },
    },
    emitEvent(event, account = "acc-1") {
      for (const fn of eventListeners) fn(event, account);
    },
    emitEventGap(account = "acc-1") {
      for (const fn of gapListeners) fn(account);
    },
  };
}

function OfficialAccountsHarness({ connection, selectedId, connected = true, onChange }) {
  onChange(useOfficialAccounts({ connection, account: "acc-1", active: true, selectedId, connected }));
  return null;
}

test("useOfficialAccounts ignores unrelated chat events, preserves paged tail on silent refresh, and clears stale feed on selection change", async () => {
  const doc = installDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);

  const feedCalls = [];
  let page2Deferred = null;
  let silentDeferred = null;
  let failNextSilent = false;

  const client = {
    async officialAccounts() {
      return {
        items: [makeAccount("gh_alpha", "Alpha OA"), makeAccount("gh_beta", "Beta OA")],
        total: 2,
      };
    },
    async officialAccount(_account, id) {
      return makeAccount(id, id);
    },
    async officialAccountsFeed(_account, query) {
      feedCalls.push(query);
      if (query.accountId === "gh_beta") {
        return {
          items: [makeFeedItem("m_beta_1", "gh_beta", "Beta Post")],
          nextCursor: undefined,
        };
      }
      if (query.cursor === "c1") {
        if (page2Deferred) return page2Deferred.promise;
        return {
          items: [makeFeedItem("m_old_2", "gh_alpha", "Older Post")],
          nextCursor: "c2",
        };
      }
      if (silentDeferred) {
        const pending = silentDeferred;
        silentDeferred = null;
        return pending.promise;
      }
      if (failNextSilent) {
        failNextSilent = false;
        throw new Error("transient network error");
      }
      return {
        items: [makeFeedItem("m_1", "gh_alpha", "First Post")],
        nextCursor: "c1",
      };
    },
    async refreshOfficialAccount(_account, id) {
      return makeAccount(id, id);
    },
  };

  const connection = createFakeConnection(client);
  let latest = null;
  const onChange = (value) => {
    latest = value;
  };

  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: null, onChange }));
  });

  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_1"],
  );
  assert.equal(latest.feedNextCursor, "c1");
  const initialFeedCalls = feedCalls.length;

  // 1. A message in an unrelated direct chat must not refetch the feed.
  await act(async () => {
    connection.emitEvent({
      kind: "message.committed",
      data: { threadId: "wxid_friend", messageId: "m_friend", direction: "inbound", origin: "live" },
    });
  });
  assert.equal(feedCalls.length, initialFeedCalls);

  // 2. A silent OA event arriving mid-loadMoreFeed must neither cancel loadMoreFeed nor leave feedLoadingMore stuck.
  page2Deferred = deferred();
  const midLoadSilent = deferred();
  silentDeferred = midLoadSilent;
  let loadMorePromise;
  await act(async () => {
    loadMorePromise = latest.loadMoreFeed();
  });
  assert.equal(latest.feedLoadingMore, true);

  await act(async () => {
    connection.emitEvent({
      kind: "message.committed",
      data: { threadId: "gh_alpha", messageId: "m_new", direction: "inbound", origin: "live" },
    });
  });

  await act(async () => {
    midLoadSilent.resolve({
      items: [makeFeedItem("m_new", "gh_alpha", "Mid-Load Post"), makeFeedItem("m_1", "gh_alpha", "First Post")],
      nextCursor: "c1",
    });
    page2Deferred.resolve({
      items: [makeFeedItem("m_old_2", "gh_alpha", "Older Post")],
      nextCursor: "c2",
    });
    await loadMorePromise;
  });
  assert.equal(latest.feedLoadingMore, false);
  assert.equal(latest.feedNextCursor, "c2");
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_new", "m_1", "m_old_2"],
  );

  // Resolve another silent refresh after paging and confirm the tail item + cursor stay intact.
  const postPageSilent = deferred();
  silentDeferred = postPageSilent;
  await act(async () => {
    connection.emitEvent({
      kind: "message.committed",
      data: { threadId: "gh_alpha", messageId: "m_newest", direction: "inbound", origin: "live" },
    });
  });
  await act(async () => {
    postPageSilent.resolve({
      items: [
        makeFeedItem("m_newest", "gh_alpha", "Newest Post"),
        makeFeedItem("m_new", "gh_alpha", "Mid-Load Post"),
        makeFeedItem("m_1", "gh_alpha", "First Post"),
      ],
      nextCursor: "c1",
    });
  });
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_newest", "m_new", "m_1", "m_old_2"],
  );
  assert.equal(latest.feedNextCursor, "c2");

  // 2b. A non-overlapping silent refresh with nextCursor replaces the list & cursor,
  // clears paged state, and cancels any in-flight loadMoreFeed targeting the old cursor.
  const staleLoadMore = deferred();
  const prevFeedFn = client.officialAccountsFeed;
  client.officialAccountsFeed = async (_account, query) => {
    if (query.cursor === "c2") return staleLoadMore.promise;
    return prevFeedFn(_account, query);
  };
  const nonOverlapSilent = deferred();
  silentDeferred = nonOverlapSilent;
  let staleLoadPromise;
  await act(async () => {
    staleLoadPromise = latest.loadMoreFeed();
  });
  assert.equal(latest.feedLoadingMore, true);
  await act(async () => {
    connection.emitEvent({
      kind: "message.committed",
      data: { threadId: "gh_alpha", messageId: "m_burst_31", direction: "inbound", origin: "live" },
    });
  });
  await act(async () => {
    nonOverlapSilent.resolve({
      items: [makeFeedItem("m_burst_31", "gh_alpha", "Burst 31"), makeFeedItem("m_burst_30", "gh_alpha", "Burst 30")],
      nextCursor: "c_burst",
    });
  });
  assert.equal(latest.feedLoadingMore, false);
  assert.equal(latest.feedNextCursor, "c_burst");
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_burst_31", "m_burst_30"],
  );
  await act(async () => {
    staleLoadMore.resolve({
      items: [makeFeedItem("m_stale_tail", "gh_alpha", "Stale Tail")],
      nextCursor: "c3",
    });
    await staleLoadPromise;
  });
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_burst_31", "m_burst_30"],
  );
  assert.equal(latest.feedNextCursor, "c_burst");
  client.officialAccountsFeed = prevFeedFn;

  // 2c. A silent refresh that replaces the list and cursor clears any prior feedLoadMoreError
  // (both when unpaged after a failed page-2 load and when a non-overlapping refresh resets a paged list).
  const prevFeedForErr = client.officialAccountsFeed;
  client.officialAccountsFeed = async (_account, query) => {
    if (query.cursor === "c_burst") throw new Error("page 2 failed");
    return prevFeedForErr(_account, query);
  };
  await act(async () => {
    await latest.loadMoreFeed();
  });
  assert.ok(latest.feedLoadMoreError, "expected feedLoadMoreError after failed page 2");
  const clearUnpagedSilent = deferred();
  silentDeferred = clearUnpagedSilent;
  await act(async () => {
    connection.emitEvent({
      kind: "message.committed",
      data: { threadId: "gh_alpha", messageId: "m_burst_32", direction: "inbound", origin: "live" },
    });
  });
  await act(async () => {
    clearUnpagedSilent.resolve({
      items: [makeFeedItem("m_burst_32", "gh_alpha", "Burst 32"), makeFeedItem("m_burst_31", "gh_alpha", "Burst 31")],
      nextCursor: "c_burst_2",
    });
  });
  assert.equal(latest.feedLoadMoreError, null);
  assert.equal(latest.feedNextCursor, "c_burst_2");

  // Page to page 2, fail page 3, then receive a non-overlapping silent refresh and verify feedLoadMoreError clears.
  client.officialAccountsFeed = async (_account, query) => {
    if (query.cursor === "c_burst_2") {
      return { items: [makeFeedItem("m_burst_29", "gh_alpha", "Burst 29")], nextCursor: "c_burst_3" };
    }
    if (query.cursor === "c_burst_3") throw new Error("page 3 failed");
    return prevFeedForErr(_account, query);
  };
  await act(async () => {
    await latest.loadMoreFeed();
  });
  assert.equal(latest.feedNextCursor, "c_burst_3");
  await act(async () => {
    await latest.loadMoreFeed();
  });
  assert.ok(latest.feedLoadMoreError, "expected feedLoadMoreError after failed page 3");
  const clearPagedSilent = deferred();
  silentDeferred = clearPagedSilent;
  await act(async () => {
    connection.emitEvent({
      kind: "message.committed",
      data: { threadId: "gh_alpha", messageId: "m_burst_40", direction: "inbound", origin: "live" },
    });
  });
  await act(async () => {
    clearPagedSilent.resolve({
      items: [makeFeedItem("m_burst_40", "gh_alpha", "Burst 40"), makeFeedItem("m_burst_39", "gh_alpha", "Burst 39")],
      nextCursor: "c_burst_40",
    });
  });
  assert.equal(latest.feedLoadMoreError, null);
  assert.equal(latest.feedNextCursor, "c_burst_40");
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_burst_40", "m_burst_39"],
  );
  client.officialAccountsFeed = prevFeedForErr;

  // 3. A failed silent refresh must keep the already-loaded feed visible instead of replacing it with feedError.
  failNextSilent = true;
  await act(async () => {
    connection.emitEvent({
      kind: "message.committed",
      data: { threadId: "gh_alpha", messageId: "m_fail", direction: "inbound", origin: "live" },
    });
  });
  assert.equal(latest.feedError, null);
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_burst_40", "m_burst_39"],
  );

  // 4. Switching selectedId clears previous feedItems before the new selection resolves.
  const betaPending = deferred();
  const origFeed = client.officialAccountsFeed;
  client.officialAccountsFeed = async (_account, query) => {
    if (query.accountId === "gh_beta") return betaPending.promise;
    return origFeed(_account, query);
  };
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: "gh_beta", onChange }));
  });
  assert.deepEqual(latest.feedItems, []);
  assert.equal(latest.feedNextCursor, null);
  assert.equal(latest.feedLoading, true);

  await act(async () => {
    betaPending.resolve({ items: [makeFeedItem("m_beta_1", "gh_beta", "Beta Post")], nextCursor: undefined });
  });
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_beta_1"],
  );

  await act(async () => {
    root.unmount();
  });
});

test("useOfficialAccounts handles follow, unfollow, star, rejected serviceCode, and needs_review messages", async () => {
  const doc = installDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);

  const followedSet = new Set(["gh_alpha"]);
  const starredSet = new Set();
  let nextOpResult = { state: "succeeded", result: { accountId: "gh_new" } };
  const followKeys = [];

  const client = {
    async officialAccounts() {
      const items = [...followedSet].map((id) => ({
        ...makeAccount(id, id),
        starred: starredSet.has(id),
      }));
      return { items, total: items.length };
    },
    async officialAccount(_account, id) {
      return {
        ...makeAccount(id, id),
        followed: followedSet.has(id),
        starred: starredSet.has(id),
      };
    },
    async officialAccountsFeed() {
      return { items: [], nextCursor: undefined };
    },
    async refreshOfficialAccount(_account, id) {
      return makeAccount(id, id);
    },
    async sync() {
      return { id: "sync_1" };
    },
    async searchOfficialAccounts(_account, query) {
      return {
        query,
        displayName: "New OA",
        kind: "subscription",
        verified: true,
        followed: false,
        hasMenu: false,
        menuItemCount: 0,
        targetRef: "ref-new-1",
        expiresAt: 1_800_000_000,
      };
    },
    async followOfficialAccount(_account, _input, key) {
      followKeys.push(key);
      if (nextOpResult.state === "succeeded") followedSet.add("gh_new");
      return { id: "op_follow" };
    },
    async unfollowOfficialAccount(_account, id) {
      if (nextOpResult.state === "succeeded") followedSet.delete(id);
      return { id: "op_unfollow" };
    },
    async setOfficialAccountStarred(_account, id, starred) {
      if (nextOpResult.state === "succeeded") {
        if (starred) starredSet.add(id);
        else starredSet.delete(id);
      }
      return { id: "op_star" };
    },
    async operation(_account, id) {
      return { id, ...nextOpResult };
    },
  };

  const connection = createFakeConnection(client);
  let latest = null;
  const onChange = (value) => {
    latest = value;
  };
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: "gh_alpha", onChange }));
  });

  // 1. Search and follow with explicit retained idempotency key succeeds and refreshes accounts.
  const searchMatch = await latest.searchAccount("newoa");
  assert.equal(searchMatch.targetRef, "ref-new-1");
  let followedId = null;
  await act(async () => {
    followedId = await latest.followAccount({ targetRef: "ref-new-1" }, "stable-follow-key");
  });
  assert.equal(followedId, "gh_new");
  assert.deepEqual(followKeys, ["stable-follow-key"]);
  assert.ok(latest.accounts.some((a) => a.id === "gh_new"));

  // 2. Rejected follow reports translated message with serviceCode and marks
  // definitive failed state so a subsequent retry generates a fresh key.
  nextOpResult = { state: "failed", result: { remoteOutcome: "rejected", serviceCode: -44 } };
  let rejectedError = null;
  try {
    await act(async () => {
      await latest.followAccount({ targetRef: "ref-new-1" }, "stable-follow-key");
    });
  } catch (err) {
    rejectedError = err;
  }
  assert.ok(rejectedError instanceof OfficialAccountActionError);
  assert.match(rejectedError.message, /code -44/i);
  assert.equal(rejectedError.operationState, "failed");
  assert.equal(shouldResetFollowAttemptKey(rejectedError), true);

  // 3. Uncertain follow (needs_review) explains the change may have already gone through
  // and keeps the retained key (as do timeouts and dropped network errors).
  nextOpResult = { state: "needs_review", result: {} };
  let uncertainError = null;
  try {
    await act(async () => {
      await latest.followAccount({ id: "gh_other" });
    });
  } catch (err) {
    uncertainError = err;
  }
  assert.ok(uncertainError instanceof OfficialAccountActionError);
  assert.match(uncertainError.message, /may already have gone through/i);
  assert.equal(uncertainError.operationState, "needs_review");
  assert.equal(shouldResetFollowAttemptKey(uncertainError), false);
  assert.equal(shouldResetFollowAttemptKey(new OfficialAccountActionError("Timed out")), false);
  assert.equal(shouldResetFollowAttemptKey(new Error("network drop")), false);

  // 4. Star & unstar succeed and update account list.
  nextOpResult = { state: "succeeded", result: {} };
  await act(async () => {
    await latest.toggleStarAccount("gh_alpha", true);
  });
  assert.equal(latest.accounts.find((a) => a.id === "gh_alpha")?.starred, true);
  assert.equal(latest.mutationError, null);

  // Rejected star populates mutationError with translated message + serviceCode.
  nextOpResult = { state: "failed", result: { remoteOutcome: "rejected", serviceCode: -2 } };
  await act(async () => {
    await latest.toggleStarAccount("gh_alpha", false);
  });
  assert.equal(latest.mutationError?.kind, "star");
  assert.match(latest.mutationError?.message ?? "", /code -2/i);

  // 5. Unfollow removes account from followed list and returns true.
  nextOpResult = { state: "succeeded", result: {} };
  let unfollowed = false;
  await act(async () => {
    unfollowed = await latest.unfollowAccount("gh_alpha");
  });
  assert.equal(unfollowed, true);
  assert.ok(!latest.accounts.some((a) => a.id === "gh_alpha"));

  await act(async () => {
    root.unmount();
  });
});

test("useOfficialAccounts distinguishes older hub 404s from coded 404s, 5xx errors, and per-item 404s, and recovers after upgrade", async () => {
  const doc = installDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);

  let mode = "old_hub";
  let listCalls = 0;
  let feedCalls = 0;
  let itemCalls = 0;

  const client = {
    async officialAccounts() {
      listCalls += 1;
      if (mode === "old_hub") throw new NativeApiError(404, "request_failed");
      if (mode === "coded_404") throw new NativeApiError(404, "account_not_found");
      if (mode === "server_500") throw new NativeApiError(500, "request_failed");
      if (mode === "empty_list") return { items: [], total: 0 };
      return { items: [makeAccount("gh_alpha", "Alpha OA")], total: 1 };
    },
    async officialAccount(_account, id) {
      itemCalls += 1;
      if (mode === "empty_list") throw new NativeApiError(404, "request_failed");
      return makeAccount(id, "Alpha OA");
    },
    async officialAccountsFeed() {
      feedCalls += 1;
      if (mode === "old_hub") throw new NativeApiError(404, "request_failed");
      if (mode === "coded_404") throw new NativeApiError(404, "account_not_found");
      if (mode === "server_500") throw new NativeApiError(500, "request_failed");
      if (mode === "empty_list") return { items: [], nextCursor: undefined };
      return { items: [makeFeedItem("m_1", "gh_alpha", "Post After Upgrade")], nextCursor: undefined };
    },
    async refreshOfficialAccount(_account, id) {
      return makeAccount(id, id);
    },
  };

  const connection = createFakeConnection(client);
  let latest = null;
  const onChange = (value) => {
    latest = value;
  };
  const root = createRoot(container);

  // 1. Plain 404 on an older hub (< 4.17.0) marks routeUnsupported without error cards or per-item lookup.
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: "gh_alpha", onChange }));
  });
  assert.equal(latest.routeUnsupported, true);
  assert.equal(latest.accountsError, null);
  assert.equal(latest.feedError, null);
  assert.deepEqual(latest.accounts, []);
  assert.deepEqual(latest.feedItems, []);
  assert.equal(itemCalls, 0);

  // Live contact/message events must not spam 404s while routeUnsupported is set.
  const listBeforeEvents = listCalls;
  const feedBeforeEvents = feedCalls;
  await act(async () => {
    connection.emitEvent({ kind: "contact.updated", data: { contactId: "gh_alpha", source: "remote_sync" } });
    connection.emitEvent({ kind: "message.committed", data: { threadId: "gh_alpha", messageId: "m_9", direction: "inbound", origin: "live" } });
  });
  assert.equal(listCalls, listBeforeEvents);
  assert.equal(feedCalls, feedBeforeEvents);

  // 2. Refresh after upgrading the hub recovers both list and feed.
  mode = "upgraded";
  await act(async () => {
    latest.reloadAll();
  });
  assert.equal(latest.routeUnsupported, false);
  assert.equal(latest.accountsError, null);
  assert.equal(latest.feedError, null);
  assert.deepEqual(
    latest.accounts.map((a) => a.id),
    ["gh_alpha"],
  );
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_1"],
  );

  // 3. Reconnecting via event gap after an upgrade also clears routeUnsupported.
  mode = "old_hub";
  await act(async () => {
    latest.reloadAll();
  });
  assert.equal(latest.routeUnsupported, true);
  mode = "upgraded";
  await act(async () => {
    connection.emitEventGap("acc-1");
  });
  assert.equal(latest.routeUnsupported, false);
  assert.equal(latest.accounts.length, 1);
  assert.equal(latest.feedItems.length, 1);

  // 4. Coded 404 keeps ordinary error state (not treated as an older hub).
  mode = "coded_404";
  await act(async () => {
    latest.reloadAll();
  });
  assert.equal(latest.routeUnsupported, false);
  assert.ok(latest.accountsError);
  assert.ok(latest.feedError);

  // 5. 5xx errors keep ordinary error state (not treated as an older hub).
  mode = "server_500";
  await act(async () => {
    latest.reloadAll();
  });
  assert.equal(latest.routeUnsupported, false);
  assert.ok(latest.accountsError);
  assert.ok(latest.feedError);

  // 6. A per-item 404 when the collection routes succeeded must never be treated as an older hub.
  mode = "empty_list";
  await act(async () => {
    latest.reloadAll();
  });
  assert.equal(itemCalls > 0, true);
  assert.equal(latest.routeUnsupported, false);
  assert.equal(latest.selectedAccount, null);

  await act(async () => {
    root.unmount();
  });
});

test("useOfficialAccounts still fetches a deep-linked account when the first list load fails with 5xx", async () => {
  const doc = installDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);

  let itemCalls = 0;
  const deepLinked = makeAccount("gh_deeplink", "Deep Linked OA");
  const client = {
    async officialAccounts() {
      throw new NativeApiError(503, "service_unavailable");
    },
    async officialAccount(_account, id) {
      itemCalls += 1;
      assert.equal(id, "gh_deeplink");
      return deepLinked;
    },
    async officialAccountsFeed() {
      return { items: [makeFeedItem("m_dl", "gh_deeplink", "Deep Link Article")], nextCursor: undefined };
    },
    async refreshOfficialAccount(_account, id) {
      return makeAccount(id, id);
    },
  };

  const connection = createFakeConnection(client);
  let latest = null;
  const root = createRoot(container);

  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: "gh_deeplink", onChange: (v) => (latest = v) }));
  });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });

  assert.equal(latest.routeUnsupported, false);
  assert.ok(latest.accountsError);
  assert.equal(itemCalls, 1);
  assert.equal(latest.selectedAccount?.id, "gh_deeplink");
  assert.equal(latest.selectedAccount?.displayName, "Deep Linked OA");

  await act(async () => {
    root.unmount();
  });
});

test("useOfficialAccounts keeps a loaded deep-linked profile card when a silent list refresh fails and later recovers", async () => {
  const doc = installDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);

  let listMode = "ok";
  let listCalls = 0;
  let itemCalls = 0;
  let sawLoadingDuringSilent = false;
  let inSilentPhase = false;
  const deepLinked = makeAccount("gh_unfollowed", "Unfollowed OA");

  const client = {
    async officialAccounts() {
      listCalls += 1;
      if (listMode === "fail_503") throw new NativeApiError(503, "service_unavailable");
      return { items: [makeAccount("gh_other", "Other OA")], total: 1 };
    },
    async officialAccount(_account, id) {
      itemCalls += 1;
      assert.equal(id, "gh_unfollowed");
      return deepLinked;
    },
    async officialAccountsFeed() {
      return { items: [], nextCursor: undefined };
    },
    async refreshOfficialAccount(_account, id) {
      return makeAccount(id, id);
    },
  };

  const connection = createFakeConnection(client);
  let latest = null;
  const onChange = (value) => {
    if (inSilentPhase && value.accountsLoading) sawLoadingDuringSilent = true;
    latest = value;
  };
  const root = createRoot(container);

  // 1. Initial list succeeds (without gh_unfollowed) -> per-item fallback loads profile card once.
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: "gh_unfollowed", onChange }));
  });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 20));
  });
  assert.equal(listCalls, 1);
  assert.equal(itemCalls, 1);
  assert.equal(latest.selectedAccount?.id, "gh_unfollowed");
  assert.equal(latest.accountsError, null);

  // 2. Background silent refresh fails with 503 -> card stays, accountsLoading stays false, no second item request.
  inSilentPhase = true;
  listMode = "fail_503";
  await act(async () => {
    connection.emitEvent({ kind: "contact.updated", data: { contactId: "gh_other", source: "remote_sync" } });
    await new Promise((r) => setTimeout(r, 20));
  });
  assert.equal(listCalls, 2);
  assert.equal(sawLoadingDuringSilent, false);
  assert.ok(latest.accountsError);
  assert.equal(latest.selectedAccount?.id, "gh_unfollowed");
  assert.equal(itemCalls, 1);

  // 3. Background silent refresh recovers -> error clears, card stays, still no second item request.
  listMode = "ok";
  await act(async () => {
    connection.emitEvent({ kind: "contact.updated", data: { contactId: "gh_other", source: "remote_sync" } });
    await new Promise((r) => setTimeout(r, 20));
  });
  assert.equal(listCalls, 3);
  assert.equal(sawLoadingDuringSilent, false);
  assert.equal(latest.accountsError, null);
  assert.equal(latest.selectedAccount?.id, "gh_unfollowed");
  assert.equal(itemCalls, 1);

  await act(async () => {
    root.unmount();
  });
});

test("useOfficialAccounts rechecks once on reconnect while routeUnsupported is set, without looping against an older hub", async () => {
  const doc = installDom();
  const container = doc.createElement("div");
  doc.body.appendChild(container);

  let upgraded = false;
  let listCalls = 0;
  let feedCalls = 0;
  const client = {
    async officialAccounts() {
      listCalls += 1;
      if (!upgraded) throw new NativeApiError(404, "request_failed");
      return { items: [makeAccount("gh_alpha", "Alpha OA")], total: 1 };
    },
    async officialAccount(_account, id) {
      return makeAccount(id, "Alpha OA");
    },
    async officialAccountsFeed() {
      feedCalls += 1;
      if (!upgraded) throw new NativeApiError(404, "request_failed");
      return { items: [makeFeedItem("m_1", "gh_alpha", "Upgraded Post")], nextCursor: undefined };
    },
    async refreshOfficialAccount(_account, id) {
      return makeAccount(id, id);
    },
  };

  const connection = createFakeConnection(client);
  let latest = null;
  const onChange = (value) => {
    latest = value;
  };
  const root = createRoot(container);

  // Initial load on older hub -> unsupported, exactly 1 list + 1 feed call.
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: null, connected: true, onChange }));
  });
  assert.equal(latest.routeUnsupported, true);
  assert.equal(listCalls, 1);
  assert.equal(feedCalls, 1);

  // Disconnect -> no requests.
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: null, connected: false, onChange }));
  });
  assert.equal(listCalls, 1);
  assert.equal(feedCalls, 1);

  // Reconnect while hub is still old -> rechecks once, stays unsupported, no request loop.
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: null, connected: true, onChange }));
  });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 30));
  });
  assert.equal(latest.routeUnsupported, true);
  assert.equal(listCalls, 2);
  assert.equal(feedCalls, 2);

  // Disconnect, upgrade hub, reconnect -> rechecks once and clears notice with loaded data.
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: null, connected: false, onChange }));
  });
  upgraded = true;
  await act(async () => {
    root.render(createElement(OfficialAccountsHarness, { connection, selectedId: null, connected: true, onChange }));
  });
  assert.equal(latest.routeUnsupported, false);
  assert.equal(listCalls, 3);
  assert.equal(feedCalls, 3);
  assert.deepEqual(
    latest.accounts.map((a) => a.id),
    ["gh_alpha"],
  );
  assert.deepEqual(
    latest.feedItems.map((item) => item.messageId),
    ["m_1"],
  );

  await act(async () => {
    root.unmount();
  });
});
