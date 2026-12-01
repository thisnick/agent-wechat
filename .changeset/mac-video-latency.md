---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Calls: send video from macOS with about 0.2 s less delay. Hardware encoding now calls VideoToolbox directly instead of through FFmpeg, which held frames back.
