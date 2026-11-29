---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

`OwnedAccount` caches the SHA-256 digest of the owner's stored credentials, excluding the cookie, so `begin`, `check`, `check_logout`, and `accept_*` do not re-hash the stored account state on every protocol exchange. `accept_cookie` still hashes and validates the worker-returned state.
