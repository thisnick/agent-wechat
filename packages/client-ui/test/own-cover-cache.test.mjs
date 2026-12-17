import assert from "node:assert/strict";
import test from "node:test";
import { OwnCoverCache } from "../src/me/own-cover-cache.ts";

function fakeUrls() {
  let seq = 0;
  const active = new Set();
  const revoked = [];
  return {
    active,
    revoked,
    ops: {
      createObjectURL() {
        const url = `blob:cover-${++seq}`;
        active.add(url);
        return url;
      },
      revokeObjectURL(url) {
        active.delete(url);
        revoked.push(url);
      },
    },
  };
}

function fakePersistent() {
  const blobs = new Map();
  const deletes = [];
  const key = (kind, account, id) => `${kind}:${account}:${id}`;
  return {
    blobs,
    deletes,
    store: {
      async blob(kind, account, id) {
        return blobs.get(key(kind, account, id));
      },
      saveBlob(kind, account, id, data) {
        blobs.set(key(kind, account, id), data);
      },
      deleteBlob(kind, account, id) {
        deletes.push(key(kind, account, id));
        blobs.delete(key(kind, account, id));
      },
    },
  };
}

function imageReply(seed) {
  return {
    bytes: new Uint8Array([0xff, 0xd8, 0xff, seed]),
    contentType: "image/jpeg",
    etag: `"rev-${seed}"`,
  };
}

test("OwnCoverCache reuses memory and IndexedDB entries across mounts and reloads, and invalidates on revision change", async () => {
  const urls = fakeUrls();
  const persistent = fakePersistent();
  let calls = 0;
  let currentSeed = 1;
  const client = {
    async ownCover() {
      calls += 1;
      return imageReply(currentSeed);
    },
  };

  const cache = new OwnCoverCache(client, { persistent: persistent.store, now: () => 1000, urlOps: urls.ops });

  // Concurrent loads for the same revision deduplicate into one HTTP fetch.
  const [url1, url2] = await Promise.all([cache.load("a", "rev-a"), cache.load("a", "rev-a")]);
  assert.equal(calls, 1);
  assert.equal(url1, "blob:cover-1");
  assert.equal(url2, "blob:cover-1");
  assert.equal(cache.peek("a"), "blob:cover-1");
  assert.equal(cache.peek("a", "rev-a"), "blob:cover-1");
  assert.equal(cache.peek("a", "rev-other"), null);

  // Subsequent load with the same revision hits memory with zero fetches.
  assert.equal(await cache.load("a", "rev-a"), "blob:cover-1");
  assert.equal(calls, 1);

  // Simulate full reload: a new OwnCoverCache reads from BrowserCache IndexedDB with zero HTTP calls.
  cache.close();
  assert.deepEqual(urls.revoked, ["blob:cover-1"]);

  const reloaded = new OwnCoverCache(client, { persistent: persistent.store, now: () => 2000, urlOps: urls.ops });
  const fromDisk = await reloaded.load("a", "rev-a");
  assert.equal(fromDisk, "blob:cover-2");
  assert.equal(calls, 1);

  // Revision change misses IndexedDB, fetches fresh bytes, and revokes previous blob URL.
  currentSeed = 2;
  const updated = await reloaded.load("a", "rev-b");
  assert.equal(calls, 2);
  assert.equal(updated, "blob:cover-3");
  assert.deepEqual(urls.revoked, ["blob:cover-1", "blob:cover-2"]);

  // Force reload bypasses matching revision cache (used after cover upload).
  currentSeed = 3;
  const forced = await reloaded.load("a", "rev-b", { force: true });
  assert.equal(calls, 3);
  assert.equal(forced, "blob:cover-4");
  assert.deepEqual(urls.revoked, ["blob:cover-1", "blob:cover-2", "blob:cover-3"]);

  // Removing cover revokes URL and deletes persistent entry.
  let notifications = 0;
  const off = reloaded.subscribe("a", () => {
    notifications += 1;
  });
  reloaded.remove("a");
  assert.equal(reloaded.peek("a"), null);
  assert.equal(notifications, 1);
  assert.deepEqual(persistent.deletes, ["media:a:own-cover"]);
  assert.equal(urls.active.size, 0);
  off();
  reloaded.close();
});

test("OwnCoverCache drops stale in-flight fetches after clear or close without leaking blob URLs", async () => {
  const urls = fakeUrls();
  let resolveFetch = null;
  let aborted = false;
  const client = {
    ownCover(_account, signal) {
      signal?.addEventListener("abort", () => {
        aborted = true;
      });
      return new Promise((resolve) => {
        resolveFetch = resolve;
      });
    },
  };

  const cache = new OwnCoverCache(client, { urlOps: urls.ops });
  const pending = cache.load("a", "rev-1");
  cache.clear("a");
  assert.equal(aborted, true);
  resolveFetch?.(imageReply(9));
  assert.equal(await pending, null);
  assert.equal(cache.peek("a"), null);
  assert.equal(urls.active.size, 0);
  cache.close();
});

test("OwnCoverCache joins an in-flight forced reload for the same revision", async () => {
  const urls = fakeUrls();
  let calls = 0;
  let releaseSecond;
  const cache = new OwnCoverCache(
    {
      async ownCover() {
        calls += 1;
        if (calls === 1) return imageReply(1);
        await new Promise((resolve) => {
          releaseSecond = resolve;
        });
        return imageReply(2);
      },
    },
    { urlOps: urls.ops },
  );

  const first = await cache.load("a", "rev-1");
  const forced = cache.load("a", "rev-1", { force: true });
  const joined = cache.load("a", "rev-1");
  assert.equal(calls, 2);
  releaseSecond();

  const [forcedUrl, joinedUrl] = await Promise.all([forced, joined]);
  assert.notEqual(forcedUrl, first);
  assert.equal(joinedUrl, forcedUrl);
  assert.equal(urls.active.size, 1);
  cache.close();
});
