// Repeats ordinary activity against the local upstream simulator and checks that
// the hub's own storage stops growing. All accounts, data and the upstream are
// synthetic; nothing reaches WeChat. Besides messages, group changes and pins,
// rounds post a text Moment only the account sees and delete it again.
//
// At each checkpoint the hub is stopped and `wx-dev audit` reads its data folder:
// - every runtime note has a registered kind and a bounded key;
// - work queues are empty once activity stops;
// - notes kept forever stop growing once the contacts and groups are fixed;
// - notes that grow with traffic grow at a steady rate per operation;
// - no `.sqlite-admission-*` copy is left after a start;
// - graceful shutdown checkpoints and removes `-wal`/`-shm` for both registry and control stores;
// - no staged sync reply, of messages or Moments, is left unapplied.
// Before each checkpoint the hub must finish its queued work, failed group
// refreshes waiting for a retry included, and then stay quiet: while idle (with an active
// SSE `/events/stream` consumer) it sends the simulator nothing but its notification
// polls and heartbeats, keeps `control.sqlite-shm` mapped without inode churn, and
// avoids physical disk write churn.
//
// The hub's own work counts (#960, read from `wx-dev hub` at /wx-dev/counts and,
// for the work of shutting down, printed by it on exit) are checked too, against
// the numbers in LIMITS below:
// - while idle it runs exactly one of each background loop, opens no
//   connection, runs no empty write transaction, writes only for heartbeats,
//   and runs no more statements than each loop's pinned cost per pass times
//   the passes it counted;
// - connections it opens for itself (not for read snapshots, which follow the
//   soak's own reads) and write transactions per operation stay steady from
//   one checkpoint to the next;
// - shutting down a settled hub runs no empty write transaction;
// - over the whole run, empty write transactions come only from the known
//   functions in LIMITS, within their caps.
// Every failure names the store call and its count.
//
// Each round also runs Moments activity (soak-moments.mjs): contacts' likes and
// comments reach the hub through the Moments sync, and the account likes and
// comments through the API. Each checkpoint compares the hub's Moments requests
// with what the soak did: one sync per Moments notice, one post read per
// notice, one request per reaction, and no sync key behind one already returned.
//
// Each checkpoint also checks what a saved sync position costs in the official
// profile (soak-positions.mjs): bytes written, file size and journal size per
// save must not depend on earlier saves, and no worker pass may fail while push
// is connected. One more start checks it from a nearly full profile store.
//
// SOAK_ROUNDS (default 6), SOAK_CHECKPOINT_EVERY (2), SOAK_IDLE_SECONDS (12) and
// SOAK_SEED (1) size the run. SOAK_DATA_DIR keeps the data folder, and
// SOAK_REPORT writes the checkpoint measurements as JSON.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { NativeWeChatClient } from "../../packages/shared/src/native-client.ts";
import * as counted from "./soak-counts.mjs";
import { MomentsActivity, findings as momentsFindings } from "./soak-moments.mjs";
import * as positions from "./soak-positions.mjs";
import { formatUnknownFamilies, queryScanFindings, RETENTION_ADVANCE_DAYS, retentionFindings } from "./soak-retention.mjs";

const repository = resolve(import.meta.dirname, "../..");
const binary =
  process.env.WX_DEV_BINARY ?? join(repository, "packages/native-client-rust/target/debug", process.platform === "win32" ? "wx-dev.exe" : "wx-dev");
const rounds = setting("SOAK_ROUNDS", 6);
const checkpointEvery = setting("SOAK_CHECKPOINT_EVERY", 2);
const idleSeconds = setting("SOAK_IDLE_SECONDS", 12);
const seed = setting("SOAK_SEED", 1);
const execute = promisify(execFile);
const temporary = process.env.SOAK_DATA_DIR ? null : await mkdtemp(join(tmpdir(), "agent-wechat-soak-"));
const data = process.env.SOAK_DATA_DIR ? resolve(process.env.SOAK_DATA_DIR) : join(temporary, "soak");
const account = "personal";
const peers = ["sim_mei", "sim_daniel"];
// Requests a hub makes while idle: notification polls and heartbeats.
const IDLE_REQUESTS = new Set(["poll", "heartbeat"]);
// The kind of note that queues a group refresh (runtime_keys.rs).
const GROUP_REFRESH = "incoming-group-pending:<sha256>";
const nativeRoot = join(repository, "packages/native-client-rust");
// The hub's work limits, measured on this branch. Each checkpoint prints the
// measured numbers ("idle work: ..."); lower these as the hub does less.
const LIMITS = {
  idle: {
    // One account and the soak's one event stream.
    running: { worker: 1, push: 1, receivedMedia: 1, eventStream: 1 },
    // Statements per pass of each loop while idle, each measured between two
    // readings with no other pass of a kind but push and event stream under
    // way: a push pass checks the session (10), an event stream pass reads new
    // events (2), a received-media pass finds nothing queued (2), a worker
    // pass finds nothing to do (47) and a push heartbeat checks and saves the
    // login (69). The budget counts a pass under way at the window's start in
    // full, so it is an upper bound whatever the window's length.
    perPass: { push: 10, eventStream: 2, receivedMedia: 2, worker: 47, pushHeartbeat: 69 },
    // Account lock acquisitions per pass while idle, measured the same way:
    // two for a worker pass and two for a push heartbeat. The other loops
    // take none: a received-media pass looks for queued media before it
    // takes the lock (#988).
    locksPerPass: { worker: 2, pushHeartbeat: 2 },
    // A push heartbeat saves the network authorization and finishes its
    // publication.
    heartbeatWrites: 2,
  },
  // Bytes per save of a sync position to the official profile, whatever the
  // number of saves before it: a store file of the 64 KiB a new profile starts
  // with; that and the checksum file, which a rewrite replaces twice; and the
  // journal, which holds both files as JSON.
  positions: { writtenBytes: 73_728, fileBytes: 65_536, journalBytes: 288 * 1024 },
  // Callers allowed to run empty write transactions, which take the write
  // lock and change nothing. None since #988: recovery and clean-up read
  // first. An entry is `{ function, per, max }`: `function` is the store
  // function, or the caller for one that counts under its caller's line, and
  // `max` is allowed per unit of `per` ("starts", "pins", "media" or "run").
  knownEmptyWrites: [],
};
const processes = new Set();
const checkpoints = [];
const totals = {
  operations: 0,
  groupChanges: 0,
  races: 0,
  crashes: 0,
  restarts: 0,
  starts: 0,
  pins: 0,
  folds: 0,
  mutes: 0,
  sends: 0,
  media: 0,
  sidecarOnlyMedia: 0,
};
let retentionReport;
let remote;
let hub;
let hubToken;
let a;
let controlToken;
let room;
let ownUsername;
let random = mulberry32(seed);
let moments;
// The hub's work counts (#960): the whole run's, summed over hub processes,
// and the activity since the last checkpoint.
const ledger = new counted.Ledger();

function setting(name, fallback) {
  const value = Number(process.env[name] ?? fallback);
  assert.ok(Number.isInteger(value) && value > 0, `${name} must be a positive integer`);
  return value;
}
function mulberry32(state) {
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
function between(low, high) {
  return low + Math.floor(random() * (high - low + 1));
}
async function waitFor(label, condition, timeout = 30000) {
  const deadline = Date.now() + timeout;
  let lastError;
  while (Date.now() < deadline) {
    try {
      const value = await condition();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`Timed out: ${label}`, { cause: lastError });
}
async function start(command, args = []) {
  const child = spawn(binary, [command, "--data-dir", data, ...args], { stdio: ["ignore", "pipe", "pipe"] });
  processes.add(child);
  child.once("exit", () => processes.delete(child));
  let diagnostics = "";
  child.stderr.on("data", (chunk) => {
    diagnostics = (diagnostics + chunk).slice(-4000);
  });
  let output = "";
  const closed = new Promise((resolve) => child.stdout.once("end", resolve));
  const ready = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`Startup timeout: ${command}`)), 60000);
    child.once("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`${command} exited ${code}: ${diagnostics}`));
    });
    child.stdout.on("data", (chunk) => {
      output += chunk;
      if (output.includes("\n")) {
        clearTimeout(timer);
        try {
          resolve(JSON.parse(output.slice(0, output.indexOf("\n"))));
        } catch (error) {
          reject(error);
        }
      }
    });
  });
  assert.equal(ready.state, "ready");
  // The lines printed after the first, once the process has closed stdout.
  const rest = async () => {
    await closed;
    return output.split("\n").slice(1).filter(Boolean);
  };
  return { child, ready, rest };
}
async function control(input) {
  const response = await fetch(`http://${remote.ready.upstream}/control`, {
    method: "POST",
    headers: { Authorization: `Bearer ${controlToken}`, "Content-Type": "application/json" },
    body: JSON.stringify(input),
    signal: AbortSignal.timeout(5000),
  });
  assert.equal(response.status, 200, `Control ${input.op}: ${await response.clone().text()}`);
  return response.json();
}
async function state() {
  const response = await fetch(`http://${remote.ready.upstream}/state`, { headers: { Authorization: `Bearer ${controlToken}` } });
  assert.equal(response.status, 200);
  return response.json();
}
async function requests() {
  return (await state()).requests ?? {};
}
function active(counts) {
  return Object.entries(counts)
    .filter(([op]) => !IDLE_REQUESTS.has(op))
    .reduce((sum, [, n]) => sum + n, 0);
}
async function startHub() {
  hub = await start("hub", ["--upstream", remote.ready.upstream, "--print-counts-on-exit"]);
  totals.starts += 1;
  hubToken = (await readFile(hub.ready.tokenFile, "utf8")).trim();
  a = new NativeWeChatClient({ baseUrl: hub.ready.endpoint, token: hubToken });
}
async function hubCounts() {
  return counted.readCounts(hub.ready.endpoint, hubToken);
}
// Starts counting activity in the running hub.
async function beginActivity() {
  ledger.begin(await hubCounts());
}
async function waitConnected() {
  await waitFor(`${account} push connected`, async () => (await a.account(account)).incomingTransport === "simulator_push", 60000);
}
// Stops the hub gracefully and counts the work of shutting down, from the
// counts it prints once its store has closed. With `checkShutdown`, which a
// checkpoint passes once the idle window has shown the hub settled, shutting
// down may run no empty write transaction.
async function stopHub({ checkShutdown = false } = {}) {
  const before = await hubCounts();
  ledger.end(before);
  const status = await a.status();
  await a.request("v1/daemon/shutdown", {
    method: "POST",
    body: JSON.stringify({ pid: status.pid, serverId: status.serverId, ownershipGeneration: status.ownershipGeneration }),
  });
  await waitFor("hub shutdown", () => hub.child.exitCode !== null || hub.child.signalCode !== null);
  const lines = (await hub.rest()).filter((line) => line.startsWith("{"));
  const stopped = lines.map((line) => JSON.parse(line)).find((line) => line.state === "stopped");
  assert.ok(stopped, "counter report unavailable: the hub printed no counts when it stopped");
  const final = counted.validate(stopped.counts);
  const shutdown = counted.since(final, before);
  const empty = counted.named(shutdown.store.emptyWrites, nativeRoot);
  console.error(
    `shutdown: ${counted.total(shutdown.store.statements)} statements, ${counted.total(counted.writes(shutdown))} write transactions, ${counted.total(shutdown.store.opens)} opens, empty writes ${counted.describe(empty)}`,
  );
  if (checkShutdown) {
    assert.deepEqual(empty, [], "empty write transactions while shutting down");
    const admissionShutdown = counted.admissionFindings(
      shutdown,
      { maxRawFdClosesWhileOpen: 0, maxValidationCopies: 0, maxControlEvictions: 0, maxControlOwnOpens: 0 },
      nativeRoot,
    );
    assert.deepEqual(admissionShutdown, [], "store admission invariant violated while shutting down");
  }
  ledger.retire(final);
}
async function crashHub() {
  ledger.retire(await hubCounts());
  hub.child.kill("SIGKILL");
  await waitFor("hub killed", () => hub.child.exitCode !== null || hub.child.signalCode !== null);
  totals.crashes += 1;
}
// Checks the hub's Moments requests so far against what the soak did.
async function checkMoments() {
  const current = await state();
  const simulated = current.accounts.find((item) => item.id === account)?.moments;
  const asked = Object.keys(moments.expected).map((op) => `${op} ${current.requests?.[op] ?? 0}/${moments.expected[op]}`);
  console.error(`  moments: ${asked.join(", ")} (requests/expected), ${JSON.stringify(simulated)}`);
  const problems = momentsFindings(current.requests ?? {}, simulated, moments.expected, totals.crashes);
  assert.deepEqual(problems, [], "Moments requests differ from the soak's activity");
}
async function audit() {
  const { stdout } = await execute(binary, ["audit", "--data-dir", data], { timeout: 60000, maxBuffer: 16 << 20 });
  return JSON.parse(stdout);
}
// The work the running hub still has queued, by kind of note, such as a failed
// group refresh waiting for its retry time.
async function queuedWork() {
  const { stdout } = await execute(binary, ["queued", "--data-dir", data], { timeout: 60000 });
  const work = JSON.parse(stdout)[account];
  assert.ok(work, "queued work of the account");
  return work;
}
async function retain(advanceDays = RETENTION_ADVANCE_DAYS) {
  const { stdout } = await execute(binary, ["retain", "--data-dir", data, "--advance-days", advanceDays.join(",")], {
    timeout: 60000,
    maxBuffer: 16 << 20,
  });
  return JSON.parse(stdout);
}
async function finishOperation(label, operation) {
  return waitFor(label, async () => {
    const current = await a.operation(account, operation.id);
    if (["failed", "needs_review", "cancelled"].includes(current.state)) throw new Error(`${label}: ${JSON.stringify(current)}`);
    return current.state === "succeeded" && current;
  });
}
async function settleSend(intent) {
  return waitFor("send accepted", async () => {
    const current = await a.send(account, intent.id);
    if (["failed", "cancelled"].includes(current.state)) throw new Error(JSON.stringify(current));
    return current.state === "accepted" && current.localMessageId && current;
  });
}
async function login() {
  await a.createAccount(account);
  const operation = await a.login(account, { strategy: "qr", qrRefresh: { mode: "manual", maxRefreshes: 0 } }, `login-${account}`);
  await waitFor("QR ready", async () => (await a.operation(account, operation.id)).state === "awaiting_scan");
  await control({ op: "login", account, status: "approved" });
  await waitFor(
    "signed in",
    async () => {
      const current = await a.operation(account, operation.id);
      if (["failed", "expired", "rejected"].includes(current.state)) throw new Error(JSON.stringify(current));
      return current.state === "succeeded";
    },
    120000,
  );
  await waitConnected();
}
async function announcement(text) {
  await waitFor(`group announcement "${text}"`, async () => (await a.group(account, room)).announcement === text, 60000);
}
// Fails the refresh's roster lookup after it has fetched the group, then changes
// the group again before the retry: the #722 sequence that used to loop.
//
// The injected failure belongs to this change's own refresh. A refresh from an
// earlier race may still be waiting to retry, and would use the failure up:
// then this change isn't raced, and the older refresh backs off for 10 seconds
// and runs again long after the round.
async function racedGroupChange(index) {
  let queued;
  try {
    await waitFor("earlier group refreshes to finish", async () => {
      queued = await queuedWork();
      return !(GROUP_REFRESH in queued);
    });
  } catch (error) {
    throw new Error(`an earlier group refresh was still queued before race ${index}: ${JSON.stringify(queued) ?? "not read"}`, { cause: error });
  }
  await control({ op: "metadata_fault", account, kind: "room", count: 1 });
  await control({ op: "group_change", account, room, announcement: `Soak race ${index} first` });
  await waitFor("failed roster lookup", async () => (await state()).accounts.find((item) => item.id === account)?.metadataFaults?.room === 0, 60000);
  const last = `Soak race ${index} second`;
  await control({ op: "group_change", account, room, announcement: last });
  totals.groupChanges += 2;
  totals.races += 1;
  return last;
}
async function round(index) {
  // The first two rounds run every kind of operation in a fixed order, so the
  // first checkpoint has seen them all. Later rounds vary counts and order.
  const fixed = index < 2;
  const steps = [];
  const direct = fixed ? 4 : between(1, 6);
  for (let i = 0; i < direct; i++) steps.push(() => control({ op: "inbound", account, peer: peers[i % 2], body: `Soak ${seed}.${index}.${i}` }));
  const group = fixed ? 2 : between(0, 4);
  for (let i = 0; i < group; i++)
    steps.push(() => control({ op: "inbound", account, peer: room, sender: peers[i % 2], body: `Soak group ${seed}.${index}.${i}` }));
  const sends = fixed ? 2 : between(0, 3);
  for (let i = 0; i < sends; i++)
    steps.push(async () => {
      totals.sends += 1;
      return settleSend(await a.sendText(account, peers[(index + i) % 2], `Soak reply ${seed}.${index}.${i}`, `soak-send-${seed}-${index}-${i}`));
    });
  const mediaKinds = ["file", "image", "voice", "video", "sticker"];
  if (fixed) {
    // Cover every media kind (including sidecar-only sticker and failed advertised image) before checkpoint 0.
    const kinds = index === 0 ? ["file", "image", "voice"] : ["video", "sticker"];
    for (const kind of kinds) {
      steps.push(() => {
        totals.media += 1;
        if (kind === "sticker") totals.sidecarOnlyMedia += 1;
        return control(
          kind === "sticker"
            ? { op: "receive_media", account, peer: room, sender: peers[index % 2], kind }
            : { op: "receive_media", account, peer: peers[index % 2], kind },
        );
      });
    }
    if (index === 1) {
      steps.push(() => {
        totals.media += 1;
        return control({ op: "advertise_image", account, peer: peers[0] });
      });
    }
  } else if (random() < 0.7) {
    const kind = mediaKinds[index % mediaKinds.length];
    steps.push(() => {
      totals.media += 1;
      if (kind === "sticker") totals.sidecarOnlyMedia += 1;
      return control(
        kind === "sticker"
          ? { op: "receive_media", account, peer: room, sender: peers[index % 2], kind }
          : { op: "receive_media", account, peer: peers[index % 2], kind },
      );
    });
  }
  if (fixed || random() < 0.5)
    steps.push(async () => {
      totals.pins += 1;
      return finishOperation("pin", await a.setThreadPinned(account, peers[0], index % 2 === 0, `soak-pin-${seed}-${index}`));
    });
  if (fixed || random() < 0.5)
    steps.push(async () => {
      const folded = index % 2 === 0;
      if (folded) {
        totals.mutes += 1;
        await finishOperation("mute", await a.setThreadMuted(account, room, true, `soak-mute-${seed}-${index}`));
      }
      totals.folds += 1;
      return finishOperation("fold", await a.setThreadFolded(account, room, folded));
    });
  if (fixed || random() < 0.5) steps.push(() => control({ op: "status_notification", account, operation_id: index % 2 === 0 ? 2 : 11 }));
  steps.push(...moments.steps(index, fixed, random));
  if (!fixed)
    for (let i = steps.length - 1; i > 0; i--) {
      const j = Math.floor(random() * (i + 1));
      [steps[i], steps[j]] = [steps[j], steps[i]];
    }
  for (const step of steps) await step();
  // Drive concurrent read_snapshot-backed reads alongside a write so -shm read
  // marks update under active Store::control traffic (#1209).
  await Promise.all([
    a.sendText(account, peers[0], `Soak concurrent ${seed}.${index}`, `soak-concurrent-${seed}-${index}`).then(settleSend),
    a.account(account),
    a.thread(account, peers[0]),
    a.thread(account, peers[1]),
    a.messages(account, peers[0], { limit: 10 }),
    a.group(account, room),
  ]);
  // A Moments post and its deletion are one step but two operations.
  totals.operations += steps.length + 1 + moments.takeExtraOperations();
  let last;
  if (index % 2 === 1) last = await racedGroupChange(index);
  else {
    last = `Soak round ${index}`;
    await control({ op: "group_change", account, room, announcement: last });
    totals.groupChanges += 1;
  }
  totals.operations += 1;
  await announcement(last);
  // A message arriving in between changes the read version; read it again.
  for (let attempt = 0; attempt < 5; attempt++) {
    const thread = await a.thread(account, peers[1]);
    if (!((thread.unreadCount ?? 0) > 0 && thread.readStateVersion)) break;
    try {
      await a.markRead(account, peers[1], thread.readStateVersion);
      totals.operations += 1;
      break;
    } catch (error) {
      if (error.code !== "read_state_conflict" || attempt === 4) throw error;
    }
  }
  // A crash every third round restarts through the copying admission path.
  if (index % 3 === 2) {
    await crashHub();
    await startHub();
    await waitConnected();
    await beginActivity();
  }
}
async function linuxProcWriteBytes(pid) {
  if (process.platform !== "linux" || !pid) return null;
  try {
    const text = await readFile(`/proc/${pid}/io`, "utf8");
    const match = text.match(/^write_bytes:\s*(\d+)$/m);
    return match ? Number(match[1]) : null;
  } catch {
    return null;
  }
}
async function statOrNull(path) {
  try {
    return await stat(path);
  } catch (error) {
    if (error && error.code === "ENOENT") return null;
    throw error;
  }
}
async function openIdleEventStream() {
  const controller = new AbortController();
  const response = await fetch(`${hub.ready.endpoint}/v1/accounts/${account}/events/stream?newest=true`, {
    headers: { Authorization: `Bearer ${hubToken}`, Accept: "text/event-stream" },
    signal: controller.signal,
  });
  assert.equal(response.status, 200, "SSE /events/stream should connect while idle");
  const reader = response.body.getReader();
  // Read the initial `: connected` chunk so the server-side 500ms polling loop is active.
  const first = await reader.read();
  assert.ok(!first.done, "SSE /events/stream closed immediately");
  const drain = (async () => {
    try {
      while (!(await reader.read()).done) {}
    } catch {}
  })();
  return async () => {
    controller.abort();
    await drain;
  };
}
// Waits for the hub to stop working, then requires it to stay quiet.
async function idle() {
  const busy = (before, after) =>
    Object.keys(after)
      .filter((op) => !IDLE_REQUESTS.has(op) && after[op] !== (before[op] ?? 0))
      .map((op) => `${op} +${after[op] - (before[op] ?? 0)}`);
  const start = await requests();
  let previous = active(start);
  let stableSince = Date.now();
  let queued;
  try {
    await waitFor(
      "hub activity to settle",
      async () => {
        const current = active(await requests());
        if (current !== previous) {
          previous = current;
          stableSince = Date.now();
        }
        if (Date.now() - stableSince < 6000) return false;
        // No requests doesn't mean no work: a retry can be due later than this.
        // The pass that runs it goes on after its note is gone, so wait for
        // quiet again once the queue is empty.
        queued = await queuedWork();
        if (Object.keys(queued).length > 0) stableSince = Date.now();
        return Object.keys(queued).length === 0 && active(await requests()) === previous;
      },
      120000,
    );
  } catch (error) {
    const sent = busy(start, await requests()).join(", ") || "none";
    throw new Error(`hub still had work 120s after activity stopped: requests ${sent}; queued ${JSON.stringify(queued) ?? "not read"}`, { cause: error });
  }
  // Activity has stopped; what it did counts toward this checkpoint.
  ledger.end(await hubCounts());
  const controlShm = join(data, "hub", "accounts", account, "agent", "control.sqlite-shm");
  const closeStream = await openIdleEventStream();
  try {
    const before = await requests();
    const countsBefore = await hubCounts();
    const initialShm = await statOrNull(controlShm);
    assert.ok(initialShm && initialShm.size >= 32768, `expected live WAL control.sqlite-shm while idle, got ${initialShm?.size ?? "missing"}`);
    const writeBytesBefore = await linuxProcWriteBytes(hub.child.pid);
    const deadline = Date.now() + idleSeconds * 1000;
    let samples = 0;
    // The first -shm problem, reported after the counts, which name the code.
    let shmProblem;
    while (Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, Math.min(500, Math.max(50, deadline - Date.now()))));
      const currentShm = await statOrNull(controlShm);
      if (!(currentShm && currentShm.size >= 32768)) shmProblem ??= `control.sqlite-shm disappeared during idle SSE polling (sample ${samples})`;
      else if (process.platform !== "win32" && currentShm.ino !== initialShm.ino)
        shmProblem ??= `control.sqlite-shm inode changed during idle SSE polling (${initialShm.ino} -> ${currentShm.ino}, sample ${samples})`;
      samples += 1;
    }
    const countsAfter = await hubCounts();
    const writeBytesAfter = await linuxProcWriteBytes(hub.child.pid);
    const after = await requests();
    const idleHeartbeats = (after.heartbeat ?? 0) - (before.heartbeat ?? 0);
    const work = counted.since(countsAfter, countsBefore);
    checkIdleWork(countsBefore, countsAfter, busy(before, after));
    assert.equal(shmProblem, undefined, shmProblem);
    const idleWriteBytes = writeBytesBefore !== null && writeBytesAfter !== null ? Math.max(0, writeBytesAfter - writeBytesBefore) : null;
    // When no push heartbeat fired during the idle window (avoiding a 30s
    // heartbeat WAL write or 1000-page auto-checkpoint), physical writes must
    // stay well below uncached WAL -shm churn (~32 KiB per 500ms SSE poll).
    if (idleWriteBytes !== null && idleHeartbeats === 0) {
      const budget = Math.max(262144, idleSeconds * 8192);
      assert.ok(
        idleWriteBytes <= budget,
        `hub wrote ${idleWriteBytes} physical bytes while idle for ${idleSeconds}s with SSE stream open and 0 heartbeats (budget ${budget})`,
      );
    }
    return { idleWriteBytes, idleHeartbeats, idleSamples: samples, work };
  } finally {
    await closeStream();
  }
}
function traffic(families) {
  return Object.values(families)
    .filter((f) => f.growth === "perTraffic" || f.growth === "archive")
    .reduce((sum, f) => ({ rows: sum.rows + f.rows, bytes: sum.bytes + f.bytes }), { rows: 0, bytes: 0 });
}
// Prints the hub's work counts while idle and checks them against LIMITS.
// `sent` lists the requests other than polls and heartbeats sent meanwhile.
function checkIdleWork(before, after, sent) {
  const work = counted.since(after, before);
  const statements = counted.total(work.store.statements);
  const budget = counted.idleBudget(before, after, LIMITS.idle.perPass);
  const passes = budget.parts.map((part) => `${part.passes} ${part.loop} × ${LIMITS.idle.perPass[part.loop]}`).join(" + ");
  const locks = counted.total(work.accountLocks);
  const lockBudget = counted.idleBudget(before, after, LIMITS.idle.locksPerPass).total;
  console.error(
    `idle work: ${statements} statements, budget ${budget.total} (${passes}), margin ${budget.total - statements}, ${counted.total(counted.writes(work))} write transactions, ${counted.total(work.store.opens)} opens, ${locks} account lock acquisitions (budget ${lockBudget}); running ${counted.describe(after.loops.running)}`,
  );
  console.error(`  idle statements: ${counted.describe(counted.named(work.store.statements, nativeRoot), 6)}`);
  console.error(`  idle account locks: ${counted.describe(counted.named(work.accountLocks, nativeRoot), 6)}`);
  const findings = counted.idleFindings(before, after, LIMITS.idle, nativeRoot);
  // The requests sent name the job that ran, which the store calls may not.
  if (sent.length > 0) findings.push(`sent requests: ${sent.join(", ")}`);
  assert.deepEqual(findings, [], `hub work while idle for ${idleSeconds}s`);
}
// Checks connections the hub opened for itself and write transactions per
// operation since the last checkpoint against the first checkpoint's.
function checkCost(index, activity) {
  const operations = totals.operations - (index > 0 ? checkpoints[index - 1].operations : 0);
  const cost = counted.perOperation(activity, operations);
  activity.perOperation = cost;
  const own = counted.ownOpens(activity);
  console.error(
    `  activity: ${operations} operations, ${counted.total(own)} opens of its own (${cost.opens.toFixed(2)} per operation) and ${counted.total(activity.store.snapshotOpens)} for read snapshots, ${counted.total(counted.writes(activity))} write transactions (${cost.writes.toFixed(2)} per operation), ${counted.total(activity.store.statements)} statements`,
  );
  if (index >= 1) {
    // Rounds after the first checkpoint vary their mix of operations, so the
    // write cost may wander; it must not grow over time. The hub's own opens
    // don't follow the mix.
    const first = checkpoints[0].activity.perOperation;
    const grew = [];
    if (cost.opens > first.opens * 2)
      grew.push(`own opens per operation ${first.opens.toFixed(2)} -> ${cost.opens.toFixed(2)}: ${counted.describe(counted.named(own, nativeRoot))}`);
    if (cost.writes > first.writes * 2 + 2)
      grew.push(
        `write transactions per operation ${first.writes.toFixed(2)} -> ${cost.writes.toFixed(2)}: ${counted.describe(counted.named(counted.writes(activity), nativeRoot))}`,
      );
    assert.deepEqual(grew, [], "store work per operation grew after the first checkpoint");
  }
}
// Checks what saving sync positions to the official profile cost, and that no
// worker pass failed while push was connected.
function checkPositionSaves(phase, report) {
  console.error(`  sync position saves, ${phase}: ${positions.sizes(report)}`);
  const findings = positions.findings(report, LIMITS.positions, nativeRoot);
  if (!positions.saved(report)) findings.push("positionSaves.saves: no message sync position was saved");
  assert.deepEqual(findings, [], `sync position saves or worker passes, ${phase}`);
}
// Store admission and WAL-lock invariants (#1209), kept separate from
// LIMITS.idle and retention bounds. Every failure names the counter and caller.
const TRACK_RAW_FD_OPENS = process.platform !== "win32";
async function probeHubWalLocks() {
  const hubDir = join(data, "hub");
  const controlDb = join(hubDir, "accounts", account, "agent", "control.sqlite");
  const registryDb = join(hubDir, "registry.sqlite");
  const targets = [controlDb, registryDb];

  const before = await hubCounts();
  for (const database of targets) {
    const { stdout } = await execute(binary, ["wal-probe", "--database", database, "--pid", String(hub.child.pid)], {
      timeout: 30000,
    });
    const probe = JSON.parse(stdout);
    assert.ok(probe.shmBytes >= 32768, `wal-probe on ${database} reported unexpected shmBytes=${probe.shmBytes}`);
  }
  // Confirm the hub keeps serving reads on its cached connection after the
  // second process joined WAL mode and closed.
  await a.account(account);
  await a.thread(account, peers[0]);
  const after = await hubCounts();
  const delta = counted.since(after, before);
  const findings = counted.admissionFindings(
    delta,
    {
      maxRawFdClosesWhileOpen: 0,
      maxValidationCopies: 0,
      maxControlEvictions: 0,
      maxControlOwnOpens: 0,
      ...(TRACK_RAW_FD_OPENS ? { maxRawFdOpens: 0 } : {}),
    },
    nativeRoot,
  );
  assert.deepEqual(findings, [], "second-process WAL probe disrupted hub admission invariants");
}
function checkAdmissionWindow(phase, report, { maxRawFdOpens = 0 } = {}) {
  const findings = counted.admissionFindings(
    report,
    {
      maxRawFdClosesWhileOpen: 0,
      maxValidationCopies: 0,
      maxControlEvictions: 0,
      maxControlOwnOpens: 0,
      ...(TRACK_RAW_FD_OPENS ? { maxRawFdOpens } : {}),
    },
    nativeRoot,
  );
  assert.deepEqual(findings, [], `store admission invariant violated during ${phase}`);
}
function checkRunAdmissionInvariants(run) {
  const admission = run.store.admission;
  console.error(
    `admission over the run (${totals.starts} hub starts, ${totals.crashes} crashes): rawFdOpens ${counted.total(admission.rawFdOpens)}, rawFdClosesWhileOpen ${counted.total(admission.rawFdClosesWhileOpen)}, validationCopies ${counted.total(admission.validationCopies)}, controlEvictions ${counted.total(admission.controlEvictions)}, controlOwnOpens ${counted.total(counted.ownControlOpens(run))}`,
  );
  const findings = counted.admissionFindings(
    run,
    {
      maxRawFdClosesWhileOpen: 0,
      // Initial schema migration (registry + control = 2) plus at most one
      // copy-validation per database after each SIGKILL crash; clean restarts
      // open in place with zero validation copies.
      maxValidationCopies: 2 + totals.crashes * 2,
      maxControlEvictions: 0,
      // Initial register() open (1) + one open per hub start + one validation
      // probe open on initial migration (1) and each crash restart.
      maxControlOwnOpens: totals.starts + 2 + totals.crashes,
      // On Unix, raw descriptor opens happen only at start-up (probe + family
      // members for registry and control, plus first-WAL -wal/-shm pin), never
      // per call. On Windows, handles are reopened per remember() to avoid
      // DELETE_PENDING, so skip the raw-open cap there.
      ...(TRACK_RAW_FD_OPENS ? { maxRawFdOpens: totals.starts * 6 + totals.crashes * 4 } : {}),
    },
    nativeRoot,
  );
  assert.deepEqual(findings, [], "store admission invariants violated over the run");
}
async function checkpoint(afterRound) {
  const idleMetrics = await idle();
  const activity = ledger.takeActivity();
  // A clean restart settles WAL before stopping; its first read_snapshot in
  // the next round creates and pins -wal and -shm once (at most 2 raw opens).
  checkAdmissionWindow(`checkpoint ${checkpoints.length} activity`, activity, { maxRawFdOpens: 2 });
  checkAdmissionWindow(`checkpoint ${checkpoints.length} idle`, idleMetrics.work, { maxRawFdOpens: 0 });
  await probeHubWalLocks();
  await stopHub({ checkShutdown: true });
  totals.restarts += 1;
  const hubDir = join(data, "hub");
  const agentDir = join(hubDir, "accounts", account, "agent");
  for (const companion of [
    join(hubDir, "registry.sqlite-wal"),
    join(hubDir, "registry.sqlite-shm"),
    join(agentDir, "control.sqlite-wal"),
    join(agentDir, "control.sqlite-shm"),
  ]) {
    assert.equal(await statOrNull(companion), null, `graceful shutdown left unsettled WAL companion behind: ${companion}`);
  }
  const report = await audit();
  const store = report.accounts[account];
  assert.ok(store, "audit found the account");
  assert.equal(store.walBytes, 0, `expected settled control.sqlite WAL (0 bytes) after graceful shutdown, got ${store.walBytes}`);
  assert.equal(store.pendingSync, 0, "staged sync replies left unapplied after activity stopped");
  const point = { afterRound, operations: totals.operations, requests: await requests(), idle: idleMetrics, activity, store, leftovers: report.leftovers };
  checkpoints.push(point);
  const index = checkpoints.length - 1;
  console.error(
    `checkpoint ${index} after round ${afterRound}: ${store.rows} notes, ${store.bytes} bytes, longest key ${store.maxKey}, file ${store.fileBytes} bytes (WAL ${store.walBytes}, journal ${store.journalBytes}), ${totals.operations} operations`,
  );
  checkCost(index, activity);
  checkPositionSaves(`checkpoint ${index}`, activity);
  await checkMoments();
  assert.equal(store.unknownRows, 0, `notes of no registered kind:\n  ${formatUnknownFamilies(store).join("\n  ")}`);
  assert.equal(store.oversizedRows, 0, "notes with oversized keys");
  assert.equal(store.malformedRows, 0, `notes whose key doesn't match its kind: ${JSON.stringify(store.malformedSamples)}`);
  const pending = Object.entries(store.families)
    .filter(([, f]) => f.growth === "perJob" && f.rows > 0)
    .map(([kind, f]) => `${kind}: ${f.rows}`);
  assert.deepEqual(pending, [], "work left queued after activity stopped");
  assert.deepEqual(report.leftovers.admission, [], "admission copies left behind");
  assert.ok(report.leftovers.recovery.length <= totals.crashes, `recovery copies ${report.leftovers.recovery.length} exceed crashes ${totals.crashes}`);
  // A singleton is one note, or a few for kinds with a variable tail; flags
  // come and go.
  const crowded = Object.entries(store.families)
    .filter(([, f]) => f.growth === "singleton" && f.rows > 4)
    .map(([kind, f]) => `${kind}: ${f.rows}`);
  assert.deepEqual(crowded, [], "singleton notes multiplied");
  if (index >= 1) {
    // Every kind of operation ran before the first checkpoint, so notes kept per
    // contact, group or thread have their final count from then on.
    const baseline = checkpoints[0].store.families;
    const grew = Object.entries(store.families)
      .filter(([, f]) => f.growth === "perEntity")
      .filter(([kind, f]) => f.rows > (baseline[kind]?.rows ?? 0))
      .map(([kind, f]) => `${kind}: ${baseline[kind]?.rows ?? 0} -> ${f.rows}`);
    assert.deepEqual(grew, [], "notes kept per entity grew after the first checkpoint");
  }
  if (index >= 2) {
    // Traffic notes grow at a steady rate per operation, not faster over time.
    const rate = (from, to) => {
      const ops = Math.max(1, checkpoints[to].operations - checkpoints[from].operations);
      const t0 = traffic(checkpoints[from].store.families);
      const t1 = traffic(checkpoints[to].store.families);
      return { rows: (t1.rows - t0.rows) / ops, bytes: (t1.bytes - t0.bytes) / ops };
    };
    const first = rate(0, 1);
    const latest = rate(index - 1, index);
    assert.ok(latest.rows <= first.rows * 2 + 2, `traffic notes per operation rose from ${first.rows.toFixed(2)} to ${latest.rows.toFixed(2)}`);
    assert.ok(latest.bytes <= first.bytes * 2 + 4096, `traffic bytes per operation rose from ${first.bytes.toFixed(0)} to ${latest.bytes.toFixed(0)}`);
  }
  await startHub();
  await waitConnected();
  await beginActivity();
}

const largeRuntimeRows = setting("SOAK_LARGE_RUNTIME_ROWS", 200_000);
const largeMediaRows = setting("SOAK_LARGE_MEDIA_ROWS", 20_000);
let largeStoreReport = null;

// Also fills the official profile's message sync position store, as saves that
// only append leave it after months of use.
async function seedLargeStore(username) {
  const { stdout } = await execute(
    binary,
    [
      "seed-large",
      "--data-dir",
      data,
      "--account",
      account,
      "--own-username",
      username,
      "--runtime-rows",
      String(largeRuntimeRows),
      "--media-rows",
      String(largeMediaRows),
    ],
    { timeout: 60000, maxBuffer: 16 << 20 },
  );
  return JSON.parse(stdout);
}

// Makes the first save to the seeded position store. It starts from the large
// file, so its cost isn't measured; the ones after it must be back to normal.
async function saveFromLargeStore() {
  const before = await hubCounts();
  await control({ op: "inbound", account, peer: peers[0], body: `Soak ${seed} large store` });
  let work = counted.since(before, before);
  try {
    await waitFor("a save to the large position store", async () => {
      work = counted.since(await hubCounts(), before);
      return positions.saved(work);
    });
  } catch (error) {
    throw new Error(`no sync position was saved to a large store:\n  ${positions.findings(work, {}, nativeRoot).join("\n  ")}`, { cause: error });
  }
  console.error(`  sync position saves, first to a large store: ${positions.sizes(work)}`);
}

async function checkExecutedQueryPlans(executedSql) {
  assert.ok(executedSql.length > 0, "expected #960 trace hook to record executed SQL queries");
  const planFile = join(data, "observed-queries.json");
  await writeFile(planFile, JSON.stringify(executedSql));
  try {
    const { stdout } = await execute(binary, ["check-plans", "--file", planFile], {
      timeout: 60000,
      maxBuffer: 16 << 20,
    });
    return JSON.parse(stdout);
  } catch (error) {
    const detail = error.stderr || error.stdout || error.message;
    throw new Error(`query plan guard failed (${executedSql.length} distinct queries checked):\n${detail}`, { cause: error });
  } finally {
    await rm(planFile, { force: true }).catch(() => {});
  }
}

// Wait until startup `spawn_media_storage_maintenance` finishes its initial
// sweep/compaction/retention pass on the seeded large store so its one-time
// startup scans don't race the steady-state workload measurement window.
async function waitStartupMaintenanceSettled() {
  const maintenanceFns = new Set([
    "sweep_media_files",
    "embedded_media_payloads",
    "retention_step",
    "recreatable_plan_candidates_after",
    "voice_plans_after",
    "reusable_sticker_acquisitions_after",
    "old_blocked_batches_after",
  ]);
  const maintenanceCount = (report) => {
    let sum = 0;
    for (const entry of report.store.statements ?? []) {
      const fnName = counted.functionOf(entry.label, nativeRoot);
      if (fnName && maintenanceFns.has(fnName)) sum += entry.count;
    }
    return sum;
  };
  let prev = -1;
  let stable = 0;
  let sawRetention = false;
  for (let i = 0; i < 60; i++) {
    const snap = await hubCounts();
    const cur = maintenanceCount(snap);
    if (!sawRetention && (snap.store.statements ?? []).some((e) => counted.functionOf(e.label, nativeRoot) === "retention_step")) {
      sawRetention = true;
    }
    if (sawRetention && cur === prev) {
      stable++;
      if (stable >= 2) return;
    } else {
      stable = 0;
      prev = cur;
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

// Seeds a stopped store to #1209 scale, runs one normal workload round plus
// a short idle window so 1-second background loops execute against the large
// tables, and asserts count bounds on SQLite FULLSCAN_STEP and AUTOINDEX plus
// EXPLAIN QUERY PLAN checks on every SQL statement seen during the entire soak.
async function checkLargeStoreQueries() {
  const seeded = await seedLargeStore(ownUsername);
  await startHub();
  await waitConnected();
  await waitStartupMaintenanceSettled();
  await saveFromLargeStore();
  const before = await hubCounts();
  const largeRoundIndex = rounds % 3 === 2 ? rounds + 1 : rounds;
  await round(largeRoundIndex);
  await new Promise((resolve) => setTimeout(resolve, 4000));
  const after = await hubCounts();
  await stopHub();
  const delta = counted.since(after, before);
  checkPositionSaves("large store", delta);
  const fullscan = counted.named(delta.store.queries.fullscanSteps, nativeRoot);
  const autoindex = counted.named(delta.store.queries.autoindexRows, nativeRoot);
  console.error(
    `large-store soak (${seeded.runtimeRows} runtime, ${seeded.mediaRows} media): fullscanSteps=${counted.describe(fullscan, 10)}; autoindexRows=${counted.describe(autoindex, 10)}`,
  );
  const scanFindings = queryScanFindings(delta, nativeRoot);
  const allSql = ledger.run.store.queries.executedSql;
  let planError = null;
  let planResult = null;
  try {
    planResult = await checkExecutedQueryPlans(allSql);
    console.error(`query-plan guard: checked ${planResult.checked} distinct SQL queries across registry.sqlite and control.sqlite (0 findings)`);
  } catch (error) {
    planError = error;
    console.error(error.message);
  }
  assert.deepEqual(scanFindings, [], `large-store SQLite scan/autoindex bounds exceeded:\n  ${scanFindings.join("\n  ")}`);
  if (planError) throw planError;
  largeStoreReport = {
    seeded,
    fullscanSteps: delta.store.queries.fullscanSteps,
    autoindexRows: delta.store.queries.autoindexRows,
    checkedQueries: planResult.checked,
  };
}

// Runs count-based simulated-time retention passes on the stopped hub store
// and checks that every runtime family and sidecar table drains to its
// workload-derived bound.
async function checkRetention() {
  const report = await retain();
  const passes = report.accounts?.[account] ?? [];
  assert.ok(passes.length === RETENTION_ADVANCE_DAYS.length, `expected ${RETENTION_ADVANCE_DAYS.length} retention passes, got ${passes.length}`);
  for (const pass of passes) {
    const tables = Object.fromEntries((pass.audit.storage?.tables ?? []).map((t) => [t.name, t.rows]));
    console.error(
      `retention +${pass.days}d: finished=${pass.finished} steps=${pass.steps} compacted=${pass.compacted} runtime=${pass.audit.rows} (unknown=${pass.audit.unknownRows}) media_assets=${tables.media_assets ?? 0} media_jobs=${tables.media_jobs ?? 0} apply_intents=${tables.apply_intents ?? 0} operations=${tables.operations ?? 0} retired_keys=${pass.audit.storage?.retiredKeys ?? 0}`,
    );
  }
  retentionReport = passes;
  const findings = retentionFindings(passes, totals);
  assert.deepEqual(findings, [], `sidecar retention bounds exceeded:\n  ${findings.join("\n  ")}`);
}

try {
  remote = await start("upstream");
  controlToken = (await readFile(remote.ready.controlTokenFile, "utf8")).trim();
  await startHub();
  await login();
  ownUsername = (await a.account(account)).ownUsername;
  const created = await finishOperation("create soak group", await a.createGroup(account, { members: peers, name: "Soak group" }, `soak-group-${seed}`));
  room = created.result.groupId;
  moments = new MomentsActivity({ client: () => a, control, requests, waitFor, finishOperation, account, peers, seed });
  await moments.setup();
  await beginActivity();
  console.error(`soak: ${rounds} rounds, checkpoint every ${checkpointEvery}, idle ${idleSeconds}s, seed ${seed}`);
  for (let index = 0; index < rounds; index++) {
    await round(index);
    if ((index + 1) % checkpointEvery === 0 || index === rounds - 1) await checkpoint(index);
  }
  // The last start's storage maintenance may still be running, so this stop
  // only adds its counts to the run's; the checkpoints checked shutdown.
  await stopHub();
  const empty = counted.named(ledger.run.store.emptyWrites, nativeRoot);
  console.error(
    `empty write transactions over the run (${totals.starts} hub starts, ${totals.pins} pins, ${totals.media} media): ${counted.describe(empty, 20)}`,
  );
  const units = { starts: totals.starts, pins: totals.pins, media: totals.media };
  const emptyFindings = counted.emptyWriteFindings(ledger.run, LIMITS.knownEmptyWrites, units, nativeRoot);
  assert.deepEqual(emptyFindings, [], "empty write transactions beyond LIMITS.knownEmptyWrites");
  checkRunAdmissionInvariants(ledger.run);
  const counts = await requests();
  // Each change fetches the roster once, plus once per injected failure, and a
  // restart can interrupt a refresh after its roster lookup.
  assert.ok(
    (counts.room ?? 0) <= totals.groupChanges + totals.races + totals.restarts + totals.crashes + 2,
    `roster lookups ${counts.room} for ${totals.groupChanges} group changes`,
  );
  await checkRetention();
  await checkLargeStoreQueries();
  console.log(JSON.stringify({ ok: true, rounds, seed, totals, checkpoints: checkpoints.length }));
} finally {
  if (process.env.SOAK_REPORT)
    await writeFile(
      process.env.SOAK_REPORT,
      JSON.stringify({ rounds, seed, totals, checkpoints, retention: retentionReport, largeStore: largeStoreReport, runCounts: ledger.run }, null, 2),
    );
  if (remote && controlToken) {
    await fetch(`http://${remote.ready.upstream}/shutdown`, {
      method: "POST",
      headers: { Authorization: `Bearer ${controlToken}` },
      signal: AbortSignal.timeout(1000),
    }).catch(() => {});
  }
  for (const child of processes) child.kill();
  await Promise.all(
    [...processes].map(
      (child) =>
        new Promise((resolve) => {
          if (child.exitCode !== null || child.signalCode !== null) return resolve();
          child.once("exit", resolve);
          setTimeout(() => {
            child.kill("SIGKILL");
            resolve();
          }, 3000).unref();
        }),
    ),
  );
  if (temporary) await rm(temporary, { recursive: true, force: true });
}
