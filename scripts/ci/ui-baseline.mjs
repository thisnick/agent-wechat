// Finds the stored UI screenshots to compare a pull request with, and extracts them.
//
// Each push to main that runs the UI screenshots workflow stores its screenshots as a
// commit under refs/ui-baselines/<main commit> (visual-review.mjs publishBaseline). A
// pull request is compared with the baseline of the commit it is built on: CI checks
// out the PR merged into its base, so that is the merge's first parent. When that
// commit has none, because the workflow's path filter skipped it or its run hasn't
// finished, the nearest first-parent ancestor with a baseline is used, but only if no
// commit since then changed an input of the screenshots: a path the workflow triggers
// on, a workspace crate the simulator depends on (read from the Cargo.toml files of
// the base), the Rust lockfile, workspace manifest or toolchain. Otherwise nothing is
// found and the workflow captures the base itself.
//
// Usage: node scripts/ci/ui-baseline.mjs <base-commit> <out-dir>
// Prints what it chose and writes `found` and `sha` to GITHUB_OUTPUT when set.
// Run from the repository root of a checkout with enough history (fetch-depth).
import { execFileSync } from "node:child_process";
import { appendFile, mkdir } from "node:fs/promises";
import { pathToFileURL } from "node:url";

/** The paths .github/workflows/ui-screenshots.yml triggers on; ui-baseline.test.mjs keeps them equal. */
export const TRIGGER_PATHS = [
  "packages/client-ui/**",
  "!packages/client-ui/**/*.md",
  "packages/desktop/media-assets.json",
  "packages/shared/**",
  "packages/native-client-rust/crates/wechat-simulator/**",
  "pnpm-lock.yaml",
  ".node-version",
  ".github/workflows/ui-screenshots.yml",
  ".github/actions/apt-install/**",
  ".github/actions/rust-cache/**",
  "scripts/ci/apt-reuse.py",
  "scripts/ci/cache-key.py",
];
/** Rust files outside the simulator's crates that change what it builds. */
export const RUST_INPUTS = ["packages/native-client-rust/Cargo.toml", "packages/native-client-rust/Cargo.lock", "rust-toolchain.toml"];
const SIMULATOR = "packages/native-client-rust/crates/wechat-simulator";
const WORKSPACE = "packages/native-client-rust";
/** How far back along the base's first-parent history to look. */
export const MAX_ANCESTORS = 50;
export const REF_PREFIX = "refs/ui-baselines/";
const SHA = /^[0-9a-f]{40}$/;

/**
 * Chooses the baseline: the first of `ancestors` (newest first, starting with the
 * base) that has one in `stored`, unless `touchedSince(sha)` says a later commit
 * changed a trigger path. Returns the commit or null.
 */
export function chooseBaseline({ ancestors, stored, touchedSince }) {
  for (const sha of ancestors) {
    if (!stored.has(sha)) continue;
    return touchedSince(sha) ? null : sha;
  }
  return null;
}

/** Whether `file` matches a single trigger glob (`exact`, `dir/**`, or `dir/**\/*.ext`). */
function matchGlob(file, pattern) {
  if (pattern.endsWith("/**")) return file.startsWith(pattern.slice(0, -2));
  const wildcardExt = pattern.match(/^([^*]+\/)\*\*\/\*(\.[^/*]+)$/);
  if (wildcardExt) return file.startsWith(wildcardExt[1]) && file.endsWith(wildcardExt[2]);
  return file === pattern;
}

/**
 * Whether `file` matches `patterns` in order (GitHub Actions `paths:` semantics:
 * positive patterns include, `!` patterns exclude previously included files).
 */
export function matchesPaths(file, patterns = TRIGGER_PATHS) {
  let matched = false;
  for (const raw of patterns) {
    if (raw.startsWith("!")) {
      if (matched && matchGlob(file, raw.slice(1))) matched = false;
    } else if (!matched && matchGlob(file, raw)) {
      matched = true;
    }
  }
  return matched;
}

/**
 * The local crates a Cargo.toml depends on, from its dependency tables. Each is
 * `{ path, base }`: `path = "…"` entries are relative to the crate (`base: 'crate'`);
 * `x.workspace = true` entries whose workspace dependency has a path are relative to
 * the workspace (`base: 'workspace'`). Dev-dependencies don't go into the binary.
 */
export function pathDependencies(manifest, workspacePaths = new Map()) {
  const found = [];
  let section = "";
  let table = null;
  for (const raw of manifest.split("\n")) {
    const line = raw.replace(/#.*$/, "").trim();
    const header = line.match(/^\[+([^\]]+)\]+$/);
    if (header) {
      section = header[1].trim();
      // A [dependencies.foo] table describes one dependency.
      table = /^(?:target\..+\.)?(?:build-)?dependencies\.[\w-]+$/.test(section) ? section.split(".").pop() : null;
      continue;
    }
    const name = table ?? line.match(/^([\w-]+)(?:\.workspace)?\s*=/)?.[1];
    if (!table && !/^(?:target\..+\.)?(?:build-)?dependencies$/.test(section)) continue;
    const path = line.match(/(?:^|[\s{,])path\s*=\s*"([^"]+)"/)?.[1];
    if (path) found.push({ path, base: "crate" });
    else if (name && /(?:^[\w-]+\.workspace|\bworkspace)\s*=\s*true/.test(line) && workspacePaths.has(name))
      found.push({ path: workspacePaths.get(name), base: "workspace" });
  }
  return found;
}

/** Workspace dependencies declared with a path, by name, relative to the workspace folder. */
export function workspacePathDependencies(manifest) {
  const paths = new Map();
  let inTable = false;
  for (const raw of manifest.split("\n")) {
    const line = raw.replace(/#.*$/, "").trim();
    if (line.startsWith("[")) {
      inTable = line === "[workspace.dependencies]";
      continue;
    }
    const match = inTable && line.match(/^([\w-]+)\s*=\s*\{.*\bpath\s*=\s*"([^"]+)"/);
    if (match) paths.set(match[1], match[2]);
  }
  return paths;
}

/** `rel` resolved against the repository folder `dir`. */
function resolvePath(dir, rel) {
  const parts = dir.split("/");
  for (const part of rel.replace(/\/$/, "").split("/")) {
    if (part === "..") parts.pop();
    else if (part && part !== ".") parts.push(part);
  }
  return parts.join("/");
}

/**
 * The repository folders of the simulator's crate and every local crate it depends
 * on, directly or not. `read(path)` returns a file's text at the base, or null.
 */
export function simulatorCrates(read) {
  const workspacePaths = workspacePathDependencies(read(`${WORKSPACE}/Cargo.toml`) ?? "");
  const crates = new Set();
  const queue = [SIMULATOR];
  while (queue.length) {
    const dir = queue.shift();
    if (crates.has(dir)) continue;
    const manifest = read(`${dir}/Cargo.toml`);
    if (manifest === null) continue;
    crates.add(dir);
    for (const { path, base } of pathDependencies(manifest, workspacePaths)) queue.push(resolvePath(base === "crate" ? dir : WORKSPACE, path));
  }
  return [...crates].sort();
}

/** The commits that have a stored baseline, from `git ls-remote` output. */
export function storedBaselines(lsRemote) {
  const stored = new Set();
  for (const line of lsRemote.split("\n")) {
    const [sha, ref] = line.split("\t");
    const name = ref?.slice(REF_PREFIX.length);
    if (ref?.startsWith(REF_PREFIX) && SHA.test(name) && SHA.test(sha)) stored.add(name);
  }
  return stored;
}

/** Finds the baseline for `base` and extracts its files into `outDir`. Returns the chosen commit or null. */
export async function findBaseline(base, outDir, { cwd = process.cwd() } = {}) {
  const run = (args) => execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], maxBuffer: 64 * 1024 * 1024 });
  const head = run(["rev-parse", "--verify", `${base}^{commit}`]).trim();
  const stored = storedBaselines(run(["ls-remote", "origin", `${REF_PREFIX}*`]));
  const ancestors = run(["rev-list", "--first-parent", `--max-count=${MAX_ANCESTORS}`, head])
    .split("\n")
    .filter(Boolean);
  const read = (path) => {
    try {
      return execFileSync("git", ["show", `${head}:${path}`], { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
    } catch {
      return null;
    }
  };
  const inputs = [...RUST_INPUTS, ...simulatorCrates(read).map((dir) => `${dir}/**`), ...TRIGGER_PATHS];
  const touchedSince = (sha) =>
    run(["diff", "--no-renames", "--name-only", "-z", sha, head])
      .split("\0")
      .filter(Boolean)
      .some((file) => matchesPaths(file, inputs));
  const sha = chooseBaseline({ ancestors, stored, touchedSince });
  if (!sha) return null;
  // A baseline commit has no parents, so this fetches only its files.
  run(["fetch", "--quiet", "--no-tags", "origin", `${REF_PREFIX}${sha}`]);
  await mkdir(outDir, { recursive: true });
  execFileSync("sh", ["-c", 'git archive --format=tar FETCH_HEAD | tar -x -C "$1"', "sh", outDir], { cwd, stdio: "inherit" });
  return sha;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [base, outDir] = process.argv.slice(2);
  if (!base || !outDir) {
    console.error("Usage: node scripts/ci/ui-baseline.mjs <base-commit> <out-dir>");
    process.exit(2);
  }
  const sha = await findBaseline(base, outDir);
  console.log(sha ? `Comparing with the stored baseline of ${sha}.` : `No usable stored baseline for ${base}; the base will be captured.`);
  if (process.env.GITHUB_OUTPUT) await appendFile(process.env.GITHUB_OUTPUT, `found=${sha ? "true" : "false"}\nsha=${sha ?? ""}\n`);
}
