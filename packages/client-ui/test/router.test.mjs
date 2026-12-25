import test from "node:test";
import assert from "node:assert/strict";
import { createRouter } from "../src/router.ts";

// A tiny window: a list of history entries, a cursor, and popstate on Back.
function fakeWindow(start = "") {
  const listeners = new Map();
  const entries = [{ hash: start, state: null }];
  let at = 0;
  const win = {
    location: {
      get hash() {
        return entries[at].hash;
      },
    },
    history: {
      get state() {
        return entries[at].state;
      },
      pushState(state, _title, url) {
        entries.splice(at + 1, entries.length, { hash: url, state });
        at++;
      },
      replaceState(state, _title, url) {
        entries[at] = { hash: url, state };
      },
      back() {
        if (at > 0) {
          at--;
          queueMicrotask(() => (listeners.get("popstate") ?? new Set()).forEach((fn) => fn()));
        }
      },
    },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
    },
    removeEventListener(type, fn) {
      listeners.get(type)?.delete(fn);
    },
    listeners,
    entries,
    get at() {
      return at;
    },
  };
  return win;
}
const chats = { name: "chats", server: "s", account: "a" };
const chat = { name: "chat", server: "s", account: "a", thread: "t" };
const settings = { name: "settings", server: "s", account: "a" };

test("push adds an entry, replace rewrites it, and repeating the address does nothing", () => {
  const win = fakeWindow();
  const router = createRouter(win);
  router.push(chats);
  router.push(chats);
  router.push(chat);
  assert.deepEqual(
    win.entries.map((entry) => entry.hash),
    ["", "#/s/a/chats", "#/s/a/chats/t"],
  );
  router.replace(chats);
  assert.deepEqual(
    win.entries.map((entry) => entry.hash),
    ["", "#/s/a/chats", "#/s/a/chats"],
  );
  router.replace(chats);
  assert.equal(win.entries.length, 3);
  assert.equal(router.hash(), "#/s/a/chats");
});

test("subscribers hear about every change and the window listeners follow them", async () => {
  const win = fakeWindow();
  const router = createRouter(win);
  let heard = 0;
  assert.equal(win.listeners.size, 0);
  const stop = router.subscribe(() => heard++);
  assert.equal(win.listeners.get("popstate").size, 1);
  router.push(chats);
  router.replace(chat);
  assert.equal(heard, 2);
  win.history.back();
  await new Promise((resolve) => queueMicrotask(resolve));
  assert.equal(heard, 3, "Back reports through popstate");
  stop();
  assert.equal(win.listeners.get("popstate").size, 0);
  router.push(settings);
  assert.equal(heard, 3);
});

test("up uses real Back when the previous entry is the wanted view, else replaces", async () => {
  const win = fakeWindow("#/s/a/chats/t");
  const router = createRouter(win);
  router.push(settings);
  assert.equal(win.entries.length, 2);
  router.up(chat);
  await new Promise((resolve) => queueMicrotask(resolve));
  assert.equal(win.at, 0, "closing a dialog opened from the chat goes Back");
  assert.equal(win.entries.length, 2, "Forward stays available");

  // An entry opened directly has nothing to go back to: replace it.
  const direct = fakeWindow("#/s/a/settings");
  createRouter(direct).up(chat);
  assert.deepEqual(
    direct.entries.map((entry) => entry.hash),
    ["#/s/a/chats/t"],
  );

  // The previous entry is a different view: replace instead of stacking a duplicate.
  const other = fakeWindow("#/s/a/contacts");
  const router3 = createRouter(other);
  router3.push(settings);
  router3.up(chat);
  assert.deepEqual(
    other.entries.map((entry) => entry.hash),
    ["#/s/a/contacts", "#/s/a/chats/t"],
  );
  router3.up(chat);
  assert.equal(other.entries.length, 2);
});

test("back returns to where an entry was opened from, or to the fallback", async () => {
  const win = fakeWindow("#/servers");
  const router = createRouter(win);
  router.back(chats);
  assert.equal(router.hash(), "#/s/a/chats", "an entry opened directly is replaced");
  router.push({ name: "servers" });
  router.back(chat);
  await new Promise((resolve) => queueMicrotask(resolve));
  assert.equal(router.hash(), "#/s/a/chats");
});

test("a replaced entry keeps the place it was opened from", async () => {
  const win = fakeWindow("#/s/a/chats/t");
  const router = createRouter(win);
  router.push({ name: "media", server: "s", account: "a", thread: "t", message: "m1" });
  router.replace({ name: "media", server: "s", account: "a", thread: "t", message: "m2" });
  assert.equal(win.entries.length, 2);
  router.up(chat);
  await new Promise((resolve) => queueMicrotask(resolve));
  assert.equal(router.hash(), "#/s/a/chats/t");
  assert.equal(win.at, 0);
});

test("guard intercepts push navigations until proceed is called and never blocks replace", () => {
  const win = fakeWindow("#/s/a/favorites/1001");
  const router = createRouter(win);
  let blockedRoute = null;
  let resume = null;
  const unguard = router.guard((route, proceed) => {
    blockedRoute = route;
    resume = proceed;
    return true;
  });

  router.push({ name: "favorite", server: "s", account: "a", favorite: "1002" });
  assert.equal(router.hash(), "#/s/a/favorites/1001", "push stays blocked while guard returns true");
  assert.equal(blockedRoute?.name, "favorite");
  assert.equal(blockedRoute?.favorite, "1002");

  // Confirming proceeds directly without re-triggering the guard.
  resume();
  assert.equal(router.hash(), "#/s/a/favorites/1002");

  // Forced redirects via replace bypass user navigation guards.
  router.replace({ name: "login", server: "s", account: "a" });
  assert.equal(router.hash(), "#/s/a/login");

  // Unregistering stops blocking subsequent pushes.
  unguard();
  router.push(chats);
  assert.equal(router.hash(), "#/s/a/chats");
});

test("guard also intercepts up, back, browser Back (popstate), and manual hashchange", async () => {
  const win = fakeWindow("#/s/a/favorites");
  const router = createRouter(win);
  let notifications = 0;
  const unsubscribe = router.subscribe(() => notifications++);
  router.push({ name: "favorite", server: "s", account: "a", favorite: "1001" });
  notifications = 0;

  let blockedRoute = null;
  let resume = null;
  const unguard = router.guard((route, proceed) => {
    blockedRoute = route;
    resume = proceed;
    return true;
  });

  // 1. router.up() is blocked until proceed() is called.
  router.up({ name: "favorites", server: "s", account: "a" });
  assert.equal(router.hash(), "#/s/a/favorites/1001");
  assert.equal(blockedRoute?.name, "favorites");
  assert.equal(notifications, 0);

  // 2. router.back() is blocked until proceed() is called.
  blockedRoute = null;
  router.back(chats);
  assert.equal(router.hash(), "#/s/a/favorites/1001");
  assert.equal(blockedRoute?.name, "favorites");
  assert.equal(notifications, 0);

  // 3. Browser Back (popstate) restores the guarded hash without notifying subscribers,
  //    and calling proceed() completes the Back navigation once.
  blockedRoute = null;
  resume = null;
  win.history.back();
  await new Promise((resolve) => queueMicrotask(resolve));
  assert.equal(router.hash(), "#/s/a/favorites/1001", "browser Back is reverted while guard blocks");
  assert.equal(blockedRoute?.name, "favorites");
  assert.equal(notifications, 0);

  resume();
  await new Promise((resolve) => queueMicrotask(resolve));
  assert.equal(router.hash(), "#/s/a/favorites", "confirming discard completes browser Back");
  assert.equal(notifications, 1);

  // 4. Manual hashchange is also blocked and restored until proceed() is called.
  unguard();
  router.push({ name: "favorite-new", server: "s", account: "a" });
  notifications = 0;
  const unguard2 = router.guard((route, proceed) => {
    blockedRoute = route;
    resume = proceed;
    return true;
  });
  win.history.pushState(null, "", "#/s/a/chats");
  for (const fn of win.listeners.get("hashchange") ?? []) fn();
  assert.equal(router.hash(), "#/s/a/favorites/new", "manual hashchange is reverted while guard blocks");
  assert.equal(blockedRoute?.name, "chats");
  assert.equal(notifications, 0);

  resume();
  await new Promise((resolve) => queueMicrotask(resolve));
  assert.equal(router.hash(), "#/s/a/chats");
  assert.equal(notifications, 1);

  unguard2();
  unsubscribe();
});

test("consumeExplicitOpen is true once for in-session push or external hash navigation, and false on startup restore or replace", () => {
  // Cold start / reload on an existing chat hash is NOT an explicit in-session open.
  const startupWin = fakeWindow("#/s/a/chats/t");
  const startupRouter = createRouter(startupWin);
  assert.equal(startupRouter.consumeExplicitOpen(), false);

  // Pushing a chat route (e.g., clicking a notification) marks that hash as an explicit open once.
  const win = fakeWindow("#/s/a/chats");
  const router = createRouter(win);
  router.push({ name: "chat", server: "s", account: "b", thread: "peer" });
  assert.equal(router.consumeExplicitOpen(), true);
  assert.equal(router.consumeExplicitOpen(), false, "explicit-open marker is consumed once");

  // Pushing the same hash (e.g., notification for the startup hash) still marks explicit open.
  router.push({ name: "chat", server: "s", account: "b", thread: "peer" });
  assert.equal(router.consumeExplicitOpen(), true);

  // Forced redirects via replace clear any explicit-open marker.
  router.push({ name: "chat", server: "s", account: "b", thread: "peer2" });
  router.replace({ name: "chats", server: "s", account: "b" });
  assert.equal(router.consumeExplicitOpen(), false);

  // External hashchange in a running session counts as an explicit open.
  const stop = router.subscribe(() => {});
  win.history.pushState(null, "", "#/s/b/chats/peer3");
  for (const fn of win.listeners.get("hashchange") ?? []) fn();
  assert.equal(router.consumeExplicitOpen(), true);
  stop();
});
