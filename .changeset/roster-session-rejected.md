---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Renew the session when WeChat says it has ended while the daemon reads a group's member list, instead of failing that request. A background group update no longer reads the same saved reply again after the renewal, which signed the account out.
