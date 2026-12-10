import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { gunzipSync, gzipSync } from "node:zlib";

import { applyScript, desktopCommand, parseArgs, parseLastJson, parseShot, splitChunks } from "./run.mjs";

test("parseArgs reads options, shots, pulls and the command after --", () => {
  const opts = parseArgs(["--lifetime", "20m", "--setup", "rust", "--shot", "a.png@7", "--shot", "b.png", "--pull", "x/y:z", "--", "cargo", "test"]);
  assert.equal(opts.subcommand, "run");
  assert.equal(opts.lifetime, "20m");
  assert.equal(opts.setup, "rust");
  assert.deepEqual(opts.shots, [
    { file: "a.png", afterSeconds: 7 },
    { file: "b.png", afterSeconds: null },
  ]);
  assert.deepEqual(opts.pulls, [{ remote: "x/y", local: "z" }]);
  assert.deepEqual(opts.command, ["cargo", "test"]);
  assert.equal(parseArgs(["shot", "now.png"]).file, "now.png");
  assert.throws(() => parseArgs([]), /Give a command/);
  assert.throws(() => parseArgs(["shot"]), /file name/);
  assert.throws(() => parseArgs(["--setup", "python", "--", "ls"]), /--setup/);
  assert.throws(() => parseArgs(["--bogus", "--", "ls"]), /Unknown option/);
  assert.throws(() => parseArgs(["--shot", "--", "ls"]), /requires a value/);
  assert.throws(() => parseArgs(["--timeout", "90m", "--", "ls"]), /--timeout/);
  assert.throws(() => parseArgs(["--lifetime", "soon", "--", "ls"]), /--lifetime/);
});

test("parseShot keeps an @ in the file name unless seconds follow it", () => {
  assert.deepEqual(parseShot("me@home.png"), { file: "me@home.png", afterSeconds: null });
  assert.deepEqual(parseShot("me@home.png@3"), { file: "me@home.png", afterSeconds: 3 });
});

test("parseLastJson finds the result among the notes the CLI prints", () => {
  assert.deepEqual(parseLastJson('waiting\n{"state":"active"}\nnote: upgrade available'), { state: "active" });
  assert.equal(parseLastJson("no json here\n7"), null);
});

test("desktopCommand survives quotes in the command", () => {
  const wrapped = desktopCommand(`echo "it's"`);
  assert.match(wrapped, /launchctl asuser/);
  const script = wrapped.slice(wrapped.indexOf("/bin/bash"));
  assert.equal(spawnSync("bash", ["-c", script.replace("/bin/bash -lc", "bash -c")], { encoding: "utf8" }).stdout, "it's\n");
});

test("splitChunks keeps every byte under the size limit", () => {
  const data = Buffer.from(Array.from({ length: 1000 }, (_, i) => i % 256));
  const chunks = splitChunks(data, 300);
  assert.deepEqual(
    chunks.map((chunk) => chunk.length),
    [300, 300, 300, 100],
  );
  assert.ok(Buffer.concat(chunks).equals(data));
});

test("applyScript applies changes on the base, then drops them on the next run and keeps ignored output", () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-revyl-test-"));
  const git = (cwd, ...args) => {
    const res = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...args], { cwd });
    assert.equal(res.status, 0, String(res.stderr));
    return res.stdout;
  };
  try {
    const origin = path.join(tmp, "origin");
    fs.mkdirSync(origin);
    git(origin, "init", "-q");
    git(origin, "config", "uploadpack.allowAnySHA1InWant", "true");
    fs.writeFileSync(path.join(origin, ".gitignore"), "target/\n");
    fs.writeFileSync(path.join(origin, "keep.txt"), "one\n");
    git(origin, "add", "-A");
    git(origin, "commit", "-qm", "base");
    const base = git(origin, "rev-parse", "HEAD").toString().trim();
    fs.writeFileSync(path.join(origin, "keep.txt"), "two\n");
    fs.writeFileSync(path.join(origin, "new.bin"), Buffer.from([0, 255, 1, 254]));
    git(origin, "add", "-A");
    const patch = git(origin, "diff", "--cached", "--binary", "--full-index");
    git(origin, "reset", "-q", "--hard");

    const remoteDir = path.join(tmp, "mac");
    const partsDir = path.join(tmp, "parts");
    const apply = (parts) => {
      const script = applyScript({ originUrl: `file://${origin}`, base, patchParts: parts.length, remoteDir, partsDir });
      fs.mkdirSync(partsDir, { recursive: true });
      parts.forEach((part, i) => fs.writeFileSync(path.join(partsDir, String(i).padStart(5, "0")), part));
      const res = spawnSync("bash", ["-c", script], { encoding: "utf8" });
      assert.equal(res.status, 0, res.stderr);
    };
    const parts = splitChunks(gzipSync(patch), 20);
    assert.ok(parts.length > 1);
    assert.ok(gunzipSync(Buffer.concat(parts)).equals(patch));

    apply(parts);
    const stamp = fs.statSync(path.join(remoteDir, "keep.txt")).mtimeMs;
    apply(parts);
    assert.equal(fs.statSync(path.join(remoteDir, "keep.txt")).mtimeMs, stamp, "unchanged files keep their times");
    assert.equal(fs.readFileSync(path.join(remoteDir, "keep.txt"), "utf8"), "two\n");
    assert.deepEqual([...fs.readFileSync(path.join(remoteDir, "new.bin"))], [0, 255, 1, 254]);

    fs.mkdirSync(path.join(remoteDir, "target"));
    fs.writeFileSync(path.join(remoteDir, "target", "out"), "built");
    fs.writeFileSync(path.join(remoteDir, "stray.txt"), "left by a command");
    apply([]);
    assert.equal(fs.readFileSync(path.join(remoteDir, "keep.txt"), "utf8"), "one\n");
    assert.ok(!fs.existsSync(path.join(remoteDir, "new.bin")));
    assert.ok(!fs.existsSync(path.join(remoteDir, "stray.txt")));
    assert.ok(fs.existsSync(path.join(remoteDir, "target", "out")));
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

const git = (cwd, ...args) => {
  const res = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", ...args], { cwd });
  assert.equal(res.status, 0, String(res.stderr));
  return res.stdout.toString().trim();
};

// A copy of the scripts in a small repository with uncommitted changes, and a
// stand-in `revyl` that logs its calls and answers from a plan.
async function withFakeCli(plan, body) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "aw-revyl-cli-"));
  try {
    const repo = path.join(tmp, "repo");
    const boatModules = fs
      .readdirSync(path.join(import.meta.dirname, "../boat"))
      .filter((f) => f.endsWith(".mjs") && !f.endsWith(".test.mjs"))
      .map((f) => `boat/${f}`);
    for (const file of ["revyl/run.mjs", ...boatModules]) {
      fs.mkdirSync(path.join(repo, "scripts", path.dirname(file)), { recursive: true });
      fs.copyFileSync(path.join(import.meta.dirname, "..", file), path.join(repo, "scripts", file));
    }
    git(repo, "init", "-q", "-b", "main");
    git(repo, "remote", "add", "origin", "https://example.com/owner/repo.git");
    fs.writeFileSync(path.join(repo, "tracked.txt"), "one\n");
    git(repo, "add", "-A");
    git(repo, "commit", "-qm", "base");
    const base = git(repo, "rev-parse", "HEAD");
    git(repo, "checkout", "-qb", "work-branch");
    fs.writeFileSync(path.join(repo, "committed.txt"), "on the branch\n");
    git(repo, "add", "-A");
    git(repo, "commit", "-qm", "branch commit");
    fs.writeFileSync(path.join(repo, "tracked.txt"), "two\n");
    fs.writeFileSync(path.join(repo, "new.bin"), Buffer.from([0, 255, 1]));
    // Settings that change what plain `git diff` prints.
    const home = path.join(tmp, "home");
    fs.mkdirSync(home);
    fs.writeFileSync(path.join(home, ".gitconfig"), "[diff]\n noprefix = true\n external = false\n[color]\n ui = always\n");

    const log = path.join(tmp, "calls.jsonl");
    const sent = path.join(tmp, "sent");
    const bin = path.join(tmp, "revyl");
    fs.mkdirSync(sent);
    fs.writeFileSync(
      bin,
      `#!${process.execPath}
const fs = require('node:fs');
const args = process.argv.slice(2);
const log = ${JSON.stringify(log)};
fs.appendFileSync(log, JSON.stringify(args) + '\\n');
const plan = ${JSON.stringify(plan)};
const calls = fs.readFileSync(log, 'utf8').trim().split('\\n').map(JSON.parse);
const nth = calls.filter((c) => c[1] === args[1]).length - 1;
let step = (plan[args[1]] || [])[nth] || (plan[args[1]] || []).at(-1) || {};
if (args[1] === 'files' && args[2] === 'read') process.exit(1);
if (args[1] === 'files') fs.copyFileSync(args[args.indexOf('--from') + 1], ${JSON.stringify(sent)} + '/' + args[4].split('/').pop());
if (args[1] === 'exec' && args.at(-1).includes('the-command')) step = plan.command || {};
if (args[1] === 'exec' && args.at(-1).includes('setup.sh')) step = plan.setup || {};
if (step.out) console.log(step.out);
setTimeout(() => process.exit(step.exit || 0), step.ms || 0);
`,
      { mode: 0o755 },
    );
    const env = { ...process.env, HOME: home, REVYL_BIN: bin, REVYL_RETRY_MS: "10", XDG_STATE_HOME: path.join(tmp, "state") };
    const start = (...args) => spawn(process.execPath, [path.join(repo, "scripts/revyl/run.mjs"), ...args], { env, cwd: repo });
    const finish = (child) =>
      new Promise((resolve) => {
        let stderr = "";
        child.stderr.on("data", (data) => (stderr += data));
        child.on("close", (status, signal) => resolve({ status, signal, stderr }));
      });
    const run = (...args) => finish(start(...args));
    const calls = () =>
      fs.existsSync(log)
        ? fs
            .readFileSync(log, "utf8")
            .trim()
            .split("\n")
            .map((line) => JSON.parse(line))
        : [];
    const until = async (verb) => {
      for (let i = 0; i < 500 && !calls().some((c) => c[1] === verb); i += 1) await new Promise((r) => setTimeout(r, 10));
      assert.ok(
        calls().some((c) => c[1] === verb),
        `${verb} was never called`,
      );
    };
    await body({ run, start, finish, calls, until, repo, base, sent, tmp });
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

const ids = (calls, verb) => calls.filter((c) => c[1] === verb).map((c) => (verb === "create" ? c[c.indexOf("--id") + 1] : c[2]));
const ONCE = ["--base", "main", "--setup", "none", "--", "the-command"];
const START = ["start", "--base", "main", "--setup", "none"];

test("the Mac gets the branch and uncommitted changes, whatever the git settings", async () => {
  await withFakeCli({}, async ({ run, calls, repo, base, sent }) => {
    const res = await run(...ONCE);
    assert.equal(res.status, 0, res.stderr);
    const patch = gunzipSync(
      Buffer.concat(
        fs
          .readdirSync(sent)
          .sort()
          .map((f) => fs.readFileSync(path.join(sent, f))),
      ),
    );
    const env = { ...process.env, GIT_INDEX_FILE: path.join(sent, "index") };
    spawnSync("git", ["read-tree", base], { cwd: repo, env });
    const apply = spawnSync("git", ["apply", "--cached"], { cwd: repo, env, input: patch, encoding: "utf8" });
    assert.equal(apply.status, 0, apply.stderr);
    const show = (file) => spawnSync("git", ["show", `:${file}`], { cwd: repo, env }).stdout;
    assert.equal(show("tracked.txt").toString(), "two\n");
    assert.equal(show("committed.txt").toString(), "on the branch\n");
    assert.deepEqual([...show("new.bin")], [0, 255, 1]);
    const applied = calls().find((c) => c[1] === "exec" && c.at(-1).includes("git fetch"));
    assert.ok(applied.at(-1).includes(base) && applied.at(-1).includes("git apply --cached"));
  });
});

// A failing command must never leave a Mac billing.
test("a one-off run passes on the exit code and stops its Mac", async () => {
  await withFakeCli({ command: { exit: 7 } }, async ({ run, calls }) => {
    const res = await run(...ONCE);
    assert.equal(res.status, 7, res.stderr);
    assert.deepEqual(ids(calls(), "stop"), ids(calls(), "create"));
  });
});

test("a failed command on a one-off Mac still copies its files, and keeps its exit code", async () => {
  for (const exit of [0, 1]) {
    await withFakeCli({ command: { exit: 7 }, download: [{ exit }] }, async ({ run, calls, tmp }) => {
      const res = await run("--pull", `logs/out.txt:${path.join(tmp, "out.txt")}`, ...ONCE);
      assert.equal(res.status, 7, res.stderr);
      assert.equal(ids(calls(), "download").length, 1);
      const order = calls().map((c) => c[1]);
      assert.ok(order.indexOf("download") < order.indexOf("stop"));
    });
  }
});

test("a missing file fails a command that succeeded", async () => {
  await withFakeCli({ download: [{ exit: 1 }] }, async ({ run, calls, tmp }) => {
    assert.equal((await run("--pull", `missing:${path.join(tmp, "out.txt")}`, ...ONCE)).status, 1);
    assert.deepEqual(ids(calls(), "stop"), ids(calls(), "create"));
  });
});

test("a failed command on a Mac left on copies nothing, since the file may be old", async () => {
  await withFakeCli({ command: { exit: 7 }, get: [{ out: '{"state":"active"}' }] }, async ({ run, calls, tmp }) => {
    assert.equal((await run(...START)).status, 0);
    assert.equal((await run("--pull", `old:${path.join(tmp, "out.txt")}`, ...ONCE)).status, 7);
    assert.equal(ids(calls(), "download").length, 0);
  });
});

test("a failed setup stops the Mac without running the command", async () => {
  await withFakeCli({ setup: { exit: 3 } }, async ({ run, calls }) => {
    const res = await run("--base", "main", "--", "the-command");
    assert.equal(res.status, 1);
    assert.ok(!calls().some((c) => c[1] === "exec" && c.at(-1).includes("the-command")));
    assert.deepEqual(ids(calls(), "stop"), ids(calls(), "create"));
  });
});

test("a start that fails part-way is still stopped", async () => {
  await withFakeCli({ create: [{ exit: 1, out: '{"error_code":"wait_timeout"}' }] }, async ({ run, calls }) => {
    assert.equal((await run(...ONCE)).status, 1);
    assert.deepEqual(ids(calls(), "stop"), ids(calls(), "create"));
  });
});

test("a start that created nothing gives no billing warning", async () => {
  const gone = [{ exit: 1, out: '{"error_code":"inaccessible"}' }];
  await withFakeCli({ create: [{ exit: 1, out: '{"error":"not signed in"}' }], stop: gone, get: gone }, async ({ run }) => {
    const res = await run(...ONCE);
    assert.equal(res.status, 1);
    assert.doesNotMatch(res.stderr, /billing/);
  });
});

test("no free Mac is retried, and only the one that started is stopped", async () => {
  const create = [{ exit: 1, out: '{"error_code":"runtime_unavailable"}' }, {}];
  await withFakeCli({ create }, async ({ run, calls }) => {
    const res = await run(...ONCE);
    assert.equal(res.status, 0, res.stderr);
    const created = ids(calls(), "create");
    assert.equal(created.length, 2);
    assert.deepEqual(ids(calls(), "stop"), [created[1]]);
  });
});

test("a stop that keeps failing fails the run, and the next stop finds the Mac", async () => {
  const fail = { exit: 1, out: '{"state":"active"}' };
  const stop = [fail, fail, fail, fail, {}];
  await withFakeCli({ stop, get: [{ out: '{"state":"active"}' }] }, async ({ run, calls }) => {
    const res = await run(...ONCE);
    assert.equal(res.status, 1);
    assert.match(res.stderr, /COULD NOT STOP/);
    assert.equal(ids(calls(), "stop").length, 4);
    assert.equal((await run("stop")).status, 0);
    assert.equal(ids(calls(), "stop").at(-1), ids(calls(), "create")[0]);
    assert.equal((await run("id")).status, 1);
  });
});

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  for (const [phase, plan] of [
    ["create", { create: [{ ms: 20_000 }] }],
    ["exec", { command: { ms: 20_000 } }],
  ]) {
    test(`${signal} during ${phase} stops the Mac promptly, even when repeated`, async () => {
      await withFakeCli({ ...plan, stop: [{ ms: 300 }] }, async ({ start, finish, calls, until }) => {
        const child = start(...ONCE);
        const done = finish(child);
        await until(phase);
        const began = Date.now();
        child.kill(signal);
        await until("stop");
        child.kill(signal);
        const res = await done;
        assert.ok(Date.now() - began < 10_000);
        assert.equal(res.status, 130, res.stderr);
        assert.deepEqual(ids(calls(), "stop"), ids(calls(), "create"));
        assert.match(res.stderr, /Stopped/);
      });
    });
  }
}

test("start leaves the Mac on, run reuses it, stop ends it without a lookup", async () => {
  await withFakeCli({ get: [{ out: '{"state":"active"}' }] }, async ({ run, calls }) => {
    assert.equal((await run(...START)).status, 0);
    assert.equal((await run(...ONCE)).status, 0);
    assert.equal(ids(calls(), "create").length, 1);
    assert.equal(ids(calls(), "stop").length, 0);
    const lookups = ids(calls(), "get").length;
    assert.equal((await run("stop")).status, 0);
    assert.equal(ids(calls(), "get").length, lookups);
    assert.deepEqual(ids(calls(), "stop"), ids(calls(), "create"));
    assert.equal((await run("id")).status, 1);
  });
});

test("a Mac that ended is replaced; a failed lookup or a Mac still starting is not", async () => {
  await withFakeCli({ get: [{ out: '{"state":"stopped"}' }] }, async ({ run, calls }) => {
    assert.equal((await run(...START)).status, 0);
    assert.equal((await run(...ONCE)).status, 0);
    assert.equal(ids(calls(), "create").length, 2);
  });
  for (const get of [{ exit: 1, out: "network down" }, { out: '{"state":"starting"}' }]) {
    await withFakeCli({ get: [get] }, async ({ run, calls }) => {
      assert.equal((await run(...START)).status, 0);
      assert.equal((await run(...ONCE)).status, 1);
      assert.equal(ids(calls(), "create").length, 1);
    });
  }
});

test("two starts at once keep one Mac and stop the other", async () => {
  await withFakeCli({ create: [{ ms: 300 }], get: [{ out: '{"state":"active"}' }] }, async ({ run, calls }) => {
    const results = await Promise.all([run(...START), run(...START)]);
    assert.deepEqual(results.map((res) => res.status).sort(), [0, 1]);
    assert.equal(ids(calls(), "create").length, 2);
    assert.equal(ids(calls(), "stop").length, 1);
    assert.equal((await run("stop")).status, 0);
    assert.deepEqual(ids(calls(), "stop").sort(), ids(calls(), "create").sort());
  });
});

test("a damaged record is reported, not treated as no Mac", async () => {
  await withFakeCli({}, async ({ run, calls, tmp }) => {
    assert.equal((await run(...START)).status, 0);
    const dir = path.join(tmp, "state", "agent-wechat-revyl");
    fs.writeFileSync(path.join(dir, fs.readdirSync(dir)[0]), '{"id":');
    assert.equal((await run("stop")).status, 1);
    assert.equal((await run(...ONCE)).status, 1);
    assert.equal(ids(calls(), "create").length, 1);
  });
});

test("a bad base fails before a Mac is started", async () => {
  await withFakeCli({}, async ({ run, calls }) => {
    assert.equal((await run("--base", "no-such-ref", "--setup", "none", "--", "the-command")).status, 1);
    assert.equal(ids(calls(), "create").length, 0);
  });
});

test("timed screenshots are taken during the command and never hold the Mac on", async () => {
  await withFakeCli({ command: { exit: 5 } }, async ({ run, calls }) => {
    const began = Date.now();
    const res = await run("--shot", "late.png@1800", "--shot", "end.png", ...ONCE);
    assert.equal(res.status, 5);
    assert.ok(Date.now() - began < 20_000);
    assert.equal(ids(calls(), "screenshot").length, 2);
  });
});
