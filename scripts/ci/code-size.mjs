// Stops source files from growing past the limits below, and stops new lines too long
// for a formatter to wrap. See "Code health" in AGENTS.md.
//
// | Measure    | Limit                                  | Why                                   |
// | lines      | MAX_LINES per file                     | Very large files mix responsibilities |
// | long lines | none over MAX_COLUMNS, ignoring string | rustfmt leaves such a line alone, so  |
// |            | literals and comments                  | it is never formatted or reviewable   |
//
// Files that already break a limit are listed in code-size.baseline.json with their
// current numbers. The check fails when:
//
// - a file that is not in the baseline breaks a limit, or
// - a file in the baseline has more lines, or more long lines, than recorded, or
// - a file in the baseline no longer exists.
//
// A file may shrink without the baseline changing, so a small fix in a large file needs
// no baseline edit. After splitting or deleting a file, or when an increase is agreed,
// run `pnpm code-size --update` and commit the baseline; the pull request then shows the
// change for review. `--update` measures tracked files only, so stage a new file first.
//
//   pnpm code-size            check the working tree
//   pnpm code-size --update   rewrite the baseline from the working tree

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

/** The most lines a file outside the baseline may have, tests included. */
export const MAX_LINES = 1500;
/** The widest a line may be once its string literals and comments are removed. */
export const MAX_COLUMNS = 200;

const ROOT = resolve(import.meta.dirname, "../..");
const BASELINE = resolve(import.meta.dirname, "code-size.baseline.json");
const SOURCE = /\.(rs|ts|tsx|mjs|js)$/;
/** Generated or vendored files, which nobody edits by hand. */
const SKIPPED = [/^interfaces\//, /\.generated\.ts$/, /\.d\.ts$/, /(^|\/)node_modules\//, /(^|\/)dist\//, /^docs\/demo\//];

/** True when the check covers this repository-relative path. */
export function covered(path) {
  return SOURCE.test(path) && !SKIPPED.some((pattern) => pattern.test(path));
}

/**
 * The line without its string literals' contents and without a trailing `//` comment.
 * A long literal (a fixture, a message, SQL) cannot be wrapped by a formatter, so it
 * does not count; code around it does. Quotes are matched within one line only, which
 * is enough to measure width. Single quotes delimit strings only when `singleQuotes`
 * is set: in Rust they also start lifetimes, so Rust files leave them alone, apart from
 * the char literals `'"'` and `'\\"'`, which would otherwise open a string.
 *
 * State is not carried between lines, so the measure is approximate in both directions:
 *
 * - It can miss code: an apostrophe in JSX text opens a string that hides what follows.
 * - It counts as code the inner lines of a multi-line string or template literal, the
 *   lines of a block comment, and part of a raw string with embedded quotes. Wrap those
 *   lines too: a 250-column line of SQL is no easier to review than one of code.
 */
export function withoutLiterals(line, singleQuotes = false) {
  let out = "";
  let quote = null;
  for (let i = 0; i < line.length; i += 1) {
    const char = line[i];
    if (quote) {
      if (char === "\\") i += 1;
      else if (char === quote) {
        quote = null;
        out += char;
      }
    } else if (!singleQuotes && char === "'" && (line.startsWith(`'"'`, i) || line.startsWith(`'\\"'`, i))) {
      const length = line[i + 1] === "\\" ? 4 : 3;
      out += line.slice(i, i + length);
      i += length - 1;
    } else if (char === "\\") {
      // An escaped character outside a string, as in the regex /\/\//.
      out += line.slice(i, i + 2);
      i += 1;
    } else if (char === '"' || char === "`" || (singleQuotes && char === "'")) {
      quote = char;
      out += char;
    } else if (char === "/" && line[i + 1] === "/") {
      break;
    } else {
      out += char;
    }
  }
  return out;
}

/** A file's numbers: `{ lines, longLines }`. `path` selects the quoting rules. */
export function measure(text, path = "") {
  const singleQuotes = !path.endsWith(".rs");
  const lines = text.split("\n");
  if (lines.at(-1) === "") lines.pop();
  let longLines = 0;
  for (const line of lines) {
    if (line.length > MAX_COLUMNS && withoutLiterals(line, singleQuotes).trimEnd().length > MAX_COLUMNS) longLines += 1;
  }
  return { lines: lines.length, longLines };
}

/** True when these numbers break a limit, so the file belongs in the baseline. */
export function overLimit({ lines, longLines }) {
  return lines > MAX_LINES || longLines > 0;
}

/**
 * Compares measured files with the baseline. `measured` and `baseline` map a path to
 * `{ lines, longLines }`. Returns the problems as text, empty when the check passes.
 */
export function compare(measured, baseline) {
  const problems = [];
  for (const [path, now] of Object.entries(measured)) {
    const was = baseline[path];
    if (!was) {
      if (now.lines > MAX_LINES) problems.push(`${path}: ${now.lines} lines; a new file may have at most ${MAX_LINES}`);
      if (now.longLines > 0) problems.push(`${path}: ${now.longLines} line(s) over ${MAX_COLUMNS} columns`);
      continue;
    }
    if (now.lines > Math.max(was.lines, MAX_LINES)) {
      problems.push(`${path}: grew from ${was.lines} to ${now.lines} lines; it is already over ${MAX_LINES}`);
    }
    if (now.longLines > was.longLines) {
      problems.push(`${path}: lines over ${MAX_COLUMNS} columns went from ${was.longLines} to ${now.longLines}`);
    }
  }
  for (const path of Object.keys(baseline)) {
    if (!measured[path]) problems.push(`${path}: listed in the baseline but no longer exists; run \`pnpm code-size --update\``);
  }
  return problems;
}

/** The baseline for these measurements: only the files that break a limit, sorted. */
export function baselineFor(measured) {
  return Object.fromEntries(
    Object.entries(measured)
      .filter(([, numbers]) => overLimit(numbers))
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
  );
}

/** Measures tracked files, and untracked ones that Git does not ignore when asked. */
function measureTree(untracked) {
  const tracked = execFileSync("git", ["ls-files", "-z", "--cached", ...(untracked ? ["--others", "--exclude-standard"] : [])], {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const measured = {};
  for (const path of tracked.split("\0")) {
    if (!path || !covered(path)) continue;
    let text;
    try {
      text = readFileSync(resolve(ROOT, path), "utf8");
    } catch (error) {
      // A file deleted in the working tree but still in the index.
      if (error.code === "ENOENT") continue;
      throw error;
    }
    measured[path] = measure(text, path);
  }
  return measured;
}

function main(args) {
  const update = args.includes("--update");
  // A check also covers files not yet staged; the committed baseline never lists them.
  const measured = measureTree(!update);
  if (update) {
    const baseline = baselineFor(measured);
    writeFileSync(BASELINE, `${JSON.stringify(baseline, null, 2)}\n`);
    console.log(`Wrote ${Object.keys(baseline).length} file(s) to scripts/ci/code-size.baseline.json.`);
    return 0;
  }
  const baseline = JSON.parse(readFileSync(BASELINE, "utf8"));
  const problems = compare(measured, baseline);
  if (problems.length === 0) {
    console.log(`Code size check passed for ${Object.keys(measured).length} file(s).`);
    return 0;
  }
  console.error(problems.join("\n"));
  console.error('\nSplit the file or wrap the line. See "Code health" in AGENTS.md.');
  console.error("If the increase is agreed, run `pnpm code-size --update` and commit the baseline.");
  return 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = main(process.argv.slice(2));
