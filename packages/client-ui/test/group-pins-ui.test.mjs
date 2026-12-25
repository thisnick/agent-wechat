import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { NativeApiError } from "@agent-wechat/shared";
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

const { GroupAdminControls } = await import("../src/group-admin-controls.tsx");
const { GroupMembersSection } = await import("../src/group-members-section.tsx");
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
  if (typeof globalThis.IntersectionObserver !== "function") {
    globalThis.IntersectionObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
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
    async flush() {
      await act(async () => {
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

const sampleMembers = [
  { id: "wxid_owner", username: "wxid_owner", displayName: "Alex Chen" },
  { id: "wxid_mei", username: "wxid_mei", displayName: "Mei Chen" },
  { id: "wxid_daniel", username: "wxid_daniel", displayName: "Daniel Park" },
];

const fakeAvatarConnection = (client, auth) => ({
  auth,
  avatars: {
    get: () => undefined,
    subscribeKey: () => () => {},
    show: () => () => {},
    ensure: async () => {},
  },
  session: {
    client,
    snapshot: () => ({ opening: false }),
    subscribe: () => () => {},
  },
});

function CapturePinsHandle({ onCapture }) {
  onCapture(useGroupPins());
  return null;
}

test("GroupPinsProvider loads pins, hides implementation jargon for unlinked pins, confirms 5-pin replace, and never auto-retries uncertain errors", async () => {
  const env = createDomEnv();
  const pinCalls = [];
  const pinsList = [
    { id: 103, messageId: "msg-1", serverId: "1001", messageType: 1, summary: "Meeting link", senderId: "wxid_mei", pinnedById: "wxid_owner" },
    { id: 101, messageId: null, serverId: "999", messageType: 1, summary: "Older pin summary", senderId: "wxid_daniel", pinnedById: "wxid_owner" },
  ];
  let mode = "limit";
  const client = {
    groupPins: async () => ({ items: pinsList }),
    pinGroupMessage: async (_account, _groupId, messageId, options) => {
      pinCalls.push({ messageId, replaceEarliest: options?.replaceEarliest });
      if (mode === "limit" && !options?.replaceEarliest) {
        throw new NativeApiError(409, "group_pin_limit_reached", false, undefined, undefined, undefined, pinsList[1]);
      }
      if (mode === "uncertain") {
        throw new NativeApiError(502, "group_pin_uncertain");
      }
      return { id: 104, messageId, serverId: "1004", messageType: 1, summary: "Dinner at 6:30", senderId: "wxid_mei", pinnedById: "wxid_owner" };
    },
    unpinGroupMessage: async () => pinsList[0],
  };

  let handle = null;
  const connection = fakeAvatarConnection(client);
  const resolveName = (id) => ({ wxid_mei: "Mei Chen", wxid_daniel: "Daniel Park", wxid_owner: "Alex Chen" })[id] ?? id;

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
        },
        createElement(CapturePinsHandle, {
          onCapture: (value) => {
            handle = value;
          },
        }),
        createElement(GroupPinBanner, { resolveName }),
        createElement(GroupPinsSection, { canManage: true, resolveSender: resolveName }),
      ),
    );
    await env.flush();

    const bodyText = textOf(env.host);
    assert.match(bodyText, /Meeting link/);
    assert.match(bodyText, /Older pin summary/);
    assert.match(bodyText, /2 \/ 5/);
    assert.doesNotMatch(bodyText, /local history/i, "unlinked pins must not show implementation wording");

    // Trigger pin -> opens confirmation dialog first without calling API yet.
    await act(async () => {
      handle.requestPin({
        id: "msg-4",
        accountId: "acc",
        threadId: "room_1@chatroom",
        serverId: "1004",
        type: 1,
        body: "Dinner at 6:30",
        direction: "incoming",
        senderId: "wxid_mei",
        createdAt: "2023-11-14T22:15:00Z",
      });
    });
    assert.equal(pinCalls.length, 0, "requestPin must confirm before sending POST /pins");

    // Confirm pin -> server returns 409 group_pin_limit_reached -> transitions dialog to replace confirmation.
    const dialogs1 = walk(env.doc.body, (n) => n.tagName === "DIALOG");
    assert.equal(dialogs1.length, 1);
    const pinBtn = walk(dialogs1[0], (n) => n.tagName === "BUTTON" && textOf(n) === "Pin")[0];
    assert.ok(pinBtn);
    await act(async () => {
      clickNode(pinBtn);
    });
    await env.flush();

    assert.equal(pinCalls.length, 1);
    assert.equal(pinCalls[0].replaceEarliest, undefined);
    assert.match(textOf(dialogs1[0]), /Group already has 5 pins/);
    assert.match(textOf(dialogs1[0]), /Older pin summary/);

    // Simulate uncertain outcome on replace -> stays open with alert, does NOT auto-retry.
    mode = "uncertain";
    const replaceBtn = walk(dialogs1[0], (n) => n.tagName === "BUTTON" && textOf(n) === "Replace earliest pin")[0];
    assert.ok(replaceBtn);
    await act(async () => {
      clickNode(replaceBtn);
    });
    await env.flush();
    assert.equal(pinCalls.length, 2);
    assert.equal(pinCalls[1].replaceEarliest, true);
    assert.match(textOf(dialogs1[0]), /Couldn’t confirm the pin change/);

    // Explicit user retry after uncertainty succeeds and closes dialog.
    mode = "ok";
    const replaceBtnAgain = walk(dialogs1[0], (n) => n.tagName === "BUTTON" && textOf(n) === "Replace earliest pin")[0];
    await act(async () => {
      clickNode(replaceBtnAgain);
    });
    await env.flush();
    assert.equal(pinCalls.length, 3);
    assert.equal(walk(env.doc.body, (n) => n.tagName === "DIALOG").length, 0);
  } finally {
    await env.unmount();
  }
});

test("GroupAdminControls and GroupMembersSection enforce owner-only controls, role badges, unknown state, and error handling", async () => {
  const env = createDomEnv();
  const approvalCalls = [];
  let approvalMode = "rejected";
  const client = {
    setGroupJoinApproval: async (_account, _groupId, required) => {
      approvalCalls.push(required);
      if (approvalMode === "rejected") throw new NativeApiError(502, "group_change_rejected");
      if (approvalMode === "uncertain") throw new NativeApiError(502, "group_change_uncertain");
      return { required };
    },
    addGroupAdministrator: async (_a, _g, memberId) => ({ administratorIds: ["wxid_mei", memberId] }),
    removeGroupAdministrator: async () => ({ administratorIds: [] }),
  };
  const connection = fakeAvatarConnection(client);
  const patched = [];

  try {
    // 1. Ordinary member sees Owner/Admin badges and read-only Join approval ("On"), NO Administrators row.
    await env.render(
      createElement(
        "div",
        null,
        createElement(GroupAdminControls, {
          connection,
          account: "acc",
          groupId: baseGroup.id,
          group: baseGroup,
          members: sampleMembers,
          own: "wxid_daniel",
          connected: true,
          refreshing: false,
          onRefreshGroup: async () => {},
          onPatchGroup: async (patch) => {
            patched.push(patch);
          },
        }),
        createElement(GroupMembersSection, {
          connection,
          account: "acc",
          groupId: baseGroup.id,
          group: baseGroup,
          members: sampleMembers,
          own: "wxid_daniel",
          canAdd: false,
          canRemove: false,
          onAdd: () => {},
          onRemove: () => {},
        }),
      ),
    );
    const memberText = textOf(env.host);
    assert.match(memberText, /Owner/);
    assert.match(memberText, /Admin/);
    assert.match(memberText, /Join approval.*On/);
    assert.equal(walk(env.host, (n) => n.tagName === "BUTTON" && textOf(n).includes("Administrators")).length, 0);

    // 2. Owner with unknown joinApproval (null) sees disabled unknown switch and Administrators row.
    await env.render(
      createElement(GroupAdminControls, {
        connection,
        account: "acc",
        groupId: baseGroup.id,
        group: { ...baseGroup, joinApproval: null },
        members: sampleMembers,
        own: "wxid_owner",
        connected: true,
        refreshing: false,
        onRefreshGroup: async () => {},
        onPatchGroup: async (patch) => {
          patched.push(patch);
        },
      }),
    );
    const unknownSwitch = walk(env.host, (n) => n.tagName === "BUTTON" && String(n.getAttribute("class") ?? n.className ?? "").includes("is-unknown"));
    assert.equal(unknownSwitch.length, 1);
    assert.equal(unknownSwitch[0].getAttribute("role"), null);
    assert.equal(walk(env.host, (n) => n.tagName === "BUTTON" && textOf(n).includes("Administrators")).length, 1);

    // 3. Owner toggling Join approval handles refusal (no Try again) and uncertain (explicit Try again, no auto-retry).
    await env.render(
      createElement(GroupAdminControls, {
        connection,
        account: "acc",
        groupId: baseGroup.id,
        group: baseGroup,
        members: sampleMembers,
        own: "wxid_owner",
        connected: true,
        refreshing: false,
        onRefreshGroup: async () => {},
        onPatchGroup: async (patch) => {
          patched.push(patch);
        },
      }),
    );
    const sw = walk(env.host, (n) => n.getAttribute?.("role") === "switch")[0];
    assert.equal(sw.getAttribute("aria-checked"), "true");

    await act(async () => {
      clickNode(sw);
    });
    await env.flush();
    assert.deepEqual(approvalCalls, [false]);
    assert.match(textOf(env.host), /Only the group owner can change join approval/);
    assert.equal(walk(env.host, (n) => n.tagName === "BUTTON" && textOf(n) === "Try again").length, 0, "refusal must not show Try again");

    approvalMode = "uncertain";
    await act(async () => {
      clickNode(sw);
    });
    await env.flush();
    assert.equal(approvalCalls.length, 2);
    assert.match(textOf(env.host), /Couldn’t confirm the change/);
    const tryAgainBtn = walk(env.host, (n) => n.tagName === "BUTTON" && textOf(n) === "Try again")[0];
    assert.ok(tryAgainBtn, "uncertain outcome offers explicit Try again");

    approvalMode = "ok";
    await act(async () => {
      clickNode(tryAgainBtn);
    });
    await env.flush();
    assert.equal(approvalCalls.length, 3);
    assert.deepEqual(patched, [{ joinApproval: false }]);

    // 4. Owner opens Administrators dialog and promotes Daniel Park.
    const adminsRow = walk(env.host, (n) => n.tagName === "BUTTON" && textOf(n).includes("Administrators"))[0];
    await act(async () => {
      clickNode(adminsRow);
    });
    const adminDialogs = walk(env.doc.body, (n) => n.tagName === "DIALOG");
    assert.equal(adminDialogs.length, 1);
    const makeDaniel = walk(adminDialogs[0], (n) => n.getAttribute?.("aria-label") === "Make Daniel Park an administrator")[0];
    assert.ok(makeDaniel);
    await act(async () => {
      clickNode(makeDaniel);
    });
    await env.flush();
    assert.deepEqual(patched[1], { administratorIds: ["wxid_mei", "wxid_daniel"] });
  } finally {
    await env.unmount();
  }
});

test("GroupPinsProvider fences stale refresh against pin commits and disables/closes open dialogs on disconnect or leave", async () => {
  const env = createDomEnv();
  let resolveSlowLoad;
  let loadCalls = 0;
  const oldPin = { id: 101, messageId: "msg-1", serverId: "1001", messageType: 1, summary: "Old pin", senderId: "wxid_mei", pinnedById: "wxid_owner" };
  const newPin = { id: 102, messageId: "msg-2", serverId: "1002", messageType: 1, summary: "Fresh pin", senderId: "wxid_mei", pinnedById: "wxid_owner" };
  const client = {
    groupPins: () => {
      loadCalls += 1;
      if (loadCalls === 1) {
        return new Promise((resolve) => {
          resolveSlowLoad = resolve;
        });
      }
      return Promise.resolve({ items: [newPin, oldPin] });
    },
    pinGroupMessage: async () => newPin,
    unpinGroupMessage: async () => oldPin,
  };
  const connection = fakeAvatarConnection(client);
  const resolveName = (id) => id;
  let handle = null;

  const renderTree = (props = {}) =>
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
        ...props,
      },
      createElement(CapturePinsHandle, {
        onCapture: (value) => {
          handle = value;
        },
      }),
      createElement(GroupPinsSection, { canManage: true, resolveSender: resolveName }),
    );

  try {
    await env.render(renderTree());
    // Pin while initial GET /pins is still pending.
    await act(async () => {
      handle.requestPin({
        id: "msg-2",
        accountId: "acc",
        threadId: "room_1@chatroom",
        serverId: "1002",
        type: 1,
        body: "Fresh pin",
        direction: "incoming",
        senderId: "wxid_mei",
        createdAt: "2023-11-14T22:15:00Z",
      });
    });
    const pinDialog = walk(env.doc.body, (n) => n.tagName === "DIALOG")[0];
    const confirmBtn = walk(pinDialog, (n) => n.tagName === "BUTTON" && textOf(n) === "Pin")[0];
    await act(async () => {
      clickNode(confirmBtn);
    });
    await env.flush();

    // Now the stale initial GET /pins resolves with only [oldPin] — must NOT overwrite Fresh pin.
    await act(async () => {
      resolveSlowLoad({ items: [oldPin] });
    });
    await env.flush();
    assert.match(textOf(env.host), /Fresh pin/, "stale initial refresh must not overwrite newer pin commit");

    // Open a dialog, then disconnect -> confirm button must become disabled.
    await act(async () => {
      handle.requestUnpin(newPin);
    });
    await env.render(renderTree({ connected: false }));
    const openDialog = walk(env.doc.body, (n) => n.tagName === "DIALOG")[0];
    assert.ok(openDialog);
    const unpinBtn = walk(openDialog, (n) => n.tagName === "BUTTON" && textOf(n) === "Unpin")[0];
    assert.equal(Boolean(unpinBtn?.disabled || unpinBtn?.getAttribute("disabled") !== null), true);

    // Leaving the group closes the open dialog.
    await env.render(renderTree({ group: { ...baseGroup, isInGroup: false } }));
    assert.equal(walk(env.doc.body, (n) => n.tagName === "DIALOG").length, 0);
  } finally {
    await env.unmount();
  }
});
