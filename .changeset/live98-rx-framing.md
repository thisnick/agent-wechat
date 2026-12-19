---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Accept variable-length `Live96`/`Live98` cleartext headers and non-zero extension bytes across Live call packet families, and log bounded header samples for rejected datagrams when `WX_CALL_AUDIO_TRACE=1` is enabled.
