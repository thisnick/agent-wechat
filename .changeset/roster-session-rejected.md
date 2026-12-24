---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Recognize an ended session when WeChat reports it while reading a group's member list. The daemon treated it as an ordinary failure of that request.
