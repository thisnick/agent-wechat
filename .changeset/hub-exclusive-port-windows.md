---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Bind native hub TCP listeners and desktop/CLI port pre-checks with `SO_EXCLUSIVEADDRUSE` on Windows via `wechat_platform::bind_tcp_exclusive`, preventing overlapping `0.0.0.0:<port>` and `127.0.0.1:<port>` listeners from silently coexisting on the same port. Linux and macOS keep existing socket and quick-restart behavior unchanged. On Windows, treat Winsock access-denied bind errors (`WSAEACCES`) for occupied or system-reserved ports with the port-unavailable error path, and bind the explicit network listener before an ephemeral (`port 0`) local listener in `wechat-hub` so both cannot land on the same port.
