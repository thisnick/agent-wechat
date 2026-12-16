import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import ts from "typescript";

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

const { AttachmentTray } = await import("../src/attachment-picker.tsx");
const { PendingBatchAttachment } = await import("../src/pending-media-batch.tsx");

const staged = (id, name, kind) => ({
  id,
  kind,
  file: new File(["fixture"], name, {
    type: kind === "image" ? "image/jpeg" : kind === "video" ? "video/mp4" : "application/pdf",
  }),
});

test("AttachmentTray hides Send as a set below 3 media items, enables it at 3+, and disables with non-media files", () => {
  const two = renderToStaticMarkup(
    createElement(AttachmentTray, {
      draft: { files: [staged("1", "a.jpg", "image"), staged("2", "b.mp4", "video")], quality: "normal", asSet: false },
      remove: () => {},
      quality: () => {},
      asSet: () => {},
    }),
  );
  assert.doesNotMatch(two, /Send as a set/);

  const three = renderToStaticMarkup(
    createElement(AttachmentTray, {
      draft: {
        files: [staged("1", "a.jpg", "image"), staged("2", "b.mp4", "video"), staged("3", "c.jpg", "image")],
        quality: "normal",
        asSet: true,
      },
      remove: () => {},
      quality: () => {},
      asSet: () => {},
    }),
  );
  assert.match(three, /Send as a set/);
  assert.match(three, /About sending as a set/);
  assert.doesNotMatch(three, /disabled=""[^>]*>.*Send as a set/);

  const mixed = renderToStaticMarkup(
    createElement(AttachmentTray, {
      draft: {
        files: [staged("1", "a.jpg", "image"), staged("2", "b.jpg", "image"), staged("3", "c.jpg", "image"), staged("4", "doc.pdf", "file")],
        quality: "normal",
        asSet: false,
      },
      remove: () => {},
      quality: () => {},
      asSet: () => {},
    }),
  );
  assert.match(mixed, /Send as a set/);
  assert.match(mixed, /class="is-disabled"/);
});

test("PendingBatchAttachment renders partial-failure collage with failed tile pills and Retry unsent action", () => {
  const batchItem = {
    key: "batch-1",
    threadId: "sim_mei",
    name: "a.jpg",
    kind: "image",
    size: 5000,
    stage: "job",
    sourceId: "src-1",
    batch: {
      asSet: true,
      uploadedCount: 5,
      items: [
        { name: "a.jpg", kind: "image", size: 1000, sourceId: "src-1" },
        { name: "b.mp4", kind: "video", size: 1000, sourceId: "src-2" },
        { name: "c.jpg", kind: "image", size: 1000, sourceId: "src-3" },
        { name: "d.jpg", kind: "image", size: 1000, sourceId: "src-4" },
        { name: "e.jpg", kind: "image", size: 1000, sourceId: "src-5" },
      ],
    },
    job: {
      id: "job-batch-1",
      accountId: "a",
      kind: "send_batch",
      state: "partial",
      phase: "completed",
      attempts: 1,
      cancelRequested: false,
      retryable: true,
      reason: "upstream_failed",
      assetId: null,
      sourceId: null,
      threadId: "sim_mei",
      serverMessageId: null,
      completedBytes: 3000,
      totalBytes: 5000,
      createdAt: "1700000900",
      updatedAt: "1700000901",
      result: {
        messageIds: ["m1", "m2", "m3"],
        mediaGroup: { id: "g-1", count: 5 },
        items: [
          {
            index: 0,
            kind: "image",
            sourceId: "src-1",
            jobId: "j1",
            state: "accepted",
            serverMessageId: "s1",
            messageId: "m1",
            reason: null,
            retryable: false,
          },
          {
            index: 1,
            kind: "video",
            sourceId: "src-2",
            jobId: "j2",
            state: "accepted",
            serverMessageId: "s2",
            messageId: "m2",
            reason: null,
            retryable: false,
          },
          {
            index: 2,
            kind: "image",
            sourceId: "src-3",
            jobId: "j3",
            state: "accepted",
            serverMessageId: "s3",
            messageId: "m3",
            reason: null,
            retryable: false,
          },
          {
            index: 3,
            kind: "image",
            sourceId: "src-4",
            jobId: "j4",
            state: "failed",
            serverMessageId: null,
            messageId: null,
            reason: "upstream_failed",
            retryable: true,
          },
          {
            index: 4,
            kind: "image",
            sourceId: "src-5",
            jobId: "j5",
            state: "failed",
            serverMessageId: null,
            messageId: null,
            reason: "upstream_failed",
            retryable: true,
          },
        ],
      },
    },
  };
  const fakeOutbox = {
    batchPreviews: () => [],
    cancel: () => {},
    check: () => {},
    retry: () => {},
    dismiss: () => {},
  };
  const html = renderToStaticMarkup(
    createElement(PendingBatchAttachment, {
      item: batchItem,
      outbox: fakeOutbox,
      connection: {},
      messages: [],
    }),
  );
  assert.match(html, /media-collage-grid layout-5/);
  assert.match(html, /3 sent · 2 failed/);
  assert.match(html, /Retry unsent/);
  assert.equal((html.match(/media-collage-status-pill/g) ?? []).length, 2);
});

test("PendingBatchAttachment renders pending quote preview above a quoted media-set collage", () => {
  const quotedBatch = {
    key: "batch-quoted-1",
    threadId: "sim_mei",
    name: "a.jpg",
    kind: "image",
    size: 3000,
    stage: "uploading",
    quote: { messageId: "orig-1", serverId: "9000000000000000101" },
    quotePreview: {
      id: "orig-1",
      senderId: "sim_mei",
      senderName: "Mei Chen",
      direction: "incoming",
      type: WECHAT_MESSAGE_TYPE.TEXT,
      text: "Send the trip photos here",
      createdAt: "1700000100",
    },
    batch: {
      asSet: true,
      uploadedCount: 1,
      items: [
        { name: "a.jpg", kind: "image", size: 1000 },
        { name: "b.jpg", kind: "image", size: 1000 },
        { name: "c.jpg", kind: "image", size: 1000 },
      ],
    },
  };
  const html = renderToStaticMarkup(
    createElement(PendingBatchAttachment, {
      item: quotedBatch,
      outbox: { batchPreviews: () => [], cancel: () => {}, check: () => {}, retry: () => {}, dismiss: () => {} },
      connection: {},
      messages: [],
    }),
  );
  assert.match(html, /class="media-reply"/);
  assert.match(html, /class="pending-quote"/);
  assert.match(html, /Mei Chen/);
  assert.match(html, /Send the trip photos here/);
  assert.match(html, /media-collage-grid layout-3/);
});
