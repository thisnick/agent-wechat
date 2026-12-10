/**
 * Remote shell helpers for Boat sandboxes: quoting, per-sandbox locks,
 * stale CMakeCache.txt hygiene, and remote command wrapping.
 */
export const DEFAULT_REMOTE_DIR = "agent-wechat";
export const DEFAULT_REMOTE_LOCK_PATH = "/tmp/aw-boat-run.lock";
export const DEFAULT_REMOTE_STATE_REL_DIR = ".local/share/agent-wechat-boat";

export function shellQuote(value) {
  return `'${String(value).replace(/'/g, `'\\''`)}'`;
}

/**
 * Shell snippet that detects and removes stale Cargo CMake build caches (such as
 * `opusic-sys` after a sandbox fork/resume under a different path or toolchain).
 * Runs in a subshell so no shell options or temporary variables leak to the caller.
 */
export function buildStaleCmakeCleanupSnippet() {
  return `(
  _aw_repo_real="$(pwd -P)"
  for _aw_cache in \\
    packages/native-client-rust/target/*/build/*/out/build/CMakeCache.txt \\
    packages/native-client-rust/target/*/*/build/*/out/build/CMakeCache.txt \\
    packages/native-client-rust/target/*/build/*/out/CMakeCache.txt \\
    packages/native-client-rust/target/*/*/build/*/out/CMakeCache.txt
  do
    [ -f "$_aw_cache" ] || continue
    _aw_cache_dir="$(cd "$(dirname "$_aw_cache")" 2>/dev/null && pwd -P)" || continue
    _aw_recorded_dir="$(sed -n 's/^CMAKE_CACHEFILE_DIR:INTERNAL=//p' "$_aw_cache" | head -n 1)"
    _aw_home_dir="$(sed -n 's/^CMAKE_HOME_DIRECTORY:INTERNAL=//p' "$_aw_cache" | head -n 1)"
    _aw_cc="$(sed -n 's/^CMAKE_C_COMPILER:FILEPATH=//p' "$_aw_cache" | head -n 1)"
    _aw_stale=""
    if [ -z "$_aw_recorded_dir" ] || [ "$_aw_recorded_dir" != "$_aw_cache_dir" ]; then
      _aw_stale="cache-dir-mismatch"
    elif [ -n "$_aw_home_dir" ] && [ ! -d "$_aw_home_dir" ]; then
      _aw_stale="missing-source-dir"
    elif [ -n "$_aw_home_dir" ]; then
      case "$_aw_home_dir" in
        */packages/native-client-rust/*)
          case "$_aw_home_dir" in
            "$_aw_repo_real"/*) ;;
            *) _aw_stale="source-dir-outside-repo" ;;
          esac
          ;;
      esac
    fi
    if [ -z "$_aw_stale" ] && [ -n "$_aw_cc" ]; then
      case "$_aw_cc" in
        /*) [ -x "$_aw_cc" ] || _aw_stale="missing-c-compiler" ;;
      esac
    fi
    if [ -n "$_aw_stale" ]; then
      if [ "$(basename "$_aw_cache_dir")" = "build" ]; then
        echo "[boat] Removing stale CMake build dir ($_aw_stale): $_aw_cache_dir" >&2
        rm -rf "$_aw_cache_dir"
      else
        echo "[boat] Removing stale CMake cache ($_aw_stale): $_aw_cache" >&2
        rm -rf "$_aw_cache" "$_aw_cache_dir/CMakeFiles"
      fi
    fi
  done
)`;
}

/**
 * Wrap an arbitrary remote command so it loads the Boat build environment and
 * clears stale CMakeCache.txt directories without forcing `set -euo pipefail`
 * onto the user's command.
 */
export function buildRemoteCommandScript(remoteCmd, { cleanStaleCmake = true } = {}) {
  const parts = [
    `if [ -f "$HOME/${DEFAULT_REMOTE_STATE_REL_DIR}/env.sh" ]; then`,
    "  # shellcheck disable=SC1091",
    `  . "$HOME/${DEFAULT_REMOTE_STATE_REL_DIR}/env.sh"`,
    "fi",
  ];
  if (cleanStaleCmake) {
    parts.push(buildStaleCmakeCleanupSnippet());
  }
  parts.push(remoteCmd);
  return `${parts.join("\n")}\n`;
}

export function wrapWithMutex(lockPath, body, { setShellOpts = true } = {}) {
  return `${setShellOpts ? "set -eu\n" : ""}LOCK_STATE=${shellQuote(lockPath)}
LOCK_FLOCK="\${LOCK_STATE}.flock"
LOCK_MUTEX="\${LOCK_STATE}.mutex"
_aw_run_locked() {
${body}
}
if command -v flock >/dev/null 2>&1; then
  exec 9>"$LOCK_FLOCK"
  flock -x 9
  _aw_run_locked
  exec 9>&-
else
  _aw_tries=0
  while ! mkdir "$LOCK_MUTEX" 2>/dev/null; do
    _aw_tries=$((_aw_tries + 1))
    if [ "$_aw_tries" -gt 200 ]; then
      echo "Timed out waiting for lock mutex" >&2
      exit 1
    fi
    sleep 0.05
  done
  trap 'rmdir "$LOCK_MUTEX" 2>/dev/null || true' EXIT
  _aw_run_locked
fi
`;
}

export function buildLockAcquireScript(lockPath, runId, { forceUnlock = false, allowStoppedLock = false } = {}) {
  return wrapWithMutex(
    lockPath,
    `  CURRENT="$(cat "$LOCK_STATE" 2>/dev/null || true)"
  if [ -z "$CURRENT" ] || [ ${forceUnlock ? "1" : "0"} -eq 1 ]; then
    printf 'active:%s\\n' ${shellQuote(runId)} > "$LOCK_STATE"
    echo "LOCK_ACQUIRED=1"
    return 0
  fi
  if [ ${allowStoppedLock ? "1" : "0"} -eq 1 ]; then
    case "$CURRENT" in
      stopping:*)
        printf 'active:%s\\n' ${shellQuote(runId)} > "$LOCK_STATE"
        echo "LOCK_ACQUIRED=1"
        return 0
        ;;
    esac
  fi
  echo "LOCK_ACQUIRED=0"
  echo "LOCK_HOLDER=$CURRENT"`,
  );
}

export function buildLockMarkStoppingScript(lockPath, runId) {
  return wrapWithMutex(
    lockPath,
    `  CURRENT="$(cat "$LOCK_STATE" 2>/dev/null || true)"
  if [ "$CURRENT" = ${shellQuote(`active:${runId}`)} ]; then
    printf 'stopping:%s\\n' ${shellQuote(runId)} > "$LOCK_STATE"
  fi`,
  );
}

export function buildLockReleaseScript(lockPath, runId, { setShellOpts = true } = {}) {
  return wrapWithMutex(
    lockPath,
    `  CURRENT="$(cat "$LOCK_STATE" 2>/dev/null || true)"
  if [ "$CURRENT" = ${shellQuote(`active:${runId}`)} ]; then
    rm -f "$LOCK_STATE"
  fi`,
    { setShellOpts },
  );
}
