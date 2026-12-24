import assert from "node:assert/strict";
import test from "node:test";
import { add, empty, since } from "./soak-counts.mjs";
import { findings, saved, sizes } from "./soak-positions.mjs";

const LOGIN = "login_configv2 from crates/wechat-core/src/checkpoint.rs:204:18";
const CONTACTS = "rs_config from crates/wechat-core/src/contact_sync.rs:427:14";
const LIMITS = { writtenBytes: 73_728, fileBytes: 65_536, journalBytes: 288 * 1024 };

// `saves` saves to each store, each leaving a file of `file` bytes.
function report(saves, file, sync = []) {
  const both = (count) => [LOGIN, CONTACTS].map((label) => ({ label, count }));
  return {
    ...empty(),
    sync,
    positionSaves: {
      saves: both(saves),
      writtenBytes: both(saves * (file + 4096)),
      fileBytes: both(saves * file),
      journalBytes: both(saves * (file + 4096) * 4),
    },
  };
}

test("saves of a steady size pass, however many there are", () => {
  for (const saves of [1, 1000]) assert.deepEqual(findings(report(saves, 4096), LIMITS, "/nowhere"), []);
  assert.match(sizes(report(10, 4096)), /login_configv2 from .* ×10: writtenBytes 8192, fileBytes 4096, journalBytes 32768 per save/);
  assert.equal(sizes(empty()), "none");
});

test("a store that grew is named with each counter and the code that saved", () => {
  const found = findings(report(10, 131_072), LIMITS, "/nowhere");
  assert.equal(found.length, 6);
  assert.match(found[0], /^positionSaves\.writtenBytes: 135168 bytes per save over 10 saves, more than 73728: login_configv2 from .*checkpoint\.rs/);
  assert.ok(found.some((line) => line.startsWith("positionSaves.fileBytes: 131072") && line.includes("contact_sync.rs")));
  assert.ok(found.some((line) => line.startsWith("positionSaves.journalBytes: ")));
});

test("only the saves in the measured stretch count", () => {
  const first = report(1, 4 * 1024 * 1024);
  const later = add(first, report(20, 4096));
  assert.deepEqual(findings(since(later, first), LIMITS, "/nowhere"), []);
  assert.notDeepEqual(findings(later, LIMITS, "/nowhere"), []);
});

test("failed passes and saves are findings", () => {
  const sync = [
    { label: "workerPassFailed:push:uncoded", count: 3 },
    { label: "workerPassFailed:poll:auth_required", count: 1 },
    { label: "profileCheckpointFailed", count: 2 },
    { label: "syncBatch", count: 9 },
  ];
  const found = findings({ ...empty(), sync }, LIMITS, "/nowhere");
  assert.equal(found.length, 2);
  assert.match(found[0], /^sync\.workerPassFailed:push:uncoded ×3/);
  assert.match(found[1], /^sync\.profileCheckpointFailed ×2/);
  assert.equal(saved(report(1, 4096)), true);
  assert.equal(saved(empty()), false);
});

test("an unknown limit is an error, not a check that always passes", () => {
  assert.throws(() => findings(report(1, 4096), { fileSize: 1 }, "/nowhere"), /no position counter fileSize/);
});
