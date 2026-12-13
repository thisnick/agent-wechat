// Publishes what the UI screenshots workflow compared, in place of a hosted visual
// review service. ui-screenshots.yml runs it with actions/github-script in its review
// job, after the scenes job captured the screenshots and ran
// packages/client-ui/scripts/compare-screenshots.mjs.
//
// For a pull request, publishReview commits the changed screenshots under
// refs/ui-screenshots/pr-<number> as three commits: the old images (changed and
// removed), then the new images on top of them (changed and added), so GitHub's commit
// view shows each change as an image diff, then the zoomed crops, diff images and the
// report. It updates one PR comment that shows the crops, and sets the Visual approval
// status (visual-approval.mjs). The comment is written for every compared commit, also
// when nothing changed, so the approval can tell "compared" from "not yet compared".
//
// For a push to main, publishBaseline commits every screenshot, with a README that
// shows them by scene, under refs/ui-baselines/<commit>; pull requests are compared
// with it (ui-baseline.mjs).
//
// The files are pushed with git in one push, not uploaded one API call at a time:
// a baseline has hundreds of files, and content-creating API calls are rate limited.
// Refs outside refs/heads aren't branches and plain clones don't fetch them;
// prune-refs.mjs deletes them later. Like ui-videos-comment.mjs, this runs only for
// branches of this repository, whose authors can already push to it.
import { execFileSync } from "node:child_process";
import { lstat, readFile, readdir } from "node:fs/promises";
import { join } from "node:path";
import { plain } from "./ui-videos-comment.mjs";
import { APPROVAL_LABEL, RETENTION, REVIEW_MARKER, applyApproval, reviewMarker, upsertComment } from "./visual-approval.mjs";

export const REF_PREFIX = "refs/ui-screenshots/pr-";
export const BASELINE_PREFIX = "refs/ui-baselines/";
/** A screenshot name: scene, viewport and an optional language (as compare-screenshots.mjs writes them). */
export const NAME = /^[a-z0-9]+(?:-[a-z0-9]+)*@[a-z]+(?:@[A-Za-z]{2,3}(?:-[A-Za-z0-9]{2,8})*)?$/;
const SHA = /^[0-9a-f]{40}$/;
const HASH = /^[0-9a-f]{64}$/;
const FINGERPRINT = /^(?:[0-9a-f]{64}|none)$/;
const STATUSES = ["changed", "added", "removed", "unchanged"];
const SLUG = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const MAX_ENTRIES = 2000;
const MAX_DUPLICATES = 500;
const MAX_INVARIANT_RULES = 50;
const MAX_FILE = 20 * 1024 * 1024;
const PNG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
/** How many changed screenshots the comment shows with images, how many of them open, and how many other names it lists. */
const SHOWN = 40;
const OPEN = 10;
const LISTED = 60;
/** GitHub rejects comments over 65536 characters. */
const COMMENT_LIMIT = 60000;
const DISPLAY_WIDTH = 880;
const IDENTITY = { name: "github-actions[bot]", email: "41898282+github-actions[bot]@users.noreply.github.com" };

const size = (value) => Number.isInteger(value?.width) && Number.isInteger(value?.height) && value.width > 0 && value.height > 0;

/** Checks a report from compare-screenshots.mjs and returns it with plain-text descriptions. */
export function readReport(value) {
  if (value?.version !== 1 || !Array.isArray(value.entries) || value.entries.length > MAX_ENTRIES) throw new Error("Invalid screenshot report");
  if (!FINGERPRINT.test(value.fingerprint ?? "")) throw new Error("Invalid report fingerprint");
  const base = { sha: value.base?.sha ?? null, source: value.base?.source ?? null };
  if ((base.sha !== null && !SHA.test(base.sha)) || ![null, "baseline", "captured"].includes(base.source)) throw new Error("Invalid report base");
  const head = { sha: value.head?.sha ?? null };
  if (head.sha !== null && !SHA.test(head.sha)) throw new Error("Invalid report head");
  const names = new Set();
  const entries = value.entries.map((raw) => {
    if (!NAME.test(raw?.name ?? "") || names.has(raw.name)) throw new Error("Invalid screenshot name");
    names.add(raw.name);
    if (!STATUSES.includes(raw.status)) throw new Error(`Invalid status for ${raw.name}`);
    const needsBefore = raw.status !== "added";
    const needsAfter = raw.status !== "removed";
    if (needsBefore !== HASH.test(raw.before ?? "") || needsAfter !== HASH.test(raw.after ?? "")) throw new Error(`Invalid hashes for ${raw.name}`);
    const entry = {
      name: raw.name,
      scene: raw.name.split("@")[0],
      description: plain(raw.description),
      status: raw.status,
      before: raw.before ?? null,
      after: raw.after ?? null,
    };
    if (raw.status === "changed") {
      if (!Number.isInteger(raw.diffPixels) || raw.diffPixels <= 0 || typeof raw.ratio !== "number" || !(raw.ratio > 0 && raw.ratio <= 1))
        throw new Error(`Invalid counts for ${raw.name}`);
      if (!size(raw.cropImage)) throw new Error(`Invalid crop for ${raw.name}`);
      Object.assign(entry, {
        diffPixels: raw.diffPixels,
        ratio: raw.ratio,
        cropImage: { width: raw.cropImage.width, height: raw.cropImage.height },
        resized: Boolean(raw.resized),
      });
    }
    return entry;
  });
  const duplicates = readDuplicates(value.duplicates ?? [], names);
  const invariants = readInvariants(value.invariants);
  const count = (status) => entries.filter((entry) => entry.status === status).length;
  const counts = Object.fromEntries(STATUSES.map((status) => [status, count(status)]));
  if (STATUSES.some((status) => value.counts?.[status] !== counts[status])) throw new Error("Report counts do not match its entries");
  if ((value.fingerprint === "none") !== (counts.changed + counts.added + counts.removed === 0))
    throw new Error("Report fingerprint does not match its entries");
  return { base, head, counts, fingerprint: value.fingerprint, entries, duplicates, invariants };
}

const nonNegInt = (value) => Number.isInteger(value) && value >= 0;

/** Validates the optional `invariants` summary written by compare-screenshots.mjs. */
function readInvariants(value) {
  if (value == null) return null;
  if (typeof value !== "object" || !Array.isArray(value.rules) || value.rules.length > MAX_INVARIANT_RULES) {
    throw new Error("Invalid invariants report");
  }
  if (![value.scenes, value.total, value.passed, value.failed, value.skipped].every(nonNegInt)) {
    throw new Error("Invalid invariant counts");
  }
  const seen = new Set();
  const rules = value.rules.map((raw) => {
    if (typeof raw?.id !== "string" || !SLUG.test(raw.id) || seen.has(raw.id)) throw new Error("Invalid invariant rule");
    seen.add(raw.id);
    if (![raw.checked, raw.passed, raw.failed, raw.skipped].every(nonNegInt) || raw.checked !== raw.passed + raw.failed) {
      throw new Error(`Invalid counts for invariant rule ${raw.id}`);
    }
    const skippedScenes = raw.skippedScenes ?? [];
    if (
      !Array.isArray(skippedScenes) ||
      skippedScenes.length > MAX_ENTRIES ||
      skippedScenes.some((name) => typeof name !== "string" || !SLUG.test(name)) ||
      new Set(skippedScenes).size !== skippedScenes.length
    ) {
      throw new Error(`Invalid skippedScenes for invariant rule ${raw.id}`);
    }
    return {
      id: raw.id,
      scope: plain(raw.scope),
      checked: raw.checked,
      passed: raw.passed,
      failed: raw.failed,
      skipped: raw.skipped,
      skippedScenes,
    };
  });
  const sum = (field) => rules.reduce((acc, rule) => acc + rule[field], 0);
  if (value.total !== value.passed + value.failed || sum("passed") !== value.passed || sum("failed") !== value.failed || sum("skipped") !== value.skipped) {
    throw new Error("Invariant summary counts do not match rules");
  }
  return { scenes: value.scenes, total: value.total, passed: value.passed, failed: value.failed, skipped: value.skipped, rules };
}

/** Compact Markdown summary line + collapsible rule table for PR comments (failures stay in CI logs). */
function invariantLines(invariants, runUrl) {
  if (!invariants?.rules.length) return [];
  const { scenes, passed, failed, skipped, rules } = invariants;
  const skippedNote = skipped ? ` · ${skipped} skipped` : "";
  const headline = failed
    ? `**Invariants: ${failed} failed** · ${passed} passed across ${plural(scenes, "scene")} (details in [workflow run](${runUrl})).`
    : `**Invariants: ${plural(rules.length, "rule")} · ${plural(passed, "check")} passed** across ${plural(scenes, "scene")}${skippedNote}.`;
  const formatSkipped = (rule) => {
    if (!rule.skipped) return "0";
    if (!rule.skippedScenes.length) return String(rule.skipped);
    const shown = rule.skippedScenes
      .slice(0, 4)
      .map((name) => `\`${name}\``)
      .join(", ");
    const suffix = rule.skippedScenes.length > 4 ? ", …" : "";
    return `${rule.skipped} (${shown}${suffix})`;
  };
  const cell = (text) => String(text).replace(/\|/g, "\\|");
  const header = failed ? "| Rule | Scope | Passed | Failed | Skipped |" : "| Rule | Scope | Checked | Skipped |";
  const align = failed ? "| --- | --- | ---: | ---: | ---: |" : "| --- | --- | ---: | ---: |";
  const rows = rules.map((rule) =>
    failed
      ? `| \`${rule.id}\` | ${cell(rule.scope)} | ${rule.passed} | ${rule.failed} | ${formatSkipped(rule)} |`
      : `| \`${rule.id}\` | ${cell(rule.scope)} | ${rule.checked} | ${formatSkipped(rule)} |`,
  );
  return [
    headline,
    "",
    "<details>",
    `<summary>Invariant summary (${plural(rules.length, "rule")}, ${failed ? `${failed} failed` : "all passing"})</summary>`,
    "",
    header,
    align,
    ...rows,
    "",
    "</details>",
    "",
  ];
}

/** Checks the report's possible duplicates: groups of `{ scene, like, shots: [{ name, of, ratio }] }`. */
function readDuplicates(value, names) {
  if (!Array.isArray(value) || value.length > MAX_DUPLICATES) throw new Error("Invalid duplicates");
  const scene = (name) => name.split("@")[0];
  return value.map((group) => {
    if (!Array.isArray(group?.shots) || !group.shots.length || group.shots.length > 50) throw new Error("Invalid duplicate group");
    const shots = group.shots.map((shot) => {
      if (!names.has(shot?.name) || !names.has(shot?.of) || typeof shot.ratio !== "number" || !(shot.ratio >= 0 && shot.ratio <= 1))
        throw new Error("Invalid duplicate");
      return { name: shot.name, of: shot.of, ratio: shot.ratio };
    });
    if (shots.some((shot) => scene(shot.name) !== group.scene || scene(shot.of) !== group.like) || group.scene === group.like)
      throw new Error("Invalid duplicate group");
    return { scene: group.scene, like: group.like, shots };
  });
}

/** "at desktop and desktop·zh-CN (0.03–0.12% of pixels differ)", as compare-screenshots.mjs words it. */
export function describeGroup(group) {
  const variants = group.shots.map((shot) => shot.name.split("@").slice(1).join("·")).sort();
  const where = variants.length > 1 ? `${variants.slice(0, -1).join(", ")} and ${variants.at(-1)}` : variants[0];
  const pct = (value) => (value === 0 ? "0" : (value * 100).toFixed(2));
  const ratios = group.shots.map((shot) => shot.ratio);
  const [low, high] = [pct(Math.min(...ratios)), pct(Math.max(...ratios))];
  return `at ${where} (${high === "0" ? "identical" : `${low === high ? low : `${low}–${high}`}% of pixels differ`})`;
}

/** Markdown lines listing possible duplicates, or none. */
function duplicateLines(duplicates, intro) {
  if (!duplicates.length) return [];
  return [intro, "", ...duplicates.map((group) => `- \`${group.scene}\` looks like \`${group.like}\` ${describeGroup(group)}.`), ""];
}

/** The files each entry needs in the review folder, relative to it. */
export function filesFor(entry) {
  const files = [];
  if (entry.status === "changed" || entry.status === "removed") files.push(`before/${entry.name}.png`);
  if (entry.status === "changed" || entry.status === "added") files.push(`after/${entry.name}.png`);
  if (entry.status === "changed") files.push(`crop/${entry.name}.png`);
  if (entry.status === "changed" && !entry.resized) files.push(`diff/${entry.name}.png`);
  return files;
}

async function checkPng(path) {
  const stat = await lstat(path).catch(() => null);
  if (!stat?.isFile() || stat.size === 0 || stat.size > MAX_FILE) throw new Error(`Missing or invalid file ${path}`);
  const head = Buffer.alloc(PNG.length);
  const bytes = await readFile(path);
  bytes.copy(head, 0, 0, PNG.length);
  if (!head.equals(PNG)) throw new Error(`${path} is not a PNG`);
}

/** Reads and checks the review folder compare-screenshots.mjs wrote. */
export async function readReview(dir) {
  const report = readReport(JSON.parse(await readFile(join(dir, "report.json"), "utf8")));
  for (const entry of report.entries) for (const file of filesFor(entry)) await checkPng(join(dir, file));
  return report;
}

/** Git plumbing in `cwd`: writes objects, builds trees and commits, and pushes refs. */
export function makeGit(cwd) {
  const env = {
    ...process.env,
    GIT_AUTHOR_NAME: IDENTITY.name,
    GIT_AUTHOR_EMAIL: IDENTITY.email,
    GIT_COMMITTER_NAME: IDENTITY.name,
    GIT_COMMITTER_EMAIL: IDENTITY.email,
  };
  const run = (args, input) =>
    execFileSync("git", args, { cwd, env, input, encoding: "utf8", stdio: ["pipe", "pipe", "inherit"], maxBuffer: 64 * 1024 * 1024 }).trim();
  return {
    run,
    blob: (path) => run(["hash-object", "-w", "--", path]),
    blobOf: (text) => run(["hash-object", "-w", "--stdin"], text),
    /** `entries`: `{ name, sha, tree }`, a blob unless `tree` is set. */
    tree: (entries) =>
      run(
        ["mktree"],
        entries.map(({ name, sha, tree }) => `${tree ? "040000 tree" : "100644 blob"} ${sha}\t${name}`).join("\n") + (entries.length ? "\n" : ""),
      ),
    commit: (tree, parents, message) => run(["commit-tree", tree, ...parents.flatMap((parent) => ["-p", parent]), "-m", message]),
    // Push negotiation only helps branch pushes and logs a failure for these parentless commits.
    push: (sha, ref) => run(["-c", "push.negotiate=false", "push", "--quiet", "--force", "origin", `${sha}:${ref}`]),
    remove: (ref) => run(["-c", "push.negotiate=false", "push", "--quiet", "origin", "--delete", ref]),
  };
}

/**
 * Commits a pull request's review: old images, new images on top, then crops, diffs
 * and the report. Returns the three commits.
 */
export function buildReviewCommits({ git, dir, report, number }) {
  const changes = report.entries.filter((entry) => entry.status !== "unchanged");
  const blobs = (folder, list) => list.map((entry) => ({ name: `${entry.name}.png`, sha: git.blob(join(dir, folder, `${entry.name}.png`)) }));
  const old = blobs(
    "before",
    changes.filter((entry) => entry.status !== "added"),
  );
  const now = blobs(
    "after",
    changes.filter((entry) => entry.status !== "removed"),
  );
  const before = git.commit(git.tree(old), [], `Screenshots before #${number}${report.base.sha ? ` (${report.base.sha.slice(0, 7)})` : ""}`);
  const after = git.commit(git.tree(now), [before], `Screenshots of #${number}${report.head.sha ? ` at ${report.head.sha.slice(0, 7)}` : ""}`);
  const changed = changes.filter((entry) => entry.status === "changed");
  const extras = [...now];
  const crops = blobs("crop", changed);
  if (crops.length) extras.push({ name: "crop", sha: git.tree(crops), tree: true });
  const diffs = blobs(
    "diff",
    changed.filter((entry) => !entry.resized),
  );
  if (diffs.length) extras.push({ name: "diff", sha: git.tree(diffs), tree: true });
  extras.push({ name: "report.json", sha: git.blob(join(dir, "report.json")) });
  const review = git.commit(git.tree(extras), [after], `Screenshot crops and report for #${number}`);
  return { before, after, review };
}

const percent = (ratio) => `${(ratio * 100).toFixed(ratio < 0.001 ? 3 : 2)}%`;
const width = (image) => Math.min(image.width, DISPLAY_WIDTH);
const plural = (count, word) => `${count} ${word}${count === 1 ? "" : "s"}`;

/**
 * The PR comment. `urls` has `before(name)`, `after(name)`, `crop(name)`, `diff(name)`
 * and `diffView`, or is null when nothing changed.
 */
export function commentBody({ report, urls, runUrl, shown = SHOWN, listed = LISTED }) {
  const { changed, added, removed, unchanged } = report.counts;
  const changes = changed + added + removed;
  const head = report.head.sha ? `\`${report.head.sha.slice(0, 7)}\`` : "this PR";
  const base = report.base.sha ? `\`${report.base.sha.slice(0, 7)}\`` : "its base";
  const source = report.base.source === "captured" ? "captured in this run" : "stored main baseline";
  const lines = [reviewMarker({ head: report.head.sha, fingerprint: report.fingerprint, changes }), "### UI screenshots", ""];
  const footer = ["", `<sub>${RETENTION} [Workflow run](${runUrl}).</sub>`];
  const invariants = invariantLines(report.invariants, runUrl);
  if (!changes) {
    lines.push(
      `No screenshot changed: ${unchanged} compared at ${head} with ${base} (${source}).`,
      ...(invariants.length ? ["", ...invariants.slice(0, -1)] : []),
      ...footer,
    );
    return `${lines.join("\n")}\n`;
  }
  lines.push(
    `**${changed} changed · ${added} added · ${removed} removed** · ${unchanged} unchanged, comparing ${head} with ${base} (${source}).`,
    "",
    ...invariants,
    `Each changed screenshot shows the changed area zoomed: before, after, and the changed pixels in red and blue. ` +
      `[Open them in GitHub's image diff](${urls.diffView}) for 2-up, swipe and onion skin. ` +
      `To approve these changes, add the \`${APPROVAL_LABEL}\` label; a later push that changes the screenshots removes it.`,
    "",
  );
  const entries = (status) => report.entries.filter((entry) => entry.status === status);
  /** Up to `listed` linked names, then a count of the rest. */
  const names = (list, link) => {
    if (!listed) return plural(list.length, "screenshot");
    const shownNames = list
      .slice(0, listed)
      .map((entry) => `[\`${entry.name}\`](${link(entry.name)})`)
      .join(", ");
    return list.length > listed ? `${shownNames}, and ${list.length - listed} more` : shownNames;
  };
  const changedEntries = entries("changed").sort((a, b) => b.diffPixels - a.diffPixels);
  if (changedEntries.length) {
    lines.push("#### Changed", "");
    changedEntries.slice(0, shown).forEach((entry, index) => {
      lines.push(
        `<details${index < OPEN ? " open" : ""}>`,
        `<summary><code>${entry.name}</code>: ${entry.resized ? "size changed" : `${plural(entry.diffPixels, "pixel")} (${percent(entry.ratio)})`}</summary>`,
        "",
      );
      if (entry.description) lines.push(entry.description, "");
      lines.push(
        `<a href="${urls.crop(entry.name)}"><img src="${urls.crop(entry.name)}" alt="${entry.name}: before, after${entry.resized ? "" : " and changed pixels"}" width="${width(entry.cropImage)}"></a>`,
        "",
        [`[Before](${urls.before(entry.name)})`, `[After](${urls.after(entry.name)})`, ...(entry.resized ? [] : [`[Diff](${urls.diff(entry.name)})`])].join(
          " · ",
        ),
        "",
        "</details>",
        "",
      );
    });
    const rest = changedEntries.slice(shown);
    if (rest.length) lines.push(`Also changed: ${names(rest, urls.after)}.`, "");
  }
  const addedEntries = entries("added");
  if (addedEntries.length) {
    lines.push("#### Added", "");
    addedEntries.slice(0, shown).forEach((entry) => {
      lines.push(
        `<details>`,
        `<summary><code>${entry.name}</code>${entry.description ? `: ${entry.description}` : ""}</summary>`,
        "",
        `<a href="${urls.after(entry.name)}"><img src="${urls.after(entry.name)}" alt="${entry.name}" width="480"></a>`,
        "",
        "</details>",
        "",
      );
    });
    const rest = addedEntries.slice(shown);
    if (rest.length) lines.push(`Also added: ${names(rest, urls.after)}.`, "");
  }
  const removedEntries = entries("removed");
  if (removedEntries.length) {
    lines.push("#### Removed", "", `${names(removedEntries, urls.before)}.`, "");
  }
  lines.push(
    ...duplicateLines(
      report.duplicates,
      "#### Possible duplicates\n\nThese new or changed screenshots look like another scene's, at most 1% of their pixels apart. " +
        'If one of these scenes only checks behavior, give it `coveredBy: "<scene>"` so it runs its checks without a screenshot (packages/client-ui/README.md).',
    ),
  );
  lines.push(...footer);
  const body = `${lines.join("\n")}\n`;
  if (body.length <= COMMENT_LIMIT) return body;
  if (shown > 0) return commentBody({ report, urls, runUrl, shown: Math.floor(shown / 2), listed });
  if (listed > 0) return commentBody({ report, urls, runUrl, shown: 0, listed: Math.floor(listed / 2) });
  return body;
}

/** Raw file and commit page addresses for a pull request's review commits. */
export function reviewUrls({ repository, commits }) {
  const raw = (sha, path) => `https://raw.githubusercontent.com/${repository}/${sha}/${path.split("/").map(encodeURIComponent).join("/")}`;
  return {
    before: (name) => raw(commits.before, `${name}.png`),
    after: (name) => raw(commits.after, `${name}.png`),
    crop: (name) => raw(commits.review, `crop/${name}.png`),
    diff: (name) => raw(commits.review, `diff/${name}.png`),
    diffView: `https://github.com/${repository}/commit/${commits.after}`,
  };
}

/** Publishes a pull request's review, updates its comment and sets the Visual approval status. */
export async function publishReview({ github, context, core, dir, runUrl, cwd = process.env.GITHUB_WORKSPACE }) {
  const pr = context.payload.pull_request;
  const repository = `${context.repo.owner}/${context.repo.repo}`;
  if (pr?.head?.repo?.full_name !== repository) return core.info("Not a branch of this repository; nothing published.");
  const { data: current } = await github.rest.pulls.get({ ...context.repo, pull_number: pr.number });
  if (current.state !== "open" || current.head.sha !== pr.head.sha) return core.info("The pull request moved on; a newer run publishes.");
  const report = await readReview(dir);
  if (report.head.sha !== current.head.sha) throw new Error(`The comparison is for ${report.head.sha}, not the pull request's head ${current.head.sha}`);
  const changes = report.counts.changed + report.counts.added + report.counts.removed;
  const git = makeGit(cwd);
  const ref = `${REF_PREFIX}${pr.number}`;
  let urls = null;
  if (changes) {
    const commits = buildReviewCommits({ git, dir, report, number: pr.number });
    git.push(commits.review, ref);
    urls = reviewUrls({ repository, commits });
    core.info(`Published ${changes} screenshot changes under ${ref}.`);
  } else {
    // Nothing to show any more; drop images an earlier push published.
    try {
      git.remove(ref);
    } catch {
      /* no earlier images */
    }
  }
  const comment = await upsertComment({ github, context, issue: pr.number, marker: REVIEW_MARKER, body: commentBody({ report, urls, runUrl }) });
  return applyApproval({ github, context, core, pr: current, fingerprint: report.fingerprint, changes, targetUrl: comment?.html_url });
}

/** A README that shows a baseline's screenshots by scene. */
export function galleryReadme({ report, sha, repository, runUrl }) {
  const lines = [
    `# UI screenshots of \`${sha.slice(0, 7)}\``,
    "",
    `Every scene the UI screenshots workflow captured on main at [\`${sha.slice(0, 7)}\`](https://github.com/${repository}/commit/${sha}) ` +
      `([workflow run](${runUrl})). Pull requests are compared with these screenshots.`,
    "",
  ];
  lines.push(
    ...duplicateLines(
      report.duplicates,
      "## Possible duplicates\n\nScenes whose screenshots look alike, at most 1% of their pixels apart. A scene that only checks behavior can take `coveredBy` instead of a screenshot.",
    ),
  );
  const byScene = new Map();
  for (const entry of report.entries.filter((entry) => entry.status !== "removed")) {
    if (!byScene.has(entry.scene)) byScene.set(entry.scene, []);
    byScene.get(entry.scene).push(entry);
  }
  for (const [scene, list] of byScene) {
    lines.push(`## ${scene}`, "");
    if (list[0].description) lines.push(list[0].description, "");
    lines.push(
      list
        .map(
          (entry) =>
            `<img src="${encodeURIComponent(entry.name)}.png" alt="${entry.name}" title="${entry.name}" width="${entry.name.includes("@desktop") ? 480 : 240}">`,
        )
        .join(" "),
      "",
    );
  }
  return `${lines.join("\n")}\n`;
}

/** Publishes a main commit's screenshots as the baseline pull requests are compared with. */
export async function publishBaseline({ context, core, dir, runUrl, cwd = process.env.GITHUB_WORKSPACE }) {
  const sha = context.sha;
  if (!SHA.test(sha ?? "")) throw new Error("No commit to publish a baseline for");
  const report = await readReview(dir);
  const shots = report.entries.filter((entry) => entry.status !== "removed");
  if (!shots.length) throw new Error("No screenshots to publish");
  const git = makeGit(cwd);
  const repository = `${context.repo.owner}/${context.repo.repo}`;
  const entries = shots.map((entry) => ({ name: `${entry.name}.png`, sha: git.blob(join(dir, "after", `${entry.name}.png`)) }));
  entries.push({ name: "README.md", sha: git.blobOf(galleryReadme({ report, sha, repository, runUrl })) });
  entries.push({ name: "report.json", sha: git.blob(join(dir, "report.json")) });
  const commit = git.commit(git.tree(entries), [], `UI screenshots of ${sha}`);
  const ref = `${BASELINE_PREFIX}${sha}`;
  git.push(commit, ref);
  core.info(`Published ${shots.length} screenshots as ${ref}.`);
  return { commit, ref };
}
