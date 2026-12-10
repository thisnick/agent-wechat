---
"@agent-wechat/cli": patch
"@agent-wechat/agent-wechat": patch
"@agent-wechat/desktop": patch
---

Keep SQLite WAL locks intact during store admission checks and stop `-shm` read-mark updates from triggering repeated validation copies (`#1209`).

- Pin admission read descriptors on `control.sqlite` and `control.sqlite-shm` for the lifetime of active SQLite connections on Unix, eliminate `try_clone()` descriptor churn, skip reopening descriptors in `Family::unchanged` and `open_prepared` while connections are open, and release unpinned handles before `connect()` so closing extra descriptors never strips POSIX `fcntl` WAL locks.
- Compare `-shm` using file identity, length, and the first 100 bytes (`WalIndexHdr` copies and `nBackfill`) instead of hashing the entire `-shm` file past offset 100 or failing on delayed `-shm` timestamp flushes during copy-validation, eliminating false cached-connection evictions and `500 operation_failed` copy loops.
