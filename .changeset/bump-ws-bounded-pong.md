---
"@agent-wechat/agent-wechat": patch
---

Bump `ws` to 8.23.0 to limit automatic pong responses (GHSA-37g9-w4hg-h9qr), preventing a peer flooding pings from causing unbounded memory growth during native calls.
