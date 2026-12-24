---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Bind native hub TCP listeners and desktop/CLI port pre-checks with `SO_EXCLUSIVEADDRUSE` on Windows via `wechat_platform::bind_tcp_exclusive`, and classify port-unavailable bind errors consistently across the hub, desktop app, and CLI via `wechat_platform::is_port_unavailable`. Linux and macOS keep existing socket and quick-restart behavior unchanged. On Windows, treat Winsock access-denied bind errors (`WSAEACCES`) for occupied or system-reserved ports with the port-unavailable error path, bind the explicit network listener before an ephemeral (`port 0`) local listener in `wechat-hub` so both cannot land on the same port, and close lingering accepted connections abortively during Windows hub shutdown after a brief graceful drain so immediate restarts on the same ports succeed even when a peer never closes its side.
