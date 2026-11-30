---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Reuse the cached short-link MMTLS session for call host RPCs instead of establishing a new handshake on every call signaling exchange, invalidating the cached short-link session on exchange errors without retrying.
