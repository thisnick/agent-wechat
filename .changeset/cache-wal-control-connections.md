---
"@agent-wechat/cli": patch
"@agent-wechat/agent-wechat": patch
"@agent-wechat/desktop": patch
---

Cache admitted per-account `control.sqlite` SQLite connections in `Store` and close them cleanly on daemon shutdown.

- Keep up to 64 admitted `control.sqlite` connections cached while the daemon is running so idle WAL-mode polling (such as `/events` SSE streams and background worker ticks) no longer creates, zero-fills, and unlinks 32 KiB `control.sqlite-shm` files on every read.
- Preserve mid-run tamper detection on cached reuse, eviction, account removal, and shutdown, closing externally modified handles with `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE` and releasing admission read handles before close on Windows.
- Add `Store::close()` and invoke it after HTTP servers drain on graceful daemon stop so both `control.sqlite` and `registry.sqlite` checkpoint and unlink `-wal`/`-shm` cleanly for in-place reopen on restart.
