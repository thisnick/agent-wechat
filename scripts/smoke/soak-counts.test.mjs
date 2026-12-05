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
  emptyWriteFindings,
  empty,
  functionOf,
  idleBudget,
  idleFindings,
  Ledger,
  named,
  ownOpens,
  perOperation,
  readCounts,
  since,
  total,
  validate,
  writes,
} from "./soak-counts.mjs";

const CONTROL = "control.sqlite from crates/wechat-store/src/lib.rs:290:9";
const REGISTRY = "registry.sqlite from crates/wechat-store/src/lib.rs:350:9";

// A report with the given entries; anything left out is empty.
function report({ store = {}, accountLocks = [], loops = {} } = {}) {
  const base = empty();
  return { store: { ...base.store, ...store }, accountLocks, loops: { ...base.loops, ...loops } };
}
const entry = (label, count) => ({ label, count });

test("since subtracts counts that only go up, label by label", () => {
  const earlier = report({
    store: { statements: [entry(CONTROL, 10), entry(REGISTRY, 4)], transactions: [{ label: CONTROL, kind: "immediate", writes: true, count: 2 }] },
    loops: { started: [entry("push", 5)], busy: [entry("push", 1)], running: [entry("push", 1)] },
  });
  const later = report({
    store: {
      opens: [entry(CONTROL, 1)],
      statements: [entry(CONTROL, 15), entry(REGISTRY, 4)],
      transactions: [
        { label: CONTROL, kind: "immediate", writes: true, count: 3 },
        { label: CONTROL, kind: "deferred read", writes: false, count: 2 },
      ],
    },
    loops: { started: [entry("push", 9), entry("worker", 1)], busy: [], running: [entry("push", 1)] },
  });
  const delta = since(later, earlier);
  assert.deepEqual(delta.store.opens, [entry(CONTROL, 1)]);
  assert.deepEqual(delta.store.statements, [entry(CONTROL, 5)]);
  // Two kinds under one label stay apart.
  assert.deepEqual(delta.store.transactions, [
    { label: CONTROL, kind: "immediate", writes: true, count: 1 },
    { label: CONTROL, kind: "deferred read", writes: false, count: 2 },
  ]);
  assert.deepEqual(writes(delta), [{ label: CONTROL, kind: "immediate", writes: true, count: 1 }]);
  // Passes begun subtract; loops under way and running are readings, not sums.
  assert.deepEqual(delta.loops, { started: [entry("push", 4), entry("worker", 1)], busy: [], running: [] });
  assert.equal(total(delta.store.statements), 5);
  assert.deepEqual(since(later, later), empty());
});

test("since refuses counts from two hub processes", () => {
  const earlier = report({ store: { statements: [entry(CONTROL, 10)] } });
  const later = report({ store: { statements: [entry(CONTROL, 3)] } });
  assert.throws(() => since(later, earlier), /hub restarted in between: control\.sqlite from .* ×-7/);
});

test("add sums two processes' counts", () => {
  const first = report({ store: { emptyWrites: [entry(CONTROL, 1)] }, accountLocks: [entry("push.rs:170:41", 2)] });
  const second = report({ store: { emptyWrites: [entry(REGISTRY, 2)] }, accountLocks: [entry("push.rs:170:41", 1)] });
  const sum = add(first, second);
  assert.deepEqual(sum.store.emptyWrites, [entry(CONTROL, 1), entry(REGISTRY, 2)]);
  assert.deepEqual(sum.accountLocks, [entry("push.rs:170:41", 3)]);
  assert.deepEqual(add(empty(), first), first);
});

test("describe names the largest counts first, with their kinds", () => {
  assert.equal(describe([]), "none");
  const entries = [entry("a", 1), entry("b", 5), entry("c", 3)];
  assert.equal(describe(entries), "b ×5, c ×3, a ×1");
  assert.equal(describe(entries, 2), "b ×5, c ×3, and 1 more labels");
  assert.equal(describe([{ label: CONTROL, kind: "immediate", writes: true, count: 2 }]), `immediate on ${CONTROL} ×2`);
});

test("validate fails on a renamed or mistyped field instead of summing NaN", () => {
  const good = report({
    store: { statements: [entry(CONTROL, 3)], transactions: [{ label: CONTROL, kind: "immediate", writes: true, count: 1 }] },
    loops: { started: [entry("push", 2)] },
  });
  assert.equal(validate(good), good);
  const broken = [
    report({ store: { statements: [{ label: CONTROL, n: 3 }] } }),
    report({ store: { statements: [{ name: CONTROL, count: 3 }] } }),
    report({ store: { statements: [entry(CONTROL, Number.NaN)] } }),
    report({ store: { statements: [entry(CONTROL, -1)] } }),
    report({ store: { statements: [entry(CONTROL, 1.5)] } }),
    report({ store: { transactions: [entry(CONTROL, 1)] } }),
    report({ store: { transactions: [{ label: CONTROL, kind: "immediate", writes: "yes", count: 1 }] } }),
    report({ accountLocks: [entry("", 1)] }),
    report({ loops: { started: [{ loop: "push", count: 1 }] } }),
    { ...good, loops: undefined },
    { ...good, store: { ...good.store, snapshotOpens: undefined } },
  ];
  for (const report of broken) assert.throws(() => validate(report), /counter report unavailable/, JSON.stringify(report));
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

test("readCounts sends the hub token and checks the report", async () => {
  const counts = report({ store: { statements: [entry(CONTROL, 7)] } });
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
    (endpoint) => assert.rejects(readCounts(endpoint, "t"), /counter report unavailable: store\.opens is/),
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

test("the ledger keeps idle windows out of the activity and sums processes", () => {
  const at = (statements) => report({ store: { statements: [entry(CONTROL, statements)] } });
  const ledger = new Ledger();
  ledger.begin(at(10));
  // Activity until the idle window starts.
  ledger.end(at(40));
  // The idle window and the stop add nothing to the activity.
  ledger.retire(at(55));
  assert.deepEqual(ledger.takeActivity().store.statements, [entry(CONTROL, 30)]);
  assert.deepEqual(ledger.takeActivity(), empty());
  // The next process starts from zero; a crash closes its stretch.
  ledger.begin(at(5));
  ledger.retire(at(8));
  assert.deepEqual(ledger.takeActivity().store.statements, [entry(CONTROL, 3)]);
  assert.deepEqual(ledger.run.store.statements, [entry(CONTROL, 63)]);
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
  // A line past the end comes from a binary built from other source.
  assert.equal(functionOf("control.sqlite from crates/wechat-store/src/operations.rs:9:1", root), null);
  assert.equal(functionOf("control.sqlite from crates/wechat-store/src/missing.rs:3:14", root), null);
  assert.equal(functionOf("control.sqlite outside a store call", root), null);
  assert.deepEqual(named([entry(CLEAR, 2)], root), [entry(`clear_runtime (${CLEAR})`, 2)]);
});

const LIMITS = {
  running: { push: 1, worker: 1 },
  perPass: { push: 10, worker: 40, pushHeartbeat: 100 },
  heartbeatWrites: 2,
  edgeStatements: 3,
};
const RUNNING = [entry("push", 1), entry("worker", 1)];
// Counts at the start of an idle window and at its end, after `passes` and
// `work` more.
function window({ busy = [], passes = [], running = RUNNING, store = {} }) {
  const start = report({ store: { statements: [entry(RUNTIME, 1000)] }, loops: { started: [entry("push", 50), entry("worker", 5)], busy, running } });
  const end = add(start, report({ store, loops: { started: passes } }));
  end.loops.busy = [];
  end.loops.running = running;
  return [start, end];
}

test("idleBudget counts the passes begun and those under way at the start", () => {
  const [start, end] = window({ busy: [entry("push", 1)], passes: [entry("push", 100), entry("worker", 2)] });
  assert.deepEqual(idleBudget(start, end, LIMITS.perPass), {
    parts: [
      { loop: "push", passes: 101, statements: 1010 },
      { loop: "worker", passes: 2, statements: 80 },
      { loop: "pushHeartbeat", passes: 0, statements: 0 },
    ],
    statements: 1090,
  });
});

test("idleFindings allows each loop's reads per pass and writes only for heartbeats", () => {
  const quiet = window({ busy: [entry("push", 1)], passes: [entry("push", 100), entry("worker", 2)], store: { statements: [entry(RUNTIME, 1093)] } });
  // The budget and the statements that can move across the window's edges.
  assert.deepEqual(idleFindings(...quiet, LIMITS, root), []);
  const heartbeatWrites = [{ label: RUNTIME, kind: "deferred write", writes: true, count: 2 }];
  // A heartbeat begun in the window, or under way when it started, may write.
  const beat = window({ passes: [entry("pushHeartbeat", 1)], store: { transactions: heartbeatWrites } });
  assert.deepEqual(idleFindings(...beat, LIMITS, root), []);
  const late = window({ busy: [entry("pushHeartbeat", 1)], store: { transactions: heartbeatWrites } });
  assert.deepEqual(idleFindings(...late, LIMITS, root), []);
  const stray = window({ passes: [entry("push", 10)], store: { statements: [entry(RUNTIME, 104)], transactions: heartbeatWrites } });
  assert.deepEqual(idleFindings(...stray, LIMITS, root), [
    `ran 2 write transactions, more than 0 for 0 heartbeats: deferred write on runtime (${RUNTIME}) ×2`,
    `ran 104 statements, more than 103 for 10 push, 0 worker, 0 pushHeartbeat and the window's edges: runtime (${RUNTIME}) ×104`,
  ]);
});

test("idleFindings catches a second push loop and a loop with no cost", () => {
  const doubled = window({ running: [entry("push", 2), entry("worker", 1)], passes: [entry("push", 20), entry("eventStream", 3)] });
  assert.deepEqual(idleFindings(...doubled, LIMITS, root), [
    "loops running at the start differ from push ×1, worker ×1: push ×2, worker ×1",
    "loops running at the end differ from push ×1, worker ×1: push ×2, worker ×1",
    "ran passes of loops with no pinned cost: eventStream ×3",
  ]);
  const stopped = window({ running: [entry("push", 1)] });
  assert.equal(idleFindings(...stopped, LIMITS, root).length, 2);
});

test("idleFindings names opens and empty writes", () => {
  const churn = window({
    passes: [entry("pushHeartbeat", 1)],
    store: {
      opens: [entry(RUNTIME, 24)],
      transactions: [{ label: CLEAR, kind: "autocommit write", writes: true, count: 2 }],
      emptyWrites: [entry(CLEAR, 2)],
    },
  });
  assert.deepEqual(idleFindings(...churn, LIMITS, root), [
    `opened 24 connections: runtime (${RUNTIME}) ×24`,
    `ran 2 empty write transactions: clear_runtime (${CLEAR}) ×2`,
  ]);
});

test("emptyWriteFindings allows known functions up to their caps", () => {
  const other = "control.sqlite from crates/wechat-store/src/operations.rs:7:1";
  const run = report({ store: { emptyWrites: [entry(CLEAR, 5), entry(other, 2), entry(RUNTIME, 1)] } });
  const known = [
    { function: "clear_runtime", per: "starts", max: 1 },
    { function: "runtime", per: "operations", max: 0.5 },
  ];
  // `other` and RUNTIME are both in `runtime`.
  assert.deepEqual(emptyWriteFindings(run, known, { starts: 5, operations: 6 }, root), []);
  assert.deepEqual(emptyWriteFindings(run, known, { starts: 4, operations: 4 }, root), [
    `clear_runtime: 5 empty write transactions, more than 4: ${CLEAR} ×5`,
    `runtime: 3 empty write transactions, more than 2: ${other} ×2, ${RUNTIME} ×1`,
  ]);
  assert.deepEqual(emptyWriteFindings(run, [{ function: "runtime", per: "run", max: 3 }], { starts: 1, operations: 1 }, root), [
    `clear_runtime: 5 empty write transactions, more than 0: ${CLEAR} ×5`,
  ]);
  // A cap per something the soak doesn't count fails rather than passes.
  assert.throws(() => emptyWriteFindings(run, [{ function: "runtime", per: "rounds", max: 1 }], { starts: 1 }, root), /no count of rounds/);
});

test("perOperation leaves out read snapshots' connections", () => {
  const activity = report({
    store: {
      opens: [entry(RUNTIME, 6), entry(CLEAR, 2)],
      snapshotOpens: [entry(RUNTIME, 6)],
      transactions: [
        { label: RUNTIME, kind: "immediate", writes: true, count: 30 },
        { label: RUNTIME, kind: "deferred read", writes: false, count: 100 },
      ],
    },
  });
  assert.deepEqual(ownOpens(activity), [entry(CLEAR, 2)]);
  assert.deepEqual(perOperation(activity, 4), { opens: 0.5, writes: 7.5 });
  assert.deepEqual(perOperation(empty(), 0), { opens: 0, writes: 0 });
});
