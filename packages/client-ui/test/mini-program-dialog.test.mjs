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

const { formatMiniProgramArchive, formatMiniProgramVersion, isValidMiniProgramAppId, miniProgramFilename, resolveMiniProgramAppId, saveMiniProgramPackage } =
  await import("../src/mini-program-helpers.ts");
const { MiniProgramCard, MiniProgramDialog } = await import("../src/mini-program-dialog.tsx");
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

function clickNode(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  assert.ok(key, "expected React props on button");
  node[key].onClick?.({ preventDefault() {}, stopPropagation() {}, currentTarget: node, target: node });
}

function messageWithMiniProgram(id, miniProgram) {
  return {
    id,
    accountId: "alex",
    threadId: "mei",
    direction: "incoming",
    type: 49,
    appMessageType: 33,
    summary: { kind: "mini_program", title: "Coastal Loop", appName: "Trail Map", isProfileCard: false },
    ...(miniProgram ? { miniProgram } : {}),
  };
}

test("Mini Program helpers validate public AppIDs, read single-message miniProgram metadata, and save packages cleanly", async () => {
  assert.equal(isValidMiniProgramAppId("wx0123456789abcdef"), true);
  assert.equal(isValidMiniProgramAppId("wx1234"), false);
  assert.equal(isValidMiniProgramAppId("wx0123456789ABCDEF"), false);
  assert.equal(isValidMiniProgramAppId("gh_0123456789ab@app"), false);
  assert.equal(isValidMiniProgramAppId(undefined), false);

  assert.deepEqual(
    resolveMiniProgramAppId(messageWithMiniProgram("m1", { appId: "wx0123456789abcdef", appUsername: "gh_0123456789ab@app", hasShareToken: false })),
    { status: "found", appId: "wx0123456789abcdef" },
  );
  assert.deepEqual(resolveMiniProgramAppId(messageWithMiniProgram("m2", { appUsername: "gh_0123456789ab@app", hasShareToken: false })), {
    status: "missing_app_id",
  });
  assert.deepEqual(resolveMiniProgramAppId(messageWithMiniProgram("m3", { appId: "wx-not-valid", hasShareToken: false })), {
    status: "missing_app_id",
  });
  assert.deepEqual(resolveMiniProgramAppId(messageWithMiniProgram("m4", undefined)), {
    status: "hub_update_required",
  });

  assert.equal(miniProgramFilename("wx0123456789abcdef", 7), "wx0123456789abcdef-7.wxapkg");
  assert.equal(formatMiniProgramVersion({ version: 7, label: "1.2.0" }), "7 (1.2.0)");
  assert.equal(formatMiniProgramVersion({ version: 7, label: undefined }), "7");
  assert.equal(formatMiniProgramArchive({ sizeBytes: 1024 }), "whole.wxapkg (1 KB)");
  assert.equal(formatMiniProgramArchive({ sizeBytes: undefined }), "whole.wxapkg");

  assert.match(readableError(new NativeApiError(409, "mini_program_package_changed", false)), /newer version/i);
  assert.match(readableError(new NativeApiError(502, "mini_program_rejected", false)), /Mini Program/i);

  // Desktop save propagates boolean (including user cancellation).
  let desktopSaved = null;
  const okDesktop = await saveMiniProgramPackage(new Uint8Array([1, 2, 3]), "demo.wxapkg", {
    useDesktop: true,
    saveDesktopFileFn: async (blob, name) => {
      desktopSaved = { size: blob.size, type: blob.type, name };
      return false;
    },
  });
  assert.equal(okDesktop, false);
  assert.deepEqual(desktopSaved, { size: 3, type: "application/octet-stream", name: "demo.wxapkg" });

  // Web save creates object URL, clicks anchor, and revokes URL after delay.
  const doc = ensureFakeDom();
  let clicked = false;
  let removed = false;
  const origCreate = doc.createElement;
  doc.createElement = (tag) => {
    const el = origCreate(tag);
    el.click = () => {
      clicked = true;
    };
    el.remove = () => {
      removed = true;
    };
    return el;
  };
  const revoked = [];
  try {
    const okWeb = await saveMiniProgramPackage(new Uint8Array([4, 5]), "demo-7.wxapkg", {
      useDesktop: false,
      doc,
      createObjectURL: () => "blob:mock-pkg",
      revokeObjectURL: (u) => revoked.push(u),
      revokeDelayMs: 5,
    });
    assert.equal(okWeb, true);
    assert.equal(clicked, true);
    assert.equal(removed, true);
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.deepEqual(revoked, ["blob:mock-pkg"]);
  } finally {
    doc.createElement = origCreate;
  }
});

test("MiniProgramCard stays read-only without messageId and reads single message to open MiniProgramDialog", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  const readIds = [];
  const lookedUp = [];

  const connection = {
    session: {
      client: {
        async message(accountId, messageId) {
          readIds.push({ accountId, messageId });
          return messageWithMiniProgram(messageId, {
            appId: "wx0123456789abcdef",
            appUsername: "gh_0123456789ab@app",
            pagePath: "pages/route/index?id=42",
            hasShareToken: false,
          });
        },
        async miniProgram(_account, appId) {
          lookedUp.push(appId);
          return {
            appId,
            username: "gh_0123456789ab@app",
            name: "Trail Map",
            description: "Walking routes near you.",
            release: { version: 7, label: "1.2.0", md5: "abc", sizeBytes: 2048, subpackages: [] },
            domains: { request: [], webSocket: [], upload: [], download: [], webView: [] },
          };
        },
        async miniProgramPackage() {
          return new Uint8Array([0xbe, 0x00, 0x01]);
        },
      },
    },
  };

  try {
    // Embedded/read-only cards without messageId stay non-interactive.
    await act(async () => {
      root.render(
        createElement(MiniProgramCard, {
          summary: { kind: "mini_program", title: "Order", appName: "Coffee", isProfileCard: false },
          connection,
          account: "alex",
        }),
      );
    });
    const noIdButtons = [];
    walk(container, (node) => {
      if (node.tagName === "BUTTON") noIdButtons.push(node);
    });
    assert.equal(noIdButtons.length, 0);
    assert.match(textContent(container), /Read-only/);

    // Top-level card with messageId opens dialog, reads single message, and fetches Mini Program info.
    await act(async () => {
      root.render(
        createElement(MiniProgramCard, {
          summary: {
            kind: "mini_program",
            title: "Coastal Loop",
            appName: "Trail Map",
            isProfileCard: false,
          },
          connection,
          account: "alex",
          messageId: "msg-mp-1",
        }),
      );
    });
    let cardBtn = null;
    walk(container, (node) => {
      if (node.tagName === "BUTTON") cardBtn = node;
    });
    assert.ok(cardBtn);
    assert.match(textContent(cardBtn), /Inspect/);
    assert.equal(readIds.length, 0);

    await act(async () => {
      clickNode(cardBtn);
    });
    assert.deepEqual(readIds, [{ accountId: "alex", messageId: "msg-mp-1" }]);
    assert.deepEqual(lookedUp, ["wx0123456789abcdef"]);
    assert.match(textContent(doc.body), /wx0123456789abcdef/);
    assert.match(textContent(doc.body), /gh_0123456789ab@app/);
  } finally {
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("MiniProgramDialog shows a clear message when single-message read lacks a public AppID, and retries on single-message errors", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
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
    // 1) Card with no miniProgram.appId shows a clear calm message and never calls client.miniProgram.
    let lookupCalls = 0;
    await act(async () => {
      root.render(
        createElement(MiniProgramDialog, {
          connection: {
            session: {
              client: {
                async message(_a, id) {
                  return messageWithMiniProgram(id, { appUsername: "gh_0123456789ab@app", hasShareToken: false });
                },
                async miniProgram() {
                  lookupCalls += 1;
                  throw new Error("should not run");
                },
                async miniProgramPackage() {
                  throw new Error("should not run");
                },
              },
            },
          },
          account: "alex",
          messageId: "msg-no-appid",
          onClose: () => {},
        }),
      );
    });
    assert.equal(lookupCalls, 0);
    assert.match(textContent(doc.body), /doesn’t include a public AppID/i);
    assert.equal(findButton("Try again"), null);
    assert.equal(findButton("Download .wxapkg"), null);

    // 1b) Older hub (pre-#1515) omitting message.miniProgram altogether says the hub needs updating instead of missing AppID.
    let olderHubLookupCalls = 0;
    await act(async () => {
      root.render(
        createElement(MiniProgramDialog, {
          connection: {
            session: {
              client: {
                async message(_a, id) {
                  return messageWithMiniProgram(id, undefined);
                },
                async miniProgram() {
                  olderHubLookupCalls += 1;
                  throw new Error("should not run");
                },
                async miniProgramPackage() {
                  throw new Error("should not run");
                },
              },
            },
          },
          account: "alex",
          messageId: "msg-older-hub",
          onClose: () => {},
        }),
      );
    });
    assert.equal(olderHubLookupCalls, 0);
    assert.match(textContent(doc.body), /Update the agent-wechat hub to inspect Mini Program cards\./);
    assert.doesNotMatch(textContent(doc.body), /doesn’t include a public AppID/i);
    assert.equal(findButton("Try again"), null);
    assert.equal(findButton("Download .wxapkg"), null);

    // 2) Transient failure reading the single message offers Try again and succeeds on retry.
    let readAttempts = 0;
    await act(async () => {
      root.render(
        createElement(MiniProgramDialog, {
          connection: {
            session: {
              client: {
                async message(_a, id) {
                  readAttempts += 1;
                  if (readAttempts === 1) throw new NativeApiError(503, "unavailable", true);
                  return messageWithMiniProgram(id, { appId: "wx0123456789abcdef", hasShareToken: false });
                },
                async miniProgram(_a, appId) {
                  return {
                    appId,
                    username: "gh_0123456789ab@app",
                    name: "Trail Map",
                    description: "",
                    release: undefined,
                    domains: { request: [], webSocket: [], upload: [], download: [], webView: [] },
                  };
                },
                async miniProgramPackage() {
                  throw new Error("should not run");
                },
              },
            },
          },
          account: "alex",
          messageId: "msg-retry-read",
          onClose: () => {},
        }),
      );
    });
    const retryBtn = findButton("Try again");
    assert.ok(retryBtn);
    await act(async () => {
      clickNode(retryBtn);
    });
    assert.equal(readAttempts, 2);
    assert.match(textContent(doc.body), /wx0123456789abcdef/);

    // 3) 403 reading the single message shows read permission message without Retry.
    await act(async () => {
      root.render(
        createElement(MiniProgramDialog, {
          connection: {
            session: {
              client: {
                async message() {
                  throw new NativeApiError(403, "forbidden", false);
                },
                async miniProgram() {
                  throw new Error("should not run");
                },
                async miniProgramPackage() {
                  throw new Error("should not run");
                },
              },
            },
          },
          account: "alex",
          messageId: "msg-403-read",
          onClose: () => {},
        }),
      );
    });
    assert.match(textContent(doc.body), /can’t read Mini Program details/i);
    assert.equal(findButton("Try again"), null);
  } finally {
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("MiniProgramDialog reloads cleanly on mini_program_package_changed without re-reading the message, handles failed reload retry, and respects cancelled desktop save", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);

  let readCalls = 0;
  let infoCalls = 0;
  let pkgCalls = 0;
  let saveResult = false;
  const saved = [];

  const connection = {
    session: {
      client: {
        async message(_account, messageId) {
          readCalls += 1;
          return messageWithMiniProgram(messageId, { appId: "wx0123456789abcdef", hasShareToken: false });
        },
        async miniProgram(_account, appId) {
          infoCalls += 1;
          if (infoCalls === 2) {
            // Simulate transient failure during version-change reload.
            throw new NativeApiError(502, "mini_program_rejected", false);
          }
          return {
            appId,
            username: "gh_0123456789ab@app",
            name: "Trail Map",
            description: "Walking routes near you.",
            release: { version: infoCalls === 1 ? 7 : 8, label: infoCalls === 1 ? "1.2.0" : "1.3.0", md5: "abc", sizeBytes: 4096, subpackages: [] },
            domains: { request: [], webSocket: [], upload: [], download: [], webView: [] },
          };
        },
        async miniProgramPackage(_account, _appId, version) {
          pkgCalls += 1;
          if (pkgCalls === 1) {
            assert.equal(version, 7);
            throw new NativeApiError(409, "mini_program_package_changed", false);
          }
          assert.equal(version, 8);
          return new Uint8Array([0xbe, 0x00, 0x01, 0x02]);
        },
      },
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
        createElement(MiniProgramDialog, {
          connection,
          account: "alex",
          messageId: "msg-reload-1",
          onClose: () => {},
          savePackage: async (bytes, filename) => {
            saved.push({ bytes, filename });
            return saveResult;
          },
        }),
      );
    });

    assert.equal(readCalls, 1);
    assert.equal(infoCalls, 1);
    assert.match(textContent(doc.body), /7 \(1\.2\.0\)/);

    // 409 mini_program_package_changed triggers reload which transiently fails -> Download stays disabled and Retry is shown.
    await act(async () => {
      clickNode(findButton("Download .wxapkg"));
    });
    assert.equal(readCalls, 1);
    assert.equal(pkgCalls, 1);
    assert.equal(infoCalls, 2);
    assert.notEqual(findButton("Download .wxapkg").getAttribute("disabled"), null);
    const retryBtn = findButton("Try again");
    assert.ok(retryBtn);

    // Retry reloads version 8 using cached appId, clears stale error, and shows updated status notice.
    await act(async () => {
      clickNode(retryBtn);
    });
    assert.equal(readCalls, 1);
    assert.equal(infoCalls, 3);
    assert.match(textContent(doc.body), /8 \(1\.3\.0\)/);
    assert.match(textContent(doc.body), /Updated to version 8 \(1\.3\.0\)/);
    assert.doesNotMatch(textContent(doc.body), /Reloading Mini Program details/);

    // Cancelled desktop save (returns false) does not show "Saved ...".
    saveResult = false;
    await act(async () => {
      clickNode(findButton("Download .wxapkg"));
    });
    assert.equal(pkgCalls, 2);
    assert.doesNotMatch(textContent(doc.body), /Saved wx0123456789abcdef-8\.wxapkg/);

    // Confirmed save (returns true) shows "Saved ...".
    saveResult = true;
    await act(async () => {
      clickNode(findButton("Download .wxapkg"));
    });
    assert.equal(pkgCalls, 3);
    assert.equal(saved.length, 2);
    assert.match(textContent(doc.body), /Saved wx0123456789abcdef-8\.wxapkg/);
  } finally {
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});

test("MiniProgramDialog handles 403 read refusal, 403 media refusal, missing release, and initial lookup retry", async () => {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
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
    // 1) 403 read refusal on miniProgram lookup shows calm message without Try again button.
    await act(async () => {
      root.render(
        createElement(MiniProgramDialog, {
          connection: {
            session: {
              client: {
                async message(_a, id) {
                  return messageWithMiniProgram(id, { appId: "wx0123456789abcdef", hasShareToken: false });
                },
                async miniProgram() {
                  throw new NativeApiError(403, "forbidden", false);
                },
                async miniProgramPackage() {
                  throw new Error("should not run");
                },
              },
            },
          },
          account: "alex",
          messageId: "msg-403-lookup",
          onClose: () => {},
        }),
      );
    });
    assert.match(textContent(doc.body), /can’t read Mini Program details/i);
    assert.equal(findButton("Try again"), null);

    // 2) Initial transient error on miniProgram lookup offers Retry; Retry loads unreleased program (no Download button).
    let tries = 0;
    await act(async () => {
      root.render(
        createElement(MiniProgramDialog, {
          connection: {
            session: {
              client: {
                async message(_a, id) {
                  return messageWithMiniProgram(id, { appId: "wx1111111111111111", hasShareToken: false });
                },
                async miniProgram(_a, appId) {
                  tries += 1;
                  if (tries === 1) throw new NativeApiError(502, "mini_program_rejected", false);
                  return {
                    appId,
                    username: "gh_0123456789ab@app",
                    name: "Draft App",
                    description: "",
                    release: undefined,
                    domains: { request: [], webSocket: [], upload: [], download: [], webView: [] },
                  };
                },
                async miniProgramPackage() {
                  throw new Error("should not run");
                },
              },
            },
          },
          account: "alex",
          messageId: "msg-unreleased",
          onClose: () => {},
        }),
      );
    });
    const retryBtn = findButton("Try again");
    assert.ok(retryBtn);
    await act(async () => {
      clickNode(retryBtn);
    });
    assert.match(textContent(doc.body), /No released version/i);
    assert.equal(findButton("Download .wxapkg"), null);

    // 3) 403 media refusal keeps metadata visible and disables Download button.
    await act(async () => {
      root.render(
        createElement(MiniProgramDialog, {
          connection: {
            session: {
              client: {
                async message(_a, id) {
                  return messageWithMiniProgram(id, { appId: "wx2222222222222222", hasShareToken: false });
                },
                async miniProgram(_a, appId) {
                  return {
                    appId,
                    username: "gh_0123456789ab@app",
                    name: "Trail Map",
                    description: "Routes",
                    release: { version: 7, label: "1.2.0", md5: "abc", sizeBytes: 1024, subpackages: [] },
                    domains: { request: [], webSocket: [], upload: [], download: [], webView: [] },
                  };
                },
                async miniProgramPackage() {
                  throw new NativeApiError(403, "forbidden", false);
                },
              },
            },
          },
          account: "alex",
          messageId: "msg-403-media",
          onClose: () => {},
        }),
      );
    });
    await act(async () => {
      clickNode(findButton("Download .wxapkg"));
    });
    assert.match(textContent(doc.body), /needs media permission/i);
    assert.match(textContent(doc.body), /Trail Map/);
    assert.notEqual(findButton("Download .wxapkg").getAttribute("disabled"), null);
  } finally {
    await act(async () => {
      root.unmount();
    });
    container.parentNode?.removeChild(container);
  }
});
