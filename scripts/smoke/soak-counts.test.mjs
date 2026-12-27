import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { after, before } from "node:test";
import {
  add,
  admissionFindings,
  COUNTS_PATH,
  describe,
  emptyWriteFindings,
  empty,
  functionOf,
  idleBudget,
  idleFindings,
  Ledger,
  named,
  ownControlOpens,
  ownOpens,
  perOperation,
  readCounts,
  since,
  total,
  validate,
  windowPasses,
  writes,
} from "./soak-counts.mjs";

const CONTROL = "control.sqlite from crates/wechat-store/src/lib.rs:290:9";
const REGISTRY = "registry.sqlite from crates/wechat-store/src/lib.rs:350:9";

// A report with the given entries; anything left out is empty.
function report({ store = {}, accountLocks = [], loops = {}, loopsBefore = loops, sync = [] } = {}) {
  const base = empty();
  const { admission, ...restStore } = store;
  return {
    store: { ...base.store, ...restStore, admission: { ...base.store.admission, ...admission } },
    accountLocks,
    sync,
    positionSaves: base.positionSaves,
    profile: base.profile,
    loopsBefore: { ...base.loopsBefore, ...loopsBefore },
    loops: { ...base.loops, ...loops },
  };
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
  assert.deepEqual(delta.loopsBefore, empty().loopsBefore);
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
    { ...good, loopsBefore: { ...good.loopsBefore, busy: [{ label: "push" }] } },
    { ...good, store: { ...good.store, snapshotOpens: undefined } },
    { ...good, store: { ...good.store, admission: undefined } },
    { ...good, store: { ...good.store, admission: { ...good.store.admission, validationCopies: undefined } } },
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

// The soak's pinned costs, and what one account and one event stream run.
const PER_PASS = { push: 10, eventStream: 2, receivedMedia: 6, worker: 47, pushHeartbeat: 69 };
const LIMITS = {
  running: { worker: 1, push: 1, receivedMedia: 1, eventStream: 1 },
  perPass: PER_PASS,
  locksPerPass: { worker: 2, pushHeartbeat: 2 },
  heartbeatWrites: 2,
};
const RUNNING = Object.entries(LIMITS.running).map(([loop, count]) => entry(loop, count));
const BASE = { push: 50, eventStream: 10, receivedMedia: 5, worker: 1, pushHeartbeat: 1 };
const asEntries = (counts) => Object.entries(counts).map(([loop, count]) => entry(loop, count));

/**
 * The reports at the start and end of an idle window in which `passes` of each
 * loop began and each ran its pinned statements, plus `extra` statements and
 * `store` work. `busyBefore` passes were under way when the start was read and
 * had already run their statements, as a push pass waiting on its poll has;
 * `busyAfterStore` passes were under way when the start's loops were first
 * read, ran their statements after its store counts and finished before its
 * loops were read again.
 */
function idleWindow({ passes, busyBefore = { push: 1 }, busyAfterStore = {}, running = RUNNING, extra = 0, store = {} }) {
  const started = asEntries(BASE);
  const ran = Object.entries(passes).reduce((sum, [loop, count]) => sum + count * PER_PASS[loop], 0);
  const late = Object.entries(busyAfterStore).reduce((sum, [loop, count]) => sum + count * PER_PASS[loop], 0);
  const start = report({
    loopsBefore: { started, busy: combineCounts(asEntries(busyBefore), asEntries(busyAfterStore)), running },
    store: { statements: [entry(RUNTIME, 5000)] },
    loops: { started, busy: asEntries(busyBefore), running },
  });
  const end = report({
    store: {
      statements: [entry(RUNTIME, 5000 + ran + late + extra)],
      transactions: store.transactions ?? [],
      opens: store.opens ?? [],
      emptyWrites: store.emptyWrites ?? [],
    },
    loops: { started: combineCounts(started, asEntries(passes)), busy: [], running },
  });
  return [start, end];
}
function combineCounts(left, right) {
  return add(report({ loops: { started: left } }), report({ loops: { started: right } })).loops.started;
}

test("windowPasses counts from the loops read before the start's store counts", () => {
  // A worker pass ran its statements after the start's store counts and
  // finished before its loops were read again: only the earlier reading has
  // it under way.
  const [start, end] = idleWindow({ passes: { push: 3 }, busyAfterStore: { worker: 1 } });
  assert.deepEqual(windowPasses(start, end), [entry("push", 4), entry("worker", 1)]);
  assert.deepEqual(idleFindings(start, end, LIMITS, root), []);
});

// Window shapes the soak meets: about 10 push polls, 2 stream polls and one
// received-media pass a second, a worker pass every 5 s and a heartbeat every
// 30 s, with a push pass under way at the start.
const SHAPES = {
  "12 s on pull requests": { push: 117, eventStream: 23, receivedMedia: 12, worker: 2 },
  "30 s nightly, no heartbeat": { push: 300, eventStream: 60, receivedMedia: 30, worker: 6 },
  "30 s nightly, a heartbeat": { push: 300, eventStream: 60, receivedMedia: 30, worker: 6, pushHeartbeat: 1 },
  "90 s": { push: 900, eventStream: 180, receivedMedia: 90, worker: 18, pushHeartbeat: 3 },
  "slow runner": { push: 60, eventStream: 60, receivedMedia: 30, worker: 6 },
};

for (const [name, passes] of Object.entries(SHAPES))
  test(`idleBudget bounds a ${name} window and catches one statement more`, () => {
    const heartbeats = passes.pushHeartbeat ?? 0;
    const transactions = heartbeats ? [{ label: RUNTIME, kind: "deferred write", writes: true, count: 2 * heartbeats }] : [];
    const quiet = idleWindow({ passes, store: { transactions } });
    const budget = idleBudget(...quiet, PER_PASS);
    const ran = Object.entries(passes).reduce((sum, [loop, count]) => sum + count * PER_PASS[loop], 0);
    // The push pass under way at the start ran its statements before it.
    assert.equal(budget.total, ran + PER_PASS.push);
    assert.deepEqual(idleFindings(...quiet, LIMITS, root), []);
    const busier = idleWindow({ passes, store: { transactions }, extra: PER_PASS.push + 1 });
    assert.equal(idleFindings(...busier, LIMITS, root).length, 1);
  });

test("idleFindings allows writes only for heartbeats begun or under way", () => {
  const writes = { transactions: [{ label: RUNTIME, kind: "deferred write", writes: true, count: 2 }] };
  const begun = idleWindow({ passes: { push: 10, pushHeartbeat: 1 }, store: writes });
  assert.deepEqual(idleFindings(...begun, LIMITS, root), []);
  const late = idleWindow({ passes: { push: 10 }, busyBefore: { push: 1, pushHeartbeat: 1 }, store: writes });
  assert.deepEqual(idleFindings(...late, LIMITS, root), []);
  const stray = idleWindow({ passes: { push: 10 }, store: writes, extra: 11 });
  assert.deepEqual(idleFindings(...stray, LIMITS, root), [
    `ran 2 write transactions, more than 0 for 0 heartbeats: deferred write on runtime (${RUNTIME}) ×2`,
    `ran 111 statements, more than 110 for 11 push, 0 eventStream, 0 receivedMedia, 0 worker, 0 pushHeartbeat: runtime (${RUNTIME}) ×111`,
  ]);
});

test("idleFindings bounds account lock acquisitions by the passes that take them", () => {
  const lock = "crates/wechat-core/src/worker_loop.rs:119:31";
  const window = (locks) => {
    const [start, end] = idleWindow({ passes: { push: 10, receivedMedia: 3, worker: 2, pushHeartbeat: 1 } });
    end.accountLocks = [entry(lock, locks)];
    return [start, end];
  };
  // Two worker passes and a heartbeat at two each; push and received-media
  // passes take none.
  assert.deepEqual(idleFindings(...window(6), LIMITS, root), []);
  assert.deepEqual(idleFindings(...window(7), LIMITS, root), [`took the account lock 7 times, more than 6 for 2 worker, 1 pushHeartbeat: ${lock} ×7`]);
});

test("idleFindings catches a second push loop and a loop with no cost", () => {
  const doubled = [entry("eventStream", 1), entry("push", 2), entry("receivedMedia", 1), entry("worker", 1)];
  const [start, end] = idleWindow({ passes: { push: 20 }, running: doubled });
  end.loops.started.push(entry("contactSync", 3));
  assert.deepEqual(idleFindings(start, end, LIMITS, root), [
    "loops running at the start differ from eventStream ×1, push ×1, receivedMedia ×1, worker ×1: push ×2, eventStream ×1, receivedMedia ×1, worker ×1",
    "loops running at the end differ from eventStream ×1, push ×1, receivedMedia ×1, worker ×1: push ×2, eventStream ×1, receivedMedia ×1, worker ×1",
    "ran passes of loops with no pinned cost: contactSync ×3",
  ]);
  const stopped = idleWindow({ passes: { push: 20 }, running: [entry("push", 1)] });
  assert.equal(idleFindings(...stopped, LIMITS, root).length, 2);
});

test("idleFindings names opens and empty writes", () => {
  const churn = idleWindow({
    passes: { push: 10, pushHeartbeat: 1 },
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
  assert.deepEqual(ownControlOpens(activity), [entry(CLEAR, 2)]);
  assert.deepEqual(perOperation(activity, 4), { opens: 0.5, writes: 7.5 });
  assert.deepEqual(perOperation(empty(), 0), { opens: 0, writes: 0 });
});

test("admissionFindings names each exceeding admission counter and its caller", () => {
  const earlier = report({
    store: {
      admission: { rawFdOpens: [entry(RUNTIME, 2)] },
    },
  });
  const later = report({
    store: {
      opens: [entry(CLEAR, 1), entry(REGISTRY, 1)],
      admission: {
        rawFdOpens: [entry(RUNTIME, 5)],
        rawFdClosesWhileOpen: [entry(RUNTIME, 2)],
        validationCopies: [entry(CLEAR, 1)],
        controlEvictions: [entry(CLEAR, 3)],
      },
    },
  });
  const delta = since(later, earlier);
  assert.deepEqual(delta.store.admission.rawFdOpens, [entry(RUNTIME, 3)]);
  assert.deepEqual(
    admissionFindings(delta, { maxRawFdClosesWhileOpen: 0, maxValidationCopies: 0, maxControlEvictions: 0, maxControlOwnOpens: 0, maxRawFdOpens: 0 }, root),
    [
      `store.admission.rawFdClosesWhileOpen: 2 (max 0): runtime (${RUNTIME}) ×2`,
      `store.admission.validationCopies: 1 (max 0): clear_runtime (${CLEAR}) ×1`,
      `store.admission.controlEvictions: 3 (max 0): clear_runtime (${CLEAR}) ×3`,
      `control.sqlite own opens: 1 (max 0): clear_runtime (${CLEAR}) ×1`,
      `store.admission.rawFdOpens: 3 (max 0): runtime (${RUNTIME}) ×3`,
    ],
  );
  assert.deepEqual(admissionFindings(empty(), { maxControlOwnOpens: 0, maxRawFdOpens: 0 }, root), []);
});
