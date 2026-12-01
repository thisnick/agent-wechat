---
"@agent-wechat/rust-crates": patch
---

Fix static Linux musl builds by invoking the renameat2 syscall directly on musl targets.
