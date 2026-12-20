---
"@agent-wechat/cli": minor
"@agent-wechat/desktop": minor
"@agent-wechat/rust-crates": minor
"@agent-wechat/client-ui": patch
---

Upgrade direct WeChat video calls to HD (1080p/720p) at up to 24 fps, prevent standard-codec peers from getting locked into Vcodec1 fallback, and decode compressed H.265/H.264 receive video locally via FFmpeg in the desktop app instead of capping desktop receive at 640x480 JPEG.
