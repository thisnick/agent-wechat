---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Enforce negotiated receive video dimension bounds in native calls (downscaling oversized passthrough frames or dropping them when re-encoding is unavailable), negotiate up to 1080p for direct compressed (`h265`/`h264`) receive tracks when the client requests both dimensions, and use orientation-independent edge limits for transcoded receive video.
