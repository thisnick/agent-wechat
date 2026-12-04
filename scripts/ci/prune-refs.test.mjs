import assert from "node:assert/strict";
import test from "node:test";
import { BASELINE_DAYS, MAX_DELETIONS, PULL_REQUEST_DAYS, classify, plan, prune } from "./prune-refs.mjs";

const NOW = new Date("2026-12-20T12:00:00Z");
const DAY = 24 * 60 * 60 * 1000;
const daysAgo = (days) => new Date(NOW - days * DAY);
const sha = (digit) => String(digit).repeat(40);

test("refs are classified by namespace and name", () => {
  assert.deepEqual(classify("refs/ui-videos/pr-608"), { kind: "pull", number: 608 });
  assert.deepEqual(classify("refs/demo-videos/pr-7"), { kind: "pull", number: 7 });
  assert.deepEqual(classify("refs/pr-media/pr-123"), { kind: "pull", number: 123 });
  assert.deepEqual(classify(`refs/ui-baselines/${sha(1)}`), { kind: "baseline" });
  for (const ref of [
    "refs/heads/main",
    "refs/tags/v1.0.0",
    "refs/pull/608/head",
    "refs/ui-videos/pr-0",
    "refs/ui-videos/pr-08",
    "refs/ui-videos/latest",
    "refs/ui-videos/pr-1/extra",
    "refs/ui-baselines/main",
    `refs/ui-baselines/${"A".repeat(40)}`,
    "ui-videos/pr-1",
  ])
    assert.deepEqual(classify(ref), { kind: "unknown" }, ref);
});

test("a pull request's refs are deleted 30 days after it closes", () => {
  const pulls = new Map([
    [1, { state: "closed", closedAt: daysAgo(PULL_REQUEST_DAYS + 1) }],
    [2, { state: "closed", closedAt: daysAgo(PULL_REQUEST_DAYS - 1) }],
    [3, { state: "open", closedAt: null }],
    [4, null],
  ]);
  const { remove, keep } = plan({
    refs: ["refs/ui-videos/pr-1", "refs/demo-videos/pr-1", "refs/ui-videos/pr-2", "refs/ui-videos/pr-3", "refs/ui-videos/pr-4", "refs/ui-videos/latest"],
    pulls,
    captured: new Map(),
    now: NOW,
  });
  assert.deepEqual(remove, [
    { ref: "refs/ui-videos/pr-1", reason: "pull request #1 closed 31 days ago" },
    { ref: "refs/demo-videos/pr-1", reason: "pull request #1 closed 31 days ago" },
  ]);
  assert.deepEqual(keep, [
    { ref: "refs/ui-videos/pr-2", reason: "pull request #2 closed 29 days ago" },
    { ref: "refs/ui-videos/pr-3", reason: "pull request #3 is open" },
    { ref: "refs/ui-videos/pr-4", reason: "no pull request #4 found" },
    { ref: "refs/ui-videos/latest", reason: "name does not match its namespace" },
  ]);
});

test("baselines are deleted after 90 days, except the newest", () => {
  const old = `refs/ui-baselines/${sha(1)}`;
  const older = `refs/ui-baselines/${sha(2)}`;
  const recent = `refs/ui-baselines/${sha(3)}`;
  const unknown = `refs/ui-baselines/${sha(4)}`;
  const captured = new Map([
    [old, daysAgo(BASELINE_DAYS + 5)],
    [older, daysAgo(BASELINE_DAYS + 9)],
    [recent, daysAgo(2)],
    [unknown, null],
  ]);
  const { remove, keep } = plan({ refs: [old, older, recent, unknown], pulls: new Map(), captured, now: NOW });
  assert.deepEqual(
    remove.map((item) => item.ref),
    [older, old],
    "oldest first",
  );
  assert.deepEqual(keep, [
    { ref: recent, reason: "newest baseline" },
    { ref: unknown, reason: "capture date unknown" },
  ]);

  // With no recent capture, the newest baseline stays however old it is.
  const stale = plan({ refs: [old, older], pulls: new Map(), captured, now: NOW });
  assert.deepEqual(
    stale.remove.map((item) => item.ref),
    [older],
  );
  assert.deepEqual(stale.keep, [{ ref: old, reason: "newest baseline" }]);
});

/** A GitHub client double holding `refs` ({ ref, sha, type }), `pulls` by number and commit dates by sha. */
function fakeGitHub({ refs = [], pulls = {}, dates = {}, failDelete = [] } = {}) {
  const calls = [];
  const notFound = () => Promise.reject(Object.assign(new Error("Not Found"), { status: 404 }));
  const github = {
    calls,
    paginate: async (method, params) => method(params),
    rest: {
      git: {
        listMatchingRefs: (params) => {
          calls.push(["listMatchingRefs", params.ref]);
          return refs
            .filter((item) => item.ref.startsWith(`refs/${params.ref}`))
            .map((item) => ({ ref: item.ref, object: { sha: item.sha ?? sha(9), type: item.type ?? "commit" } }));
        },
        getCommit: async ({ commit_sha }) => {
          calls.push(["getCommit", commit_sha]);
          if (dates[commit_sha] === "missing") return notFound();
          return { data: { committer: { date: dates[commit_sha] } } };
        },
        deleteRef: async ({ ref }) => {
          calls.push(["deleteRef", ref]);
          if (failDelete.includes(ref)) throw Object.assign(new Error("Reference update failed"), { status: 422 });
        },
      },
      pulls: {
        get: async ({ pull_number }) => {
          calls.push(["pulls.get", pull_number]);
          return pulls[pull_number] ? { data: pulls[pull_number] } : notFound();
        },
      },
    },
  };
  return github;
}

function fakeCore() {
  const lines = { info: [], warning: [], failed: [] };
  return { lines, info: (line) => lines.info.push(line), warning: (line) => lines.warning.push(line), setFailed: (line) => lines.failed.push(line) };
}

const context = { repo: { owner: "o", repo: "r" } };
const closed = (days) => ({ state: "closed", closed_at: daysAgo(days).toISOString() });

test("a dry run reports what it would delete and deletes nothing", async () => {
  const github = fakeGitHub({ refs: [{ ref: "refs/ui-videos/pr-1" }, { ref: "refs/ui-videos/pr-2" }], pulls: { 1: closed(40), 2: closed(3) } });
  const core = fakeCore();
  const result = await prune({ github, context, core, now: NOW });
  assert.deepEqual(
    github.calls.filter(([name]) => name === "deleteRef"),
    [],
  );
  assert.ok(core.lines.info.includes("would delete refs/ui-videos/pr-1: pull request #1 closed 40 days ago"));
  assert.ok(core.lines.info.includes("keep    refs/ui-videos/pr-2: pull request #2 closed 3 days ago"));
  assert.deepEqual(result, { removed: 0, planned: 1, kept: 1, failed: 0 });
});

test("an applied run deletes old refs, reads each pull request once and ignores neighbouring namespaces", async () => {
  const github = fakeGitHub({
    refs: [
      { ref: "refs/ui-videos/pr-1" },
      { ref: "refs/demo-videos/pr-1" },
      { ref: "refs/ui-videos-other/pr-1" },
      { ref: `refs/ui-baselines/${sha(1)}`, sha: sha(1) },
      { ref: `refs/ui-baselines/${sha(2)}`, sha: sha(2) },
      { ref: `refs/ui-baselines/${sha(3)}`, sha: sha(3), type: "tag" },
    ],
    pulls: { 1: closed(31) },
    dates: { [sha(1)]: daysAgo(100).toISOString(), [sha(2)]: daysAgo(1).toISOString() },
  });
  const core = fakeCore();
  const result = await prune({ github, context, core, apply: true, now: NOW });
  assert.deepEqual(
    github.calls
      .filter(([name]) => name === "deleteRef")
      .map(([, ref]) => ref)
      .sort(),
    [`ui-baselines/${sha(1)}`, "demo-videos/pr-1", "ui-videos/pr-1"].sort(),
  );
  assert.deepEqual(
    github.calls.filter(([name]) => name === "pulls.get"),
    [["pulls.get", 1]],
  );
  assert.deepEqual(
    github.calls.filter(([name]) => name === "getCommit").map(([, commit]) => commit),
    [sha(1), sha(2)],
  );
  assert.ok(core.lines.info.includes(`keep    refs/ui-baselines/${sha(3)}: capture date unknown`));
  assert.deepEqual(result, { removed: 3, planned: 3, kept: 2, failed: 0 });
  assert.deepEqual(core.lines.failed, []);
});

test("one run deletes at most MAX_DELETIONS refs, oldest first", async () => {
  const count = MAX_DELETIONS + 2;
  const refs = Array.from({ length: count }, (_, index) => ({ ref: `refs/ui-videos/pr-${index + 1}` }));
  const pulls = Object.fromEntries(refs.map((_, index) => [index + 1, closed(40 + index)]));
  const github = fakeGitHub({ refs, pulls });
  const core = fakeCore();
  const result = await prune({ github, context, core, apply: true, now: NOW });
  const deleted = github.calls.filter(([name]) => name === "deleteRef").map(([, ref]) => ref);
  assert.equal(deleted.length, MAX_DELETIONS);
  assert.equal(deleted[0], `ui-videos/pr-${count}`, "the longest-closed pull request goes first");
  assert.ok(!deleted.includes("ui-videos/pr-1") && !deleted.includes("ui-videos/pr-2"));
  assert.equal(core.lines.info.filter((line) => line.startsWith("later ")).length, 2);
  assert.equal(result.planned, count);
});

test("a failed deletion is reported and fails the run without stopping the others", async () => {
  const github = fakeGitHub({
    refs: [{ ref: "refs/ui-videos/pr-1" }, { ref: "refs/ui-videos/pr-2" }],
    pulls: { 1: closed(50), 2: closed(40) },
    failDelete: ["ui-videos/pr-1"],
  });
  const core = fakeCore();
  const result = await prune({ github, context, core, apply: true, now: NOW });
  assert.deepEqual(
    github.calls.filter(([name]) => name === "deleteRef").map(([, ref]) => ref),
    ["ui-videos/pr-1", "ui-videos/pr-2"],
  );
  assert.match(core.lines.warning[0], /Could not delete refs\/ui-videos\/pr-1/);
  assert.deepEqual(core.lines.failed, ["1 refs could not be deleted."]);
  assert.deepEqual(result, { removed: 1, planned: 2, kept: 0, failed: 1 });
});

test("a baseline whose commit cannot be read is kept and the run goes on", async () => {
  const github = fakeGitHub({
    refs: [{ ref: `refs/ui-baselines/${sha(1)}`, sha: sha(1) }, { ref: "refs/ui-videos/pr-1" }],
    pulls: { 1: closed(40) },
    dates: { [sha(1)]: "missing" },
  });
  const core = fakeCore();
  const result = await prune({ github, context, core, apply: true, now: NOW });
  assert.ok(core.lines.info.includes(`keep    refs/ui-baselines/${sha(1)}: capture date unknown`));
  assert.deepEqual(
    github.calls.filter(([name]) => name === "deleteRef").map(([, ref]) => ref),
    ["ui-videos/pr-1"],
  );
  assert.equal(result.failed, 0);
});

test("an error other than a missing pull request stops the run before anything is deleted", async () => {
  const github = fakeGitHub({ refs: [{ ref: "refs/ui-videos/pr-1" }] });
  github.rest.pulls.get = async () => {
    throw Object.assign(new Error("Server Error"), { status: 500 });
  };
  await assert.rejects(prune({ github, context, core: fakeCore(), apply: true, now: NOW }), /Server Error/);
  assert.deepEqual(
    github.calls.filter(([name]) => name === "deleteRef"),
    [],
  );
});
