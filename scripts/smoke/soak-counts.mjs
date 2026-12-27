// Reads the hub's work counts for the soak test (#960). `wx-dev hub` serves
// them as JSON at /wx-dev/counts: the store's connections opened (and those
// opened for read snapshots) and closed, transactions, statements, rows
// changed, empty write transactions, rollbacks and abandoned transactions,
// each by label (the database and the store call); account lock acquisitions
// by caller; and its background loops' passes begun, passes under way and
// loops running, read both before (`loopsBefore`) and after (`loops`) the
// store counts; and its sync and diagnostic work (`sync`: push notices, sync
// batches, profile checkpoints, contact/WeCom syncs, auto-downloads, observed
// controls and failed worker passes), of which the soak checks the failures;
// and its saves of sync positions to the official profile (`positionSaves`):
// how many, and the bytes written, the store file's size and the journal's size
// summed over them, each by store and the code that saved; and what its
// statements read in the profile's databases (`profile`), by SQL. They count from the
// hub's start and live in memory, so a restart sets them back to zero.
import { readFileSync } from "node:fs";
import { isAbsolute, join } from "node:path";

/** Where `wx-dev hub` serves the counts. */
export const COUNTS_PATH = "/wx-dev/counts";

const STORE_COUNTERS = ["opens", "snapshotOpens", "closes", "statements", "transactions", "rowsChanged", "emptyWrites", "rollbacks", "abandoned"];
const QUERY_COUNTERS = ["fullscanSteps", "autoindexRows"];
const ADMISSION_COUNTERS = ["rawFdOpens", "rawFdClosesWhileOpen", "validationCopies", "controlEvictions"];
/** What `positionSaves` counts: the saves, and sums of bytes over them. */
export const POSITION_COUNTERS = ["saves", "writtenBytes", "fileBytes", "journalBytes"];
/** What `profile` counts of each statement on an official-format database. */
export const PROFILE_COUNTERS = ["opens", "runs", "rows", "fullscanSteps", "vmSteps"];
const LOOP_GAUGES = ["busy", "running"];

function emptyQueries() {
  return { fullscanSteps: [], autoindexRows: [], executedSql: [] };
}

function emptyAdmission() {
  return Object.fromEntries(ADMISSION_COUNTERS.map((name) => [name, []]));
}

/** A report with nothing counted. */
export function empty() {
  return {
    store: {
      ...Object.fromEntries(STORE_COUNTERS.map((name) => [name, []])),
      queries: emptyQueries(),
      admission: emptyAdmission(),
    },
    accountLocks: [],
    sync: [],
    positionSaves: Object.fromEntries(POSITION_COUNTERS.map((name) => [name, []])),
    profile: Object.fromEntries(PROFILE_COUNTERS.map((name) => [name, []])),
    loopsBefore: { started: [], busy: [], running: [] },
    loops: { started: [], busy: [], running: [] },
  };
}

// Transactions of different kinds can share a label.
function key(entry) {
  return entry.kind === undefined ? entry.label : `${entry.kind}\u0000${entry.label}`;
}

function sqlKey(entry) {
  return `${entry.database}\u0000${entry.label}\u0000${entry.sql}`;
}

function combineSql(left, right, sign) {
  const byKey = new Map((left ?? []).map((entry) => [sqlKey(entry), entry]));
  for (const entry of right ?? []) {
    const k = sqlKey(entry);
    if (sign > 0) byKey.set(k, entry);
    else byKey.delete(k);
  }
  return [...byKey.values()];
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

// Combines the counts that only go up. Loops under way and running are a
// reading at one moment, so a combined report has none.
function combineReports(left, right, sign) {
  const leftQueries = left.store.queries ?? emptyQueries();
  const rightQueries = right.store.queries ?? emptyQueries();
  const leftAdmission = left.store.admission ?? emptyAdmission();
  const rightAdmission = right.store.admission ?? emptyAdmission();
  return {
    store: {
      ...Object.fromEntries(STORE_COUNTERS.map((name) => [name, combine(left.store[name], right.store[name], sign)])),
      queries: {
        ...Object.fromEntries(QUERY_COUNTERS.map((name) => [name, combine(leftQueries[name] ?? [], rightQueries[name] ?? [], sign)])),
        executedSql: combineSql(leftQueries.executedSql, rightQueries.executedSql, sign),
      },
      admission: Object.fromEntries(ADMISSION_COUNTERS.map((name) => [name, combine(leftAdmission[name] ?? [], rightAdmission[name] ?? [], sign)])),
    },
    accountLocks: combine(left.accountLocks, right.accountLocks, sign),
    sync: combine(left.sync, right.sync, sign),
    positionSaves: Object.fromEntries(POSITION_COUNTERS.map((name) => [name, combine(left.positionSaves[name], right.positionSaves[name], sign)])),
    profile: Object.fromEntries(PROFILE_COUNTERS.map((name) => [name, combine(left.profile[name], right.profile[name], sign)])),
    loopsBefore: { started: [], busy: [], running: [] },
    loops: { started: combine(left.loops.started, right.loops.started, sign), busy: [], running: [] },
  };
}

/**
 * The counts added between two reports from the same hub process. A count
 * that went down means the reports come from different processes.
 */
export function since(after, before) {
  const delta = combineReports(after, before, -1);
  const fell = [
    ...STORE_COUNTERS.flatMap((name) => delta.store[name]),
    ...QUERY_COUNTERS.flatMap((name) => delta.store.queries[name]),
    ...ADMISSION_COUNTERS.flatMap((name) => delta.store.admission[name]),
    ...delta.accountLocks,
    ...delta.sync,
    ...POSITION_COUNTERS.flatMap((name) => delta.positionSaves[name]),
    ...PROFILE_COUNTERS.flatMap((name) => delta.profile[name]),
    ...delta.loops.started,
  ].filter((entry) => entry.count < 0);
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

/** The count under `label`, or 0. */
export function countOf(entries, label) {
  return entries.find((entry) => entry.label === label)?.count ?? 0;
}

/** The transactions that took the write lock. */
export function writes(report) {
  return report.store.transactions.filter((entry) => entry.writes);
}

/** Connections the hub opened for itself: all opens but read snapshots'. */
export function ownOpens(report) {
  return combine(report.store.opens, report.store.snapshotOpens, -1).filter((entry) => entry.count > 0);
}

/** Connections the hub opened for itself on `control.sqlite`. */
export function ownControlOpens(report) {
  return ownOpens(report).filter((entry) => entry.label.startsWith("control.sqlite"));
}

/** `label ×count` for the largest counts first, for a failure message. */
export function describe(entries, limit = 10) {
  if (entries.length === 0) return "none";
  const sorted = [...entries].sort((a, b) => b.count - a.count || key(a).localeCompare(key(b)));
  const shown = sorted.slice(0, limit).map((entry) => `${entry.kind ? `${entry.kind} on ` : ""}${entry.label} ×${entry.count}`);
  if (sorted.length > limit) shown.push(`and ${sorted.length - limit} more labels`);
  return shown.join(", ");
}

/**
 * Checks that `report` has every list and that each entry has a label and a
 * whole count, and transactions a kind and whether they wrote. A renamed
 * field must fail here, not turn every sum into NaN that compares as passing.
 */
export function validate(report) {
  const problem = (where, value) => new Error(`counter report unavailable: ${where} is ${JSON.stringify(value)?.slice(0, 200)}`);
  const entries = (where, list, transaction = false) => {
    if (!Array.isArray(list)) throw problem(where, list);
    for (const entry of list) {
      const valid =
        typeof entry?.label === "string" &&
        entry.label !== "" &&
        Number.isSafeInteger(entry.count) &&
        entry.count >= 0 &&
        (!transaction || (typeof entry.kind === "string" && entry.kind !== "" && typeof entry.writes === "boolean"));
      if (!valid) throw problem(`an entry of ${where}`, entry);
    }
  };
  if (!report?.store) throw problem("store", report?.store);
  for (const name of STORE_COUNTERS) entries(`store.${name}`, report.store[name], name === "transactions");
  if (report.store.queries !== undefined) {
    for (const name of QUERY_COUNTERS) entries(`store.queries.${name}`, report.store.queries[name]);
    if (!Array.isArray(report.store.queries.executedSql)) throw problem("store.queries.executedSql", report.store.queries.executedSql);
    for (const item of report.store.queries.executedSql) {
      if (typeof item?.database !== "string" || typeof item?.label !== "string" || typeof item?.sql !== "string") {
        throw problem("an entry of store.queries.executedSql", item);
      }
    }
  }
  if (!report.store.admission) throw problem("store.admission", report.store.admission);
  for (const name of ADMISSION_COUNTERS) entries(`store.admission.${name}`, report.store.admission[name]);
  entries("accountLocks", report.accountLocks);
  entries("sync", report.sync);
  if (!report.positionSaves) throw problem("positionSaves", report.positionSaves);
  for (const name of POSITION_COUNTERS) entries(`positionSaves.${name}`, report.positionSaves[name]);
  if (!report.profile) throw problem("profile", report.profile);
  for (const name of PROFILE_COUNTERS) entries(`profile.${name}`, report.profile[name]);
  for (const loops of ["loopsBefore", "loops"]) for (const name of ["started", ...LOOP_GAUGES]) entries(`${loops}.${name}`, report[loops]?.[name]);
  return report;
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
  return validate(await response.json());
}

/**
 * Keeps the counts of a run across hub processes: `run` sums every process,
 * and `activity` the stretches between `begin` and `end` since it was last
 * taken. `retire` closes a process with its final counts.
 */
export class Ledger {
  run = empty();
  activity = empty();
  #start;

  /** Starts a stretch of activity in the running hub. */
  begin(now) {
    this.#start = now;
  }

  /** Adds the stretch since `begin` to the activity and closes it. */
  end(now) {
    if (this.#start) this.activity = add(this.activity, since(now, this.#start));
    this.#start = undefined;
  }

  /** Adds a stopping hub's final counts to the run, closing any stretch. */
  retire(final) {
    this.end(final);
    this.run = add(this.run, final);
  }

  /** The activity since the last call. */
  takeActivity() {
    const activity = this.activity;
    this.activity = empty();
    return activity;
  }
}

const LABEL = /^(?:(?:registry\.sqlite|control\.sqlite|login_configv2|rs_config) from )?(.+?):(\d+):\d+$/;
const sources = new Map();

/**
 * The function a label's source line is in, such as `clear_runtime` for a
 * line inside `Store::clear_runtime`, found by reading the checkout's source.
 * Labels name a line, which moves with every edit above it; the function
 * keeps known findings stable. Null when the file or function isn't found,
 * or the line is past the end of the file (a binary built from other source).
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
  if (!lines || Number(line) > lines.length) return null;
  for (let index = Number(line) - 1; index >= 0; index--) {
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
 * The passes of each loop that can have run statements in a window from the
 * report `before` to the report `after`: those begun in it and those under way
 * when it started. The window starts at `before`'s store counts and ends at
 * `after`'s, so it counts passes from `before.loopsBefore`, read before the
 * store, to `after.loops`, read after it: a pass running at either edge is in
 * one count or the other.
 */
export function windowPasses(before, after) {
  const begun = combine(after.loops.started, before.loopsBefore.started, -1);
  return combine(begun, before.loopsBefore.busy, 1).filter((entry) => entry.count > 0);
}

/**
 * The budget of an idle window, of statements or account lock acquisitions:
 * each loop's pinned cost per pass in `perPass` times its `windowPasses`. A
 * loop missing from `perPass` costs nothing. A pass under way at the start may
 * have done its work before it, so the budget is an upper bound.
 */
export function idleBudget(before, after, perPass) {
  const passes = windowPasses(before, after);
  const parts = Object.entries(perPass).map(([loop, cost]) => {
    const count = countOf(passes, loop);
    return { loop, passes: count, total: count * cost };
  });
  return { parts, total: total(parts.map((part) => ({ count: part.total }))) };
}

/**
 * What the hub did while idle that it should not have, from its counts at
 * the start (`before`) and end (`after`) of the window, and the pinned
 * `limits`:
 * - exactly the expected loops running, at both ends, so a second push loop
 *   or a stray consumer shows;
 * - no loop passes of a kind with no pinned cost;
 * - no connection opened;
 * - no write transaction, apart from `heartbeatWrites` per push heartbeat;
 * - no empty write transaction;
 * - no more statements than `idleBudget` allows with `perPass`, and no more
 *   account lock acquisitions than it allows with `locksPerPass`.
 */
export function idleFindings(before, after, limits, nativeRoot) {
  const findings = [];
  const label = (entries) => describe(named(entries, nativeRoot));
  const expected = Object.entries(limits.running).map(([loop, count]) => ({ label: loop, count }));
  for (const [when, running] of [
    ["start", before.loopsBefore.running],
    ["end", after.loops.running],
  ]) {
    const off = combine(running, expected, -1);
    if (off.length > 0) findings.push(`loops running at the ${when} differ from ${describe(expected)}: ${describe(running)}`);
  }
  const passes = windowPasses(before, after);
  const unpriced = passes.filter((entry) => limits.perPass[entry.label] === undefined);
  if (unpriced.length > 0) findings.push(`ran passes of loops with no pinned cost: ${describe(unpriced)}`);
  const work = since(after, before);
  const opened = total(work.store.opens);
  if (opened > 0) findings.push(`opened ${opened} connections: ${label(work.store.opens)}`);
  const heartbeats = countOf(passes, "pushHeartbeat");
  const written = writes(work);
  const allowed = heartbeats * limits.heartbeatWrites;
  if (total(written) > allowed) findings.push(`ran ${total(written)} write transactions, more than ${allowed} for ${heartbeats} heartbeats: ${label(written)}`);
  if (total(work.store.emptyWrites) > 0) findings.push(`ran ${total(work.store.emptyWrites)} empty write transactions: ${label(work.store.emptyWrites)}`);
  const statements = total(work.store.statements);
  const budget = idleBudget(before, after, limits.perPass);
  const passesOf = (parts) => parts.map((part) => `${part.passes} ${part.loop}`).join(", ");
  if (statements > budget.total) {
    findings.push(`ran ${statements} statements, more than ${budget.total} for ${passesOf(budget.parts)}: ${label(work.store.statements)}`);
  }
  const locks = total(work.accountLocks);
  const lockBudget = idleBudget(before, after, limits.locksPerPass);
  if (locks > lockBudget.total) {
    findings.push(`took the account lock ${locks} times, more than ${lockBudget.total} for ${passesOf(lockBudget.parts)}: ${label(work.accountLocks)}`);
  }
  return findings;
}

/**
 * Empty write transactions over the whole run beyond what `known` allows.
 * Each entry of `known` names the function of a label (a store function, or
 * the caller of one that counts under its caller's line) and allows `max`
 * per unit of `per`, a count in `units` such as hub starts, or per `run`.
 * Each one took SQLite's write lock without changing anything.
 */
export function emptyWriteFindings(run, known, units, nativeRoot) {
  const byFunction = new Map();
  for (const entry of run.store.emptyWrites) {
    const name = functionOf(entry.label, nativeRoot) ?? entry.label;
    const found = byFunction.get(name) ?? { count: 0, labels: [] };
    found.count += entry.count;
    found.labels.push(entry);
    byFunction.set(name, found);
  }
  const findings = [];
  for (const [name, { count, labels }] of byFunction) {
    const allowance = known.find((item) => item.function === name);
    const unit = !allowance || allowance.per === "run" ? 1 : units[allowance.per];
    if (!Number.isFinite(unit)) throw new Error(`no count of ${allowance.per} for ${name}'s empty write cap`);
    const allowed = allowance ? allowance.max * unit : 0;
    if (count > allowed) findings.push(`${name}: ${count} empty write transactions, more than ${allowed}: ${describe(labels)}`);
  }
  return findings;
}

/** Connections the hub opened for itself, and write transactions, per operation. */
export function perOperation(activity, operations) {
  const ops = Math.max(1, operations);
  return { opens: total(ownOpens(activity)) / ops, writes: total(writes(activity)) / ops };
}

/**
 * Store admission invariant findings (#1209), naming both the counter and the
 * labelled code path(s) when any count exceeds its cap.
 */
export function admissionFindings(
  report,
  { maxRawFdClosesWhileOpen = 0, maxValidationCopies = 0, maxControlEvictions = 0, maxControlOwnOpens, maxRawFdOpens } = {},
  nativeRoot,
) {
  const findings = [];
  const label = (entries) => describe(named(entries, nativeRoot));
  const check = (name, entries, max) => {
    if (max === undefined) return;
    const count = total(entries);
    if (count > max) findings.push(`${name}: ${count} (max ${max}): ${label(entries)}`);
  };
  check("store.admission.rawFdClosesWhileOpen", report.store.admission.rawFdClosesWhileOpen, maxRawFdClosesWhileOpen);
  check("store.admission.validationCopies", report.store.admission.validationCopies, maxValidationCopies);
  check("store.admission.controlEvictions", report.store.admission.controlEvictions, maxControlEvictions);
  check("control.sqlite own opens", ownControlOpens(report), maxControlOwnOpens);
  check("store.admission.rawFdOpens", report.store.admission.rawFdOpens, maxRawFdOpens);
  return findings;
}
