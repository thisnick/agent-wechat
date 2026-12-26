import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import ts from "typescript";
import { HubSession } from "../src/session.ts";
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

const { GroupPinBanner } = await import("../src/group-pin-banner.tsx");
const { GroupPinsProvider, useGroupPins } = await import("../src/group-pins-context.tsx");
const { GroupPinsSection } = await import("../src/group-pins-section.tsx");

function walk(node, predicate, out = []) {
  if (!node) return out;
  if (predicate(node)) out.push(node);
  for (const child of node.childNodes ?? []) walk(child, predicate, out);
  return out;
}

function textOf(node) {
  if (!node) return "";
  if (node.nodeType === 3) return node.nodeValue ?? node._text ?? "";
  if (node.childNodes?.length) return node.childNodes.map(textOf).join("");
  return node._text ?? "";
}

function clickNode(node) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const onClick = propsKey ? node[propsKey]?.onClick : undefined;
  assert.equal(typeof onClick, "function", "expected React onClick handler");
  return onClick({
    type: "click",
    target: node,
    currentTarget: node,
    defaultPrevented: false,
    preventDefault() {
      this.defaultPrevented = true;
    },
    stopPropagation() {},
  });
}

function createDomEnv() {
  const doc = ensureFakeDom();
  if (typeof doc.createElementNS !== "function") {
    doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  }
  const prevCreate = doc.createElement;
  doc.createElement = (tag) => {
    const node = prevCreate(tag);
    node.isConnected = true;
    node.focus = () => {
      doc.activeElement = node;
    };
    node.scrollIntoView = () => {};
    if (tag.toLowerCase() === "dialog") {
      node.open = false;
      node.getBoundingClientRect = () => ({ left: 100, top: 80, right: 500, bottom: 400, width: 400, height: 320 });
      node.showModal = () => {
        node.open = true;
        node.setAttribute("open", "");
      };
      node.close = () => {
        node.open = false;
        node.removeAttribute("open");
      };
    }
    return node;
  };
  const host = doc.createElement("div");
  doc.body.appendChild(host);
  const root = createRoot(host);
  return {
    doc,
    host,
    async render(el) {
      await act(async () => {
        root.render(el);
      });
    },
    async flush(ms = 0) {
      await act(async () => {
        if (ms > 0) await new Promise((resolve) => setTimeout(resolve, ms));
        await Promise.resolve();
        await Promise.resolve();
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      host.parentNode?.removeChild(host);
      doc.createElement = prevCreate;
    },
  };
}

function createFakeSession(client, { account = "acc", selected = "room_1@chatroom" } = {}) {
  const subscribers = new Set();
  const eventListeners = new Set();
  const gapListeners = new Set();
  let state = { account, selected, messages: [], opening: false };
  return {
    client,
    snapshot: () => state,
    subscribe: (listener) => {
      subscribers.add(listener);
      return () => subscribers.delete(listener);
    },
    onEvent: (listener) => {
      eventListeners.add(listener);
      return () => eventListeners.delete(listener);
    },
    onEventGap: (listener) => {
      gapListeners.add(listener);
      return () => gapListeners.delete(listener);
    },
    emitCommitted(message, eventAccount = account) {
      // Mirrors HubSession.consume: emits message.committed before canonical() appends the message.
      for (const listener of eventListeners) {
        listener(
          {
            cursor: "1",
            kind: "message.committed",
            data: { direction: "incoming", messageId: message.id, origin: "live", threadId: message.threadId },
          },
          eventAccount,
        );
      }
      state = { ...state, messages: [...state.messages, message] };
      for (const listener of subscribers) listener();
    },
    prependOlder(messages) {
      state = { ...state, messages: [...messages, ...state.messages] };
      for (const listener of subscribers) listener();
    },
    emitGap(gapAccount = account) {
      for (const listener of gapListeners) listener(gapAccount);
    },
  };
}

function CapturePinsHandle({ onCapture }) {
  onCapture(useGroupPins());
  return null;
}

const baseGroup = {
  id: "room_1@chatroom",
  roomId: "room_1@chatroom",
  displayName: "Design Guild",
  ownerId: "wxid_owner",
  administratorIds: ["wxid_mei"],
  joinApproval: true,
  canMentionAll: true,
  announcement: null,
  isInGroup: true,
  muted: false,
  memberCount: 3,
};

test("remote pin and unpin system notices reload pins debounced by message type, ignoring ordinary messages and scrollback", async () => {
  const env = createDomEnv();
  const remotePin = {
    id: 201,
    messageId: "msg-remote",
    serverId: "2001",
    messageType: 1,
    summary: "Bring trail map",
    senderId: "wxid_mei",
    pinnedById: "wxid_mei",
  };
  let serverPins = [];
  let pinReads = 0;
  const client = {
    groupPins: async () => {
      pinReads += 1;
      return { items: [...serverPins] };
    },
  };
  const session = createFakeSession(client);
  const connection = { session };
  const resolveName = (id) => ({ wxid_mei: "Mei Chen", wxid_owner: "Alex Chen" })[id] ?? id;

  try {
    await env.render(
      createElement(
        GroupPinsProvider,
        {
          connection,
          accountId: "acc",
          group: baseGroup,
          connected: true,
          ownUsername: "wxid_owner",
          detailsOpen: true,
          resolveName,
          onOpenDetails: () => {},
          onCloseDetails: () => {},
          remoteRefreshDebounceMs: 15,
        },
        createElement(GroupPinBanner, { resolveName }),
        createElement(GroupPinsSection, { canManage: true, resolveSender: resolveName }),
      ),
    );
    await env.flush();
    assert.equal(pinReads, 1);
    assert.match(textOf(env.host), /No pinned messages yet/);

    // Ordinary text message must NOT trigger a pin reload.
    await act(async () => {
      session.emitCommitted({ id: "msg-chat-1", threadId: baseGroup.id, type: WECHAT_MESSAGE_TYPE.TEXT, body: "hello" });
    });
    await env.flush(40);
    assert.equal(pinReads, 1, "ordinary chat messages must not reload pins");

    // Historical scrollback containing an older system notice must NOT trigger a pin reload.
    await act(async () => {
      session.prependOlder([{ id: "msg-old-sys", threadId: baseGroup.id, type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, body: "Older notice" }]);
    });
    await env.flush(40);
    assert.equal(pinReads, 1, "older scrollback system rows must not reload pins");

    // Remote pin arrives as a system notice (arbitrary localized/opaque text — matched by type >= 10000, not text).
    serverPins = [remotePin];
    await act(async () => {
      session.emitCommitted({ id: "sys-1", threadId: baseGroup.id, type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, body: "系统提示" });
      session.emitCommitted({ id: "sys-2", threadId: baseGroup.id, type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, body: "另一条系统提示" });
    });
    await env.flush(45);
    assert.equal(pinReads, 2, "rapid system notices must coalesce into one debounced reload");
    assert.match(textOf(env.host), /Bring trail map/);
    assert.match(textOf(env.host), /1 \/ 5/);
    assert.equal(walk(env.host, (n) => n.tagName === "SECTION").length, 1, "pinned banner appears on remote pin");

    // Remote unpin arrives as a system notice -> strip disappears and list returns to empty.
    serverPins = [];
    await act(async () => {
      session.emitCommitted({ id: "sys-3", threadId: baseGroup.id, type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, body: "系统更新" });
    });
    await env.flush(45);
    assert.equal(pinReads, 3);
    assert.equal(walk(env.host, (n) => n.tagName === "SECTION").length, 0, "pinned banner clears on remote unpin");
    assert.match(textOf(env.host), /No pinned messages yet/);

    // Event-stream gap also triggers a reload.
    serverPins = [remotePin];
    await act(async () => {
      session.emitGap("acc");
    });
    await env.flush(45);
    assert.equal(pinReads, 4);
    assert.match(textOf(env.host), /Bring trail map/);
  } finally {
    await env.unmount();
  }
});

test("successful unpin clears loading when a concurrent refresh started while the change was in flight", async () => {
  const env = createDomEnv();
  const pin = { id: 301, messageId: "msg-1", serverId: "3001", messageType: 1, summary: "Only pin", senderId: "wxid_mei", pinnedById: "wxid_owner" };
  let resolveUnpin;
  let listCall = 0;
  const client = {
    groupPins: (_account, _groupId, signal) => {
      listCall += 1;
      if (listCall === 1) return Promise.resolve({ items: [pin] });
      if (listCall === 2) {
        // Concurrent refresh started mid-unpin: never resolves before abort.
        return new Promise((_resolve, reject) => {
          signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")));
        });
      }
      return Promise.resolve({ items: [] });
    },
    unpinGroupMessage: () =>
      new Promise((resolve) => {
        resolveUnpin = () => resolve(pin);
      }),
  };
  const session = createFakeSession(client);
  let handle = null;

  try {
    await env.render(
      createElement(
        GroupPinsProvider,
        {
          connection: { session },
          accountId: "acc",
          group: baseGroup,
          connected: true,
          ownUsername: "wxid_owner",
          detailsOpen: true,
          resolveName: (id) => id,
          onOpenDetails: () => {},
          onCloseDetails: () => {},
        },
        createElement(CapturePinsHandle, {
          onCapture: (value) => {
            handle = value;
          },
        }),
        createElement(GroupPinsSection, { canManage: true, resolveSender: (id) => id }),
      ),
    );
    await env.flush();
    assert.equal(handle.loading, false);

    // Start unpin confirmation and submit.
    await act(async () => {
      handle.requestUnpin(pin);
    });
    const dialog = walk(env.doc.body, (n) => n.tagName === "DIALOG")[0];
    const unpinBtn = walk(dialog, (n) => n.tagName === "BUTTON" && textOf(n) === "Unpin")[0];
    await act(async () => {
      clickNode(unpinBtn);
    });
    assert.equal(handle.busy, true);

    // Start a concurrent refresh while unpin is still in flight -> sets loading = true.
    await act(async () => {
      void handle.refresh();
    });
    assert.equal(handle.loading, true);

    // Resolve unpin -> aborts the in-flight refresh and must clear loading back to false.
    await act(async () => {
      resolveUnpin();
    });
    await env.flush();

    assert.equal(handle.busy, false);
    assert.equal(handle.loading, false, "successful unpin must clear loading after aborting concurrent refresh");
    const refreshBtn = walk(env.host, (n) => n.tagName === "BUTTON" && n.getAttribute?.("aria-label") === "Refresh pinned messages")[0];
    assert.ok(refreshBtn);
    assert.equal(Boolean(refreshBtn.disabled || refreshBtn.getAttribute("disabled") !== null), false, "Refresh button must stay enabled");
    assert.match(textOf(env.host), /No pinned messages yet/);
  } finally {
    await env.unmount();
  }
});

test("older hub returning 404 request_failed hides pinned messages quietly while real errors remain visible", async () => {
  const env = createDomEnv();
  const resolveName = (id) => id;

  // 1. Older hub without /pins route -> 404 request_failed hides section and suppresses red alert.
  let olderReads = 0;
  const olderClient = {
    groupPins: async () => {
      olderReads += 1;
      throw new NativeApiError(404, "request_failed");
    },
  };
  const olderSession = createFakeSession(olderClient);
  let olderHandle = null;

  try {
    await env.render(
      createElement(
        GroupPinsProvider,
        {
          connection: { session: olderSession },
          accountId: "acc",
          group: baseGroup,
          connected: true,
          ownUsername: "wxid_owner",
          detailsOpen: true,
          resolveName,
          onOpenDetails: () => {},
          onCloseDetails: () => {},
          remoteRefreshDebounceMs: 15,
        },
        createElement(CapturePinsHandle, {
          onCapture: (value) => {
            olderHandle = value;
          },
        }),
        createElement(GroupPinBanner, { resolveName }),
        createElement(GroupPinsSection, { canManage: true, resolveSender: resolveName }),
      ),
    );
    await env.flush();

    assert.equal(olderHandle.supported, false);
    assert.equal(olderHandle.canManage, false);
    assert.equal(olderHandle.error, null);
    assert.equal(textOf(env.host), "", "older hub hides pinned section and banner without alert");

    // Subsequent system notices on that older hub do not hammer the missing 404 route.
    await act(async () => {
      olderSession.emitCommitted({ id: "sys-old-hub", threadId: baseGroup.id, type: WECHAT_MESSAGE_TYPE.SYSTEM_MIN, body: "notice" });
    });
    await env.flush(40);
    assert.equal(olderReads, 1);

    // 2. Real backend error (502 group_pins_unavailable) on a new hub still shows the alert.
    const errorClient = {
      groupPins: async () => {
        throw new NativeApiError(502, "group_pins_unavailable");
      },
    };
    const errorSession = createFakeSession(errorClient);
    let errorHandle = null;
    await env.render(
      createElement(
        GroupPinsProvider,
        {
          connection: { session: errorSession },
          accountId: "acc",
          group: baseGroup,
          connected: true,
          ownUsername: "wxid_owner",
          detailsOpen: true,
          resolveName,
          onOpenDetails: () => {},
          onCloseDetails: () => {},
        },
        createElement(CapturePinsHandle, {
          onCapture: (value) => {
            errorHandle = value;
          },
        }),
        createElement(GroupPinsSection, { canManage: true, resolveSender: resolveName }),
      ),
    );
    await env.flush();

    assert.equal(errorHandle.supported, true);
    assert.ok(errorHandle.error);
    assert.equal(walk(env.host, (n) => n.getAttribute?.("role") === "alert").length, 1, "real errors remain visible");
  } finally {
    await env.unmount();
  }
});

test("HubSession refreshes selectedGroup live on remote group.updated (admin change) and metadata.changed (join approval)", async () => {
  let currentGroup = { ...baseGroup, administratorIds: [], joinApproval: false };
  const thread = {
    id: baseGroup.id,
    accountId: "acc",
    peerId: baseGroup.id,
    kind: "group",
    displayName: baseGroup.displayName,
    unreadCount: 0,
    readStateVersion: "1",
    history: {},
  };
  const client = {
    accounts: async () => ({ items: [{ id: "acc", authenticated: true, ownUsername: "wxid_owner", connection: "connected" }] }),
    threads: async () => ({ items: [thread], nextCursor: null, asOfEventCursor: "1" }),
    contacts: async () => ({ items: [], nextCursor: null, asOfEventCursor: "1" }),
    capabilities: async () => ({}),
    messages: async () => ({ items: [], nextCursor: null, sourceGeneration: "1" }),
    group: async () => ({ ...currentGroup }),
    watch: async function* (_account, _cursor, signal) {
      await new Promise((resolve) => signal.addEventListener("abort", resolve, { once: true }));
    },
  };
  const session = new HubSession(client);
  try {
    await session.activate("acc", baseGroup.id);
    assert.deepEqual(session.snapshot().selectedGroup?.administratorIds, []);
    assert.equal(session.snapshot().selectedGroup?.joinApproval, false);

    // Remote administrator change arrives via group.updated.
    currentGroup = { ...currentGroup, administratorIds: ["wxid_mei"] };
    await session.consume(
      { cursor: "2", kind: "group.updated", data: { groupId: baseGroup.id, source: "remote_sync_refresh", membersRefreshed: true } },
      "acc",
    );
    assert.deepEqual(session.snapshot().selectedGroup?.administratorIds, ["wxid_mei"]);

    // Remote join-approval change via metadata.changed (contacts) also refreshes selectedGroup.
    currentGroup = { ...currentGroup, joinApproval: true };
    await session.consume({ cursor: "3", kind: "metadata.changed", data: { kind: "contacts" } }, "acc");
    assert.equal(session.snapshot().selectedGroup?.joinApproval, true);
  } finally {
    session.close();
  }
});

test("failed pin and failed unpin restart a cancelled reload while keeping the dialog and its error intact", async () => {
  const env = createDomEnv();
  const initialPin = { id: 401, messageId: "msg-1", serverId: "4001", messageType: 1, summary: "Initial pin", senderId: "wxid_mei", pinnedById: "wxid_owner" };
  const remotePinAfterPinFail = {
    id: 402,
    messageId: "msg-2",
    serverId: "4002",
    messageType: 1,
    summary: "Remote pin from phone",
    senderId: "wxid_mei",
    pinnedById: "wxid_mei",
  };
  const remotePinAfterUnpinFail = {
    id: 403,
    messageId: "msg-3",
    serverId: "4003",
    messageType: 1,
    summary: "Second remote pin",
    senderId: "wxid_mei",
    pinnedById: "wxid_mei",
  };

  let listCall = 0;
  let serverPins = [initialPin];
  const client = {
    groupPins: (_account, _groupId, signal) => {
      listCall += 1;
      // Calls 2 and 4 are in-flight remote reloads cancelled by Pin / Unpin confirmation.
      if (listCall === 2 || listCall === 4) {
        return new Promise((_resolve, reject) => {
          signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")));
        });
      }
      return Promise.resolve({ items: [...serverPins] });
    },
    pinGroupMessage: async () => {
      throw new NativeApiError(502, "group_pin_rejected");
    },
    unpinGroupMessage: async () => {
      throw new NativeApiError(502, "group_pin_rejected");
    },
  };
  const session = createFakeSession(client);
  let handle = null;

  try {
    await env.render(
      createElement(
        GroupPinsProvider,
        {
          connection: { session },
          accountId: "acc",
          group: baseGroup,
          connected: true,
          ownUsername: "wxid_owner",
          detailsOpen: true,
          resolveName: (id) => id,
          onOpenDetails: () => {},
          onCloseDetails: () => {},
          remoteRefreshDebounceMs: 10,
        },
        createElement(CapturePinsHandle, {
          onCapture: (value) => {
            handle = value;
          },
        }),
        createElement(GroupPinBanner, { resolveName: (id) => id }),
        createElement(GroupPinsSection, { canManage: true, resolveSender: (id) => id }),
      ),
    );
    await env.flush();
    assert.equal(listCall, 1);

    // 1. A remote reload starts (call 2), then user confirms Pin which aborts it and fails with refusal.
    serverPins = [remotePinAfterPinFail, initialPin];
    await act(async () => {
      void handle.refresh();
      handle.requestPin({
        id: "msg-9",
        accountId: "acc",
        threadId: baseGroup.id,
        serverId: "4009",
        type: 1,
        body: "Will be refused",
        direction: "incoming",
        senderId: "wxid_mei",
        createdAt: "2023-11-14T22:15:00Z",
      });
    });
    const pinDialog = walk(env.doc.body, (n) => n.tagName === "DIALOG")[0];
    const pinBtn = walk(pinDialog, (n) => n.tagName === "BUTTON" && textOf(n) === "Pin")[0];
    await act(async () => {
      clickNode(pinBtn);
    });
    await env.flush();

    assert.equal(listCall, 3, "failed Pin must restart the cancelled reload");
    assert.match(textOf(env.host), /Remote pin from phone/, "restarted reload must deliver the remote pin change");
    assert.equal(walk(env.doc.body, (n) => n.tagName === "DIALOG").length, 1, "dialog stays open on failure");
    assert.match(textOf(pinDialog), /refused|owner|administrators/i, "dialog keeps its refusal error");

    // Close the Pin dialog, then repeat for a failed Unpin cancelling an in-flight reload (call 4).
    const cancelPinBtn = walk(pinDialog, (n) => n.tagName === "BUTTON" && textOf(n) === "Cancel")[0];
    await act(async () => {
      clickNode(cancelPinBtn);
    });

    serverPins = [remotePinAfterUnpinFail, remotePinAfterPinFail];
    await act(async () => {
      void handle.refresh();
      handle.requestUnpin(initialPin);
    });
    const unpinDialog = walk(env.doc.body, (n) => n.tagName === "DIALOG")[0];
    const unpinBtn = walk(unpinDialog, (n) => n.tagName === "BUTTON" && textOf(n) === "Unpin")[0];
    await act(async () => {
      clickNode(unpinBtn);
    });
    await env.flush();

    assert.equal(listCall, 5, "failed Unpin must restart the cancelled reload");
    assert.match(textOf(env.host), /Second remote pin/, "restarted reload must deliver the remote pin change after failed unpin");
    assert.equal(walk(env.doc.body, (n) => n.tagName === "DIALOG").length, 1, "unpin dialog stays open on failure");
    assert.match(textOf(unpinDialog), /refused|owner|administrators/i, "unpin dialog keeps its refusal error");
  } finally {
    await env.unmount();
  }
});
