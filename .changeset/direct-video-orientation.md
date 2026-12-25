---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Improve direct video call virtual-frame orientation handling and opt-in trace diagnostics:
- `wechat-protocol`: relax virtual-frame header detection to ignore `x_groups` and clear stale virtual-frame orientation on encoder restarts only when the restarted media packet header carries an explicit display orientation (`1..=4`).
- `wechat-calls`: when `WX_CALL_VIDEO_TRACE=1` is enabled, trace every incoming virtual-frame orientation packet, mid-call frame orientation transitions, server capability rotation parameters, and incoming RUDP app-command version headers.
