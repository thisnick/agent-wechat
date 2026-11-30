---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

In calls, notice a video frame of which nothing arrived: wait briefly for it, then ask for a full picture instead of showing a damaged one. A lost frame that no later frame needs no longer freezes the picture.
