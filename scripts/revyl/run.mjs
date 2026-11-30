#!/usr/bin/env node
/**
 * Run a command on a hosted Mac (a Revyl computer) with this checkout's code,
 * inside the Mac's logged-in desktop session, and take screenshots of it.
 *
 * See scripts/revyl/revyl.md for usage and limits.
 */
import { createHash, randomUUID } from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { gzipSync } from 'node:zlib';

import { prepareLocalSync, shellQuote, toPublicHttpsUrl } from '../boat/run.mjs';

export const REPO_ROOT = path.resolve(import.meta.dirname, '../..');
export const REMOTE_HOME = '/Users/computer';
export const REMOTE_DIR = `${REMOTE_HOME}/workspace/agent-wechat`;
const PARTS_DIR = `${REMOTE_HOME}/workspace/aw-sync`;
const REMOTE_ENV = `${REMOTE_HOME}/.local/share/agent-wechat-revyl/env.sh`;
const START_RETRY_MS = 5 * 60 * 1000;
const RETRY_MS = Number(process.env.REVYL_RETRY_MS ?? 20_000);
const STARTING_STATES = new Set(['starting', 'pending', 'queued', 'provisioning', 'creating']);
const NOT_FOUND_CODES = new Set(['inaccessible', 'not_found']);
const SIGNALS = ['SIGINT', 'SIGTERM', 'SIGHUP'];
const SETUP_MODES = ['all', 'rust', 'node', 'none'];

export function parseShot(spec) {
  const match = spec.match(/^(.+)@(\d+)$/);
  return match ? { file: match[1], afterSeconds: Number(match[2]) } : { file: spec, afterSeconds: null };
}

function checkDuration(text, flag, maxSeconds) {
  const match = text.match(/^(\d+)([smh])$/);
  const seconds = match ? Number(match[1]) * { s: 1, m: 60, h: 3600 }[match[2]] : 0;
  if (seconds < 1 || seconds > maxSeconds) {
    throw new Error(`${flag} must look like 90s, 20m or 1h, up to ${maxSeconds / 3600}h (got "${text}")`);
  }
  return text;
}

export function parseArgs(argv) {
  const args = [...argv];
  const opts = {
    subcommand: 'run',
    lifetime: '1h',
    timeout: '50m',
    setup: 'all',
    committed: false,
    allowLargeUntracked: false,
    base: 'origin/main',
    excludes: [],
    shots: [],
    pulls: [],
    file: null,
    command: [],
  };
  if (['run', 'start', 'shot', 'id', 'status', 'stop', 'help'].includes(args[0])) {
    opts.subcommand = args.shift();
  }
  while (args.length > 0) {
    const token = args.shift();
    if (token === '--') {
      opts.command = args.splice(0);
      break;
    }
    const value = () => {
      if (args.length === 0 || args[0] === '--') throw new Error(`Option ${token} requires a value`);
      return args.shift();
    };
    switch (token) {
      case '-h':
      case '--help':
        opts.subcommand = 'help';
        return opts;
      case '--lifetime':
        opts.lifetime = checkDuration(value(), '--lifetime', 24 * 3600);
        break;
      case '--timeout':
        opts.timeout = checkDuration(value(), '--timeout', 3600);
        break;
      case '--setup':
        opts.setup = value();
        if (!SETUP_MODES.includes(opts.setup)) {
          throw new Error(`--setup must be one of ${SETUP_MODES.join(', ')}`);
        }
        break;
      case '--committed':
        opts.committed = true;
        break;
      case '--allow-large-untracked':
        opts.allowLargeUntracked = true;
        break;
      case '--base':
        opts.base = value();
        break;
      case '--exclude':
        opts.excludes.push(value());
        break;
      case '--shot':
        opts.shots.push(parseShot(value()));
        break;
      case '--pull': {
        const spec = value();
        const at = spec.indexOf(':');
        if (at < 1) throw new Error('--pull needs remote:local');
        opts.pulls.push({ remote: spec.slice(0, at), local: spec.slice(at + 1) });
        break;
      }
      default:
        if (opts.subcommand === 'shot' && !opts.file && !token.startsWith('-')) {
          opts.file = token;
          break;
        }
        throw new Error(`Unknown option: ${token} (put the remote command after --)`);
    }
  }
  if (opts.subcommand === 'run' && opts.command.length === 0) {
    throw new Error('Give a command after --');
  }
  if (opts.subcommand === 'shot' && !opts.file) throw new Error('shot needs a file name');
  return opts;
}

/** Last JSON object on its own line, or null: the CLI prints notes around it. */
export function parseLastJson(text) {
  for (const line of String(text || '').trim().split(/\r?\n/).reverse()) {
    try {
      const parsed = JSON.parse(line);
      if (parsed && typeof parsed === 'object') return parsed;
    } catch {
      // Not JSON: a note, or a warning about a newer CLI.
    }
  }
  return null;
}

/**
 * Commands may start outside the desktop session, where alerts and windows
 * never appear, so always enter the logged-in account's session.
 */
export function desktopCommand(script) {
  return (
    'sudo -n launchctl asuser "$(id -u computer)" sudo -n -u computer -H ' +
    `/bin/bash -lc ${shellQuote(script)}`
  );
}

/** Split a file for `computer files write`, which takes at most 64 KiB at a time. */
export function splitChunks(buffer, size = 60_000) {
  const chunks = [];
  for (let at = 0; at < buffer.length; at += size) chunks.push(buffer.subarray(at, at + size));
  return chunks;
}

/**
 * The Mac fetches the public base commit itself, then switches to the base plus
 * our changes in one step, so files that stay the same keep their times and
 * Cargo stays incremental. `clean -fd` keeps ignored build output.
 */
export function applyScript({ originUrl, base, patchParts, remoteDir = REMOTE_DIR, partsDir = PARTS_DIR }) {
  const build = patchParts
    ? `cat "$parts"/* | gunzip > "$parts.patch"
rm -f .git/aw-index
export GIT_INDEX_FILE="$dir/.git/aw-index"
git read-tree ${shellQuote(base)}
git apply --cached --whitespace=nowarn "$parts.patch"
tree="$(git write-tree)"
unset GIT_INDEX_FILE
rm -rf "$parts" "$parts.patch" .git/aw-index
`
    : '';
  return `set -euo pipefail
dir=${shellQuote(remoteDir)}
parts=${shellQuote(partsDir)}
mkdir -p "$dir"
cd "$dir"
[ -d .git ] || git init -q
git cat-file -e ${shellQuote(`${base}^{commit}`)} 2>/dev/null || git fetch -q --depth 1 ${shellQuote(originUrl)} ${shellQuote(base)}
tree=${shellQuote(base)}
${build}git update-ref refs/heads/revyl-build ${shellQuote(base)}
git symbolic-ref HEAD refs/heads/revyl-build
git update-index -q --refresh >/dev/null 2>&1 || true
git read-tree --reset -u "$tree"
git clean -fdq
`;
}

const CLI = process.env.REVYL_BIN || 'revyl';
const running = new Set();
let interrupted = false;

/** Async, so a signal is handled while the CLI is still working. */
function revyl(args, { allowFail = false, detached = false, encoding = 'utf8' } = {}) {
  // After a signal only the stop may run: nothing new may start.
  if (interrupted && !detached) return new Promise(() => {});
  return new Promise((resolve, reject) => {
    // A detached child doesn't get the terminal's Ctrl-C: used for stopping the Mac.
    const child = spawn(CLI, args, { stdio: ['ignore', 'pipe', 'pipe'], detached });
    if (!detached) running.add(child);
    const stdout = [];
    const stderr = [];
    child.stdout.on('data', (data) => stdout.push(data));
    child.stderr.on('data', (data) => stderr.push(data));
    child.on('error', (err) => {
      running.delete(child);
      reject(new Error(`Failed to run "revyl": ${err.message}. Install it, then run \`revyl auth login\`.`));
    });
    child.on('close', (code) => {
      running.delete(child);
      const out = Buffer.concat(stdout);
      const output = `${Buffer.concat(stderr).toString('utf8')}\n${encoding ? out.toString(encoding) : ''}`.trim();
      const status = code ?? 1;
      if (status !== 0 && !allowFail) {
        reject(new Error(`revyl ${args.slice(0, 3).join(' ')} failed:\n${output}`));
      } else {
        resolve({ status, output, stdout: out });
      }
    });
  });
}

function revylStream(args) {
  if (interrupted) return new Promise(() => {});
  return new Promise((resolve, reject) => {
    const child = spawn(CLI, args, { stdio: ['ignore', 'inherit', 'inherit'] });
    running.add(child);
    child.on('error', reject);
    child.on('close', (code, signal) => {
      running.delete(child);
      resolve(signal ? 130 : (code ?? 1));
    });
  });
}

function statePath() {
  const hash = createHash('sha256').update(REPO_ROOT).digest('hex').slice(0, 12);
  const base = process.env.XDG_STATE_HOME || path.join(os.homedir(), '.local/state');
  return path.join(base, 'agent-wechat-revyl', `${hash}.json`);
}

function readState() {
  let text;
  try {
    text = fs.readFileSync(statePath(), 'utf8');
  } catch (err) {
    if (err.code === 'ENOENT') return null;
    throw err;
  }
  const id = parseLastJson(text)?.id;
  if (!id) throw new Error(`${statePath()} is damaged. Check \`revyl computer list\`, stop any Mac, then delete it.`);
  return id;
}

/** False when another Mac is already recorded. */
function writeState(id) {
  fs.mkdirSync(path.dirname(statePath()), { recursive: true });
  try {
    fs.writeFileSync(statePath(), `${JSON.stringify({ id })}\n`, { mode: 0o600, flag: 'wx' });
    return true;
  } catch (err) {
    if (err.code === 'EEXIST') return false;
    throw err;
  }
}

async function savedComputer() {
  const id = readState();
  if (!id) return null;
  const { status, output } = await revyl(['computer', 'get', id, '--json'], { allowFail: true });
  const state = parseLastJson(output)?.state;
  if (status === 0 && state === 'active') return id;
  // Only forget it when Revyl says it has ended: a failed lookup proves nothing.
  if (status !== 0 || !state || STARTING_STATES.has(state)) {
    throw new Error(`Could not use computer ${id} (if it is gone, delete ${statePath()}):\n${output}`);
  }
  fs.rmSync(statePath(), { force: true });
  return null;
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** True once Revyl confirms the Mac has ended or never existed. */
async function stopComputer(id) {
  let last = '';
  for (let attempt = 1; attempt <= 4; attempt += 1) {
    const stop = await revyl(['computer', 'stop', id, '--json'], { allowFail: true, detached: true });
    if (stop.status === 0) {
      console.error(`[revyl] Stopped ${id}`);
      return true;
    }
    last = stop.output;
    const get = await revyl(['computer', 'get', id, '--json'], { allowFail: true, detached: true });
    const info = parseLastJson(get.output);
    if (get.status === 0 && info?.state && info.state !== 'active' && !STARTING_STATES.has(info.state)) {
      console.error(`[revyl] Stopped ${id}`);
      return true;
    }
    // A start that was refused or interrupted early left nothing behind. Ask more than once.
    if (get.status !== 0 && NOT_FOUND_CODES.has(info?.error_code) && attempt >= 3) return true;
    if (attempt < 4) await sleep(RETRY_MS / 10);
  }
  const recorded = readState() === id || writeState(id);
  console.error(
    `[revyl] COULD NOT STOP ${id}. It may still be billing. Run: ` +
      `${recorded ? 'node scripts/revyl/run.mjs stop' : `revyl computer stop ${id}`}\n${last}`,
  );
  return false;
}

async function startComputer(lifetime, onId) {
  const deadline = Date.now() + START_RETRY_MS;
  for (;;) {
    // Choosing the ID first means a failed or interrupted start can still be stopped.
    const id = randomUUID();
    onId(id);
    const { status, output } = await revyl(
      ['computer', 'create', '--os', 'macos', '--id', id, '--timeout', lifetime, '--wait', '--wait-timeout', '8m', '--json'],
      { allowFail: true },
    );
    if (status === 0) return id;
    if (parseLastJson(output)?.error_code !== 'runtime_unavailable') {
      throw new Error(`Could not start a Mac:\n${output}`);
    }
    // Refused before anything was created.
    onId(null);
    if (Date.now() > deadline) throw new Error('Revyl had no Mac free for five minutes. Try again later.');
    console.error('[revyl] No Mac is free yet; trying again...');
    await sleep(RETRY_MS);
  }
}

function execArgs(id, script, timeout) {
  return ['computer', 'exec', id, '--stream', '--timeout', timeout, '--', '/bin/zsh', '-lc', desktopCommand(script)];
}

function git(args, env = process.env) {
  const res = spawnSync('git', args, { cwd: REPO_ROOT, env, maxBuffer: 256 * 1024 * 1024 });
  if (res.status !== 0) throw new Error(`git ${args.join(' ')} failed:\n${res.stderr}`);
  return res.stdout;
}

/** Everything that can fail locally happens here, before a Mac is started. */
function prepareChanges(opts) {
  const text = (args) => git(args).toString().trim();
  const originUrl = toPublicHttpsUrl(text(['remote', 'get-url', 'origin']));
  if (!originUrl) throw new Error('origin is not a repository the Mac can fetch');
  const sync = prepareLocalSync({
    repoRoot: REPO_ROOT,
    gitCommonDir: path.resolve(REPO_ROOT, text(['rev-parse', '--git-common-dir'])),
    committed: opts.committed,
    ref: null,
    excludes: opts.excludes,
    includeWork: false,
    allowLargeUntracked: opts.allowLargeUntracked,
  });
  try {
    const base = text(['merge-base', sync.realHead, opts.base]);
    // Plumbing, so the user's diff settings (noprefix, external, color) don't change the patch.
    const patch = git(['diff-tree', '-p', '--binary', '--full-index', base, sync.targetSha], sync.stageEnv);
    const parts = patch.length > 0 ? splitChunks(gzipSync(patch)) : [];
    const label =
      `${sync.realHead.slice(0, 9)}${sync.isDirty ? ' + uncommitted changes' : ''}: ` +
      `${(patch.length / 1024).toFixed(0)} KiB of changes on ${base.slice(0, 9)}`;
    return { originUrl, base, parts, label };
  } finally {
    sync.cleanup();
  }
}

async function sendChanges(id, { originUrl, base, parts, label }, setup) {
  console.error(`[revyl] Sending ${label}`);
  await revyl(execArgs(id, `rm -rf ${shellQuote(PARTS_DIR)} && mkdir -p ${shellQuote(PARTS_DIR)}`, '1m'));
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'aw-revyl-'));
  try {
    for (const [index, part] of parts.entries()) {
      const name = String(index).padStart(5, '0');
      const local = path.join(tmp, name);
      fs.writeFileSync(local, part);
      await revyl(['computer', 'files', 'write', id, `aw-sync/${name}`, '--from', local]);
    }
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
  await revyl(execArgs(id, applyScript({ originUrl, base, patchParts: parts.length }), '10m'));
  if (setup === 'none') return;
  const flag = setup === 'all' ? '' : ` --${setup}-only`;
  const code = await revylStream(execArgs(id, `bash ${shellQuote(`${REMOTE_DIR}/scripts/revyl/setup.sh`)}${flag}`, '30m'));
  if (code !== 0) throw new Error('Setting up the Mac failed');
}

async function pullFile(id, remote, local) {
  const source = `agent-wechat/${remote}`;
  fs.mkdirSync(path.dirname(path.resolve(local)), { recursive: true });
  const download = await revyl(['computer', 'download', id, source, local], { allowFail: true });
  if (download.status !== 0) {
    // Some Macs refuse downloads; plain reads work for files under 1 MiB.
    const read = await revyl(['computer', 'files', 'read', id, source], { allowFail: true, encoding: null });
    if (read.status !== 0) throw new Error(`Could not copy ${remote}:\n${download.output}\n${read.output}`);
    if (read.stdout.length >= 1024 * 1024) throw new Error(`${remote} is too large to copy from this Mac (1 MiB limit)`);
    fs.writeFileSync(local, read.stdout);
  }
  console.error(`[revyl] Copied ${remote} to ${local}`);
}

async function takeShot(id, file) {
  fs.mkdirSync(path.dirname(path.resolve(file)), { recursive: true });
  const { status, output } = await revyl(['computer', 'screenshot', id, '--out', file], { allowFail: true });
  if (status === 0) console.error(`[revyl] Screenshot: ${path.resolve(file)}`);
  else console.error(`[revyl] Screenshot ${file} failed:\n${output}`);
  return status === 0;
}

async function runCommand(id, opts, oneOff) {
  const command = opts.command.length === 1 ? opts.command[0] : opts.command.map(shellQuote).join(' ');
  const script = `[ -f ${shellQuote(REMOTE_ENV)} ] && . ${shellQuote(REMOTE_ENV)}\ncd ${shellQuote(REMOTE_DIR)}\n${command}`;
  let ok = true;
  let end;
  const ended = new Promise((resolve) => {
    end = resolve;
  });
  const timers = [];
  const timed = opts.shots
    .filter((shot) => shot.afterSeconds !== null)
    .map(async (shot) => {
      const due = new Promise((resolve) => timers.push(setTimeout(() => resolve(true), shot.afterSeconds * 1000)));
      // Don't keep the Mac on for a screenshot of a command that is already over.
      if (!(await Promise.race([due, ended.then(() => false)]))) {
        console.error(`[revyl] The command ended before ${shot.file} was due; taking it now`);
      }
      if (!(await takeShot(id, shot.file))) ok = false;
    });
  const code = await revylStream(execArgs(id, script, opts.timeout));
  timers.forEach(clearTimeout);
  end();
  await Promise.all(timed);
  for (const shot of opts.shots.filter((entry) => entry.afterSeconds === null)) {
    if (!(await takeShot(id, shot.file))) ok = false;
  }
  if (code !== 0 && opts.pulls.length > 0 && !oneOff) {
    console.error('[revyl] --pull skipped: the command failed, and files on a Mac that was left on may be from an earlier run');
    return code;
  }
  for (const { remote, local } of opts.pulls) {
    try {
      await pullFile(id, remote, local);
    } catch (err) {
      // A missing file must not hide why the command failed.
      console.error(`[revyl] ${err.message}`);
      ok = false;
    }
  }
  return code === 0 && !ok ? 1 : code;
}

function usage() {
  return `Usage:
  node scripts/revyl/run.mjs [options] -- <command>   Run once: start a Mac, send the code, run, stop
  node scripts/revyl/run.mjs start [options]          Start a Mac and leave it on; later runs reuse it
  node scripts/revyl/run.mjs shot <file.png>          Screenshot of the Mac that was left on
  node scripts/revyl/run.mjs id | status | stop

Options:
  --lifetime <1h>         How long the Mac may live before Revyl deletes it (at most 24h)
  --timeout <50m>         How long the command may run (at most 60m)
  --setup <all>           all, rust, node or none
  --shot <file[@secs]>    Screenshot when the command ends, or that many seconds after it starts (repeatable)
  --pull <remote:local>   Copy a file back after the command (repeatable; on a Mac left on, only if it succeeds)
  --committed             Leave out uncommitted changes
  --allow-large-untracked Send untracked files over 10 MiB / 50 MiB total
  --base <origin/main>    Public commit to build on; the rest is sent as changes
  --exclude <path>        Leave out an untracked path (work/ is always left out)
`;
}

export async function main(argv = process.argv.slice(2)) {
  const opts = parseArgs(argv);
  if (opts.subcommand === 'help') {
    console.log(usage());
    return 0;
  }
  if (opts.subcommand === 'stop') {
    // No lookup first: stopping must work even when reading fails.
    const id = readState();
    if (!id) console.error('[revyl] No Mac is on for this checkout.');
    else if (await stopComputer(id)) fs.rmSync(statePath(), { force: true });
    else return 1;
    return 0;
  }
  const saved = await savedComputer();
  if (['shot', 'id', 'status'].includes(opts.subcommand)) {
    if (!saved) {
      console.error('[revyl] No Mac is on for this checkout.');
      return opts.subcommand === 'status' ? 0 : 1;
    }
    if (opts.subcommand === 'shot') return (await takeShot(saved, opts.file)) ? 0 : 1;
    if (opts.subcommand === 'id') console.log(saved);
    else console.log((await revyl(['computer', 'get', saved])).output);
    return 0;
  }

  const changes = prepareChanges(opts);
  let id = saved;
  let mine = null;
  let stopping = null;
  // One stop, however many signals arrive. Resolves false if the Mac may still be on.
  const stopMine = () => {
    stopping ??= (async () => {
      const stopId = mine;
      if (!stopId) return true;
      if (!(await stopComputer(stopId))) return false;
      if (readState() === stopId) fs.rmSync(statePath(), { force: true });
      return true;
    })();
    return stopping;
  };
  const onSignal = () => {
    if (interrupted) return;
    interrupted = true;
    for (const child of running) child.kill('SIGTERM');
    if (!mine && id) console.error('[revyl] The command may still be running on the Mac that was left on.');
    stopMine().then(
      () => process.exit(130),
      (err) => {
        console.error(`[revyl] Error: ${err.message}`);
        process.exit(130);
      },
    );
  };
  for (const signal of SIGNALS) process.on(signal, onSignal);
  let code = 1;
  let keep = false;
  try {
    if (!id) {
      id = await startComputer(opts.lifetime, (value) => {
        mine = value;
      });
      if (interrupted) return 130;
      console.error(`[revyl] Mac ${id} is on (deleted after ${opts.lifetime} at the latest)`);
      if (opts.subcommand === 'start' && !writeState(id)) {
        throw new Error('Another start recorded a Mac for this checkout first; stopping this one.');
      }
    }
    await sendChanges(id, changes, opts.setup);
    if (opts.subcommand === 'start') {
      keep = !interrupted;
      code = 0;
      console.error('[revyl] Left on and billing. Stop it with: node scripts/revyl/run.mjs stop');
    } else {
      code = await runCommand(id, opts, id === mine);
    }
  } finally {
    // The signal handler is stopping the Mac and will exit.
    if (interrupted) await new Promise(() => {});
    if (!keep && !(await stopMine())) code ||= 1;
    for (const signal of SIGNALS) process.off(signal, onSignal);
  }
  return code;
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  main()
    .then((code) => {
      process.exitCode = code;
    })
    .catch((err) => {
      console.error(`[revyl] Error: ${err.message}`);
      process.exitCode = 1;
    });
}
