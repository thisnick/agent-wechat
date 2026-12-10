---
"@agent-wechat/cli": patch
---

Add read-only store trim previews to `wx daemon doctor` and offline store trimming with `VACUUM` to `wx daemon doctor --fix`:

- Plain `wx daemon doctor` remains strictly read-only (never taking `owner.lock` or modifying the data folder) and reports per-account `control.sqlite` trim previews: current file and free sizes, expected space reclaimed, and rows eligible for removal per table and `runtime` key family.
- `wx daemon doctor --fix` requires the daemon to be stopped (acquiring `owner.lock` and refusing with a clear message and non-zero exit code if the daemon is running), runs the daemon's own retention code across every healthy registered account with no hourly step budget, executes `VACUUM`, and reports before/after sizes and removed row counts per table and `runtime` key family.
- `--fix` stays scoped to removing stale `daemon/process.json` for dead processes and trimming healthy account `control.sqlite` stores; it never deletes `.sqlite-recovery-*` backups, official profile files, or damaged databases.
