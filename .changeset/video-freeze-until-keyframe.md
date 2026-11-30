---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

After a lost video frame, calls keep showing the last good picture until a full picture arrives, for up to 5 s instead of 1.2 s, instead of switching to a damaged one. Video quality reports use the same limit.
