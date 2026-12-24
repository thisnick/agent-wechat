import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { NativeApiError, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { canRetryMediaSubmission, MediaOutbox } from "../src/media-outbox.ts";
import { HubSession, readableError } from "../src/session.ts";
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

const { Pending } = await import("../src/chat-message.tsx");

function walkNodes(root, predicate, out = []) {
  if (!root) return out;
  if (predicate(root)) out.push(root);
  for (const child of root.childNodes ?? []) walkNodes(child, predicate, out);
  return out;
}

function findByTag(root, tagName) {
  const upper = tagName.toUpperCase();
  return walkNodes(root, (node) => node.tagName === upper);
}

function textOf(node) {
  if (!node) return "";
  if (node.nodeType === 3) return String(node.nodeValue ?? node._text ?? "");
  if (node.childNodes?.length) return node.childNodes.map((child) => textOf(child)).join("");
  return typeof node._text === "string" ? node._text : "";
}

async function click(node) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const onClick = propsKey ? node[propsKey]?.onClick : undefined;
  assert.equal(typeof onClick, "function", "expected React onClick handler");
  await act(async () => {
    onClick({ type: "click", target: node, currentTarget: node, preventDefault() {}, stopPropagation() {} });
  });
}

async function renderComponent(element) {
  const doc = ensureFakeDom();
  if (!doc.createElementNS) doc.createElementNS = (_ns, tag) => doc.createElement(tag);
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    root,
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    },
  };
}

const storage = () => {
  let value = [];
  return {
    read: () => structuredClone(value),
    write: (next) => {
      value = structuredClone(next);
    },
  };
};

const page = (items, cursor = "20", nextCursor = null) => ({
  items,
  nextCursor,
  asOfEventCursor: cursor,
  coverage: {},
  sourceGeneration: "1",
});

const job = (overrides = {}) => ({
  id: "job-1",
  accountId: "a",
  kind: "send",
  state: "accepted",
  phase: "completed",
  retryable: false,
  result: {},
  ...overrides,
});

const receipt = (state = "queued", extra = {}) => ({
  id: "send-1",
  accountId: "a",
  destination: "peer",
  state,
  clientId: "client-1",
  serverId: null,
  errorCode: null,
  createdAt: "10",
  ...extra,
});

const file = (name = "photo.jpg", type = "image/jpeg") => new File(["fixture-bytes"], name, { type });

const deferred = () => {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
};

function makeClient(overrides = {}) {
  return {
    threads: async (account) =>
      page([
        {
          id: "peer",
          accountId: account,
          peerId: "peer",
          kind: "direct",
          displayName: "Peer",
          unreadCount: 0,
          readStateVersion: "1",
          history: {},
        },
        {
          id: "room@chatroom",
          accountId: account,
          peerId: "room@chatroom",
          kind: "group",
          displayName: "Team",
          unreadCount: 0,
          readStateVersion: "1",
          history: {},
        },
      ]),
    thread: async (account, id) => ({
      id,
      accountId: account,
      peerId: id,
      kind: id.endsWith("@chatroom") ? "group" : "direct",
      displayName: id.endsWith("@chatroom") ? "Team" : "Peer",
      unreadCount: 0,
      readStateVersion: "1",
      history: {},
    }),
    contacts: async () => page([]),
    capabilities: async () => ({ mediaKinds: [], inlineTextMentions: true, quotedTextSend: true }),
    accounts: async () => ({
      items: [
        { id: "a", authenticated: true },
        { id: "b", authenticated: true },
      ],
    }),
    messages: async () => page([]),
    async *watch(_account, _after, signal) {
      await new Promise((done) => {
        if (signal.aborted) done();
        else signal.addEventListener("abort", done, { once: true });
      });
    },
    ...overrides,
  };
}

test("readableError maps profile_busy and idempotency_key_expired to plain English", () => {
  assert.equal(readableError(new NativeApiError(503, "profile_busy", true)), "This profile is busy right now. Try again in a moment.");
  assert.equal(readableError(new NativeApiError(409, "idempotency_key_expired", false)), "This send’s status is no longer available on the hub.");
});

test("single media: expired key, 5xx, and network errors on Check status stay uncertain", async (t) => {
  const checkErrors = [
    new NativeApiError(409, "idempotency_key_expired", false),
    new NativeApiError(503, "profile_busy", true),
    new NativeApiError(500, "operation_failed", true),
    new Error("network offline"),
  ];
  let retrySubmissions = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "src-1" }),
      sendMedia: async () => {
        retrySubmissions++;
        throw new NativeApiError(503, "profile_busy", true);
      },
      sendByKey: async () => {
        throw checkErrors.shift();
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.send("mei", file(), "image");
  const key = outbox.snapshot()[0].key;
  assert.equal(outbox.snapshot()[0].uncertain, true);
  assert.equal(outbox.snapshot()[0].error, "This profile is busy right now. Try again in a moment.");
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), false);

  for (let i = 0; i < 4; i++) {
    await outbox.check(key);
    const pending = outbox.snapshot()[0];
    assert.equal(pending.stage, "checking");
    assert.equal(pending.uncertain, true);
    assert.equal(canRetryMediaSubmission(pending), false);
    await outbox.retry(key);
  }
  assert.equal(retrySubmissions, 1, "uncertain check errors must never allow retry");
});

test("single media: 404 check -> first request lands -> Retry reuses key and sourceId and returns original job", async (t) => {
  let uploads = 0;
  const submissions = [];
  const hubJobsByKey = new Map();
  let firstRequestLanded = false;
  const quote = { messageId: "m-1", serverId: "9001" };

  const outbox = new MediaOutbox(
    {
      upload: async () => {
        uploads++;
        return { id: "src-video-1" };
      },
      sendMedia: async (account, request, key) => {
        submissions.push({ account, request: structuredClone(request), key });
        if (submissions.length === 1) {
          throw new NativeApiError(503, "profile_busy", true);
        }
        const existing = hubJobsByKey.get(key);
        if (existing) return existing;
        const created = job({ id: "job-second" });
        hubJobsByKey.set(key, created);
        return created;
      },
      sendByKey: async (_account, key) => {
        if (!firstRequestLanded) throw new NativeApiError(404, "not_found", false);
        return hubJobsByKey.get(key);
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.send("mei", file("clip.mp4", "video/mp4"), "video", "original", { quote });
  const key = outbox.snapshot()[0].key;

  await outbox.check(key);
  const afterCheck = outbox.snapshot()[0];
  assert.equal(afterCheck.stage, "failed");
  assert.equal(afterCheck.uncertain, false);
  assert.equal(afterCheck.error, "Not received by the hub. You can try again.");
  assert.equal(canRetryMediaSubmission(afterCheck), true);

  // The delayed first request now lands on the hub before the user clicks Retry.
  firstRequestLanded = true;
  const originalJob = job({ id: "job-original" });
  hubJobsByKey.set(key, originalJob);

  await outbox.retry(key);
  assert.equal(uploads, 1, "Retry must reuse the uploaded sourceId without re-uploading");
  assert.equal(submissions.length, 2);
  assert.equal(submissions[1].key, key, "Retry must reuse the exact same idempotency key");
  assert.deepEqual(submissions[1].request, submissions[0].request, "Retry must send the exact same request payload");
  assert.equal(outbox.snapshot()[0].job.id, "job-original", "Retry must surface the original replayed job");
  assert.equal(outbox.snapshot()[0].stage, "job");
  assert.equal(outbox.snapshot()[0].uncertain, false);
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), false);
});

test("single media: missing upload on Retry asks user to attach the file again and disables Retry", async (t) => {
  let submissions = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "src-gone" }),
      sendMedia: async () => {
        submissions++;
        if (submissions === 1) throw new NativeApiError(503, "profile_busy", true);
        throw new NativeApiError(404, "not_found", false);
      },
      sendByKey: async () => {
        throw new NativeApiError(404, "not_found", false);
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.send("mei", file("report.pdf", "application/pdf"), "file");
  const key = outbox.snapshot()[0].key;
  await outbox.check(key);
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), true);

  await outbox.retry(key);
  const after = outbox.snapshot()[0];
  assert.equal(after.stage, "failed");
  assert.equal(after.uncertain, false);
  assert.equal(after.sourceId, undefined);
  assert.equal(after.error, "The uploaded file is no longer available. Attach it again.");
  assert.equal(canRetryMediaSubmission(after), false);

  await outbox.retry(key);
  assert.equal(submissions, 2, "Retry must be disabled once the upload is gone");
});

test("single media: concurrent Retry clicks submit only once and transient Retry failure returns to uncertain", async (t) => {
  const retryGate = deferred();
  let submissions = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "src-1" }),
      sendMedia: async () => {
        submissions++;
        if (submissions === 1) throw new NativeApiError(503, "profile_busy", true);
        await retryGate.promise;
        throw new Error("connection dropped");
      },
      sendByKey: async () => {
        throw new NativeApiError(404, "not_found", false);
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.send("mei", file(), "image");
  const key = outbox.snapshot()[0].key;
  await outbox.check(key);

  const first = outbox.retry(key);
  const second = outbox.retry(key);
  assert.equal(outbox.snapshot()[0].stage, "submitting");
  retryGate.resolve();
  await Promise.all([first, second]);

  assert.equal(submissions, 2, "concurrent Retry clicks must not send twice");
  const pending = outbox.snapshot()[0];
  assert.equal(pending.stage, "checking");
  assert.equal(pending.uncertain, true);
  assert.equal(pending.sourceId, "src-1");
  assert.equal(canRetryMediaSubmission(pending), false);
});

test("media batch: 404 check -> first request lands -> Retry reuses key and all sourceIds and returns original batch", async (t) => {
  let uploads = 0;
  const submissions = [];
  const hubJobsByKey = new Map();
  let firstRequestLanded = false;
  const quote = { messageId: "m-2", serverId: "9002" };

  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: `src-${++uploads}` }),
      sendMediaBatch: async (account, request, key) => {
        submissions.push({ account, request: structuredClone(request), key });
        if (submissions.length === 1) throw new NativeApiError(503, "profile_busy", true);
        return hubJobsByKey.get(key) ?? job({ id: "batch-second", kind: "send_batch" });
      },
      sendByKey: async (_account, key) => {
        if (!firstRequestLanded) throw new NativeApiError(404, "not_found", false);
        return hubJobsByKey.get(key);
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.sendBatch(
    "mei",
    [
      { file: file("1.jpg", "image/jpeg"), kind: "image" },
      { file: file("2.mp4", "video/mp4"), kind: "video" },
      { file: file("3.jpg", "image/jpeg"), kind: "image" },
    ],
    "original",
    true,
    { quote },
  );
  const key = outbox.snapshot()[0].key;

  await outbox.check(key);
  const afterCheck = outbox.snapshot()[0];
  assert.equal(afterCheck.stage, "failed");
  assert.equal(afterCheck.uncertain, false);
  assert.equal(afterCheck.error, "Not received by the hub. You can try again.");
  assert.equal(canRetryMediaSubmission(afterCheck), true);

  // First request lands before Retry runs.
  firstRequestLanded = true;
  const originalBatch = job({
    id: "batch-original",
    kind: "send_batch",
    result: {
      messageIds: ["m1", "m2", "m3"],
      items: [
        { index: 0, kind: "image", state: "accepted", messageId: "m1" },
        { index: 1, kind: "video", state: "accepted", messageId: "m2" },
        { index: 2, kind: "image", state: "accepted", messageId: "m3" },
      ],
    },
  });
  hubJobsByKey.set(key, originalBatch);

  await outbox.retry(key);
  assert.equal(uploads, 3, "batch Retry must reuse all uploaded sourceIds without re-uploading");
  assert.equal(submissions.length, 2);
  assert.equal(submissions[1].key, key);
  assert.deepEqual(submissions[1].request, submissions[0].request);
  assert.equal(outbox.snapshot()[0].job.id, "batch-original");
  assert.equal(outbox.snapshot()[0].stage, "job");
});

test("media batch: expired key stays uncertain and missing upload on Retry clears sourceIds and asks to attach again", async (t) => {
  let uploads = 0;
  let submissions = 0;
  let checkCount = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: `bsrc-${++uploads}` }),
      sendMediaBatch: async () => {
        submissions++;
        if (submissions === 1) throw new NativeApiError(503, "profile_busy", true);
        throw new NativeApiError(404, "not_found", false);
      },
      sendByKey: async () => {
        checkCount++;
        if (checkCount === 1) throw new NativeApiError(409, "idempotency_key_expired", false);
        throw new NativeApiError(404, "not_found", false);
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.sendBatch(
    "mei",
    [
      { file: file("a.jpg", "image/jpeg"), kind: "image" },
      { file: file("b.jpg", "image/jpeg"), kind: "image" },
    ],
    "normal",
    false,
  );
  const key = outbox.snapshot()[0].key;

  await outbox.check(key);
  assert.equal(outbox.snapshot()[0].uncertain, true);
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), false);

  await outbox.check(key);
  assert.equal(outbox.snapshot()[0].stage, "failed");
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), true);

  await outbox.retry(key);
  const after = outbox.snapshot()[0];
  assert.equal(after.stage, "failed");
  assert.equal(after.uncertain, false);
  assert.equal(after.sourceId, undefined);
  assert.ok(after.batch.items.every((entry) => entry.sourceId === undefined));
  assert.equal(after.error, "The uploaded files are no longer available. Attach them again.");
  assert.equal(canRetryMediaSubmission(after), false);
});

test("text send: expired key, 5xx, and network errors on checkSend stay uncertain", async (t) => {
  const checkErrors = [
    new NativeApiError(409, "idempotency_key_expired", false),
    new NativeApiError(503, "profile_busy", true),
    new NativeApiError(502, "bad_gateway", true),
    new Error("network lost"),
  ];
  let submissions = 0;
  const hub = new HubSession(
    makeClient({
      sendText: async () => {
        submissions++;
        throw new NativeApiError(503, "profile_busy", true);
      },
      sendByKey: async () => {
        throw checkErrors.shift();
      },
    }),
  );
  t.after(() => hub.close());
  await hub.activate("a");
  await hub.select("peer");
  await hub.send("Check me");
  const key = hub.snapshot().sends[0].key;
  assert.equal(hub.snapshot().sends[0].uncertain, true);
  assert.equal(hub.snapshot().sends[0].error, "This profile is busy right now. Try again in a moment.");

  for (let i = 0; i < 4; i++) {
    await hub.checkSend(key);
    const pending = hub.snapshot().sends[0];
    assert.equal(pending.uncertain, true);
    assert.equal(pending.failed, false);
    assert.equal(pending.retrySubmission, undefined);
    await hub.retrySend(key);
  }
  assert.equal(submissions, 1, "uncertain text send must not retry");
});

test("text send: 404 check -> first request lands -> retrySend reuses key, quote, and mentions and returns original intent", async (t) => {
  const target = {
    id: "m-target",
    accountId: "a",
    threadId: "room@chatroom",
    serverId: "5555",
    senderId: "bob",
    direction: "incoming",
    body: "Original note",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    createdAt: "10",
    mentions: { state: "none", userIds: [], self: false, all: false, source: null },
    version: "1",
    media: [],
  };
  const submissions = [];
  const intentsByKey = new Map();
  let firstRequestLanded = false;

  const hub = new HubSession(
    makeClient({
      messages: async () => page([target]),
      sendText: async (account, threadId, text, key, options) => {
        submissions.push({ account, threadId, text, key, options: structuredClone(options) });
        if (submissions.length === 1) throw new NativeApiError(503, "profile_busy", true);
        return intentsByKey.get(key) ?? receipt("queued", { id: "send-second", destination: threadId });
      },
      send: async (_account, id) => [...intentsByKey.values()].find((item) => item.id === id) ?? receipt("queued", { id }),
      sendByKey: async (_account, key) => {
        if (!firstRequestLanded) throw new NativeApiError(404, "not_found", false);
        return intentsByKey.get(key);
      },
    }),
  );
  t.after(() => hub.close());
  await hub.activate("a");
  await hub.select("room@chatroom");

  const text = "@Bob\u2005 see you there";
  const tokens = [{ userId: "bob", label: "Bob", start: 0, end: 5 }];
  await hub.send(text, target, tokens);
  const key = hub.snapshot().sends[0].key;

  await hub.checkSend(key);
  const afterCheck = hub.snapshot().sends[0];
  assert.equal(afterCheck.uncertain, false);
  assert.equal(afterCheck.failed, true);
  assert.equal(afterCheck.retrySubmission, true);
  assert.equal(afterCheck.error, "Not received by the hub. You can try again.");

  // Delayed first request lands before Retry is clicked.
  firstRequestLanded = true;
  const originalIntent = receipt("queued", { id: "send-original", destination: "room@chatroom" });
  intentsByKey.set(key, originalIntent);

  await hub.retrySend(key);
  assert.equal(submissions.length, 2);
  assert.equal(submissions[1].key, key, "text Retry must reuse the exact same idempotency key");
  assert.deepEqual(submissions[1], submissions[0], "text Retry must send the exact same text, quote, and mentions");
  assert.equal(hub.snapshot().sends[0].intent.id, "send-original");
  assert.equal(hub.snapshot().sends[0].uncertain, false);
  assert.equal(hub.snapshot().sends[0].failed, false);
  assert.equal(hub.snapshot().sends[0].retrySubmission, undefined);
});

test("text send: definite refusal on Retry disables Retry and keeps failed state across reload, and dismissSend works", async (t) => {
  const saved = new Map();
  let submissions = 0;
  let lookups = 0;
  const receiptStore = {
    read: (account) => structuredClone(saved.get(account) ?? []),
    write: (account, sends) => saved.set(account, structuredClone(sends)),
  };
  const api = makeClient({
    sendText: async () => {
      submissions++;
      if (submissions === 1) throw new NativeApiError(503, "profile_busy", true);
      throw new NativeApiError(409, "message_recalled", false);
    },
    sendByKey: async () => {
      lookups++;
      throw new NativeApiError(404, "not_found", false);
    },
  });

  const first = new HubSession(api, receiptStore);
  t.after(() => first.close());
  await first.activate("a");
  await first.select("peer");
  await first.send("Reply text");
  const key = first.snapshot().sends[0].key;

  await first.checkSend(key);
  assert.equal(lookups, 1);
  assert.equal(first.snapshot().sends[0].retrySubmission, true);

  await first.retrySend(key);
  const failed = first.snapshot().sends[0];
  assert.equal(failed.uncertain, false);
  assert.equal(failed.failed, true);
  assert.equal(failed.retrySubmission, undefined);
  assert.equal(failed.error, "That message was recalled.");

  // Reloading does not re-poll or re-enable Retry for a definitively refused send.
  first.close();
  const second = new HubSession(api, receiptStore);
  t.after(() => second.close());
  await second.activate("a");
  assert.equal(lookups, 1);
  assert.equal(second.snapshot().sends[0].failed, true);
  assert.equal(second.snapshot().sends[0].retrySubmission, undefined);

  second.dismissSend(key);
  assert.equal(second.snapshot().sends[0].dismissed, true);
});

test("Pending text component renders profile_busy, failed Retry, and non-retryable failure cleanly", async () => {
  let retried = 0;
  const noop = async () => {};

  const uncertainView = await renderComponent(
    createElement(Pending, {
      send: {
        key: "k1",
        text: "Hello",
        threadId: "peer",
        uncertain: true,
        error: "This profile is busy right now. Try again in a moment.",
      },
      check: noop,
      retry: async () => {
        retried++;
      },
      cancel: noop,
      dismiss: () => {},
    }),
  );
  assert.match(textOf(uncertainView.container), /Check the conversation before sending again/);
  assert.match(textOf(uncertainView.container), /This profile is busy right now/);
  assert.deepEqual(
    findByTag(uncertainView.container, "button").map((btn) => textOf(btn)),
    ["Check status", "Dismiss"],
  );
  await uncertainView.unmount();

  const retryableView = await renderComponent(
    createElement(Pending, {
      send: {
        key: "k2",
        text: "Hello",
        threadId: "peer",
        uncertain: false,
        failed: true,
        retrySubmission: true,
        error: "Not received by the hub. You can try again.",
      },
      check: noop,
      retry: async () => {
        retried++;
      },
      cancel: noop,
      dismiss: () => {},
    }),
  );
  assert.match(textOf(retryableView.container), /Not received by the hub\. You can try again\./);
  const retryButtons = findByTag(retryableView.container, "button");
  assert.deepEqual(
    retryButtons.map((btn) => textOf(btn)),
    ["Retry", "Dismiss"],
  );
  await click(retryButtons[0]);
  assert.equal(retried, 1);
  await retryableView.unmount();

  const permanentView = await renderComponent(
    createElement(Pending, {
      send: {
        key: "k3",
        text: "Hello",
        threadId: "peer",
        uncertain: false,
        failed: true,
        error: "That message was recalled.",
      },
      check: noop,
      retry: async () => {
        retried++;
      },
      cancel: noop,
      dismiss: () => {},
    }),
  );
  assert.match(textOf(permanentView.container), /That message was recalled\./);
  assert.deepEqual(
    findByTag(permanentView.container, "button").map((btn) => textOf(btn)),
    ["Dismiss"],
  );
  await permanentView.unmount();
});

test("single media: Retry checks sendByKey before declaring upload gone, recovering finished jobs and keeping expired keys uncertain", async (t) => {
  const originalJob = job({ id: "job-finished-before-cleanup" });
  let submissions = 0;
  let lookups = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "src-cleaned" }),
      sendMedia: async () => {
        submissions++;
        if (submissions === 1) throw new NativeApiError(503, "profile_busy", true);
        // Simulate hub media_source_metadata returning 404 after upload cleanup.
        throw new NativeApiError(404, "not_found", false);
      },
      sendByKey: async () => {
        lookups++;
        if (lookups === 1) throw new NativeApiError(404, "not_found", false);
        return originalJob;
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.send("mei", file("photo.jpg", "image/jpeg"), "image");
  const key = outbox.snapshot()[0].key;
  await outbox.check(key);
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), true);

  await outbox.retry(key);
  assert.equal(lookups, 2, "Retry must verify sendByKey before asking the user to attach again");
  assert.equal(outbox.snapshot()[0].stage, "job");
  assert.equal(outbox.snapshot()[0].job.id, "job-finished-before-cleanup");

  // When sendByKey returns 409 idempotency_key_expired instead of 404, stay uncertain rather than inviting re-attachment.
  let expiredSubmissions = 0;
  let expiredLookups = 0;
  const expiredOutbox = new MediaOutbox(
    {
      upload: async () => ({ id: "src-expired" }),
      sendMedia: async () => {
        expiredSubmissions++;
        if (expiredSubmissions === 1) throw new NativeApiError(503, "profile_busy", true);
        throw new NativeApiError(404, "not_found", false);
      },
      sendByKey: async () => {
        expiredLookups++;
        if (expiredLookups === 1) throw new NativeApiError(404, "not_found", false);
        throw new NativeApiError(409, "idempotency_key_expired", false);
      },
    },
    "a",
    storage(),
  );
  t.after(() => expiredOutbox.close());

  await expiredOutbox.send("mei", file("photo.jpg", "image/jpeg"), "image");
  const expiredKey = expiredOutbox.snapshot()[0].key;
  await expiredOutbox.check(expiredKey);
  await expiredOutbox.retry(expiredKey);
  const afterExpired = expiredOutbox.snapshot()[0];
  assert.equal(afterExpired.stage, "checking");
  assert.equal(afterExpired.uncertain, true);
  assert.equal(canRetryMediaSubmission(afterExpired), false);
  assert.equal(afterExpired.error, "This send’s status is no longer available on the hub.");
});

test("single media: stale check() response from before Retry cannot overwrite a newly-uncertain retry", async (t) => {
  const staleCheckGate = deferred();
  let checkCount = 0;
  let submissions = 0;
  const outbox = new MediaOutbox(
    {
      upload: async () => ({ id: "src-race" }),
      sendMedia: async () => {
        submissions++;
        if (submissions === 1) throw new NativeApiError(503, "profile_busy", true);
        throw new Error("connection lost during retry");
      },
      sendByKey: async () => {
        checkCount++;
        if (checkCount === 1) throw new NativeApiError(404, "not_found", false);
        await staleCheckGate.promise;
        throw new NativeApiError(404, "not_found", false);
      },
    },
    "a",
    storage(),
  );
  t.after(() => outbox.close());

  await outbox.send("mei", file(), "image");
  const key = outbox.snapshot()[0].key;
  await outbox.check(key);
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), true);

  // Start a background check that will return a stale 404 after Retry has already run and gone uncertain.
  const staleCheck = outbox.check(key);
  await outbox.retry(key);
  assert.equal(outbox.snapshot()[0].stage, "checking");
  assert.equal(outbox.snapshot()[0].uncertain, true);
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), false);

  staleCheckGate.resolve();
  await staleCheck;
  assert.equal(outbox.snapshot()[0].stage, "checking");
  assert.equal(outbox.snapshot()[0].uncertain, true);
  assert.equal(canRetryMediaSubmission(outbox.snapshot()[0]), false);
});

test("text send: stale checkSend() 404 cannot overwrite a newly-uncertain retry", async (t) => {
  const staleCheckGate = deferred();
  let checkCount = 0;
  let submissions = 0;
  const hub = new HubSession(
    makeClient({
      sendText: async () => {
        submissions++;
        if (submissions === 1) throw new NativeApiError(503, "profile_busy", true);
        throw new Error("network dropped on retry");
      },
      sendByKey: async () => {
        checkCount++;
        if (checkCount === 1) throw new NativeApiError(404, "not_found", false);
        await staleCheckGate.promise;
        throw new NativeApiError(404, "not_found", false);
      },
    }),
  );
  t.after(() => hub.close());

  await hub.activate("a");
  await hub.select("peer");
  await hub.send("Race check");
  const key = hub.snapshot().sends[0].key;
  await hub.checkSend(key);
  assert.equal(hub.snapshot().sends[0].retrySubmission, true);

  const staleCheck = hub.checkSend(key);
  await hub.retrySend(key);
  assert.equal(hub.snapshot().sends[0].uncertain, true);
  assert.equal(hub.snapshot().sends[0].failed, false);
  assert.equal(hub.snapshot().sends[0].retrySubmission, undefined);

  staleCheckGate.resolve();
  await staleCheck;
  assert.equal(hub.snapshot().sends[0].uncertain, true);
  assert.equal(hub.snapshot().sends[0].failed, false);
  assert.equal(hub.snapshot().sends[0].retrySubmission, undefined);
});

test("text send: switching accounts away and back while retrySend is in flight still updates live state", async (t) => {
  const retryGate = deferred();
  let submissions = 0;
  const saved = new Map();
  const receiptStore = {
    read: (account) => structuredClone(saved.get(account) ?? []),
    write: (account, sends) => saved.set(account, structuredClone(sends)),
  };
  const retriedIntent = receipt("queued", { id: "send-after-switch" });
  const hub = new HubSession(
    makeClient({
      sendText: async () => {
        submissions++;
        if (submissions === 1) throw new NativeApiError(503, "profile_busy", true);
        await retryGate.promise;
        return retriedIntent;
      },
      send: async () => retriedIntent,
      sendByKey: async () => {
        throw new NativeApiError(404, "not_found", false);
      },
    }),
    receiptStore,
  );
  t.after(() => hub.close());

  await hub.activate("a");
  await hub.select("peer");
  await hub.send("Switch test");
  const key = hub.snapshot().sends[0].key;
  await hub.checkSend(key);
  assert.equal(hub.snapshot().sends[0].retrySubmission, true);

  const retryPromise = hub.retrySend(key);
  await hub.activate("b");
  await hub.activate("a");
  retryGate.resolve();
  await retryPromise;

  assert.equal(hub.snapshot().account, "a");
  assert.equal(hub.snapshot().sends[0].intent?.id, "send-after-switch");
  assert.equal(hub.snapshot().sends[0].uncertain, false);
  assert.equal(hub.snapshot().sends[0].failed, false);

  // Subsequent publishes must not clobber the settled retry outcome.
  hub.clearError();
  assert.equal(saved.get("a")[0].intent?.id, "send-after-switch");
});

test("Pending text component clears slow timer when transitioning from failed back to submitting", async () => {
  const realSetTimeout = globalThis.setTimeout;
  const realClearTimeout = globalThis.clearTimeout;
  const timers = new Map();
  let nextTimerId = 1;
  globalThis.setTimeout = (fn, delay, ...args) => {
    if (delay !== 20_000) return realSetTimeout(fn, delay, ...args);
    const id = nextTimerId++;
    timers.set(id, fn);
    return id;
  };
  globalThis.clearTimeout = (id) => {
    if (timers.delete(id)) return;
    realClearTimeout(id);
  };
  try {
    const noop = async () => {};
    const view = await renderComponent(
      createElement(Pending, {
        send: { key: "k-slow", text: "Hello", threadId: "peer" },
        check: noop,
        retry: noop,
        cancel: noop,
        dismiss: () => {},
      }),
    );
    // Trigger the 20s slow timer during initial submitting.
    await act(async () => {
      for (const [id, fn] of [...timers]) {
        timers.delete(id);
        fn();
      }
    });
    assert.deepEqual(
      findByTag(view.container, "button")
        .map((btn) => textOf(btn))
        .filter(Boolean),
      ["Check status"],
    );

    // Move to failed (retryable), then back to submitting as Retry does.
    await act(async () => {
      view.root.render(
        createElement(Pending, {
          send: {
            key: "k-slow",
            text: "Hello",
            threadId: "peer",
            failed: true,
            retrySubmission: true,
            error: "Not received by the hub. You can try again.",
          },
          check: noop,
          retry: noop,
          cancel: noop,
          dismiss: () => {},
        }),
      );
    });
    await act(async () => {
      view.root.render(
        createElement(Pending, {
          send: { key: "k-slow", text: "Hello", threadId: "peer", uncertain: false, failed: false },
          check: noop,
          retry: noop,
          cancel: noop,
          dismiss: () => {},
        }),
      );
    });
    assert.deepEqual(
      findByTag(view.container, "button")
        .map((btn) => textOf(btn))
        .filter(Boolean),
      [],
      "slow state must reset when returning to submitting on Retry",
    );
    await view.unmount();
  } finally {
    globalThis.setTimeout = realSetTimeout;
    globalThis.clearTimeout = realClearTimeout;
  }
});
