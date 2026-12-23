---
name: community-prs
description: Monitor and orchestrate community pull requests in thisnick/agent-wechat by immediately launching one worktree thread per PR, surfacing their design questions and test plans, and directing them through fixes and validation. Use when the maintainer asks to go through, triage, review, or manage community or contributor PRs (often as a PR number or range such as 808-811). Not for reviewing one diff in place or the maintainer's own PRs.
---

# Community PRs

The argument is a PR number, list, or range. Without one, use open PRs not written by the maintainer or a bot (skipping fork PRs already superseded by an open `Supersedes #<N>` same-repo PR, and noting them), and say which ones you picked. In ranges, skip non-PR issue numbers and already-closed or merged PRs unless explicitly asked.

Follow the current `AGENTS.md` on `origin/main`; its rules win over this file.

This thread is the **monitor**: you spin up one thread per PR immediately, collect and surface their key design questions and test plans, direct them based on the maintainer's decisions, and track them through review and merge. **No code edits, pushes, PR comments, labels, PR edits, lab claims, or merges happen until the maintainer approves.** A question from the maintainer is not approval—answer it and wait.

## 1. Spin up one thread per PR

Do a lightweight metadata pass only (`gh pr view` / `gh pr list`: number, title, author, head/base branch, `maintainerCanModify`, changed files, whether a Claude review exists, obvious file overlaps or stacking between PRs, plus repo-wide open PRs and open issues carrying `thread:` labels via `gh pr list --state open --json number,labels --limit 200` and `gh issue list --state open --json number,labels --limit 200`). **Do not read full diffs or write a batch code review in this thread.**

Launch one top-level thread per PR inheriting this thread's model and settings (omit `modelSelection` in `t3_thread_launch`). If the maintainer explicitly names a different model, confirm availability via `orchestrator_capabilities` first; if it is unavailable, say so and don't substitute unasked. (Gemini 4 Neon for static analysis/RE is checked only when a PR thread actually delegates it.) Title each launched thread `<Topic> · #<N> <short title>` (e.g. `Sticker uploads · #1234 …`) using a distinct short `<Topic>` not already claimed by another active thread's `thread: <Topic>` label.

Fetch fresh base refs first (`git fetch origin main`, plus any non-`main` base branches used by stacked PRs in the batch), then for each PR:

1. Fetch its head ref cleanly:
   ```bash
   git fetch origin +pull/<N>/head:refs/remotes/pr/<N>
   ```
2. Check whether the PR touches agent/harness config (`AGENTS.md`, `**/AGENTS.md`, `CLAUDE.md`, `**/CLAUDE.md`, `GEMINI.md`, `**/GEMINI.md`, `.claude/**`, `.agents/**`, `.agent/**`, `_agents/**`, `_agent/**`, `.codex/**`, `.gemini/**`, `**/.mcp.json`) or adds/modifies symlinks (`git diff --raw origin/<base>...refs/remotes/pr/<N>` showing mode `120000`), without checking out the fork.
   - **Normal PRs:** launch a top-level worktree thread with `t3_thread_launch` using `workspaceStrategy: { type: "worktree", baseRef: "refs/remotes/pr/<N>", startFromOrigin: false }`.
   - **PRs touching agent/harness config or symlinks:** launch with `workspaceStrategy: { type: "worktree", baseRef: "origin/main", startFromOrigin: false }` (or `origin/<base>` for stacked PRs) so untrusted fork instructions/skills aren't auto-loaded; have the thread inspect `origin/<base>..refs/remotes/pr/<N>` via `git diff`/`git show` and flag this in the dashboard.
3. Build each first prompt from [references/thread-prompt.md](references/thread-prompt.md), including PR metadata, the chosen `thread: <Topic>` label, whether a Claude review is already posted, and any overlapping/stacked sibling PRs.
4. Immediately after `t3_thread_launch` returns `threadId`, link the PR to that thread in T3 via `link_pull_request` (`threadId`, `url`) so T3 maps each thread to its PR from the start (local T3 metadata only—do not add GitHub labels or comments during Phase 1).

Without T3's thread tools, give the maintainer the finished per-PR prompts instead.

## 2. Wait, read, and surface what matters

Wait for the PR threads' Phase 1 briefs with `t3_thread_wait` (honor `next`—never poll in a loop), then read each result with `t3_thread_read`.

Give the maintainer one concise dashboard. Start with one table: PR, attention label ([references/attention-label.md](references/attention-label.md)), one-line reason, and what the maintainer needs to do. List RED and YELLOW first, and check that the threads applied the labels the same way. The labels stay in these reports; don't add them on GitHub. Then add only what the table doesn't cover, and leave other details in the PR threads:

1. **Per-PR summary** (compact table or 3–4 tight bullets per PR): clickable thread `link` verbatim; TL;DR (what/why/how); quality/Claude-review status; architecture/pattern changes, projection/storage impacts, official-client comparison needs, and API/CLI/desktop/OpenClaw follow-ups (one line if none); validation plan; and anything only the maintainer can test.
2. **Cross-PR notes** (omit if none): conflicting files, stacked dependencies, or pattern mismatches across the batch.
3. **Open design decisions & questions:** one numbered list grouped by PR, containing only decisions that actually need the maintainer, with a recommendation for each. Skip filler, boilerplate checklists, and PRs that only need a go/decline.

## 3. Direct and monitor

When the maintainer responds with decisions or directions:

- **Always call `t3_thread_read` before `t3_thread_send`** on a PR thread so you see and respect anything the maintainer typed directly in that thread.
- Route the maintainer's exact decisions to the target PR threads via `t3_thread_send`. Include sibling thread links/IDs whenever threads need lab or merge-order coordination. Once a PR thread gets go-ahead to work on its PR, it tags the PR on GitHub with its `thread: <Topic>` label (and any replacement/stacked PR or linked issue it works on).
- Keep declined PRs idle and untagged on GitHub (never close a PR until the maintainer says to).
- Track active threads with `t3_thread_wait` (use `untilDelegatedWorkSettled: true` when waiting for delegated work). Surface new questions, blockers, CI/review snags, or ready-for-labels / ready-for-merge milestones concisely—link the PR thread (`link` verbatim) instead of re-pasting full details here.

## 4. Close out

When asked for status or close-out, read each PR thread (`t3_thread_read`) before answering. Report what merged, what is still open or blocked, any skipped validation, and any superseded fork PRs ready to close (with contributor credit per `.github/community-prs.md`). If a thread stops working on a PR or issue that stays open (for example, declined or parked after Phase 2 began), remove its `thread: <Topic>` label so it no longer appears owned by an active thread.
