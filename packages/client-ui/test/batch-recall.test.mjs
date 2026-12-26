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

const { batchRecallAttemptKey, batchRecallDisabledReason, canBatchRecallSelection, classifyRecallOperation, parseBatchRecallError, shouldResetBatchRecallKey } =
  await import("../src/batch-recall-helpers.ts");
const { BatchRecallDialog } = await import("../src/batch-recall.tsx");
const { ForwardSelectionBar } = await import("../src/forward-messages.tsx");
const { canSelectMessage } = await import("../src/download-helpers.ts");

function makeMsg(overrides = {}) {
  return {
    id: "m-1",
    accountId: "alex",
    threadId: "mei",
    direction: "outgoing",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    body: "Draft message",
    serverId: "1001",
    createdAt: "2026-12-25T10:00:00Z",
    ...overrides,
  };
}

function walk(node, visit) {
  visit(node);
  for (const child of node.childNodes ?? []) walk(child, visit);
}

function textContent(node) {
  if (node.nodeType === 3) return node.nodeValue ?? "";
  if (node.childNodes?.length) return node.childNodes.map(textContent).join("");
  return typeof node._text === "string" ? node._text : "";
}

function reactProps(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  assert.ok(key, "expected React props on node");
  return node[key];
}

function clickNode(node) {
  reactProps(node).onClick?.({ preventDefault() {}, stopPropagation() {}, currentTarget: node, target: node });
}

function findById(root, id) {
  let found = null;
  walk(root, (node) => {
    if (node.getAttribute?.("id") === id) found = node;
  });
  return found;
}

function findTooltips(root) {
  const result = [];
  walk(root, (node) => {
    if (node.getAttribute?.("role") === "tooltip") result.push(node);
  });
  return result;
}

test("batch recall helpers validate selection, classify per-message outcomes, parse expired details, and preserve idempotency keys on uncertainty", () => {
  const own1 = makeMsg({ id: "m-1", serverId: "1001" });
  const own2 = makeMsg({ id: "m-2", serverId: "1002" });
  const incoming = makeMsg({ id: "m-3", serverId: "1003", direction: "incoming" });
  const noServer = makeMsg({ id: "m-4", serverId: undefined });

  assert.equal(canBatchRecallSelection([own1, own2]), true);
  assert.equal(canBatchRecallSelection([own1, incoming]), false);
  assert.equal(canBatchRecallSelection([own1, noServer]), false);
  assert.match(batchRecallDisabledReason([own1, incoming]) ?? "", /own recent messages/i);
  assert.match(batchRecallDisabledReason([own1, noServer]) ?? "", /can’t be recalled/i);

  // Multi-select admits recallable own messages even when forward/download are disabled.
  assert.equal(canSelectMessage(own1, { forwardEnabled: false, downloadEnabled: false, recallEnabled: true }), true);
  assert.equal(canSelectMessage(incoming, { forwardEnabled: false, downloadEnabled: false, recallEnabled: true }), false);

  // Key stability and reset rules.
  const keyA = batchRecallAttemptKey("alex", "mei", [{ messageId: "m-1", serverId: "1001" }]);
  const keyB = batchRecallAttemptKey("alex", "mei", [{ messageId: "m-1", serverId: "1001" }]);
  assert.equal(keyA, keyB);
  assert.equal(shouldResetBatchRecallKey(new NativeApiError(409, "recall_window_expired", false), false), true);
  assert.equal(shouldResetBatchRecallKey(new NativeApiError(503, "service_stopping", true), false), true);
  assert.equal(shouldResetBatchRecallKey(new NativeApiError(502, "request_failed", true), false), false);
  assert.equal(parseBatchRecallError(new NativeApiError(503, "service_stopping", true)).uncertain, false);
  assert.equal(shouldResetBatchRecallKey(new NativeApiError(408, "request_timeout", true), false), false);
  assert.equal(shouldResetBatchRecallKey(new NativeApiError(429, "rate_limited", true), false), false);
  assert.equal(shouldResetBatchRecallKey(new NativeApiError(409, "operation_in_progress", false), false), false);
  assert.equal(shouldResetBatchRecallKey(new NativeApiError(409, "idempotency_conflict", false), false), false);
  assert.equal(shouldResetBatchRecallKey(new NativeApiError(409, "recall_window_expired", false), true), false);

  assert.equal(parseBatchRecallError(new NativeApiError(408, "request_timeout", true)).uncertain, true);
  assert.equal(parseBatchRecallError(new NativeApiError(429, "rate_limited", true)).uncertain, true);
  assert.equal(parseBatchRecallError(new NativeApiError(409, "operation_in_progress", false)).uncertain, true);
  assert.equal(parseBatchRecallError(new NativeApiError(409, "idempotency_conflict", false)).uncertain, true);

  // Expired batch error parsing.
  const expiredErr = new NativeApiError(409, "recall_window_expired", false, undefined, undefined, [
    { messageId: "m-1", limit: "within_2_minutes" },
    { messageId: "m-2", limit: "within_3_hours" },
  ]);
  const parsed = parseBatchRecallError(expiredErr);
  assert.equal(parsed.uncertain, false);
  assert.equal(parsed.expiredByMessageId.size, 2);
  assert.match(parsed.expiredByMessageId.get("m-1") ?? "", /2 minutes/i);
  assert.match(parsed.expiredByMessageId.get("m-2") ?? "", /3 hours/i);

  // Per-operation classification.
  assert.equal(
    classifyRecallOperation("m-1", "1001", { id: "op-1", accountId: "alex", kind: "message_recall", state: "succeeded", createdAt: "", updatedAt: "" }).state,
    "succeeded",
  );
  assert.equal(
    classifyRecallOperation("m-2", "1002", { id: "op-2", accountId: "alex", kind: "message_recall", state: "needs_review", createdAt: "", updatedAt: "" })
      .state,
    "needs_review",
  );
  const expiredOp = classifyRecallOperation("m-3", "1003", {
    id: "op-3",
    accountId: "alex",
    kind: "message_recall",
    state: "failed",
    result: { code: "recall_window_expired", reason: "within_2_minutes" },
    createdAt: "",
    updatedAt: "",
  });
  assert.equal(expiredOp.state, "expired");
  assert.match(expiredOp.detail ?? "", /2 minutes/i);
});

test("ForwardSelectionBar places Recall last before Cancel and reveals disabled Recall reason only on hover, focus, or tap", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const docListeners = new Map();
  const prevAdd = doc.addEventListener;
  const prevRemove = doc.removeEventListener;
  doc.addEventListener = (type, fn) => {
    const list = docListeners.get(type) ?? [];
    list.push(fn);
    docListeners.set(type, list);
  };
  doc.removeEventListener = (type, fn) => {
    const list = docListeners.get(type);
    if (!list) return;
    const idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
  };
  const fireDoc = (type, event) => {
    for (const fn of [...(docListeners.get(type) ?? [])]) fn(event);
  };

  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const own1 = makeMsg({ id: "m-1", serverId: "1001" });
  const own2 = makeMsg({ id: "m-2", serverId: "1002" });
  const incoming = makeMsg({ id: "m-3", serverId: "1003", direction: "incoming" });
  let recallClicks = 0;

  const renderBar = async (selectedMessages) => {
    await act(async () => {
      root.render(
        createElement(ForwardSelectionBar, {
          selectedMessages,
          forwardEnabled: true,
          downloadEnabled: true,
          recallEnabled: true,
          onForwardSeparate: () => {},
          onForwardCombine: () => {},
          onDownload: () => {},
          onBatchRecall: () => {
            recallClicks += 1;
          },
          onCancel: () => {},
        }),
      );
    });
  };

  const collectButtons = () => {
    const buttons = [];
    walk(container, (node) => {
      if (node.tagName === "BUTTON") buttons.push(node);
    });
    return buttons;
  };

  try {
    await renderBar([own1, own2]);

    const buttons = collectButtons();
    assert.deepEqual(
      buttons.map((btn) => textContent(btn).trim()),
      ["Forward one by one", "Combine and forward", "Download", "Recall (2)", "Cancel"],
    );
    assert.equal(buttons[3].getAttribute("disabled"), null);
    assert.equal(buttons[3].getAttribute("aria-disabled"), null);
    await act(async () => {
      clickNode(buttons[3]);
    });
    assert.equal(recallClicks, 1);

    // Mixed selection uses aria-disabled (focusable/hoverable/tappable), keeps meta free of inline recall hint,
    // and keeps the reason accessible to screen readers via aria-describedby.
    await renderBar([own1, incoming]);

    const mixedButtons = collectButtons();
    assert.deepEqual(
      mixedButtons.map((btn) => textContent(btn).trim()),
      ["Forward one by one", "Combine and forward", "Download", "Recall", "Cancel"],
    );
    const recallBtn = mixedButtons[3];
    assert.equal(recallBtn.getAttribute("disabled"), null);
    assert.equal(recallBtn.getAttribute("aria-disabled"), "true");
    assert.equal(recallBtn.getAttribute("title"), null);
    let smallCount = 0;
    walk(container, (node) => {
      if (node.tagName === "SMALL") smallCount += 1;
    });
    assert.equal(smallCount, 0, "recall disabled hint must not render as fixed inline text in the bar");
    assert.equal(findTooltips(doc.body).length, 0, "tooltip stays hidden until hover, focus, or tap");

    const closedDescId = recallBtn.getAttribute("aria-describedby");
    assert.ok(closedDescId, "disabled Recall has aria-describedby even before opening");
    assert.match(textContent(findById(container, closedDescId)), /only available for your own recent messages/i);

    // Click / tap opens tooltip without invoking onBatchRecall, and second click closes it.
    await act(async () => {
      reactProps(recallBtn).onPointerDown?.();
      reactProps(recallBtn).onFocus?.();
      clickNode(recallBtn);
    });
    assert.equal(recallClicks, 1, "clicking aria-disabled Recall must not invoke onBatchRecall");
    const tooltips = findTooltips(doc.body);
    assert.equal(tooltips.length, 1);
    assert.match(textContent(tooltips[0]), /only available for your own recent messages/i);
    assert.equal(recallBtn.getAttribute("aria-describedby"), tooltips[0].getAttribute("id"));

    await act(async () => {
      clickNode(recallBtn);
    });
    assert.equal(findTooltips(doc.body).length, 0);

    // Wait for pointerDown release micro-timer before testing keyboard focus.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10));
    });

    // Keyboard focus opens tooltip; Escape dismisses it cleanly.
    await act(async () => {
      reactProps(recallBtn).onFocus?.();
    });
    assert.equal(findTooltips(doc.body).length, 1);

    let escapedDefaultPrevented = false;
    let escapedStopped = false;
    await act(async () => {
      fireDoc("keydown", {
        key: "Escape",
        preventDefault() {
          escapedDefaultPrevented = true;
        },
        stopPropagation() {
          escapedStopped = true;
        },
      });
    });
    assert.equal(escapedDefaultPrevented, true);
    assert.equal(escapedStopped, true);
    assert.equal(findTooltips(doc.body).length, 0);

    // Keyboard focus -> blur closes tooltip.
    await act(async () => {
      reactProps(recallBtn).onFocus?.();
    });
    assert.equal(findTooltips(doc.body).length, 1);
    await act(async () => {
      reactProps(recallBtn).onBlur?.({ relatedTarget: mixedButtons[4] });
    });
    assert.equal(findTooltips(doc.body).length, 0);

    // Mouse hover opens tooltip; pointer leave closes it after hover delay.
    await act(async () => {
      reactProps(recallBtn).onPointerEnter?.({ pointerType: "mouse" });
    });
    assert.equal(findTooltips(doc.body).length, 1);
    await act(async () => {
      reactProps(recallBtn).onPointerLeave?.({ pointerType: "mouse" });
      await new Promise((resolve) => setTimeout(resolve, 150));
    });
    assert.equal(findTooltips(doc.body).length, 0);

    // Empty selection uses plain disabled with no tooltip reason.
    await renderBar([]);
    const emptyButtons = collectButtons();
    assert.notEqual(emptyButtons[3].getAttribute("disabled"), null);
    assert.equal(emptyButtons[3].getAttribute("aria-disabled"), null);
    assert.equal(findTooltips(doc.body).length, 0);
  } finally {
    doc.addEventListener = prevAdd;
    doc.removeEventListener = prevRemove;
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("BatchRecallDialog polls operations and Check status reuses operationIds without re-POSTing", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  if (!globalThis.HTMLElement.prototype.focus) globalThis.HTMLElement.prototype.focus = () => {};
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const own1 = makeMsg({ id: "m-1", serverId: "1001", body: "First draft" });
  const own2 = makeMsg({ id: "m-2", serverId: "1002", body: "Second draft" });
  const attempts = new Map();
  let postCalls = 0;
  let op2PollCount = 0;
  let completedCalls = 0;
  let closedCalls = 0;

  const connection = {
    session: {
      client: {
        async recallMessages(_accountId, targets, idempotencyKey) {
          postCalls += 1;
          assert.equal(targets.length, 2);
          assert.ok(idempotencyKey.length > 0);
          return {
            items: [
              { id: "op-1", accountId: "alex", kind: "message_recall", state: "queued", createdAt: "", updatedAt: "" },
              { id: "op-2", accountId: "alex", kind: "message_recall", state: "queued", createdAt: "", updatedAt: "" },
            ],
          };
        },
        async operation(_accountId, opId) {
          if (opId === "op-1") {
            return { id: "op-1", accountId: "alex", kind: "message_recall", state: "succeeded", createdAt: "", updatedAt: "" };
          }
          op2PollCount += 1;
          if (op2PollCount === 1) {
            return { id: "op-2", accountId: "alex", kind: "message_recall", state: "needs_review", createdAt: "", updatedAt: "" };
          }
          return { id: "op-2", accountId: "alex", kind: "message_recall", state: "succeeded", createdAt: "", updatedAt: "" };
        },
      },
      async refresh() {},
    },
  };

  const findButton = (label) => {
    let found = null;
    walk(doc.body, (node) => {
      if (node.tagName === "BUTTON" && textContent(node).trim() === label) found = node;
    });
    return found;
  };

  try {
    await act(async () => {
      root.render(
        createElement(BatchRecallDialog, {
          connection,
          accountId: "alex",
          sourceThreadId: "mei",
          messages: [own1, own2],
          attempts,
          onClose: () => {
            closedCalls += 1;
          },
          onCompleted: () => {
            completedCalls += 1;
          },
        }),
      );
    });

    const confirmBtn = findButton("Recall 2 messages");
    assert.ok(confirmBtn);
    await act(async () => {
      clickNode(confirmBtn);
    });

    // First round settles op-1 succeeded and op-2 needs_review -> shows Check status.
    assert.equal(postCalls, 1);
    assert.equal(closedCalls, 0);
    const checkBtn = findButton("Check status");
    assert.ok(checkBtn);

    // Clicking Check status polls stored operationIds directly without issuing a second POST.
    await act(async () => {
      clickNode(checkBtn);
    });
    assert.equal(postCalls, 1);
    assert.equal(op2PollCount, 2);
    assert.equal(closedCalls, 1);
    assert.equal(completedCalls, 1);
    assert.equal(attempts.size, 0);
  } finally {
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("BatchRecallDialog uses neutral uncertain title when POST fails with 5xx/timeout or all rows end as needs_review", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  if (!globalThis.HTMLElement.prototype.focus) globalThis.HTMLElement.prototype.focus = () => {};

  const own1 = makeMsg({ id: "m-1", serverId: "1001", body: "First draft" });
  const own2 = makeMsg({ id: "m-2", serverId: "1002", body: "Second draft" });

  async function runScenario(clientImpl) {
    const container = doc.createElement("div");
    doc.body.appendChild(container);
    const root = createRoot(container);
    const findButton = (label) => {
      let found = null;
      walk(doc.body, (node) => {
        if (node.tagName === "BUTTON" && textContent(node).trim() === label) found = node;
      });
      return found;
    };
    try {
      await act(async () => {
        root.render(
          createElement(BatchRecallDialog, {
            connection: { session: { client: clientImpl, async refresh() {} } },
            accountId: "alex",
            sourceThreadId: "mei",
            messages: [own1, own2],
            onClose: () => {},
            onCompleted: () => {},
          }),
        );
      });
      await act(async () => {
        clickNode(findButton("Recall 2 messages"));
      });
      return textContent(doc.body);
    } finally {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    }
  }

  // Case 1: POST returns 502 (uncertain whether recalls were admitted).
  const postUncertainText = await runScenario({
    async recallMessages() {
      throw new NativeApiError(502, "request_failed", true);
    },
    async operation() {
      throw new Error("unused");
    },
  });
  assert.match(postUncertainText, /Recall not confirmed/);
  assert.doesNotMatch(postUncertainText, /Couldn’t recall messages/);

  // Case 2: All operations settle as needs_review (0 confirmed recalled).
  const allNeedsReviewText = await runScenario({
    async recallMessages() {
      return {
        items: [
          { id: "op-1", accountId: "alex", kind: "message_recall", state: "needs_review", createdAt: "", updatedAt: "" },
          { id: "op-2", accountId: "alex", kind: "message_recall", state: "needs_review", createdAt: "", updatedAt: "" },
        ],
      };
    },
    async operation(_account, opId) {
      return { id: opId, accountId: "alex", kind: "message_recall", state: "needs_review", createdAt: "", updatedAt: "" };
    },
  });
  assert.match(allNeedsReviewText, /Recall not confirmed/);
  assert.doesNotMatch(allNeedsReviewText, /Couldn’t recall messages/);

  // Case 3: Definite pre-admission refusal keeps "Couldn't recall messages".
  const definiteRefusalText = await runScenario({
    async recallMessages() {
      throw new NativeApiError(409, "recall_window_expired", false);
    },
    async operation() {
      throw new Error("unused");
    },
  });
  assert.match(definiteRefusalText, /Couldn’t recall messages/);
  assert.doesNotMatch(definiteRefusalText, /Recall not confirmed/);
});
