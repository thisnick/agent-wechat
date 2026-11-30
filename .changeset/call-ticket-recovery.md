---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

If WeChat's server says the handshake a call reused is out of date, the call request is sent once more after a new handshake instead of failing the call, as the official client does. Rust library users get the same with the new `AsyncAccountRequest::call_rpc_recoverable` and `call_live_sync_recoverable`; the existing call methods still submit at most once and reuse a handshake for at most 15 minutes.
