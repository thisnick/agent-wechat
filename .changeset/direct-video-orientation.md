---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/shared": patch
"@agent-wechat/client-ui": patch
---

Fix direct video call orientation for desktop peers and improve virtual-frame orientation handling:
- Send upright (`0°`) video with wire orientation code `2` on direct calls when the server's negotiated capability rotation parameter indicates a desktop peer (`1`), while keeping the existing 90° CCW pixels and wire orientation code `1` for mobile peers, unknown/default values, and conferences.
- Add call protocol v5 (compatible with v3 and v4 clients and daemons) with an optional `rotationDegrees` hint on outgoing video track formats so `wx`, the desktop app, and the browser UI encode directly in the target wire orientation without double-transcoding, while the daemon still rotates frames from older clients when needed.
- `wechat-protocol`: relax virtual-frame header detection to ignore `x_groups` and clear stale virtual-frame orientation across encoder restarts (including restarts moving the frame index back by 256 or more) only when the restarted media packet header carries an explicit display orientation (`1..=4`).
- `wechat-calls`: when `WX_CALL_VIDEO_TRACE=1` is enabled, trace incoming virtual-frame orientation packets, mid-call frame orientation transitions, server capability rotation parameters, and incoming RUDP app-command version headers.
