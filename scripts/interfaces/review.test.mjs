import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import {
  awaitRecord,
  decide,
  diffJsonValues,
  interfaceDiff,
  interfaceTree,
  mayMarkUnapproved,
  normalizeDiff,
  parseRecordedApproval,
  unrecorded,
} from "./approval.mjs";
import { compareListing, parseChangesets, parseListing, renderComment, surface } from "./review.mjs";

const listing = (rows) => parseListing(`# header\n${rows.join("\n")}\n`);
const compare = (kind, before, after) => compareListing(kind, before && listing(before), listing(after));
const reasons = (result) => result.breaking.map((b) => `${b.item}: ${b.reason}`);

const cli = [
  "wx chats | - | Find chats",
  "wx chats list | - | List chats",
  "wx chats list --limit | takes <LIMIT>, default 50 | Return at most this many chats",
  "wx chats list --kind | takes <KIND>, values direct|group | Only list this kind of chat",
  "wx chats list --all | switch, short -a, alias --everything | Include archived chats",
  "wx chat | hidden alias | Alias of wx chats",
];

test("CLI removals, new required arguments and narrowed values are breaking", () => {
  const result = compare("cli", cli, [
    "wx chats | - | Find chats",
    "wx chats list | - | List chats",
    "wx chats list --limit | takes <N>, default 20 | Return at most this many chats",
    "wx chats list --kind | takes <KIND>, values direct | Only list this kind of chat",
    "wx chats list --all | switch | Include archived chats",
    "wx chats list <QUERY> | position 1, required | Text to match",
  ]);
  assert.deepEqual(reasons(result).sort(), [
    "wx chat: alias removed",
    "wx chats list --all: alias --everything removed",
    "wx chats list --all: short -a removed",
    "wx chats list --kind: allowed values removed: group",
    "wx chats list --limit: default changed from 50 to 20",
    "wx chats list <QUERY>: new required argument on an existing command",
  ]);
});

test("CLI additions and help-text edits need approval but are not breaking", () => {
  const result = compare("cli", cli, [
    ...cli.filter((row) => !row.startsWith("wx chats list --limit")),
    "wx chats list --limit | takes <LIMIT>, default 50 | Show at most this many chats",
    "wx chats list --cursor | takes <CURSOR> | Continue from this page cursor",
    "wx chats find | - | MISSING HELP",
  ]);
  assert.deepEqual(result.breaking, []);
  assert.deepEqual(result.added.sort(), ["wx chats find", "wx chats list --cursor"]);
  assert.deepEqual(result.changed, ["wx chats list --limit"]);
  assert.deepEqual(result.missingDocs, ["wx chats find"]);
});

test("a first listing is a baseline: everything is added and nothing is breaking", () => {
  const result = compare("cli", undefined, [...cli, "wx chats get | - | MISSING HELP"]);
  assert.equal(result.added.length, cli.length + 1);
  assert.deepEqual(result.breaking, []);
  assert.deepEqual(result.missingDocs, []);
});

test("schema listings flag removed, retyped, narrowed and newly required parameters", () => {
  const tools = [
    "tool wechat_history | enabled by default | Read history",
    "tool wechat_history.limit | integer, min 1, max 50, default 20 | Page size",
    "tool wechat_history.cursor | string | Page cursor",
    "tool wechat_history.kind | string, values text|media | Message kind",
  ];
  const result = compare("schema", tools, [
    "tool wechat_history | optional | Read history",
    "tool wechat_history.limit | string, min 1, max 20, default 20 | Page size",
    "tool wechat_history.kind | string, values text|media|link | Message kind",
    "tool wechat_history.query | string, required | Text to find",
  ]);
  assert.deepEqual(reasons(result).sort(), [
    "tool wechat_history.cursor: removed",
    "tool wechat_history.limit: max narrowed to 20",
    "tool wechat_history.limit: type changed from integer to string",
    "tool wechat_history.query: new required field",
    "tool wechat_history: tool is no longer enabled by default",
  ]);
});

test("crate listings flag signature changes and additions that break exhaustive types", () => {
  const before = [
    "struct demo::Open | struct { public fields } | Options",
    "field demo::Open::path | std::path::PathBuf | Where",
    "enum demo::Kind | enum | Kinds",
    "variant demo::Kind::A | - | A",
    "enum demo::Event | #[non_exhaustive] enum | Events",
    "variant demo::Event::Start | - | Start",
    "trait demo::Sink | trait | Sinks",
    "fn demo::Sink::write | required fn(&mut self, bytes: &[u8]) | Write",
    "fn demo::open | fn(path: &std::path::Path) -> bool | Open",
    "fn demo::close | fn() | Close",
  ];
  const result = compare("crate", before, [
    ...before.filter((row) => !row.startsWith("fn demo::open") && !row.startsWith("fn demo::close")),
    "fn demo::open | fn(path: &std::path::Path) -> std::io::Result<()> | Open",
    "field demo::Open::mode | u32 | Mode",
    "variant demo::Kind::B | - | B",
    "variant demo::Event::Stop | - | Stop",
    "fn demo::Sink::flush | required fn(&mut self) | Flush",
    "fn demo::Sink::name | provided fn(&self) -> &str | Name",
    "fn demo::reopen | fn() | MISSING DOC",
  ]);
  assert.deepEqual(reasons(result).sort(), [
    "field demo::Open::mode: new field on a struct that callers can construct",
    "fn demo::Sink::flush: new required trait method",
    "fn demo::close: removed",
    "fn demo::open: signature changed",
    "variant demo::Kind::B: new variant on an exhaustive enum",
  ]);
  assert.deepEqual(result.missingDocs, ["fn demo::reopen"]);
});

test("existing documentation gaps are allowed; new and regressed ones are not", () => {
  const result = compare(
    "crate",
    ["fn demo::a | fn() | MISSING DOC", "fn demo::b | fn() | Does b"],
    ["fn demo::a | fn() | MISSING DOC", "fn demo::b | fn() | MISSING DOC", "fn demo::c | fn() | MISSING DOC"],
  );
  assert.deepEqual(result.missingDocs.sort(), ["fn demo::b", "fn demo::c"]);
});

test("the comment explains a baseline without calling anything breaking", () => {
  const head = listing(cli);
  const file = "interfaces/cli/wx.txt";
  const body = renderComment({
    baseline: true,
    changesets: new Map(),
    reports: [{ file, surface: surface(file), head, baseline: true, result: compareListing("cli", undefined, head) }],
  });
  assert.match(body, /adds the interface listings for the first time/);
  assert.match(body, /interfaces-approved/);
  assert.doesNotMatch(body, /Breaking changes/);
});

test("the comment lists breaking changes, missing docs and changeset gaps with a diff", () => {
  const file = "interfaces/cli/wx.txt";
  const base = listing(cli);
  const head = listing([...cli.slice(0, 2), "wx chats list --new | switch | MISSING HELP"]);
  const body = renderComment({
    baseline: false,
    changesets: new Map([["@agent-wechat/agent-wechat", "patch"]]),
    reports: [{ file, surface: surface(file), base, head, baseline: false, result: compareListing("cli", base, head) }],
  });
  assert.match(body, /### Breaking changes/);
  assert.match(body, /`wx chats list --limit` — removed/);
  assert.match(body, /### Missing documentation/);
  assert.match(body, /breaking change but its changeset is `patch`/);
  assert.match(body, /```diff\n- wx chat \| hidden alias \| Alias of wx chats/);
  assert.match(body, /\+ wx chats list --new \| switch \| MISSING HELP/);
});

test("a listing file added next to existing ones shows its rows", () => {
  const file = "interfaces/crates/wechat-hub.txt";
  const rows = ["fn wechat_hub::start | async fn() | Start the backend.", "mod wechat_hub | - | Start the backend in your program."];
  const head = listing(rows);
  const body = renderComment({
    baseline: false,
    changesets: new Map([["@agent-wechat/cli", "minor"]]),
    reports: [{ file, surface: surface(file), head, baseline: true, result: compareListing("crate", undefined, head) }],
  });
  assert.match(body, /New listing `interfaces\/crates\/wechat-hub.txt`: 2 items, all documented\.\n/);
  assert.match(body, /```diff\n\+ fn wechat_hub::start \| async fn\(\) \| Start the backend\.\n\+ mod wechat_hub/);

  const long = listing(Array.from({ length: 130 }, (_, i) => `fn wechat_hub::f${String(i).padStart(3, "0")} | fn() | Item ${i}.`));
  const capped = renderComment({
    baseline: false,
    changesets: new Map([["@agent-wechat/cli", "minor"]]),
    reports: [{ file, surface: surface(file), head: long, baseline: true, result: compareListing("crate", undefined, long) }],
  });
  assert.match(capped, /\+ fn wechat_hub::f119 /);
  assert.doesNotMatch(capped, /\+ fn wechat_hub::f120 /);
  assert.match(capped, /10 more lines; see the Files changed tab/);
  assert.match(capped, /130 items, all documented\. Items by kind: fn 130\./);
  assert.doesNotMatch(body, /Items by kind/);
});

test("changed listings come before new ones, and an empty new file shows no rows", () => {
  const changedFile = "interfaces/cli/wx.txt";
  const base = listing(cli);
  const head = listing([...cli.slice(0, 5), "wx chats list --new | switch | List new chats"]);
  const newFile = "interfaces/crates/wechat-hub.txt";
  const empty = listing([]);
  const body = renderComment({
    baseline: false,
    changesets: new Map([["@agent-wechat/cli", "minor"]]),
    reports: [
      { file: newFile, surface: surface(newFile), head: empty, baseline: true, result: compareListing("crate", undefined, empty) },
      { file: changedFile, surface: surface(changedFile), base, head, baseline: false, result: compareListing("cli", base, head) },
    ],
  });
  assert.ok(body.indexOf("### wx CLI") < body.indexOf("### Rust crate wechat-hub"));
  assert.doesNotMatch(body.slice(body.indexOf("### Rust crate wechat-hub")), /```diff/);
});

test("the first listings ever keep to an overview instead of every row", () => {
  const head = listing(cli);
  const file = "interfaces/cli/wx.txt";
  const body = renderComment({
    baseline: true,
    changesets: new Map(),
    reports: [{ file, surface: surface(file), head, baseline: true, result: compareListing("cli", undefined, head) }],
  });
  assert.doesNotMatch(body, /```diff/);
});

test("a PR without listing changes gets a short note", () => {
  const head = listing(cli);
  const file = "interfaces/cli/wx.txt";
  const body = renderComment({
    baseline: false,
    changesets: new Map(),
    reports: [{ file, surface: surface(file), base: head, head, baseline: false, result: compareListing("cli", head, head) }],
  });
  assert.match(body, /No interface listing changed/);
});

test("changesets report the highest bump per package", () => {
  const bumps = parseChangesets([
    '---\n"@agent-wechat/cli": patch\n---\n\nHelp text',
    "---\n'@agent-wechat/cli': minor\n\"@agent-wechat/rust-crates\": major\n---\n",
  ]);
  assert.equal(bumps.get("@agent-wechat/cli"), "minor");
  assert.equal(bumps.get("@agent-wechat/rust-crates"), "major");
});

test("approval follows the label and resets when the listings change afterwards", () => {
  assert.equal(decide({ changed: false, labeled: false }).pass, true);
  assert.deepEqual(decide({ changed: true, labeled: false, currentDiff: "aaa" }), {
    pass: false,
    action: "none",
    message: "Interface listings changed. Waiting for the interfaces-approved label.",
  });
  assert.equal(decide({ changed: true, labeled: true, labelAdded: true, currentDiff: "aaa" }).action, "record");
  assert.equal(decide({ changed: true, labeled: true, approvedDiff: "aaa", currentDiff: "aaa" }).pass, true);
  const reset = decide({ changed: true, labeled: true, approvedDiff: "aaa", currentDiff: "bbb" });
  assert.equal(reset.pass, false);
  assert.equal(reset.action, "reset");
  // Legacy tree=<sha> comments stay covered while HEAD:interfaces matches, and reset immediately once it changes.
  const legacyApproved = parseRecordedApproval("<!-- agent-wechat-interfaces-approval tree=0123456789abcdef0123456789abcdef01234567 -->");
  assert.equal(legacyApproved, "tree:0123456789abcdef0123456789abcdef01234567");
  const legacyCovered = decide({
    changed: true,
    labeled: true,
    approvedDiff: legacyApproved,
    currentDiff: "bbb",
    currentTree: "0123456789abcdef0123456789abcdef01234567",
  });
  assert.equal(legacyCovered.pass, true);
  assert.equal(legacyCovered.action, "none");
  const legacyReset = decide({
    changed: true,
    labeled: true,
    approvedDiff: legacyApproved,
    currentDiff: "bbb",
    currentTree: "fedcba9876543210fedcba9876543210fedcba98",
  });
  assert.equal(legacyReset.pass, false);
  assert.equal(legacyReset.action, "reset");
  assert.match(legacyReset.message, /legacy tree 0123456789ab/);
  // The label is on the PR but its approval isn't recorded yet (#1122): wait, never reset.
  assert.deepEqual(decide({ changed: true, labeled: true, currentDiff: "bbb" }), {
    pass: false,
    action: "wait",
    message: "The interfaces-approved label has no recorded approval yet.",
  });
  assert.equal(unrecorded().pass, false);
  assert.equal(unrecorded().action, "none");
  // A fork's PR can't write the record, so it fails at once as before.
  assert.equal(decide({ changed: true, labeled: true, currentDiff: "bbb", canRecord: false }).action, "reset");
  // A label added long ago that was never recorded isn't waiting for a record run.
  assert.equal(decide({ changed: true, labeled: true, currentDiff: "bbb", recentLabel: false }).action, "reset");
  // An added label is recorded even before any listing changes, so a later change resets it.
  assert.equal(decide({ changed: false, labeled: true, labelAdded: true, currentDiff: "aaa" }).action, "record");
});

test("parseRecordedApproval reads diff digests, legacy tree hashes and unapproved markers", () => {
  const sha = "a".repeat(64);
  assert.equal(parseRecordedApproval(`<!-- agent-wechat-interfaces-approval diff=${sha} -->\nbody`), sha);
  assert.equal(parseRecordedApproval("<!-- agent-wechat-interfaces-approval diff=none -->\nbody"), undefined);
  assert.equal(parseRecordedApproval("<!-- agent-wechat-interfaces-approval tree=deadbeef -->\nbody"), "tree:deadbeef");
  assert.equal(parseRecordedApproval("<!-- agent-wechat-interfaces-approval tree=none -->\nbody"), undefined);
  assert.equal(parseRecordedApproval(undefined), undefined);
  // Ignores diff= outside the approval marker comment.
  assert.equal(parseRecordedApproval(`<!-- agent-wechat-interfaces-approval diff=none -->\ndiff=${sha}`), undefined);
});

test("a run that found the label gone never overwrites a fresher approval", () => {
  const started = Date.parse("2026-12-09T18:00:00Z");
  const record = (diff, at) => ({ body: `<!-- agent-wechat-interfaces-approval diff=${diff} -->`, updated_at: at });
  const legacy = (tree, at) => ({ body: `<!-- agent-wechat-interfaces-approval tree=${tree} -->`, updated_at: at });
  const older = record("aaa", "2026-12-09T17:59:00Z");
  assert.equal(mayMarkUnapproved({ labelBack: false, latest: older, started }), true);
  assert.equal(mayMarkUnapproved({ labelBack: false, latest: legacy("aaa", "2026-12-09T17:59:00Z"), started }), true);
  // The label was added again since this run read the labels.
  assert.equal(mayMarkUnapproved({ labelBack: true, latest: older, started }), false);
  // The re-added label's record was written after this run started.
  assert.equal(mayMarkUnapproved({ labelBack: false, latest: record("aaa", "2026-12-09T18:00:05Z"), started }), false);
  assert.equal(mayMarkUnapproved({ labelBack: false, latest: record("none", "2026-12-09T17:59:00Z"), started }), false);
  assert.equal(mayMarkUnapproved({ labelBack: false, latest: legacy("none", "2026-12-09T17:59:00Z"), started }), false);
  assert.equal(mayMarkUnapproved({ labelBack: false, latest: undefined, started }), false);
});

test("a check that finds the label without a record waits for it, then fails without resetting", async () => {
  const clock = () => {
    let t = 0;
    return { now: () => t, sleep: async (ms) => (t += ms) };
  };
  const waiting = { outcome: decide({ changed: true, labeled: true, currentDiff: "aaa" }) };
  const recorded = { outcome: decide({ changed: true, labeled: true, approvedDiff: "aaa", currentDiff: "aaa" }) };

  // The record appears on the third read.
  let reads = 0;
  const appears = await awaitRecord({ first: waiting, evaluate: async () => (++reads >= 3 ? recorded : waiting), ...clock() });
  assert.equal(appears.pass, true);
  assert.equal(reads, 3);

  // It never appears: fail after the wait, and leave the label.
  const c = clock();
  const never = await awaitRecord({ first: waiting, evaluate: async () => waiting, ...c, seconds: 30, interval: 5000 });
  assert.deepEqual(never, unrecorded(30));
  assert.equal(c.now(), 30000);

  // The comments can't be read: report that, not a missing approval.
  const failed = { outcome: { ...waiting.outcome }, error: new Error("HTTP 502") };
  const unreadable = await awaitRecord({ first: failed, evaluate: async () => failed, ...clock(), seconds: 10 });
  assert.equal(unreadable.pass, false);
  assert.equal(unreadable.action, "none");
  assert.match(unreadable.message, /Could not read the recorded approval: HTTP 502/);
});

test("normalizeDiff strips blob hashes and hunk offsets while keeping content and boundaries", () => {
  const a = [
    "diff --git a/interfaces/http/routes.txt b/interfaces/http/routes.txt",
    "index 1111111..2222222 100644",
    "--- a/interfaces/http/routes.txt",
    "+++ b/interfaces/http/routes.txt",
    "@@ -10,0 +11,3 @@ route GET /v1/earlier",
    "+route GET /v1/foo | scope read | Foo",
    "+index 1111111..2222222 100644",
    "+@@ -1,2 +1,2 @@ literal content",
    "+diff --git a/fake b/fake",
    "",
  ].join("\n");
  const b = [
    "diff --git a/interfaces/http/routes.txt b/interfaces/http/routes.txt",
    "index 9999999..aaaaaaa 100644",
    "--- a/interfaces/http/routes.txt",
    "+++ b/interfaces/http/routes.txt",
    "@@ -42,0 +43,3 @@ route GET /v1/different-context",
    "+route GET /v1/foo | scope read | Foo",
    "+index 1111111..2222222 100644",
    "+@@ -1,2 +1,2 @@ literal content",
    "+diff --git a/fake b/fake",
    "",
  ].join("\n");
  assert.equal(normalizeDiff(a), normalizeDiff(b));
  assert.match(normalizeDiff(a), /\+index 1111111\.\.2222222 100644/);
  assert.match(normalizeDiff(a), /\+@@ -1,2 \+1,2 @@ literal content/);
  assert.match(normalizeDiff(a), /\+diff --git a\/fake b\/fake/);
  assert.doesNotMatch(normalizeDiff(a), /^index /m);

  // Separate hunks stay distinct from a single combined hunk with the same added lines.
  const twoHunks = [
    "diff --git a/interfaces/http/routes.txt b/interfaces/http/routes.txt",
    "index 1111111..2222222 100644",
    "--- a/interfaces/http/routes.txt",
    "+++ b/interfaces/http/routes.txt",
    "@@ -1,0 +2 @@",
    "+a",
    "@@ -10,0 +12 @@",
    "+b",
    "",
  ].join("\n");
  const oneHunk = [
    "diff --git a/interfaces/http/routes.txt b/interfaces/http/routes.txt",
    "index 1111111..2222222 100644",
    "--- a/interfaces/http/routes.txt",
    "+++ b/interfaces/http/routes.txt",
    "@@ -1,0 +2,2 @@",
    "+a",
    "+b",
    "",
  ].join("\n");
  assert.notEqual(normalizeDiff(twoHunks), normalizeDiff(oneHunk));
});

function makeGitRepo(t) {
  const dir = mkdtempSync(join(tmpdir(), "interfaces-approval-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args) =>
    execFileSync("git", ["-c", "commit.gpgsign=false", ...args], {
      cwd: dir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  git("init", "-b", "main");
  git("config", "user.name", "Test");
  git("config", "user.email", "test@example.com");
  const write = (rel, content) => {
    const full = join(dir, rel);
    mkdirSync(dirname(full), { recursive: true });
    writeFileSync(full, content);
  };
  const commit = (message) => {
    git("add", "-A");
    git("commit", "-m", message);
  };
  const prDiff = () => interfaceDiff({ base: git("merge-base", "main", "HEAD"), cwd: dir });
  return { dir, git, write, commit, prDiff };
}

test("clean merge of unrelated main interface changes keeps the approval digest", (t) => {
  const { git, write, commit, prDiff } = makeGitRepo(t);
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/m | scope read | M", "route GET /v1/z | scope read | Z", ""].join("\n"),
  );
  write("interfaces/cli/wx.txt", "wx chats | - | Find chats\n");
  commit("base");

  // PR branch adds a route near the bottom of routes.txt.
  git("checkout", "-b", "pr");
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/m | scope read | M", "route GET /v1/x | scope read | X", "route GET /v1/z | scope read | Z", ""].join(
      "\n",
    ),
  );
  commit("pr interface change");
  const approved = prDiff();
  assert.equal(approved.changed, true);
  assert.match(approved.digest, /^[0-9a-f]{64}$/);
  assert.match(interfaceTree({ cwd: git("rev-parse", "--show-toplevel") }), /^[0-9a-f]{40}$/);

  // 1) Unrelated main commit touches a DIFFERENT interfaces/ file.
  git("checkout", "main");
  write("interfaces/cli/wx.txt", "wx chats | - | Find chats\nwx status | - | Show status\n");
  commit("main changes cli");

  git("checkout", "pr");
  git("merge", "--no-edit", "main");
  const afterOtherFile = prDiff();
  assert.equal(afterOtherFile.changed, true);
  assert.equal(afterOtherFile.digest, approved.digest);
  assert.equal(decide({ changed: afterOtherFile.changed, labeled: true, approvedDiff: approved.digest, currentDiff: afterOtherFile.digest }).pass, true);

  // 2) Unrelated main commit adds lines ABOVE this PR's hunk in the SAME interfaces/ file.
  git("checkout", "main");
  write(
    "interfaces/http/routes.txt",
    [
      "route GET /v1/a | scope read | A",
      "route GET /v1/b | scope read | B",
      "route GET /v1/c | scope read | C",
      "route GET /v1/m | scope read | M",
      "route GET /v1/z | scope read | Z",
      "",
    ].join("\n"),
  );
  commit("main adds earlier routes");

  git("checkout", "pr");
  git("merge", "--no-edit", "main");
  const afterSameFile = prDiff();
  assert.equal(afterSameFile.changed, true);
  assert.equal(afterSameFile.digest, approved.digest);
  assert.equal(decide({ changed: afterSameFile.changed, labeled: true, approvedDiff: approved.digest, currentDiff: afterSameFile.digest }).pass, true);
});

test("any real edit, bad merge resolution, mode change or binary edit resets approval", (t) => {
  const { dir, git, write, commit, prDiff } = makeGitRepo(t);
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/m | scope read | M", "route GET /v1/z | scope read | Z", ""].join("\n"),
  );
  commit("base");

  git("checkout", "-b", "pr");
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/x | scope read | X", "route GET /v1/z | scope read | Z", ""].join("\n"),
  );
  commit("pr edits routes");
  const approved = prDiff();

  // 1-char edit to the PR's added line doc comment resets approval.
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/x | scope read | X.", "route GET /v1/z | scope read | Z", ""].join("\n"),
  );
  commit("1-char doc edit");
  const edited = prDiff();
  assert.notEqual(edited.digest, approved.digest);
  assert.equal(decide({ changed: edited.changed, labeled: true, approvedDiff: approved.digest, currentDiff: edited.digest }).action, "reset");

  // Restore to approved content, then test a 1-char edit to a new file under interfaces/.
  git("checkout", "HEAD~1", "--", "interfaces/http/routes.txt");
  write("interfaces/extra.txt", "item | - | Doc\n");
  commit("add new file");
  const withNewFile = prDiff();
  assert.notEqual(withNewFile.digest, approved.digest);

  write("interfaces/extra.txt", "item | - | Doc!\n");
  commit("edit new file");
  assert.notEqual(prDiff().digest, withNewFile.digest);

  // Mode change on a file under interfaces/ changes the digest.
  const beforeMode = prDiff();
  chmodSync(join(dir, "interfaces/extra.txt"), 0o755);
  commit("chmod extra");
  assert.notEqual(prDiff().digest, beforeMode.digest);

  // Binary file edit changes the digest, while an unrelated main merge preserves it.
  write("interfaces/blob.bin", Buffer.from([0, 1, 2, 3, 4]));
  commit("add binary");
  const withBin = prDiff();
  write("interfaces/blob.bin", Buffer.from([0, 1, 2, 3, 5]));
  commit("edit binary");
  const editedBin = prDiff();
  assert.notEqual(editedBin.digest, withBin.digest);

  // Adding a new empty file under interfaces/ changes the digest.
  write("interfaces/empty.txt", "");
  commit("add empty file");
  const withEmpty = prDiff();
  assert.notEqual(withEmpty.digest, editedBin.digest);

  // Unrelated main commit on another file still preserves the digest (including binary + mode + empty file).
  git("checkout", "main");
  write("interfaces/other.txt", "other | - | Other\n");
  commit("main adds other file");
  git("checkout", "pr");
  git("merge", "--no-edit", "main");
  assert.equal(prDiff().digest, withEmpty.digest);

  // Bad conflict resolution on main merge that alters or drops a line from this PR's diff resets approval.
  git("checkout", "main");
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/m | scope read | Main M", "route GET /v1/z | scope read | Z", ""].join("\n"),
  );
  commit("main edits m");

  git("checkout", "pr");
  assert.throws(() => git("merge", "--no-edit", "main"));
  // Resolve conflict by dropping the PR's /v1/x line and keeping main's line.
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/m | scope read | Main M", "route GET /v1/z | scope read | Z", ""].join("\n"),
  );
  commit("bad conflict resolution");
  const badMerge = prDiff();
  assert.notEqual(badMerge.digest, withEmpty.digest);
  assert.equal(decide({ changed: badMerge.changed, labeled: true, approvedDiff: withEmpty.digest, currentDiff: badMerge.digest }).action, "reset");
});

test("reverting all PR interface changes back to merge-base needs no approval", (t) => {
  const { git, write, commit, prDiff } = makeGitRepo(t);
  write("README.md", "hello\n");
  commit("no interfaces yet");
  assert.equal(prDiff().changed, false);

  write("interfaces/http/routes.txt", "route GET /v1/a | scope read | A\n");
  commit("base");

  git("checkout", "-b", "pr");
  write("interfaces/http/routes.txt", "route GET /v1/a | scope read | A\nroute GET /v1/b | scope read | B\n");
  commit("add route");
  assert.equal(prDiff().changed, true);

  write("interfaces/http/routes.txt", "route GET /v1/a | scope read | A\n");
  commit("revert route");
  const reverted = prDiff();
  assert.equal(reverted.changed, false);
  assert.equal(decide({ changed: reverted.changed, labeled: false, currentDiff: reverted.digest }).pass, true);
});

test("merging an overlapping identical line from main shrinks the PR diff and conservatively resets approval", (t) => {
  const { git, write, commit, prDiff } = makeGitRepo(t);
  write("interfaces/http/routes.txt", "route GET /v1/a | scope read | A\nroute GET /v1/m | scope read | M\nroute GET /v1/z | scope read | Z\n");
  commit("base");

  git("checkout", "-b", "pr");
  write(
    "interfaces/http/routes.txt",
    "route GET /v1/a | scope read | A\nroute GET /v1/b | scope read | B\nroute GET /v1/m | scope read | M\nroute GET /v1/y | scope read | Y\nroute GET /v1/z | scope read | Z\n",
  );
  commit("pr adds b and y");
  const approved = prDiff();

  git("checkout", "main");
  write(
    "interfaces/http/routes.txt",
    "route GET /v1/a | scope read | A\nroute GET /v1/b | scope read | B\nroute GET /v1/m | scope read | M\nroute GET /v1/z | scope read | Z\n",
  );
  commit("main also adds b");

  git("checkout", "pr");
  git("merge", "--no-edit", "main");
  const shrunk = prDiff();
  assert.equal(shrunk.changed, true);
  assert.notEqual(shrunk.digest, approved.digest);
  assert.equal(decide({ changed: shrunk.changed, labeled: true, approvedDiff: approved.digest, currentDiff: shrunk.digest }).action, "reset");
});

test("relocating a hunk in openapi.json or text listings resets approval, while unrelated main JSON merges keep it", (t) => {
  const { git, write, commit, prDiff } = makeGitRepo(t);
  const makeOpenApi = ({ safeReq = false, dangerReq = false, extraMainRoute = false, prRoute = false } = {}) => {
    const paths = {
      "/v1/accounts/{a}/safe": { post: { requestBody: { required: safeReq } } },
    };
    if (extraMainRoute) paths["/v1/accounts/{a}/main-only"] = { get: { summary: "Main" } };
    if (prRoute) paths["/v1/accounts/{a}/pr-only"] = { get: { summary: "PR" } };
    paths["/v1/accounts/{a}/dangerous"] = { post: { requestBody: { required: dangerReq } } };
    return `${JSON.stringify({ openapi: "3.1.0", paths }, null, 2)}\n`;
  };
  write("interfaces/http/openapi.json", makeOpenApi());
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/m | scope read | M", "route GET /v1/z | scope read | Z", ""].join("\n"),
  );
  commit("base");

  // 1) Relocating the identical single-line change in openapi.json from /safe to /dangerous MUST reset.
  git("checkout", "-b", "pr-safe");
  write("interfaces/http/openapi.json", makeOpenApi({ safeReq: true }));
  commit("edit safe route");
  const safeDigest = prDiff().digest;

  git("checkout", "main");
  git("checkout", "-b", "pr-danger");
  write("interfaces/http/openapi.json", makeOpenApi({ dangerReq: true }));
  commit("edit dangerous route");
  const dangerDigest = prDiff().digest;
  assert.notEqual(safeDigest, dangerDigest);

  // 2) Relocating an identical single-line addition in routes.txt MUST reset because --unified=1 anchors context.
  git("checkout", "main");
  git("checkout", "-b", "pr-txt-top");
  write(
    "interfaces/http/routes.txt",
    [
      "route GET /v1/a | scope read | A",
      "route GET /v1/new | scope read | New",
      "route GET /v1/m | scope read | M",
      "route GET /v1/z | scope read | Z",
      "",
    ].join("\n"),
  );
  commit("add near top");
  const topDigest = prDiff().digest;

  git("checkout", "main");
  git("checkout", "-b", "pr-txt-bottom");
  write(
    "interfaces/http/routes.txt",
    [
      "route GET /v1/a | scope read | A",
      "route GET /v1/m | scope read | M",
      "route GET /v1/new | scope read | New",
      "route GET /v1/z | scope read | Z",
      "",
    ].join("\n"),
  );
  commit("add near bottom");
  assert.notEqual(topDigest, prDiff().digest);

  // 3) Clean main merge adding an adjacent route in openapi.json (including trailing comma) keeps approval.
  git("checkout", "pr-safe");
  write("interfaces/http/openapi.json", makeOpenApi({ safeReq: true, prRoute: true }));
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/m | scope read | M", "route GET /v1/pr | scope read | PR", "route GET /v1/z | scope read | Z", ""].join(
      "\n",
    ),
  );
  commit("pr updates openapi and routes");
  const beforeMain = prDiff();

  git("checkout", "main");
  write("interfaces/http/openapi.json", makeOpenApi({ extraMainRoute: true }));
  write(
    "interfaces/http/routes.txt",
    ["route GET /v1/a | scope read | A", "route GET /v1/b | scope read | B", "route GET /v1/m | scope read | M", "route GET /v1/z | scope read | Z", ""].join(
      "\n",
    ),
  );
  commit("main adds unrelated route");

  git("checkout", "pr-safe");
  // Resolve openapi.json by keeping both main's route and PR's edits cleanly.
  try {
    git("merge", "--no-edit", "main");
  } catch {
    write("interfaces/http/openapi.json", makeOpenApi({ safeReq: true, extraMainRoute: true, prRoute: true }));
    commit("merge main");
  }
  const afterMain = prDiff();
  assert.equal(afterMain.changed, true);
  assert.equal(afterMain.digest, beforeMain.digest);

  // 4) Non-canonical JSON (missing trailing newline or duplicate keys) falls back to raw diff and resets.
  const withoutNewline = makeOpenApi({ safeReq: true, extraMainRoute: true, prRoute: true }).slice(0, -1);
  write("interfaces/http/openapi.json", withoutNewline);
  commit("drop trailing newline");
  assert.notEqual(prDiff().digest, afterMain.digest);

  write(
    "interfaces/http/openapi.json",
    `${makeOpenApi({ safeReq: true, extraMainRoute: true, prRoute: true }).replace('"required": true', '"required": false,\n          "required": true')}`,
  );
  commit("duplicate key");
  assert.notEqual(prDiff().digest, afterMain.digest);
});

test("non-UTF-8 bytes, trailing-newline edits and top-level interfaces symlink replacements reset approval", (t) => {
  const { dir, git, write, commit, prDiff } = makeGitRepo(t);
  write("interfaces/raw.txt", Buffer.from([0x61, 0x0a]));
  commit("base");

  // Distinct invalid UTF-8 bytes (0x80 vs 0x81, no NUL bytes) must produce distinct digests.
  git("checkout", "-b", "pr-bytes");
  write("interfaces/raw.txt", Buffer.from([0x61, 0x0a, 0x80, 0x0a]));
  commit("byte 0x80");
  const digest80 = prDiff().digest;

  write("interfaces/raw.txt", Buffer.from([0x61, 0x0a, 0x81, 0x0a]));
  commit("byte 0x81");
  const digest81 = prDiff().digest;
  assert.notEqual(digest80, digest81);

  // Trailing-newline-only change resets approval.
  write("interfaces/raw.txt", Buffer.from([0x61, 0x0a, 0x81]));
  commit("drop newline");
  assert.notEqual(prDiff().digest, digest81);

  // Replacing the interfaces/ directory with a top-level symlink named `interfaces` is detected and tracked.
  git("checkout", "main");
  git("checkout", "-b", "pr-symlink");
  rmSync(join(dir, "interfaces"), { recursive: true, force: true });
  symlinkSync("target-a", join(dir, "interfaces"));
  commit("replace interfaces with symlink");
  const linkA = prDiff();
  assert.equal(linkA.changed, true);

  rmSync(join(dir, "interfaces"));
  symlinkSync("target-b", join(dir, "interfaces"));
  commit("retarget symlink");
  const linkB = prDiff();
  assert.equal(linkB.changed, true);
  assert.notEqual(linkA.digest, linkB.digest);
});

test("relocating hunks in chmod-changed JSON, non-canonical JSON fallback, and duplicate-line markdown still resets approval", (t) => {
  const { dir, git, write, commit, prDiff } = makeGitRepo(t);
  const dupSchema = ({ safeType = "integer", dangerType = "integer", floatVal = null } = {}) => {
    const base = {
      components: {
        schemas: {
          SafeSchema: { properties: { field: { minimum: 0, type: safeType } } },
          DangerSchema: { properties: { field: { minimum: 0, type: dangerType } } },
        },
      },
    };
    let text = `${JSON.stringify(base, null, 2)}\n`;
    if (floatVal !== null) text = text.replace('"minimum": 0', `"minimum": ${floatVal}`);
    return text;
  };
  const readmeBase = ["# Interfaces", "", "```", "first", "```", "", "middle", "", "```", "second", "```", "", "end", ""].join("\n");
  write("interfaces/http/openapi.json", dupSchema());
  write("interfaces/README.md", readmeBase);
  commit("base");

  // 1) Repro 1: chmod 0755 on openapi.json stays on structural JSON diff, so relocating between identical 3-line windows resets.
  git("checkout", "-b", "chmod-safe");
  write("interfaces/http/openapi.json", dupSchema({ safeType: "string" }));
  chmodSync(join(dir, "interfaces/http/openapi.json"), 0o755);
  commit("chmod safe");
  const chmodSafe = prDiff().digest;

  git("checkout", "main");
  git("checkout", "-b", "chmod-danger");
  write("interfaces/http/openapi.json", dupSchema({ dangerType: "string" }));
  chmodSync(join(dir, "interfaces/http/openapi.json"), 0o755);
  commit("chmod danger");
  assert.notEqual(chmodSafe, prDiff().digest);

  // 2) Repro 2: whole-number float `0.0` triggers fallback off structural JSON, yet duplicate-line base keeps `@@` offsets so relocation resets.
  git("checkout", "main");
  write("interfaces/http/openapi.json", dupSchema({ floatVal: "0.0" }));
  commit("base with 0.0 float");

  git("checkout", "-b", "float-safe");
  write("interfaces/http/openapi.json", dupSchema({ safeType: "string", floatVal: "0.0" }));
  commit("float safe");
  const floatSafe = prDiff().digest;

  git("checkout", "main");
  git("checkout", "-b", "float-danger");
  write("interfaces/http/openapi.json", dupSchema({ dangerType: "string", floatVal: "0.0" }));
  commit("float danger");
  assert.notEqual(floatSafe, prDiff().digest);

  // 3) Repro 3: duplicate 2-line insert windows in README.md keep `@@` offsets so relocating an insertion resets.
  git("checkout", "main");
  git("checkout", "-b", "md-first");
  write("interfaces/README.md", readmeBase.replace("first\n```\n\nmiddle", "first\n```\nNEW NOTE\n\nmiddle"));
  commit("insert at first block");
  const mdFirst = prDiff().digest;

  git("checkout", "main");
  git("checkout", "-b", "md-second");
  write("interfaces/README.md", readmeBase.replace("second\n```\n\nend", "second\n```\nNEW NOTE\n\nend"));
  commit("insert at second block");
  assert.notEqual(mdFirst, prDiff().digest);
});

test("diffJsonValues handles RFC 6901 escaping, prototype property names, and array changes safely", () => {
  const oldDoc = JSON.parse('{"a~b/c": 1, "__proto__": {"x": 1}, "constructor": "a", "toString": "b", "items": ["x", "y"]}');
  const newDoc = JSON.parse('{"a~b/c": 2, "__proto__": {"x": 2}, "constructor": "a", "toString": "c", "items": ["y", "x", "z"]}');
  const ops = diffJsonValues(oldDoc, newDoc);
  assert.ok(ops.some((op) => op.includes('"/a~0b~1c"')));
  assert.ok(ops.some((op) => op.includes('"/__proto__/x"')));
  assert.ok(ops.some((op) => op.includes('"/toString"')));
  assert.ok(ops.some((op) => op.includes('"/items/0"')));
  assert.ok(ops.some((op) => op.includes('"/items/2"')));
  assert.ok(!ops.some((op) => op.includes('"/constructor"')));
});

test("SQL schema listings flag migrations, version bumps and risky column changes", () => {
  const before = [
    "schema version | 12 | -",
    "migration account/V012__calls.sql | sha256 aaaa | -",
    "table calls | CREATE TABLE calls(id TEXT PRIMARY KEY,state TEXT) | -",
    "table calls.id | TEXT, primary key 1 | -",
    "table calls.state | TEXT | -",
    "table calls.retries | INTEGER, not null, default 0 | -",
  ];
  const migrated = compare("sql", before, [
    "schema version | 13 | -",
    "migration account/V012__calls.sql | sha256 bbbb | -",
    "migration account/V013__more.sql | sha256 cccc | -",
    "table calls | CREATE TABLE calls(id TEXT PRIMARY KEY,state TEXT NOT NULL, owner TEXT NOT NULL) | -",
    "table calls.id | TEXT, primary key 1 | -",
    "table calls.state | TEXT, not null | -",
    "table calls.owner | TEXT, not null | -",
  ]);
  assert.deepEqual(reasons(migrated).sort(), [
    "migration account/V012__calls.sql: existing migration edited: stores that already applied it never get the change",
    "schema version: schema version raised from 12 to 13: older wx releases refuse a store at this version, so downgrading stops working",
    "table calls.owner: new NOT NULL column without a default on an existing table",
    "table calls.retries: removed",
    "table calls.state: column is now NOT NULL",
  ]);
  const unversioned = compare("sql", before, [...before, "index calls_state | CREATE INDEX calls_state ON calls(state) | -"]);
  assert.deepEqual(reasons(unversioned), ["schema version: schema changed without a new schema version: existing stores keep the old schema"]);
  assert.deepEqual(unversioned.missingDocs, []);
});

test("WebSocket rules depend on message direction and the protocol version", () => {
  const before = [
    "socket control | path /v1/accounts/{a}/calls/control, scope calls, protocol 2 | Call control",
    "client CallCommand[call.dial] | message | Place a call",
    "client CallCommand[call.dial].target | object, required | Who to call",
    "client CallCommand[call.dial].note | string | Optional note",
    "client CallCommand[call.dial].mode | string, values audio|video | Call mode",
    "server CallEvent[call.state] | message | Call state changed",
    "server CallEvent[call.state].state | string, required, values ringing|ended | Current state",
    "server CallEvent[call.state].reason | string, required | Why it changed",
    "server CallEvent[call.error] | message | Command failed",
  ];
  const result = compare("ws", before, [
    "socket control | path /v1/accounts/{a}/calls/control, scope calls, protocol 2 | Call control",
    "client CallCommand[call.dial] | message | Place a call",
    "client CallCommand[call.dial].target | object, required | Who to call",
    "client CallCommand[call.dial].note | string, required | Optional note",
    "client CallCommand[call.dial].mode | string, values audio | Call mode",
    "client CallCommand[call.dial].priority | integer, required | Priority",
    "server CallEvent[call.state] | message | Call state changed",
    "server CallEvent[call.state].state | string, required, values ringing|ended|held | Current state",
    "server CallEvent[call.state].reason | string | Why it changed",
    "server CallEvent[call.state].since | integer, required | When",
    "server CallEvent[call.held] | message | Call held",
  ]);
  assert.deepEqual(reasons(result).sort(), [
    "client CallCommand[call.dial].mode: allowed values removed: video",
    "client CallCommand[call.dial].note: now required",
    "client CallCommand[call.dial].priority: new required field",
    "protocol version: breaking change without a call protocol version bump",
    "server CallEvent[call.error]: removed from server messages: clients that read it break",
    "server CallEvent[call.state].reason: may now be absent",
  ]);
  assert.deepEqual(result.notes.map((n) => `${n.item}: ${n.reason}`).sort(), [
    "server CallEvent[call.held]: new server message type: clients must ignore types they do not know",
    "server CallEvent[call.state].state: new values held: clients must handle them",
  ]);
  const bumped = compare(
    "ws",
    before,
    before.filter((row) => !row.startsWith("server CallEvent[call.error]")).map((row) => row.replace("protocol 2", "protocol 3")),
  );
  assert.deepEqual(reasons(bumped), ["server CallEvent[call.error]: removed from server messages: clients that read it break"]);
  assert.deepEqual(
    bumped.notes.map((n) => n.reason),
    ["protocol version changed from 2 to 3"],
  );
});

test("removed UI routes are breaking because links and notifications use them", () => {
  const result = compare(
    "routes",
    [
      "route /{server}/{account}/chats | params server, account | Chat list",
      "route /{server}/{account}/chats/{thread} | params server, account, thread | A conversation",
    ],
    [
      "route /{server}/{account}/chats | params server, account | Chat list",
      "route /{server}/{account}/c/{thread} | params server, account, thread | A conversation",
    ],
  );
  assert.deepEqual(reasons(result), ["route /{server}/{account}/chats/{thread}: route removed: saved links and notifications that use it stop working"]);
});

test("WebSocket rules read nullability, socket membership and unknown-field handling", () => {
  const before = [
    "socket control | path /v1/accounts/{a}/calls/socket, scope calls, protocol 2 | Control",
    "client CallCommand[call.ready] | message, socket control | Ready",
    "client CallCommand[call.ready].scope | object, nullable | Which calls",
    "server CallEvent[track.removed] | message, sockets control|media | Track ended",
    "server CallEvent[hello].calls[].id | string, required | Call ID",
    "server CallEvent[hello].calls[].tags | array of string | Tags",
  ];
  const result = compare("ws", before, [
    "socket control | path /v1/accounts/{a}/calls/socket, scope calls, protocol 2 | Control",
    "client CallCommand[call.ready] | message, socket control, rejects unknown fields | Ready",
    "client CallCommand[call.ready].scope | object | Which calls",
    "server CallEvent[track.removed] | message, socket control | Track ended",
    "server CallEvent[hello].calls[].id | string, required, nullable | Call ID",
    "server CallEvent[hello].calls[].tags | array of integer | Tags",
  ]);
  assert.deepEqual(reasons(result).sort(), [
    "client CallCommand[call.ready].scope: null no longer accepted",
    "client CallCommand[call.ready]: unknown fields now rejected",
    "protocol version: breaking change without a call protocol version bump",
    "server CallEvent[hello].calls[].id: may now be null",
    "server CallEvent[hello].calls[].tags: type changed from array of string to array of integer",
    "server CallEvent[track.removed]: no longer sent on the media socket",
  ]);
});

test("HTTP rules cover routes, scopes, payload types and new untyped routes", () => {
  const before = [
    "route GET /v1/accounts/{a}/threads | scope read, query untyped, response untyped, sdk NativeThreadPage | List chats",
    "route POST /v1/access-tokens | scope admin, request TokenRequest, response untyped | Create a token",
    "route DELETE /v1/accounts/{a} | scope admin, request untyped, response untyped | Remove an account",
    "request TokenRequest | object | Token request",
    "request TokenRequest.name | string, required | Token name",
    "request TokenRequest.scopes | array of string, required | Scopes",
    "response NativeThreadPage.items | array of object, required | Chats",
  ];
  const result = compare("http", before, [
    "route GET /v1/accounts/{a}/threads | scope read, query ThreadQuery, response untyped, sdk NativeThreadPage | List chats",
    "route POST /v1/access-tokens | scope login, request TokenRequest, response untyped | Create a token",
    "route POST /v1/accounts/{a}/pins | scope write, request untyped, response untyped | Pin a chat",
    "request TokenRequest | object | Token request",
    "request TokenRequest.name | string, required | Token name",
    "request TokenRequest.scopes | array of string, required | Scopes",
    "request TokenRequest.expiresAt | integer, required | Expiry",
    "response NativeThreadPage.items | array of object | Chats",
  ]);
  assert.deepEqual(reasons(result).sort(), [
    "request TokenRequest.expiresAt: new required request field",
    "response NativeThreadPage.items: may now be absent",
    "route DELETE /v1/accounts/{a}: route removed: callers get 404",
    "route POST /v1/access-tokens: token scope changed from admin to login",
  ]);
  assert.deepEqual(
    result.notes.map((n) => `${n.item}: ${n.reason}`),
    ["route GET /v1/accounts/{a}/threads: query is now typed as ThreadQuery"],
  );
  assert.deepEqual(
    result.gaps.map((g) => g.item),
    ["route POST /v1/accounts/{a}/pins"],
  );
  const file = "interfaces/http/routes.txt";
  const body = renderComment({
    baseline: false,
    changesets: new Map([["@agent-wechat/cli", "major"]]),
    reports: [
      {
        file,
        surface: surface(file),
        base: listing(before),
        head: listing(["route GET /v1/x | scope read, response untyped | X", ...before]),
        baseline: false,
        result: compareListing("http", listing(before), listing(["route GET /v1/x | scope read, response untyped | X", ...before])),
      },
    ],
  });
  assert.match(body, /### Missing documentation or types\n- HTTP API: `route GET \/v1\/x` — new route with an untyped payload/);
});

test("an oasdiff report adds an OpenAPI section and counts as a breaking HTTP change", () => {
  const file = "interfaces/http/routes.txt";
  const rows = listing(["route GET /v1/x | scope read, response Thing | X"]);
  const report = {
    file,
    surface: surface(file),
    base: rows,
    head: listing(["route GET /v1/x | scope read, response Thing | Get X"]),
    baseline: false,
    result: compareListing("http", rows, listing(["route GET /v1/x | scope read, response Thing | Get X"])),
  };
  const body = renderComment({
    baseline: false,
    changesets: new Map([["@agent-wechat/cli", "minor"]]),
    reports: [report],
    openapi: { report: "| Level | Change |\n| --- | --- |\n| error | the response property `id` became optional |", breaking: true },
  });
  assert.match(body, /### OpenAPI compatibility \(oasdiff\)\noasdiff found breaking changes/);
  assert.match(body, /the response property `id` became optional/);
  assert.match(body, /HTTP API has a breaking change but its changeset is `minor`/);
});

test("HTTP rows with several SDK types and longer untyped markers are read correctly", () => {
  const before = ["route GET /v1/accounts/{a}/events | scope read, query EventQuery, response untyped JSON or SSE, sdk response NativeEvent | List events"];
  const typed = compare("http", before, [
    "route GET /v1/accounts/{a}/events | scope read, query EventQuery, response NativeEventPage, sdk request X, sdk response NativeEventPage | List events",
  ]);
  assert.deepEqual(reasons(typed), []);
  assert.deepEqual(typed.notes.map((n) => n.reason).sort(), [
    "SDK types changed from sdk response NativeEvent to sdk request X; sdk response NativeEventPage",
    "response is now typed as NativeEventPage",
  ]);
  const added = compare("http", before, [...before, "route GET /v1/new | scope read, response untyped JSON or SSE | New"]);
  assert.deepEqual(
    added.gaps.map((g) => g.item),
    ["route GET /v1/new"],
  );
});

test("the retired scenes listing reports removed scenes as warnings, not breaking changes", () => {
  const scenes = compare("scenes", ["scene chat/direct | route /{server}/{account}/chats/{thread}, viewports desktop | A chat"], []);
  assert.deepEqual(scenes.breaking, []);
  assert.deepEqual(
    scenes.notes.map((n) => n.reason),
    ["scenes are no longer listed under interfaces/; screenshots are still reviewed visually"],
  );
});

test("wechat-hub ships with the native release, the published crates with the crates release", () => {
  assert.deepEqual(surface("interfaces/crates/wechat-hub.txt").packages, ["@agent-wechat/cli"]);
  assert.deepEqual(surface("interfaces/crates/wechat-protocol.txt").packages, ["@agent-wechat/rust-crates"]);
});

test("event log fields break like server message fields, and diagnostic kinds may go", () => {
  const base = listing([
    "event account.push | diagnostic, data untyped | The persistent connection changed.",
    "event message.committed | consumer, data MessageCommittedEvent | A message was saved.",
    "event message.committed.messageId | string, required | ID of the saved message.",
    "event message.committed.origin | string, required | How it arrived.",
  ]);
  const head = listing([
    "event message.committed | consumer, data MessageCommittedEvent | A message was saved.",
    "event message.committed.messageId | string | ID of the saved message.",
  ]);
  const result = compareListing("events", base, head);
  assert.equal(surface("interfaces/http/events.txt").kind, "events");
  assert.deepEqual(
    result.breaking.map(({ item, reason }) => `${item}: ${reason}`),
    ["event message.committed.messageId: may now be absent", "event message.committed.origin: removed from the event log: consumers that read it break"],
  );
  assert.deepEqual(result.notes, [{ item: "event account.push", reason: "diagnostic event kind removed" }]);
  const promoted = compareListing(
    "events",
    listing(["event account.push | diagnostic, data untyped | Connected.", "event job.updated | consumer, data JobUpdatedEvent | A job changed."]),
    listing(["event account.push | consumer, data AccountPushEvent | Connected.", "event job.updated | consumer, data MediaJobEvent | A job changed."]),
  );
  assert.deepEqual(promoted.notes, [{ item: "event account.push", reason: "now a documented consumer kind" }]);
  assert.deepEqual(reasons(promoted), ["event job.updated: data type changed from JobUpdatedEvent to MediaJobEvent"]);
});
