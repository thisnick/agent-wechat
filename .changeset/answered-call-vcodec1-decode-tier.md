---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Restore incoming video on answered direct calls from Android callers by advertising the 640-wide Vcodec1 receive tier (`Cap11` field 12 = 8) in `Join` unless the caller's pre-`Join` roster device type is iOS/iPadOS (`1`, which stays at `0` to preserve H.264 quality), while keeping `RingingAck`, dialed direct calls, and conferences unchanged, and log the true wire codec on `rx frame` video trace lines.
