# Managing community pull requests

This guide explains how maintainers and coding agents handle pull requests opened from contributor forks while preserving contributor credit.

## When to stay on the fork PR vs. open a same-repo branch

- **Small fixes (one or two follow-up commits):** push directly to the contributor's fork PR branch if maintainer edits are enabled, or ask the contributor to update it.
- **Full multi-push rebuilds:** open a pull request from a branch in `thisnick/agent-wechat` instead of pushing a series of rebuild commits to the contributor's fork.

Fork pull requests run with a read-only `GITHUB_TOKEN`, which prevents the **Interface approval** workflow from recording its approval marker (causing pushes to reset `interfaces-approved`), requires manual workflow approval on every push, and skips automatic Claude code review. Working on a same-repo branch avoids those delays without skipping any check or review.

## Preserving contributor credit and GitHub Contributors attribution

GitHub builds the repository's **Contributors** graph from commit authors merged into `main` and links `Co-authored-by:` trailers in commit history to contributors' accounts. Follow these steps when rebuilding a fork PR (`#<N>`) on a same-repo branch:

1. **Refresh `origin/main` and start from the contributor's PR head** so their original commits remain in the branch's Git history:

   ```bash
   git fetch origin main pull/<N>/head:<branch>
   git checkout <branch>
   ```

2. **List every distinct contributor author identity before merging `origin/main`:**

   ```bash
   git log --format='%an <%ae>' origin/main..HEAD | sort -u
   ```

   Keep each contributor's exact `Name <email>` string (for example, their GitHub `noreply` address) so GitHub links every co-authored commit to their account, excluding unrelated merge or maintainer-only commits.

3. **Merge `origin/main` in** rather than squashing away their commits:

   ```bash
   git merge origin/main
   ```

4. **Add a `Co-authored-by:` trailer for each contributor on rebuild and merge commits:**

   ```text
   Co-authored-by: Name <email>
   ```

   Copy each `Name <email>` from step 2 verbatim, including the angle brackets around the email.

5. **Credit the contributor in the PR and changeset:**
   - Mention `@<contributor>` and write `Supersedes #<N>` in the same-repo PR description.
   - Credit `@<contributor>` in any `.changeset/*.md` entry for user-facing changes.

## Merging and closing the original fork PR

- **Keep the original fork PR open until the same-repo PR merges.**
- Merge the same-repo PR with a **merge commit** (not a squash merge). When the contributor's original PR head commit SHA stays in the merged history, GitHub automatically marks the original fork PR as **Merged** rather than Closed.
- If the rebuild could not keep the contributor's exact tip SHA in the final history, close the original fork PR after the same-repo PR merges with a short thank-you comment linking to the merged PR.
