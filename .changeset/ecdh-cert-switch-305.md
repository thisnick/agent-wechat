---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Switch between the pinned region-1 Hybrid ECDH business certificates (`10014` and `10001`) and retry once when WeChat returns service code `-305` during login QR, poll, saved-device push, manual authentication, or session renewal, and preserve `10001` across login steps.
