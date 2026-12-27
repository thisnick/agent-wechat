// What one request may read in the profile's databases, for the soak's large
// account. SQLite's own counters give the same numbers on any machine, so a
// request that starts to read a whole table fails here however fast it is.
import { countOf, total } from "./soak-counts.mjs";

/** The counters checked, and what each says in a finding. */
const COUNTERS = {
  scanned: ["fullscanSteps", (count) => `table scans stepped over ${count} rows`],
  steps: ["vmSteps", (count) => `SQLite took ${count} steps`],
  statements: ["runs", (count) => `ran ${count} statements`],
};

/** The counters of `work`, a `profile` report of the stretch a request took. */
export function measure(work) {
  return Object.fromEntries(Object.entries(COUNTERS).map(([name, [counter]]) => [name, total(work[counter])]));
}

/** What `work` did beyond `limit`, naming the statements behind each number. */
export function readFindings(name, work, limit) {
  const measured = measure(work);
  return Object.entries(COUNTERS)
    .filter(([counter]) => !(measured[counter] <= limit[counter]))
    .map(([counter, [source, says]]) => `${name}: ${says(measured[counter])}, more than ${limit[counter]}: ${largest(work, source)}`);
}

function largest(work, source) {
  const sorted = [...work[source]].sort((a, b) => b.count - a.count || a.label.localeCompare(b.label));
  return sorted
    .slice(0, 3)
    .map((entry) => `${entry.count} in ${countOf(work.runs, entry.label)} runs of ${entry.label.slice(0, 300)}`)
    .join("; ");
}
