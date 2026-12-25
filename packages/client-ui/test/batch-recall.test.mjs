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

function clickNode(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  assert.ok(key, "expected React props on button node");
  node[key].onClick?.({ preventDefault() {}, stopPropagation() {}, currentTarget: node, target: node });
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

test("ForwardSelectionBar places Recall last before Cancel: Forward one by one, Combine and forward, Download, Recall, Cancel", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const own1 = makeMsg({ id: "m-1", serverId: "1001" });
  const own2 = makeMsg({ id: "m-2", serverId: "1002" });
  const incoming = makeMsg({ id: "m-3", serverId: "1003", direction: "incoming" });

  try {
    await act(async () => {
      root.render(
        createElement(ForwardSelectionBar, {
          selectedMessages: [own1, own2],
          forwardEnabled: true,
          downloadEnabled: true,
          recallEnabled: true,
          onForwardSeparate: () => {},
          onForwardCombine: () => {},
          onDownload: () => {},
          onBatchRecall: () => {},
          onCancel: () => {},
        }),
      );
    });

    const buttons = [];
    walk(container, (node) => {
      if (node.tagName === "BUTTON") buttons.push(node);
    });
    const labels = buttons.map((btn) => textContent(btn).trim());
    assert.deepEqual(labels, ["Forward one by one", "Combine and forward", "Download", "Recall (2)", "Cancel"]);
    assert.equal(buttons[3].getAttribute("disabled"), null);

    // Mixed selection disables Recall and shows concise hint.
    await act(async () => {
      root.render(
        createElement(ForwardSelectionBar, {
          selectedMessages: [own1, incoming],
          forwardEnabled: true,
          downloadEnabled: true,
          recallEnabled: true,
          onForwardSeparate: () => {},
          onForwardCombine: () => {},
          onDownload: () => {},
          onBatchRecall: () => {},
          onCancel: () => {},
        }),
      );
    });

    const mixedButtons = [];
    walk(container, (node) => {
      if (node.tagName === "BUTTON") mixedButtons.push(node);
    });
    assert.deepEqual(
      mixedButtons.map((btn) => textContent(btn).trim()),
      ["Forward one by one", "Combine and forward", "Download", "Recall", "Cancel"],
    );
    assert.notEqual(mixedButtons[3].getAttribute("disabled"), null);
    assert.match(textContent(container), /only available for your own recent messages/i);
  } finally {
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
