---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
---

Voice notes longer than about half a minute are sent at a lower bit rate, so WeChat can turn them into text. Notes of about 50 seconds or more were too large for that.
