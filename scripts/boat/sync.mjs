/**
 * Local git-bundle staging and remote mtime-preserving apply logic for Boat sandboxes.
 */
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { DEFAULT_REMOTE_DIR, shellQuote } from "./remote.mjs";

export const DEFAULT_EXCLUDES = ["work"];
export const DEFAULT_MAX_SINGLE_UNTRACKED_BYTES = 10 * 1024 * 1024; // 10 MiB
export const DEFAULT_MAX_TOTAL_UNTRACKED_BYTES = 50 * 1024 * 1024; // 50 MiB

export function runGit(args, { cwd, env = process.env, input, allowFail = false } = {}) {
  const res = spawnSync("git", args, {
    cwd,
    env,
    input,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (res.status !== 0 && !allowFail) {
    throw new Error(`git ${args.join(" ")} failed (exit ${res.status}):\n${res.stderr || res.stdout}`);
  }
  return res;
}

/**
 * Resolve the base directory for local Boat sync staging (ephemeral gitdir and
 * bundle files). Prefers `AW_BOAT_TMPDIR`, then `TMPDIR`, then disk-backed
 * `$HOME/.cache/aw-boat-tmp` so large bundles do not exhaust a small `/tmp` tmpfs.
 */
export function resolveStagingBaseDir({ env = process.env, homeDir, tmpDir = os.tmpdir() } = {}) {
  const explicit = typeof env.AW_BOAT_TMPDIR === "string" ? env.AW_BOAT_TMPDIR.trim() : "";
  if (explicit) return explicit;
  const envTmp = typeof env.TMPDIR === "string" ? env.TMPDIR.trim() : "";
  if (envTmp) return envTmp;
  let resolvedHome = homeDir;
  if (resolvedHome === undefined) {
    try {
      resolvedHome = os.homedir();
    } catch {
      resolvedHome = "";
    }
  }
  const home = typeof resolvedHome === "string" ? resolvedHome.trim() : "";
  if (home) return path.join(home, ".cache", "aw-boat-tmp");
  return tmpDir;
}

function createStagingTempDir({ stagingBaseDir, env = process.env, tmpDir = os.tmpdir() }) {
  const hasExplicitDir =
    stagingBaseDir !== undefined ||
    Boolean(typeof env.AW_BOAT_TMPDIR === "string" && env.AW_BOAT_TMPDIR.trim()) ||
    Boolean(typeof env.TMPDIR === "string" && env.TMPDIR.trim());
  const baseDir = stagingBaseDir !== undefined ? stagingBaseDir : resolveStagingBaseDir({ env, tmpDir });
  try {
    fs.mkdirSync(baseDir, { recursive: true });
    return fs.mkdtempSync(path.join(baseDir, "aw-boat-"));
  } catch (err) {
    if (hasExplicitDir || baseDir === tmpDir) {
      throw err;
    }
    fs.mkdirSync(tmpDir, { recursive: true });
    return fs.mkdtempSync(path.join(tmpDir, "aw-boat-"));
  }
}

export function filterUntrackedPaths(paths, { includeWork = false, excludes = [] } = {}) {
  const effectiveExcludes = [...(includeWork ? [] : DEFAULT_EXCLUDES), ...excludes].map((entry) => entry.replace(/^\/+|\/+$/g, "")).filter(Boolean);

  const included = [];
  const skipped = [];

  for (const relPath of paths) {
    const normalized = relPath.replace(/^\/+/, "");
    const isExcluded = effectiveExcludes.some((prefix) => normalized === prefix || normalized.startsWith(`${prefix}/`));
    if (isExcluded) {
      skipped.push(normalized);
    } else {
      included.push(normalized);
    }
  }
  return { included, skipped };
}

export function parseBundlePrerequisites(bundlePath) {
  // Git bundle headers are UTF-8 lines ending at the first blank line before the binary packfile.
  const fd = fs.openSync(bundlePath, "r");
  try {
    const chunks = [];
    const buf = Buffer.alloc(4096);
    let total = 0;
    while (total < 1024 * 1024) {
      const n = fs.readSync(fd, buf, 0, buf.length, total);
      if (n <= 0) break;
      chunks.push(Buffer.from(buf.subarray(0, n)));
      total += n;
      const joined = Buffer.concat(chunks);
      const sep = joined.indexOf("\n\n");
      if (sep !== -1) {
        const header = joined.subarray(0, sep).toString("utf8");
        const prereqs = [];
        for (const line of header.split("\n")) {
          const m = line.match(/^-([0-9a-f]{40})(?:\s|$)/);
          if (m) prereqs.push(m[1]);
        }
        return prereqs;
      }
    }
    return [];
  } finally {
    fs.closeSync(fd);
  }
}

function pathExistsOnDisk(fullPath) {
  try {
    fs.lstatSync(fullPath);
    return true;
  } catch {
    return false;
  }
}

/**
 * Prepare local git target (realHead + optional ephemeral worktree commit in a temp gitdir).
 * Never writes to the user's real `.git` directory.
 */
export function prepareLocalSync({ repoRoot, gitCommonDir, committed, ref, excludes, includeWork, allowLargeUntracked, stagingBaseDir }) {
  const realHead = runGit(["rev-parse", "--verify", `${ref || "HEAD"}^{commit}`], {
    cwd: repoRoot,
  }).stdout.trim();
  const headTree = runGit(["rev-parse", `${realHead}^{tree}`], { cwd: repoRoot }).stdout.trim();

  const tempDir = createStagingTempDir({ stagingBaseDir });
  try {
    const stageGitDir = path.join(tempDir, "gitdir");
    const stageIndex = path.join(tempDir, "index");
    fs.mkdirSync(path.join(stageGitDir, "objects", "info"), { recursive: true });
    fs.mkdirSync(path.join(stageGitDir, "refs", "heads"), { recursive: true });
    fs.writeFileSync(path.join(stageGitDir, "HEAD"), "ref: refs/heads/boat-target\n");
    fs.writeFileSync(path.join(stageGitDir, "objects", "info", "alternates"), `${path.join(gitCommonDir, "objects")}\n`);

    const stageEnv = {
      ...process.env,
      GIT_DIR: stageGitDir,
      GIT_WORK_TREE: repoRoot,
      GIT_INDEX_FILE: stageIndex,
      GIT_AUTHOR_NAME: "boat-build",
      GIT_AUTHOR_EMAIL: "boat-build@local",
      GIT_COMMITTER_NAME: "boat-build",
      GIT_COMMITTER_EMAIL: "boat-build@local",
    };

    let targetSha = realHead;
    let isDirty = false;
    const summary = {
      realHead,
      modified: 0,
      deleted: 0,
      added: 0,
      skippedUntrackedCount: 0,
      skippedUntrackedRoots: [],
    };

    if (!committed) {
      // 1. Enumerate untracked non-ignored files and apply exclusions + size guard.
      const untrackedRaw = runGit(["ls-files", "--others", "--exclude-standard", "-z"], {
        cwd: repoRoot,
      }).stdout;
      const allUntracked = untrackedRaw ? untrackedRaw.split("\0").filter(Boolean) : [];
      const { included: includedUntracked, skipped: skippedUntracked } = filterUntrackedPaths(allUntracked, { includeWork, excludes });

      if (skippedUntracked.length > 0) {
        summary.skippedUntrackedCount = skippedUntracked.length;
        const roots = new Set(skippedUntracked.map((p) => p.split("/")[0]));
        summary.skippedUntrackedRoots = [...roots].sort();
      }

      if (!allowLargeUntracked && includedUntracked.length > 0) {
        let totalBytes = 0;
        for (const rel of includedUntracked) {
          const full = path.join(repoRoot, rel);
          let stat;
          try {
            stat = fs.lstatSync(full);
          } catch {
            continue;
          }
          if (!stat.isFile()) continue;
          if (stat.size > DEFAULT_MAX_SINGLE_UNTRACKED_BYTES) {
            throw new Error(
              `Refusing to sync large untracked file "${rel}" (${(stat.size / 1024 / 1024).toFixed(1)} MiB). ` +
                "Exclude it with --exclude <path>, build committed files with --committed, or pass --allow-large-untracked.",
            );
          }
          totalBytes += stat.size;
        }
        if (totalBytes > DEFAULT_MAX_TOTAL_UNTRACKED_BYTES) {
          throw new Error(
            `Refusing to sync ${(totalBytes / 1024 / 1024).toFixed(1)} MiB of untracked files (${includedUntracked.length} files). ` +
              "Exclude scratch folders with --exclude <path>, use --committed, or pass --allow-large-untracked.",
          );
        }
      }

      // 2. Build clean temp index from realHead (immune to racy-git stat cache issues).
      runGit(["read-tree", realHead], { cwd: repoRoot, env: stageEnv });
      runGit(["add", "-u"], { cwd: repoRoot, env: stageEnv });

      // 3. Include newly staged files (using --no-renames so copies/renames report as A) +
      //    included untracked files. Use lstatSync so dangling symlinks are preserved, and
      //    `git add -f` so force-staged ignored files succeed (untracked paths were already
      //    filtered via --exclude-standard).
      const stagedNewRaw = runGit(["diff", "--cached", "--no-renames", "--name-only", "--diff-filter=A", "-z"], { cwd: repoRoot }).stdout;
      const stagedNew = stagedNewRaw ? stagedNewRaw.split("\0").filter((p) => p && pathExistsOnDisk(path.join(repoRoot, p))) : [];
      const pathsToAdd = [...new Set([...stagedNew, ...includedUntracked])];
      if (pathsToAdd.length > 0) {
        runGit(["add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"], {
          cwd: repoRoot,
          env: stageEnv,
          input: `${pathsToAdd.join("\0")}\0`,
        });
      }

      const treeSha = runGit(["write-tree"], { cwd: repoRoot, env: stageEnv }).stdout.trim();
      if (treeSha !== headTree) {
        isDirty = true;
        targetSha = runGit(["commit-tree", treeSha, "-p", realHead, "-m", "boat-build-worktree"], { cwd: repoRoot, env: stageEnv }).stdout.trim();

        const diffStats = runGit(["diff-tree", "--no-commit-id", "--name-status", "-r", realHead, targetSha], { cwd: repoRoot, env: stageEnv }).stdout;
        for (const line of diffStats.split(/\r?\n/)) {
          if (!line) continue;
          const code = line[0];
          if (code === "A") summary.added += 1;
          else if (code === "D") summary.deleted += 1;
          else summary.modified += 1;
        }
      }
    }

    runGit(["update-ref", "refs/heads/boat-head", realHead], { cwd: repoRoot, env: stageEnv });
    runGit(["update-ref", "refs/heads/boat-target", targetSha], { cwd: repoRoot, env: stageEnv });

    return {
      tempDir,
      stageGitDir,
      stageEnv,
      realHead,
      targetSha,
      isDirty,
      summary,
      cleanup() {
        fs.rmSync(tempDir, { recursive: true, force: true });
      },
    };
  } catch (err) {
    fs.rmSync(tempDir, { recursive: true, force: true });
    throw err;
  }
}

export function buildSeedUnpackSnippet(bundlePath, realHead) {
  return `
git bundle unbundle ${shellQuote(bundlePath)} >/dev/null
rm -f ${shellQuote(bundlePath)}
if git cat-file -p ${shellQuote(realHead)} | grep -q '^parent '; then
  _aw_missing_parent=0
  for _aw_p in $(git cat-file -p ${shellQuote(realHead)} | awk '/^parent / {print $2}'); do
    if ! git cat-file -e "$_aw_p^{commit}" 2>/dev/null; then
      _aw_missing_parent=1
      break
    fi
  done
  if [ "$_aw_missing_parent" -eq 1 ]; then
    touch .git/shallow
    grep -qxF ${shellQuote(realHead)} .git/shallow || printf '%s\\n' ${shellQuote(realHead)} >> .git/shallow
  fi
fi
git update-ref refs/boat/head ${shellQuote(realHead)}
`;
}

export function buildApplyScript({
  remoteDir = DEFAULT_REMOTE_DIR,
  needSeedReset,
  headAlreadyOnRemote,
  realHead,
  isDirty,
  uploadedBundle,
  seedBundlePath = "/tmp/aw-seed.bundle",
  syncBundlePath = "/tmp/aw-sync.bundle",
}) {
  const fetchHeadLine = needSeedReset
    ? buildSeedUnpackSnippet(seedBundlePath, realHead)
    : headAlreadyOnRemote
      ? `git update-ref refs/boat/head ${shellQuote(realHead)}`
      : `git fetch -q ${shellQuote(syncBundlePath)} refs/heads/boat-head:refs/boat/head --force`;

  const fetchTargetLine = isDirty
    ? `git fetch -q ${shellQuote(syncBundlePath)} refs/heads/boat-target:refs/boat/target --force`
    : "git update-ref refs/boat/target refs/boat/head";

  return `
set -euo pipefail
cd ${shellQuote(remoteDir)}
${fetchHeadLine}
${fetchTargetLine}
${uploadedBundle ? `rm -f ${shellQuote(syncBundlePath)}` : ""}

TARGET_SHA="$(git rev-parse refs/boat/target)"
LAST_SHA="$(git rev-parse --verify -q refs/boat/last 2>/dev/null || true)"

if [ -n "$LAST_SHA" ] && git cat-file -e "$LAST_SHA^{tree}" 2>/dev/null; then
  if [ "$LAST_SHA" != "$TARGET_SHA" ]; then
    git symbolic-ref HEAD refs/heads/boat-build
    git update-ref refs/heads/boat-build "$LAST_SHA"
    git read-tree "$LAST_SHA"
    git update-index -q --refresh || true
    git read-tree -m -u "$LAST_SHA" "$TARGET_SHA" || git read-tree --reset -u "$TARGET_SHA"
  else
    git read-tree "$TARGET_SHA"
  fi
else
  git checkout -q -f -B boat-build "$TARGET_SHA"
fi

# Restore only tracked files modified or deleted remotely (preserving unchanged file mtimes).
git update-index -q --refresh || true
if ! git diff-files --quiet; then
  git diff-files --name-only -z | git checkout-index -f -z --stdin
fi

# Index is currently at TARGET_SHA (including synced untracked files), so git clean
# removes only stray non-ignored files while preserving .gitignore'd target/ & node_modules/.
git clean -fd -q

git update-ref refs/boat/last "$TARGET_SHA"
git symbolic-ref HEAD refs/heads/boat-build
git update-ref refs/heads/boat-build refs/boat/head
git read-tree refs/boat/head
`;
}

export function createStandaloneSeedBundle(repoRoot, realHead, tempDir) {
  const shallowDir = path.join(tempDir, "shallow-seed");
  const bundlePath = path.join(tempDir, "seed.bundle");
  fs.rmSync(shallowDir, { recursive: true, force: true });
  fs.mkdirSync(shallowDir, { recursive: true });
  // Init + depth-1 fetch handles normal branches, detached HEAD, and arbitrary --ref commits uniformly.
  runGit(["init", "-q"], { cwd: shallowDir });
  runGit(["fetch", "--depth", "1", "--upload-pack=git -c uploadpack.allowAnySHA1InWant=true upload-pack", `file://${repoRoot}`, realHead], { cwd: shallowDir });
  runGit(["update-ref", "refs/heads/boat-head", "FETCH_HEAD"], { cwd: shallowDir });
  runGit(["bundle", "create", bundlePath, "refs/heads/boat-head"], { cwd: shallowDir });
  return bundlePath;
}

export function findCommonBase(repoRoot, remoteCommits, realHead, { isShallow = false } = {}) {
  const remoteSet = new Set(remoteCommits);
  for (const sha of remoteCommits) {
    const exists = runGit(["cat-file", "-e", `${sha}^{commit}`], {
      cwd: repoRoot,
      allowFail: true,
    });
    if (exists.status !== 0) continue;
    const mb = runGit(["merge-base", sha, realHead], { cwd: repoRoot, allowFail: true });
    const candidate = mb.status === 0 ? mb.stdout.trim() : "";
    if (!/^[0-9a-f]{40}$/.test(candidate)) continue;
    // On shallow sandboxes, a merge-base older than the shallow boundary is absent remotely.
    if (isShallow && !remoteSet.has(candidate)) continue;
    return candidate;
  }
  return null;
}

export function parseProbeOutput(out) {
  const info = {
    remoteHome: null,
    hasRepo: false,
    isShallow: false,
    remoteHead: null,
    remoteLast: null,
    remoteClean: false,
    recentCommits: [],
  };
  let inRecent = false;
  for (const rawLine of String(out || "").split(/\r?\n/)) {
    const line = rawLine.trim();
    if (line === "RECENT_BEGIN") {
      inRecent = true;
      continue;
    }
    if (line === "RECENT_END") {
      inRecent = false;
      continue;
    }
    if (inRecent) {
      if (/^[0-9a-f]{40}$/.test(line)) info.recentCommits.push(line);
      continue;
    }
    if (line.startsWith("REMOTE_HOME=")) info.remoteHome = line.slice("REMOTE_HOME=".length) || null;
    else if (line === "HAS_REPO=1") info.hasRepo = true;
    else if (line === "IS_SHALLOW=true") info.isShallow = true;
    else if (line.startsWith("REMOTE_HEAD=")) info.remoteHead = line.slice("REMOTE_HEAD=".length) || null;
    else if (line.startsWith("REMOTE_LAST=")) info.remoteLast = line.slice("REMOTE_LAST=".length) || null;
    else if (line === "REMOTE_CLEAN=1") info.remoteClean = true;
  }
  return info;
}

export function buildProbeScript(remoteDir = DEFAULT_REMOTE_DIR) {
  return `
set -eu
echo "REMOTE_HOME=$HOME"
if [ ! -d "$HOME/${remoteDir}/.git" ]; then
  echo "HAS_REPO=0"
  exit 0
fi
cd "$HOME/${remoteDir}"
echo "HAS_REPO=1"
echo "IS_SHALLOW=$(git rev-parse --is-shallow-repository 2>/dev/null || echo false)"
echo "REMOTE_HEAD=$(git rev-parse --verify HEAD 2>/dev/null || true)"
echo "REMOTE_LAST=$(git rev-parse --verify refs/boat/last 2>/dev/null || true)"
if [ -z "$(git status --porcelain 2>/dev/null || true)" ]; then
  echo "REMOTE_CLEAN=1"
else
  echo "REMOTE_CLEAN=0"
fi
echo "RECENT_BEGIN"
git rev-list -n 200 HEAD 2>/dev/null || true
echo "RECENT_END"
`;
}
