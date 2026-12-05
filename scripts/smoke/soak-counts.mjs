// Reads the hub's work counts for the soak test (#960). `wx-dev hub` serves
// them as JSON at /wx-dev/counts: the store's connections opened and closed,
// transactions, statements, rows changed, empty write transactions,
// rollbacks and abandoned transactions, each by label (the database and the
// store call), and account lock acquisitions by caller. They count from the
// hub's start and live in memory, so a restart sets them back to zero.
import { readFileSync } from "node:fs";
import { isAbsolute, join } from "node:path";

/** Where `wx-dev hub` serves the counts. */
export const COUNTS_PATH = "/wx-dev/counts";

const STORE_COUNTERS = ["opens", "closes", "statements", "transactions", "rowsChanged", "emptyWrites", "rollbacks", "abandoned"];

/** A report with nothing counted. */
export function empty() {
  return {
    store: Object.fromEntries(STORE_COUNTERS.map((name) => [name, []])),
    accountLocks: [],
  };
}

// Transactions of different kinds can share a label.
function key(entry) {
  return entry.kind === undefined ? entry.label : `${entry.kind}\u0000${entry.label}`;
}

function combine(left, right, sign) {
  const counts = new Map(left.map((entry) => [key(entry), { ...entry }]));
  for (const entry of right) {
    const current = counts.get(key(entry));
    if (current) current.count += sign * entry.count;
    else counts.set(key(entry), { ...entry, count: sign * entry.count });
  }
  return [...counts.values()].filter((entry) => entry.count !== 0);
}

function combineReports(left, right, sign) {
  return {
    store: Object.fromEntries(STORE_COUNTERS.map((name) => [name, combine(left.store[name] ?? [], right.store[name] ?? [], sign)])),
    accountLocks: combine(left.accountLocks ?? [], right.accountLocks ?? [], sign),
  };
}

/**
 * The counts added between two reports from the same hub process. A count
 * that went down means the reports come from different processes.
 */
export function since(after, before) {
  const delta = combineReports(after, before, -1);
  const fell = [...STORE_COUNTERS.flatMap((name) => delta.store[name]), ...delta.accountLocks].filter((entry) => entry.count < 0);
  if (fell.length > 0) throw new Error(`hub counts went down, so the hub restarted in between: ${describe(fell)}`);
  return delta;
}

/** The sum of two reports, such as the work of two hub processes. */
export function add(left, right) {
  return combineReports(left, right, 1);
}

/** The sum of the counts in `entries`. */
export function total(entries) {
  return entries.reduce((sum, entry) => sum + entry.count, 0);
}

/** The transactions that took the write lock. */
export function writes(report) {
  return report.store.transactions.filter((entry) => entry.writes);
}

/** `label ×count` for the largest counts first, for a failure message. */
export function describe(entries, limit = 10) {
  if (entries.length === 0) return "none";
  const sorted = [...entries].sort((a, b) => b.count - a.count || key(a).localeCompare(key(b)));
  const shown = sorted.slice(0, limit).map((entry) => `${entry.kind ? `${entry.kind} on ` : ""}${entry.label} ×${entry.count}`);
  if (sorted.length > limit) shown.push(`and ${sorted.length - limit} more labels`);
  return shown.join(", ");
}

/** Reads a running hub's counts, failing when the hub does not report them. */
export async function readCounts(endpoint, token) {
  let response;
  try {
    response = await fetch(`${endpoint}${COUNTS_PATH}`, {
      headers: { Authorization: `Bearer ${token}` },
      signal: AbortSignal.timeout(5000),
    });
  } catch (error) {
    throw new Error(`counter report unavailable: ${error.message}`, { cause: error });
  }
  if (response.status !== 200) throw new Error(`counter report unavailable: ${COUNTS_PATH} answered ${response.status}: ${await response.text()}`);
  const report = await response.json();
  if (!report?.store || !Array.isArray(report.accountLocks) || STORE_COUNTERS.some((name) => !Array.isArray(report.store[name])))
    throw new Error(`counter report unavailable: unexpected shape ${JSON.stringify(report).slice(0, 200)}`);
  return report;
}

const LABEL = /^(?:(?:registry|control)\.sqlite from )?(.+?):(\d+):\d+$/;
const sources = new Map();

/**
 * The function a label's source line is in, such as `clear_runtime` for a
 * line inside `Store::clear_runtime`, found by reading the checkout's source.
 * Labels name a line, which moves with every edit above it; the function
 * keeps known findings stable. Null when the file or function isn't found.
 */
export function functionOf(label, nativeRoot) {
  const match = LABEL.exec(label);
  if (!match) return null;
  const [, path, line] = match;
  const file = isAbsolute(path) ? path : join(nativeRoot, path);
  if (!sources.has(file)) {
    try {
      sources.set(file, readFileSync(file, "utf8").split("\n"));
    } catch {
      sources.set(file, null);
    }
  }
  const lines = sources.get(file);
  for (let index = Math.min(Number(line), lines?.length ?? 0) - 1; index >= 0; index--) {
    const found = /\bfn\s+([A-Za-z_][A-Za-z0-9_]*)/.exec(lines[index]);
    if (found) return found[1];
  }
  return null;
}

/** `entries` with each label prefixed by the function it is in. */
export function named(entries, nativeRoot) {
  return entries.map((entry) => {
    const name = functionOf(entry.label, nativeRoot);
    return name ? { ...entry, label: `${name} (${entry.label})` } : entry;
  });
}

/**
 * What the hub did while idle that it should not have. `work` is the counts
 * of the idle window, `polls` and `heartbeats` the push polls and heartbeats
 * the simulator answered meanwhile, and `limits` the pinned numbers:
 * - no connection opened;
 * - no write transaction, apart from at most `heartbeatWrites` per heartbeat;
 * - no empty write transaction;
 * - at most `statementsPerPoll` statements per push poll, plus
 *   `heartbeatStatements` per heartbeat. The push loop reads the store on
 *   every poll and does most of the idle reads; the event stream, received
 *   media and worker loops add theirs on their own timers.
 */
export function idleFindings(work, { polls, heartbeats }, limits, nativeRoot) {
  const findings = [];
  const label = (entries) => describe(named(entries, nativeRoot));
  const opened = total(work.store.opens);
  if (opened > 0) findings.push(`opened ${opened} connections: ${label(work.store.opens)}`);
  const written = writes(work);
  const allowed = heartbeats * limits.heartbeatWrites;
  if (total(written) > allowed) findings.push(`ran ${total(written)} write transactions, more than ${allowed} for ${heartbeats} heartbeats: ${label(written)}`);
  if (total(work.store.emptyWrites) > 0) findings.push(`ran ${total(work.store.emptyWrites)} empty write transactions: ${label(work.store.emptyWrites)}`);
  const statements = total(work.store.statements);
  const budget = polls * limits.statementsPerPoll + heartbeats * limits.heartbeatStatements;
  if (statements > budget)
    findings.push(`ran ${statements} statements, more than ${budget} for ${polls} push polls and ${heartbeats} heartbeats: ${label(work.store.statements)}`);
  return findings;
}

/**
 * Empty write transactions over the whole run from functions not listed in
 * `known`: each one took SQLite's write lock without changing anything.
 */
export function unknownEmptyWrites(run, known, nativeRoot) {
  return run.store.emptyWrites.filter((entry) => !known.includes(functionOf(entry.label, nativeRoot)));
}

/** Connections opened and write transactions per operation. */
export function perOperation(activity, operations) {
  const ops = Math.max(1, operations);
  return { opens: total(activity.store.opens) / ops, writes: total(writes(activity)) / ops };
}
