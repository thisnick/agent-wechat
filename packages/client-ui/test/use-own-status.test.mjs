import assert from "node:assert/strict";
import test from "node:test";
import { NativeApiError } from "@agent-wechat/shared";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { isUncertainStatusPublishError, useOwnStatus } from "../src/me/use-own-status.ts";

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

const doc = installDom();

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeStatus(overrides = {}) {
  return {
    statusId: "v2_1",
    iconId: "1011",
    iconLabel: "Coffee",
    text: "initial",
    visibility: { kind: "only_me" },
    createdAt: "2026-12-25T00:00:00Z",
    expiresAt: "2026-12-26T00:00:00Z",
    ...overrides,
  };
}

function OwnStatusProbe({ client, acct, connected = true, onRender }) {
  onRender(useOwnStatus({ session: { client } }, acct, connected));
  return null;
}

async function mountHook(t, client, accountId = "acct-1", initialConnected = true) {
  let latest = null;
  let currentConnected = initialConnected;
  const container = doc.createElement("div");
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
  });
  const render = async () => {
    await act(async () => {
      root.render(
        createElement(OwnStatusProbe, {
          client,
          acct: accountId,
          connected: currentConnected,
          onRender: (value) => {
            latest = value;
          },
        }),
      );
    });
  };
  await render();
  return {
    get current() {
      return latest;
    },
    async setConnected(next) {
      currentConnected = next;
      await render();
    },
  };
}

test("clearing or posting while a refresh is in flight resets refreshing to false", async (t) => {
  const initial = makeStatus();
  const updated = makeStatus({ statusId: "v2_2", text: "updated" });
  const refreshGate1 = deferred();
  const refreshGate2 = deferred();
  let readCount = 0;

  const client = {
    async ownTextStatus(_accountId, signal) {
      readCount += 1;
      if (readCount === 1) return { accountId: "acct-1", status: initial };
      const gate = readCount === 2 ? refreshGate1 : refreshGate2;
      signal?.addEventListener("abort", () => gate.reject(new DOMException("Aborted", "AbortError")));
      return gate.promise;
    },
    async clearOwnTextStatus() {
      return { accountId: "acct-1", cleared: true, clearedStatusId: initial.statusId };
    },
    async setOwnTextStatus() {
      return updated;
    },
  };

  const hook = await mountHook(t, client);
  assert.equal(hook.current.loading, false);
  assert.equal(hook.current.refreshing, false);
  assert.equal(hook.current.status?.statusId, "v2_1");

  // Start a refresh, then clear before the read settles.
  let refreshPromise;
  await act(async () => {
    refreshPromise = hook.current.refresh();
  });
  assert.equal(hook.current.refreshing, true);

  await act(async () => {
    await hook.current.clearStatus();
  });
  await act(async () => {
    await refreshPromise;
  });
  assert.equal(hook.current.refreshing, false);
  assert.equal(hook.current.loading, false);
  assert.equal(hook.current.clearing, false);
  assert.equal(hook.current.status, null);

  // Start another refresh, then post a new status before the read settles.
  await act(async () => {
    refreshPromise = hook.current.refresh();
  });
  assert.equal(hook.current.refreshing, true);

  await act(async () => {
    await hook.current.setStatus({ iconId: "1011", text: "updated", visibility: { kind: "only_me" } }, "k-post-1");
  });
  await act(async () => {
    await refreshPromise;
  });
  assert.equal(hook.current.refreshing, false);
  assert.equal(hook.current.loading, false);
  assert.equal(hook.current.saving, false);
  assert.equal(hook.current.status?.statusId, "v2_2");
});

test("uncertain or timed-out publish re-reads live status while explicit refusals do not", async (t) => {
  const onlyMe = makeStatus({ statusId: "v2_1", text: "old", visibility: { kind: "only_me" } });
  const liveEveryone = makeStatus({ statusId: "v2_2", text: "live", visibility: { kind: "everyone" } });
  let readCount = 0;
  let publishMode = "uncertain";

  const client = {
    async ownTextStatus() {
      readCount += 1;
      return { accountId: "acct-1", status: readCount === 1 ? onlyMe : liveEveryone };
    },
    async setOwnTextStatus() {
      if (publishMode === "uncertain") {
        throw new NativeApiError(502, "text_status_uncertain", "text_status_uncertain");
      }
      if (publishMode === "timeout") {
        throw new TypeError("Failed to fetch");
      }
      throw new NativeApiError(400, "invalid_text_status", "invalid_text_status");
    },
    async clearOwnTextStatus() {
      return { accountId: "acct-1", cleared: false, clearedStatusId: null };
    },
  };

  const hook = await mountHook(t, client);
  assert.equal(readCount, 1);
  assert.equal(hook.current.status?.visibility.kind, "only_me");

  // text_status_uncertain triggers a live re-read so the card updates to the actual live audience.
  await act(async () => {
    await assert.rejects(
      hook.current.setStatus({ iconId: "1011", text: "live", visibility: { kind: "everyone" } }, "k-uncertain-1"),
      (err) => err instanceof NativeApiError && err.code === "text_status_uncertain",
    );
  });
  assert.equal(readCount, 2);
  assert.equal(hook.current.status?.statusId, "v2_2");
  assert.equal(hook.current.status?.visibility.kind, "everyone");
  assert.equal(hook.current.refreshing, false);
  assert.equal(hook.current.saving, false);

  // Network timeout also triggers a live re-read.
  publishMode = "timeout";
  await act(async () => {
    await assert.rejects(hook.current.setStatus({ iconId: "1011", text: "live", visibility: { kind: "everyone" } }, "k-timeout-1"), TypeError);
  });
  assert.equal(readCount, 3);

  // A 400 refusal was rejected before publishing and does not trigger an extra read.
  publishMode = "refused";
  await act(async () => {
    await assert.rejects(
      hook.current.setStatus({ iconId: "1011", text: "bad", visibility: { kind: "only_me" } }, "k-refused-1"),
      (err) => err instanceof NativeApiError && err.code === "invalid_text_status",
    );
  });
  assert.equal(readCount, 3);

  assert.equal(isUncertainStatusPublishError(new NativeApiError(502, "text_status_uncertain", "uncertain")), true);
  assert.equal(isUncertainStatusPublishError(new NativeApiError(504, "gateway_timeout", "timeout")), true);
  assert.equal(isUncertainStatusPublishError(new TypeError("Failed to fetch")), true);
  assert.equal(isUncertainStatusPublishError(new NativeApiError(502, "text_status_rejected", "rejected")), false);
  assert.equal(isUncertainStatusPublishError(new NativeApiError(503, "upstream_unavailable", "offline")), false);
  assert.equal(isUncertainStatusPublishError(new NativeApiError(400, "invalid_text_status", "invalid")), false);
});

test("refresh reports success with live status or failure with readable error", async (t) => {
  const active = makeStatus({ statusId: "v2_live", iconLabel: "Coffee", visibility: { kind: "only_me" } });
  let mode = "none";

  const client = {
    async ownTextStatus() {
      if (mode === "none") return { accountId: "acct-1", status: null };
      if (mode === "active") return { accountId: "acct-1", status: active };
      throw new NativeApiError(503, "upstream_unavailable", "upstream_unavailable");
    },
    async setOwnTextStatus() {
      return active;
    },
    async clearOwnTextStatus() {
      return { accountId: "acct-1", cleared: false, clearedStatusId: null };
    },
  };

  const hook = await mountHook(t, client);
  let res;
  await act(async () => {
    res = await hook.current.refresh();
  });
  assert.deepEqual(res, { ok: true, status: null });

  mode = "active";
  await act(async () => {
    res = await hook.current.refresh();
  });
  assert.deepEqual(res, { ok: true, status: active });

  mode = "fail";
  await act(async () => {
    res = await hook.current.refresh();
  });
  assert.equal(res.ok, false);
  assert.ok(res.error.length > 0);
});

test("useOwnStatus marks plain 404 as routeUnsupported, preserves coded 404/5xx errors, and recovers after hub upgrade", async (t) => {
  const active = makeStatus({ statusId: "v2_upgraded", iconLabel: "Coffee" });
  let mode = "old_hub";

  const client = {
    async ownTextStatus() {
      if (mode === "old_hub") throw new NativeApiError(404, "request_failed");
      if (mode === "coded_404") throw new NativeApiError(404, "account_not_found");
      if (mode === "server_500") throw new NativeApiError(500, "request_failed");
      return { accountId: "acct-1", status: active };
    },
    async setOwnTextStatus() {
      return active;
    },
    async clearOwnTextStatus() {
      return { accountId: "acct-1", cleared: false, clearedStatusId: null };
    },
  };

  const hook = await mountHook(t, client);
  assert.equal(hook.current.routeUnsupported, true);
  assert.equal(hook.current.error, "");
  assert.equal(hook.current.status, null);

  mode = "coded_404";
  await act(async () => {
    await hook.current.refresh();
  });
  assert.equal(hook.current.routeUnsupported, false);
  assert.ok(hook.current.error.length > 0);

  mode = "server_500";
  await act(async () => {
    await hook.current.refresh();
  });
  assert.equal(hook.current.routeUnsupported, false);
  assert.ok(hook.current.error.length > 0);

  mode = "old_hub";
  await act(async () => {
    await hook.current.refresh();
  });
  assert.equal(hook.current.routeUnsupported, true);
  assert.equal(hook.current.error, "");

  mode = "upgraded";
  await act(async () => {
    await hook.current.refresh();
  });
  assert.equal(hook.current.routeUnsupported, false);
  assert.equal(hook.current.error, "");
  assert.equal(hook.current.status?.statusId, "v2_upgraded");
});

test("useOwnStatus rechecks once on reconnect while routeUnsupported is set, without looping against an older hub", async (t) => {
  const active = makeStatus({ statusId: "v2_reconnected", iconLabel: "Coffee" });
  let upgraded = false;
  let statusCalls = 0;

  const client = {
    async ownTextStatus() {
      statusCalls += 1;
      if (!upgraded) throw new NativeApiError(404, "request_failed");
      return { accountId: "acct-1", status: active };
    },
    async setOwnTextStatus() {
      return active;
    },
    async clearOwnTextStatus() {
      return { accountId: "acct-1", cleared: false, clearedStatusId: null };
    },
  };

  // Initial load on older hub -> unsupported, exactly 1 request.
  const hook = await mountHook(t, client, "acct-1", true);
  assert.equal(hook.current.routeUnsupported, true);
  assert.equal(statusCalls, 1);

  // Disconnect -> no request.
  await hook.setConnected(false);
  assert.equal(statusCalls, 1);

  // Reconnect while hub is still old -> rechecks once, stays unsupported, no request loop.
  await hook.setConnected(true);
  await act(async () => {
    await new Promise((r) => setTimeout(r, 30));
  });
  assert.equal(hook.current.routeUnsupported, true);
  assert.equal(statusCalls, 2);

  // Disconnect, upgrade hub, reconnect -> rechecks once and clears notice with live status.
  await hook.setConnected(false);
  upgraded = true;
  await hook.setConnected(true);
  assert.equal(hook.current.routeUnsupported, false);
  assert.equal(hook.current.error, "");
  assert.equal(hook.current.status?.statusId, "v2_reconnected");
  assert.equal(statusCalls, 3);
});
