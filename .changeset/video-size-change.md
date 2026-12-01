---
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
"@agent-wechat/rust-crates": patch
---

Calls: show incoming video at its new size when the picture grows or turns during a call. The decoder kept the first size, so a video that started small stayed small.
