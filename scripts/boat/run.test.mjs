import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { formatWaitCommand } from "./detached.mjs";
import {
  DEFAULT_BASE_NAME,
  DEFAULT_MAX_SINGLE_UNTRACKED_BYTES,
  EXIT_CODE_STILL_RUNNING,
  buildApplyScript,
  buildDetachedInspectScript,
  buildDetachedStartScript,
  buildLockAcquireScript,
  buildLockMarkStoppingScript,
  buildLockReleaseScript,
  buildRemoteCommandScript,
  createStandaloneSeedBundle,
  deriveSandboxName,
  filterUntrackedPaths,
  findCommonBase,
  generateJobId,
  parseArgs,
  parseBoatExecOutput,
  parseBundlePrerequisites,
  parseDetachedInspectOutput,
  parseDetachedStartOutput,
  parseJsonOutput,
  parseProbeOutput,
  parsePullSpec,
  parseRustToolchainChannel,
  pickSandboxAction,
  prepareLocalSync,
  resolvePreset,
  resolveStagingBaseDir,
  shellQuote,
  toPublicHttpsUrl,
  validateJobId,
} from "./run.mjs";

function runGit(cwd, args, env = process.env) {
  const res = spawnSync("git", args, { cwd, env, encoding: "utf8" });
  assert.equal(res.status, 0, `git ${args.join(" ")} failed: ${res.stderr}`);
  return res.stdout.trim();
}

function runBash(script) {
  const res = spawnSync("bash", ["-c", script], { encoding: "utf8" });
  assert.equal(res.status, 0, `bash failed (exit ${res.status}):\n${res.stderr}\n${res.stdout}`);
  return res.stdout;
}

test("parseArgs parses presets, passthrough commands, strict numeric flags, and lifecycle subcommands", () => {
  const preset = parseArgs(["--preset", "rust-lint", "--committed", "--type", "large", "--keep"]);
  assert.equal(preset.subcommand, "run");
  assert.equal(preset.preset, "rust-lint");
  assert.equal(preset.committed, true);
  assert.equal(preset.type, "large");
  assert.equal(preset.typeExplicit, true);
  assert.equal(preset.ttl, 3600);
  assert.equal(preset.keep, true);
  assert.equal(preset.withEnv, false);

  const passthrough = parseArgs([
    "--name",
    "aw-build-custom",
    "--exclude",
    "tmp-data",
    "--pull",
    "packages/native-client-rust/target/release/wx:./wx",
    "--",
    "cargo",
    "test",
    "--locked",
  ]);
  assert.equal(passthrough.name, "aw-build-custom");
  assert.equal(passthrough.type, "large");
  assert.equal(passthrough.typeExplicit, false);
  assert.deepEqual(passthrough.excludes, ["tmp-data"]);
  assert.deepEqual(passthrough.pulls, [{ remotePath: "packages/native-client-rust/target/release/wx", localPath: "./wx" }]);
  assert.deepEqual(passthrough.command, ["cargo", "test", "--locked"]);

  const seed = parseArgs(["seed", "--skip-warm-build"]);
  assert.equal(seed.subcommand, "seed");
  assert.equal(seed.skipWarmBuild, true);

  const refMode = parseArgs(["--ref", "origin/main", "--preset", "ts"]);
  assert.equal(refMode.ref, "origin/main");
  assert.equal(refMode.committed, true);

  assert.throws(() => parseArgs(["--unknown"]), /Unknown option/);
  assert.throws(() => parseArgs(["--ttl", "0"]), /integer >= 1/);
  assert.throws(() => parseArgs(["--ttl", "10m"]), /integer >= 1/);
  assert.throws(() => parseArgs(["--timeout", "5m"]), /integer >= 0/);
});

test("deriveSandboxName always hashes checkout path to avoid clone and seed-name collisions", () => {
  const feat = deriveSandboxName({
    branch: "feat/Voice_Fix#123",
    worktreePath: "/repo/clone-a",
  });
  assert.match(feat, /^aw-build-feat-voice-fix-123-[0-9a-f]{6}$/);

  const cloneA = deriveSandboxName({
    branch: "main",
    worktreePath: "/repo/clone-a",
  });
  const cloneB = deriveSandboxName({
    branch: "main",
    worktreePath: "/repo/clone-b",
  });
  assert.match(cloneA, /^aw-build-main-[0-9a-f]{6}$/);
  assert.notEqual(cloneA, cloneB);

  const baseBranch = deriveSandboxName({
    branch: "base",
    worktreePath: "/repo/clone-a",
  });
  assert.match(baseBranch, /^aw-build-base-[0-9a-f]{6}$/);
  assert.notEqual(baseBranch, DEFAULT_BASE_NAME);

  const detached = deriveSandboxName({
    branch: "HEAD",
    worktreePath: "/repo/clone-a",
  });
  assert.match(detached, /^aw-build-detached-[0-9a-f]{6}$/);
});

test("toPublicHttpsUrl normalizes https, scp-style ssh, and ssh:// remotes", () => {
  assert.equal(toPublicHttpsUrl("https://github.com/thisnick/agent-wechat"), "https://github.com/thisnick/agent-wechat.git");
  assert.equal(toPublicHttpsUrl("https://github.com/thisnick/agent-wechat.git"), "https://github.com/thisnick/agent-wechat.git");
  assert.equal(toPublicHttpsUrl("git@github.com:thisnick/agent-wechat.git"), "https://github.com/thisnick/agent-wechat.git");
  assert.equal(toPublicHttpsUrl("ssh://git@github.com/thisnick/agent-wechat.git"), "https://github.com/thisnick/agent-wechat.git");
  assert.equal(toPublicHttpsUrl("https://token@github.com/thisnick/agent-wechat.git"), null);
  assert.equal(toPublicHttpsUrl("/local/bare/repo.git"), null);
  assert.equal(toPublicHttpsUrl(null), null);
});

test("filterUntrackedPaths skips work/ by default and honors --include-work and --exclude", () => {
  const input = ["packages/shared/src/new.ts", "work/triage/dump.bin", "work/notes.md", "scratch/temp.log"];

  const def = filterUntrackedPaths(input);
  assert.deepEqual(def.included, ["packages/shared/src/new.ts", "scratch/temp.log"]);
  assert.deepEqual(def.skipped, ["work/triage/dump.bin", "work/notes.md"]);

  const withExclude = filterUntrackedPaths(input, { excludes: ["scratch/"] });
  assert.deepEqual(withExclude.included, ["packages/shared/src/new.ts"]);
  assert.deepEqual(withExclude.skipped, ["work/triage/dump.bin", "work/notes.md", "scratch/temp.log"]);

  const withWork = filterUntrackedPaths(input, { includeWork: true });
  assert.deepEqual(withWork.included, input);
  assert.deepEqual(withWork.skipped, []);
});

test("pickSandboxAction prioritizes reuse > resume > wait-transition > fork-base > create-fresh", () => {
  const baseStopped = {
    id: "bx_base",
    name: "aw-build-base",
    state: "stopped",
    snapshotAvailable: true,
    createdAt: "2026-11-27T01:00:00Z",
  };
  const branchRunning = {
    id: "bx_run",
    name: "aw-build-feat",
    state: "idle",
    createdAt: "2026-11-27T02:00:00Z",
  };
  const branchStopped = {
    id: "bx_stop",
    name: "aw-build-feat",
    state: "stopped",
    createdAt: "2026-11-27T01:30:00Z",
  };

  assert.equal(
    pickSandboxAction({
      sandboxes: [baseStopped, branchStopped, branchRunning],
      targetName: "aw-build-feat",
      baseName: "aw-build-base",
    }).action,
    "reuse-running",
  );

  assert.equal(
    pickSandboxAction({
      sandboxes: [baseStopped, branchStopped],
      targetName: "aw-build-feat",
      baseName: "aw-build-base",
    }).action,
    "resume",
  );

  const forkPlan = pickSandboxAction({
    sandboxes: [baseStopped],
    targetName: "aw-build-feat",
    baseName: "aw-build-base",
  });
  assert.equal(forkPlan.action, "fork-base");
  assert.equal(forkPlan.baseSandbox.id, "bx_base");

  assert.equal(
    pickSandboxAction({
      sandboxes: [baseStopped],
      targetName: "aw-build-feat",
      baseName: "aw-build-base",
      noFork: true,
    }).action,
    "create-fresh",
  );

  assert.equal(
    pickSandboxAction({
      sandboxes: [{ id: "bx_err", name: "aw-build-base", state: "error" }],
      targetName: "aw-build-feat",
      baseName: "aw-build-base",
    }).action,
    "create-fresh",
  );

  const stoppingPlan = pickSandboxAction({
    sandboxes: [{ id: "bx_stopping", name: "aw-build-feat", state: "stopping" }],
    targetName: "aw-build-feat",
    baseName: "aw-build-base",
  });
  assert.equal(stoppingPlan.action, "wait-transition");
  assert.equal(stoppingPlan.sandbox.id, "bx_stopping");

  const baseStoppingPlan = pickSandboxAction({
    sandboxes: [{ id: "bx_base_stopping", name: "aw-build-base", state: "stopping" }],
    targetName: "aw-build-feat",
    baseName: "aw-build-base",
  });
  assert.equal(baseStoppingPlan.action, "wait-transition");
  assert.equal(baseStoppingPlan.sandbox.id, "bx_base_stopping");

  const busyPlan = pickSandboxAction({
    sandboxes: [{ id: "bx_busy", name: "aw-build-feat", state: "busy" }],
    targetName: "aw-build-feat",
    baseName: "aw-build-base",
  });
  assert.equal(busyPlan.action, "busy");
  assert.equal(busyPlan.sandbox.id, "bx_busy");
});

test("parseJsonOutput and parseBoatExecOutput parse JSON/JSONL and reject malformed or failed exec output", () => {
  assert.deepEqual(parseJsonOutput('{"sandboxes":[]}'), { sandboxes: [] });
  const stream = ['{"event":"created","id":"bx_1"}', '{"event":"state","id":"bx_1","state":"ready"}', '{"event":"ready","id":"bx_1","state":"ready"}'].join(
    "\n",
  );
  assert.deepEqual(parseJsonOutput(stream), { event: "ready", id: "bx_1", state: "ready" });

  const ok = parseBoatExecOutput(`warning line\n${JSON.stringify({ stdout: "HAS_REPO=1\n", stderr: "", exitCode: 0, success: true })}\n`);
  assert.equal(ok.stdout, "HAS_REPO=1\n");
  assert.equal(ok.exitCode, 0);

  assert.throws(() => parseBoatExecOutput("plain text without json"), /Could not parse JSON/);
  assert.throws(() => parseBoatExecOutput('{"hello":"world"}'), /Unexpected non-exec JSON/);
  assert.throws(() => parseBoatExecOutput(JSON.stringify({ stdout: "", stderr: "boom", exitCode: 2, success: false })), /exit code 2[\s\S]*boom/);
  assert.throws(() => parseBoatExecOutput(JSON.stringify({ stdout: "", stderr: "", exitCode: 137, oomKilled: true })), /OOM-killed/);
  assert.throws(() => parseBoatExecOutput(JSON.stringify({ stdout: "", stderr: "", exitCode: 124, timedOut: true })), /timed out/);
});

test("parseRustToolchainChannel, resolvePreset, parsePullSpec, and shellQuote", () => {
  assert.equal(parseRustToolchainChannel('[toolchain]\nchannel = "1.93.1"\nprofile = "minimal"\n'), "1.93.1");
  assert.match(resolvePreset("rust-lint", "1.93.1"), /cargo \+1\.93\.1 fmt --all --check/);
  assert.throws(() => resolvePreset("nope", "1.93.1"), /Unknown preset/);
  assert.deepEqual(parsePullSpec("target/release/wx"), {
    remotePath: "target/release/wx",
    localPath: "wx",
  });
  assert.equal(shellQuote("a'b c"), "'a'\\''b c'");
});

test("stop/delete --dry-run do not invoke boat", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-fakebin-"));
  try {
    const fakeBoat = path.join(tmp, "boat");
    fs.writeFileSync(fakeBoat, '#!/usr/bin/env bash\necho "boat must not be called" >&2\nexit 99\n');
    fs.chmodSync(fakeBoat, 0o755);
    for (const sub of ["stop", "delete", "status"]) {
      const res = spawnSync(process.execPath, [path.resolve(import.meta.dirname, "run.mjs"), sub, "--name", "aw-build-dry", "--dry-run"], {
        cwd: path.resolve(import.meta.dirname, "../.."),
        encoding: "utf8",
        env: { ...process.env, PATH: `${tmp}:${process.env.PATH || ""}` },
      });
      assert.equal(res.status, 0, `${sub} --dry-run failed: ${res.stderr}`);
      const parsed = JSON.parse(res.stdout);
      assert.equal(parsed.subcommand, sub);
      assert.equal(parsed.targetName, "aw-build-dry");
    }

    // Running against the reserved seed sandbox name must fail before touching boat.
    const reserved = spawnSync(process.execPath, [path.resolve(import.meta.dirname, "run.mjs"), "--name", DEFAULT_BASE_NAME, "--", "true"], {
      cwd: path.resolve(import.meta.dirname, "../.."),
      encoding: "utf8",
      env: { ...process.env, PATH: `${tmp}:${process.env.PATH || ""}` },
    });
    assert.notEqual(reserved.status, 0);
    assert.match(reserved.stderr, /reserved for the warm seed sandbox/);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("remote run lock prevents concurrent runs, guards stop transitions, and supports resume/force-unlock", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-lock-"));
  try {
    const lockPath = path.join(tmp, "run.lock");
    assert.equal(parseArgs(["--force-unlock", "--preset", "rust-fmt"]).forceUnlock, true);

    const out1 = runBash(buildLockAcquireScript(lockPath, "run-1"));
    assert.match(out1, /LOCK_ACQUIRED=1/);

    const out2 = runBash(buildLockAcquireScript(lockPath, "run-2"));
    assert.match(out2, /LOCK_ACQUIRED=0/);
    assert.match(out2, /LOCK_HOLDER=active:run-1/);

    // Wrong owner cannot release or mark stopping.
    runBash(buildLockReleaseScript(lockPath, "run-2"));
    runBash(buildLockMarkStoppingScript(lockPath, "run-2"));
    assert.equal(fs.readFileSync(lockPath, "utf8").trim(), "active:run-1");

    // Marking stopping blocks concurrent reuse-running runs (allowStoppedLock=false),
    // but allows exactly one resuming run (allowStoppedLock=true) to reclaim it.
    runBash(buildLockMarkStoppingScript(lockPath, "run-1"));
    assert.equal(fs.readFileSync(lockPath, "utf8").trim(), "stopping:run-1");

    const blockedReuse = runBash(buildLockAcquireScript(lockPath, "run-reuse", { allowStoppedLock: false }));
    assert.match(blockedReuse, /LOCK_ACQUIRED=0/);
    assert.match(blockedReuse, /LOCK_HOLDER=stopping:run-1/);

    const resumedWinner = runBash(buildLockAcquireScript(lockPath, "run-resume-1", { allowStoppedLock: true }));
    assert.match(resumedWinner, /LOCK_ACQUIRED=1/);

    // A second concurrent resumer sees active:run-resume-1 (not stopping:*) and is refused.
    const resumedLoser = runBash(buildLockAcquireScript(lockPath, "run-resume-2", { allowStoppedLock: true }));
    assert.match(resumedLoser, /LOCK_ACQUIRED=0/);
    assert.match(resumedLoser, /LOCK_HOLDER=active:run-resume-1/);

    // Real owner releases lock cleanly (the --keep path).
    runBash(buildLockReleaseScript(lockPath, "run-resume-1"));
    assert.ok(!fs.existsSync(lockPath));

    // Force-unlock replaces a stale active lock.
    runBash(buildLockAcquireScript(lockPath, "stale-run"));
    const forced = runBash(buildLockAcquireScript(lockPath, "run-3", { forceUnlock: true }));
    assert.match(forced, /LOCK_ACQUIRED=1/);
    assert.equal(fs.readFileSync(lockPath, "utf8").trim(), "active:run-3");
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("parseProbeOutput extracts REMOTE_HOME on both missing and existing repos", () => {
  const missing = parseProbeOutput("REMOTE_HOME=/home/builder\nHAS_REPO=0\n");
  assert.equal(missing.remoteHome, "/home/builder");
  assert.equal(missing.hasRepo, false);

  const present = parseProbeOutput(
    "REMOTE_HOME=/home/builder\nHAS_REPO=1\nIS_SHALLOW=true\nREMOTE_HEAD=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nREMOTE_CLEAN=1\nRECENT_BEGIN\naaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nRECENT_END\n",
  );
  assert.equal(present.remoteHome, "/home/builder");
  assert.equal(present.hasRepo, true);
  assert.equal(present.isShallow, true);
  assert.equal(present.remoteClean, true);
  assert.deepEqual(present.recentCommits, ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]);
});

test("prepareLocalSync handles uncommitted edits, force-staged files, dangling symlinks, size guard, and worktrees", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-test-"));
  try {
    const repo = path.join(tmp, "repo");
    fs.mkdirSync(repo);

    runGit(repo, ["init", "-q"]);
    runGit(repo, ["config", "user.email", "test@example.com"]);
    runGit(repo, ["config", "user.name", "Test"]);
    runGit(repo, ["config", "diff.renames", "copies"]);
    fs.writeFileSync(path.join(repo, ".gitignore"), "*.ignored\n");
    fs.writeFileSync(path.join(repo, "keep.txt"), "v1\n");
    fs.writeFileSync(path.join(repo, "edit.txt"), "old\n");
    fs.writeFileSync(path.join(repo, "remove.txt"), "bye\n");
    runGit(repo, ["add", "-A"]);
    runGit(repo, ["commit", "-q", "-m", "init"]);

    const headBefore = runGit(repo, ["rev-parse", "HEAD"]);

    // Create uncommitted edit, deletion, copied staged file, force-staged ignored file,
    // dangling symlink, new untracked file, and untracked work/ scratch file.
    fs.writeFileSync(path.join(repo, "edit.txt"), "new\n");
    fs.unlinkSync(path.join(repo, "remove.txt"));
    fs.writeFileSync(path.join(repo, "keep-copy.txt"), "v1\n");
    runGit(repo, ["add", "keep-copy.txt"]);
    fs.writeFileSync(path.join(repo, "secret.ignored"), "force-staged\n");
    runGit(repo, ["add", "-f", "secret.ignored"]);
    fs.symlinkSync("missing-target", path.join(repo, "dangling-link"));
    runGit(repo, ["add", "dangling-link"]);
    fs.writeFileSync(path.join(repo, "added.txt"), "hello\n");
    fs.mkdirSync(path.join(repo, "work"), { recursive: true });
    fs.writeFileSync(path.join(repo, "work", "scratch.bin"), "ignored-by-default\n");

    const gitObjectsBefore = fs.readdirSync(path.join(repo, ".git", "objects")).sort();

    const sync = prepareLocalSync({
      repoRoot: repo,
      gitCommonDir: path.join(repo, ".git"),
      committed: false,
      ref: null,
      excludes: [],
      includeWork: false,
      allowLargeUntracked: false,
    });
    try {
      assert.equal(sync.realHead, headBefore);
      assert.equal(sync.isDirty, true);
      assert.equal(sync.summary.skippedUntrackedCount, 1);
      assert.deepEqual(sync.summary.skippedUntrackedRoots, ["work"]);

      const files = runGit(repo, ["ls-tree", "-r", "--name-only", sync.targetSha], sync.stageEnv).split("\n").sort();
      assert.deepEqual(files, [".gitignore", "added.txt", "dangling-link", "edit.txt", "keep-copy.txt", "keep.txt", "secret.ignored"]);

      // Verify local .git/objects was not mutated.
      const gitObjectsAfter = fs.readdirSync(path.join(repo, ".git", "objects")).sort();
      assert.deepEqual(gitObjectsAfter, gitObjectsBefore);
    } finally {
      sync.cleanup();
    }

    // Large untracked file guard rejects and cleans up tempDir.
    const bigFile = path.join(repo, "huge.bin");
    fs.writeFileSync(bigFile, Buffer.alloc(DEFAULT_MAX_SINGLE_UNTRACKED_BYTES + 1));
    assert.throws(
      () =>
        prepareLocalSync({
          repoRoot: repo,
          gitCommonDir: path.join(repo, ".git"),
          committed: false,
          ref: null,
          excludes: [],
          includeWork: false,
          allowLargeUntracked: false,
        }),
      /Refusing to sync large untracked file/,
    );
    fs.unlinkSync(bigFile);

    // Secondary worktree sync works using shared gitCommonDir.
    const wtDir = path.join(tmp, "wt");
    runGit(repo, ["worktree", "add", "-q", "-b", "wt-branch", wtDir, headBefore]);
    fs.writeFileSync(path.join(wtDir, "wt-only.txt"), "from-worktree\n");
    const wtCommonDir = path.resolve(wtDir, runGit(wtDir, ["rev-parse", "--git-common-dir"]));
    const wtSync = prepareLocalSync({
      repoRoot: wtDir,
      gitCommonDir: wtCommonDir,
      committed: false,
      ref: null,
      excludes: [],
      includeWork: false,
      allowLargeUntracked: false,
    });
    try {
      const wtFiles = runGit(wtDir, ["ls-tree", "-r", "--name-only", wtSync.targetSha], wtSync.stageEnv).split("\n").sort();
      assert.ok(wtFiles.includes("wt-only.txt"));
    } finally {
      wtSync.cleanup();
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("standalone seed bundle (with detached HEAD), shallow boundary checks, and mtime-preserving remote apply", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-sync-"));
  try {
    const localRepo = path.join(tmp, "local");
    const remoteRepo = path.join(tmp, "remote");
    fs.mkdirSync(localRepo);

    runGit(localRepo, ["init", "-q"]);
    runGit(localRepo, ["config", "user.email", "test@example.com"]);
    runGit(localRepo, ["config", "user.name", "Test"]);

    // Commit 1 -> Commit 2 -> Commit 3
    fs.writeFileSync(path.join(localRepo, "a.txt"), "a1\n");
    fs.writeFileSync(path.join(localRepo, "b.txt"), "b1\n");
    fs.writeFileSync(path.join(localRepo, "c.txt"), "c1\n");
    runGit(localRepo, ["add", "-A"]);
    runGit(localRepo, ["commit", "-q", "-m", "c1"]);
    const c1 = runGit(localRepo, ["rev-parse", "HEAD"]);

    fs.writeFileSync(path.join(localRepo, "a.txt"), "a2\n");
    runGit(localRepo, ["add", "-A"]);
    runGit(localRepo, ["commit", "-q", "-m", "c2"]);
    const c2 = runGit(localRepo, ["rev-parse", "HEAD"]);

    // Detach HEAD at c2 to verify createStandaloneSeedBundle handles detached HEAD & parent shallowing.
    runGit(localRepo, ["checkout", "-q", "--detach", c2]);

    // 1. Seed unpack + dirty incremental bundle on top of a depth-1 seed repo.
    fs.writeFileSync(path.join(localRepo, "a.txt"), "a2-dirty\n");
    fs.writeFileSync(path.join(localRepo, "new.txt"), "new1\n");
    const localSync1 = prepareLocalSync({
      repoRoot: localRepo,
      gitCommonDir: path.join(localRepo, ".git"),
      committed: false,
      ref: null,
      excludes: [],
      includeWork: false,
      allowLargeUntracked: false,
    });
    try {
      const seedBundle = createStandaloneSeedBundle(localRepo, c2, localSync1.tempDir);
      const dirtyBundle = path.join(localSync1.tempDir, "dirty.bundle");
      runGit(localRepo, ["bundle", "create", dirtyBundle, `^${c2}`, "refs/heads/boat-target"], localSync1.stageEnv);
      assert.deepEqual(parseBundlePrerequisites(dirtyBundle), [c2]);

      runGit(tmp, ["init", "-q", remoteRepo]);
      const apply1 = buildApplyScript({
        remoteDir: remoteRepo,
        needSeedReset: true,
        headAlreadyOnRemote: false,
        realHead: c2,
        isDirty: true,
        uploadedBundle: true,
        seedBundlePath: seedBundle,
        syncBundlePath: dirtyBundle,
      });
      runBash(apply1);

      assert.equal(runGit(remoteRepo, ["rev-parse", "HEAD"]), c2);
      assert.equal(runGit(remoteRepo, ["rev-parse", "--is-shallow-repository"]), "true");
      assert.equal(fs.readFileSync(path.join(remoteRepo, "a.txt"), "utf8"), "a2-dirty\n");
      assert.equal(fs.readFileSync(path.join(remoteRepo, "new.txt"), "utf8"), "new1\n");
    } finally {
      localSync1.cleanup();
    }

    // 2. Simulate remote command mutating tracked file `c.txt` while `b.txt` stays untouched.
    //    Ensure next sync reverts `c.txt` WITHOUT touching `b.txt`'s mtime!
    const oldTime = new Date("2021-01-01T00:00:00Z");
    fs.utimesSync(path.join(remoteRepo, "b.txt"), oldTime, oldTime);
    fs.writeFileSync(path.join(remoteRepo, "c.txt"), "remote-mutated\n");

    fs.writeFileSync(path.join(localRepo, "new.txt"), "new2\n");
    const localSync2 = prepareLocalSync({
      repoRoot: localRepo,
      gitCommonDir: path.join(localRepo, ".git"),
      committed: false,
      ref: null,
      excludes: [],
      includeWork: false,
      allowLargeUntracked: false,
    });
    try {
      const dirtyBundle2 = path.join(localSync2.tempDir, "dirty2.bundle");
      runGit(localRepo, ["bundle", "create", dirtyBundle2, `^${c2}`, "refs/heads/boat-target"], localSync2.stageEnv);
      const apply2 = buildApplyScript({
        remoteDir: remoteRepo,
        needSeedReset: false,
        headAlreadyOnRemote: true,
        realHead: c2,
        isDirty: true,
        uploadedBundle: true,
        syncBundlePath: dirtyBundle2,
      });
      runBash(apply2);

      // c.txt reverted to local state, new.txt updated, b.txt mtime preserved!
      assert.equal(fs.readFileSync(path.join(remoteRepo, "c.txt"), "utf8"), "c1\n");
      assert.equal(fs.readFileSync(path.join(remoteRepo, "new.txt"), "utf8"), "new2\n");
      assert.equal(Math.floor(fs.statSync(path.join(remoteRepo, "b.txt")).mtimeMs / 1000), Math.floor(oldTime.getTime() / 1000));
    } finally {
      localSync2.cleanup();
    }

    // 3. Shallow boundary check: amend c2 -> c2' (parent c1 is NOT on shallow remote).
    //    findCommonBase must return null when isShallow=true instead of returning absent c1!
    runGit(localRepo, ["checkout", "-q", "--", "."]);
    fs.unlinkSync(path.join(localRepo, "new.txt"));
    fs.writeFileSync(path.join(localRepo, "a.txt"), "a2-amended\n");
    runGit(localRepo, ["add", "a.txt"]);
    runGit(localRepo, ["commit", "-q", "--amend", "-m", "c2-amended"]);
    const c2Amended = runGit(localRepo, ["rev-parse", "HEAD"]);

    assert.equal(findCommonBase(localRepo, [c2], c2Amended, { isShallow: false }), c1);
    assert.equal(findCommonBase(localRepo, [c2], c2Amended, { isShallow: true }), null);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("setup.sh pins the same cargo-nextest version and SHA-256 digests as native-client.yml, and presets use nextest + doctests + tmpfs", () => {
  const repoRoot = path.resolve(import.meta.dirname, "../..");
  const setupSh = fs.readFileSync(path.join(repoRoot, "scripts/boat/setup.sh"), "utf8");
  const workflowYml = fs.readFileSync(path.join(repoRoot, ".github/workflows/native-client.yml"), "utf8");

  const wfVersion = workflowYml.match(/^\s*NEXTEST_VERSION:\s*(\S+)/m)?.[1];
  const setupVersion = setupSh.match(/^NEXTEST_VERSION="([^"]+)"/m)?.[1];
  assert.ok(wfVersion, "Expected NEXTEST_VERSION in native-client.yml");
  assert.equal(setupVersion, wfVersion);

  const wfShaLine = workflowYml.match(/^\s*NEXTEST_SHA256:.*'([0-9a-f]{64})'.*'([0-9a-f]{64})'/m);
  assert.ok(wfShaLine, "Expected aarch64 and x86_64 NEXTEST_SHA256 digests in native-client.yml");
  const [, wfArm64Sha, wfX64Sha] = wfShaLine;
  assert.equal(setupSh.match(/^NEXTEST_SHA256_AARCH64="([^"]+)"/m)?.[1], wfArm64Sha);
  assert.equal(setupSh.match(/^NEXTEST_SHA256_X86_64="([^"]+)"/m)?.[1], wfX64Sha);
  assert.match(setupSh, /export AW_TEST_TMPDIR=\/dev\/shm\/aw-tests/);

  const rustTest = resolvePreset("rust-test", "1.93.1");
  assert.match(rustTest, /TMPDIR="\$\{AW_TEST_TMPDIR:-\$\{TMPDIR:-\/tmp\}\}"/);
  assert.match(rustTest, /cargo \+1\.93\.1 nextest run --workspace --locked --profile ci --manifest-path packages\/native-client-rust\/Cargo\.toml/);
  assert.match(rustTest, /cargo \+1\.93\.1 test --workspace --locked --doc --manifest-path packages\/native-client-rust\/Cargo\.toml/);

  const verify = resolvePreset("verify", "1.93.1");
  assert.match(verify, /nextest run --workspace --locked --profile ci/);
  assert.match(verify, /cargo \+1\.93\.1 test --workspace --locked --doc/);
});

test("buildRemoteCommandScript removes stale CMakeCache.txt dirs while keeping valid caches and user shell semantics", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-cmake-"));
  try {
    const repo = path.join(tmp, "repo");
    const otherCheckout = path.join(tmp, "other/packages/native-client-rust/crates/foo");
    const validSrc = path.join(tmp, "cargo-registry/opusic-sys-0.4.0/opus");
    fs.mkdirSync(repo, { recursive: true });
    fs.mkdirSync(otherCheckout, { recursive: true });
    fs.mkdirSync(validSrc, { recursive: true });

    const target = path.join(repo, "packages/native-client-rust/target");
    const validBuild = path.join(target, "debug/build/opusic-sys-valid/out/build");
    const staleDirMismatch = path.join(target, "debug/build/opusic-sys-moved/out/build");
    const staleMissingSrc = path.join(target, "release/build/opusic-sys-missing/out/build");
    const staleOutsideRepo = path.join(target, "x86_64-unknown-linux-gnu/debug/build/local-sys-old/out/build");
    const staleMissingCcOut = path.join(target, "debug/build/opusic-sys-cc/out");

    for (const dir of [validBuild, staleDirMismatch, staleMissingSrc, staleOutsideRepo, path.join(staleMissingCcOut, "CMakeFiles")]) {
      fs.mkdirSync(dir, { recursive: true });
    }

    const validBuildReal = fs.realpathSync(validBuild);
    const staleMissingSrcReal = fs.realpathSync(staleMissingSrc);
    const staleOutsideRepoReal = fs.realpathSync(staleOutsideRepo);
    const staleMissingCcReal = fs.realpathSync(staleMissingCcOut);
    const validSrcReal = fs.realpathSync(validSrc);
    const otherCheckoutReal = fs.realpathSync(otherCheckout);

    fs.writeFileSync(
      path.join(validBuild, "CMakeCache.txt"),
      `CMAKE_CACHEFILE_DIR:INTERNAL=${validBuildReal}\nCMAKE_HOME_DIRECTORY:INTERNAL=${validSrcReal}\nCMAKE_C_COMPILER:FILEPATH=/bin/sh\n`,
    );
    fs.writeFileSync(
      path.join(staleDirMismatch, "CMakeCache.txt"),
      `CMAKE_CACHEFILE_DIR:INTERNAL=/home/old-sandbox/agent-wechat/packages/native-client-rust/target/debug/build/opusic-sys-moved/out/build\nCMAKE_HOME_DIRECTORY:INTERNAL=${validSrcReal}\n`,
    );
    fs.writeFileSync(
      path.join(staleMissingSrc, "CMakeCache.txt"),
      `CMAKE_CACHEFILE_DIR:INTERNAL=${staleMissingSrcReal}\nCMAKE_HOME_DIRECTORY:INTERNAL=/nonexistent/cargo/registry/opusic-sys\n`,
    );
    fs.writeFileSync(
      path.join(staleOutsideRepo, "CMakeCache.txt"),
      `CMAKE_CACHEFILE_DIR:INTERNAL=${staleOutsideRepoReal}\nCMAKE_HOME_DIRECTORY:INTERNAL=${otherCheckoutReal}\n`,
    );
    fs.writeFileSync(
      path.join(staleMissingCcOut, "CMakeCache.txt"),
      `CMAKE_CACHEFILE_DIR:INTERNAL=${staleMissingCcReal}\nCMAKE_HOME_DIRECTORY:INTERNAL=${validSrcReal}\nCMAKE_C_COMPILER:FILEPATH=/nonexistent/bin/cc\n`,
    );
    fs.writeFileSync(path.join(staleMissingCcOut, "libkeep.a"), "keep");

    // User command intentionally runs `false; echo after-false` to confirm `set -e` is not forced.
    const script = buildRemoteCommandScript("false; echo after-false");
    const res = spawnSync("bash", ["-c", script], {
      cwd: repo,
      encoding: "utf8",
      env: { ...process.env, HOME: path.join(tmp, "empty-home") },
    });
    assert.equal(res.status, 0, `wrapper failed:\n${res.stderr}\n${res.stdout}`);
    assert.match(res.stdout, /after-false/);

    // Valid cache preserved; all four stale caches removed.
    assert.ok(fs.existsSync(path.join(validBuild, "CMakeCache.txt")));
    assert.ok(!fs.existsSync(staleDirMismatch));
    assert.ok(!fs.existsSync(staleMissingSrc));
    assert.ok(!fs.existsSync(staleOutsideRepo));
    assert.ok(!fs.existsSync(path.join(staleMissingCcOut, "CMakeCache.txt")));
    assert.ok(!fs.existsSync(path.join(staleMissingCcOut, "CMakeFiles")));
    assert.ok(fs.existsSync(path.join(staleMissingCcOut, "libkeep.a")));
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("dot-directories such as packages/native-client-rust/.config/nextest.toml sync in both untracked and committed modes", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-dotconfig-"));
  try {
    const localRepo = path.join(tmp, "local");
    const remoteRepo = path.join(tmp, "remote");
    fs.mkdirSync(localRepo, { recursive: true });

    runGit(localRepo, ["init", "-q"]);
    runGit(localRepo, ["config", "user.email", "test@example.com"]);
    runGit(localRepo, ["config", "user.name", "Test"]);
    fs.writeFileSync(path.join(localRepo, "README.md"), "init\n");
    runGit(localRepo, ["add", "-A"]);
    runGit(localRepo, ["commit", "-q", "-m", "init"]);
    const c1 = runGit(localRepo, ["rev-parse", "HEAD"]);

    // 1. Untracked .config/nextest.toml syncs into remote checkout.
    const nextestRel = "packages/native-client-rust/.config/nextest.toml";
    fs.mkdirSync(path.dirname(path.join(localRepo, nextestRel)), { recursive: true });
    fs.writeFileSync(path.join(localRepo, nextestRel), "[profile.ci]\nfail-fast = false\n");

    const dirtySync = prepareLocalSync({
      repoRoot: localRepo,
      gitCommonDir: path.join(localRepo, ".git"),
      committed: false,
      ref: null,
      excludes: [],
      includeWork: false,
      allowLargeUntracked: false,
      stagingBaseDir: path.join(tmp, "staging"),
    });
    try {
      const seedBundle = createStandaloneSeedBundle(localRepo, c1, dirtySync.tempDir);
      const dirtyBundle = path.join(dirtySync.tempDir, "dirty.bundle");
      runGit(localRepo, ["bundle", "create", dirtyBundle, `^${c1}`, "refs/heads/boat-target"], dirtySync.stageEnv);

      runGit(tmp, ["init", "-q", remoteRepo]);
      runBash(
        buildApplyScript({
          remoteDir: remoteRepo,
          needSeedReset: true,
          headAlreadyOnRemote: false,
          realHead: c1,
          isDirty: true,
          uploadedBundle: true,
          seedBundlePath: seedBundle,
          syncBundlePath: dirtyBundle,
        }),
      );
      assert.equal(fs.readFileSync(path.join(remoteRepo, nextestRel), "utf8"), "[profile.ci]\nfail-fast = false\n");
    } finally {
      dirtySync.cleanup();
    }

    // 2. Commit .config/nextest.toml, delete it remotely, and verify committed sync restores it.
    runGit(localRepo, ["add", nextestRel]);
    runGit(localRepo, ["commit", "-q", "-m", "add nextest config"]);
    const c2 = runGit(localRepo, ["rev-parse", "HEAD"]);
    fs.rmSync(path.join(remoteRepo, "packages/native-client-rust/.config"), { recursive: true, force: true });

    const committedSync = prepareLocalSync({
      repoRoot: localRepo,
      gitCommonDir: path.join(localRepo, ".git"),
      committed: true,
      ref: null,
      excludes: [],
      includeWork: false,
      allowLargeUntracked: false,
      stagingBaseDir: path.join(tmp, "staging"),
    });
    try {
      const incBundle = path.join(committedSync.tempDir, "sync.bundle");
      runGit(localRepo, ["bundle", "create", incBundle, `^${c1}`, "refs/heads/boat-head"], committedSync.stageEnv);
      runBash(
        buildApplyScript({
          remoteDir: remoteRepo,
          needSeedReset: false,
          headAlreadyOnRemote: false,
          realHead: c2,
          isDirty: false,
          uploadedBundle: true,
          syncBundlePath: incBundle,
        }),
      );
      assert.equal(fs.readFileSync(path.join(remoteRepo, nextestRel), "utf8"), "[profile.ci]\nfail-fast = false\n");
    } finally {
      committedSync.cleanup();
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("resolveStagingBaseDir prefers AW_BOAT_TMPDIR > TMPDIR > $HOME/.cache/aw-boat-tmp and prepareLocalSync cleans up", () => {
  assert.equal(
    resolveStagingBaseDir({
      env: { AW_BOAT_TMPDIR: "/disk/custom", TMPDIR: "/tmp/env" },
      homeDir: "/home/alice",
      tmpDir: "/tmp",
    }),
    "/disk/custom",
  );
  assert.equal(
    resolveStagingBaseDir({
      env: { AW_BOAT_TMPDIR: "   ", TMPDIR: "/disk/tmpdir" },
      homeDir: "/home/alice",
      tmpDir: "/tmp",
    }),
    "/disk/tmpdir",
  );
  assert.equal(
    resolveStagingBaseDir({
      env: {},
      homeDir: "/home/alice",
      tmpDir: "/tmp",
    }),
    path.join("/home/alice", ".cache", "aw-boat-tmp"),
  );
  assert.equal(
    resolveStagingBaseDir({
      env: {},
      homeDir: "",
      tmpDir: "/tmp",
    }),
    "/tmp",
  );

  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-stage-"));
  try {
    const repo = path.join(tmp, "repo");
    const customBase = path.join(tmp, "nested", "disk-cache");
    fs.mkdirSync(repo, { recursive: true });
    runGit(repo, ["init", "-q"]);
    runGit(repo, ["config", "user.email", "test@example.com"]);
    runGit(repo, ["config", "user.name", "Test"]);
    fs.writeFileSync(path.join(repo, "file.txt"), "ok\n");
    runGit(repo, ["add", "-A"]);
    runGit(repo, ["commit", "-q", "-m", "init"]);

    const sync = prepareLocalSync({
      repoRoot: repo,
      gitCommonDir: path.join(repo, ".git"),
      committed: true,
      ref: null,
      excludes: [],
      includeWork: false,
      allowLargeUntracked: false,
      stagingBaseDir: customBase,
    });
    assert.equal(path.dirname(sync.tempDir), customBase);
    assert.ok(fs.existsSync(sync.tempDir));
    sync.cleanup();
    assert.ok(!fs.existsSync(sync.tempDir));
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("parseArgs validates detached flags, attach/status shorthands, and dry-run never invokes boat", () => {
  const detached = parseArgs(["--detach", "--job-id", "verify-1", "--preset", "verify", "--json"]);
  assert.equal(detached.subcommand, "run");
  assert.equal(detached.detach, true);
  assert.equal(detached.keep, false);
  assert.equal(detached.jobId, "verify-1");
  assert.equal(detached.json, true);

  const attached = parseArgs(["--attach", "verify-1", "--wait-timeout", "180", "--poll-interval", "5", "--pull", "a:b"]);
  assert.equal(attached.subcommand, "wait");
  assert.equal(attached.jobId, "verify-1");
  assert.equal(attached.waitTimeout, 180);
  assert.equal(attached.pollInterval, 5);
  assert.deepEqual(attached.pulls, [{ remotePath: "a", localPath: "b" }]);

  const attachSub = parseArgs(["attach", "--job-id", "verify-2"]);
  assert.equal(attachSub.subcommand, "wait");
  assert.equal(attachSub.jobId, "verify-2");

  const statusShorthand = parseArgs(["--status", "verify-1", "--tail", "40"]);
  assert.equal(statusShorthand.subcommand, "logs");
  assert.equal(statusShorthand.jobId, "verify-1");
  assert.equal(statusShorthand.tail, 40);

  assert.equal(validateJobId("job-20261209_1.a"), "job-20261209_1.a");
  assert.match(generateJobId(new Date("2026-12-09T21:45:00Z")), /^job-20261209T214500Z-[0-9a-f]{4}$/);
  assert.throws(() => validateJobId("../bad"), /Invalid job ID/);
  assert.throws(() => validateJobId("has/slash"), /Invalid job ID/);
  assert.throws(() => parseArgs(["seed", "--detach"]), /--detach is only valid/);
  assert.throws(() => parseArgs(["--attach", "a", "--status", "b"]), /Cannot combine/);
  assert.throws(() => parseArgs(["wait", "--preset", "ts"]), /Do not pass --preset/);
  assert.throws(() => parseArgs(["wait", "--poll-interval", "0"]), /integer >= 1/);
  assert.equal(EXIT_CODE_STILL_RUNNING, 124);

  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-detached-dry-"));
  try {
    const fakeBoat = path.join(tmp, "boat");
    fs.writeFileSync(fakeBoat, '#!/usr/bin/env bash\necho "boat must not be called" >&2\nexit 99\n');
    fs.chmodSync(fakeBoat, 0o755);
    const runCases = [
      ["--detach", "--job-id", "dry-job", "--name", "aw-build-dry", "--dry-run", "--", "echo", "hi"],
      ["wait", "--name", "aw-build-dry", "--job-id", "dry-job", "--wait-timeout", "120", "--dry-run"],
      ["--attach", "dry-job", "--name", "aw-build-dry", "--dry-run"],
      ["--status", "dry-job", "--name", "aw-build-dry", "--dry-run"],
    ];
    for (const cliArgs of runCases) {
      const res = spawnSync(process.execPath, [path.resolve(import.meta.dirname, "run.mjs"), ...cliArgs], {
        cwd: path.resolve(import.meta.dirname, "../.."),
        encoding: "utf8",
        env: { ...process.env, PATH: `${tmp}:${process.env.PATH || ""}`, AW_BOAT_TMPDIR: path.join(tmp, "stage") },
      });
      assert.equal(res.status, 0, `${cliArgs.join(" ")} failed: ${res.stderr}`);
      const parsed = JSON.parse(res.stdout);
      assert.equal(parsed.targetName, "aw-build-dry");
      assert.equal(parsed.jobId, "dry-job");
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("detached job runner executes asynchronously, preserves tricky logs, streams by offset, releases lock, and detects lost jobs", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-detached-"));
  try {
    const repoDir = path.join(tmp, "repo");
    const stateDir = path.join(tmp, "state");
    const lockPath = path.join(tmp, "run.lock");
    fs.mkdirSync(repoDir, { recursive: true });

    const jobId = "test-job-1";
    const lockRunId = `detached-${jobId}`;
    assert.match(runBash(buildLockAcquireScript(lockPath, lockRunId)), /LOCK_ACQUIRED=1/);

    // Command prints a line mimicking parser output, sleeps briefly, prints a second line, then exits 7.
    const remoteCmd = 'echo "JOB_STATE=lost"; echo "line-1"; sleep 0.35; echo "line-2"; exit 7';
    const startOut = runBash(
      buildDetachedStartScript({
        jobId,
        remoteRepoPath: repoDir,
        remoteCmd,
        lockPath,
        lockRunId,
        stateDir,
        cleanStaleCmake: false,
      }),
    );
    const started = parseDetachedStartOutput(startOut);
    assert.equal(started.jobId, jobId);
    assert.ok(started.pid > 0);
    assert.equal(started.logPath, path.join(stateDir, "jobs", jobId, "output.log"));

    // Poll using incremental byte offset until completed (omitting jobId verifies `latest` resolution).
    let offset = 0;
    let combinedLog = "";
    let finalInfo = null;
    for (let attempt = 0; attempt < 40; attempt += 1) {
      const inspectOut = runBash(buildDetachedInspectScript({ jobId: null, stateDir, logOffset: offset }));
      const info = parseDetachedInspectOutput(inspectOut);
      assert.equal(info.found, true);
      assert.equal(info.jobId, jobId);
      combinedLog += info.logText;
      offset = info.nextOffset;
      if (info.state === "completed" && offset >= info.logBytes) {
        finalInfo = info;
        break;
      }
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50);
    }

    assert.ok(finalInfo, "Detached job did not complete in time");
    assert.equal(finalInfo.state, "completed");
    assert.equal(finalInfo.exitCode, 7);
    assert.equal(finalInfo.command, remoteCmd);
    assert.match(combinedLog, /JOB_STATE=lost\nline-1\nline-2\n/);

    // Lock must have been released automatically by the detached runner's EXIT trap.
    assert.ok(!fs.existsSync(lockPath), "Expected detached runner to release remote lock on exit");

    // Tail inspection mode returns only the last N lines.
    const tailInfo = parseDetachedInspectOutput(runBash(buildDetachedInspectScript({ jobId, stateDir, tailLines: 1 })));
    assert.equal(tailInfo.logText, "line-2\n");

    // A job whose PID is gone without writing exit_code reports state === "lost".
    const lostDir = path.join(stateDir, "jobs", "lost-job");
    fs.mkdirSync(lostDir, { recursive: true });
    fs.writeFileSync(path.join(lostDir, "pid"), "99999999\n");
    fs.writeFileSync(path.join(lostDir, "started_at"), "1700000000\n");
    fs.writeFileSync(path.join(lostDir, "output.log"), "partial\n");
    const lostInfo = parseDetachedInspectOutput(runBash(buildDetachedInspectScript({ jobId: "lost-job", stateDir })));
    assert.equal(lostInfo.found, true);
    assert.equal(lostInfo.state, "lost");
    assert.equal(lostInfo.exitCode, null);
    assert.equal(lostInfo.logText, "partial\n");
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("CLI wait/status handles running timeout (exit 124), --status inspection, and completion with --pull + auto-stop", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-boat-waitcli-"));
  try {
    const fakeHome = path.join(tmp, "remote-home");
    const remoteRepo = path.join(fakeHome, "agent-wechat");
    const pullDest = path.join(tmp, "pulled.txt");
    const stopLog = path.join(tmp, "stops.log");
    const extendLog = path.join(tmp, "extends.log");
    const mockLockPath = path.join(tmp, "mock-run.lock");
    fs.mkdirSync(remoteRepo, { recursive: true });
    fs.writeFileSync(path.join(remoteRepo, "artifact.txt"), "built-artifact\n");

    // Fake `boat` CLI that executes `boat exec` locally with HOME=fakeHome, redirects
    // `/tmp/aw-boat-run.lock` into tmp, handles `list`, `extend`, `scp`, and logs `stop`.
    const fakeBoat = path.join(tmp, "boat");
    fs.writeFileSync(
      fakeBoat,
      `#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const args = process.argv.slice(2).filter((a) => a !== "--no-update");
const cmd = args[0];
if (cmd === "list") {
  console.log(JSON.stringify({ sandboxes: [{ id: "bx_mock1", name: "aw-build-mock", state: "idle", type: "large" }] }));
  process.exit(0);
}
if (cmd === "extend") {
  fs.appendFileSync(${JSON.stringify(extendLog)}, args.join(" ") + "\\n");
  process.exit(0);
}
if (cmd === "stop") {
  fs.appendFileSync(${JSON.stringify(stopLog)}, args.join(" ") + "\\n");
  process.exit(0);
}
if (cmd === "scp") {
  const [, src, dst] = args;
  const srcPath = src.replace(/^[^:]+:/, "");
  fs.copyFileSync(srcPath, dst);
  process.exit(0);
}
if (cmd === "exec") {
  const dashIdx = args.indexOf("--");
  const script = args[dashIdx + 3].replaceAll("/tmp/aw-boat-run.lock", ${JSON.stringify(mockLockPath)});
  const res = spawnSync("bash", ["-lc", script], {
    encoding: "utf8",
    env: { ...process.env, HOME: ${JSON.stringify(fakeHome)} },
  });
  console.log(JSON.stringify({ stdout: res.stdout || "", stderr: res.stderr || "", exitCode: res.status ?? 1, success: res.status === 0 }));
  process.exit(0);
}
process.exit(1);
`,
    );
    fs.chmodSync(fakeBoat, 0o755);

    const runCli = (cliArgs) =>
      spawnSync(process.execPath, [path.resolve(import.meta.dirname, "run.mjs"), ...cliArgs], {
        cwd: path.resolve(import.meta.dirname, "../.."),
        encoding: "utf8",
        env: { ...process.env, PATH: `${tmp}:${process.env.PATH || ""}` },
      });

    // Seed a detached job directly into fakeHome using buildDetachedStartScript (sleeps 1.2s, exits 0).
    const startScript = buildDetachedStartScript({
      jobId: "mock-job",
      remoteRepoPath: remoteRepo,
      remoteCmd: 'echo "starting"; sleep 1.2; echo "finished"',
      lockPath: mockLockPath,
      lockRunId: "detached-mock-job",
      cleanStaleCmake: false,
    });
    fs.writeFileSync(mockLockPath, "active:detached-mock-job\n");
    const startRes = spawnSync("bash", ["-c", startScript], {
      encoding: "utf8",
      env: { ...process.env, HOME: fakeHome },
    });
    assert.equal(startRes.status, 0, startRes.stderr);

    // 1. Non-blocking --status succeeds (exit 0) and does NOT stop sandbox.
    const statusRes = runCli(["--status", "mock-job", "--name", "aw-build-mock", "--json"]);
    assert.equal(statusRes.status, 0, statusRes.stderr);
    const statusJson = JSON.parse(statusRes.stdout);
    assert.equal(statusJson.jobId, "mock-job");
    assert.equal(statusJson.state, "running");
    assert.ok(!fs.existsSync(stopLog));

    // 2. Bounded wait with --wait-timeout 0 returns 124 (still running), refreshes TTL, and does NOT stop sandbox.
    const timeoutRes = runCli(["wait", "--name", "aw-build-mock", "--job-id", "mock-job", "--wait-timeout", "0", "--ttl", "7200", "--json"]);
    assert.equal(timeoutRes.status, EXIT_CODE_STILL_RUNNING, timeoutRes.stderr);
    assert.ok(!fs.existsSync(stopLog));
    assert.match(fs.readFileSync(extendLog, "utf8"), /extend bx_mock1 --ttl 7200/);

    // 3. Wait until completion with --pull: exits 0, pulls artifact, acquires stopping lock, and stops sandbox.
    const doneRes = runCli([
      "wait",
      "--name",
      "aw-build-mock",
      "--job-id",
      "mock-job",
      "--wait-timeout",
      "10",
      "--poll-interval",
      "1",
      "--pull",
      `artifact.txt:${pullDest}`,
      "--json",
    ]);
    assert.equal(doneRes.status, 0, `${doneRes.stderr}\n${doneRes.stdout}`);
    const doneJson = JSON.parse(doneRes.stdout);
    assert.equal(doneJson.state, "completed");
    assert.equal(doneJson.exitCode, 0);
    assert.equal(doneJson.sandboxStopped, true);
    assert.equal(fs.readFileSync(pullDest, "utf8"), "built-artifact\n");
    assert.match(fs.readFileSync(stopLog, "utf8"), /stop bx_mock1 -y/);
    assert.match(fs.readFileSync(mockLockPath, "utf8"), /^stopping:wait-stop-/);

    // 4. If another run holds the lock when wait inspects a completed job, wait must NOT stop the sandbox.
    fs.rmSync(stopLog, { force: true });
    fs.writeFileSync(mockLockPath, "active:other-live-run\n");
    const lockedWait = runCli(["wait", "--name", "aw-build-mock", "--job-id", "mock-job", "--wait-timeout", "10", "--json"]);
    assert.equal(lockedWait.status, 0, lockedWait.stderr);
    const lockedJson = JSON.parse(lockedWait.stdout);
    assert.equal(lockedJson.sandboxStopped, false);
    assert.ok(!fs.existsSync(stopLog));
    assert.equal(fs.readFileSync(mockLockPath, "utf8"), "active:other-live-run\n");

    // 5. Inspecting an already-completed job in non-JSON wait mode prints the header only once.
    const singleHeader = runCli(["wait", "--name", "aw-build-mock", "--job-id", "mock-job", "--wait-timeout", "10", "--keep"]);
    assert.equal(singleHeader.status, 0, singleHeader.stderr);
    const headerMatches = singleHeader.stdout.match(/\[boat\] Job mock-job on aw-build-mock/g) || [];
    assert.equal(headerMatches.length, 1);

    // 6. A lost (SIGKILLed) job's wait releases its stale `detached-<jobId>` lock without touching other locks.
    const lostJobDir = path.join(fakeHome, ".local/share/agent-wechat-boat/jobs/lost-oom");
    fs.mkdirSync(lostJobDir, { recursive: true });
    fs.writeFileSync(path.join(lostJobDir, "pid"), "99999999\n");
    fs.writeFileSync(path.join(lostJobDir, "started_at"), "1700000000\n");
    fs.writeFileSync(mockLockPath, "active:detached-lost-oom\n");
    const lostWait = runCli(["wait", "--name", "aw-build-mock", "--job-id", "lost-oom", "--wait-timeout", "1", "--json"]);
    assert.equal(lostWait.status, 1);
    assert.ok(!fs.existsSync(mockLockPath), "lost job wait should release detached-lost-oom lock");

    // 7. A mismatched kernel boot_id reports `lost` even if the recorded PID now belongs to another live process.
    if (fs.existsSync("/proc/sys/kernel/random/boot_id")) {
      const rebootJobDir = path.join(fakeHome, ".local/share/agent-wechat-boat/jobs/rebooted-job");
      fs.mkdirSync(rebootJobDir, { recursive: true });
      fs.writeFileSync(path.join(rebootJobDir, "pid"), `${process.pid}\n`);
      fs.writeFileSync(path.join(rebootJobDir, "boot_id"), "00000000-0000-0000-0000-000000000000\n");
      fs.writeFileSync(path.join(rebootJobDir, "started_at"), "1700000000\n");
      fs.writeFileSync(mockLockPath, "active:detached-rebooted-job\n");
      const rebootWait = runCli(["wait", "--name", "aw-build-mock", "--job-id", "rebooted-job", "--wait-timeout", "1", "--json"]);
      assert.equal(rebootWait.status, 1);
      assert.equal(JSON.parse(rebootWait.stdout).state, "lost");
      assert.ok(!fs.existsSync(mockLockPath), "rebooted lost job wait should release stale lock");
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test("detached scripts release lock before writing exit_code, bound chunk reads, reject --timeout, and quote wait args", () => {
  const startScript = buildDetachedStartScript({
    jobId: "order-test",
    remoteRepoPath: "/home/dev/agent-wechat",
    remoteCmd: "echo ok",
    lockRunId: "detached-order-test",
  });
  const releaseIdx = startScript.indexOf('rm -f "$LOCK_STATE"');
  const exitWriteIdx = startScript.indexOf('mv -f "$JOB_DIR/exit_code.tmp" "$JOB_DIR/exit_code"');
  assert.ok(releaseIdx > 0 && exitWriteIdx > releaseIdx, "lock must be released before exit_code is atomically published");
  const lastReleaseIdx = startScript.lastIndexOf('rm -f "$LOCK_STATE"');
  const lastExitWriteIdx = startScript.lastIndexOf('mv -f "$JOB_DIR/exit_code.tmp" "$JOB_DIR/exit_code"');
  assert.ok(lastReleaseIdx > 0 && lastExitWriteIdx > lastReleaseIdx, "main path must also release lock before publishing exit_code");

  const inspectScript = buildDetachedInspectScript({ jobId: "order-test", logOffset: 10, maxChunkBytes: 64 });
  assert.match(inspectScript, /head -c "\$READ_LEN"/);
  assert.match(inspectScript, /NEXT_OFFSET=\$\(\(OFFSET \+ READ_LEN\)\)/);

  assert.throws(() => parseArgs(["--detach", "--timeout", "60", "--", "echo", "hi"]), /--timeout cannot be combined with --detach/);

  const waitCmd = formatWaitCommand("aw-build-main", "job-1", {
    ttl: 7200,
    pulls: [{ remotePath: "out/a b.bin", localPath: "/tmp/my dir/a b.bin" }],
  });
  assert.match(waitCmd, /--ttl 7200/);
  assert.match(waitCmd, /--pull 'out\/a b\.bin:\/tmp\/my dir\/a b\.bin'/);
  assert.doesNotMatch(formatWaitCommand("aw-build-main", "job-1", { ttl: 3600 }), /--ttl/);

  // resolveStagingBaseDir must not fail or call homedir when AW_BOAT_TMPDIR or TMPDIR is set.
  assert.equal(resolveStagingBaseDir({ env: { AW_BOAT_TMPDIR: "/custom/tmp" } }), "/custom/tmp");
  assert.equal(resolveStagingBaseDir({ env: { TMPDIR: "/env/tmp" } }), "/env/tmp");
  assert.equal(resolveStagingBaseDir({ env: {}, homeDir: "", tmpDir: "/fallback/tmp" }), "/fallback/tmp");
});
