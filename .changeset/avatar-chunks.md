---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
---

Use sequential 256 KiB avatar upload chunks (with automatic chunk-0 fallback to 60 KiB or 8 KiB on rejection) to reduce round trips on high-latency connections.
