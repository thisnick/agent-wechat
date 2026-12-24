---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
---

Add opt-in 16-bit sequence wrapping (`Live96::set_allow_legacy_wrap`, `LegacyRelayCipher::set_allow_sequence_wrap`), modular 16-bit receive windows for legacy `Live96` streams, inner audio RTP sequence/timestamp wrapping, conference RX timestamp unwrapping with bounded per-second signal bins, and read-only call poll/keepalive exemption from the per-call action journal limit so long calls do not fail before the configured duration limit.
