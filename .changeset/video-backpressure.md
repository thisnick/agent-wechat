---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Keep direct and group video calls running when a nonblocking UDP send would block. Retry the unsent video datagram on a later media pass and request a fresh keyframe if the frame expires.
