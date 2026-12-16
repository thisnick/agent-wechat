---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
---

Use sequential 256 KiB avatar chunks to reduce round trips on high-latency connections.
