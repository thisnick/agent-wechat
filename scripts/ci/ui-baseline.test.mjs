import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, readdir, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import {
  TRIGGER_PATHS,
  chooseBaseline,
  findBaseline,
  matchesPaths,
  pathDependencies,
  simulatorCrates,
  storedBaselines,
  workspacePathDependencies,
} from "./ui-baseline.mjs";

const root = resolve(import.meta.dirname, "../..");

test("the trigger paths match the UI screenshots workflow", async () => {
  const workflow = await readFile(join(root, ".github/workflows/ui-screenshots.yml"), "utf8");
  for (const event of ["pull_request", "push"]) {
    const block = workflow.split(`\n  ${event}:\n`)[1].split(/\n\S|\n  \w+:\n/)[0];
    const paths = [...block.split("paths:")[1].matchAll(/^\s+- '([^']+)'$/gm)].map((match) => match[1]);
    assert.deepEqual(paths, TRIGGER_PATHS, `${event} paths`);
  }
});

test("the nearest stored ancestor is used only if nothing since could change a screenshot", () => {
  const stored = new Set(["c", "e"]);
  assert.equal(chooseBaseline({ ancestors: ["a", "b", "c", "d", "e"], stored, touchedSince: () => false }), "c");
  assert.equal(chooseBaseline({ ancestors: ["a", "b", "c", "d", "e"], stored, touchedSince: (sha) => sha === "c" }), null, "an older baseline is staler still");
  assert.equal(chooseBaseline({ ancestors: ["a", "b"], stored, touchedSince: () => false }), null);
  assert.equal(chooseBaseline({ ancestors: ["c"], stored, touchedSince: () => true }), null);
});

test("stored baselines are read from ls-remote output", () => {
  const sha = (digit) => String(digit).repeat(40);
  const output = [`${sha(1)}\trefs/ui-baselines/${sha(2)}`, `${sha(3)}\trefs/ui-baselines/main`, `${sha(4)}\trefs/heads/${sha(5)}`, ""].join("\n");
  assert.deepEqual([...storedBaselines(output)], [sha(2)]);
});

/** A bare "origin" and a clone with commits; `commit(files)` writes files and commits them. */
async function repository() {
  const dir = await mkdtemp(join(tmpdir(), "ui-baseline-"));
  const env = { ...process.env, GIT_AUTHOR_NAME: "a", GIT_AUTHOR_EMAIL: "a@example.com", GIT_COMMITTER_NAME: "a", GIT_COMMITTER_EMAIL: "a@example.com" };
  const git = (cwd, ...args) =>
    execFileSync("git", ["-c", "push.negotiate=false", ...args], { cwd, env, encoding: "utf8", stdio: ["pipe", "pipe", "pipe"] }).trim();
  git(dir, "init", "--quiet", "--bare", "origin.git");
  git(dir, "init", "--quiet", "work");
  const work = join(dir, "work");
  git(work, "remote", "add", "origin", join(dir, "origin.git"));
  return {
    work,
    async commit(files) {
      for (const [path, text] of Object.entries(files)) {
        await mkdir(dirname(join(work, path)), { recursive: true });
        await writeFile(join(work, path), text);
      }
      git(work, "add", "-A");
      git(work, "commit", "--quiet", "-m", Object.keys(files).join(" "));
      return git(work, "rev-parse", "HEAD");
    },
    /** Stores a baseline holding `files` for main commit `sha`. */
    store(sha, files) {
      const entries = Object.entries(files).map(
        ([name, text]) => `100644 blob ${execFileSync("git", ["hash-object", "-w", "--stdin"], { cwd: work, input: text, encoding: "utf8" }).trim()}\t${name}`,
      );
      const tree = execFileSync("git", ["mktree"], { cwd: work, input: `${entries.join("\n")}\n`, encoding: "utf8" }).trim();
      const commit = execFileSync("git", ["commit-tree", tree, "-m", `UI screenshots of ${sha}`], { cwd: work, env, encoding: "utf8" }).trim();
      git(work, "push", "--quiet", "origin", `${commit}:refs/ui-baselines/${sha}`);
    },
  };
}

test("a pull request finds and extracts the baseline of the nearest unchanged ancestor", async () => {
  const repo = await repository();
  const first = await repo.commit({ "packages/client-ui/src/main.tsx": "v1" });
  repo.store(first, { "chat-list@desktop.png": "png v1", "README.md": "gallery" });
  await repo.commit({ "docs/index.md": "docs only" });
  await repo.commit({ "packages/client-ui/DESIGN.md": "client-ui docs only", "packages/client-ui/src/notes.md": "nested md" });
  const base = await repo.commit({ "packages/native-client-rust/crates/wx/src/main.rs": "not a trigger path" });

  const out = join(repo.work, "..", "out");
  assert.equal(await findBaseline(base, out, { cwd: repo.work }), first);
  assert.deepEqual((await readdir(out)).sort(), ["README.md", "chat-list@desktop.png"]);
  assert.equal(await readFile(join(out, "chat-list@desktop.png"), "utf8"), "png v1");

  // A later change to a trigger path makes the stored baseline stale.
  const changed = await repo.commit({ "packages/shared/src/index.ts": "sdk change" });
  assert.equal(await findBaseline(changed, join(repo.work, "..", "out2"), { cwd: repo.work }), null);

  // Its own baseline, once stored, is used.
  repo.store(changed, { "chat-list@desktop.png": "png v2" });
  const out3 = join(repo.work, "..", "out3");
  assert.equal(await findBaseline("HEAD", out3, { cwd: repo.work }), changed);
  assert.equal(await readFile(join(out3, "chat-list@desktop.png"), "utf8"), "png v2");

  // Moving a watched file out to an excluded or unwatched path invalidates the baseline.
  const git = (...args) =>
    execFileSync("git", ["-c", "push.negotiate=false", ...args], {
      cwd: repo.work,
      env: { ...process.env, GIT_AUTHOR_NAME: "a", GIT_AUTHOR_EMAIL: "a@example.com", GIT_COMMITTER_NAME: "a", GIT_COMMITTER_EMAIL: "a@example.com" },
      encoding: "utf8",
      stdio: ["pipe", "pipe", "pipe"],
    }).trim();
  git("mv", "packages/client-ui/src/main.tsx", "packages/client-ui/src/moved.md");
  git("commit", "--quiet", "-m", "move watched file to excluded md");
  assert.equal(await findBaseline("HEAD", join(repo.work, "..", "out4"), { cwd: repo.work }), null);
});

test("trigger paths are supported globs or exact files, and match like the workflow", () => {
  const supported = (pattern) => {
    const body = pattern.startsWith("!") ? pattern.slice(1) : pattern;
    if (!body.includes("*")) return true;
    if (body.endsWith("/**") && !body.slice(0, -3).includes("*")) return true;
    return /^[^*]+\/\*\*\/\*\.[^/*]+$/.test(body);
  };
  for (const path of TRIGGER_PATHS) assert.ok(supported(path), path);
  assert.ok(matchesPaths("packages/client-ui/src/main.tsx"));
  assert.ok(!matchesPaths("packages/client-ui/AGENTS.md"));
  assert.ok(!matchesPaths("packages/client-ui/DESIGN.md"));
  assert.ok(!matchesPaths("packages/client-ui/sub/README.md"));
  assert.ok(!matchesPaths("packages/client-ui/.md"));
  assert.ok(!matchesPaths("packages/client-ui/sub/.md"));
  assert.ok(matchesPaths("packages/client-ui/dir.md/index.tsx"));
  assert.ok(matchesPaths("packages/client-ui/README.mdx"));
  assert.ok(matchesPaths("packages/desktop/media-assets.json"));
  assert.ok(!matchesPaths("packages/desktop/src/main.rs"));
  assert.ok(!matchesPaths("packages/client-uix/file"));
  assert.ok(!matchesPaths("packages/client-uix/a.md"));
  // Patterns apply sequentially like GitHub Actions `paths:`.
  assert.ok(matchesPaths("a/keep.md", ["a/**", "!a/**/*.md", "a/keep.md"]));
  assert.ok(!matchesPaths("a/skip.md", ["!a/**/*.md"]));
});

test("local crate dependencies are read from dependency tables only", () => {
  const manifest = [
    "[package]",
    'name = "sim"',
    "[[bin]]",
    'path = "src/main.rs"',
    "[dependencies]",
    "serde.workspace = true",
    'core = { path = "../core" }',
    "shared.workspace = true # from the workspace",
    "[dependencies.store]",
    'path = "../store"',
    'features = ["x"]',
    "[target.'cfg(unix)'.dependencies]",
    'unixy = { path = "../unixy", optional = true }',
    "[build-dependencies]",
    'gen = { path = "../gen" }',
    "[dev-dependencies]",
    'testkit = { path = "../testkit" }',
  ].join("\n");
  assert.deepEqual(pathDependencies(manifest, new Map([["shared", "crates/shared"]])), [
    { path: "../core", base: "crate" },
    { path: "crates/shared", base: "workspace" },
    { path: "../store", base: "crate" },
    { path: "../unixy", base: "crate" },
    { path: "../gen", base: "crate" },
  ]);
  assert.deepEqual(
    [
      ...workspacePathDependencies(
        '[workspace]\nmembers = []\n[workspace.dependencies]\nserde = "1"\nshared = { path = "crates/shared", version = "1" }\n[profile.dev]\n',
      ),
    ],
    [["shared", "crates/shared"]],
  );
});

test("the simulator's crates are followed transitively", () => {
  const files = {
    "packages/native-client-rust/Cargo.toml": '[workspace.dependencies]\nshared = { path = "crates/shared" }\n',
    "packages/native-client-rust/crates/wechat-simulator/Cargo.toml":
      '[dependencies]\napi = { path = "../api" }\nshared.workspace = true\n[dev-dependencies]\nkit = { path = "../kit" }\n',
    "packages/native-client-rust/crates/api/Cargo.toml": '[dependencies]\ncore = { path = "../core" }\n',
    "packages/native-client-rust/crates/core/Cargo.toml": '[dependencies]\napi = { path = "../api" }\n',
    "packages/native-client-rust/crates/shared/Cargo.toml": "[dependencies]\n",
    "packages/native-client-rust/crates/kit/Cargo.toml": "[dependencies]\n",
  };
  assert.deepEqual(
    simulatorCrates((path) => files[path] ?? null),
    [
      "packages/native-client-rust/crates/api",
      "packages/native-client-rust/crates/core",
      "packages/native-client-rust/crates/shared",
      "packages/native-client-rust/crates/wechat-simulator",
    ],
  );
});

test("a change to a crate the simulator uses makes a stored baseline stale", async () => {
  const repo = await repository();
  const first = await repo.commit({
    "packages/native-client-rust/Cargo.toml": "[workspace]\n",
    "packages/native-client-rust/crates/wechat-simulator/Cargo.toml": '[dependencies]\nwechat-api = { path = "../wechat-api" }\n',
    "packages/native-client-rust/crates/wechat-api/Cargo.toml": "[dependencies]\n",
    "packages/native-client-rust/crates/wx/Cargo.toml": "[dependencies]\n",
  });
  repo.store(first, { "a@desktop.png": "png" });
  const unrelated = await repo.commit({ "packages/native-client-rust/crates/wx/src/main.rs": "cli only" });
  assert.equal(await findBaseline(unrelated, join(repo.work, "..", "o1"), { cwd: repo.work }), first);
  const seeded = await repo.commit({ "packages/native-client-rust/crates/wechat-api/src/seed.rs": "new seed data" });
  assert.equal(await findBaseline(seeded, join(repo.work, "..", "o2"), { cwd: repo.work }), null);
  const locked = await repo.commit({ "packages/native-client-rust/Cargo.lock": "bumped" });
  repo.store(seeded, { "a@desktop.png": "png 2" });
  assert.equal(await findBaseline(locked, join(repo.work, "..", "o3"), { cwd: repo.work }), null, "the lockfile counts too");
});
