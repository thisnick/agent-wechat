# Remote Builds on Boat

Use `scripts/boat/run.mjs` to offload Rust and TypeScript builds, lint, and tests to a [Boat](https://boat.dev) Ubuntu 24.04 sandbox without storing repository config, environment variables, or secrets in Boat.

Every sandbox is created with `--no-env --no-monitoring`:
- **No Boat dashboard setup** is required; any developer or agent with `boat login` can run it immediately.
- **No account secrets, GitHub tokens, or AI credentials** are injected into build sandboxes.
- **All toolchain pins live in this repo** ([rust-toolchain.toml](../../rust-toolchain.toml), [.node-version](../../.node-version), [package.json](../../package.json), and pinned `cargo-nextest` in [setup.sh](./setup.sh) matching [.github/workflows/native-client.yml](../../.github/workflows/native-client.yml)).

## Quick start (for any fresh agent or checkout)

Prerequisite: `boat` CLI installed and signed in (`boat status`).

```bash
# Run a preset remotely (syncs your code, runs, stops sandbox at $0/hr)
node scripts/boat/run.mjs --preset rust-lint
node scripts/boat/run.mjs --preset rust-test
node scripts/boat/run.mjs --preset ts
node scripts/boat/run.mjs --preset verify

# Run workspace Rust tests directly with cargo-nextest + tmpfs test temp dir
node scripts/boat/run.mjs -- \
  'TMPDIR="${AW_TEST_TMPDIR:-/tmp}" cargo +1.93.1 nextest run --workspace --locked --profile ci --manifest-path packages/native-client-rust/Cargo.toml && TMPDIR="${AW_TEST_TMPDIR:-/tmp}" cargo +1.93.1 test --workspace --locked --doc --manifest-path packages/native-client-rust/Cargo.toml'

# Run a single crate's tests quickly while iterating (keep sandbox warm between edits)
node scripts/boat/run.mjs --keep -- \
  'TMPDIR="${AW_TEST_TMPDIR:-/tmp}" cargo +1.93.1 nextest run --locked --profile ci --manifest-path packages/native-client-rust/Cargo.toml -p wechat-core'
```

Optional: warm a shared stopped base sandbox on `main` once so new branches/agents fork an already-compiled `target/` and `node_modules/` in seconds:

```bash
node scripts/boat/run.mjs seed
```

## Fast test execution (`cargo-nextest` and tmpfs `AW_TEST_TMPDIR`)

- [setup.sh](./setup.sh) installs the pinned, SHA-256 verified `cargo-nextest` binary into `$HOME/.local/bin` (persisted across Boat stop/resume snapshots; skipped automatically once already at the pinned version).
- Every remote command sources `$HOME/.local/share/agent-wechat-boat/env.sh`, which exports `AW_TEST_TMPDIR=/dev/shm/aw-tests` (and creates it on each run after cold stops wipe tmpfs) whenever `/dev/shm` is writable and has at least 512 MiB free.
- `--preset rust-test` and `--preset verify` run `cargo nextest run --workspace --locked --profile ci` followed by `cargo test --workspace --locked --doc` (because nextest does not run documentation tests), with `TMPDIR="${AW_TEST_TMPDIR:-${TMPDIR:-/tmp}}"`. Scoping `TMPDIR` to test runs avoids SQLCipher/profile disk fsync bottlenecks without redirecting large non-test temp files (tarballs, Docker layers) into `/dev/shm`.

## Detached / bounded-wait workflow (survives timeouts & session restarts)

For long checks (`verify`, cold compiles, or full release builds) — and whenever running from an agent harness with a command timeout (such as 600s) — **use `--detach` + bounded `wait` slices instead of leaving a bare background bash job**:

- **Why never leave a bare background bash job at turn end:** When an agent turn ends, a bash timeout hits, or a session restarts, a local background `node scripts/boat/run.mjs ... &` client is killed or orphaned, losing its output and leaving the remote sandbox in an unknown state.
- **How `--detach` fixes this:** `--detach` starts the command inside the remote Boat VM under `setsid` (falling back to `nohup`) with stdout/stderr redirected to `$HOME/.local/share/agent-wechat-boat/jobs/<job-id>/output.log`, kernel boot ID recorded to `boot_id` (so a sandbox reboot reports `lost` instead of mistaking a reused PID for a running job), and exit code written atomically to `exit_code`. The sandbox stays running while the job executes (pass `--ttl 7200` for builds over an hour; each `wait` slice also refreshes `--ttl` while the job is running), and the remote run lock is held until the job itself exits. Any later session can inspect status, stream logs, wait in bounded foreground slices, and pull artifacts.

```bash
# 1. Start a long check detached (returns immediately with job ID & next command)
node scripts/boat/run.mjs --detach --preset verify

# 2. Wait in bounded foreground slices (default: 300s, well under a 600s tool timeout).
#    Streams live output. Returns exit code 124 if still running (leaving sandbox alive);
#    returns the job's real exit code when finished (and stops sandbox unless --keep).
node scripts/boat/run.mjs wait --wait-timeout 300

# Attach to a specific job ID and pull artifacts once it exits 0:
node scripts/boat/run.mjs --attach <job-id> --wait-timeout 300 \
  --pull packages/native-client-rust/target/release/wx:./wx

# Non-blocking status check + log tail (never stops the sandbox):
node scripts/boat/run.mjs --status <job-id> --tail 80
node scripts/boat/run.mjs logs --tail 100 --json
```

## How incremental builds & sandbox hygiene work

- **One sandbox per checkout & branch (`aw-build-<branch>-<hash>`):** Separate clones, worktrees, and branches each get a distinct sandbox name (including a checkout path hash so two clones on `main` or a branch named `base` never collide with each other or with the reserved `aw-build-base` seed). Pass `--name aw-<branch>` when you explicitly want a fixed name across checkouts or parallel runs. On each run, `run.mjs` checks `boat list --all --json` and picks the fastest path:
  1. Reuse the sandbox if idle/running (refusing if `busy` or if an atomic per-sandbox lock under `/tmp/aw-boat-run.lock` is held by another concurrent or detached run; pass `--name <other>` for parallel runs, or `--force-unlock` if a previous run was killed).
  2. Resume the sandbox if stopped (restoring warm `target/`, `/usr/local/cargo`, and `node_modules/`).
  3. Fork `aw-build-base` if a warm seed exists.
  4. Create a fresh sandbox and run [setup.sh](./setup.sh).
- **Automatic stale `CMakeCache.txt` cleanup:** Before running any remote command (foreground or detached), `run.mjs` inspects `packages/native-client-rust/target/*/build/*/out*/CMakeCache.txt` (such as `opusic-sys`) and removes build directories whose recorded cache path, source directory, or C compiler no longer matches the current sandbox. Valid warm caches are kept untouched.
- **Disk-backed local staging directory:** Temporary git staging directories and bundles are created under `AW_BOAT_TMPDIR` -> `TMPDIR` -> `$HOME/.cache/aw-boat-tmp` (cleaned up automatically on exit) instead of defaulting to a small `/tmp` tmpfs.
- **Zero-token `git bundle` sync:**
  - **Committed files:** Syncs only the incremental commit delta from the sandbox's `HEAD` to local `HEAD` (works for unpushed local commits and private forks too). Pass `--committed` (or `--ref origin/main`; prefer `origin/main` over local `main`, which can lag in worktrees and miss newer config such as `packages/native-client-rust/.config/nextest.toml`).
  - **Uncommitted files (default):** Captures tracked modifications, staged changes, deletions, renames, and untracked non-ignored files (including dot-directories like `.config/`) in a temporary Git object directory (never modifying your local `.git/`). On the sandbox, `git read-tree -m -u` updates **only** files whose content changed so untouched files keep their timestamps and Cargo/Turborepo perform true incremental builds.
  - **Scratch-folder safety:** Untracked files under `work/` are skipped by default (override with `--include-work`), and untracked files over 10 MiB (or 50 MiB total) fail fast unless excluded (`--exclude <path>`) or allowed (`--allow-large-untracked`).
- **Auto-stop after each run (`--keep` while iterating):** Sandboxes stop automatically when a foreground command or `wait` finishes (`$0/hr` compute while stopped; disk kept for at least 14 days; frees concurrent sandbox slots). Running TTL defaults to 1 hour (`--ttl 3600`, refreshed on reuse); pass `--ttl 7200` for longer builds or `--keep` while iterating rapidly so you don't pay stop/resume latency between consecutive runs, then run `node scripts/boat/run.mjs stop` when done.

## Useful commands

```bash
# Inspect your branch sandbox and warm seed
node scripts/boat/run.mjs status

# Build strictly committed origin/main (ignoring dirty working tree)
node scripts/boat/run.mjs --ref origin/main --preset rust-test

# Build a release binary and copy it back locally
node scripts/boat/run.mjs --pull packages/native-client-rust/target/release/wx:./wx -- \
  cargo +1.93.1 build --release --locked --package wx-native --manifest-path packages/native-client-rust/Cargo.toml

# Machine size. The default is large (8 vCPU, 16 GB). Use xlarge (16 vCPU, 32 GB) where the
# Boat plan includes it, or default (4 vCPU, 8 GB) where the plan has no large machines.
node scripts/boat/run.mjs --type xlarge --preset rust-test
node scripts/boat/run.mjs --type default --preset rust-test

# A stopped sandbox keeps its size, and so does the aw-build-base seed. Pass --type once to
# resize it on resume.
node scripts/boat/run.mjs --type large --preset rust-test

# Stop or permanently delete this branch's sandbox
node scripts/boat/run.mjs stop
node scripts/boat/run.mjs delete
```
