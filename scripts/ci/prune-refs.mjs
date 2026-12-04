// Deletes the hidden refs that CI and agent sessions publish outside refs/heads and
// refs/tags once nothing needs them. Pull request comments show videos and
// screenshots from these refs, so deleting one breaks the images in its comment;
// the comments say how long they are kept.
//
// | Refs                                    | Deleted                                    |
// | refs/<namespace>/pr-<number>            | 30 days after pull request <number> closes |
// | refs/ui-baselines/<commit>              | 90 days after capture, except the newest   |
//
// Only the namespaces listed below are read. A ref in them whose name doesn't match
// its pattern, or whose pull request can't be found, is reported and kept. At most
// MAX_DELETIONS refs are deleted per run, oldest first; the rest wait for the next run.
//
// prune-refs.yml runs this weekly with actions/github-script and `apply` set; a manual
// run only reports what it would delete unless its `apply` input is ticked.

/**
 * Namespaces of refs that belong to one pull request, named `pr-<number>`: CI's UI
 * videos and screenshots, `pr-media` for images and videos published by hand (see
 * "Images and videos in pull requests" in AGENTS.md), and older hand-published names
 * kept so their refs are cleaned up too.
 */
export const PULL_REQUEST_NAMESPACES = ["ui-videos", "ui-screenshots", "pr-media", "demo-videos", "cli-videos", "ui-captures"];
/** Namespace of UI screenshot baselines, named by the main commit they were captured from. */
export const BASELINE_NAMESPACE = "ui-baselines";
/** Days after a pull request closes that its refs are kept. */
export const PULL_REQUEST_DAYS = 30;
/** Days after capture that a baseline is kept, unless it is the newest. */
export const BASELINE_DAYS = 90;
/** The most refs one run deletes. */
export const MAX_DELETIONS = 200;

const DAY = 24 * 60 * 60 * 1000;
const PULL = /^pr-([1-9][0-9]{0,8})$/;
const SHA = /^[0-9a-f]{40}$/;

/** What a ref is, from its full name: a pull request's, a baseline, or unknown. */
export function classify(ref) {
  const [prefix, namespace, ...rest] = ref.split("/");
  const name = rest.join("/");
  if (prefix !== "refs") return { kind: "unknown" };
  if (PULL_REQUEST_NAMESPACES.includes(namespace)) {
    const match = PULL.exec(name);
    return match ? { kind: "pull", number: Number(match[1]) } : { kind: "unknown" };
  }
  if (namespace === BASELINE_NAMESPACE) return SHA.test(name) ? { kind: "baseline" } : { kind: "unknown" };
  return { kind: "unknown" };
}

/**
 * Decides which refs to delete. `refs` are full ref names; `pulls` maps a pull request
 * number to `{ state, closedAt }`, or null when there is no such pull request;
 * `captured` maps a baseline ref to the Date it was captured, or null when unknown.
 * Returns `remove` (oldest first) and `keep`, each `{ ref, reason }`.
 */
export function plan({ refs, pulls, captured, now }) {
  const remove = [];
  const keep = [];
  const age = (date) => Math.floor((now - date) / DAY);
  const baselines = refs.filter((ref) => classify(ref).kind === "baseline" && captured.get(ref));
  const newest = baselines.reduce((best, ref) => (!best || captured.get(ref) > captured.get(best) ? ref : best), null);
  for (const ref of refs) {
    const what = classify(ref);
    if (what.kind === "pull") {
      const pull = pulls.get(what.number);
      if (!pull) keep.push({ ref, reason: `no pull request #${what.number} found` });
      else if (pull.state !== "closed" || !pull.closedAt) keep.push({ ref, reason: `pull request #${what.number} is open` });
      else if (now - pull.closedAt < PULL_REQUEST_DAYS * DAY) keep.push({ ref, reason: `pull request #${what.number} closed ${age(pull.closedAt)} days ago` });
      else remove.push({ ref, reason: `pull request #${what.number} closed ${age(pull.closedAt)} days ago`, since: pull.closedAt });
    } else if (what.kind === "baseline") {
      const date = captured.get(ref);
      if (!date) keep.push({ ref, reason: "capture date unknown" });
      else if (ref === newest) keep.push({ ref, reason: "newest baseline" });
      else if (now - date < BASELINE_DAYS * DAY) keep.push({ ref, reason: `captured ${age(date)} days ago` });
      else remove.push({ ref, reason: `captured ${age(date)} days ago`, since: date });
    } else {
      keep.push({ ref, reason: "name does not match its namespace" });
    }
  }
  remove.sort((a, b) => a.since - b.since);
  return { remove: remove.map(({ ref, reason }) => ({ ref, reason })), keep };
}

const status = (error) => error?.status ?? error?.response?.status;

/** The pull request's state and close time, or null when there is none with that number. */
async function pullRequest({ github, context, number }) {
  try {
    const { data } = await github.rest.pulls.get({ ...context.repo, pull_number: number });
    return { state: data.state, closedAt: data.closed_at ? new Date(data.closed_at) : null };
  } catch (error) {
    if (status(error) === 404) return null;
    throw error;
  }
}

/** When a baseline ref's commit was made, or null if it doesn't point at a commit GitHub can read. */
async function captureDate({ github, context, object }) {
  if (object?.type !== "commit") return null;
  let data;
  try {
    ({ data } = await github.rest.git.getCommit({ ...context.repo, commit_sha: object.sha }));
  } catch (error) {
    if ([404, 422].includes(status(error))) return null;
    throw error;
  }
  const date = new Date(data.committer?.date ?? data.author?.date ?? NaN);
  return Number.isNaN(date.valueOf()) ? null : date;
}

/** Lists the refs, decides, reports every decision and, with `apply`, deletes. */
export async function prune({ github, context, core, apply = false, now = new Date() }) {
  const found = [];
  for (const namespace of [...PULL_REQUEST_NAMESPACES, BASELINE_NAMESPACE]) {
    const refs = await github.paginate(github.rest.git.listMatchingRefs, { ...context.repo, ref: namespace, per_page: 100 });
    // A prefix match also returns refs/<namespace>-other/...; keep only this namespace.
    found.push(...refs.filter((item) => item.ref.startsWith(`refs/${namespace}/`)));
  }
  const pulls = new Map();
  const captured = new Map();
  for (const item of found) {
    const what = classify(item.ref);
    if (what.kind === "pull" && !pulls.has(what.number)) pulls.set(what.number, await pullRequest({ github, context, number: what.number }));
    if (what.kind === "baseline") captured.set(item.ref, await captureDate({ github, context, object: item.object }));
  }
  const { remove, keep } = plan({ refs: found.map((item) => item.ref), pulls, captured, now });
  for (const { ref, reason } of keep) core.info(`keep    ${ref}: ${reason}`);
  const selected = remove.slice(0, MAX_DELETIONS);
  for (const { ref, reason } of remove.slice(MAX_DELETIONS)) core.info(`later   ${ref}: ${reason} (over this run's limit of ${MAX_DELETIONS})`);
  let failed = 0;
  for (const { ref, reason } of selected) {
    if (!apply) {
      core.info(`would delete ${ref}: ${reason}`);
      continue;
    }
    try {
      await github.rest.git.deleteRef({ ...context.repo, ref: ref.slice("refs/".length) });
      core.info(`deleted ${ref}: ${reason}`);
    } catch (error) {
      failed += 1;
      core.warning(`Could not delete ${ref}: ${error.message}`);
    }
  }
  const verb = apply ? "Deleted" : "Would delete";
  core.info(
    `${verb} ${selected.length - failed} of ${found.length} hidden refs; kept ${keep.length}${remove.length > selected.length ? `; ${remove.length - selected.length} wait for the next run` : ""}.`,
  );
  if (failed) core.setFailed(`${failed} refs could not be deleted.`);
  return { removed: apply ? selected.length - failed : 0, planned: remove.length, kept: keep.length, failed };
}
