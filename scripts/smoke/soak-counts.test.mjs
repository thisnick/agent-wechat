import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { after, before } from "node:test";
import {
  add,
  COUNTS_PATH,
  describe,
  empty,
  functionOf,
  idleFindings,
  named,
  perOperation,
  readCounts,
  since,
  total,
  unknownEmptyWrites,
  writes,
} from "./soak-counts.mjs";

const CONTROL = "control.sqlite from crates/wechat-store/src/lib.rs:290:9";
const REGISTRY = "registry.sqlite from crates/wechat-store/src/lib.rs:350:9";

function report({ opens = [], statements = [], transactions = [], emptyWrites = [], accountLocks = [] } = {}) {
  const base = empty();
  return { store: { ...base.store, opens, statements, transactions, emptyWrites }, accountLocks };
}

test("since subtracts label by label and drops what did not change", () => {
  const before = report({
    statements: [
      { label: CONTROL, count: 10 },
      { label: REGISTRY, count: 4 },
    ],
    transactions: [{ label: CONTROL, kind: "immediate", writes: true, count: 2 }],
  });
  const after = report({
    opens: [{ label: CONTROL, count: 1 }],
    statements: [
      { label: CONTROL, count: 15 },
      { label: REGISTRY, count: 4 },
    ],
    transactions: [
      { label: CONTROL, kind: "immediate", writes: true, count: 3 },
      { label: CONTROL, kind: "deferred read", writes: false, count: 2 },
    ],
  });
  const delta = since(after, before);
  assert.deepEqual(delta.store.opens, [{ label: CONTROL, count: 1 }]);
  assert.deepEqual(delta.store.statements, [{ label: CONTROL, count: 5 }]);
  // Two kinds under one label stay apart.
  assert.deepEqual(delta.store.transactions, [
    { label: CONTROL, kind: "immediate", writes: true, count: 1 },
    { label: CONTROL, kind: "deferred read", writes: false, count: 2 },
  ]);
  assert.deepEqual(writes(delta), [{ label: CONTROL, kind: "immediate", writes: true, count: 1 }]);
  assert.equal(total(delta.store.statements), 5);
  assert.deepEqual(since(after, after), empty());
});

test("since refuses counts from two hub processes", () => {
  const before = report({ statements: [{ label: CONTROL, count: 10 }] });
  const after = report({ statements: [{ label: CONTROL, count: 3 }] });
  assert.throws(() => since(after, before), /hub restarted in between: control\.sqlite from .* ×-7/);
});

test("add sums two processes' counts", () => {
  const first = report({ emptyWrites: [{ label: CONTROL, count: 1 }], accountLocks: [{ label: "push.rs:170:41", count: 2 }] });
  const second = report({ emptyWrites: [{ label: REGISTRY, count: 2 }], accountLocks: [{ label: "push.rs:170:41", count: 1 }] });
  const sum = add(first, second);
  assert.deepEqual(sum.store.emptyWrites, [
    { label: CONTROL, count: 1 },
    { label: REGISTRY, count: 2 },
  ]);
  assert.deepEqual(sum.accountLocks, [{ label: "push.rs:170:41", count: 3 }]);
  assert.deepEqual(add(empty(), first), first);
});

test("describe names the largest counts first, with their kinds", () => {
  assert.equal(describe([]), "none");
  const entries = [
    { label: "a", count: 1 },
    { label: "b", count: 5 },
    { label: "c", count: 3 },
  ];
  assert.equal(describe(entries), "b ×5, c ×3, a ×1");
  assert.equal(describe(entries, 2), "b ×5, c ×3, and 1 more labels");
  assert.equal(describe([{ label: CONTROL, kind: "immediate", writes: true, count: 2 }]), `immediate on ${CONTROL} ×2`);
});

async function serving(handler, run) {
  const server = createServer(handler);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    await run(`http://127.0.0.1:${server.address().port}`);
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}

test("readCounts sends the hub token and checks the report's shape", async () => {
  const counts = report({ statements: [{ label: CONTROL, count: 7 }] });
  let seen;
  await serving(
    (request, response) => {
      seen = { path: request.url, authorization: request.headers.authorization };
      response.writeHead(200, { "Content-Type": "application/json" }).end(JSON.stringify(counts));
    },
    async (endpoint) => assert.deepEqual(await readCounts(endpoint, "synthetic-token"), counts),
  );
  assert.deepEqual(seen, { path: COUNTS_PATH, authorization: "Bearer synthetic-token" });
});

test("readCounts fails, not passes, when the hub does not report", async () => {
  await serving(
    (_, response) => response.writeHead(404).end("not found"),
    (endpoint) => assert.rejects(readCounts(endpoint, "t"), /counter report unavailable: \/wx-dev\/counts answered 404/),
  );
  await serving(
    (_, response) => response.writeHead(200, { "Content-Type": "application/json" }).end(JSON.stringify({ store: {} })),
    (endpoint) => assert.rejects(readCounts(endpoint, "t"), /counter report unavailable: unexpected shape/),
  );
  let closed;
  await serving(
    () => {},
    async (endpoint) => {
      closed = endpoint;
    },
  );
  await assert.rejects(readCounts(closed, "t"), /counter report unavailable/);
});

// A stand-in for the native workspace, so functionOf reads a known file.
let root;
before(async () => {
  root = await mkdtemp(join(tmpdir(), "soak-counts-"));
  await mkdir(join(root, "crates/wechat-store/src"), { recursive: true });
  const source = [
    "impl Store {",
    "    pub fn clear_runtime(&self, id: &str, key: &str) -> Result<()> {",
    "        self.control(id, |db| {",
    '            db.execute("DELETE FROM runtime WHERE key=?1", [key])?;',
    "        })",
    "    }",
    "    pub fn runtime(&self, id: &str, key: &str) -> Result<Option<Vec<u8>>> {",
    "        self.control(id, |db| {",
  ].join("\n");
  await writeFile(join(root, "crates/wechat-store/src/operations.rs"), source);
});
after(() => rm(root, { recursive: true, force: true }));
const CLEAR = "control.sqlite from crates/wechat-store/src/operations.rs:3:14";
const RUNTIME = "control.sqlite from crates/wechat-store/src/operations.rs:8:14";

test("functionOf names the function a label's line is in", () => {
  assert.equal(functionOf(CLEAR, root), "clear_runtime");
  assert.equal(functionOf(RUNTIME, root), "runtime");
  // Account lock labels have no database.
  assert.equal(functionOf("crates/wechat-store/src/operations.rs:4:9", root), "clear_runtime");
  assert.equal(functionOf(`registry.sqlite from ${root}/crates/wechat-store/src/operations.rs:8:1`, "/elsewhere"), "runtime");
  assert.equal(functionOf("control.sqlite from crates/wechat-store/src/missing.rs:3:14", root), null);
  assert.equal(functionOf("control.sqlite outside a store call", root), null);
  assert.deepEqual(named([{ label: CLEAR, count: 2 }], root), [{ label: `clear_runtime (${CLEAR})`, count: 2 }]);
});

const LIMITS = { statementsPerPoll: 25, heartbeatWrites: 3, heartbeatStatements: 250 };

test("idleFindings allows reads per push poll and writes only for heartbeats", () => {
  const quiet = report({ statements: [{ label: RUNTIME, count: 250 }] });
  assert.deepEqual(idleFindings(quiet, { polls: 10, heartbeats: 0 }, LIMITS, root), []);
  const heartbeat = report({
    statements: [{ label: RUNTIME, count: 500 }],
    transactions: [
      { label: RUNTIME, kind: "immediate", writes: true, count: 3 },
      { label: RUNTIME, kind: "deferred read", writes: false, count: 9 },
    ],
  });
  assert.deepEqual(idleFindings(heartbeat, { polls: 10, heartbeats: 1 }, LIMITS, root), []);
  assert.deepEqual(idleFindings(heartbeat, { polls: 10, heartbeats: 0 }, LIMITS, root), [
    `ran 3 write transactions, more than 0 for 0 heartbeats: immediate on runtime (${RUNTIME}) ×3`,
    `ran 500 statements, more than 250 for 10 push polls and 0 heartbeats: runtime (${RUNTIME}) ×500`,
  ]);
});

test("idleFindings names opens and empty writes", () => {
  const churn = report({
    opens: [{ label: RUNTIME, count: 24 }],
    transactions: [{ label: CLEAR, kind: "autocommit write", writes: true, count: 2 }],
    emptyWrites: [{ label: CLEAR, count: 2 }],
  });
  assert.deepEqual(idleFindings(churn, { polls: 10, heartbeats: 1 }, LIMITS, root), [
    `opened 24 connections: runtime (${RUNTIME}) ×24`,
    `ran 2 empty write transactions: clear_runtime (${CLEAR}) ×2`,
  ]);
});

test("unknownEmptyWrites leaves out the known functions", () => {
  const run = report({
    emptyWrites: [
      { label: CLEAR, count: 14 },
      { label: RUNTIME, count: 1 },
    ],
  });
  assert.deepEqual(unknownEmptyWrites(run, ["clear_runtime"], root), [{ label: RUNTIME, count: 1 }]);
  assert.deepEqual(unknownEmptyWrites(run, ["clear_runtime", "runtime"], root), []);
});

test("perOperation divides opens and write transactions by operations", () => {
  const activity = report({
    opens: [{ label: RUNTIME, count: 6 }],
    transactions: [
      { label: RUNTIME, kind: "immediate", writes: true, count: 30 },
      { label: RUNTIME, kind: "deferred read", writes: false, count: 100 },
    ],
  });
  assert.deepEqual(perOperation(activity, 12), { opens: 0.5, writes: 2.5 });
  assert.deepEqual(perOperation(empty(), 0), { opens: 0, writes: 0 });
});
