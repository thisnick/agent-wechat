---
"@agent-wechat/agent-wechat": patch
---

`wx auth logout --local` now reports the sign-out once work that was already running has finished. Before, it could answer while the daemon was still saving to the account's local profile.
