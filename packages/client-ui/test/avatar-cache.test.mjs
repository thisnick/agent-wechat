import test from "node:test";
import assert from "node:assert/strict";
import { resolveObjectURL } from "node:buffer";
import { IDBFactory } from "fake-indexeddb";
import { AvatarCache } from "../src/avatar-cache.ts";
import { BrowserCache } from "../src/browser-cache.ts";
import { NativeApiError } from "@agent-wechat/shared";
const response = (text) => ({
  bytes: new TextEncoder().encode(text),
  contentType: "image/png",
});
const deferred = () => {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
};
/** Resolves once `ready()` holds: at once, or after a change the cache announces for the key. */
const whenKey = (cache, account, username, ready) =>
  new Promise((resolve) => {
    let off = () => {};
    const check = () => {
      if (!ready()) return;
      off();
      resolve();
    };
    off = cache.subscribeKey(account, username, check);
    check();
  });
const persistentAvatarStore = (t) => {
  const cache = new BrowserCache("https://hub.test", "hub", {
    factory: new IDBFactory(),
    broadcast: false,
  });
  t.after(() => cache.close());
  return cache;
};
test("avatar cache shares requests within an account and keeps account bytes separate", async (t) => {
  let calls = 0;
  const cache = new AvatarCache({
    avatar: async (account) => {
      calls++;
      return response(account);
    },
  });
  t.after(() => cache.close());
  await Promise.all([cache.load("a", "mei"), cache.load("a", "mei"), cache.load("b", "mei")]);
  assert.equal(calls, 2);
  assert.notEqual(cache.get("a", "mei"), cache.get("b", "mei"));
  assert.equal(await (await fetch(cache.get("a", "mei"))).text(), "a");
});
test("a late cached response cannot replace a newer avatar refresh", async (t) => {
  const late = deferred();
  let calls = 0;
  const cache = new AvatarCache({
    avatar: () => (++calls === 1 ? late.promise : Promise.resolve(response("new"))),
  });
  t.after(() => cache.close());
  const initial = cache.load("a", "mei");
  await cache.load("a", "mei", true);
  late.resolve(response("old"));
  await initial;
  assert.equal(await (await fetch(cache.get("a", "mei"))).text(), "new");
});

test("lazy avatars refresh only missing bytes, deduplicate members and keep cached bytes", async (t) => {
  const ready = new Set(["cached"]),
    requested = [];
  const cache = new AvatarCache({
    avatar: async (_account, username) => {
      if (ready.has(username)) return response(username);
      throw new NativeApiError(404, "media_not_cached");
    },
    refreshAvatar: async (account, username) => {
      requested.push({ account, username });
      return { id: username };
    },
    operation: async (_account, id) => {
      ready.add(id);
      return { state: "succeeded" };
    },
  });
  t.after(() => cache.close());
  // A conversation-list lookup must not start any network download.
  await cache.load("a", "missing");
  assert.equal(requested.length, 0);
  await Promise.all([cache.ensure("a", "missing"), cache.ensure("a", "missing"), cache.ensure("a", "cached")]);
  assert.deepEqual(requested, [{ account: "a", username: "missing" }]);
  assert.ok(cache.get("a", "missing"));
  await cache.ensure("a", "missing");
  assert.equal(requested.length, 1);
});

test("lazy avatar requests are limited and stop queued work when the connection closes", async () => {
  const gate = deferred(),
    requested = [];
  const cache = new AvatarCache({
    avatar: async () => {
      throw new NativeApiError(404, "media_not_cached");
    },
    refreshAvatar: async (_account, username) => {
      requested.push(username);
      return { id: username };
    },
    operation: async () => gate.promise,
  });
  const requests = Array.from({ length: 12 }, (_, n) => cache.ensure("a", `member${n}`));
  await new Promise((done) => setTimeout(done, 0));
  assert.equal(requested.length, 4);
  cache.close();
  gate.resolve({ state: "cancelled" });
  await Promise.all(requests);
  assert.equal(requested.length, 4);
});

test("authorization and connection errors do not trigger avatar downloads", async (t) => {
  let downloads = 0;
  const cache = new AvatarCache({
    avatar: async () => {
      throw new NativeApiError(403, "forbidden");
    },
    refreshAvatar: async () => {
      downloads++;
    },
  });
  t.after(() => cache.close());
  await cache.ensure("a", "member");
  assert.equal(downloads, 0);
});
test("cached avatar reads cannot flood the hub while a conversation loads", async () => {
  const gate = deferred();
  let calls = 0;
  const cache = new AvatarCache({
    avatar: async () => {
      calls++;
      await gate.promise;
      return response("photo");
    },
  });
  const requests = Array.from({ length: 20 }, (_, n) => cache.load("a", `member-${n}`));
  await new Promise((done) => setTimeout(done, 0));
  assert.equal(calls, 2);
  cache.close();
  gate.resolve();
  await Promise.all(requests);
  assert.equal(calls, 2);
});

test("visible cached avatars refresh after one hour and hidden avatars do not", async (t) => {
  let now = 1000;
  const refreshes = [];
  const cache = new AvatarCache(
    {
      avatar: async (_a, user) => response(user),
      refreshAvatar: async (account, user) => {
        refreshes.push([account, user]);
        return { id: user };
      },
      operation: async () => ({ state: "succeeded" }),
    },
    () => now,
  );
  t.after(() => cache.close());
  await cache.load("a", "shown");
  await cache.load("a", "hidden");
  const hide = cache.show("a", "shown");
  await cache.ensure("a", "shown", true);
  assert.equal(refreshes.length, 0);
  now += 3599999;
  await cache.ensure("a", "shown", true);
  assert.equal(refreshes.length, 0);
  now++;
  await Promise.all([cache.ensure("a", "shown", true), cache.ensure("a", "shown", true), cache.ensure("a", "hidden", true)]);
  assert.deepEqual(refreshes, [["a", "shown"]]);
  hide();
  now += 3600000;
  await cache.ensure("a", "shown", true);
  assert.equal(refreshes.length, 1);
});
test("an avatar still shown elsewhere remains visible and queued hidden downloads are skipped", async (t) => {
  const gate = deferred();
  const refreshes = [];
  const cache = new AvatarCache({
    avatar: async () => {
      throw new NativeApiError(404, "media_not_cached");
    },
    refreshAvatar: async (_a, user) => {
      refreshes.push(user);
      return { id: user };
    },
    operation: async () => {
      await gate.promise;
      return { state: "failed" };
    },
  });
  t.after(() => cache.close());
  const hides = Array.from({ length: 6 }, (_, n) => cache.show("a", `visible-${n}`));
  const secondView = cache.show("a", "visible-5");
  await new Promise((done) => setTimeout(done, 10));
  assert.equal(refreshes.length, 4);
  hides[4]();
  hides[5]();
  gate.resolve();
  await new Promise((done) => setTimeout(done, 10));
  assert.equal(refreshes.includes("visible-4"), false);
  assert.equal(refreshes.includes("visible-5"), true);
  secondView();
  hides.slice(0, 4).forEach((hide) => hide());
});
test("read-open admission pauses avatar refreshes while retaining visible cached reads", async (t) => {
  let opening = true;
  let downloads = 0;
  const cache = new AvatarCache(
    {
      avatar: async () => {
        throw new NativeApiError(404, "media_not_cached");
      },
      refreshAvatar: async () => {
        downloads++;
        return { id: "avatar" };
      },
      operation: async () => ({ state: "failed" }),
    },
    Date.now,
    () => !opening,
  );
  t.after(() => cache.close());
  const hide = cache.show("a", "member");
  await cache.ensure("a", "member", true);
  assert.equal(downloads, 0);
  opening = false;
  await cache.ensure("a", "member", true);
  assert.equal(downloads, 1);
  hide();
});

test("temporary cached-avatar failure retries after the short backoff", async (t) => {
  let now = 100_000;
  let reads = 0;
  const cache = new AvatarCache(
    {
      avatar: async () => {
        if (++reads === 1) throw new Error("transient");
        return response("photo");
      },
    },
    () => now,
  );
  t.after(() => cache.close());
  await cache.ensure("a", "peer");
  await cache.ensure("a", "peer");
  assert.equal(reads, 1);
  now += 9_999;
  await cache.ensure("a", "peer");
  assert.equal(reads, 1);
  now += 1;
  await cache.ensure("a", "peer");
  assert.equal(reads, 2);
  assert.ok(cache.get("a", "peer"));
});

test("5xx cached-avatar failures retry after the short backoff while 4xx errors keep the full TTL", async (t) => {
  let now = 100_000;
  const reads = { serverError: 0, profileUnavailable: 0, forbidden: 0 };
  const cache = new AvatarCache(
    {
      avatar: async (_account, username) => {
        reads[username]++;
        if (username === "serverError") {
          if (reads.serverError === 1) throw new NativeApiError(503, "profile_io_failed", true);
          return response("recovered");
        }
        if (username === "profileUnavailable") throw new NativeApiError(409, "profile_unavailable");
        throw new NativeApiError(403, "forbidden");
      },
    },
    () => now,
  );
  t.after(() => cache.close());
  const hideServer = cache.show("a", "serverError");
  const hideUnavailable = cache.show("a", "profileUnavailable");
  const hideForbidden = cache.show("a", "forbidden");
  t.after(() => {
    hideServer();
    hideUnavailable();
    hideForbidden();
  });

  await Promise.all([cache.ensure("a", "serverError", true), cache.ensure("a", "profileUnavailable", true), cache.ensure("a", "forbidden", true)]);
  assert.deepEqual(reads, {
    serverError: 1,
    profileUnavailable: 1,
    forbidden: 1,
  });

  // After 10 seconds, only the 5xx failure retries; 4xx errors stay quiet.
  now += 10_000;
  await Promise.all([cache.ensure("a", "serverError", true), cache.ensure("a", "profileUnavailable", true), cache.ensure("a", "forbidden", true)]);
  assert.deepEqual(reads, {
    serverError: 2,
    profileUnavailable: 1,
    forbidden: 1,
  });
  assert.ok(cache.get("a", "serverError"));

  // Repeated 60-second visible timer ticks must not re-poll 4xx failures before 1 hour.
  now += 3_589_999;
  await Promise.all([cache.ensure("a", "profileUnavailable", true), cache.ensure("a", "forbidden", true)]);
  assert.equal(reads.profileUnavailable, 1);
  assert.equal(reads.forbidden, 1);

  // Once the full 1-hour AVATAR_TTL elapses, 4xx entries may check again.
  now += 1;
  await Promise.all([cache.ensure("a", "profileUnavailable", true), cache.ensure("a", "forbidden", true)]);
  assert.equal(reads.profileUnavailable, 2);
  assert.equal(reads.forbidden, 2);
});

test("idle avatar URLs are evicted while visible avatars stay pinned", async (t) => {
  const cache = new AvatarCache(
    {
      avatar: async (_account, username) => response(username),
    },
    undefined,
    undefined,
    undefined,
    2,
  );
  t.after(() => cache.close());
  await cache.load("a", "visible");
  const release = cache.show("a", "visible");
  const visibleUrl = cache.get("a", "visible");
  await cache.load("a", "idle-1");
  await cache.load("a", "idle-2");
  assert.equal(cache.get("a", "visible"), visibleUrl);
  assert.equal(cache.get("a", "idle-1"), "");
  assert.ok(cache.get("a", "idle-2"));
  release();
});

test("avatar key listeners see only their key's changes and their account's clear", async (t) => {
  const cache = new AvatarCache(
    {
      avatar: async (_account, username) => response(username),
    },
    undefined,
    undefined,
    undefined,
    2,
  );
  t.after(() => cache.close());
  const notifications = [];
  const listen = (account, user) =>
    cache.subscribeKey(account, user, () => {
      notifications.push([account, user, Boolean(cache.get(account, user))]);
    });
  const stopMei = listen("a", "mei");
  const stopOther = listen("a", "other");
  const stopOtherAccount = listen("b", "mei");
  const unsubscribed = t.mock.fn();
  cache.subscribeKey("a", "mei", unsubscribed)();

  await cache.load("a", "mei");
  assert.deepEqual(notifications.splice(0), [["a", "mei", true]]);
  await cache.load("a", "other");
  assert.deepEqual(notifications.splice(0), [["a", "other", true]]);
  await cache.load("b", "mei");
  assert.deepEqual(notifications.splice(0), [
    ["a", "mei", false],
    ["b", "mei", true],
  ]);

  stopMei();
  cache.clear("a");
  assert.deepEqual(notifications.splice(0), [["a", "other", false]]);
  assert.ok(cache.get("b", "mei"));

  stopOther();
  stopOtherAccount();
  await cache.load("a", "mei");
  cache.clear("a");
  cache.clear("b");
  assert.deepEqual(notifications, []);
  assert.equal(unsubscribed.mock.callCount(), 0);
});

test("releasing a visible avatar evicts and revokes its URL, and return reloads it immediately", async (t) => {
  const reads = [];
  const cache = new AvatarCache(
    {
      avatar: async (_account, username) => {
        reads.push(username);
        return response(username);
      },
    },
    () => 1000,
    undefined,
    persistentAvatarStore(t),
    1,
  );
  t.after(() => cache.close());

  const releasePrevious = cache.show("a", "previous");
  await cache.ensure("a", "previous", true);
  const previousUrl = cache.get("a", "previous");
  const releaseCurrent = cache.show("a", "current");
  await cache.ensure("a", "current", true);
  const currentUrl = cache.get("a", "current");
  assert.ok(currentUrl);
  assert.equal(cache.get("a", "previous"), previousUrl);
  assert.ok(resolveObjectURL(previousUrl));

  releasePrevious();
  assert.equal(cache.get("a", "previous"), "");
  assert.equal(resolveObjectURL(previousUrl), undefined);
  assert.equal(cache.get("a", "current"), currentUrl);

  const releaseReturned = cache.show("a", "previous");
  await cache.ensure("a", "previous", true);
  const returnedUrl = cache.get("a", "previous");
  assert.notEqual(returnedUrl, previousUrl);
  assert.equal(await resolveObjectURL(returnedUrl)?.text(), "previous");
  assert.deepEqual(reads, ["previous", "current"]);
  releaseCurrent();
  releaseReturned();
});

test("evicting a stale avatar preserves the cooldown after a failed refresh", async (t) => {
  const hour = 3_600_000;
  let now = hour + 1000;
  let refreshes = 0;
  const persistent = persistentAvatarStore(t);
  persistent.saveBlob("avatars", "a", "stale", {
    blob: new Blob(["stale"], { type: "image/png" }),
    checkedAt: 1,
    refreshedAt: 1,
  });
  const cache = new AvatarCache(
    {
      avatar: async (_account, username) => response(username),
      refreshAvatar: async () => {
        refreshes++;
        return { id: "refresh" };
      },
      operation: async () => ({ state: "failed" }),
    },
    () => now,
    undefined,
    persistent,
    1,
  );
  t.after(() => cache.close());

  await cache.ensure("a", "stale");
  assert.equal(refreshes, 1);
  await cache.load("a", "other");
  assert.equal(cache.get("a", "stale"), "");

  now += hour - 1;
  await cache.ensure("a", "stale");
  assert.ok(cache.get("a", "stale"));
  assert.equal(refreshes, 1);
  now++;
  await cache.ensure("a", "stale");
  assert.equal(refreshes, 2);
});

test("reloading an evicted stale avatar from IDB does not cancel its in-flight refresh, while clear() still fences it", async (t) => {
  const hour = 3_600_000;
  let now = hour + 1000;
  const gate = deferred();
  const clearGate = deferred();
  const persistent = persistentAvatarStore(t);
  persistent.saveBlob("avatars", "a", "stale", {
    blob: new Blob(["old-bytes"], { type: "image/png" }),
    checkedAt: 1,
    refreshedAt: 1,
  });
  persistent.saveBlob("avatars", "a", "cleared", {
    blob: new Blob(["old-cleared"], { type: "image/png" }),
    checkedAt: 1,
    refreshedAt: 1,
  });

  const reloaded = deferred();
  const clearPolling = deferred();
  const cache = new AvatarCache(
    {
      avatar: async (_account, username) => {
        if (username === "stale") reloaded.resolve();
        return response(`fresh-${username}`);
      },
      refreshAvatar: async (_account, username) => ({ id: username }),
      operation: async (_account, id) => {
        if (id === "stale") await gate.promise;
        else {
          clearPolling.resolve();
          await clearGate.promise;
        }
        return { state: "succeeded" };
      },
    },
    () => now,
    undefined,
    persistent,
    1,
  );
  t.after(() => cache.close());

  const hideStale = cache.show("a", "stale");
  await whenKey(cache, "a", "stale", () => cache.get("a", "stale"));
  assert.equal(await resolveObjectURL(cache.get("a", "stale"))?.text(), "old-bytes");

  // Scroll offscreen, evict stale, then scroll back while refresh is still polling.
  hideStale();
  await cache.load("a", "other");
  assert.equal(cache.get("a", "stale"), "");
  const showAgain = cache.show("a", "stale");
  await cache.ensure("a", "stale", true);
  assert.equal(await resolveObjectURL(cache.get("a", "stale"))?.text(), "old-bytes");

  // Completing the in-flight refresh must still load the fresh hub bytes.
  const refreshing = cache.refresh("a", "stale");
  gate.resolve();
  await reloaded.promise;
  await refreshing;
  assert.equal(await resolveObjectURL(cache.get("a", "stale"))?.text(), "fresh-stale");
  showAgain();

  // In contrast, clear(account) must fence an in-flight refresh from reloading.
  const hideCleared = cache.show("a", "cleared");
  await clearPolling.promise;
  const clearedRefresh = cache.refresh("a", "cleared");
  cache.clear("a");
  clearGate.resolve();
  await clearedRefresh;
  assert.equal(cache.get("a", "cleared"), "");
  hideCleared();
});

test("idle avatar URLs are evicted when retained bytes exceed maxBytes even below maxEntries", async (t) => {
  const payloads = {
    visible: "v".repeat(6),
    "idle-1": "a".repeat(6),
    "idle-2": "b".repeat(6),
  };
  const cache = new AvatarCache(
    {
      avatar: async (_account, username) => response(payloads[username]),
    },
    undefined,
    undefined,
    undefined,
    10,
    12,
  );
  t.after(() => cache.close());

  await cache.load("a", "visible");
  const release = cache.show("a", "visible");
  const visibleUrl = cache.get("a", "visible");
  await cache.load("a", "idle-1");
  // 6 + 6 = 12 bytes: within maxBytes (12), both kept.
  assert.ok(cache.get("a", "idle-1"));

  // Loading idle-2 pushes total to 18 > 12 bytes: idle-1 is evicted, visible stays pinned.
  await cache.load("a", "idle-2");
  assert.equal(cache.get("a", "visible"), visibleUrl);
  assert.equal(cache.get("a", "idle-1"), "");
  assert.ok(cache.get("a", "idle-2"));

  // Replacing idle-2 with a 10-byte payload (6 + 10 = 16 > 12) evicts idle-2 itself once over budget.
  payloads["idle-2"] = "c".repeat(10);
  await cache.load("a", "idle-2", true);
  assert.equal(cache.get("a", "visible"), visibleUrl);
  assert.equal(cache.get("a", "idle-2"), "");
  release();
});
