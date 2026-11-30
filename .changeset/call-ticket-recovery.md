---
"@agent-wechat/rust-crates": patch
"@agent-wechat/cli": patch
"@agent-wechat/desktop": patch
---

Call requests reuse a connection ticket for the lifetime WeChat's server gives it, instead of 15 minutes. If the server says a ticket is out of date, the request is sent once more under a new ticket instead of failing the call.
