import test from "node:test";
import assert from "node:assert/strict";
import { NativeApiError } from "@agent-wechat/shared";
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
    stopped: false,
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
    stopped: false,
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
    stopped: false,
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
    stopped: true,
    error: null,
  });

  await search.more();
  assert.deepEqual(cursors, [null, "after-20k", "after-20k"]);
  assert.deepEqual(search.snapshot(), {
    query: "needle",
    items: [{ id: "resumed-hit", body: "found after resume" }],
    nextCursor: null,
    loading: false,
    stopped: false,
    error: null,
  });
});

test("stopping before the first page arrives records stopped state without empty-results confusion", async () => {
  const first = deferred();
  let aborted = false;
  let calls = 0;
  const search = new HistorySearch(
    {
      async messages(_a, _t, _options, signal) {
        calls += 1;
        if (calls === 1) {
          signal?.addEventListener("abort", () => {
            aborted = true;
          });
          return first.promise;
        }
        return page([{ id: "hit-1", body: "found on retry" }], null);
      },
    },
    "personal",
    "mei",
  );

  const running = search.search("needle");
  await new Promise((resolve) => setTimeout(resolve, 5));
  assert.equal(search.snapshot().loading, true);
  assert.equal(search.snapshot().nextCursor, null);

  search.stop();
  first.resolve(page([{ id: "stale" }], "stale"));
  await running;

  assert.equal(aborted, true);
  assert.deepEqual(search.snapshot(), {
    query: "needle",
    items: [],
    nextCursor: null,
    loading: false,
    stopped: true,
    error: null,
  });

  // Retrying clears stopped and completes normally.
  await search.search("needle");
  assert.deepEqual(search.snapshot(), {
    query: "needle",
    items: [{ id: "hit-1", body: "found on retry" }],
    nextCursor: null,
    loading: false,
    stopped: false,
    error: null,
  });
});

test("transient errors preserve nextCursor for resume while expired or invalid cursors clear nextCursor for restart", async () => {
  // 1. Network error during more() keeps nextCursor so Retry calls more() from the same cursor.
  const networkCursors = [];
  let failNetworkOnce = true;
  const networkSearch = new HistorySearch(
    {
      async messages(_a, _t, options) {
        networkCursors.push(options.cursor ?? null);
        if (!options.cursor) return page([{ id: "p1" }], "cur-1");
        if (failNetworkOnce) {
          failNetworkOnce = false;
          throw new Error("network hiccup");
        }
        return page([{ id: "p2" }], null);
      },
    },
    "personal",
    "mei",
  );
  await networkSearch.search("needle");
  await networkSearch.more();
  assert.equal(networkSearch.snapshot().nextCursor, "cur-1");
  assert.ok(networkSearch.snapshot().error);
  await networkSearch.more();
  assert.deepEqual(networkCursors, [null, "cur-1", "cur-1"]);
  assert.deepEqual(
    networkSearch.snapshot().items.map((item) => item.id),
    ["p1", "p2"],
  );
  assert.equal(networkSearch.snapshot().error, null);

  // 2. pagination_cursor_expired and invalid_cursor clear nextCursor so Retry restarts cleanly.
  for (const code of ["pagination_cursor_expired", "invalid_cursor"]) {
    const cursors = [];
    let failStaleOnce = true;
    const staleSearch = new HistorySearch(
      {
        async messages(_a, _t, options) {
          cursors.push(options.cursor ?? null);
          if (!options.cursor) return page([{ id: "fresh-1" }], "cur-1");
          if (failStaleOnce) {
            failStaleOnce = false;
            throw new NativeApiError(code === "invalid_cursor" ? 400 : 409, code);
          }
          return page([{ id: "fresh-2" }], null);
        },
      },
      "personal",
      "mei",
    );
    await staleSearch.search("needle");
    await staleSearch.more();
    assert.equal(staleSearch.snapshot().nextCursor, null, `code=${code} must clear nextCursor`);
    assert.ok(staleSearch.snapshot().error, `code=${code} must set error`);
    // Retry button sees nextCursor === null and calls search("needle") from the start.
    await staleSearch.search("needle");
    assert.deepEqual(cursors, [null, "cur-1", null]);
    assert.equal(staleSearch.snapshot().nextCursor, "cur-1");
    assert.equal(staleSearch.snapshot().error, null);
  }
});
