---
"@agent-wechat/cli": patch
---

Prevent detached `wx` background processes (`wx daemon start`, `wx daemon restart`, and detached `wx calls` sessions) from inheriting the caller's standard I/O pipe handles on Windows, so commands and scripts that capture `wx` stdout/stderr finish once `wx` exits instead of hanging until the background process stops. The background process's own log file output continues working unchanged, and Linux and macOS behavior stays the same.
