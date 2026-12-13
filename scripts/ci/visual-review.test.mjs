import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { APPROVAL_LABEL, REVIEW_MARKER, STATUS_CONTEXT, readReviewMarker } from "./visual-approval.mjs";
import { commentBody, describeGroup, galleryReadme, publishBaseline, publishReview, readReport, readReview, reviewUrls } from "./visual-review.mjs";

const HEAD = "abcdef0123456789abcdef0123456789abcdef01";
const BASE = "1111111111111111111111111111111111111111";
const PRINT = "f".repeat(64);
const hash = (digit) => String(digit).repeat(64);
const PNG = (signature) => Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), Buffer.from(signature)]);

const changed = (name, fields = {}) => ({
  name,
  scene: name.split("@")[0],
  description: "A saved contact card.",
  status: "changed",
  before: hash(1),
  after: hash(2),
  diffPixels: 892,
  ratio: 0.000871,
  cropImage: { width: 744, height: 413 },
  ...fields,
});
const added = (name) => ({ name, scene: name.split("@")[0], description: "A new screen.", status: "added", before: null, after: hash(3) });
const removed = (name) => ({ name, scene: name.split("@")[0], description: "", status: "removed", before: hash(4), after: null });
const unchanged = (name) => ({ name, scene: name.split("@")[0], description: "", status: "unchanged", before: hash(5), after: hash(5) });

function report(entries, fields = {}) {
  const count = (status) => entries.filter((entry) => entry.status === status).length;
  return {
    version: 1,
    base: { sha: BASE, source: "baseline" },
    head: { sha: HEAD },
    counts: { changed: count("changed"), added: count("added"), removed: count("removed"), unchanged: count("unchanged") },
    fingerprint: entries.some((entry) => entry.status !== "unchanged") ? PRINT : "none",
    entries,
    ...fields,
  };
}

/** A review folder as compare-screenshots.mjs writes it, with placeholder PNGs. */
async function reviewFolder(value) {
  const dir = await mkdtemp(join(tmpdir(), "visual-review-"));
  for (const sub of ["before", "after", "crop", "diff"]) await mkdir(join(dir, sub));
  for (const entry of value.entries) {
    if (["changed", "removed"].includes(entry.status)) await writeFile(join(dir, "before", `${entry.name}.png`), PNG(`old ${entry.name}`));
    if (["changed", "added"].includes(entry.status)) await writeFile(join(dir, "after", `${entry.name}.png`), PNG(`new ${entry.name}`));
    if (entry.status === "changed") {
      await writeFile(join(dir, "crop", `${entry.name}.png`), PNG(`crop ${entry.name}`));
      if (!entry.resized) await writeFile(join(dir, "diff", `${entry.name}.png`), PNG(`diff ${entry.name}`));
    }
  }
  await writeFile(join(dir, "report.json"), JSON.stringify(value));
  return dir;
}

/** A bare "origin" and a clone of it to publish from. */
async function repository() {
  const root = await mkdtemp(join(tmpdir(), "visual-review-git-"));
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  git(root, "init", "--quiet", "--bare", "origin.git");
  git(root, "init", "--quiet", "work");
  const work = join(root, "work");
  git(work, "remote", "add", "origin", join(root, "origin.git"));
  return { work, origin: (...args) => git(join(root, "origin.git"), ...args) };
}

test("reports are checked before anything is published", () => {
  const good = report([changed("contact-details@desktop"), added("login-qr@narrow")]);
  assert.equal(readReport(good).counts.changed, 1);
  const bad = [
    { ...good, version: 2 },
    { ...good, fingerprint: "nope" },
    { ...good, entries: [{ ...good.entries[0], name: "../../x@desktop" }, good.entries[1]] },
    { ...good, entries: [{ ...good.entries[0], status: "moved" }, good.entries[1]] },
    { ...good, entries: [{ ...good.entries[0], after: null }, good.entries[1]] },
    { ...good, entries: [good.entries[0], good.entries[0]], counts: { ...good.counts, changed: 2, added: 0 } },
    { ...good, counts: { ...good.counts, added: 5 } },
    { ...good, fingerprint: "none" },
    { ...good, base: { sha: "main", source: "baseline" } },
  ];
  for (const value of bad) assert.throws(() => readReport(value), undefined, JSON.stringify(value).slice(0, 120));
  // Descriptions are plain text that can't mention anyone or link issues.
  assert.equal(
    readReport(report([{ ...changed("a@desktop"), description: "Ping @someone in #12 <b>now</b>" }])).entries[0].description,
    "Ping @⁠someone in #⁠12 b now /b",
  );
});

test("the comment shows each change zoomed and carries the comparison for the approval", () => {
  const value = readReport(
    report([
      changed("contact-details@desktop"),
      changed("chat-list@narrow", { diffPixels: 9999, ratio: 0.03 }),
      added("login-qr@narrow"),
      removed("settings@desktop"),
      unchanged("contacts@desktop"),
    ]),
  );
  const urls = reviewUrls({ repository: "o/r", commits: { before: "a".repeat(40), after: "b".repeat(40), review: "c".repeat(40) } });
  const body = commentBody({ report: value, urls, runUrl: "https://github.com/o/r/actions/runs/9" });
  assert.deepEqual(readReviewMarker(body), { head: HEAD, fingerprint: PRINT, changes: 4 });
  assert.match(body, /\*\*2 changed · 1 added · 1 removed\*\* · 1 unchanged, comparing `abcdef0` with `1111111` \(stored main baseline\)/);
  assert.match(body, new RegExp(`add the \`${APPROVAL_LABEL}\` label`));
  assert.match(body, /\[Open them in GitHub's image diff\]\(https:\/\/github\.com\/o\/r\/commit\/b{40}\)/);
  assert.ok(body.indexOf("chat-list@narrow") < body.indexOf("contact-details@desktop"), "the largest change comes first");
  assert.match(
    body,
    /<img src="https:\/\/raw\.githubusercontent\.com\/o\/r\/c{40}\/crop\/contact-details%40desktop\.png" alt="contact-details@desktop: before, after and changed pixels" width="744">/,
  );
  assert.match(
    body,
    /\[Before\]\(https:\/\/raw\.githubusercontent\.com\/o\/r\/a{40}\/contact-details%40desktop\.png\) · \[After\]\(https:\/\/raw\.githubusercontent\.com\/o\/r\/b{40}\/contact-details%40desktop\.png\) · \[Diff\]/,
  );
  assert.match(body, /892 pixels \(0\.087%\)/);
  assert.match(body, /#### Added[\s\S]*login-qr@narrow<\/code>: A new screen\./);
  assert.match(body, /#### Removed\n\n\[`settings@desktop`\]\(https:\/\/raw\.githubusercontent\.com\/o\/r\/a{40}\/settings%40desktop\.png\)\./);
  assert.match(body, /Images are kept until 30 days after this pull request closes\. \[Workflow run\]\(https:\/\/github\.com\/o\/r\/actions\/runs\/9\)/);
});

test("a comparison with no change still writes the marker", () => {
  const body = commentBody({ report: readReport(report([unchanged("a@desktop"), unchanged("b@narrow")])), urls: null, runUrl: "https://run" });
  assert.deepEqual(readReviewMarker(body), { head: HEAD, fingerprint: "none", changes: 0 });
  assert.match(body, /No screenshot changed: 2 compared at `abcdef0` with `1111111` \(stored main baseline\)\./);
});

test("a very large change set keeps the comment under GitHub's limit", () => {
  const entries = Array.from({ length: 600 }, (_, index) => changed(`scene-${index}@desktop`, { description: "x".repeat(250) }));
  const urls = reviewUrls({ repository: "o/r", commits: { before: "a".repeat(40), after: "b".repeat(40), review: "c".repeat(40) } });
  const body = commentBody({ report: readReport(report(entries)), urls, runUrl: "https://run" });
  assert.ok(body.length <= 60000, String(body.length));
  assert.match(body, /Also changed: .*, and \d+ more\./);

  // Long name lists are trimmed too, down to counts.
  const many = [
    ...Array.from({ length: 1000 }, (_, i) => added(`added-scene-with-a-long-name-${i}@desktop@zh-CN`)),
    ...Array.from({ length: 900 }, (_, i) => removed(`removed-scene-with-a-long-name-${i}@compact`)),
  ];
  const listed = commentBody({ report: readReport(report(many)), urls, runUrl: "https://run" });
  assert.ok(listed.length <= 60000, String(listed.length));
  assert.match(listed, /#### Removed\n\n(?:\[`removed-scene[^\n]*, and \d+ more|900 screenshots)\./);
});

/** A GitHub client double for PR 7 on branch-of-this-repo `o/r`. */
function fakeGitHub({ headSha = HEAD, state = "open", labels = [], comments = [] } = {}) {
  const calls = [];
  let nextId = 1;
  return {
    calls,
    comments,
    paginate: async (method, params) => method(params),
    rest: {
      pulls: { get: async () => ({ data: { number: 7, state, head: { sha: headSha }, labels: labels.map((name) => ({ name })) } }) },
      issues: {
        listComments: () => comments,
        createComment: async ({ body }) => {
          const comment = { id: nextId++, body, user: { login: "github-actions[bot]" }, html_url: `https://github.com/o/r/pull/7#issuecomment-${nextId}` };
          comments.push(comment);
          return { data: comment };
        },
        updateComment: async ({ comment_id, body }) => {
          const comment = comments.find((c) => c.id === comment_id);
          comment.body = body;
          return { data: comment };
        },
        removeLabel: async ({ name }) => calls.push(["removeLabel", name]),
      },
      repos: { createCommitStatus: async (params) => calls.push(["status", params]) },
    },
  };
}
const prContext = (fields = {}) => ({
  repo: { owner: "o", repo: "r" },
  payload: { pull_request: { number: 7, head: { sha: HEAD, repo: { full_name: "o/r" } }, ...fields } },
});
const core = { info: () => {} };

test("a tiny change on a tall screenshot is still a change", () => {
  assert.equal(readReport(report([changed("tall@desktop", { diffPixels: 1, ratio: 1 / (1280 * 2400) })])).entries[0].diffPixels, 1);
});

test("a pull request's review is pushed as before, after and crops commits", async () => {
  const { work, origin } = await repository();
  const value = report([changed("contact-details@desktop"), added("login-qr@narrow"), removed("settings@desktop"), unchanged("contacts@desktop")]);
  const dir = await reviewFolder(value);
  const github = fakeGitHub();
  const outcome = await publishReview({ github, context: prContext(), core, dir, runUrl: "https://run", cwd: work });

  const ref = "refs/ui-screenshots/pr-7";
  const review = origin("rev-parse", ref);
  const after = origin("rev-parse", `${review}^`);
  const before = origin("rev-parse", `${after}^`);
  assert.equal(origin("rev-list", "--count", review), "3");
  assert.deepEqual(origin("ls-tree", "--name-only", before).split("\n"), ["contact-details@desktop.png", "settings@desktop.png"]);
  // GitHub's commit view of `after` shows exactly the changes as an image diff.
  assert.deepEqual(origin("diff", "--name-status", before, after).split("\n").sort(), [
    "A\tlogin-qr@narrow.png",
    "D\tsettings@desktop.png",
    "M\tcontact-details@desktop.png",
  ]);
  assert.deepEqual(origin("ls-tree", "-r", "--name-only", review).split("\n").sort(), [
    "contact-details@desktop.png",
    "crop/contact-details@desktop.png",
    "diff/contact-details@desktop.png",
    "login-qr@narrow.png",
    "report.json",
  ]);
  assert.equal(origin("show", `${after}:login-qr@narrow.png`).slice(8), "new login-qr@narrow");

  const comment = github.comments.find((c) => c.body.startsWith(REVIEW_MARKER));
  assert.deepEqual(readReviewMarker(comment.body), { head: HEAD, fingerprint: PRINT, changes: 3 });
  assert.ok(comment.body.includes(`https://raw.githubusercontent.com/o/r/${review}/crop/contact-details%40desktop.png`));
  assert.ok(comment.body.includes(`https://github.com/o/r/commit/${after}`));
  const [, status] = github.calls.find(([name]) => name === "status");
  assert.deepEqual([status.sha, status.state, status.context, status.target_url], [HEAD, "failure", STATUS_CONTEXT, comment.html_url]);
  assert.equal(outcome.state, "failure");

  // A later run with no change replaces the comment and drops the images.
  const clean = await reviewFolder(report([unchanged("contacts@desktop")]));
  const again = fakeGitHub({ comments: github.comments });
  await publishReview({ github: again, context: prContext(), core, dir: clean, runUrl: "https://run", cwd: work });
  assert.equal(github.comments.length, 1);
  assert.match(github.comments[0].body, /No screenshot changed/);
  assert.equal(origin("for-each-ref", ref), "");
  assert.equal(again.calls.find(([name]) => name === "status")[1].state, "success");
});

test("nothing is published for a fork, a closed pull request or one that moved on", async () => {
  const { work, origin } = await repository();
  const dir = await reviewFolder(report([changed("a@desktop")]));
  const cases = [
    [fakeGitHub(), prContext({ head: { sha: HEAD, repo: { full_name: "someone/fork" } } })],
    [fakeGitHub({ state: "closed" }), prContext()],
    [fakeGitHub({ headSha: BASE }), prContext()],
  ];
  for (const [github, context] of cases) {
    await publishReview({ github, context, core, dir, runUrl: "https://run", cwd: work });
    assert.deepEqual(github.comments, []);
    assert.deepEqual(github.calls, []);
  }
  assert.equal(origin("for-each-ref"), "");
});

test("a review for another commit is refused", async () => {
  const { work } = await repository();
  const dir = await reviewFolder(report([changed("a@desktop")], { head: { sha: BASE } }));
  await assert.rejects(publishReview({ github: fakeGitHub(), context: prContext(), core, dir, runUrl: "https://run", cwd: work }), /comparison is for 1111111/);
});

test("a missing image stops the review", async () => {
  const value = report([changed("a@desktop")]);
  const dir = await reviewFolder(value);
  await writeFile(join(dir, "crop", "a@desktop.png"), "not a png");
  await assert.rejects(readReview(dir), /is not a PNG/);
});

test("a main push stores every screenshot with a gallery README", async () => {
  const { work, origin } = await repository();
  const value = report([added("chat-list@desktop"), added("chat-list@narrow"), added("chat-list@desktop@zh-CN"), added("login-qr@narrow")], {
    base: { sha: null, source: null },
  });
  const dir = await reviewFolder(value);
  const sha = "2".repeat(40);
  const { ref } = await publishBaseline({ context: { sha, repo: { owner: "o", repo: "r" } }, core, dir, runUrl: "https://run", cwd: work });
  assert.equal(ref, `refs/ui-baselines/${sha}`);
  assert.deepEqual(origin("ls-tree", "--name-only", ref).split("\n").sort(), [
    "README.md",
    "chat-list@desktop.png",
    "chat-list@desktop@zh-CN.png",
    "chat-list@narrow.png",
    "login-qr@narrow.png",
    "report.json",
  ]);
  const readme = origin("show", `${ref}:README.md`);
  assert.match(readme, /^# UI screenshots of `2222222`/);
  assert.match(readme, /## chat-list\n\nA new screen\.\n\n<img src="chat-list%40desktop\.png" alt="chat-list@desktop" title="chat-list@desktop" width="480">/);
  assert.equal(readme, galleryReadme({ report: readReport(value), sha, repository: "o/r", runUrl: "https://run" }).trim());
});

test("possible duplicates are checked, listed in the comment and audited in the baseline README", () => {
  const entries = [
    added("contact-cached@desktop"),
    added("contact-cached@desktop@zh-CN"),
    unchanged("contact-details@desktop"),
    unchanged("contact-details@desktop@zh-CN"),
  ];
  const duplicates = [
    {
      scene: "contact-cached",
      like: "contact-details",
      shots: [
        { name: "contact-cached@desktop@zh-CN", of: "contact-details@desktop@zh-CN", ratio: 0.0012 },
        { name: "contact-cached@desktop", of: "contact-details@desktop", ratio: 0 },
      ],
    },
  ];
  const value = readReport(report(entries, { duplicates }));
  assert.equal(describeGroup(value.duplicates[0]), "at desktop and desktop·zh-CN (0–0.12% of pixels differ)");
  const urls = reviewUrls({ repository: "o/r", commits: { before: "a".repeat(40), after: "b".repeat(40), review: "c".repeat(40) } });
  const body = commentBody({ report: value, urls, runUrl: "https://run" });
  assert.match(
    body,
    /#### Possible duplicates\n\nThese new or changed screenshots look like another scene's[^\n]*`coveredBy: "<scene>"`[^\n]*\n\n- `contact-cached` looks like `contact-details` at desktop and desktop·zh-CN \(0–0\.12% of pixels differ\)\./,
  );
  assert.ok(body.indexOf("#### Possible duplicates") < body.indexOf("Images are kept"), "before the footer");
  const readme = galleryReadme({ report: value, sha: "2".repeat(40), repository: "o/r", runUrl: "https://run" });
  assert.match(readme, /## Possible duplicates\n\n[^\n]+\n\n- `contact-cached` looks like `contact-details`/);
  assert.doesNotMatch(commentBody({ report: readReport(report(entries)), urls, runUrl: "https://run" }), /Possible duplicates/);

  for (const bad of [
    [{ scene: "contact-cached", like: "contact-details", shots: [] }],
    [{ scene: "contact-cached", like: "contact-details", shots: [{ name: "missing@desktop", of: "contact-details@desktop", ratio: 0 }] }],
    [{ scene: "contact-cached", like: "contact-details", shots: [{ name: "contact-cached@desktop", of: "contact-details@desktop", ratio: 2 }] }],
    [{ scene: "other", like: "contact-details", shots: [{ name: "contact-cached@desktop", of: "contact-details@desktop", ratio: 0 }] }],
    "nope",
  ])
    assert.throws(() => readReport(report(entries, { duplicates: bad })), /duplicate/i, JSON.stringify(bad));
});

test("invariants summary renders cleanly in the PR comment without adding extra sections or failure details", () => {
  const entries = [added("moments-viewer-carousel@desktop"), unchanged("chat-list@desktop")];
  const passing = {
    scenes: 2,
    total: 4,
    passed: 4,
    failed: 0,
    skipped: 1,
    rules: [
      { id: "no-horizontal-overflow", scope: "Every screen", checked: 2, passed: 2, failed: 0, skipped: 0, skippedScenes: [] },
      { id: "loaded-images", scope: "Visible images", checked: 1, passed: 1, failed: 0, skipped: 1, skippedScenes: ["channels-cover-failed"] },
      { id: "lightbox-layout", scope: "Open photo viewer", checked: 1, passed: 1, failed: 0, skipped: 0, skippedScenes: [] },
    ],
  };
  const urls = reviewUrls({ repository: "o/r", commits: { before: "a".repeat(40), after: "b".repeat(40), review: "c".repeat(40) } });
  const okBody = commentBody({ report: readReport(report(entries, { invariants: passing })), urls, runUrl: "https://run/1" });
  assert.match(okBody, /\*\*Invariants: 3 rules · 4 checks passed\*\* across 2 scenes · 1 skipped\./);
  assert.match(okBody, /<summary>Invariant summary \(3 rules, all passing\)<\/summary>/);
  assert.match(okBody, /\| `loaded-images` \| Visible images \| 1 \| 1 \(`channels-cover-failed`\) \|/);
  assert.doesNotMatch(okBody, /#### Invariant/);

  // Pipe characters in scope are escaped and >4 skippedScenes are truncated.
  const manySkipped = {
    scenes: 6,
    total: 1,
    passed: 1,
    failed: 0,
    skipped: 5,
    rules: [
      {
        id: "loaded-images",
        scope: "A | B",
        checked: 1,
        passed: 1,
        failed: 0,
        skipped: 5,
        skippedScenes: ["scene-a", "scene-b", "scene-c", "scene-d", "scene-e"],
      },
    ],
  };
  const truncBody = commentBody({ report: readReport(report(entries, { invariants: manySkipped })), urls, runUrl: "https://run/1" });
  assert.match(truncBody, /\| `loaded-images` \| A \\\| B \| 1 \| 5 \(`scene-a`, `scene-b`, `scene-c`, `scene-d`, …\) \|/);

  // Failures still keep the comment compact (summary + workflow run link, no failure section).
  const failing = {
    scenes: 2,
    total: 3,
    passed: 2,
    failed: 1,
    skipped: 0,
    rules: [
      { id: "no-horizontal-overflow", scope: "Every screen", checked: 2, passed: 2, failed: 0, skipped: 0, skippedScenes: [] },
      { id: "lightbox-layout", scope: "Open photo viewer", checked: 1, passed: 0, failed: 1, skipped: 0, skippedScenes: [] },
    ],
  };
  const failBody = commentBody({ report: readReport(report([unchanged("chat-list@desktop")], { invariants: failing })), urls: null, runUrl: "https://run/2" });
  assert.match(failBody, /\*\*Invariants: 1 failed\*\* · 2 passed across 2 scenes \(details in \[workflow run\]\(https:\/\/run\/2\)\)\./);
  assert.match(failBody, /<summary>Invariant summary \(2 rules, 1 failed\)<\/summary>/);
  assert.doesNotMatch(failBody, /#### Invariant/);

  // Malformed invariant summaries are rejected.
  for (const bad of [
    { ...passing, total: 99 },
    { ...passing, rules: [{ ...passing.rules[0], id: "Bad_Rule" }] },
    { ...passing, rules: [{ ...passing.rules[0], id: 123 }] },
    { ...passing, rules: [{ ...passing.rules[0], skippedScenes: ["../escape"] }] },
    { ...passing, rules: [{ ...passing.rules[0], skippedScenes: [123] }] },
    { ...passing, rules: [{ ...passing.rules[0], skippedScenes: ["dup", "dup"] }] },
  ]) {
    assert.throws(() => readReport(report(entries, { invariants: bad })), /invariant/i);
  }
});
