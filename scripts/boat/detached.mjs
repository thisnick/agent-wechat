/**
 * Detached/async remote job management for Boat sandboxes.
 *
 * Launches commands inside the remote Boat VM under `setsid` / `nohup` with all
 * standard descriptors redirected so `boat exec` returns immediately and the job
 * survives client timeouts or session restarts. Job metadata and logs live under
 * `$HOME/.local/share/agent-wechat-boat/jobs/<jobId>/`.
 */
import { randomBytes } from "node:crypto";
import path from "node:path";

import {
  DEFAULT_REMOTE_DIR,
  DEFAULT_REMOTE_LOCK_PATH,
  DEFAULT_REMOTE_STATE_REL_DIR,
  buildLockReleaseScript,
  buildRemoteCommandScript,
  shellQuote,
} from "./remote.mjs";

export const DEFAULT_SANDBOX_TTL = 3600;
export const DEFAULT_DETACHED_WAIT_TIMEOUT = 300;
export const DEFAULT_DETACHED_POLL_INTERVAL = 10;
export const DEFAULT_DETACHED_TAIL_LINES = 80;
export const DEFAULT_MAX_LOG_CHUNK_BYTES = 262_144;
export const EXIT_CODE_STILL_RUNNING = 124;

const JOB_ID_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._-]{0,79}$/;

export function validateJobId(raw) {
  const value = String(raw || "").trim();
  if (!value || value === "." || value === ".." || !JOB_ID_PATTERN.test(value)) {
    throw new Error(`Invalid job ID "${raw}". Use 1-80 characters from [A-Za-z0-9._-], starting with a letter or digit.`);
  }
  return value;
}

export function generateJobId(now = new Date()) {
  const stamp = now
    .toISOString()
    .replace(/[-:]/g, "")
    .replace(/\.\d+Z$/, "Z");
  return `job-${stamp}-${randomBytes(2).toString("hex")}`;
}

function jobsRootExpr(stateDir) {
  if (stateDir) {
    return shellQuote(`${stateDir}/jobs`);
  }
  return `"$HOME/${DEFAULT_REMOTE_STATE_REL_DIR}/jobs"`;
}

/**
 * Build the remote shell script that writes the job runner (`run.sh`) and spawns
 * it detached via `setsid` (falling back to `nohup`).
 */
export function buildDetachedStartScript({
  jobId,
  remoteRepoPath,
  remoteCmd,
  lockPath = DEFAULT_REMOTE_LOCK_PATH,
  lockRunId = null,
  stateDir = null,
  cleanStaleCmake = true,
}) {
  const safeJobId = validateJobId(jobId);
  const bodyScript = buildRemoteCommandScript(remoteCmd, { cleanStaleCmake });
  const releaseLockSnippet = lockRunId ? `(\n${buildLockReleaseScript(lockPath, lockRunId, { setShellOpts: false })}\n) >/dev/null 2>&1 || true` : "";

  const runnerScript = `#!/usr/bin/env bash
JOB_DIR="$(cd "$(dirname "$0")" && pwd -P)"
_aw_finished=0
_aw_finish() {
  _aw_rc=$?
  if [ "$_aw_finished" -eq 0 ]; then
    _aw_finished=1
    date +%s > "$JOB_DIR/finished_at"
    ${releaseLockSnippet}
    printf '%s\\n' "$_aw_rc" > "$JOB_DIR/exit_code.tmp" && mv -f "$JOB_DIR/exit_code.tmp" "$JOB_DIR/exit_code"
  else
    ${releaseLockSnippet}
  fi
}
trap '_aw_finish' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT

cd ${shellQuote(remoteRepoPath)}
(
${bodyScript}
)
_aw_cmd_rc=$?
_aw_finished=1
date +%s > "$JOB_DIR/finished_at"
${releaseLockSnippet}
printf '%s\\n' "$_aw_cmd_rc" > "$JOB_DIR/exit_code.tmp" && mv -f "$JOB_DIR/exit_code.tmp" "$JOB_DIR/exit_code"
exit "$_aw_cmd_rc"
`;

  const root = jobsRootExpr(stateDir);
  return `set -euo pipefail
JOBS_ROOT=${root}
JOB_ID=${shellQuote(safeJobId)}
JOB_DIR="$JOBS_ROOT/$JOB_ID"
mkdir -p "$JOB_DIR"
if [ -f "$JOB_DIR/pid" ] && [ ! -f "$JOB_DIR/exit_code" ]; then
  _aw_existing_pid="$(cat "$JOB_DIR/pid" 2>/dev/null || true)"
  if [ -n "$_aw_existing_pid" ] && kill -0 "$_aw_existing_pid" 2>/dev/null; then
    echo "Detached job $JOB_ID is already running (pid=$_aw_existing_pid)" >&2
    exit 1
  fi
fi
rm -f "$JOB_DIR/exit_code" "$JOB_DIR/exit_code.tmp" "$JOB_DIR/finished_at" "$JOB_DIR/pid" "$JOB_DIR/boot_id"
: > "$JOB_DIR/output.log"
printf '%s\\n' ${shellQuote(remoteCmd)} > "$JOB_DIR/command.txt"
STARTED_AT="$(date +%s)"
printf '%s\\n' "$STARTED_AT" > "$JOB_DIR/started_at"
BOOT_ID="$(cat /proc/sys/kernel/random/boot_id 2>/dev/null || true)"
if [ -n "$BOOT_ID" ]; then
  printf '%s\\n' "$BOOT_ID" > "$JOB_DIR/boot_id"
fi
printf '%s' ${shellQuote(runnerScript)} > "$JOB_DIR/run.sh"
chmod 700 "$JOB_DIR/run.sh"
printf '%s\\n' "$JOB_ID" > "$JOBS_ROOT/latest"
if command -v setsid >/dev/null 2>&1; then
  setsid bash "$JOB_DIR/run.sh" </dev/null >"$JOB_DIR/output.log" 2>&1 &
else
  nohup bash "$JOB_DIR/run.sh" </dev/null >"$JOB_DIR/output.log" 2>&1 &
fi
JOB_PID=$!
printf '%s\\n' "$JOB_PID" > "$JOB_DIR/pid"
echo "JOB_ID=$JOB_ID"
echo "JOB_PID=$JOB_PID"
echo "JOB_DIR=$JOB_DIR"
echo "JOB_LOG_PATH=$JOB_DIR/output.log"
echo "JOB_STARTED_AT=$STARTED_AT"
echo "JOB_REMOTE_HOME=$HOME"
`;
}

export function parseDetachedStartOutput(stdout) {
  const result = {
    jobId: null,
    pid: null,
    jobDir: null,
    logPath: null,
    startedAt: null,
    remoteHome: null,
  };
  for (const rawLine of String(stdout || "").split(/\r?\n/)) {
    const line = rawLine.trim();
    if (line.startsWith("JOB_ID=")) result.jobId = line.slice("JOB_ID=".length) || null;
    else if (line.startsWith("JOB_PID=")) {
      const parsed = Number.parseInt(line.slice("JOB_PID=".length), 10);
      if (Number.isSafeInteger(parsed)) result.pid = parsed;
    } else if (line.startsWith("JOB_DIR=")) result.jobDir = line.slice("JOB_DIR=".length) || null;
    else if (line.startsWith("JOB_LOG_PATH=")) result.logPath = line.slice("JOB_LOG_PATH=".length) || null;
    else if (line.startsWith("JOB_STARTED_AT=")) {
      const parsed = Number.parseInt(line.slice("JOB_STARTED_AT=".length), 10);
      if (Number.isSafeInteger(parsed)) result.startedAt = parsed;
    } else if (line.startsWith("JOB_REMOTE_HOME=")) result.remoteHome = line.slice("JOB_REMOTE_HOME=".length) || null;
  }
  if (!result.jobId || result.pid === null || !result.logPath) {
    throw new Error(`Unexpected detached job start output:\n${String(stdout || "").slice(0, 400)}`);
  }
  return result;
}

/**
 * Build the remote shell script that inspects a detached job's status and returns
 * either an incremental log chunk (when `logOffset` is provided) or a line tail.
 * Log and command text are base64-encoded so arbitrary log content never breaks parsing.
 */
export function buildDetachedInspectScript({
  jobId = null,
  stateDir = null,
  tailLines = DEFAULT_DETACHED_TAIL_LINES,
  logOffset = null,
  maxChunkBytes = DEFAULT_MAX_LOG_CHUNK_BYTES,
} = {}) {
  const safeJobId = jobId ? validateJobId(jobId) : null;
  const root = jobsRootExpr(stateDir);
  const useOffset = typeof logOffset === "number" && Number.isSafeInteger(logOffset) && logOffset >= 0;

  const logSnippet = useOffset
    ? `OFFSET=${logOffset}
if [ "$LOG_BYTES" -gt "$OFFSET" ]; then
  CHUNK_LEN=$((LOG_BYTES - OFFSET))
  if [ "$CHUNK_LEN" -gt ${maxChunkBytes} ]; then
    READ_LEN=${maxChunkBytes}
  else
    READ_LEN="$CHUNK_LEN"
  fi
  CHUNK_B64="$(tail -c +$((OFFSET + 1)) "$LOG_PATH" | head -c "$READ_LEN" | base64 | tr -d '\\r\\n')"
  NEXT_OFFSET=$((OFFSET + READ_LEN))
else
  CHUNK_B64=""
  NEXT_OFFSET="$OFFSET"
fi`
    : `if [ -f "$LOG_PATH" ]; then
  if [ ${tailLines} -gt 0 ]; then
    CHUNK_B64="$(tail -n ${tailLines} "$LOG_PATH" | base64 | tr -d '\\r\\n')"
  else
    CHUNK_B64="$(base64 < "$LOG_PATH" | tr -d '\\r\\n')"
  fi
else
  CHUNK_B64=""
fi
NEXT_OFFSET="$LOG_BYTES"`;

  return `set -eu
JOBS_ROOT=${root}
JOB_ID=${safeJobId ? shellQuote(safeJobId) : '"$(cat "$JOBS_ROOT/latest" 2>/dev/null || true)"'}
echo "JOB_REMOTE_HOME=$HOME"
if [ -z "$JOB_ID" ] || [ ! -d "$JOBS_ROOT/$JOB_ID" ]; then
  echo "JOB_FOUND=0"
  echo "JOB_ID=$JOB_ID"
  exit 0
fi
JOB_DIR="$JOBS_ROOT/$JOB_ID"
LOG_PATH="$JOB_DIR/output.log"
PID="$(cat "$JOB_DIR/pid" 2>/dev/null || true)"
STARTED_AT="$(cat "$JOB_DIR/started_at" 2>/dev/null || true)"
FINISHED_AT="$(cat "$JOB_DIR/finished_at" 2>/dev/null || true)"
RECORDED_BOOT_ID="$(cat "$JOB_DIR/boot_id" 2>/dev/null || true)"
CURRENT_BOOT_ID="$(cat /proc/sys/kernel/random/boot_id 2>/dev/null || true)"
NOW="$(date +%s)"
EXIT_CODE=""
if [ -f "$JOB_DIR/exit_code" ]; then
  STATE="completed"
  EXIT_CODE="$(cat "$JOB_DIR/exit_code" 2>/dev/null || true)"
elif [ -n "$RECORDED_BOOT_ID" ] && [ -n "$CURRENT_BOOT_ID" ] && [ "$RECORDED_BOOT_ID" != "$CURRENT_BOOT_ID" ]; then
  STATE="lost"
elif [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
  STATE="running"
elif [ -f "$JOB_DIR/exit_code" ]; then
  STATE="completed"
  EXIT_CODE="$(cat "$JOB_DIR/exit_code" 2>/dev/null || true)"
else
  STATE="lost"
fi
LOG_BYTES=0
if [ -f "$LOG_PATH" ]; then
  LOG_BYTES="$(wc -c < "$LOG_PATH" | tr -d '[:space:]')"
fi
CMD_B64=""
if [ -f "$JOB_DIR/command.txt" ]; then
  CMD_B64="$(base64 < "$JOB_DIR/command.txt" | tr -d '\\r\\n')"
fi
${logSnippet}
echo "JOB_FOUND=1"
echo "JOB_ID=$JOB_ID"
echo "JOB_STATE=$STATE"
echo "JOB_PID=$PID"
echo "JOB_EXIT_CODE=$EXIT_CODE"
echo "JOB_STARTED_AT=$STARTED_AT"
echo "JOB_FINISHED_AT=$FINISHED_AT"
echo "JOB_NOW=$NOW"
echo "JOB_LOG_PATH=$LOG_PATH"
echo "JOB_LOG_BYTES=$LOG_BYTES"
echo "JOB_NEXT_OFFSET=$NEXT_OFFSET"
echo "JOB_COMMAND_B64=$CMD_B64"
echo "JOB_LOG_B64=$CHUNK_B64"
`;
}

export function parseDetachedInspectOutput(stdout) {
  const info = {
    found: false,
    jobId: null,
    state: "unknown",
    pid: null,
    exitCode: null,
    startedAt: null,
    finishedAt: null,
    now: null,
    elapsedSeconds: null,
    logPath: null,
    logBytes: 0,
    nextOffset: 0,
    remoteHome: null,
    command: null,
    logText: "",
  };
  for (const rawLine of String(stdout || "").split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    if (line === "JOB_FOUND=1") info.found = true;
    else if (line === "JOB_FOUND=0") info.found = false;
    else if (line.startsWith("JOB_ID=")) info.jobId = line.slice("JOB_ID=".length) || null;
    else if (line.startsWith("JOB_STATE=")) info.state = line.slice("JOB_STATE=".length) || "unknown";
    else if (line.startsWith("JOB_PID=")) {
      const parsed = Number.parseInt(line.slice("JOB_PID=".length), 10);
      if (Number.isSafeInteger(parsed)) info.pid = parsed;
    } else if (line.startsWith("JOB_EXIT_CODE=")) {
      const raw = line.slice("JOB_EXIT_CODE=".length);
      if (/^-?\d+$/.test(raw)) info.exitCode = Number.parseInt(raw, 10);
    } else if (line.startsWith("JOB_STARTED_AT=")) {
      const parsed = Number.parseInt(line.slice("JOB_STARTED_AT=".length), 10);
      if (Number.isSafeInteger(parsed)) info.startedAt = parsed;
    } else if (line.startsWith("JOB_FINISHED_AT=")) {
      const parsed = Number.parseInt(line.slice("JOB_FINISHED_AT=".length), 10);
      if (Number.isSafeInteger(parsed)) info.finishedAt = parsed;
    } else if (line.startsWith("JOB_NOW=")) {
      const parsed = Number.parseInt(line.slice("JOB_NOW=".length), 10);
      if (Number.isSafeInteger(parsed)) info.now = parsed;
    } else if (line.startsWith("JOB_LOG_PATH=")) info.logPath = line.slice("JOB_LOG_PATH=".length) || null;
    else if (line.startsWith("JOB_LOG_BYTES=")) {
      const parsed = Number.parseInt(line.slice("JOB_LOG_BYTES=".length), 10);
      if (Number.isSafeInteger(parsed)) info.logBytes = parsed;
    } else if (line.startsWith("JOB_NEXT_OFFSET=")) {
      const parsed = Number.parseInt(line.slice("JOB_NEXT_OFFSET=".length), 10);
      if (Number.isSafeInteger(parsed)) info.nextOffset = parsed;
    } else if (line.startsWith("JOB_REMOTE_HOME=")) info.remoteHome = line.slice("JOB_REMOTE_HOME=".length) || null;
    else if (line.startsWith("JOB_COMMAND_B64=")) {
      const b64 = line.slice("JOB_COMMAND_B64=".length);
      info.command = b64 ? Buffer.from(b64, "base64").toString("utf8").trimEnd() : null;
    } else if (line.startsWith("JOB_LOG_B64=")) {
      const b64 = line.slice("JOB_LOG_B64=".length);
      info.logText = b64 ? Buffer.from(b64, "base64").toString("utf8") : "";
    }
  }
  const endTs = info.finishedAt ?? info.now;
  if (info.startedAt !== null && endTs !== null) {
    info.elapsedSeconds = Math.max(0, endTs - info.startedAt);
  }
  return info;
}

function quoteArgIfNeeded(value) {
  return /^[A-Za-z0-9._/:@-]+$/.test(value) ? value : shellQuote(value);
}

export function formatWaitCommand(targetName, jobId, opts = {}) {
  const parts = [
    "node scripts/boat/run.mjs wait",
    "--name",
    quoteArgIfNeeded(targetName),
    "--job-id",
    quoteArgIfNeeded(jobId),
    "--wait-timeout",
    String(opts.waitTimeout || DEFAULT_DETACHED_WAIT_TIMEOUT),
  ];
  if (opts.ttl && opts.ttl !== DEFAULT_SANDBOX_TTL) parts.push("--ttl", String(opts.ttl));
  if (opts.keep) parts.push("--keep");
  for (const pull of opts.pulls || []) {
    parts.push("--pull", quoteArgIfNeeded(`${pull.remotePath}:${pull.localPath}`));
  }
  return parts.join(" ");
}

export function emitJobResult(payload, { json = false, quietLog = false } = {}) {
  if (json) {
    console.log(JSON.stringify(payload, null, 2));
    return;
  }
  const elapsed = payload.elapsedSeconds !== null && payload.elapsedSeconds !== undefined ? `${payload.elapsedSeconds}s` : "?";
  const exitNote = payload.exitCode !== null && payload.exitCode !== undefined ? ` exit=${payload.exitCode}` : "";
  console.log(`[boat] Job ${payload.jobId} on ${payload.sandboxName} (${payload.sandboxId}): state=${payload.state}${exitNote} elapsed=${elapsed}`);
  if (payload.command) {
    console.log(`[boat] Command: ${payload.command}`);
  }
  if (!quietLog && payload.logText) {
    process.stdout.write(payload.logText.endsWith("\n") ? payload.logText : `${payload.logText}\n`);
  }
}

export function launchDetachedJob({ sandboxId, targetName, jobId, runId, remoteRepoPath, remoteCommand, opts, runBoatExecCapture }) {
  const startScript = buildDetachedStartScript({
    jobId,
    remoteRepoPath,
    remoteCmd: remoteCommand,
    lockPath: DEFAULT_REMOTE_LOCK_PATH,
    lockRunId: runId,
  });
  const startOut = runBoatExecCapture(sandboxId, startScript, { timeout: 60 });
  const started = parseDetachedStartOutput(startOut);

  const waitCmd = formatWaitCommand(targetName, started.jobId, opts);
  const statusCmd = `node scripts/boat/run.mjs --status ${started.jobId} --name ${targetName}`;
  if (opts.json) {
    console.log(
      JSON.stringify(
        {
          sandboxName: targetName,
          sandboxId,
          jobId: started.jobId,
          pid: started.pid,
          logPath: started.logPath,
          startedAt: started.startedAt,
          remoteCommand,
          waitCommand: waitCmd,
          statusCommand: statusCmd,
        },
        null,
        2,
      ),
    );
  } else {
    console.log(`[boat] Started detached job ${started.jobId} on ${targetName} (${sandboxId}, pid=${started.pid})`);
    console.log(`[boat] Log: ${started.logPath}`);
    console.log(`[boat] Wait:   ${waitCmd}`);
    console.log(`[boat] Status: ${statusCmd}`);
  }
  return started;
}

export async function handleDetachedInspect(
  opts,
  targetName,
  {
    transitionStates,
    findExistingSandbox,
    waitForSandboxSettled,
    runBoatExecCapture,
    pullArtifacts,
    stopSandbox,
    sleepMs,
    acquireRemoteLock = null,
    markRemoteLockStopping = null,
    releaseRemoteLock = null,
    extendSandboxTtl = null,
  },
) {
  if (opts.dryRun) {
    console.log(
      JSON.stringify(
        {
          subcommand: opts.subcommand,
          targetName,
          jobId: opts.jobId,
          waitTimeout: opts.subcommand === "logs" ? 0 : opts.waitTimeout,
          pollInterval: opts.pollInterval,
          tail: opts.tail,
          keep: opts.keep,
          pulls: opts.pulls,
        },
        null,
        2,
      ),
    );
    return 0;
  }

  let box = findExistingSandbox(targetName);
  if (!box) {
    throw new Error(`No sandbox named "${targetName}" found.`);
  }
  if (transitionStates.has(box.state)) {
    await waitForSandboxSettled(box.id, box.name);
    box = findExistingSandbox(targetName);
    if (!box) {
      throw new Error(`Sandbox "${targetName}" disappeared while transitioning.`);
    }
  }
  if (box.state === "stopped") {
    const payload = {
      sandboxName: targetName,
      sandboxId: box.id,
      sandboxState: "stopped",
      jobId: opts.jobId,
      state: "stopped",
    };
    if (opts.json) {
      console.log(JSON.stringify(payload, null, 2));
    } else {
      console.error(`[boat] Sandbox ${targetName} (${box.id}) is stopped; detached job state cannot be read while stopped.`);
    }
    return 1;
  }

  const inspectRemoteJob = (params) => {
    const out = runBoatExecCapture(box.id, buildDetachedInspectScript(params), { timeout: 60 });
    return parseDetachedInspectOutput(out);
  };

  // Acquire the remote run lock and mark it `stopping:*` before stopping the sandbox so
  // `wait` never kills a newer active run that started after this job released the lock.
  const stopSandboxIfUnlocked = () => {
    if (opts.keep) return false;
    if (acquireRemoteLock && markRemoteLockStopping) {
      const stopRunId = `wait-stop-${process.pid}-${randomBytes(4).toString("hex")}`;
      try {
        acquireRemoteLock(box.id, targetName, stopRunId, { forceUnlock: false, allowStoppedLock: false });
      } catch (lockErr) {
        console.error(`[boat] Warning: leaving ${targetName} (${box.id}) running because another run holds the lock (${lockErr.message}).`);
        return false;
      }
      try {
        markRemoteLockStopping(box.id, stopRunId);
      } catch (markErr) {
        console.error(`[boat] Warning: failed to mark lock stopping on ${box.id}: ${markErr.message}`);
      }
    }
    stopSandbox(box.id, targetName);
    return true;
  };

  // If the detached wrapper itself was SIGKILLed (e.g. OOM), its EXIT trap never ran;
  // perform an owner-checked release for `detached-<jobId>` so the sandbox is not wedged.
  const releaseLostJobLock = (lostJobId) => {
    if (!lostJobId || !releaseRemoteLock) return;
    try {
      releaseRemoteLock(box.id, `detached-${lostJobId}`);
    } catch (unlockErr) {
      console.error(`[boat] Warning: failed to release lost job lock on ${box.id}: ${unlockErr.message}`);
    }
  };

  const maybeExtendSandboxTtl = () => {
    if (opts.subcommand !== "wait" || !extendSandboxTtl || !opts.ttl) return;
    try {
      extendSandboxTtl(box.id, opts.ttl);
    } catch (extErr) {
      console.error(`[boat] Warning: failed to extend sandbox TTL on ${box.id}: ${extErr.message}`);
    }
  };

  if (opts.subcommand === "logs" || opts.waitTimeout === 0) {
    const info = inspectRemoteJob({ jobId: opts.jobId, tailLines: opts.tail, logOffset: null });
    if (!info.found) {
      throw new Error(`No detached job${opts.jobId ? ` "${opts.jobId}"` : ""} found on ${targetName} (${box.id}).`);
    }
    if (info.state === "running") {
      maybeExtendSandboxTtl();
      const payload = { sandboxName: targetName, sandboxId: box.id, ...info };
      emitJobResult(payload, { json: opts.json });
      if (!opts.json) {
        console.log(`[boat] Continue waiting: ${formatWaitCommand(targetName, info.jobId, opts)}`);
      }
      return opts.subcommand === "logs" ? 0 : EXIT_CODE_STILL_RUNNING;
    }
    if (info.state === "completed") {
      let sandboxStopped = false;
      if (opts.subcommand === "wait") {
        if (info.exitCode === 0 && opts.pulls.length > 0 && info.remoteHome) {
          pullArtifacts(box.id, path.posix.join(info.remoteHome, DEFAULT_REMOTE_DIR), opts.pulls);
        }
        sandboxStopped = stopSandboxIfUnlocked();
      }
      const payload =
        opts.subcommand === "wait"
          ? { sandboxName: targetName, sandboxId: box.id, ...info, sandboxStopped }
          : { sandboxName: targetName, sandboxId: box.id, ...info };
      emitJobResult(payload, { json: opts.json });
      return opts.subcommand === "logs" ? 0 : (info.exitCode ?? 1);
    }
    if (opts.subcommand === "wait" && info.state === "lost") {
      releaseLostJobLock(info.jobId);
    }
    const payload = { sandboxName: targetName, sandboxId: box.id, ...info };
    emitJobResult(payload, { json: opts.json });
    return 1;
  }

  let interruptedSignal = null;
  const onSignal = (signal) => {
    interruptedSignal = signal;
  };
  process.on("SIGINT", onSignal);
  process.on("SIGTERM", onSignal);

  try {
    const deadline = Date.now() + opts.waitTimeout * 1000;
    let info = inspectRemoteJob({ jobId: opts.jobId, tailLines: opts.tail, logOffset: null });
    if (!info.found) {
      throw new Error(`No detached job${opts.jobId ? ` "${opts.jobId}"` : ""} found on ${targetName} (${box.id}).`);
    }
    const jobId = info.jobId;
    const initiallyTerminal = info.state !== "running";
    let logOffset = info.logBytes;

    if (info.state === "running") {
      maybeExtendSandboxTtl();
    }

    if (!opts.json) {
      emitJobResult({ sandboxName: targetName, sandboxId: box.id, ...info }, { json: false });
    }

    while (info.state === "running" && Date.now() < deadline && !interruptedSignal) {
      const remainingMs = deadline - Date.now();
      const sleepFor = Math.min(opts.pollInterval * 1000, Math.max(0, remainingMs));
      if (sleepFor > 0) {
        await sleepMs(sleepFor);
      }
      if (interruptedSignal) break;
      info = inspectRemoteJob({
        jobId,
        tailLines: opts.tail,
        logOffset: opts.json ? null : logOffset,
      });
      if (!opts.json && info.logText) {
        process.stdout.write(info.logText);
      }
      logOffset = info.nextOffset;
    }

    // Drain any remaining log bytes written right before exit when streaming.
    while (!opts.json && info.state === "completed" && logOffset < info.logBytes && !interruptedSignal) {
      info = inspectRemoteJob({ jobId, tailLines: opts.tail, logOffset });
      if (info.logText) {
        process.stdout.write(info.logText);
      }
      if (info.nextOffset <= logOffset) break;
      logOffset = info.nextOffset;
    }

    if (interruptedSignal) {
      if (!opts.json) {
        console.error(
          `\n[boat] Detached wait interrupted by ${interruptedSignal}; remote job ${jobId} is still running on ${targetName} (${box.id}).\n` +
            `[boat] Resume waiting: ${formatWaitCommand(targetName, jobId, opts)}`,
        );
      }
      return interruptedSignal === "SIGINT" ? 130 : 143;
    }

    if (info.state === "running") {
      const payload = {
        sandboxName: targetName,
        sandboxId: box.id,
        ...info,
        timedOutWaiting: true,
        nextCommand: formatWaitCommand(targetName, jobId, opts),
      };
      if (opts.json) {
        console.log(JSON.stringify(payload, null, 2));
      } else {
        console.log(`[boat] Job ${jobId} is still running after ${opts.waitTimeout}s wait slice (elapsed=${info.elapsedSeconds ?? "?"}s). Sandbox kept alive.`);
        console.log(`[boat] Continue waiting: ${payload.nextCommand}`);
      }
      return EXIT_CODE_STILL_RUNNING;
    }

    if (info.state === "completed") {
      if (info.exitCode === 0 && opts.pulls.length > 0 && info.remoteHome) {
        pullArtifacts(box.id, path.posix.join(info.remoteHome, DEFAULT_REMOTE_DIR), opts.pulls);
      }
      const sandboxStopped = stopSandboxIfUnlocked();
      const payload = { sandboxName: targetName, sandboxId: box.id, ...info, sandboxStopped };
      if (opts.json) {
        console.log(JSON.stringify(payload, null, 2));
      } else if (!initiallyTerminal) {
        emitJobResult(payload, { json: false, quietLog: true });
      }
      return info.exitCode ?? 1;
    }

    if (info.state === "lost") {
      releaseLostJobLock(info.jobId);
    }
    const payload = { sandboxName: targetName, sandboxId: box.id, ...info };
    if (opts.json) {
      console.log(JSON.stringify(payload, null, 2));
    } else if (!initiallyTerminal) {
      emitJobResult(payload, { json: false, quietLog: true });
    }
    return 1;
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
  }
}
