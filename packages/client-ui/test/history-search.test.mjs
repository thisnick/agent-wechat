import test from "node:test";
import assert from "node:assert/strict";
import { HistorySearch } from "../src/history-search.ts";

const page = (items, nextCursor = null) => ({ items, nextCursor });
const deferred = () => {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
};

test("history search uses the conversation and opaque continuation with the same query", async () => {
  const calls = [];
  const search = new HistorySearch(
    {
      async messages(account, thread, options) {
        calls.push({ account, thread, ...options });
        return options.cursor
          ? page([{ id: "older", body: "needle in older history" }])
          : page([{ id: "newer", body: "needle in recent history" }], "opaque-page");
      },
    },
    "personal",
    "mei",
  );
  await search.search(" needle ");
  await search.more();
  assert.deepEqual(calls, [
    { account: "personal", thread: "mei", query: "needle", limit: 50 },
    {
      account: "personal",
      thread: "mei",
      query: "needle",
      limit: 50,
      cursor: "opaque-page",
    },
  ]);
  assert.deepEqual(
    search.snapshot().items.map((item) => item.id),
    ["newer", "older"],
  );
});

test("late search pages cannot replace a newer query or a closed conversation", async () => {
  const late = deferred();
  const search = new HistorySearch(
    {
      messages: async (_a, _t, options) => (options.query === "old" ? late.promise : page([{ id: "current" }])),
    },
    "a",
    "peer",
  );
  const older = search.search("old");
  await search.search("new");
  late.resolve(page([{ id: "stale" }]));
  await older;
  assert.equal(search.snapshot().query, "new");
  assert.deepEqual(search.snapshot().items, [{ id: "current" }]);

  const afterClose = deferred();
  const closed = new HistorySearch({ messages: () => afterClose.promise }, "b", "peer");
  const request = closed.search("private to b");
  let updates = 0;
  closed.subscribe(() => updates++);
  closed.close();
  afterClose.resolve(page([{ id: "wrong-account" }]));
  await request;
  assert.equal(updates, 0);
  assert.deepEqual(closed.snapshot().items, []);
});

test("clearing a query invalidates pending results without fetching all history", async () => {
  const late = deferred();
  let calls = 0;
  const search = new HistorySearch(
    {
      messages: () => {
        calls++;
        return late.promise;
      },
    },
    "a",
    "peer",
  );
  const request = search.search("needle");
  await search.search(" ");
  late.resolve(page([{ id: "stale" }]));
  await request;
  assert.equal(calls, 1);
  assert.deepEqual(search.snapshot(), {
    query: "",
    items: [],
    nextCursor: null,
    loading: false,
    error: null,
  });
});

test("history search automatically continues through empty scan windows until a match or end of history", async () => {
  const cursors = [];
  const search = new HistorySearch(
    {
      async messages(_a, _t, options) {
        cursors.push(options.cursor ?? null);
        if (!options.cursor) return page([], "window-1");
        if (options.cursor === "window-1") return page([], "window-2");
        return page([{ id: "old-hit", body: "found deep in history" }], "window-3");
      },
    },
    "personal",
    "mei",
  );
  const snapshots = [];
  search.subscribe(() => snapshots.push({ ...search.snapshot() }));

  await search.search("deep");
  assert.deepEqual(cursors, [null, "window-1", "window-2"]);
  // Never dropped loading to false with 0 items while nextCursor was still set.
  assert.equal(
    snapshots.some((s) => !s.loading && s.items.length === 0 && s.nextCursor !== null),
    false,
  );
  assert.deepEqual(search.snapshot(), {
    query: "deep",
    items: [{ id: "old-hit", body: "found deep in history" }],
    nextCursor: "window-3",
    loading: false,
    error: null,
  });

  // Continuing past the end across another empty window finishes with nextCursor=null.
  const emptyEnd = new HistorySearch(
    {
      async messages(_a, _t, options) {
        return options.cursor ? page([], null) : page([], "scan-1");
      },
    },
    "personal",
    "mei",
  );
  await emptyEnd.search("absent");
  assert.deepEqual(emptyEnd.snapshot(), {
    query: "absent",
    items: [],
    nextCursor: null,
    loading: false,
    error: null,
  });
});

test("stopping mid-scan aborts the in-flight page, preserves nextCursor, and lets more() resume", async () => {
  const second = deferred();
  let aborted = false;
  const cursors = [];
  const search = new HistorySearch(
    {
      async messages(_a, _t, options, signal) {
        cursors.push(options.cursor ?? null);
        if (!options.cursor) return page([], "after-20k");
        if (cursors.length === 2) {
          signal?.addEventListener("abort", () => {
            aborted = true;
          });
          return second.promise;
        }
        return page([{ id: "resumed-hit", body: "found after resume" }], null);
      },
    },
    "personal",
    "mei",
  );

  const running = search.search("needle");
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(search.snapshot().loading, true);
  assert.equal(search.snapshot().nextCursor, "after-20k");

  search.stop();
  second.resolve(page([{ id: "stale-after-stop" }], "stale-cursor"));
  await running;

  assert.equal(aborted, true);
  assert.deepEqual(search.snapshot(), {
    query: "needle",
    items: [],
    nextCursor: "after-20k",
    loading: false,
    error: null,
  });

  await search.more();
  assert.deepEqual(cursors, [null, "after-20k", "after-20k"]);
  assert.deepEqual(search.snapshot(), {
    query: "needle",
    items: [{ id: "resumed-hit", body: "found after resume" }],
    nextCursor: null,
    loading: false,
    error: null,
  });
});
