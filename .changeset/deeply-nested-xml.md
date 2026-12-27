---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

A message or Moments post whose XML is nested thousands of levels deep no longer stops the daemon. Such a message isn't shown, and later messages still arrive. Rust callers of the published crates get the same fix through `roxmltree` 0.21.2.
