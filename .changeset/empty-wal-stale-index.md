---
"@agent-wechat/cli": patch
"@agent-wechat/agent-wechat": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

The daemon now starts when another SQLite program opened one of its databases while it was stopped and left a 0-byte `-wal` beside a 32 KiB `-shm` ("database WAL index references a missing log"). It starts only when the `-shm` and the database's size both show that every commit in the log was already saved into the database. Otherwise it still refuses, with the files unchanged. `wx daemon doctor` reports the same result, and its bug report now includes the part of the `-shm` header that records this.

When this device's hub stops with an error, the desktop app now shows that error instead of the hint to run `wx feedback`.
