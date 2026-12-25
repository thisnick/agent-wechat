# Agent guide for agent-wechat

This repository provides a standalone native WeChat daemon, Rust CLI and OpenClaw channel. It communicates directly with WeChat and reads/writes supported official-format profiles without an official executable at runtime. Check implementation and validation before describing a capability as supported.

## Repository map

| Path | Responsibility |
| --- | --- |
| `packages/native-client-rust/` | Protocol, profile, sidecar store, account actors, HTTP daemon and Rust `wx` CLI. See `packages/native-client-rust/AGENTS.md` |
| `packages/shared/` | Private native TypeScript HTTP/SSE SDK and generated Rust contracts |
| `packages/cli/` | npm `wx` launcher and verified executable installer |
| `packages/openclaw-extension/` | OpenClaw native hosting, event custody, model handoff and media |
| `packages/client-ui/` | React client UI, its design system, scenes, journeys and locales. Runs inside the desktop app, or in a browser against the simulator or a daemon. See `packages/client-ui/AGENTS.md`, `packages/client-ui/DESIGN.md` and `packages/client-ui/README.md` |
| `packages/desktop/` | Tauri desktop app: bundles the client UI, `wx`, FFmpeg and FFprobe, and runs calls and notifications natively. See `packages/desktop/README.md` |
| `packages/rust-crates/` | Changesets package that versions the published Rust crates; not published to npm. See `packages/rust-crates/README.md` |
| `deploy/native/` | Native-only image, Compose and optional user-service examples |
| `scripts/` | Repository tooling: CI helpers, release scripts, cross-package smoke tests, translation and interface tooling. See `scripts/AGENTS.md` |
| `docs/` | Public documentation site. See `docs/AGENTS.md` |

Native routes/contracts live in `packages/native-client-rust/crates/wechat-api/`; run `pnpm generate-types` after exported Rust contract changes. The README is a concise user guide, not an exhaustive API specification. The former UI server, image, container CLI and Wechaty integrations are retired; Git history retains their implementation.

## Working rules

- Use neutral, accurate technical language in code, comments, docs, commits, and PRs. Do not imply unauthorized access or conceal how a feature works.
- Keep account credentials, tokens, private infrastructure details, and research-only material out of this public repository. Do not link to private research repositories from public docs.
- WeChat protocol, profile-format and reverse-engineering research findings are not kept in this repository. If a dedicated internal research/documentation repository is available, read and record those findings there instead; do not add `dev-notes/`-style research or validation notes here.
- Use an isolated test container and test account for behavior changes. Do not send messages to a live bot or modify a production container unless the task explicitly calls for it. Confirm the intended destination before any send.
- Preserve existing container data, official profiles and backups unless removal is explicitly requested. Retiring runtime source does not authorize deleting deployed containers, registry tags or volumes.
- Use one writer per official profile. Stop the official app before takeover; a caller assertion is not proof that an unmanaged app stopped. Do not infer arbitrary official-build or live ARM64 compatibility from synthetic tests.
- For multi-PR features that need live lab testing, combine compatible PR branches into one test binary when practical, batch consecutive daemon tests on a shared test account before restoring the official client (to avoid repeated phone re-authentication), and let the subagent running the live test acquire and release exclusive access to the test account directly instead of relaying it through a parent thread.
- Add a changeset for user-facing behavior or package changes. Documentation-only edits do not need one.
- UI text lives in `packages/client-ui/locales/en.json` and is shown with `t()`; docs are written in English under `docs/src/content/docs/`. Change only the English: translations, `<lang>.meta.json` and `sourceHash` are maintained by translators and the translation bot (see `docs/src/content/docs/contribute/translate.mdx`). Run `pnpm i18n check` after changing UI text or docs.
- Every PR must run `pnpm interfaces` and commit the result; see [Public interfaces](#public-interfaces).
- `wechat-protocol` is async and pure Rust: it has no blocking I/O API and no OpenSSL dependency (both were removed in 4.0, `#701`). Keep it that way: use the `crypto` module and the `ProtocolTransport` / `HttpTransport` APIs, and do not add blocking `std::net` or `reqwest::blocking` paths or an OpenSSL dependency to it (SQLCipher in `wechat-profile`/`wechat-store` remains OpenSSL-backed separately). See `packages/native-client-rust/AGENTS.md`.
- Follow the official client's verified implementation and storage for existing WeChat features. Settled message/contact/group state belongs in the supported official profile; read or derive it there instead of creating a parallel settled-state model in a sidecar. Sidecars may track pending work, raw receipts, deduplication, idempotency and recovery. Keep those operational records separate from canonical state and document why each is needed. An API may derive additional information from existing evidence without persisting a second copy. Treat behavior or retention beyond the official client as a separate proposed feature, state that difference, and obtain user agreement before implementing it. Missing or incomplete analysis is not evidence that extra storage is necessary.

## Code health

These rules apply to new and changed code. Existing code that breaks them is being reduced; don't add more.

- **Size.** Don't add new behavior to a function that is already over about 150 lines, a UI component over about 400, or a file over about 800 lines of non-test code. Extract a handler, hook or module first, then add to that. A narrow bug fix may change such code in place. Clippy enforces the function limit in the native workspace and the desktop crate (`too_many_lines`, thresholds in `packages/native-client-rust/clippy.toml` and `packages/desktop/src-tauri/clippy.toml`): a new function over 150 lines fails in code a Clippy job compiles, and the functions already over it carry `#[expect(clippy::too_many_lines)]`. Don't add that attribute to new code; when you shorten a marked function below the limit, Clippy tells you to remove it. `pnpm code-size` enforces part of this in CI: a file may not pass 1,500 lines, and a file already over that may not grow. After splitting a file, run `pnpm code-size --update` and commit `scripts/ci/code-size.baseline.json`. Put a test module over about 500 lines in its own file (`foo/tests.rs` or `foo_tests.rs`, whichever the crate already uses).
- **Errors.** Don't branch on an error's text (`to_string() ==`, `.contains(...)`), and don't add substring rules to the HTTP error mapping in `wechat-api`. An error the API reports by a code is raised from a constant in `wechat_error::codes` (`bail!(codes::MEDIA_QUEUE_FULL)`, `.context(codes::INVALID_CURSOR)`), declared there first and given a row in `wechat-api/src/error_map_recorded.rs`, and compared with `codes::X.is(&error)` or `ErrorCode::of(&error)` when the code must be the outermost error, or `codes::X.is_in(&error)` when a message may have been added on top with `.context("...")`. Don't raise a code as a string literal. The published crates can't use `wechat-error`: give their errors an enum such as `ProfileError`, or raise a declared code as a plain message, which `of` and `is` also recognise.
- **States and kinds.** A state, status, job kind or command name that code compares is an enum with a serde name, not a string literal. Don't compare bare WeChat message type or app subtype numbers such as `type === 49`: import a named constant or predicate, and if none exists yet, add it to `packages/shared` (TypeScript) or beside the type's Rust definition.
- **Payloads.** Read daemon and host payloads through the contract types (`wechat-api` structs, `packages/shared/src/native.generated.ts`, the OpenClaw SDK types), not by indexing `serde_json::Value` or casting to `any`. Type test fakes against the same types, so a contract change fails the test build.
- **One entry point per operation.** Before adding a public function, look for an existing one that reaches the same operation, and call it. Remove a public item when its last caller goes; a `pub` function used only by tests is not kept for the tests. In a published crate, the next rule applies first.
- **Published crates.** `wechat-platform`, `wechat-media`, `wechat-protocol`, `wechat-profile` and `wechat-calls` are published to crates.io and have users outside this repository. Before you remove or rename a public item in one of them, tell the owner which items and why, and wait for their agreement. The one outside user to check yourself is `wechaty/puppet-neo`, which builds `wechat-protocol` for `wasm32-unknown-unknown` with `pure-rust-crypto`: say in the same message whether its `wasm/src` uses the item. An agreed removal takes a `major` changeset for `@agent-wechat/rust-crates` and is listed under "Interface changes" in the PR.

  Don't add `#[doc(hidden)] pub mod` to a published crate, and don't add a file-wide `#![allow(deprecated)]` outside the `wechat-protocol` modules that `packages/native-client-rust/AGENTS.md` covers.
- **Lint.** `pnpm lint` runs Biome over the TypeScript, JavaScript and Astro files in `packages/`, `scripts/` and `docs/` with the rules in `biome.json`. Its `noFloatingPromises` rule catches an unhandled call to an async function it can resolve, not every promise, so still check that each promise is awaited or handled. Findings that existed when a rule was adopted are counted per package and rule in `scripts/ci/lint.baseline.json`; a count may not rise, and a rule with no entry allows none. Fix what you add instead of suppressing it. After fixing older findings, run `pnpm lint --update` and commit the baseline. Biome also formats the same files with the settings in `biome.json`: run `pnpm format:write` before committing. CI runs `pnpm format`, which fails on any file that is not formatted.
- **Parser tests.** A test for code that parses network or profile bytes needs at least one expected byte string that our own encoder did not produce. Say where it comes from without including private evidence.
- **Moving tests.** `native-portable.yml` skips some tests by module path (`--skip retention::tests::` and others). When you move or rename a test module, update those filters in the same change.
- **Data tables.** Generate large lookup tables or store them as binary data, with a test for any invariant the lookup relies on, such as sort order. A file that Rust reads with `include_bytes!` or `include_str!` must also be re-included in `deploy/native/Dockerfile.dockerignore`, which admits only `.rs` sources by default; otherwise the image build fails while Cargo and the tests pass.
- **Formatting.** Keep Rust lines within what `rustfmt` can format: don't write a statement, SQL string or closure chain as one line of several hundred characters. `pnpm code-size` fails on a new line over 200 columns, not counting single-line string literals and trailing `//` comments. Lines inside a multi-line literal or a block comment count as code. The check cannot see a long single-line SQL string, so wrap those yourself. Name the columns in every `INSERT`.
- **Blocking work.** In new or changed `wechat-api` handlers, run blocking store calls through the `work()` wrapper in `lib.rs`. Read an environment variable once at start-up, not inside a per-packet or per-message loop.
- **Scratch files.** Keep local captures, exports and experiments under `work/` at the repository root, which Git ignores. Don't leave them elsewhere in the checkout.

## Public interfaces

- Design HTTP APIs around resources. Default to `/v1/accounts/{account}/{resource}` for an account's collection and `/v1/accounts/{account}/{resource}/{id}` for an item. Use standard methods for reads, creation, partial updates and removal.
- Return a resource's related fields in its collection and detail representations where practical. Keep cache and upstream fetching behind the API, and refresh related fields together. Avoid parallel roots and operation-specific read routes such as `/contact-privacy/snapshots` for fields that belong to `/contacts`. Add a separate resource or action route when it has a distinct lifecycle or no clear standard method.
- Require an idempotency key only where a repeated request would do harm that can't be taken back: sending a message, moving money, posting, or anything else other people see. Don't require one when repeating the request leaves the same state, such as setting a remark, label, mute or pin to a given value, or when the caller can reverse the change without affecting anyone else. When you change a route that takes a key it doesn't need by this test, remove the key and list that under "Interface changes". Sending the same request again with the same key returns the original operation, so don't add a separate lookup-by-key route.

`interfaces/` lists every public interface, generated from the code: `wx` commands and flags, the APIs of the published crates and `wechat-hub`, the OpenClaw tools and configuration, the HTTP API routes and payloads, the calls WebSocket messages, the UI's URLs, and the SQL schema of the account and registry stores. See `interfaces/README.md`.

- **Every PR must run `pnpm interfaces`** before it is opened and before each later push, and commit whatever it changes under `interfaces/`. By default it runs only the listings whose sources changed; name listings (`pnpm interfaces http ui`) or pass `--all` to choose. The submitter generates the listings: CI only regenerates them to compare, fails when the committed files differ, and never commits them.
- Give every new command, flag, public item, tool parameter and config key help text, a doc comment or a description. A new `MISSING` row fails the Interface docs check.
- Give every new HTTP route a method in the TypeScript SDK (`packages/shared`), and add a row for it in `packages/shared/test/sdk-route-parity.test.mjs`. That test fails when a route in `interfaces/http/routes.txt` has no SDK method, or an SDK method sends a request no route answers. A route that needs no method of its own goes in the test's `NOT_IN_SDK` list with the reason.
- Change the account or registry schema only through a new migration and schema version. Never edit an existing migration.
- In the PR description, name the interface changes and anything the review comment flags as breaking.
- UI changes are reviewed visually: CI compares the scenes' screenshots with main's and shows what changed in one PR comment, and the owner approves with the `visual-approved` label, which the "Visual approval" status checks. Add or update a scene in `packages/client-ui/scenes/` when you add or change a screen. If the comment lists a scene you added as a possible duplicate, give it `coveredBy` or say in the PR why its screen differs. Never add the `visual-approved` label yourself.
- A PR that changes `interfaces/` needs the owner's `interfaces-approved` label. Never add that label yourself, and never merge while the Interface approval check is pending or failing.

## Pull request review

An independent Claude reviewer posts inline comments and one summary comment, with a confidence score, on pull requests (`.github/workflows/claude-code-review.yml`; what it checks is in `.github/claude-review/instructions.md`). It runs when a pull request from a branch of this repository is opened ready for review, marked ready or reopened, and whenever the `claude-review` label is added. Pushes alone don't start it.

- Before the first push, verify `pnpm format`, `pnpm lint`, `pnpm code-size`, `pnpm i18n check`, `pnpm generate-types --check`, and `pnpm interfaces --check` locally or on Boat (along with Rust `fmt`, `clippy`, and tests when Rust changed)—regenerating locally or pulling regenerated files from Boat and committing whenever a `--check` fails—and have a fresh agent with none of your session's context review the diff against this guide and `.github/claude-review/instructions.md`: in Claude Code, run `/code-review` on the branch; with other agents, start a new session or subagent. Fix what it finds, or say in the PR why not, so round one lands clean more often.
- Open PRs as drafts (or wait to push) while long local, mutation, or lab sweeps are still in flight. Batch review fixes, formatting, and any needed `main` merge into a single push instead of back-to-back pushes that cancel and restart full CI.
- Merge `main` into a PR branch only when GitHub reports a conflict or the PR needs a fix from `main`, not after every unrelated `main` commit. Avoid stacking independent features; when stacking is required, confirm the API shape before opening stacked follow-ups and wait for a tight cluster of base merges before restacking once.
- For community fork PRs (when to push to the fork vs. rebuild on a same-repo branch while preserving contributor commits, `Co-authored-by:` trailers, and GitHub Contributors credit), see `.github/community-prs.md`.
- Answer every finding from the Claude review: fix it or reply with the reason, then resolve the thread. Fix a Pre-existing finding if it's small; otherwise open an issue for it.
- After pushing fixes, add the `claude-review` label once to have the new commits reviewed, not after every push. On a fork's PR, it takes someone with write access to the repository.
- After you push a PR, stay with it while its workflows run, if your environment can watch them (a fork's PR needs approval before its workflows run). Wait for the checks and the Claude review, fix CI failures, and answer the review as above. If no review starts on its own (draft, bot-opened and fork PRs), add the `claude-review` label if you can; otherwise ask the maintainer in a PR comment. Interface approval and Visual approval wait for the owner, so list them in your summary instead of trying to fix them. The first review is round one, and each push of fixes plus one `claude-review` label starts the next. Stop after three rounds and summarize any open findings in a PR comment for the maintainer.
- Fill in the template's "Risk and rollback" section. Say plainly when installing the previous version would not undo the change, for example after a new migration or a changed stored format.
- When a bug gets past review and turns up later, in a lab test, from a user or in production, add what the reviewer would have needed to know to this guide or to the review instructions.

## Videos of UI changes

Make a video of the client UI only when the user asks for one, or when the task is to build or fix a specific use case in the UI. A video shows the flow over time against the simulator; it does not replace the scenes.

1. Copy `packages/client-ui/journeys/reply-in-chat.journey.mjs` to `journeys/<name>.journey.mjs` and script the use case: what to seed, which screen to open, the clicks and typing, and any simulator events. "Videos of the UI" in `packages/client-ui/README.md` lists the fields and helpers.
2. Record it with `pnpm --filter @agent-wechat/client-ui videos <name>`. Check the `-frames.png` contact sheet to confirm it shows the use case, and fix the journey until it does. Give the user the MP4 if your environment can send files.
3. Commit and push the journey. The UI screenshots workflow records it in its journeys job, with the simulator build the scenes use, and posts it in a PR comment.
4. Once the comment shows the video, delete the journey file in a new commit. Journeys are not kept in the repository unless the user asks; the comment keeps working without the file. To refresh the video after later changes, add the journey back the same way.

## Images and videos in pull requests

To show other images or videos in a PR for review (a CLI recording, a demo, before/after captures), publish them under `refs/pr-media/pr-<number>` once the PR exists, not in the PR's commits. That ref is not a branch, so clones don't fetch it, and the weekly Prune hidden refs workflow deletes it 30 days after the PR closes. CI publishes UI journey videos under `refs/ui-videos/` itself; don't write there or invent other namespaces. Images the docs or a README use belong in the repository as usual.

- Publish only synthetic data: the simulator, a test account, or a page with no account data. The repository is public, and so are these files.
- Each push replaces the ref with one parentless commit, so include every file the PR still links. Keep each file under 25 MB.
- Link files by commit: `https://raw.githubusercontent.com/thisnick/agent-wechat/<commit>/<file>`. GitHub shows PNG, JPEG and GIF inline but doesn't play a linked MP4, so show a GIF or PNG preview that links to the MP4.

```bash
files=(after.png demo.gif demo.mp4)   # paths of the files to publish
tree=$(for f in "${files[@]}"; do printf '100644 blob %s\t%s\n' "$(git hash-object -w "$f")" "$(basename "$f")"; done | git mktree)
commit=$(git commit-tree "$tree" -m "Media for #<number>")
git push --force origin "$commit:refs/pr-media/pr-<number>"
echo "https://raw.githubusercontent.com/thisnick/agent-wechat/$commit/"
```

## Documentation site

`docs/` is for people setting it up, people using it from the CLI, OpenClaw or their own code, and people who want to know how it works. Before adding or changing a docs page, read `docs/AGENTS.md`. It lists what each section is for, which page owns each topic, and how much detail goes in. Update the one page that owns the topic; don't add a page for a single feature, and don't hand-write flag, route or config lists that the code generates.

## Runtime boundaries

### Standalone native backend

Native tests and live server acceptance do not establish official-client rendering or recipient playback. Keep account/profile identity admission, per-account mutation guards, accepted credential generations, logout fences and durable projection journals intact. Commands this build can't apply (no supported effect, unknown command IDs, unsupported message types) are skipped as handled once their supported parts are applied: their raw bytes are sealed in the sidecar (`sync-control:`) and their kind is recorded (`skipped-control:`), so the official projected cursor can move (see `SKIPPED_BLOCKERS` in `sync_projection.rs`). Retained skipped-command samples stay sealed in the sidecar (`agent/control.sqlite`), never in the official profile (only an explicitly projected message writes to the official profile), and are bounded by retention to at most 32 newest samples per command form, 512 total, and 30 days (`favorite-skipped:` to 512 total and 30 days; owner decision, 2026-12-10, replacing unbounded retention from 2026-11-19). When `allowUnsafeProtocol = true`, unacknowledged unsafe-push records keep up to 512 total entries for 30 days without the 32-per-form cap; once acknowledged or when `allowUnsafeProtocol = false`, the normal 32-per-form / 512-total / 30-day bounds apply (owner decision, 2026-12-25). User unsafe-push handlers only observe pushes this build does not handle, never replace, delay, or veto built-in processing, and stop receiving a push form once a later release learns to handle it. A command whose follow-up is local work (a group refresh, sticker reconciliation, an exact contact lookup) is acknowledged at once and finished in the background. Never drop raw bytes belonging to an unfinished or blocked batch. Local repair uses already owned bytes and receipts; it must never resend or start a transfer. Profile handoff requires exclusive ownership and complete projection checks, or an explicit incomplete-copy request with reported gaps. Preserve unknown official files and never delete FTS databases as a general repair.

### Local data and media

Account registry/sidecars live under the configured `dataDir`; directly attached official profiles stay at their registered paths. Sidecar migrations belong in `crates/wechat-store/migrations/`; official schemas are checked before supported writers run. Never migrate an unknown official layout automatically.

Notifications do not imply that a message or its media is already available. Keep advertised and verified media variants separate. Cached verified bytes precede explicit expiry checks; missing expiry metadata or CDN 403/404 alone does not establish expiration. Never present raw XML as a retrieved attachment. Keep bounded pending/expired/unsupported/available responses and integrity/range checks intact. Local writeback repair uses owned bytes/receipts and must never resend or start a transfer.

Outgoing media/voice uses durable jobs and idempotency keys. Preserve per-note IDs, partial results and uncertain outcomes; stop with `needs_review` instead of blindly retrying a possibly accepted send. Keep account mutation guards, logout epochs and source bounds intact. Voice is independently encoded with the bundled SILK code; FFmpeg/FFprobe handle source preparation.

### Protobuf changes

Before changing a protobuf serializer or parser, cross-check field numbers, wire types, nested message boundaries, scalar types, packed fields and conditional presence against evidence for the supported platform/build. Check first, continuation and final requests for multi-request operations. Include cross-platform (Linux plus Android/Mac where relevant) wire checks in the initial static-analysis brief rather than after the first green CI pass. Synthetic fixtures need an independently justified expected shape; reproducing our current output does not validate the protocol.

Maintainers with access to the private protocol documentation can set `WECHAT_PROTOCOL_REFERENCE_DIR` outside this checkout to an authorized local clone. Start with its `native-client-spec/protobuf/README.md` and `native-client-spec/protobuf/comparison/crosswalk.json`, then follow the relevant artifact evidence. Check the recorded source commit and package version: Android/Mac counterparts are comparison evidence, not interchangeable Linux schemas. Distinguish retained original names from inferred aliases; a literal value alone does not establish a field's meaning.

If the variable is unset, check `git config --local --get wechat.protocolReferenceDir`, then nearby workspace documentation checkouts. Identify a reference checkout by the two files above, not by its directory name. If several exist, check their branch/source snapshot before choosing one. The variable must point to the checkout root, not its `protobuf/` subdirectory.

If only remote access is available, use an already authenticated GitHub connector or CLI to find an accessible protocol-documentation repository containing those same paths; a code-search query is `path:native-client-spec/protobuf filename:README.md`. Read it through the connector, or clone it outside this public checkout for local review. Remote reads do not require the environment variable. Do not guess private URLs or require a new login merely to run public checks.

After verifying a local checkout, configure the current shell and optionally remember its path in this clone's untracked Git configuration:

```bash
export WECHAT_PROTOCOL_REFERENCE_DIR="/absolute/path/to/reference-checkout"
git config --local wechat.protocolReferenceDir "$WECHAT_PROTOCOL_REFERENCE_DIR"
# In a later shell, restore the value if the saved checkout is still valid:
export WECHAT_PROTOCOL_REFERENCE_DIR="$(git config --local --get wechat.protocolReferenceDir)"
```

Private access is optional. Public clones must build and test without that checkout or variable. When it is unavailable, use checked-in codec fixtures, public documentation and independently available matching artifacts, and record verification gaps in the PR. Maintainers can perform the private cross-check during review. Build/test scripts and CI must not automatically fetch private material or depend on it.

Keep private repository URLs, local reference paths, extracted schema catalogs, raw captures and account data out of public code, docs and PRs. Public regression tests should use synthetic values and describe the behavior they verify without requiring access to private evidence.

### OpenClaw integration

The extension consumes committed inbound events in `packages/openclaw-extension/src/native-monitor.ts`, prepares inbound media and sends attachments in `src/native-media.ts`, stores attachments through `src/attachment-store.ts`, and applies media/catch-up rules in `src/media-delivery.ts`. Group mention policy is separate from direct-message policy. Voice transcription, when configured, uses OpenClaw's media-understanding runtime after message gating. Outbound media is handled in `src/outbound-media.ts`; `audioAsVoice` requests a voice job, while ordinary audio remains a file attachment. Preserve pending/unavailable status and file paths rather than claiming media reached the model when it did not.

## Development and verification

All implemented product features belong in the default Cargo build. Local, CI
and release build/test commands must use that same feature set without feature-
selection flags. Platform-specific adapters may use target checks; compiling
support does not grant runtime account, device or calling permissions.

Rust work uses the toolchain in `rust-toolchain.toml`, currently **1.93.1**, with
**rustfmt and clippy**. Check those components before editing Rust: a successful
`cargo build` or `cargo test` does not establish that they are installed. A
`minimal` rustup installation alone omits both. Provision the full development
toolchain when preparing a workspace:

```bash
rustup toolchain install 1.93.1 --profile minimal --component rustfmt --component clippy
cargo +1.93.1 fmt --version
cargo +1.93.1 clippy --version
```

Before committing/pushing Rust changes, run the pinned formatter, then its check
and CI's warning-denying Clippy command after the final Rust edit. Run the
relevant tests as well; tests cannot substitute for these lint gates. If a
component is missing or a proxy blocks its download, resolve it using the pinned
installation, an existing cache or a configured remote development environment.
Report any remaining unrun check explicitly. Do not hand-format new Rust or use
repeated PR failures to discover formatter output. Keep the toolchain file and
CI workflow pins aligned when changing Rust versions.

```bash
pnpm install
pnpm build
pnpm typecheck
pnpm --filter @agent-wechat/agent-wechat test
cargo +1.93.1 fmt --all --manifest-path packages/native-client-rust/Cargo.toml
cargo +1.93.1 fmt --all --check --manifest-path packages/native-client-rust/Cargo.toml
cargo +1.93.1 clippy --workspace --all-targets --locked --manifest-path packages/native-client-rust/Cargo.toml -- -D warnings
cargo +1.93.1 test --workspace --locked --manifest-path packages/native-client-rust/Cargo.toml
bash scripts/generate-types.sh --check
pnpm interfaces --check
pnpm code-size
pnpm lint
pnpm format
```

Use `pnpm generate-types` after changing exported Rust types. CI runs tests and builds independently on native x64/ARM64 Linux workers. Prefer CI or an already configured remote builder for release/image builds; do not require local cross-compilers. Build images with `pnpm build:image:amd64` or `pnpm build:image:arm64` on a suitable worker. Builds never authorize deployment. For end-to-end changes, test the built image and CLI against an isolated container in addition to unit tests. The public CLI entry point is `wx`; `pnpm cli` runs the local build. To offload builds or tests to a Boat sandbox, see `scripts/boat/boat.md`. To check something on a real macOS desktop without a Mac, see `scripts/revyl/revyl.md`.

For user-facing changes, add a `.changeset/*.md` file with the affected package and appropriate patch/minor/major bump. Keep package docs and README commands aligned with the shipped CLI. Do not document stubs, unverified behavior, or planned features as working.

### Long-running and background checks

- Never end a turn while a background shell command is still running. Agent harnesses and orchestrators generally do not track shell-level background tasks as pending work, so ending a turn with no tracked wait idles the session and can terminate local runners such as `scripts/boat/run.mjs` before they finish; in a delegated subagent, it also delivers an interim "still running" status to the parent as final completion.
- Run long local or Boat checks synchronously in the foreground, splitting large suites into shorter foreground steps with `--keep` (see `scripts/boat/boat.md`) so each command finishes within foreground timeouts. If work must run asynchronously, use whatever delegated-task or background-job mechanism your environment explicitly tracks and wakes on, and never end a delegated child's turn with uncommitted edits or in-flight local checks.
