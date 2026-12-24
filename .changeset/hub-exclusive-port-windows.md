---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Bind native hub TCP listeners and desktop/CLI port pre-checks with `SO_EXCLUSIVEADDRUSE` on Windows (plus a Windows TCP listener-table check for existing wildcard listeners) via `wechat_platform::bind_tcp_exclusive`, so the hub and pre-checks reject occupied ports instead of co-binding and loopback traffic stays routed to the hub's listener. Classify port-unavailable bind errors consistently across the hub, desktop app, and CLI via `wechat_platform::is_port_unavailable`, and bind an explicit network listener before an ephemeral (`port 0`) local listener in `wechat-hub` so both cannot land on the same port. Linux and macOS keep existing socket, shutdown, and quick-restart behavior unchanged. On Windows, treat Winsock access-denied bind errors (`WSAEACCES`) for occupied or system-reserved ports with the port-unavailable error path, and after in-progress requests finish during Windows hub shutdown, close any remaining idle or pre-shutdown lingering connections abortively after a brief graceful drain so immediate restarts on the same ports succeed even when a peer never closes its side.
