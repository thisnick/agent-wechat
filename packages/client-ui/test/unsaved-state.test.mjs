import test from "node:test";
import assert from "node:assert/strict";
import { IDBFactory } from "fake-indexeddb";
import { BrowserCache } from "../src/browser-cache.ts";

/** One tab's `sessionStorage`. */
function tab() {
  const values = new Map();
  return {
    values,
    get length() {
      return values.size;
    },
    key: (index) => [...values.keys()][index] ?? null,
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, String(value)),
    removeItem: (key) => values.delete(key),
  };
}

function browser(t) {
  const factory = new IDBFactory();
  let release;
  const slowBytes = new Promise((resolve) => (release = () => resolve(new ArrayBuffer(1))));
  // Before the caches close, which waits for their writes.
  t.after(release);
  let time = 1_000;
  const open = async (tabStorage) => {
    const cache = new BrowserCache("https://hub.test", "hub-1", { factory, tabStorage, broadcast: false, now: () => time });
    t.after(() => cache.close());
    await cache.primeRecovery(["a"]);
    return cache;
  };
  /** Holds up every write queued after this, as a slow avatar save does. */
  const blockWrites = (cache) => cache.saveBlob("avatars", "a", "slow", { blob: { size: 1, type: "image/png", arrayBuffer: () => slowBytes }, checkedAt: 0 });
  return { open, blockWrites, release, wait: (ms) => (time += ms) };
}

test("a reload keeps changes, removals and drafts that IndexedDB doesn't have yet, and saves them", async (t) => {
  const { open, blockWrites } = browser(t);
  const mine = tab();
  const before = await open(mine);
  before.writeState("a", "changed", "old");
  before.writeState("a", "removed", "old");
  before.writeState("a", "peer", { text: "old" }, "drafts");
  await before.flush();
  assert.equal(mine.length, 0, "a saved change leaves no note");
  blockWrites(before);
  before.writeState("a", "changed", "newer");
  before.writeState("a", "changed", "newest");
  before.writeState("a", "removed", null);
  before.writeState("a", "peer", null, "drafts");

  const check = (cache) => {
    assert.equal(cache.readState("a", "changed"), "newest");
    assert.equal(cache.readState("a", "removed"), undefined);
    assert.equal(cache.readState("a", "peer", "drafts"), undefined);
  };
  const after = await open(mine);
  check(after);
  await after.flush();
  assert.equal(mine.length, 0);
  check(await open(tab()));
});

test("a later change from another tab wins over an unsaved one", async (t) => {
  const { open, blockWrites, wait } = browser(t);
  const mine = tab();
  const before = await open(mine);
  blockWrites(before);
  before.writeState("a", "send:one", "mine");
  wait(5);
  const other = await open(tab());
  other.writeState("a", "send:one", "theirs");
  await other.flush();

  const after = await open(mine);
  assert.equal(after.readState("a", "send:one"), "theirs");
  assert.equal(mine.length, 0);
});

test("an earlier change from another tab doesn't replace an unsaved one", async (t) => {
  const { open, blockWrites, wait } = browser(t);
  const mine = tab();
  const other = await open(tab());
  const before = await open(mine);
  other.writeState("a", "send:one", "theirs");
  await other.flush();
  wait(5);
  blockWrites(before);
  before.writeState("a", "send:one", "mine");

  assert.equal((await open(mine)).readState("a", "send:one"), "mine");
});

test("a full tab storage drops the older note instead of restoring it", async (t) => {
  const { open, blockWrites } = browser(t);
  const mine = tab();
  const before = await open(mine);
  blockWrites(before);
  before.writeState("a", "send:one", "older");
  mine.setItem = () => {
    throw new DOMException("full", "QuotaExceededError");
  };
  before.writeState("a", "send:one", "newer");
  assert.equal(mine.length, 0);
  assert.equal(before.readState("a", "send:one"), "newer");
});

test("an unsaved change doesn't bring back what another tab removed later", async (t) => {
  const { open, blockWrites, wait } = browser(t);
  const mine = tab();
  const before = await open(mine);
  const other = await open(tab());
  blockWrites(before);
  before.writeState("a", "peer", { text: "hello" }, "drafts");
  wait(5);
  other.writeState("a", "peer", null, "drafts");
  await other.flush();

  assert.equal((await open(mine)).readState("a", "peer", "drafts"), undefined);
  assert.equal(mine.length, 0);
});

test("a write that waited doesn't replace a later change", async (t) => {
  const { open, blockWrites, wait, release } = browser(t);
  // Both pages are in one tab, as while the app reconnects to the same hub.
  const mine = tab();
  const old = await open(mine);
  blockWrites(old);
  old.writeState("a", "send:one", "old");
  const current = await open(mine);
  wait(5);
  current.writeState("a", "send:one", "new");
  assert.equal(mine.length, 1);
  await current.flush();
  release();
  await old.flush();
  assert.equal((await open(tab())).readState("a", "send:one"), "new");
});

test("an older page's saved write keeps the note of a later change", async (t) => {
  const { open, blockWrites, wait, release } = browser(t);
  const mine = tab();
  const old = await open(mine);
  const current = await open(mine);
  old.writeState("a", "send:one", "old");
  blockWrites(current);
  wait(5);
  current.writeState("a", "send:one", "new");
  await old.flush();
  assert.equal(mine.length, 1);
  assert.equal((await open(mine)).readState("a", "send:one"), "new");
  release();
});

test("an unreadable note is dropped and doesn't hide the others", async (t) => {
  const { open, blockWrites } = browser(t);
  const mine = tab();
  const before = await open(mine);
  blockWrites(before);
  before.writeState("a", "send:one", "one");
  const [name] = mine.values.keys();
  before.writeState("a", "send:two", "two");
  mine.setItem(name, "{");
  const after = await open(mine);
  assert.equal(after.readState("a", "send:two"), "two");
  await after.flush();
  assert.equal(mine.length, 0);
});

test("a removed record is forgotten after 30 days", async (t) => {
  const { open, wait } = browser(t);
  const first = await open(tab());
  first.writeState("a", "send:one", null);
  await first.flush();
  assert.equal((await open(tab())).removedState("a", "send:one"), true);
  wait(31 * 24 * 60 * 60 * 1000);
  assert.equal((await open(tab())).removedState("a", "send:one"), false);
});

test("a change made after the clock was set back is kept", async (t) => {
  const { open, blockWrites, wait } = browser(t);
  const mine = tab();
  const other = await open(tab());
  const before = await open(mine);
  other.writeState("a", "saved", "older");
  other.writeState("a", "unsaved", "older");
  await other.flush();
  wait(-500);
  before.writeState("a", "saved", "newer");
  await before.flush();
  blockWrites(before);
  before.writeState("a", "unsaved", "newer");

  const after = await open(mine);
  assert.equal(after.readState("a", "saved"), "newer");
  assert.equal(after.readState("a", "unsaved"), "newer");
});

test("opening a chat doesn't replace a draft from another tab", async (t) => {
  const { open, wait } = browser(t);
  const mine = await open(tab());
  const other = await open(tab());
  other.saveDraft("a", "peer", { text: "hello" });
  await other.flush();
  wait(5);
  mine.saveDraft("a", "peer", null);
  await mine.flush();
  assert.deepEqual((await open(tab())).readState("a", "peer", "drafts"), { text: "hello" });
});
