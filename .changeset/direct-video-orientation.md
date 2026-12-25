---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Align one-to-one video call orientation framing and improve mid-call rotation tracking:
- `wechat-protocol`: add `RsmVideoPacketizer::with_media_header_orientation` so regular media packets can carry the standard `workMode = 3` header orientation code independently of virtual-frame orientation metadata, relax virtual-frame header detection to ignore `x_groups`, and clear cached virtual-frame orientation on encoder restarts.
- `wechat-calls`: send the initial orientation virtual-frame packet ahead of frame 1 with media header code `5`, and log every virtual-frame orientation packet and frame orientation transition when `WX_CALL_VIDEO_TRACE=1` is enabled.
