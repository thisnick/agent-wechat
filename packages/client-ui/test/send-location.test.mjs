import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { NativeApiError } from "@agent-wechat/shared";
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

const { hasDisallowedLocationChars, isUncertainLocationSendError, parseCoordinate, validateLocationDraft } = await import("../src/send-location-helpers.ts");
const { SendLocationDialog } = await import("../src/send-location-dialog.tsx");
const { readableError } = await import("../src/readable-error.ts");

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
  assert.ok(key, "expected React props on element");
  return node[key];
}

function mountDialog(connection, callbacks = {}) {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  if (!globalThis.HTMLElement.prototype.focus) globalThis.HTMLElement.prototype.focus = () => {};
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  return {
    doc,
    container,
    root,
    async render() {
      await act(async () => {
        root.render(
          createElement(SendLocationDialog, {
            connection,
            account: "alex",
            threadId: "mei",
            close: callbacks.close ?? (() => {}),
          }),
        );
      });
    },
    getControls() {
      const inputs = [];
      const buttons = [];
      let form = null;
      walk(doc.body, (node) => {
        if (node.tagName === "INPUT") inputs.push(node);
        if (node.tagName === "BUTTON") buttons.push(node);
        if (node.tagName === "FORM") form = node;
      });
      return { inputs, buttons, form };
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    },
  };
}

test("location draft validation enforces bounds, single-line text, UTF-8 byte limits, and optional address", () => {
  assert.equal(parseCoordinate("37.7955", -90, 90), 37.7955);
  assert.equal(parseCoordinate("-122.3937", -180, 180), -122.3937);
  assert.equal(parseCoordinate("-0", -90, 90), 0);
  assert.equal(parseCoordinate("90.0001", -90, 90), null);
  assert.equal(parseCoordinate("-180.1", -180, 180), null);
  assert.equal(parseCoordinate("0x10", -90, 90), null);
  assert.equal(parseCoordinate("1e2", -180, 180), null);
  assert.equal(parseCoordinate("", -90, 90), null);

  assert.equal(hasDisallowedLocationChars("Ferry Building"), false);
  assert.equal(hasDisallowedLocationChars("Line 1\nLine 2"), true);
  assert.equal(hasDisallowedLocationChars("Bad\u0000Null"), true);
  assert.equal(hasDisallowedLocationChars("Bad\uffffXml"), true);

  const ok = validateLocationDraft({
    name: "  Ferry Building  ",
    address: "  ",
    latitude: "37.7955",
    longitude: "-122.3937",
    coordinateSystem: "wgs84",
  });
  assert.equal(ok.ok, true);
  if (ok.ok) {
    assert.deepEqual(ok.value, {
      name: "Ferry Building",
      latitude: 37.7955,
      longitude: -122.3937,
      coordinateSystem: "wgs84",
    });
  }

  const withAddress = validateLocationDraft({
    name: "Example Tower",
    address: "1 Example Road, Shanghai",
    latitude: "31.1774",
    longitude: "121.5272",
    coordinateSystem: "gcj02",
  });
  assert.equal(withAddress.ok, true);
  if (withAddress.ok) {
    assert.equal(withAddress.value.address, "1 Example Road, Shanghai");
    assert.equal(withAddress.value.coordinateSystem, "gcj02");
  }

  assert.equal(validateLocationDraft({ name: "  ", address: "", latitude: "0", longitude: "0", coordinateSystem: "wgs84" }).ok, false);
  assert.equal(validateLocationDraft({ name: "A".repeat(4097), address: "", latitude: "0", longitude: "0", coordinateSystem: "wgs84" }).ok, false);
  assert.equal(validateLocationDraft({ name: "Pin", address: "B".repeat(4097), latitude: "0", longitude: "0", coordinateSystem: "wgs84" }).ok, false);
  assert.equal(validateLocationDraft({ name: "Pin", address: "", latitude: "99.4", longitude: "0", coordinateSystem: "wgs84" }).ok, false);

  assert.equal(isUncertainLocationSendError(new NativeApiError(400, "invalid_location_request", false), false), false);
  assert.equal(isUncertainLocationSendError(new NativeApiError(403, "forbidden", false), false), false);
  assert.equal(isUncertainLocationSendError(new NativeApiError(403, "forbidden", false), true), true);
  assert.equal(isUncertainLocationSendError(new NativeApiError(404, "not_found", false), true), true);
  assert.equal(isUncertainLocationSendError(new NativeApiError(502, "request_failed", true), false), true);
  assert.equal(isUncertainLocationSendError(new TypeError("network lost"), false), true);
  assert.equal(isUncertainLocationSendError(new DOMException("Timed out", "AbortError"), false), true);

  assert.match(readableError(new NativeApiError(400, "invalid_location_request", false)), /place name/i);
});

test("SendLocationDialog uses read-only sendByKey on Check status, preserves key on pre-lookup 401/403, and never re-POSTs", async () => {
  const sendKeys = [];
  const lookupKeys = [];
  let sendCalls = 0;
  let lookupCalls = 0;
  let pollCalls = 0;
  let closed = 0;
  let refreshed = 0;

  const connection = {
    session: {
      client: {
        async sendLocation(_account, request, key) {
          sendCalls += 1;
          sendKeys.push(key);
          assert.equal(request.kind, "location");
          assert.equal(request.coordinateSystem, "gcj02");
          throw new NativeApiError(502, "request_failed", true);
        },
        async sendByKey(_account, key) {
          lookupCalls += 1;
          lookupKeys.push(key);
          if (lookupCalls === 1) {
            // Pre-lookup 403 must NOT discard the idempotency key or unlock the form.
            throw new NativeApiError(403, "forbidden", false);
          }
          return { id: "send-loc-1", clientId: "c-1", state: "queued" };
        },
        async send(_account, sendId) {
          pollCalls += 1;
          assert.equal(sendId, "send-loc-1");
          return { id: "send-loc-1", clientId: "c-1", state: "accepted" };
        },
      },
      async refresh() {
        refreshed += 1;
      },
    },
  };

  const harness = mountDialog(connection, { close: () => (closed += 1) });
  try {
    await harness.render();
    const { inputs, buttons, form } = harness.getControls();

    await act(async () => {
      reactProps(inputs[0]).onChange({ target: { value: "Cedar Bistro" } });
      reactProps(inputs[1]).onChange({ target: { value: "428 Pier Rd" } });
      reactProps(inputs[2]).onChange({ target: { value: "31.2397" } });
      reactProps(inputs[3]).onChange({ target: { value: "121.4906" } });
      const gcjBtn = buttons.find((b) => textContent(b).trim() === "GCJ-02");
      assert.ok(gcjBtn);
      reactProps(gcjBtn).onClick({});
    });

    // First submit encounters 502 -> enters uncertain state and locks inputs.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.equal(sendCalls, 1);
    assert.equal(lookupCalls, 0);
    assert.match(textContent(harness.doc.body), /Check status/);
    assert.notEqual(harness.getControls().inputs[0].getAttribute("disabled"), null);

    // First Check status hits 403 -> shows permission error, keeps inputs locked and preserves same key.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.equal(sendCalls, 1);
    assert.equal(lookupCalls, 1);
    assert.equal(lookupKeys[0], sendKeys[0]);
    assert.match(textContent(harness.doc.body), /send permission/i);
    assert.notEqual(harness.getControls().inputs[0].getAttribute("disabled"), null);

    // Second Check status finds the admitted intent via sendByKey and polls to accepted without re-POSTing.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
      await new Promise((resolve) => setTimeout(resolve, 400));
    });
    assert.equal(sendCalls, 1);
    assert.equal(lookupCalls, 2);
    assert.equal(lookupKeys[1], sendKeys[0]);
    assert.equal(pollCalls, 1);
    assert.equal(closed, 1);
    assert.equal(refreshed, 1);
  } finally {
    await harness.unmount();
  }
});

test("SendLocationDialog unlocks with a new key when sendByKey confirms 404 not_found", async () => {
  const keys = [];
  let closed = 0;

  const connection = {
    session: {
      client: {
        async sendLocation(_account, _request, key) {
          keys.push(key);
          if (keys.length === 1) throw new TypeError("offline");
          return { id: "send-loc-2", clientId: "c-2", state: "accepted" };
        },
        async sendByKey() {
          throw new NativeApiError(404, "not_found", false);
        },
        async send() {
          throw new Error("unexpected poll");
        },
      },
      async refresh() {},
    },
  };

  const harness = mountDialog(connection, { close: () => (closed += 1) });
  try {
    await harness.render();
    const { inputs, form } = harness.getControls();
    await act(async () => {
      reactProps(inputs[0]).onChange({ target: { value: "Pier" } });
      reactProps(inputs[2]).onChange({ target: { value: "37.79" } });
      reactProps(inputs[3]).onChange({ target: { value: "-122.39" } });
    });

    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.match(textContent(harness.doc.body), /Check status/);

    // Check status gets 404 not_found -> unlocks form with clear message and fresh key.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.match(textContent(harness.doc.body), /didn’t receive this location/i);
    assert.equal(harness.getControls().inputs[0].getAttribute("disabled"), null);

    // Explicit second send succeeds under a fresh Idempotency-Key.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.equal(keys.length, 2);
    assert.notEqual(keys[0], keys[1]);
    assert.equal(closed, 1);
  } finally {
    await harness.unmount();
  }
});

test("SendLocationDialog handles 403 refusal, validation errors, terminal failed intents, and needs_review polling", async () => {
  const keys = [];
  let mode = "403";
  let pollState = "failed";
  let sendCalls = 0;
  let pollCalls = 0;
  let closed = 0;

  const connection = {
    session: {
      client: {
        async sendLocation(_account, _request, key) {
          sendCalls += 1;
          keys.push(key);
          if (mode === "403") throw new NativeApiError(403, "forbidden", false);
          if (mode === "op_busy") throw new NativeApiError(409, "operation_in_progress", false);
          return {
            id: `send-${sendCalls}`,
            clientId: `c-${sendCalls}`,
            state: pollState,
            errorCode: pollState === "failed" ? "invalid_location_request" : undefined,
          };
        },
        async sendByKey() {
          throw new NativeApiError(404, "not_found", false);
        },
        async send(_account, sendId) {
          pollCalls += 1;
          return { id: sendId, clientId: "c-poll", state: "accepted" };
        },
      },
      async refresh() {},
    },
  };

  const harness = mountDialog(connection, { close: () => (closed += 1) });
  try {
    await harness.render();
    const { inputs, form } = harness.getControls();

    // Validation error renders and clears on edit.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.match(textContent(harness.doc.body), /Enter a place name/i);
    await act(async () => {
      reactProps(inputs[0]).onChange({ target: { value: "Pier" } });
      reactProps(inputs[2]).onChange({ target: { value: "37.79" } });
      reactProps(inputs[3]).onChange({ target: { value: "-122.39" } });
    });
    assert.doesNotMatch(textContent(harness.doc.body), /Enter a place name/i);

    // First-attempt 403 refusal shows permission error, keeps inputs editable, and mints a fresh key.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.match(textContent(harness.doc.body), /send permission/i);
    assert.equal(harness.getControls().inputs[0].getAttribute("disabled"), null);

    // Terminal failed intent resets key and stays editable.
    mode = "ok";
    pollState = "failed";
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.notEqual(keys[0], keys[1]);
    assert.equal(harness.getControls().inputs[0].getAttribute("disabled"), null);

    // 409 operation_in_progress shows specific operation_in_progress message (not generic lost response).
    mode = "op_busy";
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.match(textContent(harness.doc.body), /operation in progress/i);
    // Clear via sendByKey 404 before testing needs_review polling.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });

    // needs_review intent locks inputs and polls client.send(account, sendId) without calling sendLocation again.
    mode = "ok";
    pollState = "needs_review";
    const sendsBefore = sendCalls;
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.equal(sendCalls, sendsBefore + 1);
    assert.notEqual(harness.getControls().inputs[0].getAttribute("disabled"), null);
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.equal(sendCalls, sendsBefore + 1);
    assert.equal(pollCalls, 1);
    assert.equal(closed, 1);
  } finally {
    await harness.unmount();
  }
});

test("SendLocationDialog preserves key and sendId and locks inputs when the first status poll throws 403 after queued admission", async () => {
  const sendKeys = [];
  let sendCalls = 0;
  let sendByKeyCalls = 0;
  let pollCalls = 0;
  let closed = 0;
  let refreshed = 0;

  const connection = {
    session: {
      client: {
        async sendLocation(_account, _request, key) {
          sendCalls += 1;
          sendKeys.push(key);
          return { id: "send-admitted-1", clientId: "c-admitted-1", state: "queued" };
        },
        async sendByKey() {
          sendByKeyCalls += 1;
          throw new Error("should poll by sendId instead of sendByKey");
        },
        async send(_account, sendId) {
          pollCalls += 1;
          assert.equal(sendId, "send-admitted-1");
          if (pollCalls === 1) throw new NativeApiError(403, "forbidden", false);
          return { id: sendId, clientId: "c-admitted-1", state: "accepted" };
        },
      },
      async refresh() {
        refreshed += 1;
      },
    },
  };

  const harness = mountDialog(connection, { close: () => (closed += 1) });
  try {
    await harness.render();
    const { inputs, form } = harness.getControls();
    await act(async () => {
      reactProps(inputs[0]).onChange({ target: { value: "Harbour Pier" } });
      reactProps(inputs[2]).onChange({ target: { value: "37.7955" } });
      reactProps(inputs[3]).onChange({ target: { value: "-122.3937" } });
    });

    // sendLocation admits the send (`queued`), then the first poll throws 403 -> must lock form & keep sendId/key.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
      await new Promise((resolve) => setTimeout(resolve, 400));
    });
    assert.equal(sendCalls, 1);
    assert.equal(pollCalls, 1);
    assert.equal(sendByKeyCalls, 0);
    assert.equal(closed, 0);
    assert.match(textContent(harness.doc.body), /Check status/);
    assert.match(textContent(harness.doc.body), /send permission/i);
    assert.notEqual(harness.getControls().inputs[0].getAttribute("disabled"), null, "inputs must stay locked after admitted send poll fails");

    // Submitting again checks status via client.send(account, sendId) and never posts a second pin under a new key.
    await act(async () => {
      reactProps(form).onSubmit({ preventDefault() {} });
    });
    assert.equal(sendCalls, 1, "must never re-POST sendLocation after admission");
    assert.equal(sendKeys.length, 1);
    assert.equal(sendByKeyCalls, 0);
    assert.equal(pollCalls, 2);
    assert.equal(closed, 1);
    assert.equal(refreshed, 1);
  } finally {
    await harness.unmount();
  }
});
