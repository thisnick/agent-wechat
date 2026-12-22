---
"@agent-wechat/cli": minor
"@agent-wechat/rust-crates": minor
---

Support incoming legacy VoIP (`<voipinvitemsg>`) voice calls through the existing call WebSocket v4 `call.pending` / `call.offered` / `call.answer` / `call.reject` / `call.hangup` lifecycle, implementing legacy MMTLS signaling (`voipack`, `voipanswer`, `voipsync`, `voipheartbeat`, `voipshutdown`), legacy UDP relay check-in (`business_type = 0`) and packet encryption (`LegacyXor` / `0xd7` and `0x97` / `0x75`), and streaming wideband SILK v3 / Opus compressed-RTP voice audio.
