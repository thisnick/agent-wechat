#!/usr/bin/env node
// The "Interface approval" check. It passes when the PR leaves interfaces/ unchanged, or
// when the interfaces-approved label covers the PR's current interfaces/ diff against its
// merge base. Adding the label records a normalized digest of that diff so clean merges
// of unrelated base-branch interface changes keep the approval, while any change to this
// PR's own interface diff removes the label.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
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

const INDEX_LINE = /^index [0-9a-f]+\.\.[0-9a-f]+(?: [0-7]+)?$/;
const HUNK_HEADER = /^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/;
const MARKER_ATTRS = /<!-- agent-wechat-interfaces-approval\s+([^>]+?)-->/;
const RAW_ENTRY = /^:([0-7]{6}) ([0-7]{6}) ([0-9a-f]+) ([0-9a-f]+) ([A-Z])\d*$/;
const REGULAR_MODES = new Set(["100644", "100755"]);
const SIMPLE_PATH = /^[A-Za-z0-9._/-]+$/;
const SIMPLE_JSON_PATH = /^[A-Za-z0-9._/-]+\.json$/;
const MAX_DIFF_BUFFER = 64 * 1024 * 1024;
const UTF8_STRICT = new TextDecoder("utf-8", { fatal: true });

/**
 * Strips blob-hash `index` lines from a `--unified=1 --no-renames` git diff, and strips
 * hunk line-number/context headers (`@@ -a,b +c,d @@`) only for files whose diff header is
 * in `stripHunkHeadersFor` (or all files when `stripHunkHeadersFor` is omitted). Files
 * whose base lines are all unique are uniquely anchored by `--unified=1` context alone;
 * files with duplicate lines keep their full `@@` line offsets so hunks can never relocate
 * without changing the digest.
 */
export function normalizeDiff(raw, { stripHunkHeadersFor = null } = {}) {
  if (!raw) return "";
  const out = [];
  let section = "header";
  let stripHunks = stripHunkHeadersFor === null;
  for (const line of raw.split("\n")) {
    if (line.startsWith("diff --git ")) {
      section = "header";
      stripHunks = stripHunkHeadersFor === null || stripHunkHeadersFor.has(line);
      out.push(line);
      continue;
    }
    if (section === "header") {
      if (INDEX_LINE.test(line)) continue;
      if (HUNK_HEADER.test(line)) {
        section = "hunk";
        out.push(stripHunks ? "@@" : line);
        continue;
      }
      if (line === "GIT binary patch") section = "binary";
      out.push(line);
      continue;
    }
    if (section === "hunk" && HUNK_HEADER.test(line)) {
      out.push(stripHunks ? "@@" : line);
      continue;
    }
    out.push(line);
  }
  return out.join("\n");
}

function escapeJsonPointer(segment) {
  return segment.replace(/~/g, "~0").replace(/\//g, "~1");
}

function isPlainObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (isPlainObject(value)) {
    const keys = Object.keys(value).sort();
    return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalJson(value[k])}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

/**
 * Computes a deterministic structural diff between two JSON values as sorted RFC 6901
 * JSON Pointer operations. Every operation embeds the full enclosing pointer path so
 * relocating an edit to another endpoint or schema always changes the result, while
 * unrelated sibling additions (including trailing commas) leave this PR's diff intact.
 */
export function diffJsonValues(oldVal, newVal, pointer = "", ops = []) {
  if (isPlainObject(oldVal) && isPlainObject(newVal)) {
    const keys = [...new Set([...Object.keys(oldVal), ...Object.keys(newVal)])].sort();
    for (const key of keys) {
      const child = `${pointer}/${escapeJsonPointer(key)}`;
      const inOld = Object.hasOwn(oldVal, key);
      const inNew = Object.hasOwn(newVal, key);
      if (!inOld) ops.push(`A ${JSON.stringify(child)} ${canonicalJson(newVal[key])}`);
      else if (!inNew) ops.push(`D ${JSON.stringify(child)} ${canonicalJson(oldVal[key])}`);
      else diffJsonValues(oldVal[key], newVal[key], child, ops);
    }
    return ops;
  }
  if (Array.isArray(oldVal) && Array.isArray(newVal)) {
    const maxLen = Math.max(oldVal.length, newVal.length);
    for (let i = 0; i < maxLen; i += 1) {
      const child = `${pointer}/${i}`;
      if (i >= oldVal.length) ops.push(`A ${JSON.stringify(child)} ${canonicalJson(newVal[i])}`);
      else if (i >= newVal.length) ops.push(`D ${JSON.stringify(child)} ${canonicalJson(oldVal[i])}`);
      else diffJsonValues(oldVal[i], newVal[i], child, ops);
    }
    return ops;
  }
  if (!Object.is(oldVal, newVal)) ops.push(`M ${JSON.stringify(pointer)} ${canonicalJson(oldVal)} ${canonicalJson(newVal)}`);
  return ops;
}

function parseRawDiffEntries(raw) {
  if (!raw) return [];
  const parts = raw.split("\0");
  const entries = [];
  for (let i = 0; i + 1 < parts.length; i += 2) {
    const meta = parts[i];
    if (!meta) break;
    const match = meta.match(RAW_ENTRY);
    if (!match) throw new Error(`Unexpected git diff --raw entry: ${meta}`);
    entries.push({
      oldMode: match[1],
      newMode: match[2],
      oldOid: match[3],
      newOid: match[4],
      status: match[5],
      path: parts[i + 1],
    });
  }
  return entries;
}

function parseCanonicalPrettyJson(buf) {
  let text;
  try {
    text = UTF8_STRICT.decode(buf);
  } catch {
    return undefined;
  }
  let value;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  // Require an exact 2-space pretty-printed round-trip (matching generated openapi.json and
  // asyncapi.json) so duplicate keys, non-canonical numbers, escapes, or trailing-newline
  // edits can never be masked by JSON.parse and instead fall back to the raw text diff.
  if (text !== `${JSON.stringify(value, null, 2)}\n`) return undefined;
  return value;
}

function hasUniqueLines(buf) {
  if (buf.includes(0)) return false;
  const lines = buf.toString("latin1").split("\n");
  if (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  return new Set(lines).size === lines.length;
}

function readBlob(oid, cwd) {
  return execFileSync("git", ["cat-file", "blob", oid], { cwd, maxBuffer: MAX_DIFF_BUFFER });
}

function tryStructuralJsonDiff(entry, oldBuf, cwd) {
  if (entry.status !== "M" || !REGULAR_MODES.has(entry.oldMode) || !REGULAR_MODES.has(entry.newMode)) return undefined;
  if (!SIMPLE_JSON_PATH.test(entry.path)) return undefined;
  const newBuf = readBlob(entry.newOid, cwd);
  const oldVal = parseCanonicalPrettyJson(oldBuf);
  const newVal = parseCanonicalPrettyJson(newBuf);
  if (oldVal === undefined || newVal === undefined) return undefined;
  const ops = diffJsonValues(oldVal, newVal);
  if (ops.length === 0 && entry.oldMode === entry.newMode) return undefined;
  return `JSON ${JSON.stringify(entry.path)} ${entry.oldMode} ${entry.newMode}\n${ops.join("\n")}`;
}

function filterOutDiffHeaders(raw, excludeHeaders) {
  if (!raw) return "";
  const trimmed = raw.endsWith("\n") ? raw.slice(0, -1) : raw;
  if (excludeHeaders.size === 0) return trimmed;
  const kept = [];
  let skip = false;
  for (const line of trimmed.split("\n")) {
    if (line.startsWith("diff --git ")) skip = excludeHeaders.has(line);
    if (!skip) kept.push(line);
  }
  return kept.join("\n");
}

/**
 * Computes whether `interfaces` changed between `base` and `head`, plus the SHA-256
 * digest of its normalized diff.
 */
export function interfaceDiff({ base, head = "HEAD", cwd = root }) {
  const rawEntries = execFileSync(
    "git",
    ["-c", "core.quotepath=false", "diff", "--no-ext-diff", "--no-textconv", "--no-renames", "--no-abbrev", "--raw", "-z", base, head, "--", "interfaces"],
    { cwd, encoding: "latin1", maxBuffer: MAX_DIFF_BUFFER },
  );
  const entries = parseRawDiffEntries(rawEntries);
  const hash = createHash("sha256");
  hash.update("v2\0");
  if (entries.length === 0) return { changed: false, digest: hash.digest("hex") };

  const jsonSections = [];
  const structuralHeaders = new Set();
  const uniqueLineHeaders = new Set();
  for (const entry of entries) {
    const isRegularMod = entry.status === "M" && REGULAR_MODES.has(entry.oldMode) && REGULAR_MODES.has(entry.newMode);
    const oldBuf = isRegularMod && SIMPLE_PATH.test(entry.path) ? readBlob(entry.oldOid, cwd) : undefined;
    const section = oldBuf ? tryStructuralJsonDiff(entry, oldBuf, cwd) : undefined;
    const header = `diff --git a/${entry.path} b/${entry.path}`;
    if (section) {
      jsonSections.push(section);
      structuralHeaders.add(header);
    } else if (oldBuf && hasUniqueLines(oldBuf)) {
      uniqueLineHeaders.add(header);
    }
  }

  for (const section of jsonSections) {
    const buf = Buffer.from(section, "utf8");
    hash.update(`json:${buf.length}\0`);
    hash.update(buf);
    hash.update("\0");
  }

  if (structuralHeaders.size < entries.length) {
    const rawPatch = execFileSync(
      "git",
      [
        "-c",
        "core.quotepath=false",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--no-color",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--binary",
        "--unified=1",
        "--inter-hunk-context=0",
        "--diff-algorithm=myers",
        base,
        head,
        "--",
        "interfaces",
      ],
      { cwd, encoding: "latin1", maxBuffer: MAX_DIFF_BUFFER },
    );
    const filtered = filterOutDiffHeaders(rawPatch, structuralHeaders);
    const normalized = normalizeDiff(filtered, { stripHunkHeadersFor: uniqueLineHeaders });
    const buf = Buffer.from(normalized, "latin1");
    hash.update(`diff:${buf.length}\0`);
    hash.update(buf);
    hash.update("\0");
  }

  return { changed: true, digest: hash.digest("hex") };
}

/**
 * Returns the git tree object ID of `interfaces` at `ref`, or `undefined` when missing.
 * Used only to honor legacy `tree=<sha>` approvals written before diff digests existed.
 */
export function interfaceTree({ ref = "HEAD", cwd = root }) {
  try {
    return execFileSync("git", ["rev-parse", "--verify", `${ref}:interfaces`], {
      cwd,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
  } catch {
    return undefined;
  }
}

/**
 * Reads the recorded approval digest from the bot comment's marker.
 * Returns the recorded `diff=<hex>` digest, `"tree:<hex>"` for a legacy tree-hash record
 * (which never matches a diff digest), or `undefined` when no approval is recorded.
 */
export function parseRecordedApproval(body) {
  const attrs = body?.match(MARKER_ATTRS)?.[1];
  if (!attrs) return undefined;
  const diff = attrs.match(/\bdiff=([0-9a-f]+)\b/)?.[1];
  if (diff) return diff;
  const tree = attrs.match(/\btree=([0-9a-f]+)\b/)?.[1];
  if (tree) return `tree:${tree}`;
  return undefined;
}

function isUnapprovedRecord(body) {
  const attrs = body?.match(MARKER_ATTRS)?.[1];
  return Boolean(attrs && /\b(?:diff|tree)=none\b/.test(attrs));
}

function formatDigest(digest) {
  if (!digest) return "unknown";
  if (digest.startsWith("tree:")) return `legacy tree ${digest.slice(5, 17)}`;
  return digest.slice(0, 12);
}

/**
 * `canRecord` is false when this run's token can't write the record (a fork's PR). Such a PR
 * never gets a record, so waiting for one would only delay the failure. `recentLabel` is false
 * when the label was added more than RECENT_LABEL_MINUTES ago. `currentTree` is optional and
 * preserves legacy `tree=<sha>` approvals while `HEAD:interfaces` is unchanged.
 */
export function decide({ changed, labeled, approvedDiff, currentDiff, currentTree, labelAdded, canRecord = true, recentLabel = true }) {
  // An added label is recorded even when no listing changed yet, so a later push that
  // changes them resets it at once.
  if (labelAdded) return { pass: true, action: ACTION.record, message: `Approved interface diff ${currentDiff.slice(0, 12)}.` };
  if (!changed) return { pass: true, action: ACTION.none, message: "No interface listing changed; no approval needed." };
  if (labeled && approvedDiff === currentDiff)
    return { pass: true, action: ACTION.none, message: `Approval covers the current interface diff ${currentDiff.slice(0, 12)}.` };
  if (labeled && currentTree && approvedDiff === `tree:${currentTree}`)
    return { pass: true, action: ACTION.none, message: `Legacy approval covers the current interfaces tree ${currentTree.slice(0, 12)}.` };
  // The label is on the PR but no approval is recorded: the run for the label event
  // hasn't written it yet. Wait for it rather than removing the owner's label (#1122).
  // Recording the current diff here instead could approve a push that landed
  // after the label.
  if (labeled && approvedDiff === undefined && canRecord && recentLabel)
    return { pass: false, action: ACTION.wait, message: `The ${APPROVAL_LABEL} label has no recorded approval yet.` };
  if (labeled)
    return {
      pass: false,
      action: ACTION.reset,
      message: `The interface diff changed after approval (approved ${formatDigest(approvedDiff)}, now ${currentDiff.slice(0, 12)}). Review the new diff and add the ${APPROVAL_LABEL} label again.`,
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
  if (labelBack || !latest || isUnapprovedRecord(latest.body)) return false;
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

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const event = pullRequestEvent();
  const pr = event.pull_request;
  const baseRef = process.env.BASE_REF ?? `origin/${pr.base.ref}`;
  const mergeBase = execFileSync("git", ["merge-base", baseRef, "HEAD"], { cwd: root, encoding: "utf8" }).trim();
  const { changed, digest: currentDiff } = interfaceDiff({ base: mergeBase });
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
    const approvedDiff = parseRecordedApproval(existing?.body);
    const currentTree = approvedDiff?.startsWith("tree:") ? interfaceTree({}) : undefined;
    const recent = labeled && !labelAdded && approvedDiff === undefined ? await labelIsRecent() : true;
    return { outcome: decide({ changed, labeled, approvedDiff, currentDiff, currentTree, labelAdded, canRecord, recentLabel: recent }), error };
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
          body: `${APPROVAL_MARKER} diff=${currentDiff} -->\n**Interface listings approved** by @${event.sender?.login ?? "unknown"} at commit \`${short}\` (interface diff \`${currentDiff.slice(0, 12)}\`). A push that changes this PR's interface diff removes the approval.`,
        });
      } else {
        outcome = { pass: false, action: ACTION.none, message: `The ${APPROVAL_LABEL} label was removed before its approval was recorded.` };
        await upsertComment({
          issue: pr.number,
          marker: APPROVAL_MARKER,
          author: BOT,
          body: `${APPROVAL_MARKER} diff=none -->\n**Interface listings not approved.** The ${APPROVAL_LABEL} label was removed at commit \`${short}\`.`,
        });
      }
    } else if (outcome.action === ACTION.reset) {
      await removeLabel(pr.number, APPROVAL_LABEL);
      await upsertComment({
        issue: pr.number,
        marker: APPROVAL_MARKER,
        author: BOT,
        body: `${APPROVAL_MARKER} diff=none -->\n**Interface approval reset** at commit \`${short}\`. ${outcome.message}`,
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
        body: `${APPROVAL_MARKER} diff=none -->\n**Interface listings not approved.** The ${APPROVAL_LABEL} label was removed at commit \`${short}\`.`,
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
