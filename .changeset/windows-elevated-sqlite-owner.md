---
"@agent-wechat/cli": patch
"@agent-wechat/agent-wechat": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": minor
---

Fix Windows startup and runtime failures when running elevated (for example via "Run as administrator" or under the built-in local Administrator account), where SQLite created `-wal`/`-shm` companion files owned by `BUILTIN\Administrators` and failed strict privacy checks (`database family must be private and stable`).

- Set the Windows process token default owner (`TokenOwner`) to the current user (`TokenUser`) in `wx`, the desktop app, and `wechat-store` so newly created SQLite companions and helper directories are owned by the current user from creation.
- Restore ownership back to the current user on startup when existing SQLite `-wal`/`-shm`/`-journal` companions are owned by `BUILTIN\Administrators` with a strictly private user-only ACL (`SYSTEM` + current user, no other allowed principals), without modifying database bytes or relaxing ACL checks.
- Update `wx daemon doctor` to report elevated Windows tokens, identify `BUILTIN\Administrators`-owned SQLite companions distinctly, classify Windows `os error 5` / access-denied errors, and show Windows ownership guidance instead of Unix `chmod` commands.
