import assert from "node:assert/strict";
import test from "node:test";
import { empty } from "./soak-counts.mjs";
import { measure, readFindings } from "./soak-reads.mjs";

const LOOKUP = "contact.db: SELECT * FROM contact WHERE id=?1";
const SCAN = "contact.db: SELECT * FROM contact WHERE username=?1";

// One lookup, and `scans` scans of a table of 150,000 rows.
function work(scans) {
  const entries = (lookup, scan) =>
    [
      { label: LOOKUP, count: lookup },
      { label: SCAN, count: scan * scans },
    ].filter((entry) => entry.count > 0);
  return { ...empty().profile, runs: entries(1, 1), rows: entries(1, 1), fullscanSteps: entries(0, 150_000), vmSteps: entries(20, 750_000) };
}

test("a request within its limits has no findings", () => {
  assert.deepEqual(measure(work(0)), { scanned: 0, steps: 20, statements: 1 });
  assert.deepEqual(readFindings("one contact", work(0), { scanned: 0, steps: 20, statements: 1 }), []);
});

test("a request that scans a table names the statement", () => {
  const findings = readFindings("one contact", work(2), { scanned: 200, steps: 2000, statements: 10 });
  assert.deepEqual(findings, [
    `one contact: table scans stepped over 300000 rows, more than 200: 300000 in 2 runs of ${SCAN}`,
    `one contact: SQLite took 1500020 steps, more than 2000: 1500000 in 2 runs of ${SCAN}; 20 in 1 runs of ${LOOKUP}`,
  ]);
});

test("a limit that is missing fails instead of passing", () => {
  assert.equal(readFindings("one contact", work(0), { scanned: 0, steps: 20 }).length, 1);
});
