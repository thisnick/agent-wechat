import assert from "node:assert/strict";
import test from "node:test";
import { emptyExpected, findings } from "./soak-moments.mjs";

function expected(changes) {
  return { ...emptyExpected(), ...changes };
}

test("matching counts give no findings", () => {
  const want = expected({ moments_sync: 3, moments_post: 4, moments_like: 1 });
  const requests = { moments_sync: 3, moments_post: 4, moments_like: 1, sync: 9 };
  assert.deepEqual(findings(requests, { notices: 3, repeats: 0 }, want), []);
});

test("an extra or missing Moments request is named with its counts", () => {
  const want = expected({ moments_sync: 2, moments_comment: 1 });
  const requests = { moments_sync: 3 };
  assert.deepEqual(findings(requests, { notices: 2, repeats: 0 }, want), ["moments_sync: 3 requests, expected 2", "moments_comment: 0 requests, expected 1"]);
});

test("post reads may exceed the expected count by one per crash, other requests may not", () => {
  const want = expected({ moments_sync: 1, moments_post: 2 });
  const notices = { notices: 1, repeats: 0 };
  assert.deepEqual(findings({ moments_sync: 1, moments_post: 3 }, notices, want, 1), []);
  assert.deepEqual(findings({ moments_sync: 1, moments_post: 4 }, notices, want, 1), ["moments_post: 4 requests, expected 2 (up to 3 after 1 crashes)"]);
  assert.deepEqual(findings({ moments_sync: 2, moments_post: 2 }, notices, want, 1), ["moments_sync: 2 requests, expected 1"]);
});

test("a sync key behind one already returned, or a notice count mismatch, is a finding", () => {
  const want = expected({ moments_sync: 2, moments_post: 2 });
  const requests = { moments_sync: 2, moments_post: 2 };
  assert.deepEqual(findings(requests, { notices: 2, repeats: 1 }, want), ["Moments syncs with a key behind one already returned: 1"]);
  assert.deepEqual(findings(requests, { notices: 1, repeats: 0 }, want), ["Moments notices: the simulator raised 1, the soak 2"]);
  assert.deepEqual(findings(requests, undefined, want), ["Moments notices: the simulator raised 0, the soak 2"]);
});
