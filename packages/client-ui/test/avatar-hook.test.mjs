import test from "node:test";
import assert from "node:assert/strict";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { NativeApiError } from "@agent-wechat/shared";
import { AvatarCache } from "../src/avatar-cache.ts";
import { useHubAvatar } from "../src/avatar-hook.ts";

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

const observers = [];
class FakeIntersectionObserver {
  constructor(callback, options) {
    this.callback = callback;
    this.options = options;
    this.targets = new Set();
    this.unobserved = [];
    this.disconnected = false;
    observers.push(this);
  }
  observe(target) {
    this.targets.add(target);
  }
  unobserve(target) {
    this.targets.delete(target);
    this.unobserved.push(target);
  }
  disconnect() {
    this.disconnected = true;
    this.targets.clear();
  }
  emit(entries) {
    this.callback(entries, this);
  }
}

const doc = installDom();
globalThis.IntersectionObserver = FakeIntersectionObserver;

function makeSession(initialOpening = false) {
  let state = { opening: initialOpening };
  const listeners = new Set();
  return {
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    snapshot() {
      return state;
    },
    setOpening(opening) {
      state = { opening };
      listeners.forEach((listener) => listener());
    },
  };
}

function makeFakeCache() {
  const keyListeners = new Map();
  const values = new Map();
  const shows = [];
  const releases = [];
  const ensures = [];
  const key = (account, username) => JSON.stringify([account, username]);
  return {
    shows,
    releases,
    ensures,
    subscribeKey(account, username, listener) {
      const k = key(account, username);
      const set = keyListeners.get(k) ?? new Set();
      keyListeners.set(k, set);
      set.add(listener);
      return () => set.delete(listener);
    },
    get(account, username) {
      return values.get(key(account, username)) ?? "";
    },
    show(account, username) {
      const entry = { account, username, active: true };
      shows.push(entry);
      return () => {
        entry.active = false;
        releases.push(entry);
      };
    },
    async ensure(account, username, visibleOnly = false) {
      ensures.push({ account, username, visibleOnly });
    },
    setUrl(account, username, url) {
      const k = key(account, username);
      values.set(k, url);
      keyListeners.get(k)?.forEach((listener) => listener());
    },
  };
}

test("useHubAvatar shares one IntersectionObserver with 160px preload margin and unobserves cleanly", async (t) => {
  const cache = makeFakeCache();
  const session = makeSession(false);
  const connection = { avatars: cache, session };
  const refs = new Map();
  const renders = new Map();

  function Probe({ account, username }) {
    renders.set(username ?? "", (renders.get(username ?? "") ?? 0) + 1);
    const { element, url } = useHubAvatar(connection, account, username);
    return createElement("span", {
      ref: (node) => {
        element.current = node;
        if (node) refs.set(username ?? "", node);
      },
      "data-url": url,
    });
  }

  const container = doc.createElement("div");
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
  });

  await act(async () => {
    root.render(
      createElement(
        "div",
        null,
        createElement(Probe, { key: "a", account: "acct", username: "alice" }),
        createElement(Probe, { key: "b", account: "acct", username: "bob" }),
        createElement(Probe, { key: "c", account: "acct", username: "carol" }),
      ),
    );
  });

  assert.equal(observers.length, 1);
  const shared = observers[0];
  assert.deepEqual(shared.options, {
    rootMargin: "160px 0px",
    scrollMargin: "160px 0px",
  });
  assert.equal(shared.targets.size, 3);
  assert.equal(cache.shows.length, 0);

  // Zero intersectionRatio does not pin.
  await act(async () => {
    shared.emit([
      { target: refs.get("alice"), isIntersecting: true, intersectionRatio: 0 },
    ]);
  });
  assert.equal(cache.shows.length, 0);

  // Positive intersectionRatio pins only the matching avatar and does not double-ensure.
  await act(async () => {
    shared.emit([
      { target: refs.get("alice"), isIntersecting: true, intersectionRatio: 0.5 },
    ]);
  });
  assert.equal(cache.shows.length, 1);
  assert.equal(cache.shows[0].username, "alice");
  assert.equal(cache.shows[0].active, true);
  assert.equal(cache.ensures.length, 0);

  // Updating alice's URL re-renders only alice, not bob or carol.
  renders.clear();
  await act(async () => {
    cache.setUrl("acct", "alice", "blob:alice-1");
  });
  assert.equal(renders.get("alice"), 1);
  assert.equal(renders.get("bob"), undefined);
  assert.equal(renders.get("carol"), undefined);
  assert.equal(refs.get("alice").getAttribute("data-url"), "blob:alice-1");

  // Unmounting one avatar unobserves its element without disconnecting the shared observer.
  const aliceEl = refs.get("alice");
  await act(async () => {
    root.render(
      createElement(
        "div",
        null,
        createElement(Probe, { key: "b", account: "acct", username: "bob" }),
        createElement(Probe, { key: "c", account: "acct", username: "carol" }),
      ),
    );
  });
  assert.equal(shared.disconnected, false);
  assert.equal(shared.targets.has(aliceEl), false);
  assert.equal(shared.targets.size, 2);
  assert.equal(cache.releases.length, 1);
  assert.equal(cache.shows[0].active, false);
});

test("useHubAvatar keeps visible pin across opening and retries ensure when opening ends", async (t) => {
  const cache = makeFakeCache();
  const session = makeSession(true);
  const connection = { avatars: cache, session };
  let node = null;

  function Probe({ account, username }) {
    const { element, url } = useHubAvatar(connection, account, username);
    return createElement("span", {
      ref: (el) => {
        element.current = el;
        if (el) node = el;
      },
      "data-url": url,
    });
  }

  const container = doc.createElement("div");
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
  });

  await act(async () => {
    root.render(createElement(Probe, { account: "acct", username: "mei" }));
  });

  const shared = observers[0];
  assert.ok(shared.targets.has(node));

  // Transition opening while still offscreen: must not call show() or ensure().
  await act(async () => session.setOpening(false));
  assert.equal(cache.shows.length, 0);
  assert.equal(cache.ensures.length, 0);

  // Enter viewport while opening is true: show() pins once, no extra ensure yet.
  await act(async () => session.setOpening(true));
  await act(async () => {
    shared.emit([{ target: node, isIntersecting: true, intersectionRatio: 1 }]);
  });
  assert.equal(cache.shows.length, 1);
  assert.equal(cache.shows[0].active, true);
  assert.equal(cache.releases.length, 0);
  assert.equal(cache.ensures.length, 0);

  // When opening flips true -> false, pin stays intact and ensure(..., true) retries once.
  await act(async () => session.setOpening(false));
  assert.equal(cache.shows.length, 1);
  assert.equal(cache.shows[0].active, true);
  assert.equal(cache.releases.length, 0);
  assert.deepEqual(cache.ensures, [
    { account: "acct", username: "mei", visibleOnly: true },
  ]);

  // Clearing username unpins and unobserves the element.
  await act(async () => {
    root.render(createElement(Probe, { account: "acct", username: "" }));
  });
  assert.equal(cache.releases.length, 1);
  assert.equal(shared.targets.has(node), false);
});

test("useHubAvatar triggers real AvatarCache refresh once opening ends", async (t) => {
  const session = makeSession(true);
  let refreshes = 0;
  const realCache = new AvatarCache(
    {
      avatar: async () => {
        if (refreshes > 0)
          return {
            bytes: new TextEncoder().encode("avatar-bytes"),
            contentType: "image/png",
          };
        throw new NativeApiError(404, "media_not_cached");
      },
      refreshAvatar: async () => {
        refreshes++;
        return { id: "op-1" };
      },
      operation: async () => ({ state: "succeeded" }),
    },
    Date.now,
    () => !session.snapshot().opening,
  );
  t.after(() => realCache.close());

  let node = null;
  function Probe() {
    const { element, url } = useHubAvatar(
      { avatars: realCache, session },
      "acct",
      "daniel",
    );
    return createElement("span", {
      ref: (el) => {
        element.current = el;
        if (el) node = el;
      },
      "data-url": url,
    });
  }

  const container = doc.createElement("div");
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
  });

  await act(async () => root.render(createElement(Probe)));
  const shared = observers[0];
  await act(async () => {
    shared.emit([{ target: node, isIntersecting: true, intersectionRatio: 1 }]);
  });
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(refreshes, 0);
  assert.equal(node.getAttribute("data-url"), "");

  await act(async () => session.setOpening(false));
  await new Promise((r) => setTimeout(r, 30));
  await act(async () => {});
  assert.equal(refreshes, 1);
  assert.match(node.getAttribute("data-url"), /^blob:/);
});
