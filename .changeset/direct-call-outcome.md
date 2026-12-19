---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Report completed direct voice and video calls as successful on normal hangup so WeChat can show the duration, and stop active media cleanly on hangup without recording false teardown errors. Keep failed and unanswered calls distinct. Thanks to @yingjvwairen.
