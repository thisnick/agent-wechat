# Repository scripts

These instructions apply to `scripts/`. Follow the repository's root agent guide
as well.

`scripts/` holds tooling that no single package owns. Run scripts from the
repository root with the Node version in `.node-version`: several resolve paths
from the working directory.

## Where a script belongs

| Script | Home |
| --- | --- |
| A test or tool for one package | That package: `packages/client-ui/scripts/`, `packages/openclaw-extension/test/smoke/` or `packages/native-client-rust/scripts/`. Never `packages/cli/scripts/`: npm publishes that folder. |
| CI runner setup, caching and artifact handoff | `ci/` |
| Remote Boat sandbox setup and incremental build runner | `boat/` (see `scripts/boat/boat.md`) |
| Hosted Mac setup and command runner | `revyl/` (see `scripts/revyl/revyl.md`) |
| Versioning, release builds, packaging, release notes and publication | `release/` |
| A smoke test that spans packages or checks a built executable, npm package, image or service unit | `smoke/` |
| Translation checks | `i18n/` (`pnpm i18n`) |
| Public interface listings | `interfaces/` (`pnpm interfaces`) |
| Rust-to-TypeScript contract generation | `generate-types.sh` (`pnpm generate-types`) |

Name a script for what it does. The folder already gives its category, so don't
repeat it or add a `native-` prefix. Put a script's unit test beside it as
`<name>.test.mjs` or `<name>.test.py`.

## Paths

Scripts in `ci/`, `boat/`, `revyl/`, `release/` and `smoke/` sit two levels below the
repository root. Build paths from the script's own location at that depth:

| Language | Repository root |
| --- | --- |
| JavaScript | `resolve(import.meta.dirname, '../..')` |
| Python | `Path(__file__).resolve().parents[2]` |
| Bash | `$(cd "$(dirname "$0")/../.." && pwd)` |

Moving a script changes that depth, so:

1. Update its self-relative paths and imports. Imports of build output such as
   `packages/shared/dist/index.js` point at files Git doesn't track, so a search
   won't confirm them; run the script.
2. Search the repository, except CHANGELOGs, for the old path. Workflows,
   `package.json`, `RELEASING.md`, `deploy/native/README.md`, the root
   `AGENTS.md` and package READMEs all name scripts by path.
3. Run the script's tests and every script that imports it.

## CI wiring

CI runs most script tests by file name, so a new test runs only once you add it
to its job:

| Tests | Workflow and job |
| --- | --- |
| `release/*.test.mjs`, except `preflight`, `merge` and `image` | `ci.yml` `release-tools`; `release/crates.test.mjs` also runs in `rust-crates.yml` |
| `ci/*.test.*`, `boat/*.test.mjs`, `revyl/*.test.mjs`, `release/build.test.py`, `release/{preflight,merge,image}.test.mjs`, `smoke/media-assertions.test.mjs`, `smoke/soak-*.test.mjs` | `ci.yml` `helpers` |
| `interfaces/*.test.mjs` | `interfaces.yml` |
| `i18n/*.test.mjs` | `ci.yml` `ts` and `docs` |

Most workflows' top-level `paths` filters use folder globs such as
`scripts/release/**`, while `native-dist-{linux,windows,macos}.yml` also list
the individual `scripts/ci/` and `scripts/smoke/` files they run in both
`on.pull_request.paths` and `dorny/paths-filter`. The job-level
`dorny/paths-filter` lists in `ci.yml`, `native-client.yml` and
`native-dist-{linux,windows,macos}.yml` name scripts individually. If a script
is missing there, a PR that changes it won't run its job.

`native-release.yml` and the publish steps of `rust-crates.yml` run only during a
release, so no PR exercises them. Run the unit tests of the scripts they call and
check every path they name.

## Side effects

Most scripts read the checkout and write only to a temporary folder or a named
output folder. These do more. Don't run them against real services; test them
through their unit tests.

| Script | Effect |
| --- | --- |
| `release/preflight.mjs --reserve-tag` | Creates the version tag on GitHub, using `GH_TOKEN` |
| `release/crates.mjs publish` | Publishes crates to crates.io. `plan` and `publish` refuse to run outside the main-branch release workflow. |
| `release/crates-release.mjs prepare\|finish` | `prepare` creates the `crates-vVERSION` tag on GitHub; `finish` creates its GitHub release. Both refuse to run outside the main-branch release workflow. |
| `release/sync-version.mjs` | Rewrites package manifests, the desktop Tauri config and Cargo lockfiles. `pnpm version-packages` runs it. |
| `release/pr-guard.mjs` | `check` reads `refs/heads/main` and writes `current` to `GITHUB_OUTPUT`; `cleanup` closes open same-repo `changeset-release/main` PRs and deletes that branch when `main` is still at `GITHUB_SHA`. Runs in `release.yml`. |
| `ci/install-npm.sh`, `release/trigger.mjs`, `release/crates-release.mjs trigger` | Need GitHub Actions files such as `GITHUB_PATH`, `GITHUB_ENV`, `GITHUB_OUTPUT` or `GITHUB_EVENT_PATH`, and fail without them |
| `ci/media-runtime.mjs DIR` | Downloads the desktop's pinned media helpers listed in `packages/desktop/media-assets.json` |
| `ci/wait-artifact.mjs NAME --target T --job JOB` | Reads the current workflow run's jobs and artifacts through the GitHub API with `GH_TOKEN` until job `JOB` for target `T` succeeds and `NAME` is listed, or that job fails. Needs `GITHUB_REPOSITORY`, `GITHUB_RUN_ID` and `GITHUB_RUN_ATTEMPT`, so it only works inside a workflow job. |
| `ci/claude-review-comment.mjs` | Creates or replaces the Claude review summary comment on a pull request. Only `claude-code-review.yml` calls it, through `actions/github-script`. |
| `ci/ui-videos-comment.mjs` | Commits recorded UI videos under `refs/ui-videos/pr-<number>`, keeping earlier ones, and creates or updates the UI videos comment on a pull request. Only the `videos` job of `ui-screenshots.yml` calls it, through `actions/github-script`. |
| `ci/ui-baseline.mjs BASE DIR` | Reads `refs/ui-baselines/*` with `git ls-remote` and fetches the chosen baseline into `DIR`. Runs in `ui-screenshots.yml`. |
| `ci/visual-review.mjs` | Pushes a pull request's changed screenshots to `refs/ui-screenshots/pr-<number>` or a main commit's screenshots to `refs/ui-baselines/<commit>` with `git push`, creates or updates the UI screenshots comment, and sets the Visual approval status. Only the `review` job of `ui-screenshots.yml` calls it, through `actions/github-script`. |
| `ci/visual-approval.mjs` | Records or resets the `visual-approved` label's approval in a PR comment, removes the label when the screenshots changed, and sets the Visual approval status. `visual-review.mjs` and `visual-approval.yml` call it. |
| `ci/prune-refs.mjs` | Deletes hidden refs: `refs/{ui-videos,ui-screenshots,pr-media,demo-videos,cli-videos,ui-captures}/pr-<number>` 30 days after that pull request closes, and `refs/ui-baselines/<commit>` after 90 days except the newest. Only `prune-refs.yml` calls it, through `actions/github-script`; its weekly run deletes, and a manual run only lists unless `apply` is ticked. |
| `boat/run.mjs` | Creates, forks, resumes, stops, or deletes remote Boat sandboxes and runs commands inside them (use `--dry-run` to inspect without calling `boat`). |
| `boat/setup.sh` | Runs inside a Boat sandbox to install missing apt packages, pinned Rust/Node/pnpm toolchains, and workspace dependencies. |
| `revyl/run.mjs` | Starts and stops billed Revyl Macs, sends the checkout's changes to them and runs commands there. |
| `revyl/setup.sh` | Runs on a Revyl Mac to install the pinned Rust/Node/pnpm toolchains and workspace dependencies. |

## Smoke tests

The smoke tests use synthetic accounts, data and temporary folders. None of them
logs in to WeChat or sends a message.

| Command | Needs |
| --- | --- |
| `node scripts/smoke/platform.mjs /abs/path/to/wx` | A built `wx` |
| `node scripts/smoke/package.mjs DIR` | `pnpm install`, and artifacts from `release/build.sh` or `release/portable-build.mjs` in `DIR` |
| `node scripts/smoke/simulator.mjs` | Binaries from `cargo build --workspace --profile test`; `pnpm native:simulator:smoke` builds and runs it |
| `node scripts/smoke/soak.mjs` | `wx-dev` from `cargo build --profile test -p wechat-simulator`. `SOAK_ROUNDS`, `SOAK_SEED`, `SOAK_CHECKPOINT_EVERY` and `SOAK_IDLE_SECONDS` size the run; CI runs 6 rounds on pull requests and 60 nightly (`soak.yml`). It checks the hub's work counts against `LIMITS` in the script and prints the measured numbers at each checkpoint, and its Moments requests against the soak's Moments activity (`soak-moments.mjs`). It also checks what each saved sync position costs (`soak-positions.mjs`), once from a nearly full official store. |
| `node scripts/smoke/soak-extremes.mjs` | The same `wx-dev`. `SOAK_SEED` chooses when connections drop. Signs in and catches up on 1,000 waiting messages while the connection drops, then fills the account with 150,000 people and 2,000 chats. It checks the files the hub holds open (`soak-files.mjs`, Linux only) and what each request reads of the profile's databases (`soak-reads.mjs`) against `LIMITS` in the script. `soak.yml` runs it beside `soak.mjs`. |
| `node scripts/smoke/soak-faults.mjs` | The same `wx-dev`, and a C compiler on Linux. Checks that an event-stream client that stops reading holds up nobody (`soak-streams.mjs`), that unusual names and messages don't stop the messages after them, and that the hub recovers from a full disk without losing any. `disk-full.c` makes the disk look full to the hub only; elsewhere than on Linux that stage is left out. `soak.yml` runs it beside `soak.mjs`. |
| `node --experimental-strip-types scripts/smoke/calls-api.mjs` | `pnpm build` and the same Rust binaries. `WX_BINARY` and `WX_CALLS_FIXTURE_BINARY` override their paths. |
| `python3 scripts/smoke/container.py IMAGE` | Docker and an image from `pnpm build:image` |
| `python3 scripts/smoke/service.py /abs/path/to/wx` | `systemd-analyze` with a running user session |
| `bash scripts/release/build.sh [DIR]` | Docker. Builds the Linux release in a Debian Bookworm container and runs `packages/native-client-rust/scripts/smoke.py` on it. |
