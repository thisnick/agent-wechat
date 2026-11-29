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
  await Promise.all([
    cache.load("a", "mei"),
    cache.load("a", "mei"),
    cache.load("b", "mei"),
  ]);
  assert.equal(calls, 2);
  assert.notEqual(cache.get("a", "mei"), cache.get("b", "mei"));
  assert.equal(await (await fetch(cache.get("a", "mei"))).text(), "a");
});
test("a late cached response cannot replace a newer avatar refresh", async (t) => {
  const late = deferred();
  let calls = 0;
  const cache = new AvatarCache({
    avatar: () =>
      ++calls === 1 ? late.promise : Promise.resolve(response("new")),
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
  await Promise.all([
    cache.ensure("a", "missing"),
    cache.ensure("a", "missing"),
    cache.ensure("a", "cached"),
  ]);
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
  const requests = Array.from({ length: 12 }, (_, n) =>
    cache.ensure("a", `member${n}`),
  );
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
  const requests = Array.from({ length: 20 }, (_, n) =>
    cache.load("a", `member-${n}`),
  );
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
  await Promise.all([
    cache.ensure("a", "shown", true),
    cache.ensure("a", "shown", true),
    cache.ensure("a", "hidden", true),
  ]);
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
  const hides = Array.from({ length: 6 }, (_, n) =>
    cache.show("a", `visible-${n}`),
  );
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
  const cache = new AvatarCache({
    avatar: async () => {
      if (++reads === 1) throw new Error("transient");
      return response("photo");
    },
  }, () => now);
  t.after(() => cache.close());
  await cache.ensure("a", "peer");
  await cache.ensure("a", "peer");
  assert.equal(reads, 1);
  now += 10_000;
  await cache.ensure("a", "peer");
  assert.equal(reads, 2);
  assert.ok(cache.get("a", "peer"));
});

test("idle avatar URLs are evicted while visible avatars stay pinned", async (t) => {
  const cache = new AvatarCache({
    avatar: async (_account, username) => response(username),
  }, undefined, undefined, undefined, 2);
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
  const cache = new AvatarCache({
    avatar: async (_account, username) => response(username),
  }, undefined, undefined, undefined, 2);
  t.after(() => cache.close());
  const notifications = [];
  const listen = (account, user) => cache.subscribeKey(account, user, () => {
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
  assert.deepEqual(notifications.splice(0), [["a", "mei", false], ["b", "mei", true]]);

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
  const cache = new AvatarCache({
    avatar: async (_account, username) => {
      reads.push(username);
      return response(username);
    },
  }, () => 1000, undefined, persistentAvatarStore(t), 1);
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
  const cache = new AvatarCache({
    avatar: async (_account, username) => response(username),
    refreshAvatar: async () => {
      refreshes++;
      return { id: "refresh" };
    },
    operation: async () => ({ state: "failed" }),
  }, () => now, undefined, persistent, 1);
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
