#!/usr/bin/env node
// The "Interface approval" check. It passes when the PR leaves interfaces/ unchanged, or
// when the interfaces-approved label covers the current listings. Adding the label records
// the listings' tree hash; a later push that changes the listings removes the label.
import { execFileSync } from "node:child_process";
import { appendFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { api, findComment, pullRequestEvent, removeLabel, upsertComment } from "./github.mjs";
import { APPROVAL_LABEL, root } from "./review.mjs";

export const APPROVAL_MARKER = "<!-- agent-wechat-interfaces-approval";
/** Only this workflow's own comment is the record: anyone can post a comment with the marker. */
export const BOT = "github-actions[bot]";
/** How long a run that finds the label without a recorded approval waits for the run that records it. */
export const RECORD_WAIT_SECONDS = 180;
/**
 * A label added longer ago than this whose approval isn't recorded is not waiting for its
 * record run: it was never recorded (an older label, or a failed write), so it resets as before.
 */
export const RECENT_LABEL_MINUTES = 15;
/** What the check does after deciding. */
export const ACTION = Object.freeze({ none: "none", record: "record", reset: "reset", wait: "wait" });

/**
 * `canRecord` is false when this run's token can't write the record (a fork's PR). Such a PR
 * never gets a record, so waiting for one would only delay the failure. `recentLabel` is false
 * when the label was added more than RECENT_LABEL_MINUTES ago.
 */
export function decide({ changed, labeled, approvedTree, currentTree, labelAdded, canRecord = true, recentLabel = true }) {
  // An added label is recorded even when no listing changed yet, so a later push that
  // changes them resets it at once.
  if (labelAdded) return { pass: true, action: ACTION.record, message: `Approved interface listings ${currentTree.slice(0, 12)}.` };
  if (!changed) return { pass: true, action: ACTION.none, message: "No interface listing changed; no approval needed." };
  if (labeled && approvedTree === currentTree)
    return { pass: true, action: ACTION.none, message: `Approval covers the current listings ${currentTree.slice(0, 12)}.` };
  // The label is on the PR but no approval is recorded: the run for the label event
  // hasn't written it yet. Wait for it rather than removing the owner's label (#1122).
  // Recording the current listings here instead could approve a push that landed
  // after the label.
  if (labeled && approvedTree === undefined && canRecord && recentLabel)
    return { pass: false, action: ACTION.wait, message: `The ${APPROVAL_LABEL} label has no recorded approval yet.` };
  if (labeled)
    return {
      pass: false,
      action: ACTION.reset,
      message: `The listings changed after approval (approved ${approvedTree?.slice(0, 12) ?? "unknown"}, now ${currentTree.slice(0, 12)}). Review the new diff and add the ${APPROVAL_LABEL} label again.`,
    };
  return { pass: false, action: ACTION.none, message: `Interface listings changed. Waiting for the ${APPROVAL_LABEL} label.` };
}

/** The outcome when no approval was recorded within the wait: fail, and leave the label for the owner. */
export function unrecorded(seconds = RECORD_WAIT_SECONDS) {
  return {
    pass: false,
    action: ACTION.none,
    message: `No approval was recorded for the ${APPROVAL_LABEL} label within ${seconds} s. Remove the label and add it again.`,
  };
}

/**
 * Evaluates again every `interval` ms while the outcome is to wait, until `seconds` have passed.
 * `evaluate()` returns `{ outcome, error }`; `error` is set when the record couldn't be read.
 */
export async function awaitRecord({ first, evaluate, sleep, now, seconds = RECORD_WAIT_SECONDS, interval = 5000, log = () => {} }) {
  let { outcome, error } = first;
  const deadline = now() + seconds * 1000;
  while (outcome.action === ACTION.wait && now() + interval <= deadline) {
    log(`${outcome.message} Waiting for the run that records it.`);
    await sleep(interval);
    ({ outcome, error } = await evaluate());
  }
  if (outcome.action !== ACTION.wait) return outcome;
  if (error) return { pass: false, action: ACTION.none, message: `Could not read the recorded approval: ${error.message}` };
  return unrecorded(seconds);
}

/**
 * Whether a run that found the label gone may mark the record "not approved". It may not when
 * the label is back, or when the record was written after this run started: removing the label
 * and adding it again records a fresh approval that this run must not overwrite.
 */
export function mayMarkUnapproved({ labelBack, latest, started }) {
  if (labelBack || !latest || latest.body.includes("tree=none")) return false;
  return Date.parse(latest.updated_at) < started;
}

/** When the approval label was last added to the PR, from its issue events (listed oldest first). */
async function latestLabeledAt(issue) {
  let latest;
  for (let page = 1; page <= 10; page += 1) {
    const events = await api(`/issues/${issue}/events?per_page=100&page=${page}`);
    for (const item of events) if (item.event === "labeled" && item.label?.name === APPROVAL_LABEL) latest = item.created_at;
    if (events.length < 100) break;
  }
  return latest;
}

const tree = (ref) => {
  try {
    return execFileSync("git", ["rev-parse", `${ref}:interfaces`], { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
  } catch {
    return null;
  }
};

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const event = pullRequestEvent();
  const pr = event.pull_request;
  const baseRef = process.env.BASE_REF ?? `origin/${pr.base.ref}`;
  const mergeBase = execFileSync("git", ["merge-base", baseRef, "HEAD"], { cwd: root, encoding: "utf8" }).trim();
  const currentTree = tree("HEAD");
  const changed = tree(mergeBase) !== currentTree;
  const started = Date.now();
  // The labels now, not when the event fired: a run can start long after its event.
  const liveLabeled = () => api(`/issues/${pr.number}/labels?per_page=100`).then((labels) => labels.some((label) => label.name === APPROVAL_LABEL));
  const labeled = await liveLabeled().catch(() => pr.labels.some((label) => label.name === APPROVAL_LABEL));
  const labelAdded = event.action === "labeled" && event.label?.name === APPROVAL_LABEL;
  const canRecord = pr.head.repo?.full_name === pr.base.repo.full_name;
  let recentLabel;
  const labelIsRecent = async () => {
    if (recentLabel === undefined) {
      recentLabel = await latestLabeledAt(pr.number)
        .then((at) => at !== undefined && started - Date.parse(at) < RECENT_LABEL_MINUTES * 60_000)
        .catch(() => true);
    }
    return recentLabel;
  };
  let existing;
  const evaluate = async () => {
    if (!changed && !labelAdded) return { outcome: decide({ changed }) };
    let error;
    try {
      existing = await findComment(APPROVAL_MARKER, { issue: pr.number, author: BOT });
    } catch (caught) {
      error = caught;
    }
    // A failed read isn't a missing record: read again instead of resetting the label.
    if (error && labeled && !labelAdded)
      return { outcome: { pass: false, action: ACTION.wait, message: `Could not read the recorded approval: ${error.message}` }, error };
    const approvedTree = existing?.body.match(/tree=([0-9a-f]+)/)?.[1];
    const recent = labeled && !labelAdded && approvedTree === undefined ? await labelIsRecent() : true;
    return { outcome: decide({ changed, labeled, approvedTree, currentTree, labelAdded, canRecord, recentLabel: recent }), error };
  };
  let outcome = await awaitRecord({
    first: await evaluate(),
    evaluate,
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    now: Date.now,
    log: console.log,
  });
  const short = pr.head.sha.slice(0, 7);
  try {
    if (outcome.action === ACTION.record) {
      // The record run can't be cancelled, so the label may already be gone again.
      const stillLabeled = await liveLabeled().catch(() => true);
      if (stillLabeled) {
        await upsertComment({
          issue: pr.number,
          marker: APPROVAL_MARKER,
          author: BOT,
          body: `${APPROVAL_MARKER} tree=${currentTree} -->\n**Interface listings approved** by @${event.sender?.login ?? "unknown"} at commit \`${short}\` (listings tree \`${currentTree.slice(0, 12)}\`). A push that changes the listings removes the approval.`,
        });
      } else {
        outcome = { pass: false, action: ACTION.none, message: `The ${APPROVAL_LABEL} label was removed before its approval was recorded.` };
        await upsertComment({
          issue: pr.number,
          marker: APPROVAL_MARKER,
          author: BOT,
          body: `${APPROVAL_MARKER} tree=none -->\n**Interface listings not approved.** The ${APPROVAL_LABEL} label was removed at commit \`${short}\`.`,
        });
      }
    } else if (outcome.action === ACTION.reset) {
      await removeLabel(pr.number, APPROVAL_LABEL);
      await upsertComment({
        issue: pr.number,
        marker: APPROVAL_MARKER,
        author: BOT,
        body: `${APPROVAL_MARKER} tree=none -->\n**Interface approval reset** at commit \`${short}\`. ${outcome.message}`,
      });
    } else if (
      changed &&
      !labeled &&
      existing &&
      mayMarkUnapproved({
        labelBack: await liveLabeled().catch(() => true),
        latest: await findComment(APPROVAL_MARKER, { issue: pr.number, author: BOT }),
        started,
      })
    ) {
      await upsertComment({
        issue: pr.number,
        marker: APPROVAL_MARKER,
        author: BOT,
        body: `${APPROVAL_MARKER} tree=none -->\n**Interface listings not approved.** The ${APPROVAL_LABEL} label was removed at commit \`${short}\`.`,
      });
    }
  } catch (error) {
    // Fork PRs get a read-only token; the check result still enforces approval.
    console.warn(`Could not update the PR: ${error.message}`);
  }
  console.log(outcome.message);
  if (process.env.GITHUB_STEP_SUMMARY) await appendFile(process.env.GITHUB_STEP_SUMMARY, `${outcome.message}\n`);
  if (!outcome.pass) process.exitCode = 1;
}
