import assert from "node:assert/strict";
import test from "node:test";
import { APPROVAL_LABEL, APPROVAL_MARKER, BOT, STATUS_CONTEXT, applyApproval, decide, onLabel, readReviewMarker, reviewMarker } from "./visual-approval.mjs";

const HEAD = "abcdef0123456789abcdef0123456789abcdef01";
const OLD = "1111111111111111111111111111111111111111";
const PRINT = "f".repeat(64);
const OTHER = "e".repeat(64);

test("the decision follows the comparison and the label", () => {
  assert.deepEqual(decide({ fingerprint: null, changes: 0, labeled: false }), {
    state: "pending",
    action: "none",
    message: "The screenshots of this commit aren't compared yet (still running or failed).",
  });
  assert.equal(
    decide({ fingerprint: null, changes: 0, labeled: true, labelAdded: true }).action,
    "reset",
    "a label added before the comparison is taken off again",
  );
  assert.equal(decide({ fingerprint: "none", changes: 0, labeled: true, approved: OTHER }).state, "success");
  assert.deepEqual(decide({ fingerprint: PRINT, changes: 3, labeled: true, labelAdded: true }), {
    state: "success",
    action: "record",
    message: "Approved 3 screenshot changes.",
  });
  assert.deepEqual(decide({ fingerprint: PRINT, changes: 1, labeled: true, approved: PRINT }), {
    state: "success",
    action: "none",
    message: "The approval covers 1 screenshot change.",
  });
  assert.equal(decide({ fingerprint: PRINT, changes: 2, labeled: true, approved: OTHER }).action, "reset");
  assert.equal(
    decide({ fingerprint: PRINT, changes: 2, labeled: true, approved: undefined }).action,
    "reset",
    "a label with no recorded approval is not an approval",
  );
  assert.deepEqual(decide({ fingerprint: PRINT, changes: 2, labeled: false }), {
    state: "failure",
    action: "none",
    message: `2 screenshot changes wait for the ${APPROVAL_LABEL} label.`,
  });
});

test("the review marker round-trips and rejects malformed values", () => {
  const marker = reviewMarker({ head: HEAD, fingerprint: PRINT, changes: 4 });
  assert.deepEqual(readReviewMarker(`${marker}\n### UI screenshots`), { head: HEAD, fingerprint: PRINT, changes: 4 });
  assert.deepEqual(readReviewMarker(reviewMarker({ head: HEAD, fingerprint: "none", changes: 0 })), { head: HEAD, fingerprint: "none", changes: 0 });
  for (const body of [
    undefined,
    "",
    "text first\n" + marker,
    marker.replace(HEAD, "xyz"),
    marker.replace(PRINT, "abc"),
    marker.replace("changes=4", "changes=-1"),
  ])
    assert.equal(readReviewMarker(body), null, String(body));
});

const bot = { login: BOT };
/** A GitHub client double with comments and changed files on PR 7. */
function fakeGitHub({ comments = [], files = ["packages/client-ui/src/main.tsx"] } = {}) {
  const calls = [];
  let nextId = 100;
  return {
    calls,
    comments,
    paginate: async (method, params) => method(params),
    rest: {
      issues: {
        listComments: () => comments,
        createComment: async ({ body }) => {
          const comment = { id: nextId++, body, user: bot, html_url: `https://github.com/o/r/pull/7#c${nextId}` };
          comments.push(comment);
          calls.push(["createComment", body]);
          return { data: comment };
        },
        updateComment: async ({ comment_id, body }) => {
          const comment = comments.find((c) => c.id === comment_id);
          comment.body = body;
          calls.push(["updateComment", body]);
          return { data: comment };
        },
        removeLabel: async ({ name }) => {
          calls.push(["removeLabel", name]);
        },
      },
      repos: {
        createCommitStatus: async (params) => {
          calls.push(["status", params]);
        },
      },
      pulls: { listFiles: () => files.map((filename) => ({ filename })) },
    },
  };
}
const context = { repo: { owner: "o", repo: "r" } };
const core = { info: () => {} };
const pr = (labels = []) => ({ number: 7, head: { sha: HEAD }, labels: labels.map((name) => ({ name })) });
const statuses = (github) => github.calls.filter(([name]) => name === "status").map(([, params]) => params);

test("adding the label records the fingerprint and passes the status", async () => {
  const github = fakeGitHub();
  const outcome = await applyApproval({
    github,
    context,
    core,
    pr: pr(),
    fingerprint: PRINT,
    changes: 2,
    labelAdded: true,
    sender: "owner",
    targetUrl: "https://x/c",
  });
  assert.equal(outcome.action, "record");
  const approval = github.comments.find((c) => c.body.startsWith(APPROVAL_MARKER));
  assert.match(approval.body, new RegExp(`fingerprint=${PRINT}`));
  assert.match(approval.body, /approved\*\* by @owner: the 2 changes the UI screenshots comment shows for commit `abcdef0`/);
  assert.deepEqual(statuses(github), [
    { owner: "o", repo: "r", sha: HEAD, state: "success", context: STATUS_CONTEXT, description: "Approved 2 screenshot changes.", target_url: "https://x/c" },
  ]);
});

test("a later comparison with other changes removes the label and fails", async () => {
  const github = fakeGitHub({ comments: [{ id: 1, user: bot, body: `${APPROVAL_MARKER} fingerprint=${OTHER} -->\nApproved.` }] });
  const outcome = await applyApproval({ github, context, core, pr: pr([APPROVAL_LABEL]), fingerprint: PRINT, changes: 1 });
  assert.equal(outcome.action, "reset");
  assert.ok(github.calls.some(([name, value]) => name === "removeLabel" && value === APPROVAL_LABEL));
  assert.match(github.comments[0].body, /fingerprint=none -->\n\*\*Screenshot approval reset\*\*/);
  assert.equal(statuses(github)[0].state, "failure");
});

test("the same changes keep the approval", async () => {
  const github = fakeGitHub({ comments: [{ id: 1, user: bot, body: `${APPROVAL_MARKER} fingerprint=${PRINT} -->\nApproved.` }] });
  const outcome = await applyApproval({ github, context, core, pr: pr([APPROVAL_LABEL]), fingerprint: PRINT, changes: 1 });
  assert.equal(outcome.state, "success");
  assert.deepEqual(
    github.calls.filter(([name]) => name !== "status"),
    [],
  );
});

test("removing the label withdraws a recorded approval", async () => {
  const github = fakeGitHub({ comments: [{ id: 1, user: bot, body: `${APPROVAL_MARKER} fingerprint=${PRINT} -->\nApproved.` }] });
  const outcome = await applyApproval({ github, context, core, pr: pr(), fingerprint: PRINT, changes: 1 });
  assert.equal(outcome.state, "failure");
  assert.match(github.comments[0].body, /fingerprint=none -->\n\*\*Screenshots not approved\.\*\*/);
});

test("the label workflow reads the comparison of the current head only", async () => {
  const review = {
    id: 2,
    user: bot,
    body: `${reviewMarker({ head: HEAD, fingerprint: PRINT, changes: 3 })}\n### UI screenshots`,
    html_url: "https://x/review",
  };
  let github = fakeGitHub({ comments: [review] });
  let outcome = await onLabel({
    github,
    core,
    context: { ...context, payload: { action: "labeled", label: { name: APPROVAL_LABEL }, pull_request: pr(), sender: { login: "owner" } } },
  });
  assert.equal(outcome.action, "record");
  assert.equal(statuses(github)[0].target_url, "https://x/review");

  // A comment for an older commit means this one isn't compared yet.
  github = fakeGitHub({ comments: [{ ...review, body: review.body.replace(HEAD, OLD) }] });
  outcome = await onLabel({
    github,
    core,
    context: { ...context, payload: { action: "labeled", label: { name: APPROVAL_LABEL }, pull_request: pr(), sender: { login: "owner" } } },
  });
  assert.deepEqual([outcome.state, outcome.action], ["pending", "reset"]);

  github = fakeGitHub({ comments: [review] });
  outcome = await onLabel({ github, core, context: { ...context, payload: { action: "labeled", label: { name: "other" }, pull_request: pr() } } });
  assert.equal(outcome, undefined);
  assert.deepEqual(github.calls, []);
});

test("a PR that touches no screenshot input needs no approval", async () => {
  const labeled = { ...context, payload: { action: "labeled", label: { name: APPROVAL_LABEL }, pull_request: pr(), sender: { login: "owner" } } };
  let github = fakeGitHub({ files: ["packages/native-client-rust/crates/wx/src/main.rs", "docs/index.md", "packages/client-ui/AGENTS.md"] });
  let outcome = await onLabel({ github, core, context: labeled });
  assert.equal(outcome.state, "success");
  assert.equal(statuses(github)[0].description, "No screenshot changed; no approval needed.");

  // A later push that reverted the UI changes leaves only an older commit's comparison.
  const older = { id: 3, user: bot, body: `${reviewMarker({ head: OLD, fingerprint: PRINT, changes: 2 })}\n### UI screenshots` };
  github = fakeGitHub({ comments: [older], files: ["docs/index.md"] });
  outcome = await onLabel({ github, core, context: labeled });
  assert.deepEqual([outcome.state, outcome.action], ["success", "none"]);

  // One that does but has no comparison yet is waiting for it.
  github = fakeGitHub({ files: ["packages/client-ui/src/main.tsx"] });
  outcome = await onLabel({ github, core, context: labeled });
  assert.deepEqual([outcome.state, outcome.action], ["pending", "reset"]);
});

test("someone else's comment carrying a marker is neither read nor edited", async () => {
  const forged = { id: 9, user: { login: "someone" }, body: `${APPROVAL_MARKER} fingerprint=${PRINT} -->\nI approve.` };
  const github = fakeGitHub({ comments: [forged] });
  const outcome = await applyApproval({ github, context, core, pr: pr([APPROVAL_LABEL]), fingerprint: PRINT, changes: 1 });
  assert.equal(outcome.action, "reset", "the forged approval does not count");
  assert.equal(forged.body, `${APPROVAL_MARKER} fingerprint=${PRINT} -->\nI approve.`);
  assert.equal(github.comments.length, 2, "the workflow wrote its own comment");
});
