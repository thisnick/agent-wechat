// Counts the files the hub holds open, by kind, for the soak's leak checks. A
// kind that passes its bound is named, so a leak or a pool that grew shows
// which code to look at.
import { readdir, readlink } from "node:fs/promises";

/**
 * Files that don't follow from the profile's databases. The stores are the
 * registry and the account's own, each with a journal and an index: 15 files
 * measured. The rest are the listening socket, the simulator's connections and
 * the checks' own requests, and pipes, timers and lock files.
 */
const ALLOWANCES = { "the hub's own stores": 24, sockets: 64, "other files": 20 };

/** What an open file is, from the path `/proc/<pid>/fd` gives for it. */
export function kindOf(target) {
  if (target.startsWith("socket:")) return "sockets";
  if (/\/db_storage\/.*\.db$/.test(target)) return "profile databases";
  if (/\/db_storage\/.*\.db-wal$/.test(target)) return "profile journals (-wal)";
  if (/\/db_storage\/.*\.db-shm$/.test(target)) return "profile journal indexes (-shm)";
  if (/\.sqlite(-wal|-shm)?( \(deleted\))?$/.test(target)) return "the hub's own stores";
  return "other files";
}

/** The paths of the files process `pid` has open, by kind. */
export async function openFiles(pid) {
  const folder = `/proc/${pid}/fd`;
  const files = {};
  for (const name of await readdir(folder)) {
    // It may have closed since it was listed.
    const target = await readlink(`${folder}/${name}`).catch(() => undefined);
    if (target === undefined) continue;
    const kind = kindOf(target);
    files[kind] = [...(files[kind] ?? []), target];
  }
  return files;
}

/** The number of files of each kind. */
export function countsOf(files) {
  return Object.fromEntries(Object.entries(files).map(([kind, paths]) => [kind, paths.length]));
}

/**
 * The most files of each kind the hub may hold for one account with `databases`
 * profile databases. Each of its `readers` sets of open databases has two
 * connections to each one (`OwnedReaderCache`), the account's own reads have
 * one, and a writer has one, whose file SQLite keeps for the next writer while
 * others hold locks. A connection holds the database and its journal, and the
 * journal's index is shared between them.
 */
export function bounds(databases, readers) {
  const connections = databases * (readers * 2 + 2);
  return {
    "profile databases": connections,
    "profile journals (-wal)": connections,
    "profile journal indexes (-shm)": databases,
    ...ALLOWANCES,
  };
}

/** The kinds in `files` beyond `allowed`, each with the paths open most often. */
export function filesFindings(files, allowed) {
  const findings = [];
  for (const [kind, paths] of Object.entries(files)) {
    if (paths.length <= (allowed[kind] ?? 0)) continue;
    findings.push(`${paths.length} ${kind} open, more than ${allowed[kind] ?? 0}: ${mostOpen(paths)}`);
  }
  return findings;
}

function mostOpen(paths) {
  const counts = new Map();
  for (const path of paths) {
    const name = path.split("/").slice(-2).join("/");
    counts.set(name, (counts.get(name) ?? 0) + 1);
  }
  const sorted = [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  return sorted
    .slice(0, 5)
    .map(([name, count]) => `${name} ×${count}`)
    .join(", ");
}
