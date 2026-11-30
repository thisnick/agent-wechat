---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Calls reuse a recent security handshake for as long as WeChat's server allows, instead of 15 minutes. If the server says it is out of date, the call request is sent once more after a new handshake instead of failing the call. Rust library users get the same with the new `AsyncAccountRequest::call_rpc_recoverable` and `call_live_sync_recoverable`; the existing call methods still submit at most once.
