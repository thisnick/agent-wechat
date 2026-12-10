import assert from "node:assert/strict";
import test from "node:test";
import { MomentMediaCache } from "../src/moments/moment-media-cache.ts";

const content = (text = "image-bytes", contentType = "image/png") => ({
  bytes: new TextEncoder().encode(text),
  contentType,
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

function fakeUrls() {
  let seq = 0;
  const live = new Set();
  const revoked = [];
  return {
    live,
    revoked,
    ops: {
      createObjectURL: () => {
        const url = `blob:moment-${++seq}`;
        live.add(url);
        return url;
      },
      revokeObjectURL: (url) => {
        live.delete(url);
        revoked.push(url);
      },
    },
  };
}

test("concurrent leases deduplicate one fetch and reuse cached blob URL", async (t) => {
  let fetches = 0;
  const pending = deferred();
  const urls = fakeUrls();
  const cache = new MomentMediaCache(
    {
      momentMediaContent: async () => {
        fetches += 1;
        return pending.promise;
      },
    },
    { urlOps: urls.ops },
  );
  t.after(() => cache.close());

  const one = cache.acquire("acct-1", "post-1", 0, "thumb");
  const two = cache.acquire("acct-1", "post-1", 0, "thumb");
  one.release();
  pending.resolve(content("hello"));

  const value = await two.ready;
  assert.equal(fetches, 1);
  assert.equal(value.url, "blob:moment-1");
  two.release();

  assert.equal(cache.peek("acct-1", "post-1", 0, "thumb")?.url, "blob:moment-1");
  const three = cache.acquire("acct-1", "post-1", 0, "thumb");
  assert.equal((await three.ready).url, "blob:moment-1");
  assert.equal(fetches, 1);
  three.release();
});

test("LRU byte and entry eviction revokes idle blob URLs while keeping pinned entries", async (t) => {
  const urls = fakeUrls();
  const cache = new MomentMediaCache(
    { momentMediaContent: async (_a, postId) => content(postId.padEnd(6, "x")) },
    { maxBytes: 12, maxEntries: 10, urlOps: urls.ops },
  );
  t.after(() => cache.close());

  const pinned = cache.acquire("acct-1", "p1", 0, "thumb");
  const pinnedVal = await pinned.ready;
  const idle = cache.acquire("acct-1", "p2", 0, "thumb");
  const idleVal = await idle.ready;
  idle.release();

  // Adding a third 6-byte item pushes bytes to 18 > 12, evicting idle p2 but keeping pinned p1.
  const fresh = cache.acquire("acct-1", "p3", 0, "thumb");
  await fresh.ready;
  fresh.release();

  assert.equal(cache.peek("acct-1", "p2", 0, "thumb"), undefined);
  assert.equal(cache.peek("acct-1", "p1", 0, "thumb")?.url, pinnedVal.url);
  assert.deepEqual(urls.revoked, [idleVal.url]);
  assert.equal(urls.live.has(pinnedVal.url), true);
  pinned.release();
});

test("unpinning an in-flight download aborts it and prevents stale caching", async (t) => {
  const pending = deferred();
  const urls = fakeUrls();
  let capturedSignal;
  const cache = new MomentMediaCache(
    {
      momentMediaContent: async (_a, _p, _i, options) => {
        capturedSignal = options?.signal;
        return pending.promise;
      },
    },
    { urlOps: urls.ops },
  );
  t.after(() => cache.close());

  const lease = cache.acquire("acct-1", "post-scroll", 0, "thumb");
  await Promise.resolve();
  lease.release();
  assert.equal(capturedSignal?.aborted, true);

  pending.resolve(content("late"));
  await assert.rejects(lease.ready, { name: "AbortError" });
  assert.equal(cache.peek("acct-1", "post-scroll", 0, "thumb"), undefined);
  assert.equal(urls.live.size, 0);
});

test("evictPost, clear(account), and close revoke matching blob URLs", async () => {
  const urls = fakeUrls();
  const cache = new MomentMediaCache({ momentMediaContent: async () => content("abcd") }, { urlOps: urls.ops });

  const a1 = cache.acquire("acct-a", "post-1", 0, "thumb");
  const a2 = cache.acquire("acct-a", "post-2", 0, "full");
  const b1 = cache.acquire("acct-b", "post-1", 0, "thumb");
  const [vA1, vA2, vB1] = await Promise.all([a1.ready, a2.ready, b1.ready]);

  cache.evictPost("acct-a", "post-1");
  assert.equal(cache.peek("acct-a", "post-1", 0, "thumb"), undefined);
  assert.equal(cache.peek("acct-a", "post-2", 0, "full")?.url, vA2.url);
  assert.equal(urls.live.has(vA1.url), false);

  cache.clear("acct-a");
  assert.equal(cache.peek("acct-a", "post-2", 0, "full"), undefined);
  assert.equal(cache.peek("acct-b", "post-1", 0, "thumb")?.url, vB1.url);
  assert.equal(urls.live.has(vA2.url), false);

  cache.close();
  assert.equal(urls.live.size, 0);
  assert.equal(cache.size(), 0);
  assert.equal(cache.byteSize(), 0);
  const afterClose = cache.acquire("acct-b", "post-1", 0, "thumb");
  await assert.rejects(afterClose.ready, { name: "AbortError" });

  a1.release();
  a2.release();
  b1.release();
});

test("failed fetches are not cached and succeed on retry", async (t) => {
  let attempts = 0;
  const urls = fakeUrls();
  const cache = new MomentMediaCache(
    {
      momentMediaContent: async () => {
        attempts += 1;
        if (attempts === 1) throw new Error("network failed");
        return content("recovered");
      },
    },
    { urlOps: urls.ops },
  );
  t.after(() => cache.close());

  const first = cache.acquire("acct-1", "post-err", 0, "thumb");
  await assert.rejects(first.ready, /network failed/);
  first.release();

  const second = cache.acquire("acct-1", "post-err", 0, "thumb");
  const val = await second.ready;
  assert.equal(val.url, "blob:moment-1");
  assert.equal(attempts, 2);
  second.release();
});
