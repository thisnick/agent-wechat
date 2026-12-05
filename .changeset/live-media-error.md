---
"@agent-wechat/rust-crates": minor
---

`wechat-protocol` gains `calls::audio_packet::LiveMediaError`, the typed cause of the `Live96` failures that callers handle differently: a closed or changed generation, a nonce conflict, a cross-direction nonce reuse, a failed authentication tag, a room or member mismatch, a protected member mismatch and an unsupported packet family. `Live96` methods still return `anyhow::Result`; find the cause with `error.downcast_ref::<LiveMediaError>()`, and use `LiveMediaError::closes_channel` to tell whether the channel closed itself. Each cause shows the same message as before, so logs and code that read the message keep working. `wechat-calls` now reads these causes instead of the error messages to decide when a direct call's media loop ends and how a refused conference packet is counted (#970); both behave as before.
