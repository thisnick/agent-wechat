// The "Visual approval" commit status of a pull request. It passes when the PR changes
// no screenshot, or when the visual-approved label covers the exact set of changes the
// UI screenshots workflow found for the PR's head commit.
//
// The set is named by the comparison report's fingerprint, which visual-review.mjs
// writes into the UI screenshots comment. Adding the label records that fingerprint
// in a second comment; a later run whose fingerprint differs removes the label. Two
// places decide: visual-review.mjs after each comparison, and the Visual approval
// workflow (visual-approval.yml) when the label is added or removed. Both set the same
// status, on the PR's head commit. This mirrors scripts/interfaces/approval.mjs.
import { PULL_REQUEST_DAYS } from "./prune-refs.mjs";
import { matchesPaths } from "./ui-baseline.mjs";

export const APPROVAL_LABEL = "visual-approved";
export const APPROVAL_MARKER = "<!-- agent-wechat-visual-approval";
/** The first line of the UI screenshots comment: `<!-- agent-wechat-ui-review head=… fingerprint=… changes=… -->`. */
export const REVIEW_MARKER = "<!-- agent-wechat-ui-review";
export const STATUS_CONTEXT = "Visual approval";
/** The account the workflows comment as; only its comments carry markers this reads. */
export const BOT = "github-actions[bot]";
const FINGERPRINT = /^(?:[0-9a-f]{64}|none)$/;
const SHA = /^[0-9a-f]{40}$/;

/** Reads the head commit, fingerprint and change count from the UI screenshots comment. */
export function readReviewMarker(body) {
  const line = String(body ?? "").split("\n")[0];
  if (!line.startsWith(REVIEW_MARKER)) return null;
  const value = (key) => line.match(new RegExp(`\\b${key}=([^\\s>]+)`))?.[1];
  const head = value("head");
  const fingerprint = value("fingerprint");
  const changes = Number(value("changes"));
  if (!SHA.test(head ?? "") || !FINGERPRINT.test(fingerprint ?? "") || !Number.isInteger(changes) || changes < 0) return null;
  return { head, fingerprint, changes };
}

export const reviewMarker = ({ head, fingerprint, changes }) => `${REVIEW_MARKER} head=${head} fingerprint=${fingerprint} changes=${changes} -->`;

const plural = (count, word) => `${count} ${word}${count === 1 ? "" : "s"}`;

/**
 * Decides the status. `fingerprint` is null while the head commit hasn't been
 * compared. Returns `{ state, action, message }`: state is a commit status state;
 * action is `record` (store the approval), `reset` (remove the label) or `none`.
 */
export function decide({ fingerprint, changes, labeled, labelAdded, approved }) {
  if (fingerprint === null && labelAdded)
    return {
      state: "pending",
      action: "reset",
      message: `The screenshots of this commit aren't compared yet (still running or failed). Add ${APPROVAL_LABEL} again once the comment shows them.`,
    };
  if (fingerprint === null)
    return { state: "pending", action: "none", message: "The screenshots of this commit aren't compared yet (still running or failed)." };
  if (fingerprint === "none") return { state: "success", action: "none", message: "No screenshot changed; no approval needed." };
  const what = plural(changes, "screenshot change");
  if (labelAdded) return { state: "success", action: "record", message: `Approved ${what}.` };
  if (labeled && approved === fingerprint) return { state: "success", action: "none", message: `The approval covers ${what}.` };
  if (labeled)
    return { state: "failure", action: "reset", message: `Screenshots changed after approval. Review the new ${what} and add ${APPROVAL_LABEL} again.` };
  return { state: "failure", action: "none", message: `${what} wait for the ${APPROVAL_LABEL} label.` };
}

/** The workflows' comment that starts with `marker` on the pull request, or undefined. Other people's comments are never read or edited. */
export async function findComment({ github, context, issue, marker }) {
  const comments = await github.paginate(github.rest.issues.listComments, { ...context.repo, issue_number: issue, per_page: 100 });
  return comments.find((comment) => comment.user?.login === BOT && comment.body?.startsWith(marker));
}

/** Updates the comment carrying `marker`, or creates it when `create`. Returns the comment, if any. */
export async function upsertComment({ github, context, issue, marker, body, create = true }) {
  const existing = await findComment({ github, context, issue, marker });
  if (existing) return (await github.rest.issues.updateComment({ ...context.repo, comment_id: existing.id, body })).data;
  if (create) return (await github.rest.issues.createComment({ ...context.repo, issue_number: issue, body })).data;
  return undefined;
}

/**
 * Decides, updates the approval comment and label, and sets the status on `head`.
 * `fingerprint` and `changes` describe the head commit's comparison, or are null when
 * it hasn't been compared yet.
 */
export async function applyApproval({ github, context, core, pr, fingerprint, changes, labelAdded = false, sender = "unknown", targetUrl }) {
  const labeled = (pr.labels ?? []).some((label) => label.name === APPROVAL_LABEL) || labelAdded;
  const existing = await findComment({ github, context, issue: pr.number, marker: APPROVAL_MARKER });
  const approved = existing?.body.match(/fingerprint=([0-9a-f]{64}|none)/)?.[1];
  const outcome = decide({ fingerprint, changes, labeled, labelAdded, approved });
  const short = pr.head.sha.slice(0, 7);
  if (outcome.action === "record") {
    await upsertComment({
      github,
      context,
      issue: pr.number,
      marker: APPROVAL_MARKER,
      body: `${APPROVAL_MARKER} fingerprint=${fingerprint} -->\n**Screenshots approved** by @${sender}: the ${plural(changes, "change")} the UI screenshots comment shows for commit \`${short}\`. A push that changes the screenshots removes the approval.`,
    });
  } else if (outcome.action === "reset") {
    await github.rest.issues.removeLabel({ ...context.repo, issue_number: pr.number, name: APPROVAL_LABEL }).catch((error) => {
      if (error.status !== 404) throw error;
    });
    await upsertComment({
      github,
      context,
      issue: pr.number,
      marker: APPROVAL_MARKER,
      body: `${APPROVAL_MARKER} fingerprint=none -->\n**Screenshot approval reset** at commit \`${short}\`. ${outcome.message}`,
    });
  } else if (!labeled && existing && !existing.body.includes("fingerprint=none") && fingerprint && fingerprint !== "none") {
    await upsertComment({
      github,
      context,
      issue: pr.number,
      marker: APPROVAL_MARKER,
      body: `${APPROVAL_MARKER} fingerprint=none -->\n**Screenshots not approved.** The ${APPROVAL_LABEL} label was removed at commit \`${short}\`.`,
    });
  }
  await github.rest.repos.createCommitStatus({
    ...context.repo,
    sha: pr.head.sha,
    state: outcome.state,
    context: STATUS_CONTEXT,
    description: outcome.message.slice(0, 140),
    ...(targetUrl ? { target_url: targetUrl } : {}),
  });
  core.info(`${STATUS_CONTEXT}: ${outcome.state}. ${outcome.message}`);
  return outcome;
}

/** The Visual approval workflow: the label was added or removed. */
export async function onLabel({ github, context, core }) {
  const { action, label, pull_request: pr, sender } = context.payload;
  if (label?.name !== APPROVAL_LABEL) return core.info(`Not the ${APPROVAL_LABEL} label; nothing to do.`);
  // The UI screenshots run writes this comment for every compared commit, changes or not.
  const review = await findComment({ github, context, issue: pr.number, marker: REVIEW_MARKER });
  const marker = readReviewMarker(review?.body);
  let fingerprint = marker?.head === pr.head.sha ? marker.fingerprint : null;
  if (fingerprint === null) {
    // The head isn't compared. The workflow's path filter matches the whole PR, so it
    // doesn't run for a PR that changes no file it triggers on (never did, or a later
    // push reverted them), and then there is nothing to approve.
    const files = await github.paginate(github.rest.pulls.listFiles, { ...context.repo, pull_number: pr.number, per_page: 100 });
    if (!files.some((file) => matchesPaths(file.filename) || (file.previous_filename && matchesPaths(file.previous_filename)))) fingerprint = "none";
  }
  return applyApproval({
    github,
    context,
    core,
    pr,
    fingerprint,
    changes: fingerprint === marker?.fingerprint ? marker.changes : 0,
    labelAdded: action === "labeled",
    sender: sender?.login,
    targetUrl: review?.html_url,
  });
}

/** How long the comment's images are kept, for the comment footer. */
export const RETENTION = `Images are kept until ${PULL_REQUEST_DAYS} days after this pull request closes.`;
