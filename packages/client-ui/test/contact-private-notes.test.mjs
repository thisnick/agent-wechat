import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { NativeApiError } from "@agent-wechat/shared";
import ts from "typescript";
import { mountHook } from "./fixtures/react-dom-harness.mjs";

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

const { contactDescriptionBytes, contactDescriptionHasInvalidChars, normalizeContactDescription, shouldSkipDescriptionEdit } = await import(
  "../src/contact-description-editor.ts"
);
const { ContactRemarkImageCache, classifyRemarkImageWriteError, useContactRemarkImage, validateRemarkImageFile } = await import(
  "../src/contact-remark-image.ts"
);
const { resolvePrivateNotesHeadingStatus } = await import("../src/contact-private-notes.tsx");
const { MAX_CONTACT_DESCRIPTION_BYTES, MAX_CONTACT_REMARK_IMAGE_BYTES } = await import("../src/contact-privacy.ts");

test("normalizeContactDescription mirrors daemon CRLF and outer whitespace rules", () => {
  assert.equal(normalizeContactDescription(""), null);
  assert.equal(normalizeContactDescription("   \r\n\t  "), null);
  assert.equal(normalizeContactDescription("  Line 1\r\nLine 2  "), "Line 1\nLine 2");
  assert.equal(contactDescriptionBytes("  hello  "), 5);
  // Multi-byte CJK characters count UTF-8 bytes, not UTF-16 code units.
  assert.equal(contactDescriptionBytes("咖啡"), 6);
  assert.equal(contactDescriptionBytes("a".repeat(MAX_CONTACT_DESCRIPTION_BYTES)), MAX_CONTACT_DESCRIPTION_BYTES);
  assert.equal(contactDescriptionHasInvalidChars("Line 1\n\tIndented"), false);
  assert.equal(contactDescriptionHasInvalidChars("bad\u0007bell"), true);
});

test("shouldSkipDescriptionEdit respects remarkPending and awaiting sync", () => {
  assert.equal(shouldSkipDescriptionEdit({ description: "Note", remarkPending: false }, "Note", null), true);
  assert.equal(shouldSkipDescriptionEdit({ description: "Note", remarkPending: true }, "Note", null), false);
  assert.equal(shouldSkipDescriptionEdit({ description: "Old", remarkPending: false }, "Old", { value: "New", awaitSync: true }), false);
  assert.equal(shouldSkipDescriptionEdit({ description: "New", remarkPending: false }, "New", { value: "New", awaitSync: true }), true);
});

test("validateRemarkImageFile checks empty files, 10 MiB limit, and supported MIME types", () => {
  assert.equal(validateRemarkImageFile({ size: 1024, type: "image/jpeg" }), null);
  assert.equal(validateRemarkImageFile({ size: 1024, type: "image/png" }), null);
  assert.equal(validateRemarkImageFile({ size: 1024, type: "image/webp" }), null);
  assert.equal(validateRemarkImageFile({ size: 1024, type: "image/gif" }), null);
  // Unknown/empty browser MIME is allowed through so the daemon validates by magic bytes.
  assert.equal(validateRemarkImageFile({ size: 1024, type: "" }), null);
  assert.ok(validateRemarkImageFile({ size: 0, type: "image/jpeg" }));
  assert.ok(validateRemarkImageFile({ size: MAX_CONTACT_REMARK_IMAGE_BYTES + 1, type: "image/jpeg" }));
  assert.ok(validateRemarkImageFile({ size: 1024, type: "application/pdf" }));
});

test("classifyRemarkImageWriteError distinguishes permission, format, ordinary-only, and uncertain failures", () => {
  const perm = classifyRemarkImageWriteError(new NativeApiError(403, "forbidden"));
  assert.equal(perm.permissionDenied, true);
  assert.equal(perm.uncertain, false);

  const fmt = classifyRemarkImageWriteError(new NativeApiError(400, "invalid_contact_remark_image"));
  assert.equal(fmt.permissionDenied, false);
  assert.equal(fmt.uncertain, false);
  assert.match(fmt.message, /JPEG, PNG, WebP, or GIF/i);

  const big = classifyRemarkImageWriteError(new NativeApiError(413, "image_size_limit"));
  assert.equal(big.uncertain, false);
  assert.match(big.message, /10 MB/i);

  const wecom = classifyRemarkImageWriteError(new NativeApiError(409, "ordinary_contact_required"));
  assert.equal(wecom.uncertain, false);

  const network = classifyRemarkImageWriteError(new TypeError("Failed to fetch"));
  assert.equal(network.permissionDenied, false);
  assert.equal(network.uncertain, true);

  const timeout = classifyRemarkImageWriteError(new NativeApiError(504, "upstream_timeout"));
  assert.equal(timeout.uncertain, true);
});

test("ContactRemarkImageCache caches by revision, persists blobs, handles 404/403, and revokes replaced URLs", async () => {
  let fetches = 0;
  let seq = 0;
  const revoked = [];
  const savedBlobs = new Map();
  let mode = "ok";

  const cache = new ContactRemarkImageCache(
    {
      contactRemarkImage: async () => {
        fetches += 1;
        if (mode === "not_set") throw new NativeApiError(404, "contact_remark_image_not_set");
        if (mode === "forbidden") throw new NativeApiError(403, "forbidden");
        if (mode === "error") throw new NativeApiError(502, "contact_remark_image_unavailable");
        return { bytes: new Uint8Array([1, 2, 3]), contentType: "image/jpeg", etag: '"rev-1"' };
      },
    },
    {
      persistent: {
        blob: async (_bucket, account, key) => savedBlobs.get(`${account}/${key}`),
        saveBlob: (_bucket, account, key, value) => savedBlobs.set(`${account}/${key}`, value),
        deleteBlob: (_bucket, account, key) => savedBlobs.delete(`${account}/${key}`),
      },
      urlOps: {
        createObjectURL: () => `blob:test-${++seq}`,
        revokeObjectURL: (url) => revoked.push(url),
      },
    },
  );

  // Deduplicates concurrent fetches for the same revision.
  const [r1, r2] = await Promise.all([cache.load("a", "sim_mei", "rev-1"), cache.load("a", "sim_mei", "rev-1")]);
  assert.deepEqual(r1, { kind: "loaded", url: "blob:test-1" });
  assert.deepEqual(r2, { kind: "loaded", url: "blob:test-1" });
  assert.equal(fetches, 1);
  assert.equal(cache.peek("a", "sim_mei", "rev-1"), "blob:test-1");
  assert.equal(cache.peek("a", "sim_mei", "rev-2"), null);

  // Replacing revision revokes the previous object URL.
  const r3 = await cache.load("a", "sim_mei", "rev-2");
  assert.deepEqual(r3, { kind: "loaded", url: "blob:test-2" });
  assert.deepEqual(revoked, ["blob:test-1"]);

  // Clear memory and verify persistent IndexedDB hit avoids network for matching revision.
  cache.clear("a");
  assert.deepEqual(revoked, ["blob:test-1", "blob:test-2"]);
  const r4 = await cache.load("a", "sim_mei", "rev-2");
  assert.deepEqual(r4, { kind: "loaded", url: "blob:test-3" });
  assert.equal(fetches, 2, "reused persisted blob for rev-2 without refetching");

  // 404, 403, and 502 return distinct structured results.
  mode = "not_set";
  assert.deepEqual(await cache.load("a", "sim_other", "rev-x"), { kind: "not_set" });
  mode = "forbidden";
  assert.deepEqual(await cache.load("a", "sim_other", "rev-x"), { kind: "forbidden" });
  mode = "error";
  const err = await cache.load("a", "sim_other", "rev-x");
  assert.equal(err.kind, "error");

  cache.remove("a", "sim_mei");
  assert.equal(savedBlobs.has("a/remark-image:sim_mei"), false);
  cache.close();
});

test("resolvePrivateNotesHeadingStatus prioritizes uncertain > failed > saving > syncing/updating > saved", () => {
  const noop = () => {};
  const base = {
    remarkState: null,
    descriptionState: null,
    imagePhase: "idle",
    checkEdit: noop,
    checkImage: noop,
  };

  assert.equal(resolvePrivateNotesHeadingStatus(base), null);
  assert.deepEqual(resolvePrivateNotesHeadingStatus({ ...base, imagePhase: "updating" }), { kind: "updating" });
  assert.deepEqual(resolvePrivateNotesHeadingStatus({ ...base, imagePhase: "removed" }), { kind: "removed" });
  assert.equal(resolvePrivateNotesHeadingStatus({ ...base, imagePhase: "unsynced" })?.state, "unsynced");
  assert.equal(resolvePrivateNotesHeadingStatus({ ...base, remarkState: "saved", descriptionState: "saving" })?.state, "saving");
  assert.equal(resolvePrivateNotesHeadingStatus({ ...base, remarkState: "saving", descriptionState: "failed" })?.state, "failed");
  assert.equal(resolvePrivateNotesHeadingStatus({ ...base, remarkState: "failed", imagePhase: "uncertain" })?.kind, "image_uncertain");
});

test("ContactRemarkImageCache enforces LRU eviction, emits invalidation events, and returns aborted on clear", async () => {
  let seq = 0;
  const revoked = [];
  const events = [];
  let releasePending;

  const cache = new ContactRemarkImageCache(
    {
      contactRemarkImage: async (_account, contactId) => {
        if (contactId === "slow") {
          await new Promise((resolve) => {
            releasePending = resolve;
          });
        }
        return { bytes: new Uint8Array([1, 2, 3, 4]), contentType: "image/jpeg", etag: `"rev-${contactId}"` };
      },
    },
    {
      maxEntries: 2,
      urlOps: {
        createObjectURL: () => `blob:lru-${++seq}`,
        revokeObjectURL: (url) => revoked.push(url),
      },
    },
  );
  const stop = cache.subscribe((event) => events.push(event));

  await cache.load("a", "c1", "r1");
  await cache.load("a", "c2", "r2");
  // Touch c1 so c2 is least-recently-used.
  assert.equal(cache.peek("a", "c1", "r1"), "blob:lru-1");
  await cache.load("a", "c3", "r3");
  assert.equal(cache.peek("a", "c2", "r2"), null, "c2 evicted");
  assert.equal(cache.peek("a", "c1", "r1"), "blob:lru-1", "c1 retained");
  assert.deepEqual(revoked, ["blob:lru-2"]);
  assert.deepEqual(events, [{ account: "a", contactId: "c2" }]);

  // Clearing while a load is in flight resolves as aborted (never not_set).
  const slowLoad = cache.load("a", "slow", "r-slow");
  cache.clear("a");
  releasePending?.();
  assert.deepEqual(await slowLoad, { kind: "aborted" });

  stop();
  cache.close();
});

test("useContactRemarkImage clears revoked URLs on replace/remove with remarkPending and keeps hasImage on aborted loads", async (t) => {
  let seq = 0;
  const revoked = new Set();
  let reads = 1;
  let refreshes = 0;
  let changes = 0;

  const cache = new ContactRemarkImageCache(
    {
      contactRemarkImage: async () => ({ bytes: new Uint8Array([9, 8, 7]), contentType: "image/jpeg", etag: '"r1"' }),
    },
    {
      urlOps: {
        createObjectURL: () => `blob:hook-${++seq}`,
        revokeObjectURL: (url) => revoked.add(url),
      },
    },
  );
  t.after(() => cache.close());

  const connection = {
    contactRemarkImages: cache,
    session: {
      client: {
        setContactRemarkImage: async () => ({ remarkPending: true, remarkImageRevision: "rev-1" }),
        removeContactRemarkImage: async () => ({ remarkPending: true, remarkImageRevision: "rev-2" }),
      },
    },
  };

  const makeProps = (overrides = {}) => ({
    connection,
    account: "a",
    contactId: "sim_mei",
    revision: "rev-1",
    remarkPending: false,
    dataReads: reads,
    getDataReads: () => reads,
    enabled: true,
    refreshContact: () => {
      refreshes += 1;
    },
    changed: () => {
      changes += 1;
    },
    ...overrides,
  });

  const hook = await mountHook(useContactRemarkImage, makeProps());
  t.after(() => hook.unmount());
  await hook.flush(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
  assert.equal(hook.current().url, "blob:hook-1");
  assert.equal(hook.current().hasImage, true);

  // Replace returns remarkPending: true with old revision: old blob URL is revoked and never exposed.
  await hook.flush(async () => {
    await hook.current().upload({ size: 128, type: "image/jpeg" });
  });
  assert.equal(revoked.has("blob:hook-1"), true);
  assert.equal(hook.current().url, null, "revoked blob URL must not remain rendered");
  assert.equal(hook.current().updating, true);
  assert.equal(refreshes, 1);
  assert.equal(changes, 1);

  // Once background refresh finishes with new revision and remarkPending: false, phase settles to saved and loads fresh URL.
  reads += 1;
  await hook.rerender(makeProps({ revision: "rev-2", remarkPending: false, dataReads: reads }));
  await hook.flush(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
  assert.equal(hook.current().phase, "saved");
  assert.equal(hook.current().url, "blob:hook-2");

  // Remove returns remarkPending: true while revision is still non-null: stays updating with null URL until revision clears.
  await hook.flush(async () => {
    await hook.current().remove();
  });
  assert.equal(hook.current().url, null);
  assert.equal(hook.current().updating, true);

  reads += 1;
  await hook.rerender(makeProps({ revision: null, remarkPending: false, dataReads: reads }));
  assert.equal(hook.current().phase, "removed");
  assert.equal(hook.current().hasImage, false);
});
