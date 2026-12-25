import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { NativeApiError } from "@agent-wechat/shared";
import { QueryClient } from "@tanstack/react-query";
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { ensureFakeDom, mountHook } from "./fixtures/react-dom-harness.mjs";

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
const { ContactPrivateNotes, resolvePrivateNotesHeadingStatus } = await import("../src/contact-private-notes.tsx");
const { useContactEditor } = await import("../src/contact-editor.ts");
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

test("useContactRemarkImage local file validation shows inline error without setting heading phase to failed", async (t) => {
  const cache = new ContactRemarkImageCache({ contactRemarkImage: async () => ({ bytes: new Uint8Array(), contentType: "image/jpeg", etag: null }) });
  t.after(() => cache.close());
  const connection = {
    contactRemarkImages: cache,
    session: { client: { setContactRemarkImage: async () => ({}), removeContactRemarkImage: async () => ({}) } },
  };

  const hook = await mountHook(useContactRemarkImage, {
    connection,
    account: "a",
    contactId: "sim_mei",
    revision: null,
    remarkPending: false,
    dataReads: 1,
    getDataReads: () => 1,
    enabled: true,
    refreshContact: () => {},
    changed: () => {},
  });
  t.after(() => hook.unmount());

  await hook.flush(async () => {
    await hook.current().upload({ size: 256, type: "application/pdf" });
  });
  assert.ok(hook.current().actionError, "inline validation error is shown");
  assert.equal(hook.current().phase, "idle", "local validation does not leave heading stuck on failed");
  const heading = resolvePrivateNotesHeadingStatus({
    remarkState: "saved",
    descriptionState: null,
    imagePhase: hook.current().phase,
    checkEdit: () => {},
    checkImage: () => {},
  });
  assert.equal(heading?.kind, "save");
  assert.equal(heading?.state, "saved", "later remark/description saves show Saved in the shared heading");
});

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeEditorConnection(t, { initialSnapshot, onSubmit, onRead }) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  t.after(() => queryClient.clear());
  const currentSnapshot = { ...initialSnapshot };
  const stateRows = new Map();
  const connection = {
    cache: {
      readState: (account, id) => stateRows.get(`${account}/${id}`),
      writeState: (account, id, value) => {
        if (value === null) stateRows.delete(`${account}/${id}`);
        else stateRows.set(`${account}/${id}`, value);
      },
      flush: async () => {},
    },
    session: {
      client: { operation: async () => ({ id: "op", accountId: "a", kind: "contact_mutation", state: "succeeded", result: {} }) },
      contactQueries: {
        client: queryClient,
        subscribe: () => () => {},
        denied: () => false,
        read: async (account, id, signal) => {
          if (onRead) return onRead(account, id, signal, () => ({ ...currentSnapshot }));
          return { ...currentSnapshot };
        },
        invalidate: (account, id) => {
          void queryClient.invalidateQueries({ queryKey: ["contact", account, id] });
        },
      },
    },
  };
  const actions = {
    submit: async (change) => onSubmit(change, (patch) => Object.assign(currentSnapshot, patch)),
  };
  return {
    connection,
    actions,
    queryClient,
    getSnapshot: () => ({ ...currentSnapshot }),
    updateSnapshot: (patch) => Object.assign(currentSnapshot, patch),
  };
}

async function waitFor(predicate, timeoutMs = 4000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await new Promise((done) => setTimeout(done, 15));
  }
  assert.ok(predicate(), "condition did not settle before timeout");
}

test("useContactEditor keeps field errors separate so refused remark and description never resend each other", async (t) => {
  const submitted = [];
  let refuseRemark = true;
  let refuseDescription = true;
  let version = 1;
  const fixture = makeEditorConnection(t, {
    initialSnapshot: {
      version: "v1",
      remark: "Old remark",
      description: "Old note",
      remarkImageRevision: null,
      remarkPending: false,
      privacy: { chatsOnly: false, hideMyPosts: false, hideTheirPosts: false },
      starred: false,
      blocked: false,
      labels: [],
    },
    onSubmit: async (change, patch) => {
      submitted.push({ action: change.action, input: change.input });
      if (change.action === "remark" && refuseRemark) throw new NativeApiError(400, "invalid_remark");
      if (change.action === "description" && refuseDescription) throw new NativeApiError(400, "invalid_description");
      version += 1;
      if (change.action === "remark") patch({ version: `v${version}`, remark: change.input.remark });
      if (change.action === "description") patch({ version: `v${version}`, description: change.input.description });
      return { id: `op-${version}`, accountId: "a", kind: "contact_mutation", state: "succeeded", result: { profileProjection: "applied" } };
    },
  });

  const hook = await mountHook(useContactEditor, {
    connection: fixture.connection,
    account: "a",
    friendId: "peer",
    actions: fixture.actions,
    paused: false,
    fallbackRemark: "Old remark",
    fallbackDescription: "Old note",
    changed: () => {},
  });
  t.after(() => hook.unmount());
  await waitFor(() => !!hook.current().snapshot);

  // Edit both remark and description and flush immediately on blur; both are refused once and stop.
  await hook.flush(async () => {
    hook.current().setRemark("Bad remark");
    hook.current().leaveRemark();
    hook.current().setDescription("Bad note");
    hook.current().leaveDescription();
  });
  await waitFor(() => hook.current().status("remark") === "failed" && hook.current().status("description") === "failed");
  assert.equal(submitted.filter((s) => s.action === "remark").length, 1);
  assert.equal(submitted.filter((s) => s.action === "description").length, 1);

  // Wait past autosave delay to confirm neither field resends the other.
  await new Promise((done) => setTimeout(done, 950));
  assert.equal(submitted.length, 2, "failed fields must not resend each other");

  // Fixing and saving remark leaves description failed without resending description.
  refuseRemark = false;
  await hook.flush(async () => {
    hook.current().setRemark("Good remark");
    hook.current().leaveRemark();
  });
  await waitFor(() => submitted.filter((s) => s.action === "remark").length === 2 && hook.current().status("remark") !== "saving");
  assert.equal(hook.current().status("description"), "failed", "description error stays intact when remark saves");
  assert.equal(submitted.filter((s) => s.action === "description").length, 1, "failed description must not resend without Retry");

  // Clicking Retry on description retries ONLY description.
  refuseDescription = false;
  await hook.flush(async () => {
    hook.current().retry("description")?.();
  });
  await waitFor(() => submitted.filter((s) => s.action === "description").length === 2 && hook.current().status("description") !== "saving");
  assert.equal(submitted.filter((s) => s.action === "remark").length, 2, "retrying description does not resend remark");
  assert.equal(fixture.getSnapshot().description, "Bad note");
});

test("useContactEditor flush on close submits newer description typed during pending save and during contact refetch without duplicates", async (t) => {
  const submitted = [];
  const firstSaveGate = deferred();
  let refetchGate = null;
  let version = 1;
  const fixture = makeEditorConnection(t, {
    initialSnapshot: {
      version: "v1",
      remark: "Mei",
      description: "Initial",
      remarkImageRevision: null,
      remarkPending: false,
      privacy: { chatsOnly: false, hideMyPosts: false, hideTheirPosts: false },
      starred: false,
      blocked: false,
      labels: [],
    },
    onRead: async (_account, _id, _signal, getSnap) => {
      if (refetchGate) await refetchGate.promise;
      return getSnap();
    },
    onSubmit: async (change, patch) => {
      submitted.push({ action: change.action, input: change.input });
      if (change.action === "description" && change.input.description === "First draft") {
        await firstSaveGate.promise;
      }
      version += 1;
      if (change.action === "description") patch({ version: `v${version}`, description: change.input.description });
      return { id: `op-${version}`, accountId: "a", kind: "contact_mutation", state: "succeeded", result: { profileProjection: "applied" } };
    },
  });

  // Case 1: close during a pending description save submits the newer text in order and skips double flush.
  const hook1 = await mountHook(useContactEditor, {
    connection: fixture.connection,
    account: "a",
    friendId: "peer",
    actions: fixture.actions,
    paused: false,
    fallbackRemark: "Mei",
    fallbackDescription: "Initial",
    changed: () => {},
  });
  await waitFor(() => !!hook1.current().snapshot);

  await hook1.flush(async () => {
    hook1.current().setDescription("First draft");
    hook1.current().leaveDescription();
  });
  await waitFor(() => submitted.length === 1 && hook1.current().status("description") === "saving");

  // Type newer text while First draft is still in flight, then close (calling flush twice as ContactCard + Dialog can).
  await hook1.flush(async () => {
    hook1.current().setDescription("Second draft");
  });
  await hook1.flush(async () => {
    hook1.current().flush();
    hook1.current().flush();
  });
  await hook1.unmount();

  firstSaveGate.resolve();
  await waitFor(() => submitted.length === 2);
  assert.deepEqual(
    submitted.map((entry) => [entry.action, entry.input.description, entry.input.expectedVersion]),
    [
      ["description", "First draft", "v1"],
      ["description", "Second draft", "v2"],
    ],
  );

  // Case 2: close during an active contact refetch still submits a cleared description ("" -> null).
  refetchGate = deferred();
  const hook2 = await mountHook(useContactEditor, {
    connection: fixture.connection,
    account: "a",
    friendId: "peer",
    actions: fixture.actions,
    paused: false,
    fallbackRemark: "Mei",
    fallbackDescription: "Second draft",
    changed: () => {},
  });
  await waitFor(() => !!hook2.current().snapshot);
  // Trigger a background refetch so query.isFetching becomes true while snapshot is already cached.
  fixture.connection.session.contactQueries.invalidate("a", "peer");
  await hook2.flush(async () => {
    hook2.current().setDescription("");
  });
  await hook2.flush(async () => {
    hook2.current().flush();
  });
  await hook2.unmount();

  refetchGate.resolve();
  refetchGate = null;
  await waitFor(() => submitted.length === 3);
  assert.deepEqual(submitted[2], {
    action: "description",
    input: { description: null, expectedVersion: "v3" },
  });
});

function findNode(root, predicate) {
  if (!root) return null;
  if (predicate(root)) return root;
  for (const child of root.childNodes ?? []) {
    const hit = findNode(child, predicate);
    if (hit) return hit;
  }
  return null;
}

function reactProps(node) {
  const key = Object.keys(node).find((k) => k.startsWith("__reactProps$"));
  return key ? node[key] : null;
}

function DescriptionClearHarness({ connection }) {
  const [desc, setDesc] = useState("Existing note");
  const [saved, setSaved] = useState("Existing note");
  const [state, setState] = useState(null);
  return createElement(ContactPrivateNotes, {
    connection,
    account: "a",
    friendId: "peer",
    contactName: "Mei Chen",
    isWeCom: false,
    locked: false,
    checking: false,
    remarkInput: { current: null },
    remarkValue: "Mei",
    remarkTooLong: false,
    remarkDetail: null,
    remarkState: null,
    onRemarkChange: () => {},
    onRemarkBlur: () => {},
    descriptionInput: { current: null },
    descriptionValue: desc,
    descriptionBytes: new TextEncoder().encode(desc).length,
    descriptionTooLong: false,
    descriptionInvalidChars: false,
    descriptionEdited: desc.trim() !== saved.trim(),
    descriptionDetail: null,
    descriptionState: state,
    onDescriptionChange: (value) => setDesc(value),
    onDescriptionBlur: () => {
      if (!desc.trim()) {
        setSaved("");
        setState("saved");
      }
    },
    remarkImageRevision: null,
    remarkPending: false,
    dataReads: 1,
    getDataReads: () => 1,
    onCheckEdit: () => {},
    onRefreshContact: () => {},
    changed: () => {},
  });
}

test("ContactPrivateNotes keeps the description textarea mounted while clearing an existing description and typing replacement text", async (t) => {
  const doc = ensureFakeDom();
  const cache = new ContactRemarkImageCache({ contactRemarkImage: async () => ({ bytes: new Uint8Array(), contentType: "image/jpeg", etag: null }) });
  t.after(() => cache.close());
  const connection = {
    contactRemarkImages: cache,
    session: { client: { setContactRemarkImage: async () => ({}), removeContactRemarkImage: async () => ({}) } },
  };
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
    container.parentNode?.removeChild(container);
  });

  await act(async () => root.render(createElement(DescriptionClearHarness, { connection })));
  let textarea = findNode(container, (node) => node.tagName === "TEXTAREA");
  assert.ok(textarea, "existing description starts mounted as a textarea");

  // Focus and clear the entire text to "" — textarea must stay mounted so the user can keep typing.
  await act(async () => {
    reactProps(textarea).onFocus();
    reactProps(textarea).onChange({ target: { value: "" } });
  });
  textarea = findNode(container, (node) => node.tagName === "TEXTAREA");
  assert.ok(textarea, "textarea must remain mounted after clearing to empty while editing");
  assert.equal(
    findNode(container, (node) => node.tagName === "BUTTON" && node.textContent.includes("Add description")),
    null,
  );

  // Continue typing replacement text directly into the same mounted field.
  await act(async () => {
    reactProps(textarea).onChange({ target: { value: "Replacement note" } });
  });
  textarea = findNode(container, (node) => node.tagName === "TEXTAREA");
  assert.ok(textarea);
  assert.equal(reactProps(textarea).value, "Replacement note");

  // Clear to empty and blur — once settled as saved & unfocused, collapses cleanly back to Add description.
  await act(async () => {
    reactProps(textarea).onChange({ target: { value: "" } });
  });
  await act(async () => {
    reactProps(findNode(container, (node) => node.tagName === "TEXTAREA")).onBlur();
  });
  assert.equal(
    findNode(container, (node) => node.tagName === "TEXTAREA"),
    null,
    "settled empty description collapses after blur",
  );
  assert.ok(findNode(container, (node) => node.tagName === "BUTTON" && node.textContent.includes("Add description")));
});
